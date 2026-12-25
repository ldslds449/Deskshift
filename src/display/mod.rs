//! Display configuration management.
//!
//! `layout` contains platform-independent data types; `win32` wraps the
//! CCD (Connecting and Configuring Displays) API: `QueryDisplayConfig`,
//! `SetDisplayConfig` and `DisplayConfigGetDeviceInfo`.

#[cfg(windows)]
pub mod ddc;
pub mod layout;
pub mod mccs;
#[cfg(windows)]
pub mod win32;

use std::time::{Duration, Instant};

pub use layout::{DisplayLayout, LayoutError, MonitorLayout, Rational, SignalTiming};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    PcOnly,
    Duplicate,
    Extend,
    SecondOnly,
}

impl Projection {
    pub const ALL: [Self; 4] = [
        Self::PcOnly,
        Self::Duplicate,
        Self::Extend,
        Self::SecondOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PcOnly => "PC screen only",
            Self::Duplicate => "Duplicate",
            Self::Extend => "Extend",
            Self::SecondOnly => "Second screen only",
        }
    }
}

/// How long monitors may take to answer again after a layout change: turning
/// one display off can make the others lose their signal for a moment.
const SETTLE: Duration = Duration::from_secs(4);

/// Until when to retry DDC/CI after a layout change that just finished.
pub fn settle_deadline() -> Instant {
    Instant::now() + SETTLE
}

/// Run a DDC/CI operation, retrying it until `deadline` (if any).
pub fn settled<R>(
    deadline: Option<Instant>,
    mut f: impl FnMut() -> anyhow::Result<R>,
) -> anyhow::Result<R> {
    loop {
        match f() {
            Err(e) if deadline.is_some_and(|d| Instant::now() < d) => {
                tracing::debug!("monitor not ready yet: {e:#}");
                std::thread::sleep(Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

/// Abstraction over the OS display API so switching logic can be tested
/// with a mock.
pub trait DisplayController {
    type Snapshot;
    fn snapshot(&mut self) -> anyhow::Result<Self::Snapshot>;
    fn restore(&mut self, snapshot: &Self::Snapshot) -> anyhow::Result<()>;
    /// Read the currently active layout.
    fn current_layout(&mut self) -> anyhow::Result<DisplayLayout>;
    /// Apply `layout`. Implementations must validate before applying, verify
    /// afterwards, and roll back to the previous configuration on failure.
    fn apply(&mut self, layout: &DisplayLayout, strict: bool) -> anyhow::Result<()>;
    /// How to turn on the connected display `monitor`; its live mode if it is
    /// on. The position doesn't matter.
    fn mode_of(&mut self, monitor: &str) -> anyhow::Result<MonitorLayout>;
    fn project(&mut self, mode: Projection) -> anyhow::Result<()>;
    /// Read a monitor's current input source (DDC/CI). The monitor must be
    /// active in this PC's layout.
    fn get_input(&mut self, monitor: &str) -> anyhow::Result<mccs::InputSource>;
    /// Select a monitor's input source (DDC/CI).
    fn set_input(&mut self, monitor: &str, input: mccs::InputSource) -> anyhow::Result<()>;
}
