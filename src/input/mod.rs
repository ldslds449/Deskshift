//! Physical input device detection.
//!
//! The platform-independent event types live here; `win32` implements them
//! with the Raw Input API. Input is only observed, never blocked or altered,
//! and key identities (virtual keys / scan codes) are never read.

mod identity;
#[cfg(windows)]
pub mod win32;
pub use identity::{DeviceMatch, forget_identity, model, physical_id};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Keyboard,
    Mouse,
    Hid,
}

impl std::fmt::Display for DeviceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DeviceKind::Keyboard => "keyboard",
            DeviceKind::Mouse => "mouse",
            DeviceKind::Hid => "hid",
        })
    }
}

/// What kind of activity an input event represents. Deliberately carries no
/// information about *which* key was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    KeyPress,
    MouseButton,
    MouseWheel,
    MouseMove,
}

impl std::fmt::Display for InputKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            InputKind::KeyPress => "key-press",
            InputKind::MouseButton => "mouse-button",
            InputKind::MouseWheel => "mouse-wheel",
            InputKind::MouseMove => "mouse-move",
        })
    }
}

/// Normalise a device interface path for comparison. Windows treats these
/// paths case-insensitively and different APIs return different casing.
pub fn normalize_device_id(id: &str) -> String {
    id.to_ascii_lowercase()
}
