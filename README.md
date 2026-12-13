# squeak

A lightweight replacement for the mouse settings in SteelSeries GG, for Windows and
Linux. It is made for one mouse, the **Aerox 5 Wireless**.

![Buttons and sensitivity](docs/settings.png)
![Macro editor](docs/macros.png)

## Status: a personal project

I made this for my own mouse and my own computers. It is public in case it is useful
to someone else, but at this time it is a personal project, not a product: I'm not
taking feature requests, adding other devices or promising fixes. **If you want
additional features, please fork it and make your own changes.** The licence allows that.

I use it on Windows with one mouse and its dongle. The Linux version passes the
automated tests, but hasn't been confirmed with a real mouse yet. There is no warranty:
it changes settings on your hardware, at your own risk.

## What it does

- Buttons, DPI levels, polling rate, sleep timer, lighting and battery level.
- Profiles, with search, renaming, and export and import to move between computers.
- Macros: recording, editing, and playing them once, repeatedly, while held or until
  pressed again.
- Import of profiles and macros from GG.
- Acceleration and angle snapping on Windows, using SteelSeries' own driver.
- On Windows, starting with the system and staying out of the way in the tray.

No account, and no audio or game features.

## Not affiliated, and bring your own files

This project is not made, endorsed or supported by SteelSeries. SteelSeries, GG and
Aerox are trademarks of their owner.

This repository contains no SteelSeries files, keys or device definitions; please keep
forks that way too. You need your own copy of the GG installer: `squeak import` reads
the USB report layouts and the Windows mouse driver out of it, on your computer. It
never runs GG's programs, and it does not import firmware update commands. It was made
with GG 125.0.0; other versions may differ.

## How it was made

GG describes each device in encrypted specification files. squeak opens the installer,
finds in GG's engine what is needed to decrypt them, and compiles the parts about
settings into report layouts. The reports were checked against those of
[rivalcfg](https://github.com/flozz/rivalcfg), an independent project for SteelSeries
mice that is also worth a look if you have another model.

Some things learned along the way: the mouse forgets its colours when it powers off, so
something has to send them again. It can't store macros, so the computer has to play
them. And acceleration happens in a Windows driver, not in the mouse.

It is written in Rust with [egui](https://github.com/emilk/egui). The code was written
with Claude, an AI assistant; I decided what it should do and tested it on real hardware.

## Use

Install [Rust](https://rustup.rs) and build with `cargo build --release`; the programs
end up in `target/release`. Then start `squeak-gui`. On first run it asks
for GG's installer or install folder.

"Import from GG" copies your mouse profiles and macros out of GG's database (it only reads
it). If they aren't found, drop `database.db` from GG's folder in
`C:\ProgramData\SteelSeries` onto the window; this also works on Linux.

"Export" saves all profiles and macros to one file. On another computer, pick it with
"Import" or drop it onto the window. Nothing there is replaced. The file has no device
definitions, so that computer needs its own import of GG first.

Select several profiles with Ctrl+click or Shift+click, and press Delete to remove
them. Right-click a profile to rename or duplicate it.

The mouse forgets its colours when it powers off. While the app or
`squeak watch` is running, they are sent again when it reconnects.

Macros are made in the Macros tab, by recording or step by step, and given to a
button under Settings. This mouse can't play macros itself, so squeak does, and they
only work while the app or `squeak watch` is running. A button with a macro sends
one of the keys F14 to F24 (F24 for button 1, F16 for button 9), which squeak takes
before other programs see it. Don't use that key for something else. On Windows,
macros don't reach programs that run as administrator unless squeak does too. Some
online games forbid macros or ignore simulated input.

On Windows, "Minimize to tray" keeps the app running next to the clock, also when
its window is closed; right-click the icon to quit. "Start with Windows" starts it there. Opening the app again shows the running one.

Acceleration and angle snapping are done by SteelSeries' Windows driver, not by
the mouse. If it is missing, "Install driver" takes it from your copy of GG, and
Windows checks its signature and asks for permission. `squeak driver remove`
takes it out again. Linux has no such driver.

The same from a terminal:

    squeak import SteelSeriesGG125.0.0Setup.exe   # or the installed GG folder
    squeak import-profiles
    squeak list
    squeak battery
    squeak watch
    squeak driver install                         # Windows only
    squeak apply example.toml

`example.toml` shows every setting. To see the USB reports without sending
them: `squeak apply example.toml --dry-run aerox_5_wireless_mouse`.

The app records what it sends to the mouse, for troubleshooting, in `squeak.log`
(`%LOCALAPPDATA%\squeak\data` or `~/.local/share/squeak`). Each start replaces it.

On Linux, allow access to the mouse once:

    sudo cp packaging/60-squeak.rules /etc/udev/rules.d/
    sudo udevadm control --reload && sudo udevadm trigger

Repeat this after updating from a version without macros, which need more access.

On Windows, quit GG first so the two don't overwrite each other's settings. squeak
says so while GG is running.

## Layout

- `crates/squeak-core`: the library. `extract` opens GG, `spec` compiles device
  specs into report layouts, `hid` talks USB, `mouse` applies a `config`,
  `keeper` keeps it applied, `driver` installs and tunes the Windows driver,
  `player` plays `macros`, `store` holds profiles and macros, `backup` exports them,
  `gg_profiles` imports GG's.
- `crates/squeak-cli`: the `squeak` command.
- `crates/squeak-gui`: the app. `SQUEAK_SHOTS=folder cargo test -p squeak-gui
  pictures -- --ignored` saves pictures of it without opening a window.

Tests run without GG. To include the checks against a real copy:
`SQUEAK_GG=/path/to/installer cargo test`.

## Not supported

- Settings over Bluetooth: use the cable or the dongle.
- Acceleration and angle snapping on Linux.
- Mouse movement in macros, and GG's text macros and program launches.
- Per-game profiles, animated colours and firmware updates.

## Licence

[MIT](LICENSE). It covers this code only, not anything you extract from GG.
