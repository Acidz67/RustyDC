//! The small part of Modbus RTU these supplies understand: read holding
//! registers (0x03) and write a single register (0x06).

use crate::log::{Log, hex};
use std::fmt;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

const READ: u8 = 0x03;
const WRITE: u8 = 0x06;

/// A byte stream to a supply. `Read::read` must return within a short time,
/// with `TimedOut` or `Ok(0)` if nothing has arrived.
pub trait Link: Read + Write + Send {
    /// Throw away anything received but not yet read.
    fn discard_input(&mut self) -> io::Result<()>;
}

impl Link for Box<dyn serialport::SerialPort> {
    fn discard_input(&mut self) -> io::Result<()> {
        self.clear(serialport::ClearBuffer::Input)
            .map_err(Into::into)
    }
}

#[derive(Debug)]
pub enum Error {
    /// No complete reply arrived in time.
    Timeout,
    /// A reply arrived but was damaged or did not match the request.
    BadReply(&'static str),
    /// The supply refused the request with this Modbus exception code.
    Refused(u8),
    /// The port itself failed, usually because the cable was unplugged.
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Timeout => write!(f, "the supply did not answer"),
            Error::BadReply(why) => write!(f, "the reply was damaged ({why})"),
            Error::Refused(code) => write!(f, "the supply refused the request (code {code})"),
            Error::Io(e) => write!(f, "the port failed: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFF, |mut crc, &byte| {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
        crc
    })
}

/// Append the checksum, low byte first as Modbus RTU requires.
pub fn seal(mut frame: Vec<u8>) -> Vec<u8> {
    let crc = crc16(&frame);
    frame.extend(crc.to_le_bytes());
    frame
}

pub fn check(frame: &[u8]) -> bool {
    frame.len() >= 4 && crc16(&frame[..frame.len() - 2]).to_le_bytes() == frame[frame.len() - 2..]
}

pub struct Client {
    link: Box<dyn Link>,
    pub address: u8,
    pub timeout: Duration,
    /// Attempts per request, including the first.
    pub attempts: u32,
    /// Quiet time left on the line before each request. Grows when the supply
    /// misses requests, up to the 40 ms the original software always used.
    gap: Duration,
    last_traffic: Instant,
    log: Log,
}

const MIN_GAP: Duration = Duration::from_millis(5);
const MAX_GAP: Duration = Duration::from_millis(40);

impl Client {
    pub fn new(link: Box<dyn Link>, address: u8, log: Log) -> Self {
        Self {
            link,
            address,
            timeout: Duration::from_millis(500),
            attempts: 4,
            gap: MIN_GAP,
            last_traffic: Instant::now(),
            log,
        }
    }

    pub fn read(&mut self, start: u16, count: u16) -> Result<Vec<u16>> {
        self.read_inner(start, count, false)
    }

    /// Like `read`, but kept out of the log unless polls are being logged.
    pub fn poll(&mut self, start: u16, count: u16) -> Result<Vec<u16>> {
        self.read_inner(start, count, true)
    }

    fn read_inner(&mut self, start: u16, count: u16, quiet: bool) -> Result<Vec<u16>> {
        let [sh, sl] = start.to_be_bytes();
        let [ch, cl] = count.to_be_bytes();
        let request = seal(vec![self.address, READ, sh, sl, ch, cl]);
        let data_len = usize::from(count) * 2;
        self.transact(&request, data_len + 5, quiet, |reply| {
            if usize::from(reply[2]) != data_len {
                return Err(Error::BadReply("wrong length"));
            }
            Ok(reply[3..3 + data_len]
                .chunks_exact(2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .collect())
        })
    }

    /// Write one register. Safe to retry, because writing the same value twice
    /// leaves the supply in the same state.
    pub fn write(&mut self, register: u16, value: u16) -> Result<()> {
        let [rh, rl] = register.to_be_bytes();
        let [vh, vl] = value.to_be_bytes();
        let request = seal(vec![self.address, WRITE, rh, rl, vh, vl]);
        let expected = request.clone();
        self.transact(&request, 8, false, move |reply| {
            // The supply confirms a write by repeating it.
            if reply == expected {
                Ok(())
            } else {
                Err(Error::BadReply("not an echo"))
            }
        })
    }

    fn transact<T>(
        &mut self,
        request: &[u8],
        reply_len: usize,
        quiet: bool,
        parse: impl Fn(&[u8]) -> Result<T>,
    ) -> Result<T> {
        let mut last = Error::Timeout;
        for attempt in 0..self.attempts.max(1) {
            if attempt > 0 {
                self.gap = (self.gap * 2).min(MAX_GAP);
            }
            let result = self
                .exchange(request, reply_len, quiet)
                .and_then(|r| parse(&r));
            match result {
                Ok(value) => return Ok(value),
                // Retrying cannot help if the port is gone or the answer is no.
                Err(e @ (Error::Io(_) | Error::Refused(_))) => {
                    self.log.push(format!("{} failed: {e}", hex(request)));
                    return Err(e);
                }
                Err(e) => {
                    self.log.push(format!(
                        "{} failed, attempt {}: {e}",
                        hex(request),
                        attempt + 1
                    ));
                    last = e;
                }
            }
        }
        Err(last)
    }

    fn exchange(&mut self, request: &[u8], reply_len: usize, quiet: bool) -> Result<Vec<u8>> {
        let show = !quiet || self.log.include_polls();
        if let Some(wait) = self.gap.checked_sub(self.last_traffic.elapsed()) {
            std::thread::sleep(wait);
        }
        self.link.discard_input()?;
        self.link.write_all(request)?;
        self.link.flush()?;
        if show {
            self.log.push(format!("sent     {}", hex(request)));
        }
        let reply = self.receive(request, reply_len);
        self.last_traffic = Instant::now();
        if show && let Ok(reply) = &reply {
            self.log.push(format!("received {}", hex(reply)));
        }
        reply
    }

    fn receive(&mut self, request: &[u8], reply_len: usize) -> Result<Vec<u8>> {
        let deadline = Instant::now() + self.timeout;
        let mut reply = Vec::with_capacity(reply_len);
        let mut wanted = reply_len;
        let mut buffer = [0u8; 256];
        while reply.len() < wanted {
            if Instant::now() >= deadline {
                return Err(if reply.is_empty() {
                    Error::Timeout
                } else {
                    Error::BadReply("cut short")
                });
            }
            let room = (wanted - reply.len()).min(buffer.len());
            match self.link.read(&mut buffer[..room]) {
                Ok(n) => reply.extend(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.into()),
            }
            // A refusal is always five bytes, whatever was asked for.
            if reply.len() >= 2 && reply[1] == request[1] | 0x80 {
                wanted = 5;
            }
        }
        if !check(&reply) {
            return Err(Error::BadReply("bad checksum"));
        }
        if reply[0] != request[0] {
            return Err(Error::BadReply("wrong address"));
        }
        if reply[1] == request[1] | 0x80 {
            return Err(Error::Refused(reply[2]));
        }
        if reply[1] != request[1] {
            return Err(Error::BadReply("wrong function"));
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames copied from the communication log shipped with the original
    /// software, recorded against a real supply.
    #[test]
    fn checksums_match_frames_from_a_real_supply() {
        for frame in [
            "01 03 02 00 00 B8 44",
            "01 06 00 01 00 01 19 CA",
            "01 06 00 30 01 2C 89 88",
            "01 06 00 30 00 00 89 C5",
            "01 06 00 31 07 D0 DB A9",
            "01 06 00 31 00 00 D8 05",
        ] {
            let bytes: Vec<u8> = frame
                .split(' ')
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect();
            assert!(check(&bytes), "{frame}");
            assert_eq!(seal(bytes[..bytes.len() - 2].to_vec()), bytes);
        }
    }

    #[test]
    fn damaged_frames_are_rejected() {
        assert!(!check(&[0x01, 0x03, 0x02, 0x00, 0x01, 0xB8, 0x44]));
        assert!(!check(&[]));
    }
}
