//! Device triggers: "when input device X is connected / disconnected,
//! activate profile Y". (Hotkey triggers are registered as global hotkeys
//! by the service and never pass through this engine.)
//!
//! Windows reports every attached device as "arrived" right after raw-input
//! registration (`RIDEV_DEVNOTIFY`). [`RuleEngine`] therefore tracks the set
//! of known devices: an arrival of an already-known device is ignored, so
//! only genuine plug / unplug events fire rules. Rules with `at_startup` are
//! checked once by [`RuleEngine::startup`]. Each rule also has a short
//! cooldown because one physical device often exposes several entries.

use crate::config::{Profile, Rule, RuleEvent};
use crate::input::{DeviceMatch, forget_identity, model, normalize_device_id, physical_id};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const RULE_COOLDOWN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq)]
pub enum RuleAction {
    Activate(String),
    Temporary(Rule, String),
    Restore(RuleEvent, String),
}

impl Rule {
    fn action(&self, device: &str) -> RuleAction {
        if self.temporary() {
            RuleAction::Temporary(self.clone(), device.to_owned())
        } else {
            RuleAction::Activate(self.profile.clone())
        }
    }
}

/// Actions of a plug / unplug event that wait for their profile's `wait_ms`.
#[derive(Debug)]
struct Waiting {
    since: Instant,
    due: Instant,
    rule: usize,
    device: String,
    actions: Vec<RuleAction>,
}

#[derive(Debug, Default)]
pub struct RuleEngine {
    rules: Vec<Rule>,
    known: HashSet<String>,
    pnp: Option<HashSet<String>>,
    /// When each rule last fired, and for which device.
    last_fired: Vec<Option<(Instant, String)>>,
    /// [`Self::startup`] found a device.
    found_at_startup: bool,
    /// Per lower-cased profile name.
    waits: HashMap<String, Duration>,
    waiting: Option<Waiting>,
}

impl RuleEngine {
    /// `connected` = device ids attached right now (seeded before raw input
    /// registration so the initial arrival burst is ignored).
    pub fn new(rules: &[Rule], connected: impl IntoIterator<Item = String>) -> Self {
        let mut engine = Self {
            known: connected
                .into_iter()
                .map(|d| normalize_device_id(&d))
                .collect(),
            ..Default::default()
        };
        engine.set_rules(rules);
        engine
    }

    /// Replace the rules (config reload), keeping the known-device set.
    pub fn set_rules(&mut self, rules: &[Rule]) {
        self.rules = rules.to_vec();
        self.last_fired = vec![None; rules.len()];
        self.waiting = None;
        for id in &self.known {
            self.remember(id);
        }
        #[cfg(windows)]
        {
            self.pnp = None;
            self.devices_changed();
        }
    }

    /// Take over how long the profiles wait. Call after setting the rules.
    pub fn set_waits(&mut self, profiles: &[Profile]) {
        self.waits = profiles
            .iter()
            .filter(|p| p.wait_ms > 0)
            .map(|p| (p.name.to_lowercase(), Duration::from_millis(p.wait_ms)))
            .collect();
    }

    /// Time until [`Self::take_due`] has something, if an event is waiting.
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        self.waiting
            .as_ref()
            .map(|w| w.due.saturating_duration_since(now))
    }

    /// The actions that have waited long enough, and since when.
    pub fn take_due(&mut self, now: Instant) -> Option<(Instant, Vec<RuleAction>)> {
        self.waiting
            .take_if(|w| w.due <= now)
            .map(|w| (w.since, w.actions))
    }

    #[cfg(windows)]
    pub fn devices_changed(&mut self) -> Vec<RuleAction> {
        if !self
            .rules
            .iter()
            .any(|r| r.enabled && r.device.starts_with("pnp:"))
        {
            return Vec::new();
        }
        match crate::input::win32::pnp_ids() {
            Ok(ids) => self.update_pnp(ids, Instant::now()),
            Err(e) => {
                tracing::warn!("Device scan failed: {e}");
                Vec::new()
            }
        }
    }

    fn remember(&self, id: &str) {
        forget_identity(id);
        if self.rules.iter().any(|r| {
            r.enabled
                && matches!(r.device_match, DeviceMatch::Physical(_))
                && r.device.starts_with("pnp:") == id.starts_with("pnp:")
                && model(&r.device) == model(id)
        }) {
            physical_id(id);
        }
    }

    fn update_pnp(&mut self, ids: Vec<String>, now: Instant) -> Vec<RuleAction> {
        let current: HashSet<_> = ids.iter().map(|id| normalize_device_id(id)).collect();
        let mut targets = Vec::new();
        if let Some(previous) = self.pnp.take() {
            for id in previous.difference(&current) {
                targets.extend(self.fire(id, RuleEvent::Disconnected, now));
                forget_identity(id);
            }
            for id in current.difference(&previous) {
                self.remember(id);
                targets.extend(self.fire(id, RuleEvent::Connected, now));
            }
        } else {
            for id in &current {
                self.remember(id);
            }
        }
        self.pnp = Some(current);
        targets
    }

    /// A device arrived. Returns the profiles to activate.
    pub fn on_arrival(&mut self, device: &str, now: Instant) -> Vec<RuleAction> {
        let id = normalize_device_id(device);
        if !self.known.insert(id.clone()) {
            return Vec::new(); // already attached: registration burst
        }
        self.remember(&id);
        self.fire(&id, RuleEvent::Connected, now)
    }

    /// A device was removed. Returns the profiles to activate.
    pub fn on_removal(&mut self, device: &str, now: Instant) -> Vec<RuleAction> {
        let id = normalize_device_id(device);
        if !self.known.remove(&id) {
            return Vec::new();
        }
        let targets = self.fire(&id, RuleEvent::Disconnected, now);
        forget_identity(&id);
        targets
    }

    /// Does any rule want [`RuleEngine::startup`] (`Connected`) or
    /// [`RuleEngine::startup_missing`] (`Disconnected`)?
    pub fn checks_startup(&self, event: RuleEvent) -> bool {
        self.rules
            .iter()
            .any(|r| r.event == event && r.checks_startup())
    }

    /// The rules that also fire for a device that isn't connected some time
    /// after DeskShift started. Call once, after [`Self::startup`]: if that
    /// found a device, it decides. Pass the result to `on_startup`.
    pub fn startup_missing(&mut self, now: Instant) -> Vec<RuleAction> {
        let mut out = Vec::new();
        if self.found_at_startup || self.waiting.is_some() {
            return out;
        }
        for (r, fired) in self.rules.iter().zip(&mut self.last_fired) {
            // One that already fired was unplugged after the start.
            if r.event != RuleEvent::Disconnected || !r.checks_startup() || fired.is_some() {
                continue;
            }
            let own = normalize_device_id(&r.device);
            let present = if own.starts_with("pnp:") {
                // Unknown if the scan failed.
                let Some(pnp) = &self.pnp else { continue };
                pnp
            } else {
                &self.known
            };
            if present
                .iter()
                .any(|id| *id == own || r.device_match.matches(&r.device, id))
            {
                continue;
            }
            *fired = Some((now, own.clone()));
            tracing::info!(rule = %r.describe(), "device not connected at startup");
            out.push(r.action(&own));
        }
        out
    }

    /// The rules that also fire for a device that was already connected when
    /// DeskShift started. Call once; pass the result to `on_startup`.
    pub fn startup(&mut self, now: Instant) -> Vec<RuleAction> {
        let mut out = Vec::new();
        if self.waiting.is_some() {
            return out; // newer than the start
        }
        for (r, fired) in self.rules.iter().zip(&mut self.last_fired) {
            if r.event != RuleEvent::Connected || !r.checks_startup() {
                continue;
            }
            // Several entries can match: prefer the chosen one, as its
            // removal is what restores the previous settings.
            let own = normalize_device_id(&r.device);
            let Some(id) = self
                .known
                .iter()
                .chain(self.pnp.iter().flatten())
                .filter(|id| r.device_match.matches(&r.device, id))
                .min_by_key(|id| (**id != own, *id))
            else {
                continue;
            };
            *fired = Some((now, id.clone()));
            tracing::info!(rule = %r.describe(), "device already connected at startup");
            out.push(r.action(id));
        }
        self.found_at_startup = !out.is_empty();
        out
    }

    fn fire(&mut self, id: &str, event: RuleEvent, now: Instant) -> Vec<RuleAction> {
        // The device came back, or left again: nothing changed after all.
        if let Some(w) = self.waiting.take_if(|w| {
            let r = &self.rules[w.rule];
            r.event != event && (w.device == id || r.device_match.matches(&r.device, id))
        }) {
            tracing::info!(rule = %self.rules[w.rule].describe(), "device changed back while waiting; not switching");
            self.last_fired[w.rule] = None;
        }
        let mut out = Vec::new();
        let mut first = None;
        for (i, r) in self.rules.iter().enumerate() {
            if !r.enabled || r.event != event || !r.device_match.matches(&r.device, id) {
                continue;
            }
            let temporary = r.temporary();
            // Other entries of the same hardware don't fire again. The same
            // entry can only repeat after a genuine reversal, which counts.
            if !temporary
                && self.last_fired[i].as_ref().is_some_and(|(t, d)| {
                    d != id && now.saturating_duration_since(*t) < RULE_COOLDOWN
                })
            {
                continue;
            }
            self.last_fired[i] = Some((now, id.to_owned()));
            tracing::info!(rule = %r.describe(), %event, "rule fired");
            out.push(r.action(id));
            first.get_or_insert(i);
        }
        // Explicit actions get first choice. A successful switch cancels the snapshot.
        if self
            .rules
            .iter()
            .any(|r| r.enabled && r.temporary() && r.event != event)
        {
            out.push(RuleAction::Restore(event, id.to_owned()));
        }
        let Some(rule) = first else { return out };
        let wait = self.waits.get(&self.rules[rule].profile.to_lowercase());
        let Some(&wait) = wait else {
            self.waiting = None; // this event is newer
            return out;
        };
        if self.waiting.as_ref().is_none_or(|w| w.rule != rule) {
            tracing::info!(rule = %self.rules[rule].describe(), ?wait, "waiting before switching");
            self.waiting = Some(Waiting {
                since: now,
                due: now + wait,
                rule,
                device: id.to_owned(),
                actions: out,
            });
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
