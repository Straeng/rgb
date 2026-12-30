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

## Logging

The program logs to `%APPDATA%\rgb\rgb.log`: the hardware check, lighting messages, which
temperature sensors were found with their first readings, and errors. If the file is over 1 MB at
startup, it is renamed to `rgb.old.log` and a new one is started. Use `--log <file>` or `RGB_LOG` to
log elsewhere, or set either to `off` to log nothing.

## System check

A separate program that reads hardware settings and changes none of them.

```
system-check                      console: overview, plots, checks, problems and versions
system-check monitor --csv a.csv  the same, also adding the figures to a file
system-check report               print hardware, readings and what has happened
system-check report --save        save that to a file on the desktop, to send
```

In the console, `1` to `5` change page, On the plots page, `h` switches between the live readings and the last 1, 6 or
24 hours recorded by the watcher.
Tabs, list rows, column headings and the keys at the bottom can be clicked, and
the wheel moves through lists. `m` turns the mouse off, to select and copy text.
The problems page shows each program's CPU, memory, disk and network use; `s`
sorts. Network use per program needs admin.
`p` pauses the screen and `q` quits.
Plots are braille in Windows Terminal and box-drawing lines elsewhere; `g` switches.
The problems page lists the busiest programs, time spent in drivers and the errors
Windows recorded in the last seven days.
The overview shows clock speeds and whether the CPU or GPU is being slowed down
(the CPU part needs admin). Checks include NVMe drive wear and Secure Boot, memory
integrity and fast startup. The versions page lists BIOS, driver and firmware
versions and where newer ones are published; nothing is looked up online.

To send someone a report, press `r` in the console, or use `report --save`. Run as
admin to include temperatures, fans and the id of the board's monitoring chip. User
and PC names are taken out, but it lists programs that crashed and USB devices,
so read it before sending.

### Watching in the background

```
system-check watch                icon beside the clock, until stopped
system-check install              start it at every sign-in (admin PowerShell)
system-check install --basic      the same, but the watcher runs without admin
system-check uninstall            remove it again
```

Its icon is a pulse line: green when all is well, yellow when something is warm,
and on red after a notification until you open the console.

The watcher notifies about high temperatures, heat throttling, stopped fans, drive
problems, low disk space and hardware errors Windows records. Alerts and one line
of figures a minute (the highest values, kept 14 days) go to
`%APPDATA%\rgb\system-check`, and the console shows the latest alerts when opened.

`install` copies the program to `Program Files`, so run it again after building a
new version.

Build it with `cargo build --release -p system-check`. CPU temperatures, motherboard
temperatures and fan speeds need admin rights and PawnIO. Fan speeds are only read on
the NCT6798D. The memory rating is worked out from the part number (Corsair, G.Skill and
Kingston). Graphics settings need an NVIDIA card.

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
| `rgb-asus` | ASUS motherboards (Aura USB controller) |
| `rgb-msi` | MSI motherboards (185-byte Mystic Light protocol) |
| `rgb-sensors` | Temperature sensors and usage |
| `rgb-cli` | The `rgb` command and interactive view |
| `system-check` | Separate program that checks hardware settings and plots sensors |

To add a platform, implement `Backend` and `Device` in a new crate and add it to
`backends()` in `crates/rgb-cli/src/modules.rs`. See "Safety" for what it must do.

To add a kind of temperature sensor, implement `Source` in `rgb-sensors` and add it to
`sources()`. `cargo run -p rgb-sensors --example read` prints what is found.

## Temperature sensors

Always shown: AMD graphics cards (driver library), other graphics cards (Windows
graphics kernel), drives that report a temperature to Windows, and ACPI thermal
zones. ACPI zones are often a fixed value rather than a real measurement.

Shown when `rgb` runs as admin and the [PawnIO](https://pawnio.eu) driver is
installed: Intel CPU package and cores, and motherboards with a Nuvoton NCT6687D chip
(many MSI boards) or NCT6798D chip (ASUS PRIME Z690-A). The panel says so when either is missing. On the NCT6687D,
sensor names follow MSI's usual wiring; on the NCT6798D they are the chip's input names.
An input with nothing connected can show an odd value.

The two PawnIO modules used are in `crates/rgb-sensors/pawnio` and are built into the
program. The motherboard chip is only read: fan control and its settings are never
written, and it is locked against other monitoring programs while being read. The one
exception: if the firmware has locked the NCT6798D monitor ports, that lock bit is
cleared until the next restart.

Memory modules are left alone on purpose.

## Safety

At startup the program reads the motherboard model and looks for lighting hardware.
This changes nothing. Each backend keeps two rules of its own:

- Only hardware it has been verified against is opened.
- Every message is checked before it is sent. ASUS allows only the known questions
  and lighting commands (`rgb-asus/src/guard.rs`). MSI refuses any change outside the
  lighting settings of known zones, including from a backup file.

This lowers the risk of harming hardware but cannot rule it out.

## ASUS notes

- Supported: PRIME Z690-A (Aura USB controller `0B05:19AF`). Other boards are never opened.
- Zones: `onboard` (the board's lights and 12 V RGB headers together) and `argb1`
  onwards (addressable headers).
- Effects: static, breathing, flashing and rainbow-wave. There is no speed or second
  colour, and built-in colours cannot be dimmed.
- The controller cannot report what it is showing, so there is no backup or restore.
- `--save` stores what every zone is showing at that moment.
- Protocol facts come from OpenRGB's source.

## MSI notes

- Supported: MPG Z690 CARBON WIFI (`1462:7D30`). Other boards are never opened.
- The board itself sets bit 2 of byte 62 (JCORSAIR block) after any write, so a
  restored backup can differ from the original in that one bit.
- Protocol facts come from OpenRGB's source and from reading this board.
