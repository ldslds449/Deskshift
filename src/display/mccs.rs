//! MCCS (Monitor Control Command Set) helpers for DDC/CI: input source
//! codes (VCP 0x60) and capabilities-string parsing. Platform independent.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// VCP code for "Input Source".
pub const VCP_INPUT_SOURCE: u8 = 0x60;

/// A monitor input source value (MCCS VCP 0x60).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InputSource(pub u8);

const NAMES: &[(u8, &str)] = &[
    (0x01, "VGA-1"),
    (0x02, "VGA-2"),
    (0x03, "DVI-1"),
    (0x04, "DVI-2"),
    (0x05, "Composite-1"),
    (0x06, "Composite-2"),
    (0x07, "S-Video-1"),
    (0x08, "S-Video-2"),
    (0x09, "Tuner-1"),
    (0x0A, "Tuner-2"),
    (0x0B, "Tuner-3"),
    (0x0C, "Component-1"),
    (0x0D, "Component-2"),
    (0x0E, "Component-3"),
    (0x0F, "DisplayPort-1"),
    (0x10, "DisplayPort-2"),
    (0x11, "HDMI-1"),
    (0x12, "HDMI-2"),
];

impl InputSource {
    /// Standard MCCS name, if the value is a standard one.
    pub fn name(self) -> Option<&'static str> {
        NAMES.iter().find(|(v, _)| *v == self.0).map(|(_, n)| *n)
    }

    /// Display label: the standard name, or the raw hex value for
    /// vendor-specific inputs (e.g. many USB-C inputs use 0x1B).
    pub fn label(self) -> String {
        match self.name() {
            Some(n) => n.to_string(),
            None => format!("Input 0x{:02X}", self.0),
        }
    }

    /// Parse "HDMI1", "hdmi-1", "DP2", "DisplayPort-1", "0x11" or "17".
    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            return u8::from_str_radix(hex, 16).ok().map(Self);
        }
        if let Ok(v) = t.parse::<u8>() {
            return Some(Self(v));
        }
        let norm: String = t
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let norm = norm.replacen("displayport", "dp", 1);
        NAMES.iter().find_map(|(v, n)| {
            let name: String = n
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            let name = name.replacen("displayport", "dp", 1);
            (name == norm).then_some(Self(*v))
        })
    }
}

impl std::fmt::Display for InputSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}

/// Serialized as the standard name ("HDMI-1") when there is one, otherwise
/// as a number; both names and numbers are accepted when reading.
impl Serialize for InputSource {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.name() {
            Some(n) => s.serialize_str(n),
            None => s.serialize_u8(self.0),
        }
    }
}

impl<'de> Deserialize<'de> for InputSource {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Num(u8),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Num(n) => Ok(Self(n)),
            Raw::Text(t) => Self::parse(&t)
                .ok_or_else(|| serde::de::Error::custom(format!("unknown input source '{t}'"))),
        }
    }
}

/// Extract the values listed for VCP `code` in a DDC/CI capabilities
/// string, e.g. `vcp(02 04 60(0F 11 12) 62)` → `[0x0F, 0x11, 0x12]`.
/// Returns `None` if the string has no `vcp(...)` section or the code is
/// not listed; `Some(vec![])` if the code is listed without values.
pub fn vcp_values(caps: &str, code: u8) -> Option<Vec<u8>> {
    let lower = caps.to_ascii_lowercase();
    let start = lower.find("vcp(")? + 4;
    let s = &lower.as_bytes()[start..];
    let mut i = 0;
    let skip_ws = |i: &mut usize| {
        while *i < s.len() && s[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    let read_hex = |i: &mut usize| -> Option<u8> {
        let b = *i;
        while *i < s.len() && s[*i].is_ascii_hexdigit() {
            *i += 1;
        }
        let tok = std::str::from_utf8(&s[b..*i]).ok()?;
        // Tokens are normally two digits; tolerate run-together codes by
        // taking only the first two.
        if tok.len() >= 2 {
            *i = b + 2;
            u8::from_str_radix(&tok[..2], 16).ok()
        } else {
            u8::from_str_radix(tok, 16).ok()
        }
    };
    loop {
        skip_ws(&mut i);
        if i >= s.len() || s[i] == b')' {
            return None;
        }
        if !s[i].is_ascii_hexdigit() {
            i += 1; // tolerate junk
            continue;
        }
        let this = read_hex(&mut i)?;
        skip_ws(&mut i);
        if i < s.len() && s[i] == b'(' {
            i += 1;
            let mut values = Vec::new();
            let mut depth = 1;
            while i < s.len() && depth > 0 {
                match s[i] {
                    b'(' => {
                        depth += 1;
                        i += 1;
                    }
                    b')' => {
                        depth -= 1;
                        i += 1;
                    }
                    c if c.is_ascii_hexdigit() && depth == 1 => {
                        if let Some(v) = read_hex(&mut i) {
                            values.push(v);
                        }
                    }
                    _ => i += 1,
                }
            }
            if this == code {
                return Some(values);
            }
        } else if this == code {
            return Some(Vec::new());
        }
    }
}

#[cfg(test)]
mod tests;
