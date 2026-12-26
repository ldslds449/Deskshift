//! Persistent configuration (TOML).

pub mod hotkey;
pub use hotkey::Hotkey;

pub use crate::audio::AudioEndpoint;
use crate::audio::AudioFlow;
use crate::display::DisplayLayout;
use crate::display::mccs::InputSource;
use crate::input::{DeviceMatch, InputKind, model, normalize_device_id};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Which kinds of input count as "using" a keyboard / mouse.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Activity {
    pub key_press: bool,
    pub mouse_button: bool,
    pub mouse_wheel: bool,
    pub mouse_move: bool,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            key_press: true,
            mouse_button: true,
            mouse_wheel: true,
            mouse_move: false,
        }
    }
}

impl Activity {
    pub fn allows(&self, kind: InputKind) -> bool {
        match kind {
            InputKind::KeyPress => self.key_press,
            InputKind::MouseButton => self.mouse_button,
            InputKind::MouseWheel => self.mouse_wheel,
            InputKind::MouseMove => self.mouse_move,
        }
    }
}

/// Settings window colour theme.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Automatically switch when an assigned device is used.
    pub auto_switch: bool,
    /// Old global timing. Read for compatibility; [`Config::migrate`] copies
    /// it to each profile.
    #[serde(rename = "cooldown_ms", skip_serializing)]
    pub legacy_cooldown_ms: Option<u64>,
    #[serde(rename = "debounce_ms", skip_serializing)]
    pub legacy_debounce_ms: Option<u64>,
    /// Old emergency target. Read for compatibility; [`Config::migrate`]
    /// copies what that profile does to [`Config::safety`].
    #[serde(rename = "safe_profile", skip_serializing)]
    pub legacy_safe_profile: Option<String>,
    /// Old global "what counts as use" setting. Read for compatibility;
    /// [`Config::migrate`] copies it onto each "used" trigger.
    #[serde(rename = "triggers", skip_serializing)]
    pub legacy_activity: Option<Activity>,
    pub theme: Theme,
    /// Keep the default audio devices when a switch makes Windows change
    /// them, unless the profile selects one.
    pub keep_audio: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_switch: true,
            legacy_cooldown_ms: None,
            legacy_debounce_ms: None,
            legacy_safe_profile: None,
            legacy_activity: None,
            theme: Theme::System,
            keep_audio: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Profile {
    pub name: String,
    /// After a switch to this profile, no automatic switch for this long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_ms: Option<u64>,
    /// While this profile is active and its devices were used within this
    /// time, other devices are ignored (protects against bumped mice etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debounce_ms: Option<u64>,
    /// Wait this long after a device was plugged in or unplugged, e.g. until
    /// another computer sends a picture to the monitor it gets.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub wait_ms: u64,
    /// Old location of "keyboard / mouse used" devices (before they became
    /// triggers). Read for compatibility; [`Config::migrate`] moves them to
    /// `used` triggers and they are never written back.
    #[serde(default, rename = "keyboards", skip_serializing)]
    pub legacy_keyboards: Vec<String>,
    #[serde(default, rename = "mice", skip_serializing)]
    pub legacy_mice: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<DisplayLayout>,
    /// Edit the saved layout as a display selection with one primary.
    #[serde(default, skip_serializing_if = "is_false")]
    pub active_displays: bool,
    /// Displays the layout leaves alone: they stay on or off as they are.
    /// Displays in neither list are turned off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_displays: Vec<KeptDisplay>,
    /// Leave displays alone that the profile has no setting for, e.g. ones
    /// connected later, instead of turning them off.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep_new: bool,
    /// With `keep_new`: the displays to turn off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off_displays: Vec<KeptDisplay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<crate::display::Projection>,
    /// Monitor input sources (DDC/CI) to select when this profile is
    /// activated, e.g. hand a monitor to another computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<MonitorInput>,
    /// Explicit consent that activating this profile may leave this PC with
    /// no visible display (all its monitors switched to other inputs).
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_no_display: bool,
    /// Default playback device to select when this profile activates: the
    /// first of these that is connected.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub audio_output: Vec<AudioEndpoint>,
    /// The same for the default recording device.
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub audio_input: Vec<AudioEndpoint>,
    /// Old location of a profile hotkey (before hotkeys became triggers).
    /// Still read so existing files keep working; [`Config::load`] moves
    /// it into a hotkey trigger and it is never written back.
    #[serde(default, rename = "hotkey", skip_serializing)]
    pub legacy_hotkey: Option<Hotkey>,
}

/// Older files have a single audio device instead of a list.
fn one_or_many<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<AudioEndpoint>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Devices {
        Many(Vec<AudioEndpoint>),
        One(AudioEndpoint),
    }
    Ok(match Devices::deserialize(d)? {
        Devices::Many(list) => list,
        Devices::One(device) => vec![device],
    })
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A known good setup for the emergency hotkey, independent of all profiles.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct SafeSetup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<DisplayLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_output: Option<AudioEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<AudioEndpoint>,
}

/// A display a profile turns off or doesn't change.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct KeptDisplay {
    /// Stable monitor id (`monitorDevicePath`).
    pub monitor: String,
    /// Friendly name, informational only.
    #[serde(default)]
    pub name: String,
}

/// "Set monitor X to input Y."
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MonitorInput {
    /// Stable monitor id (`monitorDevicePath`).
    pub monitor: String,
    /// Friendly name, informational only.
    #[serde(default)]
    pub name: String,
    pub input: InputSource,
    /// If the display was off, turn it off again after switching its input.
    /// Otherwise it is left on.
    #[serde(default, skip_serializing_if = "is_false")]
    pub off_again: bool,
}

/// Which input of a monitor this PC is connected to. Needed to tell
/// "hand the monitor to another computer" from "take it back".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MonitorHome {
    pub monitor: String,
    #[serde(default)]
    pub name: String,
    pub home_input: InputSource,
}

/// What makes a trigger fire.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RuleEvent {
    /// The keyboard / mouse `device` was used (key press, click, ... as
    /// chosen in the settings). This is automatic switching.
    Used,
    /// The device was plugged in.
    Connected,
    /// The device was unplugged.
    Disconnected,
    /// The global key combination `keys` was pressed.
    Hotkey,
}

impl RuleEvent {
    /// Triggers that refer to an input device (`device`).
    pub fn is_device(self) -> bool {
        matches!(
            self,
            RuleEvent::Used | RuleEvent::Connected | RuleEvent::Disconnected
        )
    }

    pub const ALL: [RuleEvent; 4] = [
        RuleEvent::Used,
        RuleEvent::Hotkey,
        RuleEvent::Disconnected,
        RuleEvent::Connected,
    ];
}

impl std::fmt::Display for RuleEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RuleEvent::Used => "used",
            RuleEvent::Connected => "connected",
            RuleEvent::Disconnected => "disconnected",
            RuleEvent::Hotkey => "hotkey",
        })
    }
}

/// A trigger: "when <device> is <event>" or "when <keys> is pressed",
/// activate <profile>.
///
/// Device triggers are automatic and respect "Automatic switching"
/// (pause); hotkey triggers are explicit user actions and always work.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Rule {
    /// Free-form label (informational).
    #[serde(default)]
    pub name: String,
    pub event: RuleEvent,
    /// Raw Input path or a Windows device instance ID prefixed with "pnp:".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    #[serde(default, skip_serializing_if = "DeviceMatch::is_exact")]
    pub device_match: DeviceMatch,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restore_on_unplug: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restore_on_replug: bool,
    /// Also fire if the device is already plugged in (`event = "connected"`)
    /// or is missing (`event = "disconnected"`) when DeskShift starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub at_startup: bool,
    /// Key combination, for `event = "hotkey"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Hotkey>,
    /// For `event = "used"`: which input counts (default: keys, clicks
    /// and scrolling, not movement).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
    /// Profile to activate (it may only switch monitor inputs).
    pub profile: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Rule {
    /// Should this fire for a device that is already there, or missing, at
    /// startup?
    pub fn checks_startup(&self) -> bool {
        self.enabled
            && self.at_startup
            && matches!(self.event, RuleEvent::Connected | RuleEvent::Disconnected)
            && !self.device.is_empty()
    }

    pub fn temporary(&self) -> bool {
        match self.event {
            RuleEvent::Connected => self.restore_on_unplug,
            RuleEvent::Disconnected => self.restore_on_replug,
            _ => false,
        }
    }

    pub fn device(name: &str, event: RuleEvent, device: &str, profile: &str) -> Self {
        Self {
            name: name.into(),
            event,
            device: device.into(),
            device_match: DeviceMatch::Exact,
            restore_on_unplug: false,
            restore_on_replug: false,
            at_startup: false,
            keys: None,
            activity: None,
            profile: profile.into(),
            enabled: true,
        }
    }

    pub fn hotkey(name: &str, keys: Option<Hotkey>, profile: &str) -> Self {
        Self {
            name: name.into(),
            event: RuleEvent::Hotkey,
            device: String::new(),
            device_match: DeviceMatch::Exact,
            restore_on_unplug: false,
            restore_on_replug: false,
            at_startup: false,
            keys,
            activity: None,
            profile: profile.into(),
            enabled: true,
        }
    }

    /// What counts as using the device (for "used" triggers).
    pub fn activity(&self) -> Activity {
        self.activity.unwrap_or_default()
    }

    /// Store `a`, keeping the file clean when it is the default.
    pub fn set_activity(&mut self, a: Activity) {
        self.activity = (a != Activity::default()).then_some(a);
    }

    /// Human-readable label for messages: the name, or a description.
    pub fn describe(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.clone();
        }
        let what = match self.event {
            RuleEvent::Used => "keyboard/mouse used",
            RuleEvent::Connected => "device plugged in",
            RuleEvent::Disconnected => "device unplugged",
            RuleEvent::Hotkey => "hotkey",
        };
        format!("{what} → {}", self.profile)
    }

    /// The key combination this trigger registers, if it is an enabled
    /// hotkey trigger with keys set.
    pub fn active_hotkey(&self) -> Option<Hotkey> {
        (self.enabled && self.event == RuleEvent::Hotkey)
            .then_some(self.keys)
            .flatten()
    }
}

fn yes() -> bool {
    true
}

impl Profile {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..Default::default()
        }
    }

    pub fn cooldown_ms(&self) -> u64 {
        self.cooldown_ms.unwrap_or(2000)
    }

    pub fn debounce_ms(&self) -> u64 {
        self.debounce_ms.unwrap_or(500)
    }

    /// Reject a stale settings-window request if the service reloaded a different profile.
    pub fn activation_key(&self) -> Result<usize> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        toml::to_string(self)?.hash(&mut hash);
        Ok(hash.finish() as usize)
    }

    /// Does activating this profile change anything?
    pub fn has_actions(&self) -> bool {
        self.changes_display() || !self.inputs.is_empty() || self.has_audio()
    }

    pub fn changes_display(&self) -> bool {
        self.display.is_some() || self.projection.is_some()
    }

    pub fn matches_layout(&self, current: &DisplayLayout) -> bool {
        self.display.as_ref().is_some_and(|saved| {
            let mut active = current.monitor_set();
            active.retain(|m| !self.keeps(m));
            saved.monitor_set() == active
                && saved.same_mirroring(current)
                && (!self.active_displays
                    || saved.same_primary(current)
                    || current
                        .primary()
                        .is_some_and(|m| self.keeps(&m.device_path)))
        })
    }

    /// Do the displays of the saved layout run in its modes?
    pub fn same_modes(&self, current: &DisplayLayout) -> bool {
        self.display.as_ref().is_some_and(|l| {
            l.monitors
                .iter()
                .all(|m| current.find(&m.device_path).is_some_and(|c| c.same_mode(m)))
        })
    }

    /// Does this profile leave the display `path` alone?
    pub fn keeps(&self, path: &str) -> bool {
        self.keep_displays
            .iter()
            .any(|k| k.monitor.eq_ignore_ascii_case(path))
            || self.is_new(path)
    }

    /// Is the display `path` left alone only because of `keep_new`?
    pub fn is_new(&self, path: &str) -> bool {
        let listed = |l: &[KeptDisplay]| l.iter().any(|k| k.monitor.eq_ignore_ascii_case(path));
        self.keep_new
            && self
                .display
                .as_ref()
                .is_some_and(|l| l.find(path).is_none())
            && !listed(&self.keep_displays)
            && !listed(&self.off_displays)
    }

    /// Choose what happens to displays without a setting. `known`: the
    /// connected displays; those the profile turned off so far stay off.
    pub fn set_keep_new(&mut self, on: bool, known: Vec<KeptDisplay>) {
        self.off_displays.clear();
        self.keep_new = on;
        if on {
            let inputs = self.inputs.iter().map(|e| KeptDisplay {
                monitor: e.monitor.clone(),
                name: e.name.clone(),
            });
            for k in known.into_iter().chain(inputs.collect::<Vec<_>>()) {
                self.set_off(k);
            }
        }
    }

    /// Turn off a display that is in no list. Without `keep_new` it is anyway.
    pub fn set_off(&mut self, k: KeptDisplay) {
        if self.is_new(&k.monitor) {
            self.off_displays.push(k);
        }
    }

    pub fn clear_layout(&mut self) {
        self.display = None;
        self.active_displays = false;
        self.keep_displays.clear();
        self.keep_new = false;
        self.off_displays.clear();
    }

    /// Does this profile turn the display `path` off?
    pub fn turns_off(&self, path: &str) -> bool {
        self.display
            .as_ref()
            .is_some_and(|l| l.find(path).is_none())
            && !self.keeps(path)
    }

    /// An input of a display that shows the same picture as another one.
    /// Windows can't tell such monitors apart for DDC/CI.
    pub fn mirrored_input(&self) -> Option<&MonitorInput> {
        let layout = self.display.as_ref()?;
        self.inputs.iter().find(|e| layout.is_mirrored(&e.monitor))
    }

    /// With the displays `on`, would the inputs hide this PC from all of them
    /// without the user's consent? An unknown home input counts as hidden.
    pub fn hides_pc(
        &self,
        on: &std::collections::HashSet<String>,
        home: impl Fn(&str) -> Option<InputSource>,
    ) -> bool {
        !self.allow_no_display
            && !on.is_empty()
            && on.iter().all(|m| {
                self.inputs
                    .iter()
                    .any(|e| e.monitor.eq_ignore_ascii_case(m) && home(m) != Some(e.input))
            })
    }

    /// The layout to apply now. `current` is only read if it matters.
    pub fn target_layout(
        &self,
        current: impl FnOnce() -> Result<DisplayLayout>,
    ) -> Result<Option<DisplayLayout>> {
        let Some(saved) = &self.display else {
            return Ok(None);
        };
        saved.validate()?;
        if self.keep_displays.is_empty() && !self.keep_new {
            return Ok(Some(saved.clone()));
        }
        Ok(Some(saved.around_kept(&current()?, |m| self.keeps(m))))
    }

    /// Save `layout` except for the displays this profile leaves alone. If
    /// it has no others, they become part of the layout instead.
    pub fn capture(&mut self, mut layout: DisplayLayout) {
        let old = self.display.take();
        // Without a layout no display is new: they become part of this one.
        if layout.monitors.iter().all(|m| self.keeps(&m.device_path)) {
            let captured = layout.monitor_set();
            self.keep_displays
                .retain(|k| !captured.contains(&k.monitor.to_ascii_lowercase()));
        } else {
            layout.monitors.retain(|m| !self.keeps(&m.device_path));
            layout.sync_mirrors();
            if layout.primary().is_none() {
                layout.set_primary(0);
            }
        }
        self.off_displays
            .retain(|k| layout.find(&k.monitor).is_none());
        self.display = Some(layout);
        // Displays that were on in the old layout are off in this one.
        for m in old.into_iter().flat_map(|l| l.monitors) {
            self.set_off(KeptDisplay {
                monitor: m.device_path,
                name: m.name,
            });
        }
    }

    pub fn has_audio(&self) -> bool {
        !self.audio_output.is_empty() || !self.audio_input.is_empty()
    }

    /// Devices to select, most wanted first. Empty: don't change it.
    pub fn audio(&self, flow: AudioFlow) -> &[AudioEndpoint] {
        match flow {
            AudioFlow::Output => &self.audio_output,
            AudioFlow::Input => &self.audio_input,
        }
    }

    pub fn audio_mut(&mut self, flow: AudioFlow) -> &mut Vec<AudioEndpoint> {
        match flow {
            AudioFlow::Output => &mut self.audio_output,
            AudioFlow::Input => &mut self.audio_input,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Config {
    #[serde(default)]
    pub settings: Settings,
    /// What the emergency hotkey restores. `None`: turn on every display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety: Option<SafeSetup>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    /// This PC's input on each monitor (DDC/CI).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub monitors: Vec<MonitorHome>,
}

impl Config {
    /// `%APPDATA%\DeskShift\config.toml`
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("DeskShift").join("config.toml")
    }

    /// Load the config; a missing file yields the default config.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut cfg: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        cfg.migrate();
        cfg.validate()?;
        Ok(cfg)
    }

    /// Turn automatic switching on or off in the file, leaving everything
    /// else in it alone.
    pub fn save_auto_switch(path: &Path, on: bool) -> Result<()> {
        let mut c = Self::load(path)?;
        c.settings.auto_switch = on;
        c.save(path)
    }

    /// Save atomically (write to a temp file, then rename).
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let text = toml::to_string_pretty(self).context("serializing config")?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Move pre-trigger profile hotkeys (`[[profiles]] hotkey = ...`) into
    /// hotkey triggers. Idempotent.
    pub fn migrate(&mut self) {
        let layouts = self.profiles.iter_mut().filter_map(|p| p.display.as_mut());
        for layout in layouts.chain(self.safety.iter_mut().filter_map(|s| s.display.as_mut())) {
            layout.sync_mirrors();
        }
        let legacy_activity = self.settings.legacy_activity.take();
        let cooldown = self.settings.legacy_cooldown_ms.take();
        let debounce = self.settings.legacy_debounce_ms.take();
        for p in &mut self.profiles {
            p.cooldown_ms = p.cooldown_ms.or(cooldown);
            p.debounce_ms = p.debounce_ms.or(debounce);
            let devices: Vec<String> = p
                .legacy_keyboards
                .drain(..)
                .chain(p.legacy_mice.drain(..))
                .collect();
            for d in devices {
                let id = normalize_device_id(&d);
                let exists = self
                    .rules
                    .iter()
                    .any(|r| r.event == RuleEvent::Used && normalize_device_id(&r.device) == id);
                if !exists {
                    self.rules.push(Rule::device(
                        &format!("use → {}", p.name),
                        RuleEvent::Used,
                        &d,
                        &p.name,
                    ));
                }
            }
            if let Some(hk) = p.legacy_hotkey.take() {
                let exists = self
                    .rules
                    .iter()
                    .any(|r| r.event == RuleEvent::Hotkey && r.keys == Some(hk));
                if !exists {
                    self.rules.push(Rule::hotkey(
                        &format!("{hk} → {}", p.name),
                        Some(hk),
                        &p.name,
                    ));
                }
            }
        }
        if let Some(name) = self.settings.legacy_safe_profile.take()
            && self.safety.is_none()
            && let Some(p) = self.profile(&name)
        {
            self.safety = Some(SafeSetup {
                // A layout that leaves displays alone is not a complete one.
                display: p.display.clone().filter(|_| p.keep_displays.is_empty()),
                audio_output: p.audio_output.first().cloned(),
                audio_input: p.audio_input.first().cloned(),
            });
        }
        // The old global setting becomes each "used" trigger's own.
        if let Some(a) = legacy_activity {
            for r in self
                .rules
                .iter_mut()
                .filter(|r| r.event == RuleEvent::Used && r.activity.is_none())
            {
                r.set_activity(a);
            }
        }
    }

    /// Enabled "keyboard / mouse used" triggers of `profile`.
    pub fn used_triggers<'a>(&'a self, profile: &'a str) -> impl Iterator<Item = &'a Rule> + 'a {
        self.rules.iter().filter(move |r| {
            r.enabled
                && r.event == RuleEvent::Used
                && !r.device.is_empty()
                && r.profile.eq_ignore_ascii_case(profile)
        })
    }

    /// Devices of the enabled "keyboard / mouse used" triggers of `profile`.
    pub fn used_devices<'a>(&'a self, profile: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.rules
            .iter()
            .filter(move |r| {
                r.enabled
                    && r.event == RuleEvent::Used
                    && !r.device.is_empty()
                    && r.profile.eq_ignore_ascii_case(profile)
            })
            .map(|r| r.device.as_str())
    }

    /// Enabled hotkey triggers that target `profile`.
    pub fn hotkeys_for(&self, profile: &str) -> impl Iterator<Item = Hotkey> + '_ {
        let profile = profile.to_string();
        self.rules
            .iter()
            .filter(move |r| r.profile.eq_ignore_ascii_case(&profile))
            .filter_map(Rule::active_hotkey)
    }

    pub fn validate(&self) -> Result<()> {
        let mut names = HashMap::new();
        for p in &self.profiles {
            if p.name.trim().is_empty() {
                bail!("profile with empty name");
            }
            if p.active_displays {
                let layout = p
                    .display
                    .as_ref()
                    .context("Active displays requires a display selection")?;
                layout.validate()?;
                if layout.monitors.iter().filter(|m| m.is_primary()).count() != 1
                    || layout.monitors.iter().any(|m| m.device_path.is_empty())
                {
                    bail!(
                        "'{}' needs identifiable displays and exactly one primary",
                        p.name
                    );
                }
            }
            if let Some(m) = p
                .display
                .iter()
                .flat_map(|l| &l.monitors)
                .find(|m| p.keeps(&m.device_path))
            {
                bail!(
                    "'{}' both sets display '{}' and leaves it as is",
                    p.name,
                    m.name
                );
            }
            if p.display.is_some() && p.projection.is_some() {
                bail!(
                    "'{}' cannot combine a display layout and a projection mode",
                    p.name
                );
            }
            if names.insert(p.name.to_lowercase(), ()).is_some() {
                bail!("duplicate profile name: {}", p.name);
            }
        }
        // Using a device can only lead to one profile.
        let mut owners: HashMap<String, &str> = HashMap::new();
        for r in self
            .rules
            .iter()
            .filter(|r| r.enabled && r.event == RuleEvent::Used && !r.device.is_empty())
        {
            let key = match &r.device_match {
                DeviceMatch::Exact => normalize_device_id(&r.device),
                DeviceMatch::Physical(id) => format!("physical:{id}"),
                DeviceMatch::Model => format!("model:{}", model(&r.device).unwrap_or_default()),
            };
            if let Some(other) = owners.insert(key, &r.profile)
                && !other.eq_ignore_ascii_case(&r.profile)
            {
                bail!(
                    "using device {} switches to both '{other}' and '{}'",
                    r.device,
                    r.profile
                );
            }
        }
        let mut keys: HashMap<Hotkey, String> = HashMap::new();
        for r in &self.rules {
            if !r.device_match.is_exact()
                && (r.event == RuleEvent::Hotkey
                    || model(&r.device).is_none()
                    || matches!(&r.device_match, DeviceMatch::Physical(id) if id.is_empty()))
            {
                bail!(
                    "Invalid device match for '{}'. Select the device again.",
                    r.describe()
                );
            }
            if self.profile(&r.profile).is_none() {
                bail!(
                    "trigger '{}' refers to missing profile '{}'",
                    r.describe(),
                    r.profile
                );
            }
            if let Some(hk) = r.keys {
                hk.check()
                    .map_err(|e| anyhow::anyhow!("trigger '{}': {e}", r.describe()))?;
                if hotkey::reserved().contains(&hk) {
                    bail!(
                        "hotkey {hk} of trigger '{}' is reserved by DeskShift",
                        r.describe()
                    );
                }
            }
            // Only enabled triggers register their keys, so only they clash.
            if let Some(hk) = r.active_hotkey()
                && let Some(other) = keys.insert(hk, r.describe())
            {
                bail!(
                    "hotkey {hk} is used by both triggers '{other}' and '{}'",
                    r.describe()
                );
            }
        }
        Ok(())
    }

    /// This PC's input on `monitor`, if recorded.
    pub fn home_input(&self, monitor: &str) -> Option<InputSource> {
        self.monitors
            .iter()
            .find(|m| m.monitor.eq_ignore_ascii_case(monitor))
            .map(|m| m.home_input)
    }

    /// Record this PC's input on `monitor`.
    pub fn set_home_input(&mut self, monitor: &str, name: &str, input: InputSource) {
        match self
            .monitors
            .iter_mut()
            .find(|m| m.monitor.eq_ignore_ascii_case(monitor))
        {
            Some(m) => m.home_input = input,
            None => self.monitors.push(MonitorHome {
                monitor: monitor.into(),
                name: name.into(),
                home_input: input,
            }),
        }
    }

    pub fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Can profile `index` be called `name`? Names are unique ignoring case.
    pub fn check_profile_name(&self, index: usize, name: &str) -> Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            bail!("Enter a profile name.");
        }
        if self
            .profiles
            .iter()
            .enumerate()
            .any(|(i, p)| i != index && p.name.trim().to_lowercase() == key)
        {
            bail!("Another profile is already called '{}'.", name.trim());
        }
        Ok(())
    }

    /// Rename a profile together with its triggers.
    /// Changes nothing if the name is empty or taken: triggers refer to
    /// profiles by name, so a shared name would merge their triggers.
    pub fn rename_profile(&mut self, index: usize, name: &str) -> Result<()> {
        self.check_profile_name(index, name)?;
        let old = std::mem::replace(&mut self.profiles[index].name, name.to_string());
        for r in &mut self.rules {
            if r.profile.eq_ignore_ascii_case(&old) {
                r.profile = name.to_string();
            }
        }
        Ok(())
    }

    /// Insert a copy of a profile below it and return its index. Triggers
    /// stay with the original: a device or hotkey leads to one profile.
    pub fn duplicate_profile(&mut self, index: usize) -> usize {
        let mut copy = self.profiles[index].clone();
        let base = format!("{} copy", copy.name.trim());
        copy.name = (1..)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{base} {n}")
                }
            })
            .find(|name| self.check_profile_name(usize::MAX, name).is_ok())
            .expect("some name is free");
        self.profiles.insert(index + 1, copy);
        index + 1
    }

    /// Copy the file at `path` to an unused `*.bak` name next to it.
    pub fn back_up(path: &Path) -> Result<PathBuf> {
        let mut source =
            std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
        for n in 1..1000 {
            let ext = if n == 1 {
                "toml.bak".into()
            } else {
                format!("toml.{n}.bak")
            };
            let backup = path.with_extension(ext);
            // `create_new` never overwrites an earlier backup.
            match std::fs::File::create_new(&backup) {
                Ok(mut f) => {
                    std::io::copy(&mut source, &mut f)
                        .and_then(|_| f.sync_all())
                        .with_context(|| format!("writing {}", backup.display()))?;
                    return Ok(backup);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e).with_context(|| format!("creating {}", backup.display())),
            }
        }
        bail!("too many backups next to {}", path.display())
    }

    pub fn profile_mut_or_create(&mut self, name: &str) -> &mut Profile {
        let idx = match self
            .profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name))
        {
            Some(i) => i,
            None => {
                self.profiles.push(Profile::new(name));
                self.profiles.len() - 1
            }
        };
        &mut self.profiles[idx]
    }

    /// Remove a device from every profile (used before reassigning it).
    /// Remove the "used" triggers of a device whose profile isn't `keep`.
    /// Returns the profiles it was taken from.
    pub fn unassign_device(&mut self, id: &str, keep: &str) -> Vec<String> {
        let id = normalize_device_id(id);
        let mut from = Vec::new();
        self.rules.retain(|r| {
            let drop = r.event == RuleEvent::Used
                && r.device_match.is_exact()
                && normalize_device_id(&r.device) == id
                && !r.profile.eq_ignore_ascii_case(keep);
            if drop && !from.contains(&r.profile) {
                from.push(r.profile.clone());
            }
            !drop
        });
        from
    }

    /// Profiles reached by using a device ("used" triggers).
    pub fn device_owner(&self, id: &str) -> Option<&str> {
        let id = normalize_device_id(id);
        self.rules
            .iter()
            .filter(|r| {
                r.enabled && r.event == RuleEvent::Used && r.device_match.matches(&r.device, &id)
            })
            .min_by_key(|r| &r.device_match)
            .map(|r| r.profile.as_str())
    }
}

#[cfg(test)]
mod tests;
