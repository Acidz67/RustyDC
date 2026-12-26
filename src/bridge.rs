//! Reaching a supply through the ESP32 Wi-Fi bridge in `firmware/`.
//!
//! The bridge greets with a random challenge, and only talks on once it is
//! answered with the password, which itself never crosses the network. After
//! that each request is sent as a number and the eight Modbus RTU bytes, and
//! each reply comes back as the same number, a length and the RTU bytes. The
//! numbers matter because Wi-Fi can stall: without them a late reply could be
//! taken for the answer to the next question.

use crate::modbus::Link;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

pub const DEFAULT_HOST: &str = "rustydc.local";
pub const DEFAULT_PORT: u16 = 8306;

const GREETING: &str = "RUSTYDC1 ";
const REQUEST_LEN: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The answer to a challenge, as the bridge expects it: HMAC-SHA256 in hex.
pub fn response(password: &str, challenge: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(password.as_bytes()).expect("any length of key will do");
    mac.update(challenge.as_bytes());
    let digest = mac.finalize().into_bytes();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `host` is a name or address, with `:port` if it is not the usual one.
pub fn open(host: &str, password: &str) -> io::Result<Box<dyn Link>> {
    let mut stream = connect(host.trim())?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_millis(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;

    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let greeting = read_line(&mut stream, deadline)?;
    let challenge = greeting.strip_prefix(GREETING).ok_or_else(not_a_bridge)?;
    stream.write_all(format!("{}\n", response(password, challenge)).as_bytes())?;
    match read_line(&mut stream, deadline)?.as_str() {
        "OK" => Ok(Box::new(BridgeLink {
            stream,
            number: 0,
            incoming: VecDeque::new(),
            reply: VecDeque::new(),
        })),
        "DENIED" => Err(ErrorKind::PermissionDenied.into()),
        "BUSY" => Err(ErrorKind::ResourceBusy.into()),
        _ => Err(not_a_bridge()),
    }
}

fn not_a_bridge() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "it is not a RustyDC bridge")
}

fn connect(host: &str) -> io::Result<TcpStream> {
    let found = if host.contains(':') {
        host.to_socket_addrs()
    } else {
        (host, DEFAULT_PORT).to_socket_addrs()
    };
    // The error for an unknown name differs between systems.
    let mut addresses: Vec<SocketAddr> = found
        .map_err(|_| io::Error::from(ErrorKind::NotFound))?
        .collect();
    // The bridge only has IPv4, but the name may come with IPv6 as well.
    addresses.sort_by_key(|a| a.is_ipv6());
    let mut last = ErrorKind::NotFound.into();
    for address in addresses.iter().take(3) {
        match TcpStream::connect_timeout(address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn read_line(stream: &mut TcpStream, deadline: Instant) -> io::Result<String> {
    let mut line = vec![];
    let mut byte = [0];
    while Instant::now() < deadline {
        match stream.read(&mut byte) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(_) if byte[0] == b'\n' => {
                return String::from_utf8(line).map_err(|_| not_a_bridge());
            }
            Ok(_) if line.len() >= 100 => return Err(not_a_bridge()),
            Ok(_) => line.push(byte[0]),
            Err(e) if waiting(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::TimedOut.into())
}

fn waiting(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
    )
}

struct BridgeLink {
    stream: TcpStream,
    /// The number of the latest request.
    number: u8,
    /// Bytes from the network that are not yet a whole reply.
    incoming: VecDeque<u8>,
    /// What is left to read of the reply to the latest request.
    reply: VecDeque<u8>,
}

impl BridgeLink {
    /// Take whole replies from what has arrived, dropping any that are late.
    fn sort_incoming(&mut self) {
        while let (Some(&number), Some(&len)) = (self.incoming.front(), self.incoming.get(1)) {
            let end = 2 + usize::from(len);
            if self.incoming.len() < end {
                return;
            }
            let frame = self.incoming.drain(..end).skip(2);
            if number == self.number {
                self.reply.extend(frame);
            }
        }
    }
}

impl Read for BridgeLink {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.reply.is_empty() {
            let mut chunk = [0; 512];
            match self.stream.read(&mut chunk)? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                n => self.incoming.extend(&chunk[..n]),
            }
            self.sort_incoming();
        }
        if self.reply.is_empty() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.reply.read(buffer)
    }
}

impl Write for BridgeLink {
    /// Takes one whole request at a time.
    fn write(&mut self, request: &[u8]) -> io::Result<usize> {
        if request.len() != REQUEST_LEN {
            return Err(ErrorKind::InvalidInput.into());
        }
        self.number = self.number.wrapping_add(1);
        self.reply.clear();
        let mut message = vec![self.number];
        message.extend(request);
        self.stream.write_all(&message)?;
        Ok(request.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl Link for BridgeLink {
    /// Replies still on their way are recognised by their number instead.
    fn discard_input(&mut self) -> io::Result<()> {
        self.reply.clear();
        Ok(())
    }
}

/// What to tell someone whose bridge could not be reached.
pub fn explain_open_error(host: &str, error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::PermissionDenied => "The Wi-Fi bridge did not accept the password. It is \
             BRIDGE_PASSWORD in the firmware's config.h."
            .into(),
        ErrorKind::ResourceBusy => "Another RustyDC is already using the Wi-Fi bridge. \
             Disconnect it there first."
            .into(),
        ErrorKind::NotFound => format!(
            "{host} was not found on the network. Check that the bridge has power, or enter its \
             IP address, which your router can show."
        ),
        ErrorKind::InvalidData => format!("{host} answered, but {error}."),
        _ => format!(
            "Could not reach the Wi-Fi bridge at {host}: {error}. Check that the bridge has \
             power and that this computer is on the same network."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From RFC 4231, test case 2.
    #[test]
    fn response_is_hmac_sha256() {
        assert_eq!(
            response("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
