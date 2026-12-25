//! DDC/CI monitor control via `dxva2.dll` (Monitor Configuration API):
//! read / select the input source (MCCS VCP 0x60).
//!
//! Only monitors that are active in this PC's desktop can be addressed:
//! the API needs an `HMONITOR`. HMONITORs are mapped to our stable
//! `monitorDevicePath` through their GDI device name (`\\.\DISPLAYn`).
//! Physical-monitor handles are enumerated fresh for every operation and
//! never kept across a display configuration change.

use super::mccs::{InputSource, VCP_INPUT_SOURCE, vcp_values};
use super::win32::list_monitors;
use anyhow::{Context, Result, anyhow, bail};
use std::time::Duration;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};

const RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(250);

fn wstr(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

unsafe extern "system" fn enum_proc(
    h: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> windows::core::BOOL {
    let out = unsafe { &mut *(data.0 as *mut Vec<(HMONITOR, String)>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(h, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool()
    {
        out.push((h, wstr(&info.szDevice)));
    }
    true.into()
}

/// HMONITORs with their GDI device names.
fn hmonitors() -> Vec<(HMONITOR, String)> {
    let mut out: Vec<(HMONITOR, String)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut out as *mut _ as isize),
        );
    }
    out
}

/// Physical monitor handle(s) for one HMONITOR; destroyed on drop.
struct Physical(Vec<PHYSICAL_MONITOR>);

impl Physical {
    fn open(h: HMONITOR) -> Result<Self> {
        let mut n = 0u32;
        unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n) }
            .context("GetNumberOfPhysicalMonitorsFromHMONITOR")?;
        if n == 0 {
            bail!("no physical monitor behind this display");
        }
        let mut v = vec![PHYSICAL_MONITOR::default(); n as usize];
        unsafe { GetPhysicalMonitorsFromHMONITOR(h, &mut v) }
            .context("GetPhysicalMonitorsFromHMONITOR")?;
        Ok(Self(v))
    }

    /// The single physical monitor. Clone mode (several physical monitors
    /// behind one HMONITOR) is refused: their order is undefined.
    fn single(&self) -> Result<HANDLE> {
        match self.0.as_slice() {
            [one] => Ok(one.hPhysicalMonitor),
            _ => bail!(
                "display is mirrored to {} monitors; cannot tell them apart",
                self.0.len()
            ),
        }
    }
}

impl Drop for Physical {
    fn drop(&mut self) {
        let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
    }
}

/// Run `f` with the physical-monitor handle of the active monitor whose
/// stable id is `device_path`.
fn with_monitor<R>(device_path: &str, f: impl Fn(HANDLE) -> Result<R>) -> Result<R> {
    let monitors = list_monitors()?;
    let m = monitors
        .iter()
        .find(|m| m.device_path.eq_ignore_ascii_case(device_path))
        .ok_or_else(|| anyhow!("monitor is not connected"))?;
    let gdi = m.gdi_name.as_deref().ok_or_else(|| {
        anyhow!(
            "'{}' is not active on this PC; DDC/CI needs an active display",
            m.name
        )
    })?;
    let (h, _) = hmonitors()
        .into_iter()
        .find(|(_, name)| name.eq_ignore_ascii_case(gdi))
        .ok_or_else(|| anyhow!("no HMONITOR for {gdi}"))?;
    let phys = Physical::open(h)?;
    f(phys.single()?)
}

fn retry<R>(what: &str, mut f: impl FnMut() -> Result<R>) -> Result<R> {
    let mut last = None;
    for attempt in 0..RETRIES {
        match f() {
            Ok(r) => return Ok(r),
            Err(e) => {
                tracing::debug!(attempt, "{what} failed: {e:#}");
                last = Some(e);
                std::thread::sleep(RETRY_DELAY);
            }
        }
    }
    Err(last.unwrap())
}

fn read_vcp(h: HANDLE, code: u8) -> Result<(u32, u32)> {
    let (mut cur, mut max) = (0u32, 0u32);
    if unsafe { GetVCPFeatureAndVCPFeatureReply(h, code, None, &mut cur, Some(&mut max)) } == 0 {
        return Err(windows::core::Error::from_thread())
            .context("monitor did not answer (is DDC/CI enabled in its menu?)");
    }
    Ok((cur, max))
}

/// Current input source of a monitor.
pub fn get_input(device_path: &str) -> Result<InputSource> {
    retry("read input", || {
        with_monitor(device_path, |h| {
            let (cur, _) = read_vcp(h, VCP_INPUT_SOURCE)?;
            // Some monitors set high bits; the value is the low byte.
            Ok(InputSource((cur & 0xFF) as u8))
        })
    })
}

/// Select a monitor's input source.
pub fn set_input(device_path: &str, input: InputSource) -> Result<()> {
    retry("set input", || {
        with_monitor(device_path, |h| {
            if unsafe { SetVCPFeature(h, VCP_INPUT_SOURCE, input.0 as u32) } == 0 {
                return Err(windows::core::Error::from_thread()).context("SetVCPFeature failed");
            }
            Ok(())
        })
    })
}

/// Raw DDC/CI capabilities string. Slow (often 1–2 s): never call it from
/// the background service's message loop.
pub fn capabilities(device_path: &str) -> Result<String> {
    with_monitor(device_path, |h| unsafe {
        let mut len = 0u32;
        if GetCapabilitiesStringLength(h, &mut len) == 0 || len == 0 {
            return Err(windows::core::Error::from_thread()).context("capabilities not available");
        }
        let mut buf = vec![0u8; len as usize];
        if CapabilitiesRequestAndCapabilitiesReply(h, &mut buf) == 0 {
            return Err(windows::core::Error::from_thread()).context("capabilities request failed");
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
    })
}

/// DDC/CI view of one connected monitor.
#[derive(Debug, Clone)]
pub struct DdcInfo {
    pub device_path: String,
    pub name: String,
    pub active: bool,
    pub current: Result<InputSource, String>,
    /// Inputs listed in the capabilities string (`None` if unavailable).
    pub supported: Option<Vec<InputSource>>,
}

/// Probe every connected monitor. Inactive monitors can't be queried.
/// `with_capabilities` adds the slow capabilities request.
pub fn probe(with_capabilities: bool) -> Result<Vec<DdcInfo>> {
    Ok(list_monitors()?
        .into_iter()
        .map(|m| {
            if !m.active {
                return DdcInfo {
                    name: m.name,
                    device_path: m.device_path,
                    active: false,
                    current: Err("inactive on this PC".into()),
                    supported: None,
                };
            }
            let current = get_input(&m.device_path).map_err(|e| format!("{e:#}"));
            let supported = if with_capabilities && current.is_ok() {
                capabilities(&m.device_path)
                    .ok()
                    .and_then(|c| vcp_values(&c, VCP_INPUT_SOURCE))
                    .map(|v| v.into_iter().map(InputSource).collect())
            } else {
                None
            };
            DdcInfo {
                name: m.name,
                device_path: m.device_path,
                active: true,
                current,
                supported,
            }
        })
        .collect())
}
