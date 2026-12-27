//! Settings window (separate process, `deskshift.exe --settings`).
//!
//! Built with egui/eframe (glow backend). It edits `config.toml` and tells
//! the background process to reload when saved. Device identification uses
//! its own raw-input listener thread; while identifying or testing a
//! profile, the background process is asked to hold automatic switching.

mod active_displays;
mod device_watch;
mod display_test;
mod numbers;
mod placement;
mod work;

use crate::audio::{self, AudioDeviceInfo, AudioFlow};
use crate::config::{Config, Hotkey, KeptDisplay, MonitorInput, Rule, RuleEvent, SafeSetup, Theme};
use crate::display::Projection;
use crate::display::ddc::{self, DdcInfo};
use crate::display::mccs::InputSource;
use crate::display::win32::{self as disp, MonitorInfo, RawConfig};
use crate::input::win32::{self as inp, DeviceInfo};
use crate::input::{DeviceKind, InputKind, normalize_device_id};
use crate::input::{DeviceMatch, forget_identity, model, physical_id};
use crate::platform::window::{Event, Flow, WindowOptions, run_message_loop};
use crate::platform::{self, SingleInstance};
use anyhow::Result;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(15);
/// Ignore input this soon after starting identification (the click that
/// pressed the "Identify" button must not count).
const IDENTIFY_GRACE: Duration = Duration::from_millis(350);
const TEST_REVERT: Duration = Duration::from_secs(15);

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Profiles,
    Monitors,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum IdentifyTarget {
    /// Pick the device of a trigger (any key press or click).
    Rule(usize),
}

struct Identify {
    target: IdentifyTarget,
    started: Instant,
}

/// Standard inputs offered when a monitor doesn't report its own list.
const FALLBACK_INPUTS: [u8; 6] = [0x0F, 0x10, 0x11, 0x12, 0x03, 0x01];

struct TestRun {
    profile: String,
    snapshot: Option<RawConfig>,
    original_inputs: Vec<MonitorInput>,
    /// Displays turned on to switch their input.
    woken: Vec<String>,
    /// What Windows did differently.
    notes: Vec<String>,
    deadline: Instant,
}

/// A profile name being edited. Only valid names reach the configuration;
/// meanwhile the profile keeps the name it had before.
struct NameEdit {
    profile: usize,
    original: String,
    text: String,
}

impl NameEdit {
    fn change(&mut self, config: &mut Config, text: String) {
        self.text = text;
        if config.rename_profile(self.profile, &self.text).is_err() {
            // Can't fail: the name was this profile's own a moment ago.
            let _ = config.rename_profile(self.profile, &self.original);
        }
    }

    fn error(&self, config: &Config) -> Option<String> {
        config
            .check_profile_name(self.profile, &self.text)
            .err()
            .map(|e| e.to_string())
    }
}

/// How long messages other than errors stay in the bottom bar.
const STATUS_TIME: Duration = Duration::from_secs(10);

struct Status {
    text: String,
    error: bool,
    at: Instant,
}

/// Deferred actions (collected while drawing, applied afterwards).
enum Action {
    Select(usize),
    Activate(usize),
    AddProfile,
    DeleteProfile(usize),
    DuplicateProfile(usize),
    /// Swap a profile with the one at the second index.
    MoveProfile(usize, usize),
    Identify(IdentifyTarget),
    CancelIdentify,
    OpenDisplaySettings,
    Capture(usize),
    OpenDisplayConfiguration(usize),
    RemoveDisplayConfiguration(usize),
    DisableDisplay(usize, usize),
    EnableDisplay(usize, usize),
    /// Leave a display as it is: profile, monitor id and name.
    KeepDisplay(usize, String, String),
    SetKeepNew(usize, bool),
    /// Stop leaving it as it is, which turns it off.
    UnkeepDisplay(usize, String, String),
    Arrange(usize, crate::display::DisplayLayout),
    ClearLayout(usize),
    SetProjection(usize, Option<Projection>),
    Test(usize),
    ConfirmDisplayTest(usize),
    TestWithInputs(usize),
    KeepTest,
    RevertTest,
    RefreshHardware,
    ShowNumbers,
    RefreshDevices,
    Save,
    Discard,
    ReloadConfig,
    OpenConfig,
    StartFresh,
    OverwriteConfig,
    SetStartup(bool),
    SetAutomation(bool),
    StartService,
    ReadInputs,
    SetInput(usize, String, String, Option<InputSource>),
    SetOffAgain(usize, String, bool),
    SetHome(String, String, Option<InputSource>),
    /// Save the current displays and audio devices for the emergency hotkey.
    SaveSafeSetup,
    AskSwitchInput(String, String, InputSource),
    ConfirmSwitchInput,
    /// Add a trigger for a profile; hotkey triggers start recording.
    AddRule(String, RuleEvent),
    DeleteRule(usize),
    RecordHotkey(Option<usize>),
    /// The combination being chosen instead of pressed.
    ChooseHotkey(Hotkey),
    /// Take the chosen combination.
    UseHotkey(usize, Hotkey),
    SetRuleEvent(usize, RuleEvent),
    SetRuleDevice(usize, String),
    SetAllowNoDisplay(usize, bool),
    AddAudio(usize, AudioFlow),
    SetAudio(usize, AudioFlow, Vec<audio::AudioEndpoint>),
}

struct SettingsApp {
    display_draft: Option<usize>,
    watch: device_watch::Watch,
    placement: placement::Placement,
    path: PathBuf,
    config: Config,
    saved: Config,
    /// Why the file could not be loaded. Saving is blocked meanwhile, so
    /// the user's damaged file is never overwritten without a backup.
    load_error: Option<String>,
    name_edit: Option<NameEdit>,
    /// The user agreed to replace whatever is in the file on the next save.
    overwrite: bool,
    /// The file changed outside this window: ask before saving.
    confirm_overwrite: bool,
    selected: Option<usize>,
    tab: Tab,
    devices: Vec<DeviceInfo>,
    pnp: Vec<(String, String)>,
    monitors: Vec<MonitorInfo>,
    modes: Vec<active_displays::Supported>,
    identify: Option<Identify>,
    test: Option<TestRun>,
    /// A slow hardware change running in the background.
    work: Option<work::Work>,
    status: Option<Status>,
    startup: bool,
    confirm_delete: Option<usize>,
    confirm_close: bool,
    allow_close: bool,
    held: bool,
    service_running: bool,
    active_profile: Option<String>,
    /// Automatic switching in the tray app right now, `None` if unknown.
    paused: Option<bool>,
    ddc: Vec<DdcInfo>,
    ddc_rx: Option<Receiver<Vec<DdcInfo>>>,
    /// Inputs changed while they were being read: read them again.
    ddc_again: bool,
    /// Pending "switch input now" confirmation: (monitor, name, input).
    confirm_test: Option<usize>,
    confirm_input: Option<(String, String, InputSource)>,
    /// Hotkey trigger (rule index) whose keys are being recorded.
    recording_hotkey: Option<usize>,
    /// The combination chosen in the prompt; `vk` is 0 without a key.
    chosen_hotkey: Hotkey,
    /// Why the last key combination was refused, for the recording prompt.
    hotkey_error: Option<String>,
    audio_out: Vec<AudioDeviceInfo>,
    audio_in: Vec<AudioDeviceInfo>,
}

/// Load a CJK-capable system font as a fallback so device and monitor names
/// in Chinese / Japanese / Korean render correctly.
fn install_fonts(ctx: &egui::Context) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    for file in ["msjh.ttc", "msyh.ttc", "YuGothM.ttc", "malgun.ttf"] {
        let path = PathBuf::from(&windir).join("Fonts").join(file);
        if let Ok(bytes) = std::fs::read(&path) {
            let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
                .into_iter()
                .map(|family| egui::epaint::text::InsertFontFamily {
                    family,
                    priority: egui::epaint::text::FontPriority::Lowest,
                })
                .collect();
            ctx.add_font(egui::epaint::text::FontInsert::new(
                "system-cjk",
                egui::FontData::from_owned(bytes),
                families,
            ));
            return;
        }
    }
}

fn apply_theme(ctx: &egui::Context, theme: Theme) {
    ctx.set_theme(match theme {
        Theme::System => egui::ThemePreference::System,
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    });
}

impl Drop for Identify {
    fn drop(&mut self) {
        inp::unregister();
    }
}

impl SettingsApp {
    fn new(cc: &eframe::CreationContext<'_>, path: PathBuf) -> Self {
        install_fonts(&cc.egui_ctx);
        let (config, load_error) = match Config::load(&path) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(format!("{e:#}"))),
        };
        apply_theme(&cc.egui_ctx, config.settings.theme);
        cc.egui_ctx.all_styles_mut(|style| {
            for (kind, font) in &mut style.text_styles {
                font.size = font.size.max(if *kind == egui::TextStyle::Small {
                    13.0
                } else {
                    14.0
                });
            }
            style.visuals.weak_text_color = Some(if style.visuals.dark_mode {
                Color32::from_gray(170)
            } else {
                Color32::from_gray(88)
            });
            style.spacing.interact_size.y = 32.0;
            style.spacing.item_spacing.y = 6.0;
            let scroll = &mut style.spacing.scroll;
            scroll.bar_inner_margin = 10.0;
            scroll.floating_allocated_width = scroll.bar_width + scroll.bar_inner_margin;
        });
        let mut app = Self {
            display_draft: None,
            watch: device_watch::Watch::start(cc.egui_ctx.clone()),
            placement: Default::default(),
            path,
            saved: config.clone(),
            load_error,
            name_edit: None,
            overwrite: false,
            confirm_overwrite: false,
            selected: (!config.profiles.is_empty()).then_some(0),
            config,
            tab: Tab::Profiles,
            devices: Vec::new(),
            pnp: Vec::new(),
            monitors: Vec::new(),
            modes: Vec::new(),
            identify: None,
            test: None,
            work: None,
            status: None,
            startup: platform::startup_enabled(),
            confirm_delete: None,
            confirm_close: false,
            allow_close: false,
            held: false,
            service_running: platform::service_running(),
            active_profile: None,
            paused: None,
            ddc: Vec::new(),
            ddc_rx: None,
            ddc_again: false,
            confirm_test: None,
            confirm_input: None,
            recording_hotkey: None,
            chosen_hotkey: Hotkey::default(),
            hotkey_error: None,
            audio_out: Vec::new(),
            audio_in: Vec::new(),
        };
        app.set_service_status(platform::service_status());
        app.refresh_hardware();
        app.start_ddc_probe(&cc.egui_ctx);
        app
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status {
            text: text.into(),
            error,
            at: Instant::now(),
        });
    }

    fn set_service_status(&mut self, status: Option<platform::ServiceStatus>) {
        self.paused = status.as_ref().map(|s| s.paused);
        self.active_profile = status.and_then(|s| s.active);
    }

    /// Is automatic switching on right now?
    fn automation(&self) -> bool {
        self.paused.map_or(self.config.settings.auto_switch, |p| !p)
    }

    /// Applies at once, like the tray menu, and is remembered. Other
    /// unsaved changes stay unsaved.
    fn set_automation(&mut self, on: bool) {
        if let Err(e) = Config::save_auto_switch(&self.path, on) {
            self.set_status(format!("Automation not changed: {e:#}"), true);
            return;
        }
        self.config.settings.auto_switch = on;
        self.saved.settings.auto_switch = on;
        self.paused = self.paused.map(|_| !on);
        platform::notify_config_changed();
        // The tray keeps its own pause across a reload.
        platform::notify_paused(!on);
    }

    fn dirty(&self) -> bool {
        self.config != self.saved
    }

    fn set_hold(&mut self, hold: bool) {
        if self.held != hold {
            self.held = hold;
            // Tests must not reach a DeskShift that is really running.
            if !cfg!(test) {
                platform::notify_hold(hold);
            }
        }
    }

    /// Rule indices shift when a rule is removed: drop pending per-rule
    /// interactions so they cannot land on the wrong trigger.
    fn forget_rule_indices(&mut self) {
        self.recording_hotkey = None;
        if self
            .identify
            .as_ref()
            .is_some_and(|id| matches!(id.target, IdentifyTarget::Rule(_)))
        {
            self.identify = None;
            self.set_hold(false);
        }
    }

    /// Profiles moved in the list: follow them.
    fn remap_profiles(&mut self, to: impl Fn(usize) -> usize) {
        for i in [&mut self.selected, &mut self.display_draft]
            .into_iter()
            .flatten()
        {
            *i = to(*i);
        }
        if let Some(n) = &mut self.name_edit {
            n.profile = to(n.profile);
        }
    }

    fn refresh_hardware(&mut self) {
        if let Err(e) = self.refresh_devices() {
            self.set_status(format!("Device scan failed: {e:#}"), true);
        }
        self.monitors = disp::list_monitors().unwrap_or_default();
        self.modes = active_displays::all_modes(&self.monitors);
        self.refresh_audio();
        self.service_running = platform::service_running();
    }

    fn refresh_audio(&mut self) {
        if let Ok(devices) = audio::win32::list(AudioFlow::Output) {
            self.audio_out = devices;
        }
        if let Ok(devices) = audio::win32::list(AudioFlow::Input) {
            self.audio_in = devices;
        }
    }

    /// A device was chosen for trigger `k`. A device can only lead to one
    /// profile through "keyboard / mouse used", so take it from others.
    fn claim_device(&mut self, k: usize) {
        let Some(r) = self.config.rules.get(k) else {
            return;
        };
        if r.event != RuleEvent::Used || r.device.is_empty() || !r.device_match.is_exact() {
            return;
        }
        let (device, profile) = (r.device.clone(), r.profile.clone());
        let from = self.config.unassign_device(&device, &profile);
        if !from.is_empty() {
            // Rule indices shifted.
            self.forget_rule_indices();
            let (label, _) = self.device_label(&device);
            self.set_status(
                format!(
                    "Moved '{label}' from '{}' to '{profile}'.",
                    from.join("', '")
                ),
                false,
            );
        }
    }

    fn refresh_devices(&mut self) -> Result<()> {
        let devices = inp::list_devices()?;
        self.pnp = inp::pnp_devices()?;
        self.devices = devices;
        self.clear_device_cache();
        Ok(())
    }

    fn clear_device_cache(&self) {
        for id in self
            .devices
            .iter()
            .map(|d| &d.id)
            .chain(self.pnp.iter().map(|d| &d.0))
        {
            forget_identity(id);
        }
    }

    fn device_label(&self, id: &str) -> (String, bool) {
        if id.starts_with("pnp:") {
            return self
                .pnp
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(id))
                .map(|(_, name)| (name.clone(), true))
                .unwrap_or_else(|| (format!("Not connected · {}", &id[4..]), false));
        }
        let key = normalize_device_id(id);
        match self
            .devices
            .iter()
            .find(|d| normalize_device_id(&d.id) == key)
        {
            Some(d) => (
                d.name
                    .clone()
                    .unwrap_or_else(|| format!("Unnamed {}", d.kind)),
                true,
            ),
            None => ("Not connected".into(), false),
        }
    }

    /// Read monitor inputs over DDC/CI on a background thread (slow).
    fn start_ddc_probe(&mut self, ctx: &egui::Context) {
        if self.ddc_rx.is_some() {
            self.ddc_again = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = ddc::probe(true).unwrap_or_default();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.ddc_rx = Some(rx);
    }

    fn record_hotkey(&mut self, rule: usize) {
        self.recording_hotkey = Some(rule);
        self.hotkey_error = None;
        self.chosen_hotkey = self
            .config
            .rules
            .get(rule)
            .and_then(|r| r.keys)
            .unwrap_or(Hotkey {
                ctrl: true,
                alt: true,
                ..Default::default()
            });
    }

    /// Set the hotkey of a trigger and end the recording. A refused
    /// combination keeps the prompt open with the reason.
    fn use_hotkey(&mut self, i: usize, hk: Hotkey) -> bool {
        let other = |(j, r): &(usize, &Rule)| *j != i && r.active_hotkey() == Some(hk);
        self.hotkey_error = if let Err(e) = hk.check() {
            Some(e)
        } else if crate::config::hotkey::reserved().contains(&hk) {
            Some(format!(
                "{hk} is reserved by DeskShift. Try another combination."
            ))
        } else {
            self.config
                .rules
                .iter()
                .enumerate()
                .find(other)
                .map(|(_, r)| {
                    format!(
                        "{hk} is already used by '{}'. Try another combination.",
                        r.describe()
                    )
                })
        };
        if self.hotkey_error.is_some() {
            return false;
        }
        self.recording_hotkey = None;
        if let Some(rule) = self.config.rules.get_mut(i) {
            rule.keys = Some(hk);
            self.set_status(format!("Hotkey set to {hk}. Save to activate it."), false);
        }
        true
    }

    /// While recording a hotkey, take the next key press with modifiers.
    fn poll_hotkey(&mut self, ctx: &egui::Context) {
        let Some(i) = self.recording_hotkey else {
            self.hotkey_error = None;
            return;
        };
        let presses: Vec<(egui::Key, egui::Modifiers)> = ctx.input(|inp| {
            inp.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    } => Some((physical_key.unwrap_or(*key), *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (key, m) in presses {
            if key == egui::Key::Escape {
                self.recording_hotkey = None;
                return;
            }
            // These move through the prompt's controls.
            use egui::Key::{Enter, Space, Tab};
            if !m.ctrl && !m.alt && matches!(key, Tab | Enter | Space) {
                continue;
            }
            let Some(hk) = Hotkey::from_parts(m.ctrl, m.alt, m.shift, false, key.name()) else {
                self.hotkey_error = Some(if m.ctrl || m.alt {
                    format!(
                        "{} can't be used. Pick a letter, digit, F-key or arrow.",
                        key.name()
                    )
                } else {
                    "Hold Ctrl or Alt while pressing the key.".into()
                });
                continue;
            };
            if self.use_hotkey(i, hk) {
                return;
            }
        }
    }

    fn poll_ddc(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.ddc_rx
            && let Ok(v) = rx.try_recv()
        {
            self.ddc = v;
            self.ddc_rx = None;
            if std::mem::take(&mut self.ddc_again) {
                self.start_ddc_probe(ctx);
            }
        }
    }

    fn ddc_for(&self, monitor: &str) -> Option<&DdcInfo> {
        self.ddc
            .iter()
            .find(|d| d.device_path.eq_ignore_ascii_case(monitor))
    }

    /// Inputs to offer for a monitor: its own list if reported, else the
    /// common standard ones; always including `extra`.
    fn input_options(&self, monitor: &str, extra: &[InputSource]) -> Vec<InputSource> {
        let mut v: Vec<InputSource> = match self.ddc_for(monitor).and_then(|d| d.supported.clone())
        {
            Some(list) if !list.is_empty() => list,
            _ => FALLBACK_INPUTS.iter().map(|&c| InputSource(c)).collect(),
        };
        for e in extra {
            if !v.contains(e) {
                v.push(*e);
            }
        }
        v
    }

    fn monitor_owner(&self, device_path: &str) -> Vec<&str> {
        let key = device_path.to_ascii_lowercase();
        self.config
            .profiles
            .iter()
            .filter(|p| {
                p.display
                    .as_ref()
                    .is_some_and(|d| d.monitor_set().contains(&key))
            })
            .map(|p| p.name.as_str())
            .collect()
    }

    /// Continue with `c`, read from the file, dropping unsaved changes.
    fn adopt(&mut self, ctx: &egui::Context, c: Config) {
        self.selected = match self.selected {
            Some(i) if i < c.profiles.len() => Some(i),
            _ => (!c.profiles.is_empty()).then_some(0),
        };
        self.saved = c.clone();
        self.config = c;
        self.load_error = None;
        self.overwrite = false;
        self.display_draft = None;
        self.name_edit = None;
        self.confirm_delete = None;
        self.confirm_test = None;
        self.forget_rule_indices();
        apply_theme(ctx, self.config.settings.theme);
        // The tray may still use the previous contents.
        platform::notify_config_changed();
    }

    /// Pick up changes made by the CLI or an editor, unless that would
    /// interrupt something here. Saving checks again.
    fn sync_with_file(&mut self, ctx: &egui::Context) {
        if self.dirty()
            || self.load_error.is_some()
            || self.overwrite
            || self.name_edit.is_some()
            || self.display_draft.is_some()
            || self.waiting()
            || self.confirm_delete.is_some()
            || self.confirm_test.is_some()
        {
            return;
        }
        // A missing file loads as an empty config; keep what is shown instead.
        if self.path.exists()
            && let Ok(c) = Config::load(&self.path)
            && c != self.saved
        {
            self.adopt(ctx, c);
            self.set_status("Loaded changes made outside this window.", false);
        }
    }

    /// Is the window recording, identifying, testing or changing hardware?
    fn waiting(&self) -> bool {
        self.identify.is_some()
            || self.recording_hotkey.is_some()
            || self.test.is_some()
            || self.work.is_some()
    }

    /// Stop recording / identifying once its trigger is out of sight: the
    /// next key press would otherwise silently change it.
    fn cancel_hidden_prompts(&mut self) {
        let visible = |k: usize| {
            self.tab == Tab::Profiles
                && self
                    .selected
                    .and_then(|i| self.config.profiles.get(i))
                    .zip(self.config.rules.get(k))
                    .is_some_and(|(p, r)| r.profile.eq_ignore_ascii_case(&p.name))
        };
        let target = self.identify.as_ref().map(|id| {
            let IdentifyTarget::Rule(k) = id.target;
            k
        });
        if self.recording_hotkey.or(target).is_some()
            && !self.recording_hotkey.into_iter().chain(target).all(visible)
        {
            self.forget_rule_indices();
        }
    }

    /// Load the file again after it could not be read.
    fn reload_config(&mut self, ctx: &egui::Context) {
        match Config::load(&self.path) {
            Ok(c) => {
                self.adopt(ctx, c);
                self.set_status("Configuration loaded.", false);
            }
            Err(e) => self.load_error = Some(format!("{e:#}")),
        }
    }

    fn save(&mut self) {
        if self.load_error.is_some() {
            return;
        }
        if let Some(e) = self.name_edit.as_ref().and_then(|n| n.error(&self.config)) {
            self.set_status(format!("Not saved: {e}"), true);
            return;
        }
        for p in &self.config.profiles {
            if p.display.is_some()
                && let Some(e) = p.inputs.iter().find(|e| p.keeps(&e.monitor))
            {
                self.set_status(
                    format!(
                        "{}: set {} to On or Off, or choose Keep current for its input.",
                        p.name, e.name
                    ),
                    true,
                );
                return;
            }
        }
        for p in &self.config.profiles {
            if let Some(e) = p.mirrored_input() {
                self.set_status(
                    format!(
                        "{}: choose Own picture for {}, or Keep current for its input.",
                        p.name, e.name
                    ),
                    true,
                );
                return;
            }
        }
        if !self.overwrite && !Config::load(&self.path).is_ok_and(|c| c == self.saved) {
            self.confirm_overwrite = true;
            return;
        }
        match self.config.save(&self.path) {
            Ok(()) => {
                self.overwrite = false;
                self.saved = self.config.clone();
                platform::notify_config_changed();
                self.status = None;
            }
            Err(e) => self.set_status(format!("Not saved: {e:#}"), true),
        }
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Select(i) => self.selected = Some(i),
            Action::Activate(i) => {
                let profile = &self.saved.profiles[i];
                match platform::activate_profile(i, profile, self.is_active(i)) {
                    Ok(()) => {
                        self.set_status(format!("Requested to apply {}.", profile.name), false)
                    }
                    Err(e) => self.set_status(format!("Could not apply profile: {e:#}"), true),
                }
            }
            Action::AddProfile => {
                let mut n = self.config.profiles.len() + 1;
                let name = loop {
                    let candidate = format!("Desk {n}");
                    if self.config.profile(&candidate).is_none() {
                        break candidate;
                    }
                    n += 1;
                };
                self.config.profile_mut_or_create(&name);
                self.selected = Some(self.config.profiles.len() - 1);
            }
            Action::DeleteProfile(i) => {
                self.display_draft = None;
                self.name_edit = None;
                let name = self.config.profiles.remove(i).name;
                self.config
                    .rules
                    .retain(|r| !r.profile.eq_ignore_ascii_case(&name));
                self.forget_rule_indices();
                // Profile indices shift too.
                if self.identify.is_some() {
                    self.identify = None;
                    self.set_hold(false);
                }
                self.selected = if self.config.profiles.is_empty() {
                    None
                } else {
                    Some(i.saturating_sub(1))
                };
            }
            Action::DuplicateProfile(i) => {
                let new = self.config.duplicate_profile(i);
                let name = self.config.profiles[new].name.clone();
                self.remap_profiles(|k| if k >= new { k + 1 } else { k });
                self.selected = Some(new);
                self.set_status(
                    format!("Created '{name}' with the same actions. Triggers are not copied."),
                    false,
                );
            }
            Action::MoveProfile(a, b) => {
                self.config.profiles.swap(a, b);
                self.remap_profiles(|k| match k {
                    k if k == a => b,
                    k if k == b => a,
                    k => k,
                });
            }
            Action::Identify(target) => {
                self.identify = None;
                if let Err(e) = self.watch.listen() {
                    self.set_status(format!("Cannot identify device: {e:#}"), true);
                    return;
                }
                self.identify = Some(Identify {
                    target,
                    started: Instant::now(),
                });
                self.set_hold(true);
            }
            Action::CancelIdentify => {
                self.identify = None;
                self.set_hold(false);
            }
            Action::OpenDisplaySettings => {
                if let Err(e) = std::process::Command::new("explorer.exe")
                    .arg("ms-settings:display")
                    .spawn()
                {
                    self.set_status(
                        format!("Open Windows Settings → System → Display manually ({e})."),
                        true,
                    );
                }
            }
            Action::OpenDisplayConfiguration(i) => {
                self.display_draft = Some(i);
                if self.config.profiles[i].projection.is_none() {
                    self.apply(ctx, Action::Capture(i));
                }
            }
            Action::RemoveDisplayConfiguration(i) => {
                self.display_draft = None;
                let p = &mut self.config.profiles[i];
                p.clear_layout();
                p.inputs.clear();
                p.allow_no_display = false;
            }
            Action::DisableDisplay(i, index) => {
                let p = &mut self.config.profiles[i];
                if let Some(layout) = &mut p.display {
                    let off = layout.monitors[index].clone();
                    active_displays::deselect(layout, index);
                    p.active_displays = true;
                    p.set_off(KeptDisplay {
                        monitor: off.device_path,
                        name: off.name,
                    });
                }
            }
            Action::KeepDisplay(i, monitor, name) => {
                let p = &mut self.config.profiles[i];
                let Some(layout) = &mut p.display else { return };
                let same = |m: &crate::display::MonitorLayout| {
                    m.device_path.eq_ignore_ascii_case(&monitor)
                };
                if let Some(j) = layout.monitors.iter().position(same) {
                    active_displays::deselect(layout, j);
                }
                // The last display of the layout can't be taken out of it.
                let in_layout = layout.monitors.iter().any(same);
                p.off_displays
                    .retain(|k| !k.monitor.eq_ignore_ascii_case(&monitor));
                if !in_layout && (p.is_new(&monitor) || !p.keeps(&monitor)) {
                    p.keep_displays.push(KeptDisplay { monitor, name });
                    p.active_displays = true;
                }
            }
            Action::UnkeepDisplay(i, monitor, name) => {
                let p = &mut self.config.profiles[i];
                p.keep_displays
                    .retain(|k| !k.monitor.eq_ignore_ascii_case(&monitor));
                p.set_off(KeptDisplay { monitor, name });
            }
            Action::SetKeepNew(i, on) => match disp::list_monitors() {
                Ok(monitors) => {
                    let known = monitors.iter().map(|m| KeptDisplay {
                        monitor: m.device_path.clone(),
                        name: m.name.clone(),
                    });
                    self.config.profiles[i].set_keep_new(on, known.collect());
                    self.monitors = monitors;
                }
                Err(e) => {
                    self.set_status(format!("Can't read the connected displays: {e:#}"), true)
                }
            },
            Action::EnableDisplay(i, index) => {
                let Some(m) = self.monitors.get(index) else {
                    return;
                };
                match disp::selection_mode(m) {
                    Ok(mode) => {
                        if let Some(layout) = &mut self.config.profiles[i].display {
                            layout.monitors.push(mode);
                            active_displays::arrange(layout, None);
                            let p = &mut self.config.profiles[i];
                            p.active_displays = true;
                            for list in [&mut p.keep_displays, &mut p.off_displays] {
                                list.retain(|k| !k.monitor.eq_ignore_ascii_case(&m.device_path));
                            }
                        }
                    }
                    Err(e) => self.set_status(format!("{e:#}"), true),
                }
            }
            Action::Capture(i) => match disp::capture_layout() {
                Ok(layout) => match layout.validate() {
                    Ok(()) => {
                        if let Ok(monitors) = disp::list_monitors() {
                            self.monitors = monitors;
                        }
                        let p = &mut self.config.profiles[i];
                        p.active_displays = true;
                        p.capture(layout);
                        if let Some(layout) = &mut p.display {
                            active_displays::arrange(layout, None);
                        }
                        self.set_status("Current layout captured.", false);
                    }
                    Err(e) => {
                        self.set_status(format!("Current layout can't be restored: {e}"), true)
                    }
                },
                Err(e) => self.set_status(format!("Capture failed: {e:#}"), true),
            },
            Action::SaveSafeSetup => match disp::capture_layout()
                .and_then(|l| Ok(l.validate().map(|()| l)?))
            {
                Ok(layout) => {
                    self.refresh_audio();
                    let current = |devices: &[audio::AudioDeviceInfo]| {
                        devices.iter().find(|d| d.is_default).map(|d| d.endpoint())
                    };
                    self.config.safety = Some(SafeSetup {
                        display: Some(layout),
                        audio_output: current(&self.audio_out),
                        audio_input: current(&self.audio_in),
                    });
                    self.set_status("Current setup captured. Save to keep it.", false);
                }
                Err(e) => self.set_status(format!("The current setup can't be saved: {e:#}"), true),
            },
            Action::Arrange(i, mut layout) => {
                layout.sync_mirrors();
                self.config.profiles[i].display = Some(layout);
                self.config.profiles[i].active_displays = true;
            }
            Action::ClearLayout(i) => {
                self.display_draft = Some(i);
                self.config.profiles[i].clear_layout();
            }
            Action::SetProjection(i, mode) => self.config.profiles[i].projection = mode,
            Action::ConfirmDisplayTest(i) => self.confirm_test = Some(i),
            Action::Test(i) => self.start_test(ctx, i, false),
            Action::TestWithInputs(i) => self.start_test(ctx, i, true),
            Action::KeepTest => {
                if let Some(t) = self.test.take() {
                    if !t.original_inputs.is_empty() {
                        self.start_ddc_probe(ctx);
                    }
                    self.set_status(format!("Kept '{}'.", t.profile), false);
                }
                self.set_hold(false);
                self.watch.display_changed(ctx);
            }
            Action::RevertTest => self.revert_test(ctx),
            Action::ShowNumbers => self.show_numbers(),
            Action::RefreshHardware => self.watch.refresh(ctx),
            Action::RefreshDevices => self.watch.refresh(ctx),
            Action::Save => self.save(),
            Action::Discard => {
                self.display_draft = None;
                self.name_edit = None;
                // Recording / identifying may target a trigger that is gone now.
                self.forget_rule_indices();
                self.status = None;
                self.config = self.saved.clone();
                apply_theme(ctx, self.config.settings.theme);
                if self
                    .selected
                    .is_some_and(|i| i >= self.config.profiles.len())
                {
                    self.selected = (!self.config.profiles.is_empty()).then_some(0);
                }
            }
            Action::ReloadConfig => self.reload_config(ctx),
            Action::OpenConfig => {
                if let Err(e) = std::process::Command::new("notepad.exe")
                    .arg(&self.path)
                    .spawn()
                {
                    self.set_status(format!("Could not open the file: {e}"), true);
                }
            }
            Action::StartFresh => match Config::back_up(&self.path) {
                Ok(backup) => {
                    self.load_error = None;
                    self.overwrite = true;
                    self.set_status(format!("Old file kept as {}.", backup.display()), false);
                }
                Err(e) => self.set_status(format!("Backup failed: {e:#}"), true),
            },
            Action::OverwriteConfig => {
                self.overwrite = true;
                self.save();
                // If that failed, ask again next time.
                self.overwrite = false;
            }
            Action::SetAutomation(on) => self.set_automation(on),
            Action::SetStartup(on) => match platform::set_startup(on) {
                Ok(()) => self.startup = platform::startup_enabled(),
                Err(e) => self.set_status(format!("{e:#}"), true),
            },
            Action::ReadInputs => self.start_ddc_probe(ctx),
            Action::SetInput(i, monitor, name, input) => {
                self.display_draft = Some(i);
                let p = &mut self.config.profiles[i];
                if let Some(input) = input {
                    if let Some(e) = p
                        .inputs
                        .iter_mut()
                        .find(|e| e.monitor.eq_ignore_ascii_case(&monitor))
                    {
                        e.input = input;
                    } else {
                        p.inputs.push(MonitorInput {
                            monitor,
                            name,
                            input,
                            off_again: false,
                        });
                    }
                } else {
                    p.inputs
                        .retain(|e| !e.monitor.eq_ignore_ascii_case(&monitor));
                }
                if p.inputs.is_empty() {
                    p.allow_no_display = false;
                }
            }
            Action::SetOffAgain(i, monitor, off_again) => {
                self.display_draft = Some(i);
                for e in &mut self.config.profiles[i].inputs {
                    if e.monitor.eq_ignore_ascii_case(&monitor) {
                        e.off_again = off_again;
                    }
                }
            }
            Action::SetHome(monitor, name, input) => match input {
                Some(h) => self.config.set_home_input(&monitor, &name, h),
                None => self
                    .config
                    .monitors
                    .retain(|m| !m.monitor.eq_ignore_ascii_case(&monitor)),
            },
            Action::AskSwitchInput(m, n, input) => self.confirm_input = Some((m, n, input)),
            Action::ConfirmSwitchInput => {
                if let Some((monitor, name, input)) = self.confirm_input.take() {
                    self.switch_input(ctx, monitor, name, input);
                }
            }
            Action::AddRule(profile, event) => {
                if event == RuleEvent::Hotkey {
                    self.config.rules.push(Rule::hotkey("", None, &profile));
                    self.record_hotkey(self.config.rules.len() - 1);
                } else {
                    self.config
                        .rules
                        .push(Rule::device("", event, "", &profile));
                    let k = self.config.rules.len() - 1;
                    if event != RuleEvent::Used {
                        self.apply(ctx, Action::RefreshDevices);
                    } else if self.identify.is_none() {
                        self.apply(ctx, Action::Identify(IdentifyTarget::Rule(k)));
                    }
                }
            }
            Action::SetRuleEvent(k, event) => {
                let Some(r) = self.config.rules.get_mut(k) else {
                    return;
                };
                // It means the opposite for the other event.
                r.at_startup &= event == r.event;
                r.event = event;
                r.restore_on_unplug &= event == RuleEvent::Connected;
                r.restore_on_replug &= event == RuleEvent::Disconnected;
                if event == RuleEvent::Used && r.device.starts_with("pnp:") {
                    r.device.clear();
                    r.device_match = DeviceMatch::Exact;
                }
                if self
                    .identify
                    .as_ref()
                    .is_some_and(|id| id.target == IdentifyTarget::Rule(k))
                {
                    self.identify = None;
                }
                if event == RuleEvent::Hotkey {
                    r.device.clear();
                    r.device_match = DeviceMatch::Exact;
                    self.record_hotkey(k);
                } else {
                    r.keys = None;
                    if self.recording_hotkey == Some(k) {
                        self.recording_hotkey = None;
                    }
                    self.claim_device(k);
                    if event != RuleEvent::Used {
                        self.apply(ctx, Action::RefreshDevices);
                    }
                }
            }
            Action::SetRuleDevice(k, device) => {
                if let Some(r) = self.config.rules.get_mut(k) {
                    if !r.device.eq_ignore_ascii_case(&device) {
                        r.device_match = DeviceMatch::Exact;
                    }
                    r.device = device;
                    self.claim_device(k);
                }
            }
            Action::SetAllowNoDisplay(i, allow) => self.config.profiles[i].allow_no_display = allow,
            Action::AddAudio(i, flow) => {
                let present = if flow == AudioFlow::Output {
                    &self.audio_out
                } else {
                    &self.audio_in
                };
                match present.iter().find(|d| d.is_default).or(present.first()) {
                    Some(d) => *self.config.profiles[i].audio_mut(flow) = vec![d.endpoint()],
                    None => self.set_status(format!("No audio {flow} devices found."), true),
                }
            }
            Action::SetAudio(i, flow, list) => *self.config.profiles[i].audio_mut(flow) = list,
            Action::DeleteRule(k) => {
                self.config.rules.remove(k);
                self.forget_rule_indices();
            }
            Action::RecordHotkey(Some(k)) => self.record_hotkey(k),
            Action::RecordHotkey(None) => self.recording_hotkey = None,
            Action::ChooseHotkey(hk) => {
                self.chosen_hotkey = hk;
                self.hotkey_error = None;
            }
            Action::UseHotkey(k, hk) => {
                self.use_hotkey(k, hk);
            }
            Action::StartService => {
                if let Ok(exe) = std::env::current_exe() {
                    let mut cmd = std::process::Command::new(exe);
                    if self.path != Config::default_path() {
                        cmd.arg("--config").arg(&self.path);
                    }
                    match cmd.spawn() {
                        Ok(_) => self.set_status("Started DeskShift in the system tray.", false),
                        Err(e) => self.set_status(format!("Could not start: {e}"), true),
                    }
                }
            }
        }
    }

    /// Consume input events from the listener thread.
    fn poll_identify(&mut self) {
        let found = self.watch.input.try_recv().ok();
        let Some(id) = &self.identify else { return };
        if id.started.elapsed() > IDENTIFY_TIMEOUT {
            self.identify = None;
            self.set_hold(false);
            self.set_status("Identification timed out.", false);
            return;
        }
        if id.started.elapsed() < IDENTIFY_GRACE {
            return;
        }
        let target = id.target;
        let Some(device) = found else { return };
        self.identify = None;
        self.set_hold(false);
        self.devices = inp::list_devices().unwrap_or_default();
        let (label, _) = self.device_label(&device);
        let IdentifyTarget::Rule(k) = target;
        if let Some(r) = self.config.rules.get_mut(k) {
            forget_identity(&device);
            r.device_match = DeviceMatch::Exact;
            r.device = device;
            self.set_status(format!("Device set to '{label}'. Save to keep it."), false);
            self.claim_device(k);
        }
    }

    // ----- drawing -----

    /// Shown instead of the tabs while the configuration can't be read.
    fn load_error_page(&self, ui: &mut egui::Ui, error: &str, actions: &mut Vec<Action>) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(
                        ui,
                        "Could not read your configuration",
                        "Your file has not been changed. Fix it and try again, or start over with a backup.",
                    );
                    ui.add(egui::Label::new(RichText::new(error).monospace().color(WARN)).selectable(true).wrap());
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(primary_button("Try again", 104.0)).clicked() {
                            actions.push(Action::ReloadConfig);
                        }
                        if ui.add(secondary_button(ui, "Open file", 104.0)).clicked() {
                            actions.push(Action::OpenConfig);
                        }
                        if ui.add(secondary_button(ui, "Back up and start over", 190.0)).clicked() {
                            actions.push(Action::StartFresh);
                        }
                    });
                });
            });
        });
    }

    /// The name field, with the reason when the typed name can't be used.
    fn name_field(&mut self, ui: &mut egui::Ui, i: usize, width: f32) {
        if self.name_edit.as_ref().is_some_and(|n| n.profile != i) {
            self.name_edit = None;
        }
        let mut text = match &self.name_edit {
            Some(n) => n.text.clone(),
            None => self.config.profiles[i].name.clone(),
        };
        let edit = egui::TextEdit::singleline(&mut text)
            .font(egui::TextStyle::Heading)
            .hint_text("Profile name")
            .align(egui::Align2::LEFT_CENTER)
            .min_size(egui::vec2(0.0, 36.0))
            .desired_width(width);
        let response = ui.add(edit).accessible_name("Profile name");
        if response.changed() {
            let original = &self.config.profiles[i].name;
            self.name_edit
                .get_or_insert_with(|| NameEdit {
                    profile: i,
                    original: original.clone(),
                    text: String::new(),
                })
                .change(&mut self.config, text);
        } else if !response.has_focus()
            && self
                .name_edit
                .as_ref()
                .is_some_and(|n| n.error(&self.config).is_none())
        {
            self.name_edit = None;
        }
    }

    fn profiles_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Panel::left("profile_list")
            .resizable(false)
            .exact_size((ui.available_width() * 0.28).clamp(198.0, 250.0))
            .show(ui, |ui| {
                ui.add_space(12.0);
                ui.label(
                    RichText::new("PROFILES")
                        .small()
                        .strong()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, p) in self.config.profiles.iter().enumerate() {
                        let when = trigger_summary(&self.config, p);
                        let then = action_summary(p);
                        let active = self.is_active(i);
                        if list_item(ui, &p.name, &when, &then, self.selected == Some(i), active).clicked()
                        {
                            actions.push(Action::Select(i));
                        }
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            [ui.available_width(), 32.0],
                            egui::Button::new("+ New profile"),
                        )
                        .clicked()
                    {
                        actions.push(Action::AddProfile);
                    }
                    if let Some(i) = self.selected.filter(|&i| i < self.config.profiles.len()) {
                        let last = self.config.profiles.len() - 1;
                        let order = "The order is used in the tray menu. The highest match wins when DeskShift starts.";
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Duplicate")
                                .on_hover_text("Copy the selected profile's actions to a new profile. Triggers are not copied.")
                                .clicked()
                            {
                                actions.push(Action::DuplicateProfile(i));
                            }
                            for (icon, name, enabled, to) in [
                                ("↑", "Move up", i > 0, i.wrapping_sub(1)),
                                ("↓", "Move down", i < last, i + 1),
                            ] {
                                if ui.add_enabled(enabled, egui::Button::new(icon).min_size(egui::vec2(32.0, 0.0)))
                                    .on_hover_text(format!("{name}. {order}"))
                                    .accessible_name(name)
                                    .clicked()
                                {
                                    actions.push(Action::MoveProfile(i, to));
                                }
                            }
                        });
                    }
                });
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let Some(i) = self.selected.filter(|&i| i < self.config.profiles.len()) else {
                ui.add_space(60.0);
                ui.vertical_centered(|ui| {
                    ui.heading("Create your first profile");
                    ui.add_space(6.0);
                    ui.label("A profile says when to switch and what to change:");
                    ui.weak("When: a keyboard / mouse is used, a hotkey is pressed, a device is plugged in or unplugged");
                    ui.weak("Then: a display layout, monitor inputs, audio devices");
                    ui.add_space(10.0);
                    if ui.button("+ New profile").clicked() {
                        actions.push(Action::AddProfile);
                    }
                });
                return;
            };
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(8.0);
                self.profile_detail(ui, i, actions);
                ui.add_space(12.0);
            });
        });
    }

    fn is_active(&self, i: usize) -> bool {
        self.active_profile.as_deref() == Some(self.config.profiles[i].name.as_str())
    }

    fn profile_detail(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
        let active = self.is_active(i);
        let blocked = if !self.config.profiles[i].has_actions() {
            Some("Add an action under Then first.")
        } else if self.dirty() {
            Some("Save or discard your changes before activating.")
        } else if !self.service_running {
            Some("Click Start in the top bar to run DeskShift first.")
        } else if self.waiting() {
            Some("Finish the current test or recording first.")
        } else {
            None
        };
        ui.horizontal_wrapped(|ui| {
            let buttons = 112.0 * 2.0 + ui.spacing().item_spacing.x * 2.0;
            let width = ui.available_width();
            let field = if width >= buttons + 140.0 {
                width - buttons
            } else {
                width
            };
            self.name_field(ui, i, field);
            let label = if active { "Reapply" } else { "Apply now" };
            let activate = ui
                .add_enabled(blocked.is_none(), primary_button(label, 112.0))
                .on_hover_text(if active {
                    "This is the current profile. Run its actions again."
                } else {
                    "Run this saved profile now, without waiting for a trigger."
                });
            if let Some(reason) = blocked {
                activate.on_disabled_hover_text(reason);
            } else if activate.clicked() {
                actions.push(Action::Activate(i));
            }
            if ui
                .add(secondary_button(ui, "Delete profile", 112.0))
                .clicked()
            {
                self.confirm_delete = Some(i);
            }
        });
        if let Some(e) = self.name_edit.as_ref().and_then(|n| n.error(&self.config)) {
            ui.colored_label(WARN, e);
        }
        ui.add_space(10.0);
        self.when_card(ui, i, actions);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("↓")
                    .size(20.0)
                    .color(ui.visuals().weak_text_color()),
            );
        });
        self.then_card(ui, i, actions);
        ui.add_space(10.0);
        self.timing_card(ui, i);
    }

    fn trigger_context(&self, ui: &egui::Ui) -> TriggerCtx {
        let identify_left = self.identify.as_ref().map_or((0.0, 0), |id| {
            let left = IDENTIFY_TIMEOUT.saturating_sub(id.started.elapsed());
            (
                left.as_secs_f32() / IDENTIFY_TIMEOUT.as_secs_f32(),
                left.as_secs_f32().ceil() as u64,
            )
        });
        TriggerCtx {
            checking: self.watch.pending(),
            device_rules: self
                .config
                .rules
                .iter()
                .filter(|r| {
                    r.enabled
                        && matches!(r.event, RuleEvent::Connected | RuleEvent::Disconnected)
                        && !r.device.is_empty()
                })
                .cloned()
                .collect(),
            devices: self
                .devices
                .iter()
                .map(|d| {
                    let kind = if d.kind == DeviceKind::Keyboard {
                        "Keyboard"
                    } else {
                        "Mouse"
                    };
                    (
                        d.id.clone(),
                        format!(
                            "{kind} · {}",
                            d.name.clone().unwrap_or_else(|| "unnamed".into())
                        ),
                    )
                })
                .collect(),
            identifying: self.identify.as_ref().map(|id| id.target),
            identify_left,
            recording: self.recording_hotkey,
            held: ui.input(|i| i.modifiers),
            chosen_hotkey: self.chosen_hotkey,
            hotkey_error: self.hotkey_error.clone(),
            auto_switch: self.automation(),
        }
    }

    /// "When": every trigger of the profile, all four kinds alike.
    fn when_card(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
        let cx = self.trigger_context(ui);
        let name = self.config.profiles[i].name.clone();
        card(ui, |ui| {
            section_title(
                ui,
                "When",
                "Switch to this profile when any of these happens.",
            );
            let mut any = false;
            for (k, r) in self.config.rules.iter_mut().enumerate() {
                if !r.profile.eq_ignore_ascii_case(&name) {
                    continue;
                }
                any = true;
                item_row(ui, |ui| trigger_row(ui, k, r, &cx, &self.pnp, actions));
            }
            if !any {
                ui.weak("No triggers yet. Use Apply now to run this profile manually.");
                ui.add_space(6.0);
            }
            ui.horizontal_wrapped(|ui| {
                ui.menu_button("+ Add trigger", |ui| {
                    for e in RuleEvent::ALL {
                        if ui
                            .button(event_label(e))
                            .on_hover_text(event_help(e))
                            .clicked()
                        {
                            actions.push(Action::AddRule(name.clone(), e));
                            ui.close();
                        }
                    }
                });
                if ui
                    .button("Refresh devices")
                    .on_hover_text("Devices update automatically. Click to scan again now.")
                    .clicked()
                {
                    actions.push(Action::RefreshDevices);
                }
                if cx.checking {
                    ui.spinner();
                    ui.label("Checking connections…");
                } else {
                    ui.weak("Devices update automatically.");
                }
            });
        });
    }

    /// How soon other profiles may take over from this one.
    fn timing_card(&mut self, ui: &mut egui::Ui, i: usize) {
        let p = &mut self.config.profiles[i];
        card(ui, |ui| {
            section_title(
                ui,
                "Timing",
                "Limits automatic switching. Hotkeys and Apply now always work.",
            );
            let seconds = |ui: &mut egui::Ui, name: &str, help: &str, value: u64, max: f64| {
                let mut s = value as f64 / 1000.0;
                ui.horizontal_wrapped(|ui| {
                    let changed = ui
                        .add(
                            egui::DragValue::new(&mut s)
                                .range(0.0..=max)
                                .speed(0.05)
                                .max_decimals(2)
                                .suffix(" s"),
                        )
                        .accessible_name(name)
                        .changed();
                    ui.label(name).on_hover_text(help);
                    changed.then(|| (s * 1000.0).round() as u64)
                })
                .inner
            };
            let help = "For monitors that jump back because the other computer has no picture yet. If the device changes back meanwhile, nothing is switched. Doesn't apply to hotkeys, Apply now, keyboard / mouse use or the check at startup.";
            if let Some(ms) = seconds(
                ui,
                "Wait after a device is plugged in or unplugged",
                help,
                p.wait_ms,
                60.0,
            ) {
                p.wait_ms = ms;
            }
            let help = "Counts from the end of the switch to this profile. Plugging or unplugging a device meanwhile takes effect afterwards.";
            if let Some(ms) = seconds(
                ui,
                "Minimum time on this profile",
                help,
                p.cooldown_ms(),
                60.0,
            ) {
                p.cooldown_ms = Some(ms);
            }
            let help = "Prevents a bumped mouse from switching while you work here.";
            if let Some(ms) = seconds(
                ui,
                "Ignore other keyboards and mice after using this profile's",
                help,
                p.debounce_ms(),
                10.0,
            ) {
                p.debounce_ms = Some(ms);
            }
        });
    }

    /// "Then": what activating the profile changes, in application order.
    fn then_card(&self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
        let p = &self.config.profiles[i];
        card(ui, |ui| {
            section_title(
                ui,
                "Then",
                "Run these actions in order when this profile activates.",
            );
            if !p.has_actions() && self.display_draft != Some(i) {
                ui.weak("No actions yet. Choose what to change below.");
                ui.add_space(6.0);
            }
            let editing =
                p.display.is_some() || !p.inputs.is_empty() || self.display_draft == Some(i);
            if editing {
                item_row(ui, |ui| self.display_configuration(ui, i, actions));
            }
            if let Some(mode) = p.projection {
                item_row(ui, |ui| {
                    let remove = trailing_row(
                        ui,
                        |ui| delete_button(ui, "Remove projection mode").clicked(),
                        |ui| {
                            row_label(ui, "Projection mode");
                            egui::ComboBox::from_id_salt(("projection", i))
                                .selected_text(mode.label())
                                .show_ui(ui, |ui| {
                                    for option in Projection::ALL {
                                        if ui
                                            .selectable_label(mode == option, option.label())
                                            .clicked()
                                        {
                                            actions.push(Action::SetProjection(i, Some(option)));
                                        }
                                    }
                                })
                                .response
                                .accessible_name("Projection mode");
                            if ui
                                .add_enabled(self.work.is_none(), egui::Button::new("Test mode"))
                                .clicked()
                            {
                                actions.push(Action::Test(i));
                            }
                        },
                    );
                    if remove {
                        actions.push(Action::SetProjection(i, None));
                    }
                    ui.weak(format!(
                        "Test reverts after {} seconds unless you choose Keep.",
                        TEST_REVERT.as_secs()
                    ));
                });
            }
            for flow in [AudioFlow::Output, AudioFlow::Input] {
                let choices = p.audio(flow);
                if !choices.is_empty() {
                    item_row(ui, |ui| self.audio_rows(ui, i, flow, choices, actions));
                }
            }
            ui.menu_button("+ Add action", |ui| {
                if ui
                    .add_enabled(!editing, egui::Button::new("Display configuration"))
                    .on_hover_text("Choose displays, arrange them and set monitor inputs")
                    .clicked()
                {
                    actions.push(Action::OpenDisplayConfiguration(i));
                    ui.close();
                }
                ui.add_enabled_ui(!p.changes_display(), |ui| {
                    ui.menu_button("Projection mode", |ui| {
                        for mode in Projection::ALL {
                            if ui.button(mode.label()).clicked() {
                                actions.push(Action::SetProjection(i, Some(mode)));
                                ui.close();
                            }
                        }
                    });
                })
                .response
                .on_disabled_hover_text(
                    "Turn off layout changes or remove the existing projection mode first.",
                );
                for flow in [AudioFlow::Output, AudioFlow::Input] {
                    let label = if flow == AudioFlow::Output {
                        "Audio output device"
                    } else {
                        "Audio input device"
                    };
                    if ui
                        .add_enabled(p.audio(flow).is_empty(), egui::Button::new(label))
                        .clicked()
                    {
                        actions.push(Action::AddAudio(i, flow));
                        ui.close();
                    }
                }
            });
        });
    }

    /// The devices of one flow, most wanted first.
    fn audio_rows(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        flow: AudioFlow,
        choices: &[audio::AudioEndpoint],
        actions: &mut Vec<Action>,
    ) {
        let (title, present) = if flow == AudioFlow::Output {
            ("Audio output", &self.audio_out)
        } else {
            ("Audio input", &self.audio_in)
        };
        let several = choices.len() > 1;
        // The one a switch would select now.
        let first = choices
            .iter()
            .position(|c| audio::resolve(present, c).is_some());
        let listed = |d: &AudioDeviceInfo| {
            choices
                .iter()
                .any(|c| audio::resolve(present, c).is_some_and(|r| r.id() == d.id))
        };
        let device_name = |d: &AudioDeviceInfo| {
            if d.is_default {
                format!("{}  (current)", d.name)
            } else {
                d.name.clone()
            }
        };
        if several {
            row_label(ui, title);
            ui.weak("The first connected device is used.");
        }
        let mut change = None;
        for (n, ep) in choices.iter().enumerate() {
            let name = if several {
                format!("{title} {}", n + 1)
            } else {
                title.to_owned()
            };
            let edited = trailing_row(
                ui,
                |ui| {
                    let mut edited = None;
                    if delete_button(ui, "Remove").clicked() {
                        let mut list = choices.to_vec();
                        list.remove(n);
                        edited = Some(list);
                    }
                    if several {
                        // Right to left.
                        for (icon, tip, enabled, to) in [
                            ("↓", "Move down", n + 1 < choices.len(), n + 1),
                            ("↑", "Move up", n > 0, n.wrapping_sub(1)),
                        ] {
                            let size = egui::vec2(32.0, ui.spacing().interact_size.y);
                            if ui
                                .add_enabled_ui(enabled, |ui| {
                                    ui.add_sized(size, egui::Button::new(icon))
                                })
                                .inner
                                .on_hover_text(tip)
                                .accessible_name(format!("{tip}: {name}"))
                                .clicked()
                            {
                                let mut list = choices.to_vec();
                                list.swap(n, to);
                                edited = Some(list);
                            }
                        }
                    }
                    edited
                },
                |ui| {
                    if several {
                        let size = egui::vec2(20.0, ui.spacing().interact_size.y);
                        ui.add_sized(size, egui::Label::new(format!("{}.", n + 1)));
                    } else {
                        row_label(ui, title);
                    }
                    let text = if audio::resolve(present, ep).is_some() {
                        RichText::new(ep.label())
                    } else {
                        let text = RichText::new(format!("{} (not connected)", ep.label()));
                        // Fine as long as another one can be used.
                        if first.is_some() {
                            text.weak()
                        } else {
                            text.color(WARN)
                        }
                    };
                    egui::ComboBox::from_id_salt(("audio", i, flow == AudioFlow::Output, n))
                        .selected_text(text)
                        .width(ui.max_rect().width().min(320.0))
                        .truncate()
                        .show_ui(ui, |ui| {
                            for d in present {
                                let selected = ep.id.eq_ignore_ascii_case(&d.id);
                                if !selected && listed(d) {
                                    continue;
                                }
                                if ui.selectable_label(selected, device_name(d)).clicked() {
                                    let mut list = choices.to_vec();
                                    list[n] = d.endpoint();
                                    change = Some(list);
                                }
                            }
                        })
                        .response
                        .accessible_name(&name);
                },
            );
            change = edited.or(change);
        }
        let more: Vec<_> = present.iter().filter(|d| !listed(d)).collect();
        ui.add_enabled_ui(!more.is_empty(), |ui| {
            ui.menu_button("+ Add fallback", |ui| {
                for d in &more {
                    if ui.button(device_name(d)).clicked() {
                        let mut list = choices.to_vec();
                        list.push(d.endpoint());
                        change = Some(list);
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text(
            "A device to use if the ones above are not connected. Connect it first to add it.",
        )
        .on_disabled_hover_text(
            "All connected devices are in the list. Connect another one to add it.",
        );
        if let Some(list) = change {
            actions.push(Action::SetAudio(i, flow, list));
        }
    }

    fn monitors_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.heading("Monitors");
                    if ui
                        .add_enabled(self.ddc_rx.is_none(), egui::Button::new("Refresh"))
                        .clicked()
                    {
                        actions.push(Action::RefreshHardware);
                        actions.push(Action::ReadInputs);
                    }
                    numbers::numbers_button(ui, actions);
                });
                ui.weak(
                    "Tell DeskShift which input this PC is plugged into on each monitor. \
                     Profiles then simply say whether a monitor shows this PC or another computer.",
                );
                ui.add_space(8.0);
                if self.monitors.is_empty() {
                    ui.weak("No monitors found.");
                }
                for (n, m) in numbers::numbered(&self.monitors).into_iter().enumerate() {
                    self.monitor_card(ui, n + 1, m, actions);
                }
            });
        });
    }

    fn monitor_card(
        &self,
        ui: &mut egui::Ui,
        number: usize,
        m: &MonitorInfo,
        actions: &mut Vec<Action>,
    ) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let name = if m.name.is_empty() {
                    "Unnamed monitor"
                } else {
                    &m.name
                };
                ui.label(
                    RichText::new(format!("{number} · {name}"))
                        .size(16.0)
                        .strong(),
                );
                if m.mode.is_some() {
                    ui.colored_label(OK, "● on");
                } else {
                    ui.weak("○ off in Windows");
                }
            });
            if let Some(l) = &m.mode {
                ui.weak(format!(
                    "{}x{} @ {:.0} Hz{}",
                    l.width,
                    l.height,
                    l.refresh.as_f64(),
                    if l.is_primary() {
                        " · main display"
                    } else {
                        ""
                    },
                ));
            }
            ui.add_space(10.0);
            self.monitor_inputs_ui(ui, m, actions);
            let used = self.monitor_usage(&m.device_path);
            if !used.is_empty() {
                ui.add_space(6.0);
                ui.weak(format!("Used by: {}", used.join(" · ")));
            }
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(3.0);
            let display = m
                .gdi_name
                .as_deref()
                .and_then(|g| g.rsplit_once("DISPLAY"))
                .map(|(_, n)| format!("Display {n}  ·  "))
                .unwrap_or_default();
            egui::CollapsingHeader::new(
                RichText::new(format!("Details     {display}{}", m.connector))
                    .size(14.0)
                    .strong(),
            )
            .id_salt(("details", &m.device_path))
            .show(ui, |ui| monitor_details(ui, m));
        });
    }

    /// "Desk A: display layout", "Laptop: shows DisplayPort-1", ...
    fn monitor_usage(&self, device_path: &str) -> Vec<String> {
        let home = self.config.home_input(device_path);
        let mut out: Vec<String> = self
            .monitor_owner(device_path)
            .into_iter()
            .map(|p| format!("{p} (layout)"))
            .collect();
        for p in &self.config.profiles {
            for e in p
                .inputs
                .iter()
                .filter(|e| e.monitor.eq_ignore_ascii_case(device_path))
            {
                let to = if home == Some(e.input) {
                    "this PC".to_string()
                } else {
                    e.input.label()
                };
                out.push(format!("{} (shows {to})", p.name));
            }
        }
        out
    }

    fn monitor_inputs_ui(&self, ui: &mut egui::Ui, m: &MonitorInfo, actions: &mut Vec<Action>) {
        let home = self.config.home_input(&m.device_path);
        let ddc = self.ddc_for(&m.device_path);
        let current = ddc.and_then(|d| d.current.clone().ok());
        let options = self.input_options(
            &m.device_path,
            &current.into_iter().chain(home).collect::<Vec<_>>(),
        );

        // 1. This PC's input: always settable, even without DDC/CI.
        ui.horizontal_wrapped(|ui| {
            centered_label(ui, "This PC uses".into());
            home_combo(ui, ("home", &m.device_path), home, &options, |sel| {
                actions.push(Action::SetHome(m.device_path.clone(), m.name.clone(), sel))
            });
            if home.is_none() {
                match current {
                    Some(c) if m.active => {
                        if ui
                            .button(format!("Use {c}"))
                            .on_hover_text("Use this only if the monitor is showing this PC")
                            .clicked()
                        {
                            actions.push(Action::SetHome(
                                m.device_path.clone(),
                                m.name.clone(),
                                Some(c),
                            ));
                        }
                    }
                    _ => {
                        ui.colored_label(WARN, "needed for monitor input actions");
                    }
                }
            }
        });
        ui.add_space(8.0);

        // 2. The inputs, live: which one is showing, click to switch now.
        match ddc.map(|d| &d.current) {
            None if self.ddc_rx.is_some() => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Reading inputs over DDC/CI...");
                });
            }
            None => {
                ui.weak("Inputs not read yet. Press Refresh.");
            }
            Some(Err(e)) => {
                ui.weak(if m.active {
                    format!(
                        "Can't read the inputs ({e}). Turn on DDC/CI in the monitor's own menu."
                    )
                } else {
                    "Turned-off monitors can't be read.".to_string()
                });
            }
            Some(Ok(cur)) => {
                ui.strong("Switch now");
                ui.weak(format!(
                    "Last detected: {cur}. Choose another input to confirm a live switch."
                ));
                ui.horizontal_wrapped(|ui| {
                    for o in &options {
                        let showing = o == cur;
                        let mut text = o.label();
                        if home == Some(*o) {
                            text.push_str("  · this PC");
                        }
                        if showing {
                            text.push_str("  · detected");
                        }
                        let resp = ui.add_enabled(
                            self.work.is_none(),
                            egui::Button::new(text).selected(showing),
                        );
                        if showing {
                            resp.on_hover_text("Last detected input. Refresh to check again.");
                        } else if resp.on_hover_text("Switch to this input now").clicked() {
                            actions.push(Action::AskSwitchInput(
                                m.device_path.clone(),
                                m.name.clone(),
                                *o,
                            ));
                        }
                    }
                });
            }
        }
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(8.0);
                ui.heading("Settings");
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(
                        ui,
                        "Automatic switching",
                        "Applies to \"Keyboard / mouse used\" and plug / unplug triggers. Hotkeys always work.",
                    );
                    ui.weak("Turn it on or off with Automation in the top bar. Pause or resume it from the tray or with Ctrl+Alt+Shift+F11.");
                });
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(ui, "Audio", "");
                    ui.checkbox(&mut self.config.settings.keep_audio, "Keep the audio devices when displays change")
                        .on_hover_text("Windows may pick another default device when a display with audio appears or disappears. Profiles that select an audio device always use that one.");
                });
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(ui, "Safety", "Ctrl+Alt+Shift+F12 restores this from anywhere and pauses automatic switching. It doesn't depend on any profile.");
                    let mut saved = self.config.safety.is_some();
                    if ui.radio_value(&mut saved, false, "Turn on all displays").clicked() {
                        self.config.safety = None;
                    }
                    if ui.radio_value(&mut saved, true, "Restore a saved setup").clicked() && self.config.safety.is_none() {
                        actions.push(Action::SaveSafeSetup);
                    }
                    if let Some(s) = &self.config.safety {
                        ui.indent("safety", |ui| {
                            match &s.display {
                                Some(l) => for m in &l.monitors {
                                    ui.label(active_displays::describe(m));
                                },
                                None => { ui.label("All displays on"); }
                            }
                            for (name, device) in [("Audio output", &s.audio_output), ("Audio input", &s.audio_input)] {
                                if let Some(d) = device {
                                    ui.label(format!("{name}: {}", d.name));
                                }
                            }
                            if ui.button("Use current setup")
                                .on_hover_text("Save the displays and default audio devices as they are now")
                                .clicked()
                            {
                                actions.push(Action::SaveSafeSetup);
                            }
                        });
                    }
                    ui.weak("Monitors also return to the input under This PC uses in Monitors. If the saved displays can't be restored, all displays are turned on.");
                });
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(ui, "Appearance", "");
                    let s = &mut self.config.settings;
                    let before = s.theme;
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut s.theme, Theme::System, "System");
                        ui.radio_value(&mut s.theme, Theme::Light, "Light");
                        ui.radio_value(&mut s.theme, Theme::Dark, "Dark");
                    });
                    if s.theme != before {
                        apply_theme(ui.ctx(), s.theme);
                    }
                });
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(ui, "Startup", "Takes effect immediately, no need to save.");
                    let mut startup = self.startup;
                    if ui.checkbox(&mut startup, "Launch DeskShift when I sign in to Windows").changed() {
                        actions.push(Action::SetStartup(startup));
                    }
                });
                ui.add_space(8.0);
                card(ui, |ui| {
                    section_title(ui, "About", "");
                    ui.label(format!("DeskShift {}", crate::version()));
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("Configuration file: {}", self.path.display()))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            });
        });
    }

    fn modals(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if let Some(w) = self.work.as_ref().filter(|w| w.modal) {
            // It ends by itself, so there is nothing to cancel with Esc.
            let _ = dialog(ctx, "work", |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&w.label);
                });
            });
        }
        if let Some(t) = &self.test {
            let left = t.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                actions.push(Action::RevertTest);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
                if dialog(ctx, "test", |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Display test  /  {}", t.profile))
                                .color(accent(ui)),
                        )
                        .truncate(),
                    );
                    ui.add_space(4.0);
                    ui.heading("Keep these display settings?");
                    ui.add_space(10.0);
                    card(ui, |ui| {
                        let seconds = left.as_secs_f64().ceil() as u64;
                        let color = if seconds <= 5 { WARN } else { accent(ui) };
                        ui.horizontal(|ui| {
                            ui.label("Restoring previous settings in");
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format!("{seconds} s"))
                                            .size(20.0)
                                            .strong()
                                            .color(color),
                                    );
                                },
                            );
                        });
                        ui.add_space(5.0);
                        ui.add(
                            egui::ProgressBar::new(left.as_secs_f32() / TEST_REVERT.as_secs_f32())
                                .desired_height(6.0)
                                .fill(color),
                        );
                    });
                    for note in &t.notes {
                        ui.add_space(4.0);
                        ui.colored_label(WARN, note);
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                        if ui.add(primary_button("Keep changes", width)).clicked() {
                            actions.push(Action::KeepTest);
                        }
                        if ui.add(secondary_button(ui, "Revert now", width)).clicked() {
                            actions.push(Action::RevertTest);
                        }
                    });
                }) {
                    actions.push(Action::RevertTest);
                }
            }
        }
        if let Some(i) = self.confirm_test {
            if dialog(ctx, "test_inputs", |ui| {
                ui.heading("Test monitor inputs?");
                ui.label("This changes the physical input on each listed monitor.");
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() * 0.25).min(180.0))
                    .show(ui, |ui| {
                        for e in &self.config.profiles[i].inputs {
                            ui.strong(format!("{} → {}", e.name, e.input));
                        }
                    });
                ui.colored_label(WARN, "DeskShift will try to restore inputs after 15 seconds. If a monitor stops responding, use its buttons to switch back.");
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(primary_button("Start test", 104.0)).clicked() {
                        self.confirm_test = None;
                        actions.push(Action::TestWithInputs(i));
                    }
                    if ui.add(secondary_button(ui, "Cancel", 94.0)).clicked() {
                        self.confirm_test = None;
                    }
                });
            }) {
                self.confirm_test = None;
            }
        }
        if let Some(i) = self.confirm_delete {
            let name = self
                .config
                .profiles
                .get(i)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            if dialog(ctx, "delete", |ui| {
                ui.heading("Delete profile?");
                ui.add(egui::Label::new(&name).truncate())
                    .on_hover_text(&name);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(danger_button("Delete", 110.0)).clicked() {
                        actions.push(Action::DeleteProfile(i));
                        self.confirm_delete = None;
                    }
                    if ui.add(secondary_button(ui, "Cancel", 94.0)).clicked() {
                        self.confirm_delete = None;
                    }
                });
            }) {
                self.confirm_delete = None;
            }
        }
        if let Some((_, name, input)) = self.confirm_input.clone() {
            let active = self.monitors.iter().filter(|m| m.active).count();
            let monitor = self
                .confirm_input
                .as_ref()
                .map(|c| c.0.clone())
                .unwrap_or_default();
            let home = self.config.home_input(&monitor);
            let leaves_only = home != Some(input) && active <= 1;
            if dialog(ctx, "switch_input", |ui| {
                ui.heading(format!("Switch to {input}?"));
                ui.add(egui::Label::new(&name).truncate())
                    .on_hover_text(&name);
                if leaves_only {
                    ui.colored_label(
                        Color32::from_rgb(220, 70, 60),
                        "This is this PC's only display. After switching you will not see this PC.",
                    );
                }
                ui.label("This PC may lose control of the monitor after switching inputs. Make sure you can switch back using the monitor’s buttons or the other computer.");
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(danger_button("Switch", 110.0)).clicked() {
                        actions.push(Action::ConfirmSwitchInput);
                    }
                    if ui.add(secondary_button(ui, "Cancel", 94.0)).clicked() {
                        self.confirm_input = None;
                    }
                });
            }) {
                self.confirm_input = None;
            }
        }
        if self.confirm_overwrite {
            if dialog(ctx, "overwrite", |ui| {
                ui.heading("The configuration file has changed");
                ui.label("It was edited outside this window, for example with deskshift-cli. Saving now would replace those changes.");
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(danger_button("Overwrite", 104.0)).clicked() {
                        self.confirm_overwrite = false;
                        actions.push(Action::OverwriteConfig);
                    }
                    if ui
                        .add(secondary_button(ui, "Load file", 104.0))
                        .on_hover_text("Discard the changes made in this window")
                        .clicked()
                    {
                        self.confirm_overwrite = false;
                        actions.push(Action::ReloadConfig);
                    }
                    if ui.add(secondary_button(ui, "Cancel", 94.0)).clicked() {
                        self.confirm_overwrite = false;
                    }
                });
            }) {
                self.confirm_overwrite = false;
            }
        }
        if self.confirm_close {
            if dialog(ctx, "close", |ui| {
                ui.heading("Save changes before closing?");
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(primary_button("Save", 104.0)).clicked() {
                        self.save();
                        if !self.dirty() {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        self.confirm_close = false;
                    }
                    if ui.add(secondary_button(ui, "Don't save", 110.0)).clicked() {
                        self.allow_close = true;
                        self.confirm_close = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.add(secondary_button(ui, "Cancel", 94.0)).clicked() {
                        self.confirm_close = false;
                    }
                });
            }) {
                self.confirm_close = false;
            }
        }
    }
}

/// Buttons go from the main action to Cancel. Returns true if Esc was
/// pressed, which must do the same as the last button.
#[must_use]
fn dialog(ctx: &egui::Context, id: &str, content: impl FnOnce(&mut egui::Ui)) -> bool {
    let frame = egui::Frame::popup(&ctx.global_style())
        .corner_radius(8)
        .inner_margin(18);
    let modal = egui::Modal::new(egui::Id::unique(id))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(280.0, 384.0));
            content(ui);
        });
    // Not `should_close`: a click beside the dialog must not answer it.
    modal.is_top_modal
        && !modal.any_popup_open
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

fn snap_display(
    screens: &[egui::Rect],
    moving: usize,
    desired: egui::Pos2,
    tolerance: f32,
) -> egui::Rect {
    let size = screens[moving].size();
    let mut best = egui::Rect::from_min_size(desired, size);
    let mut distance = f32::INFINITY;
    for (i, other) in screens.iter().enumerate() {
        if i == moving {
            continue;
        }
        let align = |value: f32, start: f32, end: f32| {
            if (value - start).abs() <= tolerance {
                start
            } else if (value - end).abs() <= tolerance {
                end
            } else {
                value.round()
            }
        };
        let x = align(desired.x, other.left(), other.right() - size.x);
        let y = align(desired.y, other.top(), other.bottom() - size.y);
        for point in [
            egui::pos2(other.left() - size.x, y),
            egui::pos2(other.right(), y),
            egui::pos2(x, other.top() - size.y),
            egui::pos2(x, other.bottom()),
        ] {
            let candidate = egui::Rect::from_min_size(point, size);
            let gap = point.distance_sq(desired);
            if gap < distance && touches(candidate, *other) {
                distance = gap;
                best = candidate;
            }
        }
    }
    best
}

fn touches(a: egui::Rect, b: egui::Rect) -> bool {
    let intersection = a.intersect(b);
    (intersection.width() == 0.0 && intersection.height() > 0.0)
        || (intersection.height() == 0.0 && intersection.width() > 0.0)
}

fn connected_layout(screens: &[egui::Rect]) -> bool {
    let mut seen = vec![false; screens.len()];
    seen[0] = true;
    let mut pending = vec![0];
    while let Some(i) = pending.pop() {
        for (j, screen) in screens.iter().enumerate() {
            if i != j && screens[i].intersect(*screen).is_positive() {
                return false;
            }
            if !seen[j] && touches(screens[i], *screen) {
                seen[j] = true;
                pending.push(j);
            }
        }
    }
    seen.into_iter().all(|s| s)
}

fn fit_screens(screens: &[egui::Rect], area: egui::Rect) -> egui::emath::RectTransform {
    let bounds = screens
        .iter()
        .copied()
        .fold(egui::Rect::NOTHING, egui::Rect::union);
    let scale = (area.width() / bounds.width()).min(area.height() / bounds.height());
    let target = egui::Rect::from_center_size(area.center(), bounds.size() * scale);
    egui::emath::RectTransform::from_to(bounds, target)
}

const WARN: Color32 = Color32::from_rgb(200, 120, 40);
const OK: Color32 = Color32::from_rgb(80, 170, 100);

fn monitor_details(ui: &mut egui::Ui, m: &MonitorInfo) {
    ui.add_space(5.0);
    let signal = |ui: &mut egui::Ui| {
        ui.strong("Display signal");
        ui.add_space(4.0);
        if let Some(mode) = &m.mode {
            let hz = mode.refresh.as_f64();
            let refresh = if hz > 0.0 && hz.is_finite() {
                format!("{hz:.2} Hz")
            } else {
                "Unavailable".into()
            };
            detail_rows(
                ui,
                [
                    ("Resolution", format!("{} × {}", mode.width, mode.height)),
                    ("Refresh rate", refresh),
                    ("Rotation", format!("{}°", mode.rotation)),
                    ("Position", format!("X {}   Y {}", mode.x, mode.y)),
                ],
            );
        } else {
            ui.label(if m.active {
                "Signal details unavailable."
            } else {
                "This display is off in Windows."
            });
        }
    };
    let hardware = |ui: &mut egui::Ui| {
        ui.strong("Hardware");
        ui.add_space(4.0);
        detail_rows(
            ui,
            [
                ("Connector", m.connector.clone()),
                (
                    "Windows ID",
                    m.gdi_name.clone().unwrap_or_else(|| "Unassigned".into()),
                ),
                (
                    "EDID model",
                    format!("{}{:04X}", m.edid_manufacturer, m.edid_product),
                ),
                ("Target ID", m.target_id.to_string()),
            ],
        );
    };
    item_row(ui, |ui| {
        if ui.available_width() >= 540.0 {
            ui.columns(2, |cols| {
                signal(&mut cols[0]);
                hardware(&mut cols[1]);
            });
        } else {
            signal(ui);
            ui.add_space(10.0);
            hardware(ui);
        }
        ui.add_space(7.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong("Device path");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let id = ui.scope_id().with(("copy_path", &m.device_path));
                let copied = ui
                    .data(|d| d.get_temp::<Instant>(id))
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                if ui
                    .add_enabled(
                        !m.device_path.is_empty(),
                        egui::Button::new(if copied { "Copied" } else { "Copy path" }),
                    )
                    .clicked()
                {
                    ui.ctx().copy_text(m.device_path.clone());
                    ui.data_mut(|d| d.insert_temp(id, Instant::now()));
                    ui.ctx().request_repaint_after(Duration::from_secs(2));
                }
            });
        });
        let path = if m.device_path.is_empty() {
            "Unavailable"
        } else {
            &m.device_path
        };
        ui.add(
            egui::Label::new(RichText::new(path).monospace().size(13.0))
                .selectable(true)
                .wrap(),
        );
    });
}

fn detail_rows(ui: &mut egui::Ui, rows: [(&str, String); 4]) {
    for (label, value) in rows {
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(90.0, 18.0), |ui| {
                ui.set_min_width(90.0);
                ui.label(label);
            });
            ui.add(egui::Label::new(RichText::new(value).strong()).wrap());
        });
    }
}

/// A rounded, padded panel: every section of the window is one.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    r
}

/// One entry inside a card (a trigger or an action).
fn item_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    r
}

fn section_title(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(17.0).strong());
    if !subtitle.is_empty() {
        ui.weak(subtitle);
    }
    ui.add_space(6.0);
}

/// Label as tall as the controls next to it. In a wrapping row, a lower
/// first item would sit at their top edge.
fn centered_label(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    let height = ui.spacing().interact_size.y;
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        ui.max_rect().width(),
        egui::TextStyle::Body,
    );
    ui.add_sized([galley.size().x, height], egui::Label::new(galley))
}

/// Fixed-width label at the start of an action row, so rows line up.
fn row_label(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(
        egui::vec2(120.0, ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(120.0);
            ui.strong(text);
        },
    );
}

/// Combo for "which input is this PC plugged into"; `on_change` gets the
/// new value (`None` = unknown).
fn home_combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    home: Option<InputSource>,
    options: &[InputSource],
    on_change: impl FnOnce(Option<InputSource>),
) {
    let mut sel = home;
    let text = match sel {
        Some(h) => RichText::new(h.label()),
        None => RichText::new("Choose...").color(WARN),
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(text)
        .show_ui(ui, |ui| {
            for o in options {
                ui.selectable_value(&mut sel, Some(*o), o.label());
            }
            if home.is_some() {
                ui.separator();
                ui.selectable_value(&mut sel, None, "Unknown");
            }
        })
        .response
        .accessible_name("Input this PC uses");
    if sel != home {
        on_change(sel);
    }
}

/// A row with buttons pinned to its right end. `trailing` is laid out
/// right to left (so start with the ×); its width is measured and kept
/// free, with a gap, so `add` wraps instead of running into the buttons.
fn trailing_row<R>(
    ui: &mut egui::Ui,
    trailing: impl FnOnce(&mut egui::Ui) -> R,
    add: impl FnOnce(&mut egui::Ui),
) -> R {
    const GAP: f32 = 16.0;
    let id = ui.next_auto_id().with("trailing_width");
    let reserved = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(32.0);
    // Top-aligned: a centered parent would push the content down.
    ui.horizontal_top(|ui| {
        let left = (ui.available_width() - reserved - GAP).max(60.0);
        ui.allocate_ui_with_layout(
            egui::vec2(left, 0.0),
            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
            |ui| {
                ui.set_width(left);
                add(ui);
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let r = trailing(ui);
            let width = ui.min_rect().width();
            if (width - reserved).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(id, width));
                ui.ctx().request_discard("trailing row width changed");
            }
            r
        })
        .inner
    })
    .inner
}

fn delete_button(ui: &mut egui::Ui, hover: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new("×").size(20.0))
            .min_size(egui::Vec2::splat(32.0))
            .frame(false),
    )
    .on_hover_text(hover)
    .accessible_name(hover)
}

/// A clickable card in the profile list.
fn list_item(
    ui: &mut egui::Ui,
    title: &str,
    line1: &str,
    line2: &str,
    selected: bool,
    active: bool,
) -> egui::Response {
    let v = ui.visuals().clone();
    let (fill, stroke) = if selected {
        (
            v.selection.bg_fill.gamma_multiply(0.35),
            egui::Stroke::new(1.5, v.selection.stroke.color),
        )
    } else {
        (v.faint_bg_color, v.widgets.noninteractive.bg_stroke)
    };
    let r = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(title).size(15.0).strong());
                if active {
                    let color = if v.dark_mode {
                        Color32::from_rgb(119, 224, 164)
                    } else {
                        Color32::from_rgb(0, 100, 56)
                    };
                    ui.label(RichText::new("● Current").size(13.0).strong().color(color));
                }
            });
            ui.add_space(3.0);
            let (blue, green) = if v.dark_mode {
                (
                    Color32::from_rgb(129, 205, 255),
                    Color32::from_rgb(119, 224, 184),
                )
            } else {
                (Color32::from_rgb(0, 75, 145), Color32::from_rgb(0, 97, 70))
            };
            for (label, value, color) in [("Trigger", line1, blue), ("Action", line2, green)] {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui(egui::vec2(46.0, 16.0), |ui| {
                        ui.set_min_width(46.0);
                        ui.label(RichText::new(label).size(13.0).strong().color(color));
                    });
                    let text = RichText::new(value).size(13.0).color(v.strong_text_color());
                    ui.add(egui::Label::new(text).wrap());
                });
            }
        });
    ui.add_space(4.0);
    let response = r
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let name = format!(
        "{title}{}. Trigger: {line1}. Action: {line2}",
        if active { ", current profile" } else { "" }
    );
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name));
    if !selected && (response.hovered() || response.has_focus()) {
        ui.painter().rect_stroke(
            response.rect,
            6,
            v.widgets.hovered.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    response
}

/// Snapshot of what the trigger editor needs besides the rule itself.
struct TriggerCtx {
    device_rules: Vec<Rule>,
    checking: bool,
    /// (id, label) of connected keyboards and mice.
    devices: Vec<(String, String)>,
    identifying: Option<IdentifyTarget>,
    /// Fraction of the identify time left (1.0 → 0.0) and whole seconds left.
    identify_left: (f32, u64),
    recording: Option<usize>,
    /// Modifiers held right now, previewed while recording a hotkey.
    held: egui::Modifiers,
    chosen_hotkey: Hotkey,
    hotkey_error: Option<String>,
    auto_switch: bool,
}

/// Trigger summary for the profile list.
fn trigger_summary(c: &Config, p: &crate::config::Profile) -> String {
    let mut parts = Vec::new();
    if c.used_devices(&p.name).next().is_some() {
        parts.push("Keyboard / mouse".to_string());
    }
    parts.extend(c.hotkeys_for(&p.name).map(|k| k.to_string()));
    let mine = |e: RuleEvent| {
        c.rules.iter().any(|r| {
            r.enabled
                && r.event == e
                && !r.device.is_empty()
                && r.profile.eq_ignore_ascii_case(&p.name)
        })
    };
    if mine(RuleEvent::Disconnected) {
        if c.rules.iter().any(|r| {
            r.enabled
                && r.event == RuleEvent::Disconnected
                && r.restore_on_replug
                && r.profile.eq_ignore_ascii_case(&p.name)
        }) {
            parts.push("Unplug · Restore on reconnect".into());
        } else {
            parts.push(event_label(RuleEvent::Disconnected).into());
        }
    }
    if mine(RuleEvent::Connected) {
        if c.rules.iter().any(|r| {
            r.enabled
                && r.event == RuleEvent::Connected
                && r.restore_on_unplug
                && r.profile.eq_ignore_ascii_case(&p.name)
        }) {
            parts.push("Plug in · Restore on unplug".into());
        } else {
            parts.push(event_label(RuleEvent::Connected).into());
        }
    }
    let disabled = c
        .rules
        .iter()
        .filter(|r| !r.enabled && r.profile.eq_ignore_ascii_case(&p.name))
        .count();
    if disabled > 0 {
        parts.push(format!("{disabled} disabled"));
    }
    if parts.is_empty() {
        "Tray menu only".into()
    } else {
        parts.join(" · ")
    }
}

/// Action summary for the profile list.
fn action_summary(p: &crate::config::Profile) -> String {
    let mut parts = Vec::new();
    if p.display.is_some() || !p.inputs.is_empty() {
        parts.push("Display configuration");
    }
    if let Some(mode) = p.projection {
        parts.push(mode.label());
    }
    if p.has_audio() {
        parts.push("Audio");
    }
    if parts.is_empty() {
        "No actions".into()
    } else {
        parts.join(" · ")
    }
}

fn event_label(e: RuleEvent) -> &'static str {
    match e {
        RuleEvent::Used => "Keyboard / mouse used",
        RuleEvent::Hotkey => "Hotkey pressed",
        RuleEvent::Disconnected => "Device unplugged",
        RuleEvent::Connected => "Device plugged in",
    }
}

fn event_help(e: RuleEvent) -> &'static str {
    match e {
        RuleEvent::Used => {
            "Typing or clicking on a specific keyboard or mouse (automatic switching)"
        }
        RuleEvent::Hotkey => "A key combination pressed in any app",
        RuleEvent::Disconnected => "A Windows device is disconnected",
        RuleEvent::Connected => "A Windows device is connected",
    }
}

fn primary_button(label: &'static str, width: f32) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(label)
            .size(15.0)
            .strong()
            .color(Color32::WHITE),
    )
    .min_size(egui::vec2(width, 36.0))
    .fill(Color32::from_rgb(24, 96, 190))
}

/// For actions that lose something or are hard to undo.
fn danger_button(label: &'static str, width: f32) -> egui::Button<'static> {
    primary_button(label, width).fill(Color32::from_rgb(176, 42, 42))
}

fn secondary_button(ui: &egui::Ui, label: &'static str, width: f32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label).size(15.0).strong())
        .min_size(egui::vec2(width, 36.0))
        .stroke((1.0, ui.visuals().weak_text_color()))
}

fn accent(ui: &egui::Ui) -> Color32 {
    ui.visuals().selection.stroke.color
}

/// Highlighted box under a trigger while it waits for the user.
fn prompt_box(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    let accent = accent(ui);
    egui::Frame::new()
        .fill(ui.visuals().selection.bg_fill.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.5, accent))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(15.0).strong());
            ui.add_space(4.0);
            add(ui);
        });
}

/// A key drawn as a key cap; `lit` when it is held down.
fn key_cap(ui: &mut egui::Ui, text: &str, lit: bool) {
    let v = ui.visuals();
    let (fill, color) = if lit {
        (v.selection.bg_fill, v.selection.stroke.color)
    } else {
        (v.widgets.inactive.bg_fill, v.weak_text_color())
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(v.widgets.noninteractive.bg_stroke)
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).monospace().strong().color(color))
        });
}

/// Put a hotkey together with the mouse. Also allows Win, which can't be
/// recorded, and keys the keyboard doesn't have.
fn hotkey_chooser(ui: &mut egui::Ui, k: usize, chosen: Hotkey, actions: &mut Vec<Action>) {
    let mut hk = chosen;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut hk.ctrl, "Ctrl");
        ui.checkbox(&mut hk.alt, "Alt");
        ui.checkbox(&mut hk.shift, "Shift");
        ui.checkbox(&mut hk.win, "Win")
            .on_hover_text("Windows keeps many Win combinations for itself, such as Win+L.");
        let key = crate::config::hotkey::key_name(hk.vk);
        egui::ComboBox::from_id_salt("hotkey_key")
            .selected_text(key.as_deref().unwrap_or("Choose a key"))
            .height(280.0)
            .show_ui(ui, |ui| {
                for (vk, name) in crate::config::hotkey::keys() {
                    ui.selectable_value(&mut hk.vk, vk, name);
                }
            })
            .response
            .accessible_name("Key");
        let ready = hk.check();
        let label = if ready.is_ok() {
            format!("Use {hk}")
        } else {
            "Use".into()
        };
        if ui
            .add_enabled(ready.is_ok(), egui::Button::new(label))
            .on_disabled_hover_text("Tick Ctrl, Alt or Win and choose a key.")
            .clicked()
        {
            actions.push(Action::UseHotkey(k, hk));
        }
    });
    if hk != chosen {
        actions.push(Action::ChooseHotkey(hk));
    }
}

fn hotkey_prompt(ui: &mut egui::Ui, k: usize, cx: &TriggerCtx, actions: &mut Vec<Action>) {
    prompt_box(ui, "Press or choose the new hotkey", |ui| {
        ui.label(
            "Hold Ctrl or Alt (Shift is optional), then press a letter, digit, F-key or arrow key.",
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let m = cx.held;
            key_cap(ui, "Ctrl", m.ctrl);
            ui.weak("+");
            key_cap(ui, "Alt", m.alt);
            ui.weak("+");
            key_cap(ui, "Shift", m.shift);
            ui.weak("+");
            key_cap(ui, "key", false);
            ui.add_space(8.0);
            ui.weak("e.g. Ctrl + Alt + 1");
        });
        ui.add_space(8.0);
        ui.label("Or choose the keys here:");
        hotkey_chooser(ui, k, cx.chosen_hotkey, actions);
        if let Some(err) = &cx.hotkey_error {
            ui.add_space(4.0);
            ui.colored_label(WARN, err);
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Cancel").clicked() {
                actions.push(Action::RecordHotkey(None));
            }
            ui.weak("or press Esc. DeskShift's own hotkeys are paused while recording.");
        });
    });
}

fn identify_prompt(
    ui: &mut egui::Ui,
    event: RuleEvent,
    cx: &TriggerCtx,
    actions: &mut Vec<Action>,
) {
    let why = match event {
        RuleEvent::Used => "the one that should switch to this profile when you use it",
        RuleEvent::Disconnected => "the one whose unplugging should switch to this profile",
        _ => "the one whose plugging in should switch to this profile",
    };
    prompt_box(ui, "Now use that keyboard or mouse", |ui| {
        ui.label("Press any key on the keyboard, or click a button on the mouse.");
        ui.weak(format!(
            "Pick {why}. Only the device is recorded, not what you press."
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (frac, secs) = cx.identify_left;
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_width(220.0)
                    .text(format!("{secs} s left")),
            );
            if ui.button("Cancel").clicked() {
                actions.push(Action::CancelIdentify);
            }
        });
    });
}

fn labeled_switch(ui: &mut egui::Ui, label: &str, enabled: &mut bool) -> egui::Response {
    let state = if *enabled { "ON" } else { "OFF" };
    state_switch(ui, label, state, enabled)
}

fn state_switch(ui: &mut egui::Ui, label: &str, state: &str, enabled: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(
        egui::vec2(if state == "PAUSED" { 186.0 } else { 160.0 }, 32.0),
        egui::Sense::click(),
    );
    if response.clicked() {
        *enabled = !*enabled;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *enabled, label)
    });
    let style = ui.style().interact(&response);
    let painter = ui.painter();
    painter.rect(
        rect,
        6,
        style.bg_fill,
        style.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let center = rect.left_center() + egui::vec2(24.0, 0.0);
    let track = egui::Rect::from_center_size(center, egui::vec2(34.0, 18.0));
    let color = if *enabled {
        Color32::from_rgb(24, 106, 215)
    } else {
        Color32::from_gray(105)
    };
    painter.rect_filled(track, 9, color);
    let offset = if *enabled { 8.0 } else { -8.0 };
    painter.circle_filled(center + egui::vec2(offset, 0.0), 7.0, Color32::WHITE);
    painter.text(
        rect.left_center() + egui::vec2(48.0, 0.0),
        egui::Align2::LEFT_CENTER,
        format!("{label}: {state}"),
        egui::FontId::proportional(14.0),
        style.text_color(),
    );
    response
}

/// One trigger: [kind] [enabled] [device or keys] ... [delete].
fn matching_device<'a>(
    r: &Rule,
    cx: &'a TriggerCtx,
    pnp: &'a [(String, String)],
) -> Option<&'a (String, String)> {
    let devices = if r.device.starts_with("pnp:") {
        pnp
    } else {
        &cx.devices
    };
    devices
        .iter()
        .find(|(id, _)| id.eq_ignore_ascii_case(&r.device) && r.device_match.matches(&r.device, id))
        .or_else(|| {
            devices
                .iter()
                .find(|(id, _)| r.device_match.matches(&r.device, id))
        })
}

fn device_match_picker(
    ui: &mut egui::Ui,
    k: usize,
    r: &mut Rule,
    cx: &TriggerCtx,
    pnp: &[(String, String)],
) {
    let current = matching_device(r, cx, pnp)
        .map(|d| d.0.as_str())
        .filter(|id| r.device_match != DeviceMatch::Model || id.eq_ignore_ascii_case(&r.device));
    let physical = current.and_then(physical_id).map(DeviceMatch::Physical);
    let model_key = model(&r.device);
    let label = r.device_match.label();
    ui.horizontal_wrapped(|ui| {
        row_label(ui, "Match by");
        egui::ComboBox::from_id_salt(("device_match", k))
            .width(180.0)
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (name, mode, reason) in [
                    ("Exact device", Some(DeviceMatch::Exact), ""),
                    (
                        "Same physical device",
                        physical.clone(),
                        "Select a connected device with a unique hardware ID.",
                    ),
                    (
                        "Same model",
                        model_key.as_ref().map(|_| DeviceMatch::Model),
                        "No supported vendor and product IDs.",
                    ),
                ] {
                    if ui
                        .add_enabled(
                            mode.is_some(),
                            egui::Button::selectable(label == name, name),
                        )
                        .on_disabled_hover_text(reason)
                        .clicked()
                        && let Some(mode) = mode
                        && mode != r.device_match
                    {
                        if let Some(id) = current {
                            r.device = id.to_owned();
                        }
                        r.device_match = mode;
                        ui.close();
                    }
                }
            })
            .response
            .accessible_name("Match by");
        ui.weak(match r.device_match {
            DeviceMatch::Exact if model_key.is_none() => {
                "Only the Windows device path is available"
            }
            DeviceMatch::Exact if current.is_some() && physical.is_none() => {
                "No unique hardware ID. Exact or model matching only."
            }
            DeviceMatch::Exact => "This Windows device path only",
            DeviceMatch::Physical(_) => "Tracks the unique hardware ID across ports",
            DeviceMatch::Model => "Any device with the same vendor and product IDs",
        });
    });
}

fn trigger_row(
    ui: &mut egui::Ui,
    k: usize,
    r: &mut Rule,
    cx: &TriggerCtx,
    pnp: &[(String, String)],
    actions: &mut Vec<Action>,
) {
    let plug = matches!(r.event, RuleEvent::Connected | RuleEvent::Disconnected);
    let remove = trailing_row(
        ui,
        |ui| delete_button(ui, "Remove this trigger").clicked(),
        |ui| {
            let mut ev = r.event;
            egui::ComboBox::from_id_salt(("trig_ev", k))
                .width(180.0)
                .selected_text(event_label(ev))
                .show_ui(ui, |ui| {
                    for e in RuleEvent::ALL {
                        ui.selectable_value(&mut ev, e, event_label(e))
                            .on_hover_text(event_help(e));
                    }
                })
                .response
                .accessible_name("Trigger type");
            if ev != r.event {
                actions.push(Action::SetRuleEvent(k, ev));
            }
            labeled_switch(ui, "This trigger", &mut r.enabled).on_hover_text(
                "Only affects this trigger. Other triggers and Apply now stay available.",
            );
            if r.enabled && !cx.auto_switch && r.event != RuleEvent::Hotkey {
                ui.colored_label(WARN, "Automation off for all profiles");
            }
            if plug {
                if !r.device.is_empty() {
                    if cx.checking {
                        ui.weak("Checking…");
                    } else if matching_device(r, cx, pnp).is_some() {
                        ui.colored_label(OK, "● Connected");
                    } else {
                        ui.weak("○ Disconnected");
                    }
                }
            }
            if plug {
                ui.end_row();
                row_label(ui, "Device");
            }
            if r.event == RuleEvent::Hotkey {
                if cx.recording == Some(k) {
                    ui.spinner();
                    ui.label(
                        RichText::new("Waiting for the keys...")
                            .strong()
                            .color(accent(ui)),
                    );
                } else {
                    match r.keys {
                        Some(hk) => ui.label(RichText::new(hk.to_string()).monospace().strong()),
                        None => ui.colored_label(WARN, "no keys"),
                    };
                    let text = if r.keys.is_some() { "Change" } else { "Set" };
                    if ui
                        .button(text)
                        .on_hover_text("Press or choose a combination such as Ctrl+Alt+Shift+2")
                        .clicked()
                    {
                        actions.push(Action::RecordHotkey(Some(k)));
                    }
                }
            } else if cx.identifying == Some(IdentifyTarget::Rule(k)) {
                ui.spinner();
                ui.label(
                    RichText::new("Waiting for the device...")
                        .strong()
                        .color(accent(ui)),
                );
            } else {
                let connected = matching_device(r, cx, pnp);
                let last_name = ui.scope_id().with(("last_device", &r.device));
                let text = if r.device.is_empty() {
                    RichText::new("Choose a device").color(WARN)
                } else if let Some((_, label)) = connected {
                    ui.data_mut(|d| d.insert_temp(last_name, label.clone()));
                    RichText::new(label)
                } else if plug {
                    let name = ui.data(|d| d.get_temp::<String>(last_name));
                    RichText::new(name.as_deref().unwrap_or(&r.device))
                } else if cx.checking {
                    RichText::new("Checking connection…")
                } else {
                    let name = ui.data(|d| d.get_temp::<String>(last_name));
                    let label = name
                        .map_or_else(|| "Disconnected".into(), |n| format!("Disconnected · {n}"));
                    RichText::new(label).color(WARN)
                };
                let width = if plug {
                    (ui.available_width() - 88.0).clamp(140.0, 460.0)
                } else {
                    260.0
                };
                let resp = egui::ComboBox::from_id_salt(("trig_dev", k))
                    .selected_text(text)
                    .width(width)
                    .truncate()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| {
                        let search = ui.scope_id().with("device_search");
                        let mut query = String::new();
                        if plug {
                            query = ui
                                .data(|d| d.get_temp::<String>(search))
                                .unwrap_or_default();
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut query)
                                        .hint_text("Search name, class or ID"),
                                )
                                .changed()
                            {
                                ui.data_mut(|d| d.insert_temp(search, query.clone()));
                            }
                        }
                        let query = query.to_lowercase();
                        let mut found = false;
                        for (id, label) in cx.devices.iter().chain(if plug { pnp } else { &[] }) {
                            if !query.is_empty()
                                && !label.to_lowercase().contains(&query)
                                && !id.to_lowercase().contains(&query)
                            {
                                continue;
                            }
                            found = true;
                            if ui
                                .selectable_label(id.eq_ignore_ascii_case(&r.device), label)
                                .on_hover_text(id)
                                .clicked()
                            {
                                actions.push(Action::SetRuleDevice(k, id.clone()));
                                ui.data_mut(|d| d.remove::<String>(search));
                                ui.close();
                            }
                        }
                        if !found {
                            ui.weak(if cx.checking {
                                "Checking connections…"
                            } else {
                                "No matches. Check the filter or connect the device."
                            });
                        }
                    });
                let resp = resp.response.accessible_name("Device");
                if !r.device.is_empty() {
                    resp.on_hover_text(&r.device);
                }
                if ui
                    .add_enabled(cx.identifying.is_none(), egui::Button::new("Identify"))
                    .on_hover_text("Identify a keyboard or mouse by pressing a key or clicking")
                    .clicked()
                {
                    actions.push(Action::Identify(IdentifyTarget::Rule(k)));
                }
            }
        },
    );
    if remove {
        actions.push(Action::DeleteRule(k));
        return;
    }
    if r.event == RuleEvent::Hotkey
        && cx.recording != Some(k)
        && let Some(hk) = r.keys.filter(Hotkey::likely_taken)
    {
        ui.colored_label(WARN, format!("Other apps may use {hk} too, and will not receive it while DeskShift is running. Add both Ctrl and Alt to avoid this."));
    }
    if cx.recording == Some(k) {
        hotkey_prompt(ui, k, cx, actions);
    } else if cx.identifying == Some(IdentifyTarget::Rule(k)) {
        identify_prompt(ui, r.event, cx, actions);
    } else if r.event.is_device() && !r.device.is_empty() {
        device_match_picker(ui, k, r, cx, pnp);
    }
    if plug {
        ui.add_space(4.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            row_label(ui, "At startup");
            let (label, help, back) = if r.event == RuleEvent::Connected {
                (
                    "Also if already plugged in when DeskShift starts",
                    "Checked once, a few seconds after DeskShift starts. If several profiles match, the one highest in the list is used.",
                    "Unplugging",
                )
            } else {
                (
                    "Also if not plugged in when DeskShift starts",
                    "Checked once, 15 seconds after DeskShift starts, as some devices connect late. Triggers for devices that are plugged in at startup go first.",
                    "Reconnecting",
                )
            };
            ui.checkbox(&mut r.at_startup, label).on_hover_text(help);
            if r.at_startup && r.temporary() {
                ui.end_row();
                ui.weak(format!("{back} then restores the settings found when DeskShift started. If this profile was already in use, nothing is restored."));
            }
        });
        ui.horizontal_wrapped(|ui| {
            row_label(ui, if r.event == RuleEvent::Connected { "On unplug" } else { "On reconnect" });
            let opposite = if r.event == RuleEvent::Connected {
                ui.checkbox(&mut r.restore_on_unplug, "Restore previous settings");
                RuleEvent::Disconnected
            } else {
                ui.checkbox(&mut r.restore_on_replug, "Restore previous settings");
                RuleEvent::Connected
            };
            if r.temporary() {
                ui.end_row();
                ui.weak("Restores the previous display and audio settings. Switching profiles or quitting cancels this.");
                if let Some(other) = cx.device_rules.iter().filter(|other| other.event == opposite).find(|other|
                    other.device.eq_ignore_ascii_case(&r.device)
                    || other.device_match.matches(&other.device, &r.device)
                    || r.device_match.matches(&r.device, &other.device))
                {
                    ui.colored_label(WARN, format!("The {} trigger for ‘{}’ takes priority. Disable it to restore instead.", event_label(opposite), other.profile));
                }
            }
        });
    }
    if r.event == RuleEvent::Used {
        // What counts as "using" this device.
        ui.horizontal_wrapped(|ui| {
            ui.add_space(28.0);
            ui.weak("Counts:");
            let mut a = r.activity();
            ui.checkbox(&mut a.key_press, "Key press");
            ui.checkbox(&mut a.mouse_button, "Click");
            ui.checkbox(&mut a.mouse_wheel, "Scroll");
            ui.checkbox(&mut a.mouse_move, "Mouse movement")
                .on_hover_text("Not recommended: a bumped mouse would switch");
            if a != r.activity() {
                r.set_activity(a);
            }
            if !(a.key_press || a.mouse_button || a.mouse_wheel || a.mouse_move) {
                ui.colored_label(WARN, "nothing selected: this trigger never fires");
            }
        });
    }
}

impl eframe::App for SettingsApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_devices(ctx);
        self.placement.check(ctx, frame);
        self.poll_work(ctx);
        if self
            .test
            .as_ref()
            .is_some_and(|t| Instant::now() >= t.deadline)
        {
            self.apply(ctx, Action::RevertTest);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(true)))
        }) {
            self.sync_with_file(&ctx);
        }
        self.poll_identify();
        self.poll_ddc(&ctx);
        self.poll_hotkey(&ctx);
        if self.identify.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty() && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }

        let mut actions = Vec::new();

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("DeskShift").size(18.0).strong());
                ui.add_space(16.0);
                for (tab, label) in [
                    (Tab::Profiles, "Profiles"),
                    (Tab::Monitors, "Monitors"),
                    (Tab::Settings, "Settings"),
                ] {
                    ui.selectable_value(&mut self.tab, tab, RichText::new(label).size(15.0));
                }
                ui.separator();
                let mut on = self.automation();
                let state = match on {
                    true => "ON",
                    false if self.config.settings.auto_switch => "PAUSED",
                    false => "OFF",
                };
                if ui.add_enabled_ui(self.load_error.is_none(), |ui| state_switch(ui, "Automation", state, &mut on))
                    .inner
                    .on_hover_text("Keyboard, mouse and plug / unplug triggers of all profiles. Takes effect immediately. Hotkeys and manual switching always work.")
                    .changed()
                {
                    actions.push(Action::SetAutomation(on));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.service_running {
                        ui.colored_label(OK, "● Running");
                    } else {
                        if ui.button("Start").clicked() {
                            actions.push(Action::StartService);
                        }
                        ui.colored_label(WARN, "● Not running");
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::Panel::bottom("bar")
            .resizable(false)
            .exact_size(44.0)
            .frame(
                egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                let dirty = self.dirty();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = primary_button("Save", 100.0);
                    if ui.add_enabled(dirty, save)
                        .on_hover_text("Save changes without running profile actions. Use Reapply to run the current profile again.")
                        .clicked() {
                        actions.push(Action::Save);
                    }
                    let discard = secondary_button(ui, "Discard", 100.0);
                    if ui.add_enabled(dirty, discard).clicked() {
                        actions.push(Action::Discard);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if dirty {
                            ui.label(RichText::new("Unsaved changes").strong());
                        }
                        if let Some(w) = &self.work {
                            ui.spinner();
                            ui.add(egui::Label::new(&w.label).truncate());
                        } else if let Some(s) = &self.status
                            && (s.error || s.at.elapsed() < STATUS_TIME)
                        {
                            if !s.error {
                                ctx.request_repaint_after(STATUS_TIME.saturating_sub(s.at.elapsed()));
                            }
                            if dirty {
                                ui.separator();
                            }
                            let color = if s.error {
                                Color32::from_rgb(220, 70, 60)
                            } else {
                                ui.visuals().weak_text_color()
                            };
                            // Errors stay until they are dismissed or replaced.
                            let dismiss = s.error && delete_button(ui, "Dismiss").clicked();
                            ui.add(
                                egui::Label::new(RichText::new(&s.text).color(color)).truncate(),
                            )
                            .on_hover_text(&s.text);
                            if dismiss {
                                self.status = None;
                            }
                        } else if !dirty {
                            ui.weak("No pending changes");
                        }
                    });
                });
            });

        match (&self.load_error, self.tab) {
            (Some(e), _) => self.load_error_page(ui, e, &mut actions),
            (None, Tab::Profiles) => self.profiles_tab(ui, &mut actions),
            (None, Tab::Monitors) => self.monitors_tab(ui, &mut actions),
            (None, Tab::Settings) => self.settings_tab(ui, &mut actions),
        }
        self.modals(&ctx, &mut actions);

        if !actions.is_empty() {
            ctx.request_repaint();
        }
        for a in actions {
            self.apply(&ctx, a);
        }
        self.cancel_hidden_prompts();
        // Hold the service while the window waits for input, so neither
        // automatic switching nor the trigger hotkeys get in the way.
        self.set_hold(self.waiting());
    }
}

#[cfg(test)]
mod tests;

impl Drop for SettingsApp {
    fn drop(&mut self) {
        // Never leave a test layout or a hold behind.
        self.finish_work();
        self.set_hold(false);
    }
}

/// Run the settings window (blocks until it is closed).
pub fn run(path: PathBuf) -> Result<()> {
    let Some(_instance) = SingleInstance::acquire(platform::SETTINGS_MUTEX)? else {
        platform::activate_window(platform::SETTINGS_TITLE);
        return Ok(());
    };
    let icon = crate::tray::icon_image(64)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(platform::SETTINGS_TITLE)
            .with_inner_size([960.0, 680.0])
            .with_min_inner_size(placement::MIN_SIZE)
            .with_icon(egui::IconData {
                width: icon.width(),
                height: icon.height(),
                rgba: icon.into_raw(),
            }),
        ..Default::default()
    };
    eframe::run_native(
        platform::SETTINGS_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(SettingsApp::new(cc, path)))),
    )
    .map_err(|e| anyhow::anyhow!("settings window failed: {e}"))
}
