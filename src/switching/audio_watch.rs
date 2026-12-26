//! Keeps the default audio devices in place after a display or input switch.
//!
//! HDMI / DisplayPort audio devices come and go with their display, often
//! seconds after the switch, and Windows then changes the defaults on its own.

use super::{AudioFlow, DisplayController, Duration, Instant, Switcher};
use crate::audio::{AudioEndpoint, available};

/// How long after a switch audio devices may still come and go.
const WATCH: Duration = Duration::from_secs(8);
/// How often to call [`Switcher::check_audio`] while it is pending.
pub const AUDIO_CHECK_MS: u32 = 1000;
/// Windows may change the defaults a little after the devices changed. Later
/// changes are the user's.
const CHECKS_AFTER_CHANGE: u8 = 2;

/// Endpoint ids for the console, multimedia and communications roles.
type Roles = [Option<String>; 3];

/// The defaults of one flow before a switch.
pub(super) struct Before {
    flow: AudioFlow,
    now: Roles,
    /// What the user had until an earlier switch took the device away.
    lost: Option<Roles>,
    present: Vec<String>,
}

enum Want {
    /// Chosen in the profile: the first of these that is present.
    Devices(Vec<AudioEndpoint>),
    /// Per role, the first of these that is present.
    Roles(Vec<Roles>),
}

struct Item {
    flow: AudioFlow,
    want: Want,
    present: Vec<String>,
    checks_left: u8,
}

pub(super) struct Watch {
    items: Vec<Item>,
    until: Instant,
}

/// A default device that disappeared with its display.
pub(super) struct Displaced {
    flow: AudioFlow,
    wanted: Roles,
    /// What Windows chose instead.
    instead: Roles,
}

impl<D: DisplayController> Switcher<D> {
    /// Remember the defaults before a switch that may affect audio devices.
    pub(super) fn audio_before(&mut self) -> Vec<Before> {
        self.end_audio_watch();
        let mut displaced = std::mem::take(&mut self.displaced);
        let mut out = Vec::new();
        for flow in [AudioFlow::Output, AudioFlow::Input] {
            let Some((now, present)) = self.audio_state(flow) else {
                continue;
            };
            // Unless the user chose something else in the meantime.
            let lost = displaced
                .iter()
                .position(|d| d.flow == flow && d.instead == now)
                .map(|i| displaced.swap_remove(i).wanted);
            out.push(Before {
                flow,
                now,
                lost,
                present,
            });
        }
        out
    }

    fn audio_state(&mut self, flow: AudioFlow) -> Option<(Roles, Vec<String>)> {
        let audio = self.audio.as_mut()?;
        let now = audio.defaults(flow).ok()?;
        let mut present: Vec<_> = audio.list(flow).ok()?.into_iter().map(|d| d.id).collect();
        present.sort();
        Some((now, present))
    }

    /// Watch the defaults for a while. `devices`: the ones the profile selects.
    /// `restored`: the defaults a temporary switch puts back. Flows with
    /// neither keep their device, if that is wanted.
    pub(super) fn watch_audio(
        &mut self,
        before: Vec<Before>,
        devices: impl Fn(AudioFlow) -> Vec<AudioEndpoint>,
        restored: &[(AudioFlow, Roles)],
    ) {
        let mut items = Vec::new();
        for b in before {
            let chosen = devices(b.flow);
            let want = if !chosen.is_empty() {
                Want::Devices(chosen)
            } else if let Some((_, ids)) = restored.iter().find(|(f, _)| *f == b.flow) {
                Want::Roles(vec![ids.clone()])
            } else if self.keep_audio {
                Want::Roles(b.lost.into_iter().chain([b.now]).collect())
            } else {
                continue;
            };
            items.push(Item {
                flow: b.flow,
                want,
                present: b.present,
                checks_left: 0,
            });
        }
        self.audio_watch = (!items.is_empty()).then(|| Watch {
            items,
            until: Instant::now() + WATCH,
        });
    }

    pub fn audio_pending(&self) -> bool {
        self.audio_watch.is_some()
    }

    /// Correct the defaults if audio devices came or went since the switch.
    /// Returns whether to check again.
    pub fn check_audio(&mut self, now: Instant) -> bool {
        let Some(mut watch) = self.audio_watch.take() else {
            return false;
        };
        for item in &mut watch.items {
            let Some((current, present)) = self.audio_state(item.flow) else {
                continue;
            };
            if present != item.present {
                item.present = present;
                item.checks_left = CHECKS_AFTER_CHANGE + 1;
            }
            if item.checks_left == 0 {
                continue;
            }
            item.checks_left -= 1;
            let Some(audio) = self.audio.as_mut() else {
                continue;
            };
            let is_present = |id: &String| item.present.contains(id);
            let mut ids: Roles = match &item.want {
                Want::Devices(choices) => {
                    let list = audio.list(item.flow).unwrap_or_default();
                    let found = available(&list, choices).next();
                    [(); 3].map(|()| found.as_ref().map(|(_, r)| r.id().to_owned()))
                }
                Want::Roles(choices) => [0, 1, 2].map(|r| {
                    choices
                        .iter()
                        .filter_map(|c| c[r].as_ref())
                        .find(|id| is_present(id))
                        .cloned()
                }),
            };
            for (id, current) in ids.iter_mut().zip(&current) {
                if id == current {
                    *id = None;
                }
            }
            if ids.iter().all(Option::is_none) {
                continue;
            }
            match audio.restore_defaults(item.flow, &ids) {
                Ok(()) => tracing::info!(
                    "default audio {} corrected after the devices changed",
                    item.flow
                ),
                Err(e) => {
                    tracing::warn!("could not correct the default audio {}: {e:#}", item.flow)
                }
            }
        }
        let more = now < watch.until;
        self.audio_watch = Some(watch);
        if !more {
            self.end_audio_watch();
        }
        more
    }

    /// Remember devices that are gone, to select them when they return.
    fn end_audio_watch(&mut self) {
        let Some(watch) = self.audio_watch.take() else {
            return;
        };
        for item in watch.items {
            let Want::Roles(choices) = item.want else {
                continue;
            };
            let Some((instead, present)) = self.audio_state(item.flow) else {
                continue;
            };
            let wanted: Roles = [0, 1, 2].map(|r| choices.iter().find_map(|c| c[r].clone()));
            if wanted.iter().flatten().any(|id| !present.contains(id)) {
                self.displaced.push(Displaced {
                    flow: item.flow,
                    wanted,
                    instead,
                });
            }
        }
    }
}
