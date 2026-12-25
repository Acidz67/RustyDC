//! What each supply can do, and how its registers are laid out.
//!
//! The tables come from the original software's Rules.XML,
//! DevicesClassInfo.XML and ShortCutKey.XML.

use crate::modbus::{Client, Error, Result};
use serde::{Deserialize, Serialize};

const OUTPUT: u16 = 0x0001;
const PROTECTION_STATE: u16 = 0x0002;
const MODEL: u16 = 0x0003;
const CLASS: u16 = 0x0004;
const DECIMALS: u16 = 0x0005;
const BUZZER: u16 = 0x8804;
const ADDRESS: u16 = 0x9999;
const PRESETS: u16 = 0x1000;
const PRESET_STRIDE: u16 = 0x10;

pub const PRESET_COUNT: usize = 6;
pub const PRESET_MAX_SECONDS: u16 = 9999;
/// Addresses the original software accepts.
pub const ADDRESS_RANGE: std::ops::RangeInclusive<u8> = 1..=250;

/// A value held in one register, or in two with the high half first.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Field {
    register: u16,
    wide: bool,
}

const fn narrow(register: u16) -> Field {
    Field {
        register,
        wide: false,
    }
}

const fn wide(register: u16) -> Field {
    Field {
        register,
        wide: true,
    }
}

impl Field {
    fn max(self) -> u32 {
        if self.wide {
            u32::MAX
        } else {
            u32::from(u16::MAX)
        }
    }
}

#[derive(Debug)]
struct Map {
    /// Voltage, current and power sit next to each other and are read at once.
    voltage: Field,
    current: Field,
    power: Field,
    set_voltage: Field,
    set_current: Field,
}

const STANDARD: Map = Map {
    voltage: narrow(0x10),
    current: narrow(0x11),
    power: wide(0x12),
    set_voltage: narrow(0x30),
    set_current: narrow(0x31),
};

const FIVE_DIGIT: Map = Map {
    voltage: wide(0x10),
    current: wide(0x12),
    power: wide(0x14),
    set_voltage: wide(0x20),
    set_current: wide(0x22),
};

const OVP: Field = narrow(0x20);
const OCP: Field = narrow(0x21);
const OPP: Field = wide(0x22);

#[derive(Debug)]
pub struct Class {
    pub id: [u8; 2],
    pub name: &'static str,
    map: &'static Map,
    /// Voltage and current can be set over the wire.
    pub programmable: bool,
    /// Protection limits can be read and set over the wire.
    pub protection: bool,
    /// The supply stores presets M1 to M6.
    pub presets: bool,
}

const fn class(
    id: &[u8; 2],
    name: &'static str,
    map: &'static Map,
    programmable: bool,
    protection: bool,
    presets: bool,
) -> Class {
    Class {
        id: *id,
        name,
        map,
        programmable,
        protection,
        presets,
    }
}

/// The original software hides protection limits on every programmable class.
/// They are offered here for KP because the sigrok project found the registers
/// readable and writable on that class, which is the one the RS305P reports.
static CLASSES: [Class; 9] = [
    class(
        b"K3",
        "3-digit switching supply",
        &STANDARD,
        false,
        true,
        false,
    ),
    class(
        b"D3",
        "3-digit linear supply",
        &STANDARD,
        false,
        true,
        false,
    ),
    class(
        b"KF",
        "4-digit switching supply",
        &STANDARD,
        false,
        true,
        false,
    ),
    class(
        b"DF",
        "4-digit linear supply",
        &STANDARD,
        false,
        true,
        false,
    ),
    class(
        b"KP",
        "4-digit programmable switching supply",
        &STANDARD,
        true,
        true,
        true,
    ),
    class(
        b"DP",
        "4-digit programmable linear supply",
        &STANDARD,
        true,
        false,
        true,
    ),
    class(
        b"SP",
        "5-digit programmable supply",
        &FIVE_DIGIT,
        true,
        false,
        false,
    ),
    class(
        b"KM",
        "4-digit high-power switching supply",
        &STANDARD,
        false,
        false,
        true,
    ),
    class(
        b"KC",
        "4-digit high-power programmable supply",
        &STANDARD,
        true,
        false,
        true,
    ),
];

/// Used when a supply reports a class nobody has described: measurements only.
static UNKNOWN_CLASS: Class = class(
    b"??",
    "unrecognised supply, monitoring only",
    &STANDARD,
    false,
    false,
    false,
);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub voltage: f64,
    pub current: f64,
    pub power: f64,
}

/// Model number, volts, amps, watts.
///
/// The original table lists model 1003 at 5 A. Its own naming scheme and the
/// published specification both say 3 A, so the safer figure is used here.
static MODELS: [(u16, u16, u16, u16); 26] = [
    (303, 30, 3, 90),
    (305, 30, 5, 150),
    (603, 60, 3, 180),
    (605, 60, 5, 300),
    (1003, 100, 3, 300),
    (1005, 100, 5, 500),
    (1501, 150, 1, 150),
    (1502, 150, 2, 300),
    (1505, 150, 5, 750),
    (1520, 15, 20, 300),
    (1560, 15, 60, 900),
    (2020, 20, 20, 400),
    (2050, 20, 50, 1000),
    (2205, 220, 5, 1100),
    (3010, 30, 10, 300),
    (3020, 30, 20, 600),
    (3030, 30, 30, 900),
    (3050, 30, 50, 1500),
    (3060, 30, 60, 1800),
    (5020, 50, 20, 1000),
    (5030, 50, 30, 1500),
    (6010, 60, 10, 600),
    (6015, 60, 15, 900),
    (6020, 60, 20, 1200),
    (6030, 60, 30, 1800),
    (10010, 100, 10, 1000),
];

fn limits_for(model: u16) -> Option<Limits> {
    MODELS
        .iter()
        .find(|m| m.0 == model)
        .map(|&(_, v, a, w)| Limits {
            voltage: v.into(),
            current: a.into(),
            power: w.into(),
        })
}

/// Digits after the decimal point for each quantity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decimals {
    pub voltage: u8,
    pub current: u8,
    pub power: u8,
}

impl Decimals {
    fn from_register(raw: u16) -> Option<Self> {
        let d = Self {
            voltage: (raw >> 8) as u8,
            current: (raw >> 4 & 0xF) as u8,
            power: (raw & 0xF) as u8,
        };
        (d.voltage <= 6 && d.current <= 6 && d.power <= 6).then_some(d)
    }
}

fn to_value(raw: u32, decimals: u8) -> f64 {
    f64::from(raw) / 10f64.powi(decimals.into())
}

/// Rounds to the nearest step. The original truncated, so that 0.29 V was
/// sent as 0.28 V.
fn to_raw(value: f64, decimals: u8) -> u32 {
    (value * 10f64.powi(decimals.into())).round() as u32
}

#[derive(Clone, Debug)]
pub struct Identity {
    pub class_id: String,
    pub class: &'static Class,
    pub model: u16,
    /// Absent when the model number is not in the table. The supply is then
    /// only monitored, because nothing says what is safe to ask of it.
    pub limits: Option<Limits>,
    pub decimals: Decimals,
}

impl Identity {
    pub fn can_set(&self) -> bool {
        self.class.programmable && self.limits.is_some()
    }

    pub fn can_protect(&self) -> bool {
        self.class.protection && self.limits.is_some()
    }

    pub fn has_presets(&self) -> bool {
        self.class.presets && self.limits.is_some()
    }

    pub fn title(&self) -> String {
        match (&self.class.id, self.model) {
            (b"KP", 305 | 3010 | 605) => format!("RS{}P", self.model),
            _ => format!("Model {}", self.model),
        }
    }

    pub fn rating(&self) -> String {
        match self.limits {
            Some(l) => format!("{} V, {} A, {} W", l.voltage, l.current, l.power),
            None => "rating unknown".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measurement {
    pub voltage: f64,
    pub current: f64,
    pub power: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Setpoints {
    pub voltage: f64,
    pub current: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Protection {
    pub voltage: f64,
    pub current: f64,
    pub power: f64,
}

/// Protections that have tripped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tripped(pub u16);

impl Tripped {
    pub fn describe(self) -> Option<String> {
        let names = [
            "over-voltage",
            "over-current",
            "over-power",
            "over-temperature",
            "short-circuit",
        ];
        let active: Vec<_> = names
            .iter()
            .enumerate()
            .filter(|(bit, _)| self.0 & (1 << bit) != 0)
            .map(|(_, name)| *name)
            .collect();
        (!active.is_empty()).then(|| active.join(" and "))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub voltage: f64,
    pub current: f64,
    pub seconds: u16,
    pub enabled: bool,
}

/// Why a request was not carried out.
#[derive(Debug)]
pub enum Fault {
    Wire(Error),
    Rejected(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::Wire(e) => e.fmt(f),
            Fault::Rejected(why) => f.write_str(why),
        }
    }
}

impl From<Error> for Fault {
    fn from(e: Error) -> Self {
        Fault::Wire(e)
    }
}

fn unsupported() -> Fault {
    Fault::Rejected("this supply does not support that".into())
}

fn in_range(what: &str, value: f64, max: f64, unit: &str) -> std::result::Result<(), Fault> {
    if value.is_finite() && (0.0..=max).contains(&value) {
        Ok(())
    } else {
        Err(Fault::Rejected(format!(
            "{what} must be between 0 and {max} {unit}"
        )))
    }
}

/// An identified supply on an open connection.
pub struct Supply {
    client: Client,
    pub identity: Identity,
}

impl Supply {
    /// Ask the supply what it is. Nothing is written to it.
    pub fn identify(mut client: Client) -> Result<Self> {
        let one = |client: &mut Client, register| client.read(register, 1).map(|r| r[0]);
        let decimals = Decimals::from_register(one(&mut client, DECIMALS)?).ok_or(
            Error::BadReply("impossible decimal places, is this the right port?"),
        )?;
        let class_raw = one(&mut client, CLASS)?.to_be_bytes();
        let model = one(&mut client, MODEL)?;
        let class = CLASSES
            .iter()
            .find(|c| c.id == class_raw)
            .unwrap_or(&UNKNOWN_CLASS);
        let identity = Identity {
            class_id: String::from_utf8_lossy(&class_raw).into_owned(),
            class,
            model,
            limits: limits_for(model),
            decimals,
        };
        Ok(Self { client, identity })
    }

    fn decode(raw: &[u16], field: Field) -> u32 {
        if field.wide {
            u32::from(raw[0]) << 16 | u32::from(raw[1])
        } else {
            u32::from(raw[0])
        }
    }

    fn read_field(&mut self, field: Field) -> Result<u32> {
        let raw = self
            .client
            .poll(field.register, 1 + u16::from(field.wide))?;
        Ok(Self::decode(&raw, field))
    }

    fn write_field(
        &mut self,
        field: Field,
        value: f64,
        decimals: u8,
    ) -> std::result::Result<(), Fault> {
        let raw = to_raw(value, decimals);
        if raw > field.max() {
            return Err(Fault::Rejected(
                "that value is too large for the supply".into(),
            ));
        }
        if field.wide {
            self.client.write(field.register, (raw >> 16) as u16)?;
            self.client.write(field.register + 1, raw as u16)?;
        } else {
            self.client.write(field.register, raw as u16)?;
        }
        Ok(())
    }

    pub fn measure(&mut self) -> Result<Measurement> {
        let map = self.identity.class.map;
        let start = map.voltage.register;
        let count = map.power.register + 2 - start;
        let raw = self.client.poll(start, count)?;
        let get = |f: Field| Self::decode(&raw[usize::from(f.register - start)..], f);
        let d = self.identity.decimals;
        Ok(Measurement {
            voltage: to_value(get(map.voltage), d.voltage),
            current: to_value(get(map.current), d.current),
            power: to_value(get(map.power), d.power),
        })
    }

    pub fn output(&mut self) -> Result<bool> {
        Ok(self.client.poll(OUTPUT, 1)?[0] != 0)
    }

    pub fn set_output(&mut self, on: bool) -> Result<()> {
        self.client.write(OUTPUT, on.into())
    }

    pub fn tripped(&mut self) -> Result<Tripped> {
        Ok(Tripped(self.client.poll(PROTECTION_STATE, 1)?[0]))
    }

    pub fn setpoints(&mut self) -> Result<Setpoints> {
        let map = self.identity.class.map;
        let d = self.identity.decimals;
        Ok(Setpoints {
            voltage: to_value(self.read_field(map.set_voltage)?, d.voltage),
            current: to_value(self.read_field(map.set_current)?, d.current),
        })
    }

    fn settable(&self) -> std::result::Result<Limits, Fault> {
        match self.identity.limits {
            Some(limits) if self.identity.class.programmable => Ok(limits),
            _ => Err(unsupported()),
        }
    }

    pub fn set_voltage(&mut self, volts: f64) -> std::result::Result<(), Fault> {
        in_range("Voltage", volts, self.settable()?.voltage, "V")?;
        let field = self.identity.class.map.set_voltage;
        self.write_field(field, volts, self.identity.decimals.voltage)
    }

    pub fn set_current(&mut self, amps: f64) -> std::result::Result<(), Fault> {
        in_range("Current", amps, self.settable()?.current, "A")?;
        let field = self.identity.class.map.set_current;
        self.write_field(field, amps, self.identity.decimals.current)
    }

    pub fn protection(&mut self) -> std::result::Result<Protection, Fault> {
        if !self.identity.can_protect() {
            return Err(unsupported());
        }
        let d = self.identity.decimals;
        Ok(Protection {
            voltage: to_value(self.read_field(OVP)?, d.voltage),
            current: to_value(self.read_field(OCP)?, d.current),
            power: to_value(self.read_field(OPP)?, d.power),
        })
    }

    /// Protection limits may sit a little above the rating, since supplies
    /// ship that way, so up to 10 percent over is accepted.
    pub fn set_protection(&mut self, new: Protection) -> std::result::Result<(), Fault> {
        let old = self.protection()?;
        let limits = self.identity.limits.ok_or_else(unsupported)?;
        let d = self.identity.decimals;
        in_range("Over-voltage limit", new.voltage, limits.voltage * 1.1, "V")?;
        in_range("Over-current limit", new.current, limits.current * 1.1, "A")?;
        in_range("Over-power limit", new.power, limits.power * 1.1, "W")?;
        for (field, new, old, decimals) in [
            (OVP, new.voltage, old.voltage, d.voltage),
            (OCP, new.current, old.current, d.current),
            (OPP, new.power, old.power, d.power),
        ] {
            if to_raw(new, decimals) != to_raw(old, decimals) {
                self.write_field(field, new, decimals)?;
            }
        }
        Ok(())
    }

    pub fn presets(&mut self) -> std::result::Result<[Preset; PRESET_COUNT], Fault> {
        if !self.identity.has_presets() {
            return Err(unsupported());
        }
        let d = self.identity.decimals;
        let mut presets = [Preset::default(); PRESET_COUNT];
        for (i, preset) in presets.iter_mut().enumerate() {
            let base = PRESETS + i as u16 * PRESET_STRIDE;
            // One register at a time, as the original does.
            let mut get = |offset| self.client.read(base + offset, 1).map(|r| r[0]);
            *preset = Preset {
                voltage: to_value(get(0)?.into(), d.voltage),
                current: to_value(get(1)?.into(), d.current),
                seconds: get(2)?,
                enabled: get(3)? != 0,
            };
        }
        Ok(presets)
    }

    pub fn write_preset(&mut self, index: usize, p: Preset) -> std::result::Result<(), Fault> {
        let limits = match self.identity.limits {
            Some(limits) if self.identity.class.presets && index < PRESET_COUNT => limits,
            _ => return Err(unsupported()),
        };
        in_range("Voltage", p.voltage, limits.voltage, "V")?;
        in_range("Current", p.current, limits.current, "A")?;
        in_range("Time", p.seconds.into(), PRESET_MAX_SECONDS.into(), "s")?;
        let base = PRESETS + index as u16 * PRESET_STRIDE;
        let d = self.identity.decimals;
        self.write_field(narrow(base), p.voltage, d.voltage)?;
        self.write_field(narrow(base + 1), p.current, d.current)?;
        self.client.write(base + 2, p.seconds)?;
        self.client.write(base + 3, p.enabled.into())?;
        Ok(())
    }

    pub fn set_buzzer(&mut self, on: bool) -> Result<()> {
        self.client.write(BUZZER, on.into())
    }

    /// Give the supply a new address and use it from here on.
    pub fn set_address(&mut self, address: u8) -> std::result::Result<(), Fault> {
        if !ADDRESS_RANGE.contains(&address) {
            return Err(Fault::Rejected(
                "the address must be between 1 and 250".into(),
            ));
        }
        self.client.write(ADDRESS, address.into())?;
        self.client.address = address;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_register() {
        let d = Decimals::from_register(0x0233).unwrap();
        assert_eq!((d.voltage, d.current, d.power), (2, 3, 3));
        assert!(Decimals::from_register(0xFFFF).is_none());
    }

    #[test]
    fn values_are_rounded_not_truncated() {
        assert_eq!(to_raw(0.29, 2), 29);
        assert_eq!(to_raw(3.0, 2), 300);
        for raw in 0..=30_000 {
            assert_eq!(to_raw(to_value(raw, 2), 2), raw);
            assert_eq!(to_raw(to_value(raw, 3), 3), raw);
        }
    }

    #[test]
    fn trip_bits() {
        assert_eq!(Tripped(0).describe(), None);
        assert_eq!(
            Tripped(0b101).describe().unwrap(),
            "over-voltage and over-power"
        );
    }
}
