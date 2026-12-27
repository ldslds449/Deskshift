# Reference

## Command line

```powershell
deskshift-cli devices          # keyboards/mice with persistent ids
deskshift-cli monitors         # connected monitors, active mode, stable ids
deskshift-cli watch            # prints which device produced each event

# At Desk A: arrange displays in Windows Settings, then
deskshift-cli capture "Desk A"
deskshift-cli assign  "Desk A"   # press a key on A's keyboard, click A's mouse
# At Desk B: likewise
deskshift-cli capture "Desk B"
deskshift-cli assign  "Desk B"

deskshift-cli apply "Desk B" --dry-run   # Windows validation only
deskshift-cli apply "Desk B"             # reverts after 15 s unless you press Enter
deskshift-cli run                        # automatic switching in the console
```

All commands, as printed by `deskshift-cli --help`:

```text
DeskShift - switch displays based on which keyboard/mouse you use

USAGE: deskshift-cli [--config <file>] [-v] <command> [args]

COMMANDS:
  devices                 List keyboards and mice with their persistent ids
  monitors                List connected monitors and their current modes
  watch [--moves]         Print which device produces each input event
  assign <profile>        Press a key / click a button on the devices to
                          assign them to <profile> (creates it if needed)
  capture <profile>       Save the current Windows display layout to <profile>
  apply <profile> [--keep | --dry-run]
                          Apply <profile>'s layout. Reverts after 15 s unless
                          you press Enter (or pass --keep). --dry-run only asks
                          Windows to validate it
  profiles                Show configured profiles
  startup [on|off]        Show / set launch of deskshift.exe at sign-in

MONITOR INPUTS (DDC/CI):
  inputs                  List monitors with current / supported inputs
  set-input <mon> <input> [--force]
                          Switch a monitor's input now. --force is needed
                          if it would leave this PC with no visible display
  map-input <profile> <mon> <input|none>
                          Make <profile> switch <mon> to <input>
  home-input <mon> <input>
                          Record which input THIS PC uses on <mon>
  <mon>   = number from `inputs`, part of the name, or the monitor id
  <input> = HDMI1, HDMI2, DP1, DP2, DVI1, VGA1 ... or a code like 0x1B

AUDIO (default devices):
  audio                   List playback / recording devices (* = default)
  set-audio <output|input> <dev>
                          Make <dev> the default device now
  map-audio <profile> <output|input> <dev>... | none
                          Make <profile> select <dev> as the default. With
                          several, the first connected one is used
  <dev> = number from `audio`, part of the name, or the endpoint id

RULES:
  hotkey <profile> <keys|none>
                          Hotkey trigger that switches to <profile>,
                          e.g. hotkey Laptop Ctrl+Alt+Shift+2 (replaces
                          the profile's hotkey triggers; none removes them)

  rules                   List triggers (edit them in the settings window
                          or under [[rules]] in the config file)
  run                     Switch automatically in this console (Ctrl+C to
                          exit). deskshift.exe does the same from the tray
                            Ctrl+Alt+Shift+F12  emergency: restore the safe setup
                            Ctrl+Alt+Shift+F11  pause / resume auto switching

Config file: %APPDATA%\DeskShift\config.toml
```

## Switching from other programs

```powershell
deskshift.exe --activate "Desk A"
```

This asks the running tray app to switch to a profile, for example from a shortcut, a
script or a Stream Deck button. It opens no window, works while automatic switching is
paused, and runs the actions again if the profile is already in use, just like a hotkey.
Upper and lower case don't matter.

It returns as soon as the request is sent (exit code 0). If the switch itself fails, the
tray app shows a notification. If the profile doesn't exist, has no actions or DeskShift
isn't running, a message explains it and the exit code is 1. If the tray app uses another
config file, add the same `--config <file>`.

## Files

| Path | Content |
| --- | --- |
| `%APPDATA%\DeskShift\config.toml` | Configuration. Both programs accept `--config <file>` to use another one. |
| `%LOCALAPPDATA%\DeskShift\deskshift.log` | Log of the tray app |
| `%LOCALAPPDATA%\DeskShift\settings.log` | Log of the settings window |

The CLI logs to the console. Set `DESKSHIFT_LOG=debug` for more detail.

## Configuration file

The settings window picks up changes made by the CLI or an editor when you
return to it. If it has unsaved changes, it asks before replacing the file.

If the settings window can't read the file, it shows the reason and never
overwrites it. **Back up and start over** keeps the old file as
`config.toml.bak`.

The file is written by the settings window and the CLI, and can be edited by hand:

```toml
[settings]
auto_switch = true
keep_audio = true      # undo changes Windows makes to the default audio devices

[[profiles]]
name = "Desk A"
cooldown_ms = 2000     # optional; minimum time on this profile
wait_ms = 0            # optional; wait this long after a plug / unplug trigger
debounce_ms = 500      # optional; it "holds" for this long after its own input

[[profiles.display.monitors]]
name = "Monitor A"
device_path = '\\?\DISPLAY#ABC1234#4&1a2b3c4d&0&UID1234#{e6f07b5f-...}'
width = 2560
height = 1440
x = 0                  # the monitor at (0,0) is the primary display
y = 0
rotation = 0           # 0, 90, 180, 270
refresh = { num = 60000, den = 1001 }   # 59.94 Hz
# ...plus exact signal timing, captured automatically

[[profiles.audio_output]]   # the first connected one is used
id = "{0.0.0.00000000}.{...}"
name = "Headset"

[[profiles.audio_output]]   # used if the headset is not connected
id = "{0.0.0.00000000}.{...}"
name = "Speakers"
```

`audio_input` works the same way. A single `[profiles.audio_output]`, as written by older
versions, still loads.

Triggers are `[[rules]]` entries, described in the [user guide](guide.md#triggers).
