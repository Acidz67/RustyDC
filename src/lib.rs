//! RustyDC: control of programmable bench power supplies over Modbus RTU.
//!
//! The library holds everything that does not draw to the screen, so that it
//! can be tested without a window or a real supply.

pub mod bridge;
pub mod device;
pub mod log;
pub mod modbus;
pub mod overlay;
pub mod ports;
pub mod program;
pub mod record;
pub mod sim;
pub mod worker;
