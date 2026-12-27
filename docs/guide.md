# User guide

- [Profiles](#profiles)
- [Triggers](#triggers)
- [Display configuration](#display-configuration)
- [Projection mode](#projection-mode)
- [Audio devices](#audio-devices)
- [Pausing automatic switching](#pausing-automatic-switching)
- [Safe setup](#safe-setup)
- [Tray menu and startup](#tray-menu-and-startup)
- [Limitations](#limitations)

To switch monitor inputs between two computers, see [Sharing monitors with another computer](sharing-monitors.md).
For the command line and the config file, see [Reference](reference.md).

## Profiles

A profile reads top to bottom as **When** (triggers) → **Then** (actions).
Changes take effect when you click **Save**; the tray app reloads immediately.

**Apply now** runs the selected profile. For the current profile it reads **Reapply**
and runs its actions again.

Below the profile list, **Duplicate** copies the selected profile's actions to a
new profile (triggers are not copied, because a device or hotkey leads to one
profile), and the arrows move it up or down. The order is used in the tray menu,
and the highest match wins when DeskShift checks devices at startup.

## Triggers

Everything follows one model: **a trigger switches to a profile**, and a
profile says what to change (display layout, monitor inputs, audio devices).

| Trigger | Where | Respects pause |
| --- | --- | --- |
| Keyboard / mouse used | Profile → When → **+ Add trigger** | yes |
| Hotkey pressed | Profile → When → **+ Add trigger** | no, always works |
| Device unplugged / plugged in | Profile → When → **+ Add trigger** | yes |
| Manual | Profiles → **Apply now** (save changes first), tray menu, [`deskshift.exe --activate <profile>`](reference.md#switching-from-other-programs) | no |

All four kinds are rows of the same list, and a row's kind can be changed
in place. The profile list on the left summarizes each profile
(`When: keyboard/mouse · Ctrl+Alt+Shift+S`, `Then: layout · audio`). A
keyboard or mouse can only lead to one profile through "keyboard / mouse
used"; choosing it for another profile moves it. In the config file every
trigger is a `[[rules]]` entry:

```toml
[[rules]]
event = "used"              # typing / clicking on this device
device = '\\?\HID#VID_1234&PID_5678&MI_00#...'
profile = "Desk A"
# optional, this is the default; each "used" trigger has its own
activity = { key_press = true, mouse_button = true, mouse_wheel = true, mouse_move = false }

[[rules]]
name = "hand over"          # optional label
event = "hotkey"            # or "connected" / "disconnected"
keys = "Ctrl+Alt+Shift+S"   # for event = "hotkey"
profile = "To laptop"

[[rules]]
name = "keyboard moved to the laptop"
event = "disconnected"
device = '\\?\HID#VID_1234&PID_5678&MI_00#...'   # for device events
profile = "To laptop"
```

`deskshift-cli rules` lists all triggers.

### Choosing the device

- For **Keyboard / mouse used**, press a key or click on that desk's keyboard or
  mouse. Automatic switching is paused while DeskShift waits.
- For **Device unplugged** and **Device plugged in**, select a connected Windows
  device from **Choose a device**. Search by name, class or ID. The list updates
  after connection changes and display tests; **Refresh devices** starts an
  immediate scan. **Identify** works for keyboards and mice only.

### Hotkeys

Click **Set** (or **Change**), then either press the combination, or tick **Ctrl**, **Alt**,
**Shift** or **Win**, choose a key from the list and click **Use**. Win can only be chosen,
not pressed, and Windows keeps many Win combinations for itself.

`deskshift-cli hotkey <profile> Ctrl+Alt+Shift+2` replaces the
profile's hotkey triggers; `none` removes them.

- Work from any app, even while automatic switching is paused. The tray
  menu shows a profile's hotkey next to its name.
- Must include Ctrl, Alt or Win. Two enabled triggers can't share a
  combination, and Ctrl+Alt+Shift+F11 / F12 are reserved.
- Combinations without both Ctrl and Alt (such as Ctrl+S) work, but other apps
  stop receiving them. The settings window warns about these.
- If another app already owns the combination, DeskShift shows a
  notification.
- Older config files with `hotkey = "..."`, `keyboards = [...]` or
  `mice = [...]` inside a profile, or a global `[settings.triggers]`, still
  load; they are converted to triggers on the next save.

### Plug and unplug

A typical USB-switch setup: keyboard unplugged → "Laptop", keyboard plugged in
→ "Desk A".

- The arrival burst Windows sends at startup is ignored. Only real unplug
  and replug events fire, unless **Also if already plugged in when DeskShift
  starts** is on for a "plugged in" trigger (`at_startup = true` in the file).
  DeskShift then checks once, 3 s after each start, including a restart after
  an update. If several profiles match, only the one highest in the profile
  list is used. Nothing happens if a switch was already made since the start
  or automatic switching is off.
- **Also if not plugged in when DeskShift starts** does the same for an "unplugged"
  trigger. This check runs 15 s after the start, because Bluetooth devices and those
  behind a hub can connect late. It is skipped if a trigger already found its device
  plugged in at startup.
- With **Restore previous settings** on as well, unplugging (or reconnecting) restores the
  settings found when DeskShift started. If the profile was already in use at
  that point, there is nothing to restore.
- For 3 s after a trigger fires, other entries of the same hardware don't
  fire it again, because one physical device can have several.
- They respect pause, hold and cooldown like any automatic switch. An event
  blocked only by the cooldown or the 5 s hold after resume isn't lost: the
  latest one runs as soon as switching is possible again. Events during a
  pause or a settings test are dropped.
- Windows Plug and Play devices (including USB storage, webcams and audio
  devices) trigger when their device instance appears or disappears.
  A device may expose multiple entries. Hover to compare instance IDs.
  Powering off a device that Windows still lists as present won't trigger a rule.

### Matching a device

Choose **Match** below a device trigger, then save the profile.

- **Exact device** uses the Windows path. This is the default for existing rules.
- **Same physical device** saves the unique Windows hardware identity, which may include a serial number. For a shared wireless receiver this can identify the receiver. The option requires a connected device with a supported unique ID.
- **Same model** accepts any unit with matching vendor and product IDs on the same bus. This can include multiple interfaces of a composite device.

For keyboard and mouse activity, exact matches take priority over physical matches, followed by model matches. Plug and unplug rules are evaluated independently. Selecting a different device resets Match to Exact device.

### Restoring the previous settings

For a temporary desk, select **Device plugged in**, choose the mouse or other
device, enable **Restore previous settings on unplug**, then set the actions
under **Then** and save. The next connection remembers the current settings
for the actions in that profile. Unplugging the triggering device restores
them even if they were never saved as a profile. Keep automatic switching on.

For the reverse setup, choose **Device unplugged** and enable **Restore
previous settings on reconnect**. DeskShift saves the settings available
after Windows detects the removal. Reconnecting a device matching the
trigger restores them. In either direction, a separate rule that successfully
switches profiles on the return event takes priority.

DeskShift keeps one snapshot in memory. A successful new switch replaces it.
Removing or changing the trigger, quitting the service, or reversing the event during
pause or a settings test cancels the restore. Monitor input recovery requires
DDC/CI access after switching. If the monitor stops responding, use its buttons.
Windows audio defaults are captured when the rule runs, after device detection.

## Display configuration

**Display configuration** brings the arrangement, active screens and input sources together.
Existing profiles use their saved settings. A new configuration starts with the current
Windows arrangement unless Projection mode is already selected.

- Choose what happens to each display: **On**, **Off** or **Leave as is**. At least
  one must be **On**. Pick one of those as **Primary**. An input can be switched
  for displays that are **On** or **Off**. For **Leave as is**, set **Input** to
  **Keep current** first.
- **Leave as is** doesn't touch a display: if it is on it stays on with the same
  mode, if it is off or disconnected it stays that way, and neither stops the
  profile from being applied. If it is the primary display it stays primary,
  whatever **Primary** says. The other displays are placed next to it if the saved
  arrangement doesn't fit. In the file these are `[[profiles.keep_displays]]`.
- **New displays** says what happens to displays the profile has no setting for, such
  as a projector connected later: **Turn off** (default) or **Leave as is**
  (`keep_new = true`, with the displays to turn off in `[[profiles.off_displays]]`).
  Displays that are connected when you choose **Leave as is** keep their setting; ones
  that are disconnected then and not listed count as new.
- Each display that is **On** has a list of resolutions and refresh rates. It starts
  with the mode from the saved layout. Windows only lists the modes of displays that are
  on now, so turn a display on to choose another one. Windows may use a slightly different
  mode; **Test configuration** tells you if it did.
- Next to it, choose the scale (size of text and apps), or **Keep scale** to leave it to
  Windows, as profiles saved by older versions do. **Use current layout** saves the current
  scale. Windows limits the scale by resolution; a higher one is reduced to the limit.
  Windows has no documented API for this, so DeskShift uses the request of the Windows
  Settings app. If it fails, the rest of the switch still works.
- To show the same picture on several displays, choose **Same as** and the number of the
  other display instead of **Own picture**. They share the resolution, scale and position
  (`mirrors` in the file). Their inputs can't be switched, so set **Input** to
  **Keep current**. DeskShift picks a resolution that both can show; you can change it at
  the display with **Own picture**. Other displays can still extend the desktop. The
  displays have to be connected to the same graphics adapter.
- **Show numbers** shows each display's number on its screen for 4 seconds, also
  available in **Monitors**. Mirrored screens share one label.
- Drag numbered displays into position. Hover over a row to highlight its display.
  Edges snap together. **Use current layout** replaces the arrangement with the
  current Windows setup. **Refresh** reads connected displays and inputs.
- To change only inputs, clear **Set active displays and layout**. Each **Input**
  defaults to **Keep current**, which sends no input command.
- **Test configuration** offers 15 seconds to choose **Keep**. Input changes require
  confirmation and a successful read of all original ports. DeskShift attempts to
  restore the original ports along with the layout. If a monitor stops accepting
  DDC/CI after switching away, use its physical controls to switch back.
  **Keep** leaves the tested settings active. **Save** stores the profile.

## Projection mode

Under **Projection mode**, choose **PC screen only**,
**Duplicate**, **Extend** or **Second screen only**. Use **Test mode** to try
the selection for 15 seconds. Choose **Keep** to stay on it or let the timer
restore the previous arrangement. **Save** stores the mode in the profile.
Windows chooses the displays for that mode. For exact monitor positions use
**Display configuration** with **Set active displays and layout** enabled; it can also
show the same picture on chosen displays.
Projection mode and a custom layout are mutually exclusive. Both run before audio
actions and before inputs, except those of displays set to **Off** that are on.

## Audio devices

A profile can also select the default **playback (output)** and **recording
(input)** device: **Then → + Add action → Audio output device** or **Audio
input device**, then pick one from the list. They are applied after the display layout and monitor inputs,
for every role (default, multimedia and communications), so Teams /
Discord follow as well.

- To always use one device, choose only that one. To have alternatives, click
  **+ Add fallback** and sort the list with **↑** and **↓**: the first device that is
  connected is used. A device has to be connected when you add it.
- The list is checked when the profile runs, and for about 8 s after a display or input
  switch. So a preferred device that appears late is still selected, but plugging in a
  headset later doesn't change anything. Use a **Device plugged in** trigger for that.
- If none of the devices is connected, DeskShift waits up to 2 s (HDMI /
  DisplayPort audio appears a moment after its display is enabled), then
  skips it and shows a notification. A missing headset never fails or
  rolls back the display switch.
- HDMI / DisplayPort audio devices come and go with their display, and Windows then
  picks another default. For about 8 s after a display or input switch, DeskShift
  corrects this whenever audio devices appeared or disappeared: it selects the profile's
  device, or, if the profile has none, the one you used before. A device that left with
  its monitor is selected again when a later switch brings it back. To let Windows decide
  for profiles without an audio device, clear **Settings → Keep the audio devices when
  displays change** (`keep_audio = false`).
- Devices are stored by endpoint id plus name. If the id changes (e.g. a
  USB headset on another port), a device with exactly the same name is used.
- Audio isn't used to detect the current profile, since you may change it
  by hand at any time.
- Only the system default devices change. Per-app routing isn't supported.

CLI: `deskshift-cli audio` lists devices (`*` = default),
`set-audio <output|input> <dev>` switches now, and
`map-audio <profile> <output|input> <dev>...` stores one or more, in order, in a profile
(`none` removes them).

Windows has no documented API for changing the default audio device.
DeskShift uses `IPolicyConfig`, the undocumented COM interface used by the
Sound control panel and by tools such as EarTrumpet and SoundSwitch. A
future Windows update could break it; if that happens, the rest of the
switch still works and a notification reports the failure.

## Pausing automatic switching

Use **This trigger** to turn one rule on or off.
Use **Automation** in the top bar to enable or disable
keyboard, mouse and plug/unplug triggers across all profiles. Manual switching and hotkeys
remain available. It takes effect immediately, is remembered, and leaves other unsaved
changes unsaved. The tray menu and Ctrl+Alt+Shift+F11 pause or resume without changing
the remembered value; the top bar then shows **PAUSED**.

## Safe setup

**Ctrl+Alt+Shift+F12** gets a usable picture back from anywhere, whatever the
profiles do. Choose what it restores under **Settings → Safety**:

- **Turn on all displays** (default) extends the desktop to every connected display.
- **Restore a saved setup** stores the current displays (arrangement, resolution, scale)
  and default audio devices, in the file as `[safety]`. **Use current setup** replaces it.
  If these displays can't be restored, all displays are turned on instead.

Monitors also return to the input under **This PC uses**, if it is set and they still
accept DDC/CI. Automatic switching is paused, because the next key press could switch
away again. Resume it from the tray menu or with Ctrl+Alt+Shift+F11. A `safe_profile`
from an older version is copied to a saved setup.

## Tray menu and startup

Tray menu: the active desk, manual switching to any profile, automatic
switching on/off, Settings, Reload configuration, Launch at Windows
startup, and Exit. Closing the settings window does not stop DeskShift.

The installed version and the commit it was built from are under **About** at the end of
the **Settings** tab.

**Launch at startup.** Turn it on from the tray menu, the Settings tab, or
`deskshift-cli startup on` (`off` to remove, no argument to show the
status). It creates a task in Windows Task Scheduler, "DeskShift startup - <user>",
which starts `deskshift.exe` from the same folder right after you sign in,
without admin rights. The usual `Run` registry key waits for all other startup
apps, often half a minute; DeskShift only uses it if the task can't be created.
A task isn't listed in Windows Settings → Apps → Startup, so turn it off in
DeskShift. An entry made by an older version keeps working; installing the
update, or turning the option off and on, replaces it. Put the exe in a
permanent folder before enabling it; if you move it, turn the option on again.

## Limitations

Items marked *(expected)* come from Microsoft documentation and common
reports but haven't yet been verified on hardware with DeskShift.

- **One physical device, several entries.** A keyboard often exposes extra
  keyboard and mouse collections (media keys, an embedded "mouse"), and a
  wireless receiver may show up as both a keyboard and a mouse. `assign`
  records the collection that produced the key press or click. If a desk
  doesn't switch on some keys (e.g. media keys), run `watch` and add the
  other path to the profile.
- **USB port dependence.** For USB devices without a serial number, the
  instance segment of the path (`#8&1a2b3c4d&0&0000#`) depends on the USB
  port. Moving a device to another port gives it a new id, so re-run
  `assign` after moving it.
- **Two identical devices on one receiver** *(expected)*. A Logitech Unifying/Bolt
  receiver with two mice reports them as a single device, and Windows can't
  tell them apart. Use one receiver per desk.
- **Bluetooth** *(expected)* devices have paths like
  `HID#{00001124-...}_VID&0002046d_PID&b023#...`. They are stable across
  reconnects but change if the device is re-paired.
- **Synthetic input.** Input injected with `SendInput`, remote desktop
  input and some precision-touchpad gestures arrive with no device handle
  and are ignored.
- **Elevated windows** *(expected)*. Raw input from a non-elevated process may not
  arrive while an elevated (admin) window has focus, because of UIPI. Run
  DeskShift elevated if this matters.
- **Monitor ids.** `monitorDevicePath` includes the connector UID. Moving a
  monitor to another GPU port gives it a new id, so re-capture the profile.
  Two identical monitors are told apart by their connector.
- **Not preserved:** HDR and colour settings.
- **Secure desktop.** Raw input is not delivered on the lock screen or UAC
  prompts.
