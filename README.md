# rgb

Command-line control for PC lighting, with usage and temperature displays. No admin rights or
drivers needed, except for CPU and motherboard temperatures.

Run `rgb` on its own for the interactive view. It lists each module and its zones;
pick one, or "All modules" to keep everything in sync, choose an effect and
colours, and press Enter. The available keys are shown at the bottom.

At the top are bars for CPU, GPU, RAM and VRAM usage, with the lowest and highest
values since the program started. With several graphics cards, the one with the most
memory of its own is shown.

At the bottom are the current, lowest and highest temperatures since the program
started. Right-click one (or press Enter on it) to hide it or to set its thresholds
and colours; tick "show hidden" (or press `h`) to get hidden ones back. By default a
temperature is green below 40 °C, yellow below 60 °C and red from there up. These
choices are kept in `%APPDATA%\rgb\temperatures.txt`, or the file named by
`RGB_CONFIG`. While the view is open, hold Shift to select text with the mouse.

The same things work as commands:

```
rgb list                            what is connected and what it is doing
rgb set red                         everything red
rgb set ff6400 jrainbow1            one zone, hex colour
rgb set blue --brightness 50
rgb effect rainbow-wave
rgb effect breathing jrainbow2 --color purple --speed low
rgb off
rgb backup my.bin / rgb restore my.bin
```

Changes last until power-off. Add `--save` to `set`, `off` or `effect` to keep
them; this writes to the board's flash, so don't use it in scripts or loops.

## Build

`cargo build --release` gives `target/release/rgb.exe`. It builds with the
`x86_64-pc-windows-gnu` toolchain alone. That toolchain's `dlltool` is
incomplete, so dependencies that use `windows-sys` (such as `hidapi`) won't
build unless you switch to the MSVC toolchain and C++ Build Tools. This is also why
`rgb-cli` pins `parking_lot`.

## Layout

| Crate | Purpose |
|---|---|
| `rgb-core` | Colours, effects, and the `Backend` and `Device` traits |
| `rgb-hid` | Small Windows USB HID layer |
| `rgb-msi` | MSI motherboards (185-byte Mystic Light protocol) |
| `rgb-sensors` | Temperature sensors and usage |
| `rgb-cli` | The `rgb` command and interactive view |

To add a platform, implement `Backend` and `Device` in a new crate and add it to
`backends()` in `crates/rgb-cli/src/modules.rs`.

To add a kind of temperature sensor, implement `Source` in `rgb-sensors` and add it to
`sources()`. `cargo run -p rgb-sensors --example read` prints what is found.

## Temperature sensors

Always shown: AMD graphics cards (driver library), other graphics cards (Windows
graphics kernel), drives that report a temperature to Windows, and ACPI thermal
zones. ACPI zones are often a fixed value rather than a real measurement.

Shown when `rgb` runs as admin and the [PawnIO](https://pawnio.eu) driver is
installed: Intel CPU package and cores, and motherboards with a Nuvoton NCT6687D chip
(many MSI boards). The panel says so when either is missing. The names of the board
sensors follow MSI's usual wiring; one with nothing connected can show an odd value.

The two PawnIO modules used are in `crates/rgb-sensors/pawnio` and are built into the
program. The motherboard chip is only read: fan control and its settings are never
written, and it is locked against other monitoring programs while being read.

Memory modules are left alone on purpose.

## MSI notes

- Supported: MPG Z690 CARBON WIFI (`1462:7D30`). Other boards are never opened.
- The board itself sets bit 2 of byte 62 (JCORSAIR block) after any write, so a
  restored backup can differ from the original in that one bit.
- Protocol facts come from OpenRGB's source and from reading this board.
