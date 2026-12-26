# RustyDC

Control a programmable bench power supply from Windows, Linux or macOS.

A fast, small desktop app written in Rust, for Rockseed and other
eTommens-made supplies. It needs nothing else installed.

![Live readings and charts while a program runs](docs/chart.png)

## What it does

- Shows voltage, current and power live, ten times a second by default.
- Sets the voltage and current limit, turns the output on and off, and sets the
  over-voltage, over-current and over-power limits.
- Runs timed programs: fixed steps, or constant power by varying voltage or
  current.
- Edits the presets stored in the supply (M1 to M6), and lets you name them.
- Records to CSV files, and opens them again with averages, mAh and Wh.
- Shows live volts and amps in OBS Studio.
- Reconnects by itself if the cable is pulled out.
- Connects over Wi-Fi, if you fit an ESP32 in place of the supply's USB board.

Choose **Simulated RS305P** in the port list to try it without a supply.

## Screenshots

These use the built-in simulated supply.

**Program**: steps with fixed settings, or a power to hold.

![A five-step program running](docs/program.png)

**Presets**: M1 to M6 as stored in the supply, with your own names.

![Six presets, four of them named](docs/presets.png)

**Recordings**: open a CSV recording to see it with its averages, mAh and Wh.

![A recording with its statistics](docs/recordings.png)

## Showing the readings in OBS Studio

1. In RustyDC, open the **OBS** tab and turn on the OBS source.
2. In OBS, under Sources, press **+** and choose **Browser**.
3. Paste the address from RustyDC into **URL**, and set the width to 700 and
   the height to 120.

![The volts and amps as OBS shows them](docs/overlay.png)

![The OBS tab](docs/obs.png)

The background is transparent. Power and a dark panel can be turned on in
RustyDC. OBS has to run on the same computer, and RustyDC has to stay open. The
page only shows readings: nothing can control the supply through it.

## Connecting over Wi-Fi

An ESP32 inside the supply can stand in for its USB board. Load the firmware
from `firmware/rustydc_bridge`, choose **Wi-Fi bridge (ESP32)** in the port
list, and enter the bridge's password. [The guide](docs/wifi-bridge.md) covers
the wiring, power and safety, and
[these notes](docs/rs305p-hardware.md) describe the RS305P's serial connection.

## Supported supplies

The supply reports its own
model and the program takes its limits from that.

| Class | Set voltage and current | Protection limits | Presets |
|---|---|---|---|
| KP, such as RS305P, RS310P and RS605P | yes | yes | yes |
| DP, KC | yes | no | yes |
| SP (5-digit) | yes | no | no |
| K3, D3, KF, DF | no | yes | no |
| KM | no | no | yes |

A model that is not in the table is monitored but not controlled.

So far it has connected to one real supply, an RS305P over Wi-Fi, and read its
model, settings and limits. Everything else has only been tested on a simulated
one.

## Installing

Download the newest version from
[Releases](https://github.com/Acidz67/RustyDC/releases/latest).

- **Windows**: run `RustyDC.exe`. If no port appears when the supply is plugged
  in, install the CH340 driver from WCH. The program is not signed, so Windows
  may warn you the first time: choose More info, then Run anyway.
- **Linux**: unpack and run `rustydc`. If the port cannot be opened, run
  `sudo usermod -aG dialout $USER` (the group is `uucp` on Arch), then log out
  and back in.
- **macOS**: unzip and open RustyDC. It is not signed with an Apple developer
  account, so the first time macOS will refuse; allow it in System Settings,
  Privacy & Security.

Recordings, saved charts and logs go in a `RustyDC` folder in your Documents.

## Building

Install Rust 1.95 or later, and on Linux `libudev-dev` and `pkg-config`. Then:

```
cargo run --release
cargo test
```

To publish a new version, raise `version` in `Cargo.toml` and push to `main`.
GitHub builds all three programs and adds them to Releases.

## Good to know

- Each window controls one supply. Open the app again for a second one.
- Programs cannot go above the supply's rating or the limits of the step.
- Closing the window while the output is on asks whether to turn it off.

## Protocol

Modbus RTU at 9600 baud, 8 data bits, no parity, 1 stop bit, using only
function 03 (read) and 06 (write one register). The register map is in
`src/device.rs`. How it travels over Wi-Fi is described at the top of
`firmware/rustydc_bridge/rustydc_bridge.ino`.
