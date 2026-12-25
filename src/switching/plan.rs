//! Which monitor inputs to switch before and after the display layout.

use super::label;
use crate::config::{MonitorInput, Profile};
use crate::display::{DisplayLayout, MonitorLayout};
use anyhow::{Context, Result};
use std::collections::HashSet;

/// What the active profile did to displays it turns off, or that were off.
/// Applying it again must not turn them on or off once more.
#[derive(Clone, Debug, Default)]
pub(crate) struct Handled {
    pub inputs: Vec<MonitorInput>,
    /// Turned on to switch their input and left on (lower-cased ids).
    pub left_on: HashSet<String>,
}

/// DDC/CI only reaches monitors that are on.
#[derive(Default)]
pub(crate) struct InputPlan<'a> {
    /// On now, but the layout turns them off: switched before it.
    pub first: Vec<&'a MonitorInput>,
    /// Switched after the layout.
    pub later: Vec<&'a MonitorInput>,
    /// Off now and in the layout: turned on to switch their input.
    pub wake: Vec<&'a MonitorInput>,
    /// Left on by an earlier `wake`: switched after the layout, and stay on.
    pub stay: Vec<&'a MonitorInput>,
    /// Already switched while they were on.
    done: Vec<&'a MonitorInput>,
}

impl<'a> InputPlan<'a> {
    /// `on`: the displays that are on. `past`: if `p` is applied again.
    pub fn new(p: &'a Profile, on: &HashSet<String>, past: Option<&Handled>) -> Self {
        let mut plan = Self::default();
        for e in &p.inputs {
            let key = e.monitor.to_ascii_lowercase();
            let turns_off = p.turns_off(&e.monitor);
            let handled = past.is_some_and(|h| {
                h.inputs
                    .iter()
                    .any(|d| d.monitor.eq_ignore_ascii_case(&e.monitor) && d.input == e.input)
            });
            let list = if on.contains(&key) {
                if !turns_off {
                    &mut plan.later
                } else if !e.off_again && past.is_some_and(|h| h.left_on.contains(&key)) {
                    &mut plan.stay
                } else {
                    &mut plan.first
                }
            } else if !turns_off && p.changes_display() {
                // The layout turns it on, or it can't be reached.
                &mut plan.later
            } else if handled && (turns_off || e.off_again) {
                &mut plan.done
            } else {
                &mut plan.wake
            };
            list.push(e);
        }
        plan
    }

    /// Everything to switch once the layout is applied.
    pub fn after_layout(&self) -> Vec<&'a MonitorInput> {
        [&self.later[..], &self.stay, &self.wake].concat()
    }

    /// Is `monitor` only on until its input is switched?
    pub fn off_again(&self, monitor: &str) -> bool {
        self.wake
            .iter()
            .any(|e| e.off_again && e.monitor.eq_ignore_ascii_case(monitor))
    }

    /// The displays that stay on although the layout doesn't have them.
    pub fn left_on(&self) -> HashSet<String> {
        let woken = self.wake.iter().filter(|e| !e.off_again);
        self.stay
            .iter()
            .chain(woken)
            .map(|e| e.monitor.to_ascii_lowercase())
            .collect()
    }

    /// `target`, or else `current` if a display has to be turned on, with the
    /// displays to turn on or leave on. `mode`: how to turn on a display.
    pub fn layout(
        &self,
        target: Option<DisplayLayout>,
        current: &DisplayLayout,
        mut mode: impl FnMut(&str) -> Result<MonitorLayout>,
    ) -> Result<Option<DisplayLayout>> {
        let base = target.or_else(|| (!self.wake.is_empty()).then(|| current.clone()));
        let Some(mut layout) = base else {
            return Ok(None);
        };
        for e in self.stay.iter().chain(&self.wake) {
            let m = mode(&e.monitor).with_context(|| {
                format!(
                    "'{}' is off and can't be turned on to switch its input",
                    label(e)
                )
            })?;
            layout.append(m);
        }
        Ok(Some(layout))
    }

    /// The layout that turns displays off again, if any of them is still on:
    /// monitors can disconnect when their input changes.
    pub fn turn_off_again(&self, mut now: DisplayLayout) -> Option<DisplayLayout> {
        let before = now.monitors.len();
        now.monitors.retain(|m| !self.off_again(&m.device_path));
        if now.monitors.len() == before {
            return None;
        }
        now.sync_mirrors();
        if !now.monitors.is_empty() && now.primary().is_none() {
            now.set_primary(0);
        }
        Some(now)
    }

    pub fn handled(&self) -> Handled {
        let inputs = [&self.first[..], &self.wake, &self.stay, &self.done].concat();
        Handled {
            inputs: inputs.into_iter().cloned().collect(),
            left_on: self.left_on(),
        }
    }
}
