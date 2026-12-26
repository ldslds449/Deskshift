use super::{
    AudioFlow, Decision, DisplayController, Handled, InputSource, Instant, SwitchOutcome, Switcher,
};
use crate::{
    config::{Profile, Rule},
    display::{DisplayLayout, settle_deadline, settled},
    rules::RuleAction,
};
use std::time::Duration;

pub(super) struct Temporary<S> {
    pub rule: Rule,
    device: String,
    previous: Option<String>,
    display: Option<S>,
    /// A profile that leaves displays alone, and the layout before.
    kept: Option<(Profile, DisplayLayout)>,
    pub inputs: Vec<(String, InputSource)>,
    /// Displays turned on to switch their input.
    pub woken: Vec<String>,
    /// What the previous profile did.
    handled: Handled,
    pub audio: Vec<(AudioFlow, [Option<String>; 3])>,
}

impl<D: DisplayController> Switcher<D> {
    /// Handle all actions of one plug / unplug event. The first that
    /// switches (or has to wait) wins.
    pub fn on_rules(&mut self, actions: &[RuleAction], now: Instant) -> Vec<SwitchOutcome> {
        let mut out = Vec::new();
        for action in actions {
            let before = self.deferred.clone();
            let outcome = self.on_rule(action, now);
            let waiting = self.deferred.is_some() && self.deferred != before;
            if waiting && !out.is_empty() {
                // An earlier action of this event was already tried.
                self.deferred = None;
            }
            let done = waiting || matches!(outcome, Some(SwitchOutcome::Switched { .. }));
            out.extend(outcome);
            if done {
                break;
            }
        }
        out
    }

    /// Handle an event of the time `since` whose profile waits first. Any
    /// switch in between is newer and wins.
    pub fn on_waited(
        &mut self,
        since: Instant,
        actions: &[RuleAction],
        now: Instant,
    ) -> Vec<SwitchOutcome> {
        if self.engine.last_switch_end.is_some_and(|t| t > since) {
            tracing::info!("switched meanwhile; the waiting trigger is dropped");
            return Vec::new();
        }
        self.on_rules(actions, now)
    }

    /// A newer plug / unplug event is waiting for its profile's delay.
    pub fn drop_deferred(&mut self) {
        self.deferred = None;
    }

    /// Handle the rules whose device was already connected at startup.
    ///
    /// Several can match at once, unlike for a real event. Only the profile
    /// highest in the list counts, even if it is already active: otherwise
    /// each start would move on to another one. Anything that happened since
    /// the start is newer and wins.
    pub fn on_startup(&mut self, actions: &[RuleAction], now: Instant) -> Option<SwitchOutcome> {
        if self.engine.last_switch_end.is_some() || self.deferred.is_some() {
            return None;
        }
        let (idx, action) = actions
            .iter()
            .filter_map(|a| {
                let name = match a {
                    RuleAction::Activate(name) => name,
                    RuleAction::Temporary(rule, _) => &rule.profile,
                    RuleAction::Restore(..) => return None,
                };
                let idx = self
                    .names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(name))?;
                Some((idx, a))
            })
            .min_by_key(|(idx, _)| *idx)?;
        if self.engine.active() == Some(idx) {
            // The settings before this profile are unknown, so there is
            // nothing to remember for a restore. It most likely turned its
            // displays off itself: don't turn them on at every start.
            let p = &self.profiles[idx];
            self.handled.inputs = p
                .inputs
                .iter()
                .filter(|e| p.turns_off(&e.monitor))
                .cloned()
                .collect();
            return self.on_rule(&RuleAction::Activate(self.names[idx].clone()), now);
        }
        self.on_rule(action, now)
    }

    /// Time until a blocked plug / unplug action can run, if one is waiting.
    pub fn deferred_in(&self, now: Instant) -> Option<Duration> {
        self.deferred.as_ref().map(|_| self.engine.blocked_for(now))
    }

    /// Perform the waiting action. It keeps waiting if still blocked.
    pub fn run_deferred(&mut self, now: Instant) -> Option<SwitchOutcome> {
        let action = self.deferred.take()?;
        self.on_rule(&action, now)
    }

    /// Only the cooldown and the hold after resume pass on their own. Pause
    /// and the settings window deliberately drop events.
    fn can_defer(&self, now: Instant) -> bool {
        !self.engine.is_paused()
            && !self.engine.external_hold
            && !self.engine.blocked_for(now).is_zero()
    }

    /// Remember a blocked switch to profile `idx`, replacing an older one.
    /// If that profile is already active there is nothing left to do.
    fn defer_switch(&mut self, idx: usize, action: &RuleAction, now: Instant) {
        if self.can_defer(now) {
            self.deferred = (self.engine.active() != Some(idx)).then(|| action.clone());
            if self.deferred.is_some() {
                tracing::info!("trigger waits until switching is possible again");
            }
        }
    }

    pub fn on_rule(&mut self, action: &RuleAction, now: Instant) -> Option<SwitchOutcome> {
        match action {
            RuleAction::Activate(name) => {
                let out = self.on_trigger(name, now);
                if out.is_none()
                    && let Some(idx) = self.names.iter().position(|n| n.eq_ignore_ascii_case(name))
                {
                    self.defer_switch(idx, action, now);
                }
                out
            }
            RuleAction::Temporary(rule, device) => {
                if let Some(t) = self.temporary.as_mut().filter(|t| t.rule == *rule) {
                    // The device came back before its restore could run.
                    if matches!(self.deferred, Some(RuleAction::Restore(..))) {
                        self.deferred = None;
                        t.device.clone_from(device);
                    }
                    return None;
                }
                let idx = self
                    .names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(&rule.profile))?;
                if !matches!(self.engine.on_trigger(idx, now, true), Decision::Switch(_)) {
                    self.defer_switch(idx, action, now);
                    return None;
                }
                match self.capture(idx, rule, device) {
                    Ok(t) => Some(self.execute_with(idx, Some(t))),
                    Err(e) => {
                        self.engine.finish_switch(false, Instant::now());
                        Some(SwitchOutcome::Failed {
                            to: rule.profile.clone(),
                            error: format!("Could not remember previous settings: {e:#}"),
                        })
                    }
                }
            }
            RuleAction::Restore(event, device) => {
                // The device left again before its own switch could run.
                if matches!(&self.deferred, Some(RuleAction::Temporary(r, d))
                    if r.event != *event && d == device)
                {
                    self.deferred = None;
                }
                let pending = self.temporary.as_ref()?;
                if pending.rule.event == *event
                    || (pending.device != *device
                        && !(*event == crate::config::RuleEvent::Connected
                            && pending
                                .rule
                                .device_match
                                .matches(&pending.rule.device, device)))
                {
                    return None;
                }
                if self.engine.is_held(now) && self.can_defer(now) {
                    // An explicit switch that is already waiting wins.
                    self.deferred.get_or_insert_with(|| action.clone());
                    return None;
                }
                let mut t = self.temporary.take()?;
                self.deferred = None;
                // A quick reversal must work even inside the normal switch cooldown.
                if self.engine.is_paused() || self.engine.is_held(now) {
                    return None;
                }
                let from = self.active_name().map(str::to_owned);
                let previous = self
                    .names
                    .iter()
                    .position(|n| Some(n) == t.previous.as_ref());
                let affects_audio = t.display.is_some() || !t.inputs.is_empty();
                let before = if affects_audio {
                    self.audio_before()
                } else {
                    Vec::new()
                };
                let audio = t.audio.clone();
                let handled = std::mem::take(&mut t.handled);
                let warnings = self.restore_settings(t);
                if affects_audio {
                    self.watch_audio(before, |_| Vec::new(), &audio);
                }
                self.engine
                    .set_active(previous.filter(|_| warnings.is_empty()));
                self.handled = if warnings.is_empty() {
                    handled
                } else {
                    Handled::default()
                };
                self.remember_projection();
                self.engine.last_active_input = None;
                self.engine.last_switch_end = None;
                let to = "previous settings".to_owned();
                Some(if warnings.is_empty() {
                    SwitchOutcome::Switched { from, to, warnings }
                } else {
                    SwitchOutcome::Failed {
                        to,
                        error: warnings.join("; "),
                    }
                })
            }
        }
    }

    fn capture(
        &mut self,
        idx: usize,
        rule: &Rule,
        device: &str,
    ) -> anyhow::Result<Temporary<D::Snapshot>> {
        let p = self.profiles[idx].clone();
        let turns_on = !p.inputs.is_empty() && self.turns_on(&p)?;
        let mut t = Temporary {
            rule: rule.clone(),
            device: device.into(),
            previous: self.active_name().map(str::to_owned),
            display: (p.changes_display() || turns_on)
                .then(|| self.display.snapshot())
                .transpose()?,
            kept: (p.display.is_some() && (p.keep_new || !p.keep_displays.is_empty()))
                .then(|| anyhow::Ok((p.clone(), self.display.current_layout()?)))
                .transpose()?,
            inputs: Vec::new(),
            woken: Vec::new(),
            handled: self.handled.clone(),
            audio: Vec::new(),
        };
        if let Some(audio) = &mut self.audio {
            for flow in [AudioFlow::Output, AudioFlow::Input] {
                if !p.audio(flow).is_empty() {
                    let ids = audio.defaults(flow)?;
                    anyhow::ensure!(
                        ids.iter().any(Option::is_some),
                        "No previous audio {flow} device"
                    );
                    t.audio.push((flow, ids));
                }
            }
        }
        Ok(t)
    }

    fn restore_inputs(
        &mut self,
        inputs: &[&(String, InputSource)],
        deadline: Option<Instant>,
        errors: &mut Vec<String>,
    ) {
        for (monitor, input) in inputs {
            if let Err(e) = settled(deadline, || self.set_input(monitor, *input)) {
                errors.push(format!(
                    "Restore input {input} using the monitor buttons: {e:#}"
                ));
            }
        }
    }

    /// Displays that were off before and are off again now: restoring the
    /// layout doesn't turn them on, but their input has to be restored.
    fn wake_again(&mut self, t: &Temporary<D::Snapshot>) -> anyhow::Result<()> {
        let switched = |m: &&String| t.inputs.iter().any(|(i, _)| i.eq_ignore_ascii_case(m));
        if !t.woken.iter().any(|m| switched(&m)) {
            return Ok(());
        }
        let mut layout = self.display.current_layout()?;
        let on = layout.monitors.len();
        for m in t.woken.iter().filter(switched) {
            if layout.find(m).is_none() {
                layout.append(self.display.mode_of(m)?);
            }
        }
        if layout.monitors.len() > on {
            self.display.apply(&layout, false)?;
        }
        Ok(())
    }

    pub(super) fn restore_settings(&mut self, t: Temporary<D::Snapshot>) -> Vec<String> {
        let mut errors = Vec::new();
        let affects_audio = t.display.is_some() || !t.inputs.is_empty();
        let mut deadline = None;
        if let Err(e) = self.wake_again(&t) {
            errors.push(format!(
                "Could not turn on a display to restore its input: {e:#}"
            ));
        } else if !t.woken.is_empty() {
            deadline = Some(settle_deadline());
        }
        // Monitors that are off now only answer once the displays are restored.
        let on = self.display.current_layout().ok().map(|l| l.monitor_set());
        let (first, later): (Vec<_>, Vec<_>) = t.inputs.iter().rev().partition(|(m, _)| {
            t.display.is_none()
                || on
                    .as_ref()
                    .is_none_or(|on| on.contains(&m.to_ascii_lowercase()))
        });
        self.restore_inputs(&first, deadline, &mut errors);
        // The snapshot would undo a kept display being turned on or off, or
        // fail if it is gone.
        let around = t.kept.and_then(|(p, before)| {
            let now = self.display.current_layout().ok()?;
            let keep = |m: &str| p.keeps(m);
            let (was, is) = (before.monitor_set(), now.monitor_set());
            was.symmetric_difference(&is)
                .any(|m| keep(m))
                .then(|| before.restored_around_kept(&now, keep))
        });
        if let Some(snap) = t.display
            && let Err(e) = match &around {
                Some(layout) => self.display.apply(layout, false),
                None => self.display.restore(&snap),
            }
        {
            errors.push(format!("Could not restore displays: {e:#}"));
        }
        self.restore_inputs(&later, Some(settle_deadline()), &mut errors);
        if let Some(audio) = &mut self.audio {
            for (flow, ids) in t.audio {
                let Err(e) = audio.restore_defaults(flow, &ids) else {
                    continue;
                };
                if affects_audio {
                    // Its display was only just turned on again: see check_audio.
                    tracing::warn!("audio {flow} not restored yet: {e:#}");
                } else {
                    errors.push(format!("Could not restore audio {flow}: {e:#}"));
                }
            }
        }
        errors
    }
}
