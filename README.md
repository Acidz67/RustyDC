# PowerDC

Control a programmable bench power supply from Windows, Linux or macOS.

This is a new program in Rust that replaces the PowerDC software supplied with
Rockseed and other eTommens-made supplies. It speaks the same protocol.

![The PowerDC window](docs/screenshot.png)

## What it does

- Shows voltage, current and power live, ten times a second by default.
- Sets the voltage and current limit, turns the output on and off, and sets the
  over-voltage, over-current and over-power limits.
- Runs timed programs: fixed steps, or constant power by varying voltage or
  current.
- Edits the presets stored in the supply (M1 to M6).
- Records to CSV files, and opens them again with averages, mAh and Wh.
- Reconnects by itself if the cable is pulled out.

Choose **Simulated RS305P** in the port list to try it without a supply.

## Supported supplies

The model tables come from the original software. The supply reports its own
model and the program takes its limits from that.

| Class | Set voltage and current | Protection limits | Presets |
|---|---|---|---|
| KP, such as RS305P, RS310P and RS605P | yes | yes | yes |
| DP, KC | yes | no | yes |
| SP (5-digit) | yes | no | no |
| K3, D3, KF, DF | no | yes | no |
| KM | no | no | yes |

A model that is not in the table is monitored but not controlled.

So far this has only been tested against a simulated supply, not a real one.

## Installing

Download the newest version from
[Releases](https://github.com/Acidz67/RustyDC/releases/latest).

- **Windows**: run `PowerDC.exe`. If no port appears when the supply is plugged
  in, install the CH340 driver from WCH. The program is not signed, so Windows
  may warn you the first time: choose More info, then Run anyway.
- **Linux**: unpack and run `powerdc`. If the port cannot be opened, run
  `sudo usermod -aG dialout $USER` (the group is `uucp` on Arch), then log out
  and back in.
- **macOS**: unzip and open PowerDC. It is not signed with an Apple developer
  account, so the first time macOS will refuse; allow it in System Settings,
  Privacy & Security.

Recordings, saved charts and logs go in a `PowerDC` folder in your Documents.

## Building

Install Rust 1.95 or later, and on Linux `libudev-dev` and `pkg-config`. Then:

```
cargo run --release
cargo test
```

To publish a new version, raise `version` in `Cargo.toml` and push to `main`.
GitHub builds all three programs and adds them to Releases.

## Differences from the original

- One supply per window. Open the program again for a second supply.
- Set values are rounded. The original cut them short, so 0.29 V could be sent
  as 0.28 V.
- Programs cannot go above the supply's rating or the limits of the step.
- Model 1003 is limited to 3 A. The original table said 5 A, against its own
  naming scheme.
- Recordings are CSV files, not a database. Old recordings are not imported,
  and old files are not deleted automatically.

## Protocol

Modbus RTU at 9600 baud, 8 data bits, no parity, 1 stop bit, using only
function 03 (read) and 06 (write one register). The register map is in
`src/device.rs`.
