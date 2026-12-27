//! Background process: tray icon + automatic switching.
//!
//! Everything runs on one thread inside the hidden window's message loop;
//! there is no polling. Timers are only armed in response to events
//! (display change, resume, hold).

use crate::config::Config;
use crate::display::win32::Win32Display;
use crate::platform::window::{Event, Flow, MessageWindow, WindowOptions, run_message_loop};
use crate::platform::{self, SingleInstance};
use crate::rules::RuleEngine;
use crate::switching::{AUDIO_CHECK_MS, SwitchOutcome, Switcher};
use crate::tray::{MenuItem, TrayIcon};
use anyhow::{Context, Result, ensure};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_F11, VK_F12,
};
use windows::Win32::UI::Shell::{NIN_SELECT, NINF_KEY};

const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
use windows::Win32::UI::WindowsAndMessaging::WM_CONTEXTMENU;

const HOTKEY_EMERGENCY: i32 = 1;
const HOTKEY_PAUSE: i32 = 2;
/// Hotkey triggers use ids `HOTKEY_TRIGGER_BASE + rule index`.
const HOTKEY_TRIGGER_BASE: i32 = 100;

const TIMER_REDETECT: usize = 1;
const TIMER_HOLD_TIMEOUT: usize = 2;
const TIMER_DEFERRED: usize = 3;
const TIMER_TRAY: usize = 4;
const TIMER_STARTUP: usize = 5;
const TIMER_AUDIO: usize = 6;
const TIMER_MISSING: usize = 7;
const TIMER_WAIT: usize = 8;

/// Retry adding the tray icon while the taskbar isn't ready (at sign-in).
const TRAY_RETRY_MS: u32 = 2000;
const TRAY_RETRIES: u32 = 60;

/// When to check for devices that were already connected at startup. At
/// sign-in, displays and audio devices need a moment to appear.
pub const STARTUP_CHECK_MS: u32 = 3000;
/// When to check for devices that are missing at startup. Bluetooth devices
/// and those behind hubs can take a while to connect.
pub const MISSING_CHECK_MS: u32 = 15_000;

/// Delay after `WM_DISPLAYCHANGE` before re-detecting (lets bursts settle).
const REDETECT_DELAY_MS: u32 = 1500;
/// No automatic switching for this long after resume.
const RESUME_HOLD: Duration = Duration::from_secs(5);
/// An external hold (settings window) expires on its own after this long,
/// in case the settings process dies without releasing it.
const HOLD_TIMEOUT_MS: u32 = 120_000;

const CMD_AUTO: u32 = 1;
const CMD_SETTINGS: u32 = 2;
const CMD_STARTUP: u32 = 3;
const CMD_EXIT: u32 = 4;
const CMD_RELOAD: u32 = 5;
const CMD_PROFILE_BASE: u32 = 100;

/// Launch the settings window as a separate process (or focus it).
pub fn open_settings(config_path: &Path) {
    if platform::activate_window(platform::SETTINGS_TITLE) {
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            tracing::error!("cannot locate executable: {e}");
            return;
        }
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--settings");
    if *config_path != Config::default_path() {
        cmd.arg("--config").arg(config_path);
    }
    if let Err(e) = cmd.spawn() {
        tracing::error!("cannot start settings window: {e}");
    }
}

/// Have the running tray app switch to a profile, like its hotkey would.
pub fn activate(config_path: &Path, name: &str) -> Result<()> {
    ensure!(
        !name.is_empty(),
        "Which profile? Use: deskshift.exe --activate \"<profile name>\""
    );
    let config = Config::load(config_path)?;
    let index = config
        .profiles
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(name))
        .with_context(|| format!("There is no profile named '{name}'."))?;
    let profile = &config.profiles[index];
    ensure!(
        profile.has_actions(),
        "The profile '{}' has no actions yet.",
        profile.name
    );
    platform::activate_profile(index, profile, true)
}

struct Service {
    config_path: PathBuf,
    config: Config,
    switcher: Switcher<Win32Display>,
    rules: RuleEngine,
    tray: Option<TrayIcon>,
    window: Option<MessageWindow>,
    /// Currently registered hotkey-trigger ids.
    hotkeys: Vec<i32>,
    /// The settings window holds switching (identifying a device or
    /// recording a hotkey): trigger hotkeys stay unregistered meanwhile so
    /// the window can receive the keys instead of switching.
    settings_hold: bool,
    tray_retries: u32,
}

impl Service {
    fn tooltip(&self) -> String {
        let active = self.switcher.active_name().unwrap_or("no active desk");
        let engine = self.switcher.engine();
        let state = if engine.is_paused() {
            " (paused)"
        } else if engine.is_held(Instant::now()) {
            " (on hold)"
        } else {
            ""
        };
        format!("DeskShift: {active}{state}")
    }

    fn refresh_tray(&mut self) {
        if let Some(window) = &self.window {
            window.publish_status(
                self.switcher.active_name(),
                self.switcher.engine().is_paused(),
            );
        }
        let tip = self.tooltip();
        let paused = self.switcher.engine().is_paused();
        if let Some(t) = &mut self.tray {
            t.update(&tip, paused);
        }
    }

    fn report(&mut self, outcome: Option<SwitchOutcome>) {
        match outcome {
            Some(SwitchOutcome::Switched { from, to, warnings }) => {
                tracing::info!(from = from.as_deref().unwrap_or("(unknown)"), to = %to, "switched");
                if !warnings.is_empty()
                    && let Some(t) = &self.tray
                {
                    t.notify(&format!("Switched to {to}"), &warnings.join("\n"), true);
                }
            }
            Some(SwitchOutcome::Failed { to, error }) => {
                tracing::error!(to = %to, "switch failed: {error}");
                if let Some(t) = &self.tray {
                    t.notify(&format!("Could not switch to {to}"), &error, true);
                }
            }
            None => return,
        }
        if let Some(w) = &self.window
            && self.switcher.audio_pending()
        {
            w.set_timer(TIMER_AUDIO, AUDIO_CHECK_MS);
        }
        self.refresh_tray();
    }

    /// (Re-)register the global hotkeys of hotkey triggers. Ids follow
    /// rule indices, so this must run after every config reload.
    fn register_trigger_hotkeys(&mut self) {
        let Some(w) = self.window else { return };
        for id in self.hotkeys.drain(..) {
            w.unregister_hotkey(id);
        }
        if self.settings_hold {
            return;
        }
        let mut failed = Vec::new();
        for (i, r) in self.config.rules.iter().enumerate() {
            let Some(hk) = r.active_hotkey() else {
                continue;
            };
            let id = HOTKEY_TRIGGER_BASE + i as i32;
            let mods = HOT_KEY_MODIFIERS(hk.modifiers() | MOD_NOREPEAT.0);
            match w.register_hotkey(id, mods, hk.vk) {
                Ok(()) => self.hotkeys.push(id),
                Err(e) => {
                    tracing::warn!("hotkey {hk} for '{}' unavailable: {e:#}", r.profile);
                    failed.push(format!("{hk} ({})", r.profile));
                }
            }
        }
        if !failed.is_empty()
            && let Some(t) = &self.tray
        {
            t.notify(
                "Hotkey already in use",
                &format!("Used by another app: {}", failed.join(", ")),
                true,
            );
        }
    }

    fn reload(&mut self) {
        match Config::load(&self.config_path) {
            Ok(c) => {
                self.switcher.reload(&c);
                self.rules.set_rules(&c.rules);
                self.rules.set_waits(&c.profiles);
                self.config = c;
                self.register_trigger_hotkeys();
                tracing::info!(
                    profiles = self.config.profiles.len(),
                    "configuration reloaded"
                );
            }
            Err(e) => {
                tracing::error!("reload failed: {e:#}");
                if let Some(t) = &self.tray {
                    t.notify("DeskShift configuration error", &format!("{e:#}"), true);
                }
            }
        }
        self.refresh_tray();
    }

    fn run_rules(&mut self, targets: Vec<crate::rules::RuleAction>) {
        for out in self.switcher.on_rules(&targets, Instant::now()) {
            self.report(Some(out));
        }
        if let Some(wait) = self.rules.due_in(Instant::now()) {
            self.switcher.drop_deferred();
            if let Some(w) = &self.window {
                w.set_timer(TIMER_WAIT, wait.as_millis() as u32 + 1);
            }
        }
        self.schedule_deferred();
    }

    /// Wake up when a blocked plug / unplug action can run.
    fn schedule_deferred(&self) {
        if let (Some(w), Some(wait)) = (&self.window, self.switcher.deferred_in(Instant::now())) {
            w.set_timer(TIMER_DEFERRED, wait.as_millis() as u32 + 50);
        }
    }

    fn retry_tray(&mut self, w: &MessageWindow) {
        w.kill_timer(TIMER_TRAY);
        let Some(t) = &mut self.tray else { return };
        if t.is_added() || t.add().is_ok() {
            tracing::info!("tray icon added");
            return;
        }
        self.tray_retries += 1;
        if self.tray_retries < TRAY_RETRIES {
            w.set_timer(TIMER_TRAY, TRAY_RETRY_MS);
        } else {
            tracing::error!("tray icon unavailable");
        }
    }

    fn toggle_pause(&mut self) {
        let engine = self.switcher.engine_mut();
        let paused = !engine.is_paused();
        engine.set_paused(paused);
        tracing::info!(
            "automatic switching {}",
            if paused { "paused" } else { "resumed" }
        );
        self.refresh_tray();
    }

    fn menu(&mut self) -> Flow {
        let Some(tray) = &self.tray else {
            return Flow::Continue;
        };
        let active = self.switcher.active_name().map(str::to_string);
        let mut items = vec![
            MenuItem::Label(format!("Active: {}", active.as_deref().unwrap_or("none"))),
            MenuItem::Separator,
        ];
        if self.config.profiles.is_empty() {
            items.push(MenuItem::Label("No profiles - open Settings".into()));
        }
        for (i, p) in self.config.profiles.iter().enumerate() {
            let checked = active.as_deref() == Some(p.name.as_str());
            // Text after a tab is right-aligned by Windows menus.
            let label = match self.config.hotkeys_for(&p.name).next() {
                Some(hk) => format!("{}\t{hk}", p.name),
                None => p.name.clone(),
            };
            items.push(MenuItem::radio(
                CMD_PROFILE_BASE + i as u32,
                label,
                checked,
                p.has_actions(),
            ));
        }
        items.extend([
            MenuItem::Separator,
            MenuItem::check(
                CMD_AUTO,
                "Automatic switching",
                !self.switcher.engine().is_paused(),
            ),
            MenuItem::item(CMD_SETTINGS, "Settings..."),
            MenuItem::item(CMD_RELOAD, "Reload configuration"),
            MenuItem::check(
                CMD_STARTUP,
                "Launch at Windows startup",
                platform::startup_enabled(),
            ),
            MenuItem::Separator,
            MenuItem::item(CMD_EXIT, "Exit"),
        ]);
        match tray.show_menu(&items) {
            Some(CMD_AUTO) => self.toggle_pause(),
            Some(CMD_SETTINGS) => open_settings(&self.config_path),
            Some(CMD_RELOAD) => self.reload(),
            Some(CMD_STARTUP) => {
                let enable = !platform::startup_enabled();
                if let Err(e) = platform::set_startup(enable) {
                    tracing::error!("{e:#}");
                }
            }
            Some(CMD_EXIT) => {
                // Exit means all of DeskShift, including an open settings
                // window (it still asks about unsaved changes).
                platform::close_settings_window();
                return Flow::Quit;
            }
            Some(id) if id >= CMD_PROFILE_BASE => {
                let idx = (id - CMD_PROFILE_BASE) as usize;
                if let Some(name) = self.switcher.profile_names().get(idx).cloned() {
                    tracing::info!(profile = %name, "manual switch");
                    let out = self.switcher.manual_switch(&name);
                    self.report(out);
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn handle(&mut self, w: &MessageWindow, ev: Event) -> Flow {
        match ev {
            Event::Input { device, kind } => {
                let out = self.switcher.on_input(&device, kind, Instant::now());
                self.report(out);
            }
            Event::Hotkey(HOTKEY_EMERGENCY) => {
                tracing::warn!("emergency hotkey: restoring the safe setup");
                let out = self.switcher.restore_safe();
                if matches!(&out, Some(SwitchOutcome::Switched { warnings, .. }) if warnings.is_empty())
                    && let Some(t) = &self.tray
                {
                    let text = "Automatic switching is paused. Resume it from the tray menu or with Ctrl+Alt+Shift+F11.";
                    t.notify("Safe setup restored", text, false);
                }
                self.report(out);
            }
            Event::Hotkey(HOTKEY_PAUSE) => self.toggle_pause(),
            Event::Hotkey(id) if id >= HOTKEY_TRIGGER_BASE => {
                let idx = (id - HOTKEY_TRIGGER_BASE) as usize;
                if let Some(name) = self.config.rules.get(idx).map(|r| r.profile.clone()) {
                    tracing::info!(profile = %name, "hotkey trigger");
                    let out = self.switcher.manual_switch(&name);
                    self.report(out);
                }
            }
            Event::Hotkey(_) => {}
            Event::DisplayChanged => {
                // Coalesce bursts (including those caused by our own
                // SetDisplayConfig) into one re-detection.
                w.set_timer(TIMER_REDETECT, REDETECT_DELAY_MS);
            }
            Event::Suspending => tracing::info!("system suspending"),
            Event::Resumed => {
                tracing::info!("system resumed; holding switching for {:?}", RESUME_HOLD);
                self.switcher
                    .engine_mut()
                    .hold_until(Instant::now() + RESUME_HOLD);
                w.set_timer(TIMER_REDETECT, REDETECT_DELAY_MS * 2);
                self.refresh_tray();
            }
            Event::Timer(TIMER_REDETECT) => {
                w.kill_timer(TIMER_REDETECT);
                if self.switcher.redetect() {
                    tracing::info!(
                        active = self.switcher.active_name().unwrap_or("(none)"),
                        "display layout changed"
                    );
                }
                self.refresh_tray();
            }
            Event::Timer(TIMER_HOLD_TIMEOUT) => {
                w.kill_timer(TIMER_HOLD_TIMEOUT);
                tracing::warn!("external hold expired");
                self.switcher.engine_mut().set_external_hold(false);
                self.settings_hold = false;
                self.register_trigger_hotkeys();
                self.refresh_tray();
            }
            Event::Timer(TIMER_DEFERRED) => {
                w.kill_timer(TIMER_DEFERRED);
                let out = self.switcher.run_deferred(Instant::now());
                self.report(out);
                self.schedule_deferred();
            }
            Event::Timer(id @ (TIMER_STARTUP | TIMER_MISSING)) => {
                w.kill_timer(id);
                self.switcher.redetect();
                let now = Instant::now();
                let targets = if id == TIMER_STARTUP {
                    self.rules.startup(now)
                } else {
                    self.rules.startup_missing(now)
                };
                let out = self.switcher.on_startup(&targets, now);
                self.report(out);
                self.refresh_tray();
                self.schedule_deferred();
            }
            Event::Timer(TIMER_WAIT) => {
                w.kill_timer(TIMER_WAIT);
                let now = Instant::now();
                if let Some((since, actions)) = self.rules.take_due(now) {
                    for out in self.switcher.on_waited(since, &actions, now) {
                        self.report(Some(out));
                    }
                }
                self.schedule_deferred();
            }
            Event::Timer(TIMER_AUDIO) => {
                if !self.switcher.check_audio(Instant::now()) {
                    w.kill_timer(TIMER_AUDIO);
                }
            }
            Event::Timer(TIMER_TRAY) => self.retry_tray(w),
            Event::Timer(_) => {}
            Event::Hold(hold) => {
                tracing::info!(
                    "automatic switching {} by settings window",
                    if hold { "held" } else { "released" }
                );
                self.switcher.engine_mut().set_external_hold(hold);
                self.settings_hold = hold;
                self.register_trigger_hotkeys();
                if hold {
                    w.set_timer(TIMER_HOLD_TIMEOUT, HOLD_TIMEOUT_MS);
                } else {
                    w.kill_timer(TIMER_HOLD_TIMEOUT);
                }
                self.refresh_tray();
            }
            Event::Tray { event, .. } => {
                if event == NIN_SELECT || event == NIN_KEYSELECT || event == WM_CONTEXTMENU {
                    return self.menu();
                }
            }
            Event::TaskbarCreated => {
                if let Some(t) = &mut self.tray
                    && let Err(e) = t.add()
                {
                    tracing::error!("re-adding tray icon: {e:#}");
                }
            }
            Event::ConfigChanged => self.reload(),
            Event::StatusChanged | Event::WorkAreaChanged => {}
            Event::SetPaused(paused) => {
                if paused != self.switcher.engine().is_paused() {
                    self.toggle_pause();
                }
            }
            Event::ActivateProfile(index, key, reapply) => {
                let out = self.switcher.activate_saved(index, key, reapply);
                self.report(out);
            }
            Event::DevicesChanged => {
                let targets = self.rules.devices_changed();
                self.run_rules(targets);
            }
            Event::DeviceArrived(d) => {
                tracing::debug!(device = %d, "input device connected");
                let targets = self.rules.on_arrival(&d, Instant::now());
                self.run_rules(targets);
            }
            Event::DeviceRemoved(d) => {
                tracing::info!(device = %d, "input device disconnected");
                let targets = self.rules.on_removal(&d, Instant::now());
                self.run_rules(targets);
            }
            Event::Close => return Flow::Quit,
        }
        Flow::Continue
    }
}

/// Run the background process until Exit is chosen from the tray menu.
pub fn run(config_path: PathBuf) -> Result<()> {
    // Crisp tray menu / icon on scaled displays. Fails harmlessly if the
    // awareness was already set (e.g. by a manifest).
    let _ = unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    let Some(_instance) = SingleInstance::acquire(platform::SERVICE_MUTEX)? else {
        // Already running: launching again opens the settings window.
        open_settings(&config_path);
        return Ok(());
    };

    let (config, load_error) = match Config::load(&config_path) {
        Ok(c) => (c, None),
        Err(e) => {
            tracing::error!("{e:#}");
            (Config::default(), Some(format!("{e:#}")))
        }
    };
    let switcher = Switcher::new(&config, Win32Display).with_audio(crate::audio::win32::Win32Audio);
    // Seed the known devices so the arrival burst at registration is ignored.
    let connected = crate::input::win32::list_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.id);
    let mut rules = RuleEngine::new(&config.rules, connected);
    rules.set_waits(&config.profiles);
    tracing::info!(
        active = switcher.active_name().unwrap_or("(unknown)"),
        profiles = config.profiles.len(),
        version = crate::version(),
        "DeskShift started"
    );
    let first_run = config.profiles.is_empty();
    let service = Rc::new(RefCell::new(Service {
        config_path,
        config,
        switcher,
        rules,
        tray: None,
        window: None,
        hotkeys: Vec::new(),
        settings_hold: false,
        tray_retries: 0,
    }));

    let setup_service = service.clone();
    let result = run_message_loop(
        WindowOptions {
            class_name: platform::SERVICE_CLASS,
            raw_input: true,
        },
        move |w| {
            let mut s = setup_service.borrow_mut();
            s.tray = match TrayIcon::new(w.hwnd()) {
                Ok(t) => Some(t),
                Err(e) => {
                    tracing::error!("tray icon unavailable: {e:#}");
                    None
                }
            };
            let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
            if let Err(e) = w.register_hotkey(HOTKEY_EMERGENCY, mods, VK_F12.0 as u32) {
                tracing::warn!("emergency hotkey unavailable: {e:#}");
            }
            if let Err(e) = w.register_hotkey(HOTKEY_PAUSE, mods, VK_F11.0 as u32) {
                tracing::warn!("pause hotkey unavailable: {e:#}");
            }
            if s.tray.as_ref().is_some_and(|t| !t.is_added()) {
                w.set_timer(TIMER_TRAY, TRAY_RETRY_MS);
            }
            if s.rules.checks_startup(crate::config::RuleEvent::Connected) {
                w.set_timer(TIMER_STARTUP, STARTUP_CHECK_MS);
            }
            if s.rules
                .checks_startup(crate::config::RuleEvent::Disconnected)
            {
                w.set_timer(TIMER_MISSING, MISSING_CHECK_MS);
            }
            s.window = Some(*w);
            s.register_trigger_hotkeys();
            s.refresh_tray();
            if let (Some(t), Some(err)) = (&s.tray, &load_error) {
                t.notify("DeskShift configuration error", err, true);
            }
            if first_run && load_error.is_none() {
                drop(s);
                open_settings(&setup_service.borrow().config_path);
            }
            Ok(())
        },
        move |w, ev| {
            let mut s = service.borrow_mut();
            let flow = s.handle(w, ev);
            if let Flow::Quit = flow {
                // Remove the icon while the window still exists.
                s.tray = None;
            }
            flow
        },
    );
    tracing::info!("DeskShift exiting");
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only requests that are refused before the tray app is asked.
    #[test]
    fn bad_activation_requests_are_explained() {
        let path =
            std::env::temp_dir().join(format!("deskshift-activate-{}.toml", std::process::id()));
        std::fs::write(&path, "[[profiles]]\nname = \"Empty\"\n").unwrap();
        let error = |name| activate(&path, name).unwrap_err().to_string();
        assert!(error("").contains("Which profile"));
        assert!(error("Desk A").contains("'Desk A'"));
        assert!(error("empty").contains("'Empty' has no actions"));
        std::fs::remove_file(&path).unwrap();
    }
}
