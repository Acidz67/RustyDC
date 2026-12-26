# ESP32 mount for the RS305P

A 3D printed holder that puts an ESP32 D1 mini inside the supply, where the
original USB board sat. It uses the same two screw holes in the rear panel. The
antenna end sits behind the panel opening, because the metal case blocks Wi-Fi.

> **This is an untested draft.** It has not been printed or test fitted, and
> some sizes below are assumed. Measure your own supply and boards first.

![The mount with its cover on](assembled.png)

![Inside: the ESP32, with the level shifter bay beside it](open.png)

## Safety

This goes inside a mains-powered supply.

- Unplug it and let the large capacitors discharge before you reach in.
- Keep the mount and its wires well clear of the heatsink, the large capacitors
  and the mains wiring. These gaps have not been measured.
- Have someone qualified check the finished work before you power it up.

## Files

| File | Use |
|---|---|
| `esp32-mount.3mf` | Both parts laid out to print |
| `mount.stl`, `cover.stl` | The same parts one by one, print side down |
| `mount.step`, `cover.step` | For editing in most CAD programs |
| `source/` | The original model, in Partdown. `main.asm` is the whole assembly |

`source/` also has simple stand-ins for the boards, panel, screws and nuts. They
are only there to check the fit.

## Sizes to check

| Size | Value used | Where it comes from |
|---|---|---|
| ESP32 board, without the USB socket | 39 x 31.4 mm | **Assumed** from usual listings |
| ESP32 board thickness | 1.6 mm | **Assumed** |
| Panel screw holes, centre to centre | 25 mm | **Assumed** from photos. The slots allow 1 mm either way at each screw |
| Panel thickness | 1 mm | **Assumed** |
| Level shifter | 16 x 13.5 mm | **Assumed**, a typical 4-channel module |
| Gap from the screw hole centres to the fan frame | more than 9.1 mm | Needed by the mount, **not measured** |
| Free depth behind the panel | 55 mm, plus room for the wires | Needed by the mount, **not measured** |
| Free height | 52 mm | Needed by the mount, **not measured** |

Allow up to 4 mm below the ESP32 and 5.5 mm above it, so solder the wires
straight to the board. There is no room for pin headers.

To change a size, edit the `param` lines in `source/`: board sizes are in
`esp32.part` and `shifter.part`, and the panel hole spacing is in `mount.part`.

## Printing

- **Material:** PETG, ASA or ABS. Not PLA, because it is warm inside the supply.
- **Settings:** 4 walls and 40% infill.
- **Supports:** none, printed the way the files are laid out.
- **Amount:** about 16 g for both parts.

## Fixings

- 2 nylon M3 x 6 mm pan head screws and 2 nylon M3 nuts. Nylon keeps metal away
  from the antenna. Longer screws hit the plastic behind the nut.
- 2 cable ties, up to 3 mm wide, to hold the cover on. The usual 2.5 mm ones fit.
- 1 small cable tie, also 2.5 mm wide, to hold the wires.

## Fitting

1. Slide a nut into the slot at each end of the plate.
2. Lay the ESP32 in the tray with its parts facing up and its antenna toward the
   plate. It rests on two pads beside the antenna and two beside the USB socket.
3. If you use a level shifter, lay it in the smaller bay. Otherwise leave the bay
   empty.
4. Run the wires out of the back and tie them to the tongue, so that a tug does
   not reach the solder.
5. Put the cover on and fasten it with a cable tie in each pair of grooves.
6. Hold the plate against the inside of the rear panel and fit the two screws
   from outside.
