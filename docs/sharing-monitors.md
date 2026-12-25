# Sharing monitors with another computer (DDC/CI)

DeskShift can switch a monitor's **input source** (for example HDMI-1 →
DisplayPort-1) over DDC/CI, using the Windows Monitor Configuration API
(`dxva2.dll`, MCCS VCP code 0x60). That lets a profile hand a monitor to
another computer and take it back.

1. Enable **DDC/CI** in the monitor's on-screen menu.
2. In a profile, choose **+ Add action → Display configuration**.
   Clear **Set active displays and layout** if you only want to switch ports.
3. Set **Input** on each monitor you want to change. If prompted, set **This PC uses**
   to the port physically connected to this PC. This setting is shared across profiles.
   You can change it in **Monitors**. Save the profile. For an immediate input
   switch outside a profile, use **Monitors → Switch now** and confirm.
4. If a profile hands *every* monitor of this PC away, tick **Allow leaving
   this PC with no visible display** (shown under the input rows when a
   monitor goes to another computer). Otherwise the switch is refused.

DDC/CI can only reach monitors that are active on this PC. So on activation the
inputs of displays set to **Off** that are still on are switched first, then the display layout is
applied, then the other inputs. Monitors can lose their signal for a moment when
the layout changes; DeskShift retries for about 4 seconds before it gives up and puts
everything back.

The input of a display that shows the same picture as another one can't be switched.

What is already as the profile wants it is skipped: the display layout, each monitor input
(it is read first, and switched if that fails) and each default audio device. The actual
state counts, so a monitor that returned to its old input is switched again.

A display that is already off when the profile runs is turned on first, to the right of
the others and in its preferred mode, and its input is switched then. **If already off**
under its **Input** says what happens next: **Leave on** (default) or **Turn off again**
(`off_again = true` in the file). A disconnected display can't be turned on, so the
switch is refused before anything changes. Applying the active profile again doesn't
turn such a display on or off once more. After DeskShift restarts it can only tell from
the displays: one that is on and already on the profile's input stays on, and one that is
off is turned on again by the next manual switch or plug trigger, but not by the start
itself.

## Recommended: install DeskShift on both computers ("push" model)

Many monitors only accept DDC/CI from the computer they are currently
showing. So the reliable setup is: **the computer that has the screen
hands it over**, and never tries to pull it back.

| Computer | Profile | Monitor input | Hotkey (example) |
| --- | --- | --- | --- |
| This PC (on HDMI-1) | "To laptop" | Monitor A → DisplayPort-1, *allow no display* ticked | Ctrl+Alt+Shift+S |
| Laptop (on DP-1) | "To desktop" | Monitor A → HDMI-1 | Ctrl+Alt+Shift+S |

Press the same hotkey on whichever computer you are using, and the screen
goes to the other one. On each computer, set **This PC uses**
on the Monitors tab. Monitor ids differ between computers, so configure
each one separately. If keyboards/mice move with a USB switch, use a
"device unplugged" trigger ("keyboard unplugged → hand over") instead of a
hotkey. See [Triggers](guide.md#triggers).

Avoid giving this PC's *auto-switching* profile ("Desk A") an input entry
unless you've confirmed that switching back from this PC works: otherwise
touching this PC's keyboard tries to pull the monitor back.

Command line: `deskshift-cli inputs`, `set-input <mon> <input> [--force]`,
`map-input <profile> <mon> <input|none>`, `home-input <mon> <input>`.

## Test the way back

Do this before relying on it. The result depends on the monitor:

- Many monitors ignore DDC/CI on an input they aren't currently showing.
  Once switched to the other computer, this PC may be unable to switch it
  back, so you'd use the monitor's buttons or the other computer.
- If the monitor drops hot-plug when it changes input, Windows removes it
  from this PC entirely, and there is no handle left to switch it back with.
- Input codes come from the monitor's own capabilities list. Some monitors
  use vendor-specific codes (often 0x1B for USB-C), which are shown as
  "Input 0x1B".
