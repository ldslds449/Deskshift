<div align="center">

<img src="assets/deskshift.svg" width="96" alt="DeskShift logo">

# DeskShift

**Touch a keyboard, and the right monitors turn on.**

A lightweight Windows tray app that switches displays, monitor inputs and audio
devices based on which physical keyboard or mouse you are using.

[User guide](docs/guide.md) ·
[Share monitors between computers](docs/sharing-monitors.md) ·
[Command line and config](docs/reference.md)

</div>

## What it is for

- **One PC, several desks.** Each desk has its own keyboard, mouse and monitors.
  Touch Desk B's keyboard, and DeskShift turns on Desk B's monitors and turns off
  Desk A's.
- **Two computers, one monitor.** Press a hotkey or flip your USB switch, and the
  monitor changes its input to the other computer.
- **A temporary setup.** Plug in a device to switch, and unplug it to get the
  previous settings back.

## Features

You create a **profile** for each setup. It says *when* to switch and *what* to change.

| When | Then |
| --- | --- |
| A certain keyboard or mouse is used | Turn displays on or off; set their position, resolution, refresh rate and scale; mirror them |
| A hotkey is pressed | Switch monitor inputs, such as HDMI to DisplayPort (DDC/CI) |
| A device is plugged in or unplugged | Use a Windows projection mode, such as Duplicate or Extend |
| You choose it in the tray menu | Select the default audio output and input devices |

- **Easy to undo.** You can test display changes for 15 seconds before keeping them, and
  an [emergency hotkey](#hotkeys) brings your screens back.
- **Private.** DeskShift sees that a key was pressed, but never reads which one. It makes
  no network connections.
- **Small.** The background process uses about 2 MB of private memory and no CPU when idle.
- **Scriptable.** A command-line tool and a TOML config file are included.

> [!NOTE]
> DeskShift is at an early stage (0.1.0). It has not yet been verified on hardware with
> several desks, so test each profile before relying on it.

## Install

Download the installer or the portable archive for Windows 10 or 11 (x64) from
[Releases](https://github.com/ldslds449/Deskshift/releases). The portable version also
keeps its settings in `%APPDATA%\DeskShift`.

### Build it yourself

You need [Rust](https://rustup.rs) stable with the MSVC toolchain.

```powershell
cargo build --release
```

This creates two programs in `target\release`:

| File | Purpose |
| --- | --- |
| `deskshift.exe` | Tray app. `deskshift.exe --settings` opens the settings window, `deskshift.exe --activate "Desk A"` switches to a profile. |
| `deskshift-cli.exe` | Command-line tool |

Put both in a permanent folder, or build an installer with
[Inno Setup](https://jrsoftware.org/isinfo.php) 6.7. It is written to `target\installer`:

```powershell
ISCC.exe "/DVersion=0.1.0" DeskShift.iss
```

## Quick start

1. Run `deskshift.exe`. An icon appears in the notification area, and the settings
   window opens on the first run.
2. Under **Profiles**, click **+ New profile** and create one for each desk.
3. Under **When**, click **+ Add trigger → Keyboard / mouse used**, then press a key on
   that desk's keyboard. Add another trigger for its mouse.
4. Under **Then**, click **+ Add action → Display configuration** and choose which
   displays are **On** and **Off**.
5. Try it with **Test configuration**, then click **Save**.

To start DeskShift when you sign in, turn on **Launch at Windows startup** in the tray menu.

## Hotkeys

| Hotkey | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>F12</kbd> | Emergency: turn on all displays, or restore your [saved setup](docs/guide.md#safe-setup), and pause automatic switching |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>F11</kbd> | Pause or resume automatic switching |

You can also give each profile its own hotkey.

## Good to know

- **Test monitor inputs both ways.** Many monitors only accept input changes from the
  computer they are showing, so this PC may not be able to switch back.
  [Installing DeskShift on both computers](docs/sharing-monitors.md#recommended-install-deskshift-on-both-computers-push-model)
  is the reliable setup.
- **Ports matter.** A monitor moved to another GPU port, or a USB device without a serial
  number moved to another USB port, counts as a new device.
- **Two undocumented Windows interfaces** are used, for the display scale and the default
  audio device. If a Windows update breaks one, the rest of the switch still works.

See [all limitations](docs/guide.md#limitations).

## Documentation

- [User guide](docs/guide.md): triggers, displays, audio, safe setup and startup
- [Sharing monitors with another computer](docs/sharing-monitors.md): DDC/CI setup for two computers
- [Reference](docs/reference.md): command line, config file and logs

## Roadmap

- Volume per profile
- Monitor power management
- Import and export of profiles

## License

[MIT](LICENSE)
