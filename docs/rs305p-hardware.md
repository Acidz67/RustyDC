# Inside an RS305P: the serial connection

Notes from one RS305P whose USB board had burnt out, made while fitting
[an ESP32 in its place](wifi-bridge.md). Other units and models may be wired
differently, so measure yours.

**There is mains voltage inside, and capacitors stay charged after you unplug
the supply.** Unplug it, let it discharge and check with a meter before you
touch anything. For a measurement that needs the supply on, fix the meter leads
in place while it is off, then keep your hands out.

## The USB board

A small board behind the USB socket turns the supply's internal serial line
into USB. It holds a CH340E USB chip and two 357T optocouplers (U2 and U3),
which keep the computer electrically separate from the supply.

On this unit F1, probably the fuse on the USB 5 V line, had burnt through and
charred the board around it. The computer saw nothing, although the supply
itself still worked. If yours looks like that, do not plug it into a computer
again.

## The four-wire plug

It joins the USB board to the main board, and is where a replacement connects.
The pads on the USB board are labelled. **Red is ground, not power.**

| Wire | Pad | Purpose | How we know |
|---|---|---|---|
| Blue | V | 5 V from the supply | Measured 5.013 V against red, nothing connected |
| Red | G | Ground | Checked with a meter |
| Black | T | Data out of the supply | The only one left; idles at 5 V against red |
| Yellow | R | Data into the supply | Pad R connects to pin 4 of optocoupler U3, on its output side |

The line runs at 9600 baud, 8 data bits, no parity, 1 stop bit. The protocol is
Modbus RTU, see the [README](../README.md#protocol).

## Isolation

Red measures 900 ohms to the output's negative terminal, and has no connection
to mains earth. So anything wired to this plug is connected to the supply's
output too. The optocouplers kept the computer clear of that. An ESP32 or a
plain USB serial board does not, which is why USB must not be connected to one
while it is wired in, unless it goes through a USB isolator.

## The other header

The main board also has a five-pin header labelled **V D C R G**, beside a
Nuvoton MS51PC0AE microcontroller. Going by the labels it is the chip's
programming header: power, data, clock, reset and ground. It is not a serial
port. Leave it alone, as driving those pins could reset the chip or erase it.

## Not known yet

- How much current the 5 V line can supply.
- Whether the supply reads a 3.3 V signal on yellow reliably.
- How strongly the supply drives black. This matters for the choice of
  resistors, see [the guide](wifi-bridge.md#check-the-black-wire).
