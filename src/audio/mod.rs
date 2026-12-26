//! Default audio devices (output / input) per profile.
//!
//! `win32` lists endpoints with the documented MMDevice API and changes the
//! default with `IPolicyConfig`, an undocumented but long-stable Windows
//! interface (the same one used by the Sound control panel and by tools
//! such as EarTrumpet and SoundSwitch). Only the system default devices
//! are changed; per-app routing is out of scope.

#[cfg(windows)]
pub mod win32;

use serde::{Deserialize, Serialize};

/// Playback (render) or recording (capture).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioFlow {
    Output,
    Input,
}

impl std::fmt::Display for AudioFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            AudioFlow::Output => "output",
            AudioFlow::Input => "input",
        })
    }
}

/// A saved audio device: the endpoint id, plus its name for display and as
/// a fallback when the id changes (e.g. a USB headset on another port).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AudioEndpoint {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// An endpoint that is currently present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub flow: AudioFlow,
    /// Current default device for this flow.
    pub is_default: bool,
}

impl AudioEndpoint {
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

impl AudioDeviceInfo {
    pub fn endpoint(&self) -> AudioEndpoint {
        AudioEndpoint {
            id: self.id.clone(),
            name: self.name.clone(),
        }
    }
}

/// OS abstraction so switching logic can be tested with a mock.
pub trait AudioController {
    fn defaults(&mut self, flow: AudioFlow) -> anyhow::Result<[Option<String>; 3]>;
    fn restore_defaults(
        &mut self,
        flow: AudioFlow,
        ids: &[Option<String>; 3],
    ) -> anyhow::Result<()>;
    /// Active endpoints of `flow`.
    fn list(&mut self, flow: AudioFlow) -> anyhow::Result<Vec<AudioDeviceInfo>>;
    /// Make endpoint `id` the default for every role (console, multimedia,
    /// communications).
    fn set_default(&mut self, flow: AudioFlow, id: &str) -> anyhow::Result<()>;
}

/// How a saved endpoint was found among the present ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    ById(String),
    /// The id is gone but exactly one present device has the same name.
    ByName(String),
}

impl Resolved {
    pub fn id(&self) -> &str {
        match self {
            Resolved::ById(id) | Resolved::ByName(id) => id,
        }
    }
}

/// Find `want` among `present` by id, falling back to a unique exact name.
pub fn resolve(present: &[AudioDeviceInfo], want: &AudioEndpoint) -> Option<Resolved> {
    if let Some(d) = present.iter().find(|d| d.id.eq_ignore_ascii_case(&want.id)) {
        return Some(Resolved::ById(d.id.clone()));
    }
    if want.name.is_empty() {
        return None;
    }
    let mut same = present.iter().filter(|d| d.name == want.name);
    match (same.next(), same.next()) {
        (Some(d), None) => Some(Resolved::ByName(d.id.clone())),
        _ => None,
    }
}

/// The devices of `choices` that are present, in the order of `choices`.
pub fn available<'a>(
    present: &'a [AudioDeviceInfo],
    choices: &'a [AudioEndpoint],
) -> impl Iterator<Item = (&'a AudioEndpoint, Resolved)> {
    choices
        .iter()
        .filter_map(|c| Some((c, resolve(present, c)?)))
}

#[cfg(test)]
mod tests;
