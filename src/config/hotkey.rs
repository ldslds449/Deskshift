//! Global hotkey description: parsing / formatting `"Ctrl+Alt+Shift+1"`
//! and mapping to Win32 virtual-key codes. Platform independent.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Win32 virtual-key code.
    pub vk: u32,
}

/// Win32 `MOD_*` flags.
pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

const NAMED: &[(&str, u32)] = &[
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Pause", 0x13),
];

/// Every key a hotkey can use, in the order to list them.
pub fn keys() -> impl Iterator<Item = (u32, String)> {
    (0x41..=0x5A)
        .chain(0x30..=0x39)
        .chain(0x70..=0x87)
        .chain(NAMED.iter().map(|(_, vk)| *vk))
        .chain(0x60..=0x69)
        .filter_map(|vk| Some((vk, key_name(vk)?)))
}

pub fn key_name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some(char::from_u32(vk)?.to_string()),
        0x60..=0x69 => Some(format!("Numpad{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        _ => NAMED
            .iter()
            .find(|(_, v)| *v == vk)
            .map(|(n, _)| n.to_string()),
    }
}

fn key_vk(name: &str) -> Option<u32> {
    let n = name.trim();
    let lower = n.to_ascii_lowercase();
    if n.len() == 1 {
        let c = n.chars().next()?.to_ascii_uppercase();
        if c.is_ascii_digit() || c.is_ascii_uppercase() {
            return Some(c as u32);
        }
    }
    if let Some(rest) = lower
        .strip_prefix("numpad")
        .or_else(|| lower.strip_prefix("num"))
        && let Ok(d) = rest.parse::<u32>()
        && d <= 9
    {
        return Some(0x60 + d);
    }
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(d) = rest.parse::<u32>()
        && (1..=24).contains(&d)
    {
        return Some(0x70 + d - 1);
    }
    let alias = match lower.as_str() {
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        "pgup" => "pageup",
        "pgdn" | "pgdown" => "pagedown",
        "ins" => "insert",
        "del" => "delete",
        other => other,
    };
    NAMED
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(alias))
        .map(|(_, v)| *v)
}

impl Hotkey {
    /// Parse `"Ctrl+Alt+Shift+1"`, `"ctrl + win + F9"`, ...
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut hk = Hotkey::default();
        let mut key = None;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hk.ctrl = true,
                "alt" => hk.alt = true,
                "shift" => hk.shift = true,
                "win" | "windows" | "super" | "meta" => hk.win = true,
                _ => {
                    if key.is_some() {
                        return Err(format!("'{s}' has more than one key"));
                    }
                    key = Some(key_vk(part).ok_or_else(|| format!("unknown key '{part}'"))?);
                }
            }
        }
        hk.vk = key.ok_or_else(|| format!("'{s}' has no key (e.g. Ctrl+Alt+1)"))?;
        hk.check()?;
        Ok(hk)
    }

    /// Reject combinations that would interfere with normal typing.
    pub fn check(&self) -> Result<(), String> {
        if !(self.ctrl || self.alt || self.win) {
            return Err("a hotkey needs Ctrl, Alt or Win (Shift alone would block typing)".into());
        }
        if key_name(self.vk).is_none() {
            return Err(format!("unsupported key code 0x{:02X}", self.vk));
        }
        Ok(())
    }

    /// Is this likely a shortcut in other apps (Ctrl+S, Alt+F4, ...)? They
    /// stop receiving it, because global hotkeys come first.
    pub fn likely_taken(&self) -> bool {
        const F13: u32 = 0x7C;
        const F24: u32 = 0x87;
        !self.win && !(self.ctrl && self.alt) && !(F13..=F24).contains(&self.vk)
    }

    /// `MOD_*` flags for `RegisterHotKey` (without `MOD_NOREPEAT`).
    pub fn modifiers(&self) -> u32 {
        (if self.alt { MOD_ALT } else { 0 })
            | (if self.ctrl { MOD_CONTROL } else { 0 })
            | (if self.shift { MOD_SHIFT } else { 0 })
            | (if self.win { MOD_WIN } else { 0 })
    }

    /// Build from a modifier state and a key name (as reported by the GUI).
    pub fn from_parts(ctrl: bool, alt: bool, shift: bool, win: bool, key: &str) -> Option<Self> {
        let vk = key_vk(key)?;
        let hk = Hotkey {
            ctrl,
            alt,
            shift,
            win,
            vk,
        };
        hk.check().ok().map(|_| hk)
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&key_name(self.vk).unwrap_or_else(|| format!("0x{:02X}", self.vk)))
    }
}

impl Serialize for Hotkey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Hotkey::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Built-in hotkeys (emergency restore, pause) that profiles can't use.
pub fn reserved() -> [Hotkey; 2] {
    let base = Hotkey {
        ctrl: true,
        alt: true,
        shift: true,
        win: false,
        vk: 0,
    };
    [Hotkey { vk: 0x7B, ..base }, Hotkey { vk: 0x7A, ..base }] // F12, F11
}

#[cfg(test)]
mod tests;
