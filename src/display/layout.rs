//! Platform-independent description of a saved display layout.
//!
//! Monitors are keyed by their stable `monitorDevicePath` (as reported by
//! `DisplayConfigGetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME)`),
//! never by adapter LUIDs, which change across reboots.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// `DISPLAYCONFIG_SCALING_PREFERRED`
const SCALING_PREFERRED: i32 = 128;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rational {
    pub num: u32,
    pub den: u32,
}

impl Rational {
    pub fn as_f64(&self) -> f64 {
        if self.den == 0 {
            0.0
        } else {
            self.num as f64 / self.den as f64
        }
    }
}

/// Exact video signal timing captured from the target mode. Restoring it
/// reproduces the precise refresh rate (e.g. 143.98 Hz vs 144 Hz).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SignalTiming {
    pub pixel_rate: u64,
    pub hsync: Rational,
    pub vsync: Rational,
    pub active_width: u32,
    pub active_height: u32,
    pub total_width: u32,
    pub total_height: u32,
    pub video_standard: u32,
    pub scanline_ordering: i32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MonitorLayout {
    /// Human-readable monitor name (EDID friendly name). Informational only.
    pub name: String,
    /// Stable monitor identifier (`\\?\DISPLAY#...`). Used for matching.
    pub device_path: String,
    /// Adapter device path. Informational / tie-breaker only.
    #[serde(default)]
    pub adapter_path: String,
    /// Source (GDI view) id on the adapter that drove this monitor.
    pub source_id: u32,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    /// Orientation in degrees: 0, 90, 180 or 270.
    pub rotation: u32,
    pub refresh: Rational,
    /// Raw `DISPLAYCONFIG_SCALING` value.
    pub scaling: i32,
    /// Raw `DISPLAYCONFIG_SCANLINE_ORDERING` value.
    pub scanline_ordering: i32,
    /// Raw `DISPLAYCONFIG_PIXELFORMAT` value.
    pub pixel_format: i32,
    /// Size of text and apps in percent. `None`: leave it to Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u32>,
    /// Shows the same picture as the monitor with this device path, which
    /// then sets the resolution and position. See [`DisplayLayout::sync_mirrors`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirrors: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SignalTiming>,
}

impl MonitorLayout {
    /// Windows defines the primary display as the one positioned at (0, 0).
    /// Of mirrored ones only the one that is mirrored counts.
    pub fn is_primary(&self) -> bool {
        self.x == 0 && self.y == 0 && self.mirrors.is_none()
    }

    /// Same resolution and (nearly) the same refresh rate.
    pub fn same_mode(&self, other: &Self) -> bool {
        (self.width, self.height) == (other.width, other.height)
            && (self.refresh.as_f64() - other.refresh.as_f64()).abs() <= 0.5
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DisplayLayout {
    #[serde(default)]
    pub monitors: Vec<MonitorLayout>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LayoutError {
    Empty,
    NoPrimary,
    DuplicateMonitor(String),
    InvalidMode(String),
    InvalidRotation(String, u32),
    InvalidMirror(String),
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayoutError::Empty => write!(f, "layout has no monitors (would disable all displays)"),
            LayoutError::NoPrimary => write!(
                f,
                "no monitor is positioned at (0,0); a primary display is required"
            ),
            LayoutError::DuplicateMonitor(m) => write!(f, "monitor listed twice: {m}"),
            LayoutError::InvalidMirror(m) => {
                write!(f, "monitor {m} mirrors a monitor that isn't on")
            }
            LayoutError::InvalidMode(m) => write!(f, "monitor {m} has a zero width/height"),
            LayoutError::InvalidRotation(m, r) => write!(f, "monitor {m} has invalid rotation {r}"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl DisplayLayout {
    /// Static sanity checks performed before anything is sent to Windows.
    pub fn validate(&self) -> Result<(), LayoutError> {
        if self.monitors.is_empty() {
            return Err(LayoutError::Empty);
        }
        let mut seen = HashSet::new();
        for m in &self.monitors {
            if !seen.insert(m.device_path.to_ascii_lowercase()) {
                return Err(LayoutError::DuplicateMonitor(m.name.clone()));
            }
            if m.width == 0 || m.height == 0 {
                return Err(LayoutError::InvalidMode(m.name.clone()));
            }
            if ![0, 90, 180, 270].contains(&m.rotation) {
                return Err(LayoutError::InvalidRotation(m.name.clone(), m.rotation));
            }
        }
        if let Some(m) = self.monitors.iter().find(|m| {
            m.mirrors
                .as_ref()
                .is_some_and(|s| self.find(s).is_none_or(|s| s.mirrors.is_some()))
        }) {
            return Err(LayoutError::InvalidMirror(m.name.clone()));
        }
        if !self.monitors.iter().any(MonitorLayout::is_primary) {
            return Err(LayoutError::NoPrimary);
        }
        Ok(())
    }

    /// Would applying this layout leave `current` as it is? What the layout
    /// leaves to Windows doesn't count.
    pub fn is_applied(&self, current: &Self) -> bool {
        self.monitor_set() == current.monitor_set()
            && self.same_mirroring(current)
            && self.monitors.iter().all(|m| {
                current.find(&m.device_path).is_some_and(|c| {
                    (m.x, m.y, m.width, m.height, m.rotation)
                        == (c.x, c.y, c.width, c.height, c.rotation)
                        && (m.refresh.as_f64() - c.refresh.as_f64()).abs() < 0.03
                        && (m.scaling == c.scaling || m.scaling == SCALING_PREFERRED)
                        && (m.scale.is_none() || m.scale == c.scale)
                })
            })
    }

    /// Lower-cased set of monitor device paths in this layout.
    pub fn monitor_set(&self) -> HashSet<String> {
        self.monitors
            .iter()
            .map(|m| m.device_path.to_ascii_lowercase())
            .collect()
    }

    pub fn primary(&self) -> Option<&MonitorLayout> {
        self.monitors.iter().find(|m| m.is_primary())
    }

    pub fn same_primary(&self, other: &Self) -> bool {
        self.primary().zip(other.primary()).is_some_and(|(a, b)| {
            other.same_picture(&a.device_path, &b.device_path)
                && other.monitors.iter().filter(|m| m.is_primary()).count() == 1
        })
    }
}

/// Displays a profile leaves as they are, and how to fit the others around
/// them. All paths are compared ignoring case.
impl DisplayLayout {
    pub(crate) fn find(&self, path: &str) -> Option<&MonitorLayout> {
        self.monitors
            .iter()
            .find(|m| m.device_path.eq_ignore_ascii_case(path))
    }

    /// Do the monitors `a` and `b` show the same picture?
    fn same_picture(&self, a: &str, b: &str) -> bool {
        let screen = |path: &str| {
            let m = self.find(path)?;
            Some(
                m.mirrors
                    .as_ref()
                    .unwrap_or(&m.device_path)
                    .to_ascii_lowercase(),
            )
        };
        a.eq_ignore_ascii_case(b) || screen(a).is_some_and(|s| Some(s) == screen(b))
    }

    /// Does another monitor show the same picture as `path`?
    pub fn is_mirrored(&self, path: &str) -> bool {
        self.monitors.iter().any(|m| {
            !m.device_path.eq_ignore_ascii_case(path) && self.same_picture(path, &m.device_path)
        })
    }

    /// Do the monitors that are in both layouts mirror each other in the same
    /// way? It doesn't matter which of them is called the mirrored one.
    pub fn same_mirroring(&self, other: &Self) -> bool {
        let both: Vec<&str> = self
            .monitors
            .iter()
            .map(|m| m.device_path.as_str())
            .filter(|m| other.find(m).is_some())
            .collect();
        both.iter().enumerate().all(|(i, a)| {
            both[..i]
                .iter()
                .all(|b| self.same_picture(a, b) == other.same_picture(a, b))
        })
    }

    /// The number of monitors with a picture of their own. After
    /// [`Self::sync_mirrors`] they come first.
    pub fn screens(&self) -> usize {
        self.monitors.iter().filter(|m| m.mirrors.is_none()).count()
    }

    /// After a change: move mirroring monitors to the end and give them the
    /// resolution and position of the one they mirror. If that is gone, the
    /// first takes its place.
    pub fn sync_mirrors(&mut self) {
        // Twice: the first time resolves those that mirror each other.
        for i in (0..self.monitors.len()).chain(0..self.monitors.len()) {
            // It may mirror another one by now.
            let own = self.monitors[i].device_path.clone();
            let mut source = self.monitors[i].mirrors.clone();
            for _ in 0..self.monitors.len() {
                let Some(next) = source.as_ref().and_then(|s| self.find(s)?.mirrors.clone()) else {
                    break;
                };
                source = Some(next).filter(|s| !s.eq_ignore_ascii_case(&own));
            }
            source = source.filter(|s| !s.eq_ignore_ascii_case(&own));
            if let Some(gone) = source.clone().filter(|s| self.find(s).is_none()) {
                for m in &mut self.monitors {
                    if m.mirrors
                        .as_ref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&gone))
                    {
                        m.mirrors = Some(own.clone());
                    }
                }
                source = None;
            }
            self.monitors[i].mirrors = source;
        }
        self.monitors.sort_by_key(|m| m.mirrors.is_some());
        for i in self.screens()..self.monitors.len() {
            let Some(s) = self.monitors[i]
                .mirrors
                .as_ref()
                .and_then(|s| self.find(s))
                .cloned()
            else {
                continue;
            };
            let m = &mut self.monitors[i];
            if (m.width, m.height) != (s.width, s.height) {
                // The signal belongs to the old resolution.
                m.timing = None;
            }
            (m.x, m.y, m.width, m.height, m.rotation, m.scale) =
                (s.x, s.y, s.width, s.height, s.rotation, s.scale);
        }
    }

    /// Make the monitor at `index` the primary display.
    pub fn set_primary(&mut self, index: usize) {
        let (x, y) = (self.monitors[index].x, self.monitors[index].y);
        shift(&mut self.monitors, (-x, -y));
    }

    /// Add `m`, unless it is there already, to the right of all others.
    pub(crate) fn append(&mut self, mut m: MonitorLayout) {
        if self.find(&m.device_path).is_some() {
            return;
        }
        if let Some(last) = self.monitors.iter().max_by_key(|l| l.x + l.width as i32) {
            (m.x, m.y) = (last.x + last.width as i32, last.y);
        }
        m.mirrors = None;
        self.monitors.push(m);
        self.sync_mirrors();
    }

    /// The layout to apply for a profile that sets the displays of `self`
    /// and leaves those for which `keep` is true alone: on, off, mode,
    /// position and being the primary display stay as in `current`.
    pub fn around_kept(&self, current: &Self, keep: impl Fn(&str) -> bool) -> Self {
        self.merge(current, keep, false)
    }

    /// Like [`Self::around_kept`], but `self` is an earlier state to go back
    /// to, so its primary display wins.
    pub fn restored_around_kept(&self, current: &Self, keep: impl Fn(&str) -> bool) -> Self {
        self.merge(current, keep, true)
    }

    fn merge(&self, current: &Self, keep: impl Fn(&str) -> bool, restoring: bool) -> Self {
        // Mirroring ones follow at the end.
        let split = |layout: &Self, wanted: bool| {
            let mut part = layout.clone();
            part.monitors.retain(|m| keep(&m.device_path) == wanted);
            part.sync_mirrors();
            let mirrors = part.monitors.split_off(part.screens());
            (part.monitors, mirrors)
        };
        let (mut kept, mut mirrors) = split(current, true);
        let (mut others, more) = split(self, false);
        mirrors.extend(more);
        // A display that mirrored one of the others shares its position.
        for i in 1..kept.len() {
            if kept[..i].iter().any(|k| overlap(k, &kept[i])) {
                kept[i].x = kept.iter().map(|k| k.x + k.width as i32).max().unwrap_or(0);
            }
        }
        // Work in current coordinates: line both layouts up on a display
        // that is in both.
        let anchor = self
            .monitors
            .iter()
            .filter_map(|m| Some((m, current.find(&m.device_path)?)))
            .min_by_key(|(m, _)| (!keep(&m.device_path), !m.is_primary()));
        if let Some((saved, now)) = anchor {
            shift(&mut others, (now.x - saved.x, now.y - saved.y));
        }
        if !kept.is_empty()
            && !others.is_empty()
            && !fits(&others, &kept, (0, 0))
            && let Some(by) = nearest_fit(&others, &kept)
        {
            shift(&mut others, by);
        }
        let current_primary = kept
            .iter()
            .find(|k| {
                current
                    .find(&k.device_path)
                    .is_some_and(MonitorLayout::is_primary)
            })
            .map(|k| k.device_path.clone());
        let saved_primary = self.primary().map(|m| m.device_path.clone());
        let wanted = if restoring {
            [saved_primary, current_primary]
        } else {
            [current_primary, saved_primary]
        };
        // Kept displays first, so that they also keep their display source.
        kept.append(&mut others);
        kept.append(&mut mirrors);
        let mut layout = Self { monitors: kept };
        layout.sync_mirrors();
        let primary = wanted.iter().flatten().find_map(|path| {
            layout
                .monitors
                .iter()
                .position(|m| m.device_path.eq_ignore_ascii_case(path))
        });
        if !layout.monitors.is_empty() {
            layout.set_primary(primary.unwrap_or(0));
        }
        layout
    }
}

fn shift(monitors: &mut [MonitorLayout], (x, y): (i32, i32)) {
    for m in monitors {
        m.x += x;
        m.y += y;
    }
}

/// Lengths shared by two displays along x and y; negative if apart.
fn shared(a: &MonitorLayout, b: &MonitorLayout) -> (i32, i32) {
    let len = |a: i32, aw: u32, b: i32, bw: u32| (a + aw as i32).min(b + bw as i32) - a.max(b);
    (
        len(a.x, a.width, b.x, b.width),
        len(a.y, a.height, b.y, b.height),
    )
}

fn overlap(a: &MonitorLayout, b: &MonitorLayout) -> bool {
    let (x, y) = shared(a, b);
    x > 0 && y > 0
}

/// Would `group`, moved by `by`, touch `kept` without covering any of it?
fn fits(group: &[MonitorLayout], kept: &[MonitorLayout], by: (i32, i32)) -> bool {
    let mut group = group.to_vec();
    shift(&mut group, by);
    let mut touches = false;
    for (g, k) in group.iter().flat_map(|g| kept.iter().map(move |k| (g, k))) {
        let (x, y) = shared(g, k);
        if x > 0 && y > 0 {
            return false;
        }
        touches |= (x == 0 && y > 0) || (y == 0 && x > 0);
    }
    touches
}

/// The smallest move that puts `group` next to `kept`.
fn nearest_fit(group: &[MonitorLayout], kept: &[MonitorLayout]) -> Option<(i32, i32)> {
    let mut moves = Vec::new();
    for (g, k) in group.iter().flat_map(|g| kept.iter().map(move |k| (g, k))) {
        let xs = [k.x - g.width as i32 - g.x, k.x + k.width as i32 - g.x];
        let ys = [k.y - g.height as i32 - g.y, k.y + k.height as i32 - g.y];
        moves.extend(xs.into_iter().flat_map(|x| [(x, 0), (x, k.y - g.y)]));
        moves.extend(ys.into_iter().flat_map(|y| [(0, y), (k.x - g.x, y)]));
    }
    moves
        .into_iter()
        .filter(|&by| fits(group, kept, by))
        // Screens are wide: without a weight, new ones would be stacked.
        .min_by_key(|(x, y)| x.abs() + 2 * y.abs())
}

#[cfg(test)]
#[path = "../../tests/common/monitor.rs"]
mod monitor;
#[cfg(test)]
pub(crate) use monitor::test_monitor;

#[cfg(test)]
mod tests;
