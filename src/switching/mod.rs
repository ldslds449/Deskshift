//! Event-driven switching state machine.
//!
//! [`SwitchEngine`] is pure logic (time is injected) and decides *whether*
//! to switch. [`Switcher`] combines it with profile resolution and a
//! [`DisplayController`] to actually perform switches.

mod audio_watch;
pub(crate) mod plan;
mod temporary;
use crate::audio::{AudioController, AudioFlow, Resolved, available};
use crate::config::{Config, MonitorInput, Profile, SafeSetup};
use crate::display::mccs::InputSource;
use crate::display::{DisplayController, DisplayLayout, Projection, settled};
use crate::input::InputKind;
use crate::profile::{ProfileResolver, detect_active};
use crate::rules::RuleAction;
pub use audio_watch::AUDIO_CHECK_MS;
use plan::{Handled, InputPlan};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use temporary::Temporary;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreReason {
    UnassignedDevice,
    AlreadyActive,
    TriggerDisabled,
    Paused,
    SwitchInProgress,
    Cooldown,
    Debounce,
    /// This profile keeps failing: wait longer before input retries it.
    Backoff,
    /// Switching is temporarily held (after resume, or while the settings
    /// window identifies devices / tests a profile).
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Ignore(IgnoreReason),
    /// Begin switching to the given profile index. The caller must call
    /// [`SwitchEngine::finish_switch`] afterwards.
    Switch(usize),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    /// No automatic switch for this long after one to this profile.
    pub cooldown: Duration,
    /// Other devices are ignored for this long after this profile's were used.
    pub debounce: Duration,
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Per profile.
    pub timing: Vec<Timing>,
    pub auto_switch: bool,
}

impl From<&Config> for EngineConfig {
    fn from(c: &Config) -> Self {
        let timing = |p: &Profile| Timing {
            cooldown: Duration::from_millis(p.cooldown_ms()),
            debounce: Duration::from_millis(p.debounce_ms()),
        };
        Self {
            timing: c.profiles.iter().map(timing).collect(),
            auto_switch: c.settings.auto_switch,
        }
    }
}

#[derive(Debug)]
pub struct SwitchEngine {
    cfg: EngineConfig,
    active: Option<usize>,
    switching: Option<usize>,
    last_switch_end: Option<Instant>,
    /// The target of that switch, even if it failed.
    last_target: Option<usize>,
    last_active_input: Option<Instant>,
    hold_until: Option<Instant>,
    external_hold: bool,
    /// Profile whose last switches failed, and how many in a row.
    failures: Option<(usize, u32)>,
}

/// How long input must wait before retrying a profile that failed `n` times
/// in a row. The first retry only waits for the normal cooldown.
fn retry_delay(n: u32) -> Duration {
    Duration::from_secs(match n {
        0 | 1 => 0,
        2 => 10,
        _ => 60,
    })
}

impl SwitchEngine {
    pub fn new(cfg: EngineConfig, active: Option<usize>) -> Self {
        Self {
            cfg,
            active,
            switching: None,
            last_switch_end: None,
            last_target: None,
            last_active_input: None,
            hold_until: None,
            external_hold: false,
            failures: None,
        }
    }

    fn timing(&self, profile: Option<usize>) -> Timing {
        profile
            .and_then(|i| self.cfg.timing.get(i))
            .copied()
            .unwrap_or_default()
    }

    fn cooldown(&self) -> Duration {
        self.timing(self.last_target).cooldown
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn is_paused(&self) -> bool {
        !self.cfg.auto_switch
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.cfg.auto_switch = !paused;
    }

    /// Feed an input event already resolved to a profile. `counts`: the
    /// device's trigger accepts this kind of input (e.g. not movement).
    pub fn on_input(&mut self, profile: Option<usize>, counts: bool, now: Instant) -> Decision {
        use IgnoreReason::*;
        if self.switching.is_some() {
            return Decision::Ignore(SwitchInProgress);
        }
        let Some(target) = profile else {
            return Decision::Ignore(UnassignedDevice);
        };
        if Some(target) == self.active {
            // Any activity on the active desk (including movement) keeps it
            // "hot" for the debounce window.
            self.last_active_input = Some(now);
            return Decision::Ignore(AlreadyActive);
        }
        if !counts {
            return Decision::Ignore(TriggerDisabled);
        }
        if !self.cfg.auto_switch {
            return Decision::Ignore(Paused);
        }
        if self.external_hold || self.hold_until.is_some_and(|t| now < t) {
            return Decision::Ignore(Held);
        }
        if self
            .last_switch_end
            .is_some_and(|t| now.saturating_duration_since(t) < self.cooldown())
        {
            return Decision::Ignore(Cooldown);
        }
        if self
            .last_active_input
            .is_some_and(|t| now.saturating_duration_since(t) < self.timing(self.active).debounce)
        {
            return Decision::Ignore(Debounce);
        }
        // Without this, every key press would retry (and notify) forever.
        if let (Some((failed, n)), Some(end)) = (self.failures, self.last_switch_end)
            && failed == target
            && now.saturating_duration_since(end) < retry_delay(n)
        {
            return Decision::Ignore(Backoff);
        }
        self.switching = Some(target);
        Decision::Switch(target)
    }

    /// A trigger rule asks to activate `target`. Respects pause, hold,
    /// cooldown and concurrency, but not debounce or trigger kinds.
    /// `reapply` switches even if `target` is believed active (used for
    /// profiles with monitor inputs, whose real state can't be seen in the
    /// display layout).
    pub fn on_trigger(&mut self, target: usize, now: Instant, reapply: bool) -> Decision {
        use IgnoreReason::*;
        if self.switching.is_some() {
            return Decision::Ignore(SwitchInProgress);
        }
        if Some(target) == self.active && !reapply {
            return Decision::Ignore(AlreadyActive);
        }
        if !self.cfg.auto_switch {
            return Decision::Ignore(Paused);
        }
        if self.is_held(now) {
            return Decision::Ignore(Held);
        }
        if self
            .last_switch_end
            .is_some_and(|t| now.saturating_duration_since(t) < self.cooldown())
        {
            return Decision::Ignore(Cooldown);
        }
        self.switching = Some(target);
        Decision::Switch(target)
    }

    /// Begin a manual switch, bypassing triggers, pause, debounce and
    /// cooldown. Returns false if a switch is already running.
    pub fn begin_manual(&mut self, target: usize) -> bool {
        if self.switching.is_some() {
            return false;
        }
        self.switching = Some(target);
        true
    }

    /// Complete the in-flight switch. Cooldown starts now whether or not it
    /// succeeded, which also prevents tight retry loops on failure.
    /// Suppress automatic switching until `until` (e.g. after resume while
    /// monitors re-enumerate).
    pub fn hold_until(&mut self, until: Instant) {
        self.hold_until = Some(self.hold_until.map_or(until, |t| t.max(until)));
    }

    /// Hold requested by another process; stays until released.
    pub fn set_external_hold(&mut self, hold: bool) {
        self.external_hold = hold;
    }

    pub fn is_held(&self, now: Instant) -> bool {
        self.external_hold || self.hold_until.is_some_and(|t| now < t)
    }

    /// Time until neither the resume hold nor the cooldown blocks a trigger.
    fn blocked_for(&self, now: Instant) -> Duration {
        let cooldown = self.last_switch_end.map(|t| t + self.cooldown());
        self.hold_until
            .into_iter()
            .chain(cooldown)
            .map(|t| t.saturating_duration_since(now))
            .max()
            .unwrap_or_default()
    }

    /// Overwrite the active profile after an external display change.
    /// Ignored while a switch is in flight.
    pub fn set_active(&mut self, active: Option<usize>) {
        if self.switching.is_none() {
            self.active = active;
        }
    }

    /// The displays were changed without a profile.
    fn restored(&mut self, now: Instant) {
        self.active = None;
        self.failures = None;
        self.last_target = None;
        self.last_switch_end = Some(now);
        self.last_active_input = None;
    }

    pub fn finish_switch(&mut self, success: bool, now: Instant) {
        if let Some(t) = self.switching.take() {
            self.last_target = Some(t);
            if success {
                self.active = Some(t);
                self.failures = None;
            } else {
                let n = self.failures.filter(|f| f.0 == t).map_or(0, |f| f.1);
                self.failures = Some((t, n.saturating_add(1)));
            }
        }
        self.last_switch_end = Some(now);
        self.last_active_input = None;
    }
}

#[derive(Debug, PartialEq)]
pub enum SwitchOutcome {
    /// `warnings`: non-fatal problems (e.g. an audio device is missing).
    Switched {
        from: Option<String>,
        to: String,
        warnings: Vec<String>,
    },
    Failed {
        to: String,
        error: String,
    },
}

/// Ties together resolution, the state machine and a display backend.
pub struct Switcher<D: DisplayController> {
    engine: SwitchEngine,
    configured_auto_switch: bool,
    resolver: ProfileResolver,
    names: Vec<String>,
    profiles: Vec<Profile>,
    /// This PC's input per monitor (lower-cased monitor id).
    homes: Vec<(String, InputSource)>,
    display: D,
    audio: Option<Box<dyn AudioController>>,
    safety: Option<SafeSetup>,
    /// Keep the default audio devices of profiles that don't select one.
    keep_audio: bool,
    audio_watch: Option<audio_watch::Watch>,
    displaced: Vec<audio_watch::Displaced>,
    temporary: Option<Temporary<D::Snapshot>>,
    /// Latest plug / unplug action blocked by the cooldown or the resume
    /// hold; [`Switcher::run_deferred`] performs it once that ends.
    deferred: Option<RuleAction>,
    /// By the active profile, if it was applied since the start.
    handled: Handled,
    /// The input last sent to each monitor (lower-cased id).
    last_inputs: HashMap<String, InputSource>,
    /// What the display looked like right after the active projection
    /// profile was applied, to notice later changes (e.g. Win+P).
    projected: Option<(Projection, DisplaySignature)>,
}

/// Active monitors and the number of distinct positions (mirrored monitors
/// share one), which tells the projection modes apart.
type DisplaySignature = (HashSet<String>, usize);

fn signature(layout: &DisplayLayout) -> DisplaySignature {
    let positions: HashSet<_> = layout.monitors.iter().map(|m| (m.x, m.y)).collect();
    (layout.monitor_set(), positions.len())
}

/// How long to wait for a missing audio device: HDMI / DisplayPort audio
/// endpoints appear a moment after their display is enabled.
const AUDIO_WAIT: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(2)
};

impl<D: DisplayController> Switcher<D> {
    pub fn new(config: &Config, mut display: D) -> Self {
        let active = display
            .current_layout()
            .ok()
            .and_then(|cur| detect_active(&config.profiles, &cur));
        let mut s = Self {
            engine: SwitchEngine::new(EngineConfig::from(config), None),
            configured_auto_switch: config.settings.auto_switch,
            resolver: ProfileResolver::new(config),
            names: config.profiles.iter().map(|p| p.name.clone()).collect(),
            profiles: config.profiles.clone(),
            homes: homes(config),
            display,
            audio: None,
            safety: config.safety.clone(),
            keep_audio: config.settings.keep_audio,
            audio_watch: None,
            displaced: Vec::new(),
            temporary: None,
            deferred: None,
            projected: None,
            handled: Handled::default(),
            last_inputs: HashMap::new(),
        };
        let left_on = s
            .display
            .current_layout()
            .ok()
            .and_then(|cur| s.detect_left_on(&cur));
        let verified = left_on.or_else(|| active.filter(|&a| s.inputs_match(a)));
        s.engine.set_active(verified);
        s
    }

    /// Enable switching default audio devices.
    pub fn with_audio(mut self, audio: impl AudioController + 'static) -> Self {
        self.audio = Some(Box::new(audio));
        self
    }

    /// For a profile with monitor inputs, check the monitors really are on
    /// those inputs. A failed read counts as a mismatch: the monitor is
    /// probably showing another computer. Profiles without inputs match.
    fn inputs_match(&mut self, idx: usize) -> bool {
        let p = self.profiles[idx].clone();
        // A monitor the profile turns off can't be read.
        p.inputs
            .iter()
            .filter(|e| !p.turns_off(&e.monitor))
            .all(|e| match self.display.get_input(&e.monitor) {
                Ok(cur) => cur == e.input,
                Err(err) => {
                    tracing::debug!("cannot read input of '{}': {err:#}", e.name);
                    false
                }
            })
    }

    /// After a restart: the profile that left displays on to switch their
    /// input, which must still be selected. Applying it again would turn them
    /// off otherwise, e.g. at every other start of the computer.
    fn detect_left_on(&mut self, cur: &DisplayLayout) -> Option<usize> {
        for i in 0..self.profiles.len() {
            let p = self.profiles[i].clone();
            let on: Vec<_> = p
                .inputs
                .iter()
                .filter(|e| {
                    p.turns_off(&e.monitor) && !e.off_again && cur.find(&e.monitor).is_some()
                })
                // On this PC's own input it is just a display that is on.
                .filter(|e| self.home(&e.monitor) != Some(e.input))
                .collect();
            let left_on: HashSet<_> = on.iter().map(|e| e.monitor.to_ascii_lowercase()).collect();
            if !on.is_empty()
                && p.matches_layout(&without(cur, &left_on))
                && on.iter().all(|e| {
                    self.display
                        .get_input(&e.monitor)
                        .is_ok_and(|now| now == e.input)
                })
                && self.inputs_match(i)
            {
                self.handled.left_on = left_on;
                return Some(i);
            }
        }
        None
    }

    /// Re-detect the active profile from the live display layout (after
    /// `WM_DISPLAYCHANGE`, resume, or a manual change in Windows Settings).
    /// Returns true if the active profile changed.
    ///
    /// The current active profile is kept while it is still consistent with
    /// the live layout. In particular a profile without a display layout
    /// (e.g. one that only hands a monitor to another computer) is never
    /// overridden just because the monitor set still matches another
    /// profile; otherwise switching back would be impossible.
    pub fn redetect(&mut self) -> bool {
        let cur = match self.display.current_layout() {
            Ok(cur) => cur,
            Err(e) => {
                tracing::warn!("cannot read display layout: {e:#}");
                return false;
            }
        };
        if let Some(a) = self.engine.active() {
            let p = &self.profiles[a];
            let consistent = match (&p.display, p.projection) {
                (Some(_), _) => {
                    let mut left_on = self.handled.left_on.clone();
                    left_on.retain(|m| {
                        p.inputs
                            .iter()
                            .any(|e| !e.off_again && e.monitor.eq_ignore_ascii_case(m))
                            && p.turns_off(m)
                    });
                    p.matches_layout(&without(&cur, &left_on))
                }
                (None, Some(mode)) => self
                    .projected
                    .as_ref()
                    .is_none_or(|(m, s)| *m == mode && *s == signature(&cur)),
                (None, None) => true,
            };
            if consistent {
                return false;
            }
        }
        let detected = self.detect(&cur).filter(|&d| self.inputs_match(d));
        let changed = detected != self.engine.active();
        self.handled = Handled::default();
        self.engine.set_active(detected);
        changed
    }

    fn detect(&self, cur: &DisplayLayout) -> Option<usize> {
        detect_active(&self.profiles, cur)
    }

    /// Replace profiles and settings, keeping the display backend, the
    /// temporary tray override (unless the setting changed) and any external hold.
    pub fn reload(&mut self, config: &Config) {
        self.deferred = None;
        if self
            .temporary
            .as_ref()
            .is_some_and(|t| !config.rules.contains(&t.rule))
        {
            self.temporary = None;
        }
        let paused = self.engine.is_paused();
        let held = self.engine.external_hold;
        // Keep the active profile (by name) across the reload.
        let active = self.active_name().and_then(|n| {
            config
                .profiles
                .iter()
                .position(|p| p.name.eq_ignore_ascii_case(n))
        });
        self.engine = SwitchEngine::new(EngineConfig::from(config), active);
        self.engine.set_external_hold(held);
        if self.configured_auto_switch == config.settings.auto_switch {
            self.engine.set_paused(paused);
        }
        self.configured_auto_switch = config.settings.auto_switch;
        self.resolver = ProfileResolver::new(config);
        self.names = config.profiles.iter().map(|p| p.name.clone()).collect();
        self.profiles = config.profiles.clone();
        self.homes = homes(config);
        self.keep_audio = config.settings.keep_audio;
        self.safety = config.safety.clone();
        self.redetect();
    }

    pub fn profile_names(&self) -> &[String] {
        &self.names
    }

    pub fn engine(&self) -> &SwitchEngine {
        &self.engine
    }

    pub fn active_name(&self) -> Option<&str> {
        self.engine.active().map(|i| self.names[i].as_str())
    }

    pub fn engine_mut(&mut self) -> &mut SwitchEngine {
        &mut self.engine
    }

    pub fn display_mut(&mut self) -> &mut D {
        &mut self.display
    }

    /// Handle an input event. Returns `Some` only when a switch was attempted.
    pub fn on_input(
        &mut self,
        device_id: &str,
        kind: InputKind,
        now: Instant,
    ) -> Option<SwitchOutcome> {
        let found = self.resolver.lookup(device_id);
        let profile = found.map(|(i, _)| i);
        let counts = found.is_some_and(|(_, a)| a.allows(kind));
        match self.engine.on_input(profile, counts, now) {
            Decision::Ignore(reason) => {
                if !matches!(
                    reason,
                    IgnoreReason::UnassignedDevice | IgnoreReason::AlreadyActive
                ) {
                    tracing::debug!(?reason, ?profile, "input ignored");
                }
                None
            }
            Decision::Switch(target) => Some(self.execute(target)),
        }
    }

    /// A trigger rule fired for profile `name`.
    pub fn on_trigger(&mut self, name: &str, now: Instant) -> Option<SwitchOutcome> {
        let idx = self
            .names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))?;
        // Inputs can't be detected reliably and audio may have been changed
        // by hand, so a trigger re-applies them even when already active.
        let reapply = !self.profiles[idx].inputs.is_empty() || self.profiles[idx].has_audio();
        match self.engine.on_trigger(idx, now, reapply) {
            Decision::Ignore(reason) => {
                tracing::info!(?reason, profile = name, "rule ignored");
                None
            }
            Decision::Switch(t) => Some(self.execute(t)),
        }
    }

    pub fn activate_saved(
        &mut self,
        index: usize,
        key: usize,
        reapply: bool,
    ) -> Option<SwitchOutcome> {
        let Some(profile) = self
            .profiles
            .get(index)
            .filter(|p| p.has_actions() && p.activation_key().ok() == Some(key))
        else {
            return Some(SwitchOutcome::Failed {
                to: "profile".into(),
                error: "Profile changed. Reload the configuration and try again.".into(),
            });
        };
        // A second click can arrive before the settings window refreshes its status.
        if !reapply && self.engine.active() == Some(index) {
            return None;
        }
        self.manual_switch(&profile.name.clone())
    }

    /// Switch to a profile by name regardless of pause/cooldown.
    pub fn manual_switch(&mut self, name: &str) -> Option<SwitchOutcome> {
        let idx = self
            .names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))?;
        if !self.engine.begin_manual(idx) {
            return None;
        }
        Some(self.execute(idx))
    }

    /// Emergency: the saved setup, or else every display, on this PC's
    /// inputs. It uses no profile, does as much as it can, and pauses
    /// automatic switching: the next key press could undo it otherwise.
    pub fn restore_safe(&mut self) -> Option<SwitchOutcome> {
        if self.engine.switching.is_some() {
            return None;
        }
        self.deferred = None;
        self.temporary = None;
        self.engine.set_paused(true);
        let from = self.active_name().map(str::to_string);
        let to = "safe setup".to_string();
        let before = self.audio_before();
        let safety = self.safety.clone().unwrap_or_default();
        let mut problems = Vec::new();
        let saved = safety.display.as_ref().is_some_and(|layout| {
            self.display
                .apply(layout, false)
                .inspect_err(|e| {
                    problems.push(format!(
                        "Saved displays: {e:#}. Turned on all displays instead."
                    ))
                })
                .is_ok()
        });
        let shown = saved
            // Extending needs at least two displays.
            || self.display.project(Projection::Extend).is_ok()
            || self
                .display
                .project(Projection::PcOnly)
                .inspect_err(|e| problems.push(format!("Displays: {e:#}")))
                .is_ok();
        let deadline = Some(crate::display::settle_deadline());
        let on = self
            .display
            .current_layout()
            .map(|l| l.monitor_set())
            .unwrap_or_default();
        for (monitor, home) in self.homes.clone().iter().filter(|(m, _)| on.contains(m)) {
            if self.display.get_input(monitor).is_ok_and(|i| i == *home) {
                continue;
            }
            if let Err(e) = settled(deadline, || self.set_input(monitor, *home)) {
                problems.push(format!("Select {home} with the monitor buttons: {e:#}"));
            }
        }
        let audio = Profile {
            audio_output: safety.audio_output.into_iter().collect(),
            audio_input: safety.audio_input.into_iter().collect(),
            ..Default::default()
        };
        problems.extend(self.apply_audio(&audio, AUDIO_WAIT, None));
        self.watch_audio(before, |flow| audio.audio(flow).to_vec(), &[]);
        self.projected = None;
        self.handled = Handled::default();
        self.engine.restored(Instant::now());
        self.redetect();
        Some(if shown {
            SwitchOutcome::Switched {
                from,
                to,
                warnings: problems,
            }
        } else {
            SwitchOutcome::Failed {
                to,
                error: problems.join("; "),
            }
        })
    }

    fn execute(&mut self, target: usize) -> SwitchOutcome {
        self.execute_with(target, None)
    }

    fn execute_with(
        &mut self,
        target: usize,
        mut temporary: Option<Temporary<D::Snapshot>>,
    ) -> SwitchOutcome {
        // Any newer switch supersedes a waiting plug / unplug action.
        self.deferred = None;
        let from = self.active_name().map(str::to_string);
        let profile = self.profiles[target].clone();
        let to = profile.name.clone();
        // Displays bring their audio devices along.
        let affects_audio = profile.changes_display() || !profile.inputs.is_empty();
        let before = if affects_audio {
            self.audio_before()
        } else {
            Vec::new()
        };
        let result = self.apply_profile(&profile, temporary.as_mut());
        // Use the completion time for the cooldown so a slow switch does
        // not eat into it.
        let ok = result.is_ok();
        self.engine.finish_switch(ok, Instant::now());
        match result {
            Ok(()) => {
                self.remember_projection();
                // Audio last, and never fatal: a missing headset must not
                // fail or roll back a display switch.
                // Only a display can make an endpoint appear late (HDMI / DP
                // audio), so only then wait for it.
                let wait = if affects_audio {
                    AUDIO_WAIT
                } else {
                    Duration::ZERO
                };
                let warnings = self.apply_audio(&profile, wait, temporary.as_mut());
                if affects_audio {
                    self.watch_audio(before, |flow| profile.audio(flow).to_vec(), &[]);
                }
                self.temporary = temporary;
                for w in &warnings {
                    tracing::warn!("{w}");
                }
                SwitchOutcome::Switched { from, to, warnings }
            }
            Err(e) => {
                let mut error = format!("{e:#}");
                if let Some(mut t) = temporary {
                    t.audio.clear();
                    for warning in self.restore_settings(t) {
                        error.push_str(&format!("; {warning}"));
                    }
                }
                if affects_audio {
                    self.watch_audio(before, |_| Vec::new(), &[]);
                }
                SwitchOutcome::Failed { to, error }
            }
        }
    }

    fn remember_projection(&mut self) {
        let mode = self
            .engine
            .active()
            .and_then(|i| self.profiles[i].projection);
        self.projected = mode.and_then(|m| {
            let cur = self.display.current_layout().ok()?;
            Some((m, signature(&cur)))
        });
    }

    /// Order: inputs of monitors the layout turns off, the display layout (it
    /// validates, verifies and rolls back itself), then the other inputs.
    /// DDC/CI only reaches active monitors. If a step fails, the earlier ones
    /// are undone so a failed switch never leaves a half-applied profile.
    fn apply_profile(
        &mut self,
        p: &Profile,
        temporary: Option<&mut Temporary<D::Snapshot>>,
    ) -> anyhow::Result<()> {
        if !p.has_actions() {
            anyhow::bail!("profile '{}' has no actions", p.name);
        }
        // A temporary switch has its own snapshot, restored by the caller.
        let undoable = !p.inputs.is_empty() && (p.changes_display() || self.turns_on(p)?);
        let snapshot = if temporary.is_none() && undoable {
            Some(self.display.snapshot()?)
        } else {
            None
        };
        let mut done = Progress {
            temporary: temporary.is_some(),
            ..Default::default()
        };
        let result = self.apply_steps(p, temporary.is_some(), &mut done);
        if let Some(t) = temporary {
            t.inputs = done
                .sent
                .iter()
                .filter_map(|e| Some((e.monitor.clone(), done.old(&e.monitor)?)))
                .collect();
            t.woken.clone_from(&done.woken);
        }
        let Err(e) = result else {
            self.handled = done.handled;
            return Ok(());
        };
        if done.temporary {
            return Err(e);
        }
        let mut errors = vec![format!("{e:#}")];
        let (first, later) = done.sent.split_at(done.first);
        // Displays that were off can only be reached until the layout is back.
        let deadline = (!done.woken.is_empty()).then(crate::display::settle_deadline);
        for e in later.iter().rev() {
            self.undo_input(e, &done, deadline, &mut errors);
        }
        if done.layout_changed
            && let Some(snapshot) = snapshot
            && let Err(restore) = self.display.restore(&snapshot)
        {
            errors.push(format!("could not restore displays: {restore:#}"));
        }
        let deadline = Some(crate::display::settle_deadline());
        for e in first.iter().rev() {
            self.undo_input(e, &done, deadline, &mut errors);
        }
        anyhow::bail!(errors.join("; "))
    }

    /// Displays that are off have to be turned on to switch their input.
    fn turns_on(&mut self, p: &Profile) -> anyhow::Result<bool> {
        let on = self.display.current_layout()?.monitor_set();
        Ok(!InputPlan::new(p, &on, self.past(p)).wake.is_empty())
    }

    /// What `p` already did, if it is active.
    fn past(&self, p: &Profile) -> Option<&Handled> {
        (self.active_name() == Some(&p.name)).then_some(&self.handled)
    }

    fn undo_input(
        &mut self,
        e: &MonitorInput,
        done: &Progress,
        deadline: Option<Instant>,
        errors: &mut Vec<String>,
    ) {
        let restored = match done.old(&e.monitor) {
            Some(old) => settled(deadline, || self.set_input(&e.monitor, old)),
            None => Err(anyhow::anyhow!("its previous input is unknown")),
        };
        if let Err(err) = restored {
            errors.push(format!("could not switch '{}' back: {err:#}", label(e)));
        }
    }

    /// `must_undo`: refuse to switch an input that can't be read first.
    fn apply_steps<'a>(
        &mut self,
        p: &'a Profile,
        must_undo: bool,
        done: &mut Progress<'a>,
    ) -> anyhow::Result<()> {
        if p.inputs.is_empty() {
            return self.change_layout(p, None).map(drop);
        }
        if let Some(e) = p.mirrored_input() {
            anyhow::bail!(
                "'{}' shows the same picture as another display, so its input can't be switched",
                label(e)
            );
        }
        let current = self.display.current_layout()?;
        let on = current.monitor_set();
        let is_on = |e: &MonitorInput| on.contains(&e.monitor.to_ascii_lowercase());
        let plan = InputPlan::new(p, &on, self.past(p));
        let target = p.target_layout(|| Ok(current.clone()))?;
        // Check before changing anything: a monitor that shows another
        // computer may not accept the way back. Windows decides which
        // displays a projection mode uses.
        if p.projection.is_none() {
            let mut stays = target
                .as_ref()
                .map_or_else(|| on.clone(), DisplayLayout::monitor_set);
            stays.extend(plan.left_on());
            self.check_visible(p, &stays)?;
        }
        let target = plan.layout(target, &current, |m| self.display.mode_of(m))?;
        let later = plan.after_layout();
        let undo =
            must_undo || !plan.first.is_empty() || !plan.wake.is_empty() || p.inputs.len() > 1;
        if undo {
            for &e in plan.first.iter().chain(&later).filter(|e| is_on(e)) {
                self.remember_input(e, must_undo, None, done)?;
            }
        }
        self.send_inputs(&plan.first, None, done)?;
        done.first = done.sent.len();
        done.layout_changed = self.change_layout(p, target.as_ref())?;
        done.woken = plan.wake.iter().map(|e| e.monitor.clone()).collect();
        let deadline = done.layout_changed.then(crate::display::settle_deadline);

        let now_on = self.display.current_layout()?.monitor_set();
        let mut stays = now_on.clone();
        stays.retain(|m| !plan.off_again(m));
        self.check_visible(p, &stays)?;
        let off: Vec<_> = later
            .iter()
            .filter(|e| !now_on.contains(&e.monitor.to_ascii_lowercase()))
            .map(|e| {
                format!(
                    "'{}' is not active on this PC, so its input can't be switched",
                    label(e)
                )
            })
            .collect();
        if !off.is_empty() {
            anyhow::bail!(off.join("; "));
        }
        if undo {
            for &e in later.iter().filter(|e| !is_on(e)) {
                self.remember_input(
                    e,
                    must_undo,
                    deadline.filter(|_| must_undo || plan.wake.contains(&e)),
                    done,
                )?;
            }
        }
        self.send_inputs(&later, deadline, done)?;
        if plan.wake.iter().any(|e| e.off_again)
            && let Some(layout) = plan.turn_off_again(self.display.current_layout()?)
        {
            self.display.apply(&layout, p.active_displays)?;
        }
        done.handled = plan.handled();
        Ok(())
    }

    /// Returns whether anything had to change.
    fn change_layout(
        &mut self,
        p: &Profile,
        target: Option<&DisplayLayout>,
    ) -> anyhow::Result<bool> {
        if target.is_none() && !p.changes_display() {
            return Ok(false);
        }
        let current = self.display.current_layout()?;
        let own = if target.is_none() {
            p.target_layout(|| Ok(current.clone()))?
        } else {
            None
        };
        if let Some(layout) = target.or(own.as_ref()) {
            if layout.is_applied(&current) {
                tracing::info!("the displays are already set up like this");
                return Ok(false);
            }
            self.display.apply(layout, p.active_displays)?;
        } else if let Some(mode) = p.projection {
            if self
                .projected
                .as_ref()
                .is_some_and(|(m, s)| *m == mode && *s == signature(&current))
            {
                return Ok(false);
            }
            self.display.project(mode)?;
        }
        Ok(true)
    }

    fn set_input(&mut self, monitor: &str, input: InputSource) -> anyhow::Result<()> {
        self.display.set_input(monitor, input)?;
        self.last_inputs.insert(monitor.to_ascii_lowercase(), input);
        Ok(())
    }

    /// Does the monitor already show `e.input`? If it was last sent
    /// elsewhere, don't rely on it: some monitors always report one input.
    fn shows(&mut self, e: &MonitorInput) -> bool {
        self.last_inputs
            .get(&e.monitor.to_ascii_lowercase())
            .is_none_or(|last| *last == e.input)
            && self
                .display
                .get_input(&e.monitor)
                .is_ok_and(|now| now == e.input)
    }

    fn check_visible(&self, p: &Profile, on: &HashSet<String>) -> anyhow::Result<()> {
        if p.hides_pc(on, |m| self.home(m)) {
            anyhow::bail!(
                "switching these inputs would leave this PC with no visible display; \
                 enable \"allow no display\" on profile '{}' if that is intended",
                p.name
            );
        }
        Ok(())
    }

    fn remember_input(
        &mut self,
        e: &MonitorInput,
        required: bool,
        deadline: Option<Instant>,
        done: &mut Progress,
    ) -> anyhow::Result<()> {
        match settled(deadline, || self.display.get_input(&e.monitor)) {
            Ok(old) => done.old.push((e.monitor.to_ascii_lowercase(), old)),
            Err(err) if required => {
                anyhow::bail!("Cannot remember input for '{}': {err:#}", label(e))
            }
            Err(_) => {}
        }
        Ok(())
    }

    fn send_inputs<'a>(
        &mut self,
        inputs: &[&'a MonitorInput],
        deadline: Option<Instant>,
        done: &mut Progress<'a>,
    ) -> anyhow::Result<()> {
        let mut errors = Vec::new();
        for &e in inputs {
            let label = label(e);
            if self.shows(e) {
                tracing::info!(monitor = %label, input = %e.input, "monitor input already selected");
                continue;
            }
            if self.home(&e.monitor).is_none() {
                tracing::warn!(
                    "this PC's input on '{label}' is unknown; treating the switch as leaving this PC"
                );
            }
            match settled(deadline, || self.set_input(&e.monitor, e.input)) {
                Ok(()) => {
                    tracing::info!(monitor = %label, input = %e.input, "monitor input switched");
                    done.sent.push(e);
                }
                Err(err) => errors.push(format!("'{label}' → {}: {err:#}", e.input)),
            }
        }
        if !errors.is_empty() {
            anyhow::bail!(errors.join("; "));
        }
        Ok(())
    }

    /// Select the profile's default audio devices: for each flow the first
    /// one that is present. Returns warnings.
    /// If none is, they are polled until `wait` has passed (one deadline for
    /// both flows; this runs on the service's message-loop thread).
    fn apply_audio(
        &mut self,
        p: &Profile,
        wait: Duration,
        mut temporary: Option<&mut Temporary<D::Snapshot>>,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        let Some(audio) = self.audio.as_mut() else {
            return warnings;
        };
        let deadline = Instant::now() + wait;
        for flow in [AudioFlow::Output, AudioFlow::Input] {
            let choices = p.audio(flow);
            if choices.is_empty() {
                continue;
            }
            // Don't wait for a better one while any is present: if it appears
            // late, `check_audio` selects it.
            let present = loop {
                match audio.list(flow) {
                    Ok(present) if available(&present, choices).next().is_some() => {
                        break Ok(present);
                    }
                    Ok(_) => {}
                    Err(e) => break Err(format!("cannot list audio {flow} devices: {e:#}")),
                }
                if Instant::now() >= deadline {
                    let names: Vec<_> =
                        choices.iter().map(|c| format!("'{}'", c.label())).collect();
                    break Err(match names.as_slice() {
                        [one] => format!("audio {flow} {one} is not connected"),
                        _ => format!("no audio {flow} is connected of {}", names.join(", ")),
                    });
                }
                std::thread::sleep(Duration::from_millis(250));
            };
            let present = match present {
                Ok(present) => present,
                Err(w) => {
                    if let Some(t) = temporary.as_mut() {
                        t.audio.retain(|(f, _)| *f != flow);
                    }
                    warnings.push(w);
                    continue;
                }
            };
            for (choice, r) in available(&present, choices) {
                let label = choice.label();
                if let Resolved::ByName(_) = r {
                    tracing::warn!("audio {flow} '{label}': id changed, matched by name");
                }
                let id = Some(r.id());
                if audio
                    .defaults(flow)
                    .is_ok_and(|now| now.iter().all(|d| d.as_deref() == id))
                {
                    tracing::info!("default audio {flow} is already {label}");
                    break;
                }
                match audio.set_default(flow, r.id()) {
                    Ok(()) => {
                        tracing::info!("default audio {flow}: {label}");
                        break;
                    }
                    Err(e) => {
                        warnings.push(format!("could not select audio {flow} '{label}': {e:#}"))
                    }
                }
            }
        }
        warnings
    }

    fn home(&self, monitor: &str) -> Option<InputSource> {
        let key = monitor.to_ascii_lowercase();
        self.homes.iter().find(|(m, _)| *m == key).map(|(_, i)| *i)
    }
}

/// What a switch has done so far, to undo it.
#[derive(Default)]
struct Progress<'a> {
    /// Inputs before the switch (lower-cased monitor id).
    old: Vec<(String, InputSource)>,
    sent: Vec<&'a MonitorInput>,
    /// How many of `sent` were switched before the layout.
    first: usize,
    layout_changed: bool,
    /// Displays turned on to switch their input.
    woken: Vec<String>,
    handled: Handled,
    /// The caller undoes a failed switch.
    temporary: bool,
}

impl Progress<'_> {
    fn old(&self, monitor: &str) -> Option<InputSource> {
        self.old
            .iter()
            .find(|(m, _)| m.eq_ignore_ascii_case(monitor))
            .map(|(_, i)| *i)
    }
}

fn label(e: &MonitorInput) -> &str {
    if e.name.is_empty() {
        &e.monitor
    } else {
        &e.name
    }
}

fn without(layout: &DisplayLayout, monitors: &HashSet<String>) -> DisplayLayout {
    let mut layout = layout.clone();
    layout
        .monitors
        .retain(|m| !monitors.contains(&m.device_path.to_ascii_lowercase()));
    layout
}

fn homes(config: &Config) -> Vec<(String, InputSource)> {
    config
        .monitors
        .iter()
        .map(|m| (m.monitor.to_ascii_lowercase(), m.home_input))
        .collect()
}

#[cfg(test)]
mod tests;
