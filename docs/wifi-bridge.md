# Connecting over Wi-Fi with an ESP32

An ESP32 takes the place of the supply's USB board. It carries requests from
RustyDC to the supply's internal serial line, and the replies back.

**This has been tried on one RS305P so far.** With the wiring below and power
from the supply's own 5 V line, RustyDC connected and read its model, settings
and limits. Controlling the output, accuracy and long use have not been checked
yet. Yours may be wired differently, so measure it.
[What we found inside](rs305p-hardware.md) is written up separately.

## Safety

- There is mains voltage inside, and capacitors stay charged after you unplug
  the supply. Unplug it, let it discharge and check with a meter before you
  touch anything.
- **Never connect USB to the ESP32 while it is wired to the supply.** The
  original board isolated the computer from the supply. The ESP32 does not, so
  a USB cable would join the supply's internals to your computer.
- Fix the ESP32 where it cannot touch the metal case or anything on the mains
  side.

## 1. Load the firmware, before wiring anything

1. Install the [Arduino IDE](https://www.arduino.cc/en/software), and in its
   Boards Manager install **esp32** by Espressif, version 3 or later.
2. Open `firmware/rustydc_bridge/rustydc_bridge.ino`. On the `config.h` tab
   fill in your Wi-Fi name and password, and choose a bridge password of at
   least 12 characters. The ESP32 only uses 2.4 GHz Wi-Fi.
3. Connect the ESP32 by USB, choose your board (**WEMOS D1 MINI ESP32** for
   that one) and its port, and press Upload.
4. Open the Serial Monitor at 115200 baud. It should say `Ready at` and an
   address. If it cannot join your Wi-Fi, it says why and lists the networks
   it can see.
5. In RustyDC choose **Wi-Fi bridge (ESP32)**, enter the bridge password and
   press Connect. "The Wi-Fi side works" and a note that the supply did not
   answer is the right result at this point.

Then unplug the USB cable.

## 2. Wiring

These are the four wires of the plug that went to the USB board. The colours
are unusual: **red is ground**. [The hardware notes](rs305p-hardware.md) say how
each was worked out.

| Supply | ESP32 D1 Mini | Purpose |
|---|---|---|
| Blue (V) | VCC, the 5 V pin, **not 3V3** | Power |
| Yellow (R) | IO17 | Data into the supply |
| Black (T) | IO16, **through the resistors** | Data out of the supply |
| Red (G) | GND | Ground |

ESP32 pins only stand 3.3 V and black carries 5 V, so two resistors bring it
down: 1k in line with the black wire, and 2k from IO16 to GND. Do not swap them.

![Circuit: blue to VCC, yellow to IO17, black through 1k to IO16 with 2k from IO16 to GND, red to GND](esp32-circuit.svg)

On the D1 Mini, IO16 and GND are neighbours, so the 2k fits across those two
holes. Solder the 1k into the black wire near the board and cover it with
heatshrink.

![Board: inner row on the right, counting from the antenna, hole 5 yellow, 6 black through the 1k, 7 red, 8 blue, with the 2k across 6 and 7](esp32-board.svg)

Boards differ, so go by the labels on the underside. Before applying power,
check that VCC, GND, IO16 and their neighbours do not beep to each other. Other
pins can be set in `config.h`.

### Check the black wire

Do this before IO16 is connected to anything. Join the two resistors to black
and red only, turn the supply on, and measure the point where they meet, against
red. It should be **about 3.3 V**.

If it is lower, the resistors are loading the supply's output. Use 10k in place
of the 1k and 20k in place of the 2k, and measure again.

On the RS305P we measured, the 1k and 2k gave about 2.7 V. An ESP32 needs at
least 2.5 V to be sure of a high signal, so that works with little to spare.
By calculation 10k and 20k should give about 3.3 V there.

### If the supply does not react

It may not accept 3.3 V on yellow as a signal. A small two-way level shifter
module (the common kind based on the BSS138) then takes the place of the
resistors and handles both data wires: blue to HV, the ESP32's 3V3 to LV, red
and GND to GND, black to HV1 with LV1 to IO16, and yellow to HV2 with LV2 to
IO17.

## 3. Power

The 5 V line was only made to run part of the USB board, and we have not
measured how much it can give. An ESP32 needs roughly 100 to 200 mA, with short
peaks of up to about 500 mA. Before relying on it, find the regulator that
makes the 5 V and look up its rating.

- Put a capacitor of about 470 µF, 10 V or more, across 5V and GND at the
  ESP32, the right way round, to cover the peaks.
- The first time, check that blue stays above 4.75 V with the ESP32 running,
  that the regulator does not get too hot, and that the supply's own readings
  have not shifted.
- If any of that fails, leave blue off the ESP32's 5V pin and power it from
  its own isolated 5 V adapter. If you use a level shifter, blue still goes to
  its HV pin.

## 4. First try

1. Leave nothing connected to the supply's output.
2. Connect in RustyDC and compare the readings with the supply's display.
3. Close the case and check it still connects. The metal weakens Wi-Fi, so keep
   the ESP32's antenna end near a plastic part or an opening. If the signal is
   too weak, use an ESP32 with a socket for an outside antenna.

If RustyDC says the Wi-Fi side works but the supply does not answer, check the
two data wires first.

## Updating the firmware

Use Wi-Fi: in the Arduino IDE, choose the `rustydc` network port under Tools,
Port, press Upload, and enter the bridge password. The supply keeps its settings
meanwhile, output included. If an update goes wrong, unplug the supply and
disconnect the ESP32 from it before you use USB.

## Who can control the supply

Anyone on your network who has the bridge password. RustyDC proves it knows
the password without sending it, but the readings and commands after that are
not encrypted. Use it on a home network you trust, and do not forward its port
from the internet. RustyDC keeps the password in its settings file as plain
text, so do not reuse one that matters.

If Wi-Fi drops, the supply carries on with its last settings. RustyDC cannot
turn the output off until it reconnects, so use the button on the supply.
