//! Device → workstation profile resolution.

use crate::config::{Activity, Config, Profile};
use crate::display::DisplayLayout;
use crate::input::{DeviceMatch, normalize_device_id};
use std::collections::HashMap;

/// Maps persistent device ids to profile indices (and what input counts).
#[derive(Debug, Default, Clone)]
pub struct ProfileResolver {
    by_device: HashMap<String, (usize, Activity)>,
    flexible: Vec<(DeviceMatch, String, usize, Activity)>,
}

impl ProfileResolver {
    /// From the enabled "keyboard / mouse used" triggers.
    pub fn new(config: &Config) -> Self {
        let mut by_device = HashMap::new();
        let mut flexible = Vec::new();
        for (i, p) in config.profiles.iter().enumerate() {
            for r in config.used_triggers(&p.name) {
                if !r.device_match.is_exact() {
                    flexible.push((r.device_match.clone(), r.device.clone(), i, r.activity()));
                    continue;
                }
                // Config validation guarantees uniqueness; first wins otherwise.
                by_device
                    .entry(normalize_device_id(&r.device))
                    .or_insert((i, r.activity()));
            }
        }
        flexible.sort_by(|a, b| a.0.cmp(&b.0));
        Self {
            by_device,
            flexible,
        }
    }

    /// Returns `None` for unassigned devices.
    pub fn resolve(&self, device_id: &str) -> Option<usize> {
        self.lookup(device_id).map(|(i, _)| i)
    }

    /// Profile index and the input kinds that count for this device.
    pub fn lookup(&self, device_id: &str) -> Option<(usize, Activity)> {
        self.by_device
            .get(&normalize_device_id(device_id))
            .copied()
            .or_else(|| {
                self.flexible
                    .iter()
                    .find(|(mode, saved, ..)| mode.matches(saved, device_id))
                    .map(|(_, _, i, activity)| (*i, *activity))
            })
    }
}

/// Find the profile whose saved monitor set equals the currently active one.
pub fn detect_active(profiles: &[Profile], current: &DisplayLayout) -> Option<usize> {
    let matches: Vec<_> = profiles
        .iter()
        .enumerate()
        .filter(|(_, p)| p.matches_layout(current))
        // A profile that sets every active display describes the layout
        // better than one that leaves some of them alone.
        // Profiles may also only differ in resolution or refresh rate.
        .map(|(i, p)| {
            let kept = current
                .monitors
                .iter()
                .filter(|m| p.keeps(&m.device_path))
                .count();
            ((kept, !p.same_modes(current)), i)
        })
        .collect();
    let best = matches.iter().min()?;
    // Ambiguous if two profiles share the same monitor set and modes.
    (matches.iter().filter(|m| m.0 == best.0).count() == 1).then_some(best.1)
}

#[cfg(test)]
mod tests;
