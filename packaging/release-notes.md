Control for Rockseed and related programmable bench supplies.

| System | Download |
|---|---|
| Windows | `RustyDC.exe`, run it directly |
| Linux (x86-64) | `RustyDC-linux-x86_64.tar.gz`, unpack and run `rustydc` |
| macOS 11 or later | `RustyDC-macos.zip`, unzip and open |

The programs are not signed, so Windows and macOS warn the first time. See
[Installing](https://github.com/Acidz67/RustyDC#installing) for how to allow
it, and for the CH340 driver and Linux port permissions.

**Barely tested on real supplies**: so far it has only read from one RS305P over
Wi-Fi, and the rest was tested on a simulated one. For the first try,
leave nothing connected to the output and compare the readings with the
supply's own display.
