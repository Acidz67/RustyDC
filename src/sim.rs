//! A simulated supply that speaks the same bytes as a real one.
//!
//! It backs the "Simulated RS305P" entry in the port list and the tests.

use crate::modbus::{Link, check, seal};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct SimSupply {
    pub registers: BTreeMap<u16, u16>,
    pub address: u8,
    /// The load across the output, in ohms.
    pub load: f64,
    /// Every register write accepted, in order.
    pub writes: Vec<(u16, u16)>,
    five_digit: bool,
    noise: Option<u32>,
}

impl SimSupply {
    pub fn rs305p() -> Self {
        Self::new(b"KP", 305, 0x0233)
    }

    pub fn new(class: &[u8; 2], model: u16, decimals: u16) -> Self {
        let mut registers: BTreeMap<u16, u16> = [
            (0x01, 0),
            (0x02, 0),
            (0x03, model),
            (0x04, u16::from_be_bytes(*class)),
            (0x05, decimals),
            (0x8804, 1),
            (0x9999, 1),
        ]
        .into();
        registers.extend((0x10..=0x15).map(|r| (r, 0)));
        let five_digit = class == b"SP";
        if five_digit {
            registers.extend((0x20..=0x23).map(|r| (r, 0)));
        } else {
            registers.extend([
                (0x20, 3300),
                (0x21, 5500),
                (0x22, 2),
                (0x23, 0x8488), // 165.000 W
                (0x30, 500),
                (0x31, 1000),
            ]);
            for i in 0..6 {
                let base = 0x1000 + i * 0x10;
                registers.extend([
                    (base, 100 * (i + 1)),
                    (base + 1, 1000),
                    (base + 2, 10),
                    (base + 3, 0),
                ]);
            }
        }
        Self {
            registers,
            address: 1,
            load: 8.0,
            writes: vec![],
            five_digit,
            noise: None,
        }
    }

    fn get(&self, register: u16) -> u16 {
        self.registers.get(&register).copied().unwrap_or(0)
    }

    fn get_wide(&self, register: u16) -> u32 {
        u32::from(self.get(register)) << 16 | u32::from(self.get(register + 1))
    }

    fn put_wide(&mut self, register: u16, value: u32) {
        self.registers.insert(register, (value >> 16) as u16);
        self.registers.insert(register + 1, value as u16);
    }

    /// Pseudo-random value in -1..1, so readings wander as real ones do.
    fn jitter(&mut self) -> f64 {
        let Some(seed) = &mut self.noise else {
            return 0.0;
        };
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        f64::from(*seed) / f64::from(u32::MAX) * 2.0 - 1.0
    }

    /// Work out what the output is doing and refresh the readings.
    fn update(&mut self) {
        let decimals = self.get(0x05);
        let scale = |digits: u16| 10f64.powi(digits.into());
        let (vs, is, ps) = (
            scale(decimals >> 8),
            scale(decimals >> 4 & 0xF),
            scale(decimals & 0xF),
        );
        let (v_set, i_set) = if self.five_digit {
            (
                f64::from(self.get_wide(0x20)) / vs,
                f64::from(self.get_wide(0x22)) / is,
            )
        } else {
            (
                f64::from(self.get(0x30)) / vs,
                f64::from(self.get(0x31)) / is,
            )
        };
        let (mut volts, mut amps) = (0.0, 0.0);
        if self.get(0x01) == 1 {
            volts = v_set.min(i_set * self.load);
            volts = (volts + self.jitter() * 0.006).max(0.0);
            amps = (volts / self.load + self.jitter() * 0.002).max(0.0);
            if !self.five_digit {
                let trip = u16::from(volts > f64::from(self.get(0x20)) / vs)
                    | u16::from(amps > f64::from(self.get(0x21)) / is) << 1
                    | u16::from(volts * amps > f64::from(self.get_wide(0x22)) / ps) << 2;
                if trip != 0 {
                    self.registers.insert(0x02, trip);
                    self.registers.insert(0x01, 0);
                    (volts, amps) = (0.0, 0.0);
                }
            }
        }
        let raw = |value: f64, scale: f64| (value * scale).round() as u32;
        if self.five_digit {
            self.put_wide(0x10, raw(volts, vs));
            self.put_wide(0x12, raw(amps, is));
            self.put_wide(0x14, raw(volts * amps, ps));
        } else {
            self.registers.insert(0x10, raw(volts, vs) as u16);
            self.registers.insert(0x11, raw(amps, is) as u16);
            self.put_wide(0x12, raw(volts * amps, ps));
        }
    }

    /// Answer one request, or stay silent as a real supply does when a
    /// request is damaged or meant for someone else.
    fn answer(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        if request.len() != 8 || !check(request) || request[0] != self.address {
            return None;
        }
        let word = |i: usize| u16::from_be_bytes([request[i], request[i + 1]]);
        let (register, value) = (word(2), word(4));
        let refuse = |code| Some(seal(vec![request[0], request[1] | 0x80, code]));
        match request[1] {
            0x03 => {
                self.update();
                let mut reply = vec![request[0], 0x03, (value * 2) as u8];
                for r in register..register + value {
                    match self.registers.get(&r) {
                        Some(v) => reply.extend(v.to_be_bytes()),
                        None => return refuse(2),
                    }
                }
                Some(seal(reply))
            }
            0x06 => {
                if !self.registers.contains_key(&register) || (0x02..=0x15).contains(&register) {
                    return refuse(2);
                }
                self.registers.insert(register, value);
                self.writes.push((register, value));
                match register {
                    0x01 => {
                        self.registers.insert(0x02, 0);
                    }
                    0x9999 => self.address = value as u8,
                    _ => {}
                }
                Some(request.to_vec())
            }
            _ => refuse(1),
        }
    }
}

/// Things that can go wrong on the wire, for tests.
#[derive(Default)]
pub struct Faults {
    /// Ignore this many requests.
    pub ignore: u32,
    /// Damage this many replies.
    pub corrupt: u32,
    /// Behave as if the cable had been pulled out.
    pub unplugged: bool,
}

pub struct SimLink {
    pub supply: Arc<Mutex<SimSupply>>,
    pub faults: Arc<Mutex<Faults>>,
    incoming: VecDeque<u8>,
    ready_at: Instant,
    latency: Duration,
}

impl SimLink {
    pub fn new(supply: SimSupply) -> Self {
        Self::shared(Arc::new(Mutex::new(supply)), Arc::default())
    }

    pub fn shared(supply: Arc<Mutex<SimSupply>>, faults: Arc<Mutex<Faults>>) -> Self {
        Self {
            supply,
            faults,
            incoming: VecDeque::new(),
            ready_at: Instant::now(),
            latency: Duration::ZERO,
        }
    }

    /// Add noise, and the delay of a 9600 baud line.
    pub fn realistic(mut self) -> Self {
        self.latency = Duration::from_millis(25);
        self.supply.lock().unwrap().noise = Some(0x1234_5678);
        self
    }

    fn check_cable(&self) -> io::Result<()> {
        if self.faults.lock().unwrap().unplugged {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        Ok(())
    }
}

impl Read for SimLink {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.check_cable()?;
        let wait = self.ready_at.saturating_duration_since(Instant::now());
        if self.incoming.is_empty() || !wait.is_zero() {
            std::thread::sleep(wait.clamp(Duration::from_millis(1), Duration::from_millis(10)));
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Hand bytes over in small pieces, as serial drivers do.
        let n = buffer.len().min(self.incoming.len()).min(3);
        for slot in &mut buffer[..n] {
            *slot = self.incoming.pop_front().unwrap();
        }
        Ok(n)
    }
}

impl Write for SimLink {
    fn write(&mut self, request: &[u8]) -> io::Result<usize> {
        self.check_cable()?;
        let mut faults = self.faults.lock().unwrap();
        if faults.ignore > 0 {
            faults.ignore -= 1;
        } else if let Some(mut reply) = self.supply.lock().unwrap().answer(request) {
            if faults.corrupt > 0 {
                faults.corrupt -= 1;
                reply[3] ^= 0x10;
            }
            self.incoming.extend(reply);
            self.ready_at = Instant::now() + self.latency;
        }
        Ok(request.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Link for SimLink {
    fn discard_input(&mut self) -> io::Result<()> {
        self.check_cable()?;
        self.incoming.clear();
        Ok(())
    }
}
