//! Finding and opening serial ports.

use crate::modbus::Link;
use crate::sim::{SimLink, SimSupply};
use serialport::{SerialPortType, UsbPortInfo};
use std::io;
use std::time::Duration;

/// The name of the built-in simulated supply in the port list.
pub const SIMULATOR: &str = "simulator";

/// The entry for a supply reached over Wi-Fi in the port list.
pub const WIFI: &str = "wifi";

/// WCH, maker of the CH340 and CH341 USB serial chips.
const WCH: u16 = 0x1A86;

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub name: String,
    pub label: String,
    /// Looks like the USB adapter these supplies use.
    pub likely: bool,
}

pub fn list() -> Vec<Port> {
    let mut ports: Vec<Port> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        // macOS lists every port twice; the tty form blocks waiting for carrier.
        .filter(|p| !(cfg!(target_os = "macos") && p.port_name.starts_with("/dev/tty.")))
        // Linux lists built-in ports that usually do not physically exist.
        .filter(|p| {
            !(cfg!(target_os = "linux")
                && p.port_name.starts_with("/dev/ttyS")
                && !matches!(p.port_type, SerialPortType::UsbPort(_)))
        })
        .map(|p| describe(p.port_name, p.port_type))
        .collect();
    ports.sort_by(|a, b| b.likely.cmp(&a.likely).then_with(|| a.name.cmp(&b.name)));
    ports.push(Port {
        name: WIFI.into(),
        label: "Wi-Fi bridge (ESP32)".into(),
        likely: false,
    });
    ports.push(Port {
        name: SIMULATOR.into(),
        label: "Simulated RS305P (no hardware)".into(),
        likely: false,
    });
    ports
}

fn describe(name: String, kind: SerialPortType) -> Port {
    match kind {
        SerialPortType::UsbPort(UsbPortInfo { vid, product, .. }) => {
            let likely = vid == WCH;
            let what = if likely {
                "CH340 USB serial".into()
            } else {
                product.unwrap_or_else(|| "USB serial".into())
            };
            Port {
                label: format!("{name}  {what}"),
                name,
                likely,
            }
        }
        _ => Port {
            label: name.clone(),
            name,
            likely: false,
        },
    }
}

pub fn open(name: &str, baud: u32) -> io::Result<Box<dyn Link>> {
    if name == SIMULATOR {
        return Ok(Box::new(SimLink::new(SimSupply::rs305p()).realistic()));
    }
    let port = serialport::new(name, baud)
        .timeout(Duration::from_millis(20))
        .open()
        .map_err(io::Error::from)?;
    Ok(Box::new(port))
}

/// What to tell someone whose port would not open.
pub fn explain_open_error(name: &str, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied if cfg!(target_os = "linux") => format!(
            "No permission to use {name}. Run \"sudo usermod -aG dialout $USER\" \
             (the group is \"uucp\" on Arch), then log out and back in."
        ),
        io::ErrorKind::PermissionDenied => {
            format!("{name} is in use by another program. Close it and try again.")
        }
        io::ErrorKind::NotFound => {
            format!("{name} was not found. Check the USB cable, then refresh the list.")
        }
        _ => format!("Could not open {name}: {error}"),
    }
}
