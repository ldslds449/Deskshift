//! CCD API wrapper (`QueryDisplayConfig` / `SetDisplayConfig` /
//! `DisplayConfigGetDeviceInfo`).
//!
//! All `unsafe` display code lives in this file.

use super::DisplayController;
use super::layout::{DisplayLayout, MonitorLayout, Rational, SignalTiming};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_PATH_MODE_IDX_INVALID, DM_INTERLACED,
    ENUM_DISPLAY_SETTINGS_MODE, EnumDisplaySettingsExW,
};
use windows::core::PCWSTR;

/// A raw configuration as returned by `QueryDisplayConfig`. Only valid for
/// the current boot session (contains adapter LUIDs); used for rollback.
#[derive(Clone)]
pub struct RawConfig {
    pub(crate) paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    pub(crate) modes: Vec<DISPLAYCONFIG_MODE_INFO>,
    /// Monitor ids with their scale, only filled by [`snapshot`].
    pub(crate) scales: Vec<(String, u32)>,
}

/// Information about a connected monitor (display target).
#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub name: String,
    pub device_path: String,
    pub edid_manufacturer: String,
    pub edid_product: u16,
    pub connector: String,
    pub adapter_path: String,
    pub target_id: u32,
    pub active: bool,
    /// `\\.\DISPLAYn` when active.
    pub gdi_name: Option<String>,
    pub mode: Option<MonitorLayout>,
}

#[derive(Debug, Clone)]
struct TargetName {
    friendly: String,
    device_path: String,
    edid_manufacturer: u16,
    edid_product: u16,
    output: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY,
}

fn luid_key(l: LUID) -> (u32, i32) {
    (l.LowPart, l.HighPart)
}

fn wstr(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<RawConfig> {
    // The configuration can change between sizing and querying; retry.
    for _ in 0..5 {
        let (mut np, mut nm) = (0u32, 0u32);
        let err = unsafe { GetDisplayConfigBufferSizes(flags, &mut np, &mut nm) };
        if err != ERROR_SUCCESS {
            bail!("GetDisplayConfigBufferSizes failed: {err:?}");
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        let err = unsafe {
            QueryDisplayConfig(
                flags,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            )
        };
        if err == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if err != ERROR_SUCCESS {
            bail!("QueryDisplayConfig failed: {err:?}");
        }
        paths.truncate(np as usize);
        modes.truncate(nm as usize);
        return Ok(RawConfig {
            paths,
            modes,
            scales: Vec::new(),
        });
    }
    bail!("QueryDisplayConfig: configuration kept changing")
}

fn target_name(adapter: LUID, id: u32) -> Result<TargetName> {
    let mut req = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    req.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
    req.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
    req.header.adapterId = adapter;
    req.header.id = id;
    let rc = unsafe { DisplayConfigGetDeviceInfo(&mut req.header) };
    if rc != 0 {
        bail!("DisplayConfigGetDeviceInfo(TARGET_NAME) failed: {rc}");
    }
    Ok(TargetName {
        friendly: wstr(&req.monitorFriendlyDeviceName),
        device_path: wstr(&req.monitorDevicePath),
        edid_manufacturer: req.edidManufactureId,
        edid_product: req.edidProductCodeId,
        output: req.outputTechnology,
    })
}

fn source_gdi_name(adapter: LUID, id: u32) -> Option<String> {
    let mut req = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    req.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    req.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    req.header.adapterId = adapter;
    req.header.id = id;
    let rc = unsafe { DisplayConfigGetDeviceInfo(&mut req.header) };
    (rc == 0).then(|| wstr(&req.viewGdiDeviceName))
}

/// The scales Windows offers, in percent.
const SCALES: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// Undocumented requests that the Windows Settings app uses for the scale of
/// one display. Values are steps in [`SCALES`] relative to the recommended one.
const GET_SCALE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-3);
const SET_SCALE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-4);

#[repr(C)]
#[derive(Default)]
struct GetScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    min: i32,
    current: i32,
    max: i32,
}

#[repr(C)]
#[derive(Default)]
struct SetScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    step: i32,
}

#[derive(Debug, PartialEq)]
struct Scale {
    current: u32,
    /// Index of the recommended scale.
    recommended: usize,
    /// The highest index allowed for this resolution.
    max: usize,
}

/// `None` if the answer makes no sense: the request isn't documented.
fn decode_scale(min: i32, current: i32, max: i32) -> Option<Scale> {
    // The lowest scale is always 100 %, the first in the list.
    let recommended = usize::try_from(min.checked_neg()?).ok()?;
    let index =
        |step: i32| usize::try_from(i32::try_from(recommended).ok()?.checked_add(step)?).ok();
    let max = index(max).filter(|&i| i < SCALES.len() && i >= recommended)?;
    // Windows can report a step beyond the limits after a resolution change.
    let current = SCALES[index(current).unwrap_or(0).min(max)];
    Some(Scale {
        current,
        recommended,
        max,
    })
}

/// Steps from the recommended scale to `percent`, or the closest one allowed.
fn scale_step(scale: &Scale, percent: u32) -> i32 {
    let index = SCALES
        .iter()
        .rposition(|&s| s <= percent)
        .unwrap_or(0)
        .min(scale.max);
    index as i32 - scale.recommended as i32
}

fn source_scale(p: &DISPLAYCONFIG_PATH_INFO) -> Option<Scale> {
    let mut req = GetScale::default();
    req.header.r#type = GET_SCALE;
    req.header.size = size_of::<GetScale>() as u32;
    req.header.adapterId = p.sourceInfo.adapterId;
    req.header.id = p.sourceInfo.id;
    let rc = unsafe { DisplayConfigGetDeviceInfo(&mut req.header) };
    if rc != 0 {
        return None;
    }
    decode_scale(req.min, req.current, req.max)
}

/// Set the scale of active displays that have another one. Never fatal: the
/// displays themselves work.
fn apply_scales<'a>(wanted: impl IntoIterator<Item = (&'a str, u32)>) {
    let mut wanted = wanted.into_iter().peekable();
    if wanted.peek().is_none() {
        return;
    }
    let cfg = match query(QDC_ONLY_ACTIVE_PATHS) {
        Ok(cfg) => cfg,
        Err(e) => return tracing::warn!("cannot set the display scale: {e:#}"),
    };
    for (path, percent) in wanted {
        let Some((p, name)) = cfg.paths.iter().find_map(|p| {
            let name = target_name(p.targetInfo.adapterId, p.targetInfo.id).ok()?;
            name.device_path
                .eq_ignore_ascii_case(path)
                .then_some((p, name))
        }) else {
            continue;
        };
        let Some(scale) = source_scale(p) else {
            tracing::warn!("cannot read the scale of '{}'", name.friendly);
            continue;
        };
        let step = scale_step(&scale, percent);
        if SCALES[(scale.recommended as i32 + step) as usize] == scale.current {
            continue;
        }
        let mut req = SetScale {
            step,
            ..Default::default()
        };
        req.header.r#type = SET_SCALE;
        req.header.size = size_of::<SetScale>() as u32;
        req.header.adapterId = p.sourceInfo.adapterId;
        req.header.id = p.sourceInfo.id;
        match unsafe { DisplayConfigSetDeviceInfo(&req.header) } {
            0 => tracing::info!("scale of '{}' set to {percent} %", name.friendly),
            rc => tracing::warn!("cannot set the scale of '{}': error {rc}", name.friendly),
        }
    }
}

/// Scales an active monitor supports in its current resolution.
pub fn display_scales(m: &MonitorInfo) -> Vec<u32> {
    let Ok(cfg) = query(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    cfg.paths
        .iter()
        .find(|p| {
            target_name(p.targetInfo.adapterId, p.targetInfo.id)
                .is_ok_and(|n| n.device_path.eq_ignore_ascii_case(&m.device_path))
        })
        .and_then(source_scale)
        .map_or_else(Vec::new, |s| SCALES[..=s.max].to_vec())
}

fn adapter_path(adapter: LUID) -> String {
    let mut req = DISPLAYCONFIG_ADAPTER_NAME::default();
    req.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
    req.header.size = std::mem::size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32;
    req.header.adapterId = adapter;
    let rc = unsafe { DisplayConfigGetDeviceInfo(&mut req.header) };
    if rc == 0 {
        wstr(&req.adapterDevicePath)
    } else {
        String::new()
    }
}

/// Decode the 3-letter PNP manufacturer id. The EDID stores it big-endian.
fn decode_pnp_id(raw: u16) -> String {
    let v = raw.swap_bytes();
    let letters = [(v >> 10) & 0x1f, (v >> 5) & 0x1f, v & 0x1f];
    if letters.iter().any(|&l| l == 0 || l > 26) {
        return format!("{raw:04X}");
    }
    letters
        .iter()
        .map(|&l| (b'A' + l as u8 - 1) as char)
        .collect()
}

fn output_name(o: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> String {
    match o.0 {
        0 => "VGA".into(),
        4 => "DVI".into(),
        5 => "HDMI".into(),
        10 => "DisplayPort".into(),
        11 => "DisplayPort (embedded)".into(),
        15 => "Miracast".into(),
        16 => "Indirect (wired)".into(),
        17 => "Indirect (virtual)".into(),
        x if x == i32::MIN => "Internal".into(), // DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
        x => format!("other({x})"),
    }
}

fn rotation_to_degrees(r: DISPLAYCONFIG_ROTATION) -> u32 {
    match r.0 {
        2 => 90,
        3 => 180,
        4 => 270,
        _ => 0,
    }
}

fn degrees_to_rotation(d: u32) -> DISPLAYCONFIG_ROTATION {
    DISPLAYCONFIG_ROTATION(match d {
        90 => 2,
        180 => 3,
        270 => 4,
        _ => 1,
    })
}

fn rational(r: DISPLAYCONFIG_RATIONAL) -> Rational {
    Rational {
        num: r.Numerator,
        den: r.Denominator,
    }
}

fn dc_rational(r: Rational) -> DISPLAYCONFIG_RATIONAL {
    DISPLAYCONFIG_RATIONAL {
        Numerator: r.num,
        Denominator: r.den,
    }
}

fn source_idx(p: &DISPLAYCONFIG_PATH_INFO) -> u32 {
    // Without QDC_VIRTUAL_MODE_AWARE this union member is a plain index.
    unsafe { p.sourceInfo.Anonymous.modeInfoIdx }
}

fn target_idx(p: &DISPLAYCONFIG_PATH_INFO) -> u32 {
    unsafe { p.targetInfo.Anonymous.modeInfoIdx }
}

/// Convert an active path into a stable `MonitorLayout`.
fn path_to_layout(
    cfg: &RawConfig,
    p: &DISPLAYCONFIG_PATH_INFO,
    name: &TargetName,
) -> Result<MonitorLayout> {
    let si = source_idx(p) as usize;
    let sm = cfg
        .modes
        .get(si)
        .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
        .ok_or_else(|| anyhow!("active path for {} has no source mode", name.friendly))?;
    let src = unsafe { sm.Anonymous.sourceMode };
    let timing = cfg
        .modes
        .get(target_idx(p) as usize)
        .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
        .map(|m| {
            let s = unsafe { m.Anonymous.targetMode.targetVideoSignalInfo };
            SignalTiming {
                pixel_rate: s.pixelRate,
                hsync: rational(s.hSyncFreq),
                vsync: rational(s.vSyncFreq),
                active_width: s.activeSize.cx,
                active_height: s.activeSize.cy,
                total_width: s.totalSize.cx,
                total_height: s.totalSize.cy,
                video_standard: unsafe { s.Anonymous.videoStandard },
                scanline_ordering: s.scanLineOrdering.0,
            }
        });
    Ok(MonitorLayout {
        name: if name.friendly.is_empty() {
            "Unknown monitor".into()
        } else {
            name.friendly.clone()
        },
        device_path: name.device_path.clone(),
        adapter_path: adapter_path(p.targetInfo.adapterId),
        source_id: p.sourceInfo.id,
        width: src.width,
        height: src.height,
        x: src.position.x,
        y: src.position.y,
        rotation: rotation_to_degrees(p.targetInfo.rotation),
        refresh: rational(p.targetInfo.refreshRate),
        scaling: p.targetInfo.scaling.0,
        scanline_ordering: p.targetInfo.scanLineOrdering.0,
        pixel_format: src.pixelFormat.0,
        scale: source_scale(p).map(|s| s.current),
        mirrors: None,
        timing,
    })
}

/// Enumerate every connected monitor (active or not).
pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let all = query(QDC_ALL_PATHS)?;
    let active = query(QDC_ONLY_ACTIVE_PATHS)?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in &all.paths {
        if !p.targetInfo.targetAvailable.as_bool() {
            continue;
        }
        let key = (luid_key(p.targetInfo.adapterId), p.targetInfo.id);
        if !seen.insert(key) {
            continue;
        }
        let Ok(name) = target_name(p.targetInfo.adapterId, p.targetInfo.id) else {
            continue;
        };
        let active_path = active
            .paths
            .iter()
            .find(|a| (luid_key(a.targetInfo.adapterId), a.targetInfo.id) == key);
        out.push(MonitorInfo {
            name: name.friendly.clone(),
            device_path: name.device_path.clone(),
            edid_manufacturer: decode_pnp_id(name.edid_manufacturer),
            edid_product: name.edid_product,
            connector: output_name(name.output),
            adapter_path: adapter_path(p.targetInfo.adapterId),
            target_id: p.targetInfo.id,
            active: active_path.is_some(),
            gdi_name: active_path
                .and_then(|a| source_gdi_name(a.sourceInfo.adapterId, a.sourceInfo.id)),
            mode: active_path.and_then(|a| path_to_layout(&active, a, &name).ok()),
        });
    }
    Ok(out)
}

/// An inactive target has no source mode. Query its preferred signal without enabling it.
pub fn selection_mode(m: &MonitorInfo) -> Result<MonitorLayout> {
    if let Some(mode) = &m.mode {
        return Ok(mode.clone());
    }
    let cfg = query(QDC_ALL_PATHS)?;
    let p = cfg
        .paths
        .iter()
        .find(|p| {
            p.targetInfo.targetAvailable.as_bool()
                && p.targetInfo.id == m.target_id
                && target_name(p.targetInfo.adapterId, p.targetInfo.id)
                    .is_ok_and(|n| n.device_path.eq_ignore_ascii_case(&m.device_path))
        })
        .context("Display disconnected. Refresh displays and try again.")?;
    let mut req = DISPLAYCONFIG_TARGET_PREFERRED_MODE::default();
    req.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE;
    req.header.size = size_of_val(&req) as u32;
    req.header.adapterId = p.targetInfo.adapterId;
    req.header.id = p.targetInfo.id;
    let rc = unsafe { DisplayConfigGetDeviceInfo(&mut req.header) };
    if rc != 0 || req.width == 0 || req.height == 0 {
        bail!(
            "No preferred mode for {}. Enable it in Windows and refresh.",
            m.name
        );
    }
    let signal = req.targetMode.targetVideoSignalInfo;
    Ok(MonitorLayout {
        name: m.name.clone(),
        device_path: m.device_path.clone(),
        adapter_path: m.adapter_path.clone(),
        source_id: u32::MAX,
        width: req.width,
        height: req.height,
        x: 0,
        y: 0,
        rotation: 0,
        refresh: rational(signal.vSyncFreq),
        scaling: DISPLAYCONFIG_SCALING_PREFERRED.0,
        scanline_ordering: signal.scanLineOrdering.0,
        pixel_format: DISPLAYCONFIG_PIXELFORMAT_32BPP.0,
        scale: None,
        mirrors: None,
        timing: None,
    })
}

/// [`selection_mode`] of the connected monitor `path`.
pub fn mode_of(path: &str) -> Result<MonitorLayout> {
    let monitors = list_monitors()?;
    let m = monitors
        .iter()
        .find(|m| m.device_path.eq_ignore_ascii_case(path))
        .context("it is not connected")?;
    selection_mode(m)
}

pub const SCALING_PREFERRED: i32 = DISPLAYCONFIG_SCALING_PREFERRED.0;
pub const SCANLINE_PROGRESSIVE: i32 = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE.0;

/// A resolution and refresh rate a monitor supports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub refresh: Rational,
}

impl DisplayMode {
    /// 59.94 and 60 Hz are different modes, 59.94 and 59.95 Hz are not.
    pub fn is(&self, m: &MonitorLayout) -> bool {
        (self.width, self.height) == (m.width, m.height)
            && (self.refresh.as_f64() - m.refresh.as_f64()).abs() < 0.03
    }
}

/// Windows reports whole numbers: 59 stands for 59.94 Hz (60000 / 1001).
fn mode_refresh(hz: u32) -> Rational {
    match hz {
        23 | 29 | 47 | 59 | 71 | 119 => Rational {
            num: (hz + 1) * 1000,
            den: 1001,
        },
        _ => Rational { num: hz, den: 1 },
    }
}

/// Modes of an active monitor in its current orientation, best first. Empty
/// if it is off: Windows only lists them for active displays.
pub fn display_modes(m: &MonitorInfo) -> Vec<DisplayMode> {
    let Some(gdi) = &m.gdi_name else {
        return Vec::new();
    };
    let name: Vec<u16> = gdi.encode_utf16().chain(Some(0)).collect();
    let mut found = Vec::new();
    for i in 0.. {
        let mut d = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let more = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(name.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(i),
                &mut d,
                Default::default(),
            )
        };
        if !more.as_bool() {
            break;
        }
        let interlaced = unsafe { d.Anonymous2.dmDisplayFlags } & DM_INTERLACED.0 != 0;
        // 0 and 1 stand for "hardware default".
        if d.dmBitsPerPel == 32 && !interlaced && d.dmDisplayFrequency > 1 {
            found.push((d.dmPelsWidth, d.dmPelsHeight, d.dmDisplayFrequency));
        }
    }
    found.sort_by_key(|&(w, h, hz)| std::cmp::Reverse((w * h, w, hz)));
    found.dedup();
    found
        .into_iter()
        .map(|(width, height, hz)| DisplayMode {
            width,
            height,
            refresh: mode_refresh(hz),
        })
        .collect()
}

/// Monitors of `want` that run in another mode in `got`: Windows may pick a
/// similar one.
pub fn mode_differences(want: &DisplayLayout, got: &DisplayLayout) -> Vec<String> {
    let mode =
        |m: &MonitorLayout| format!("{} × {} at {:.2} Hz", m.width, m.height, m.refresh.as_f64());
    want.monitors
        .iter()
        .filter_map(|w| Some((w, got.find(&w.device_path)?)))
        .flat_map(|(w, g)| {
            let text = |got: String, want: String| {
                format!("{}: Windows uses {got} instead of {want}.", w.name)
            };
            let scale = w.scale.zip(g.scale).filter(|(want, got)| want != got);
            [
                (!w.same_mode(g)).then(|| text(mode(g), mode(w))),
                scale.map(|(want, got)| text(format!("a scale of {got} %"), format!("{want} %"))),
            ]
        })
        .flatten()
        .collect()
}

/// Capture the currently active configuration as a stable layout.
pub fn capture_layout() -> Result<DisplayLayout> {
    let cfg = query(QDC_ONLY_ACTIVE_PATHS)?;
    let mut monitors = Vec::new();
    let mut sources = HashMap::new();
    for p in &cfg.paths {
        if p.flags & DISPLAYCONFIG_PATH_ACTIVE == 0 {
            continue;
        }
        let name = target_name(p.targetInfo.adapterId, p.targetInfo.id)?;
        let mut m = path_to_layout(&cfg, p, &name)?;
        // Mirroring displays share a source.
        match sources.entry((luid_key(p.sourceInfo.adapterId), p.sourceInfo.id)) {
            Entry::Occupied(first) => m.mirrors = Some(String::clone(first.get())),
            Entry::Vacant(e) => {
                e.insert(m.device_path.clone());
            }
        }
        monitors.push(m);
    }
    let mut layout = DisplayLayout { monitors };
    layout.sync_mirrors();
    Ok(layout)
}

/// Build a SetDisplayConfig-ready configuration for `layout` from the live
/// `QDC_ALL_PATHS` set. `with_timing` controls whether exact target timings
/// are supplied (if false, Windows picks timing from the refresh rate).
fn build_config(layout: &DisplayLayout, with_timing: bool, strict: bool) -> Result<RawConfig> {
    let all = query(QDC_ALL_PATHS)?;
    // Resolve target names once per (adapter, target).
    let mut names: Vec<((u32, i32), u32, String)> = Vec::new();
    for p in &all.paths {
        let key = (luid_key(p.targetInfo.adapterId), p.targetInfo.id);
        if p.targetInfo.targetAvailable.as_bool()
            && !names.iter().any(|(k, t, _)| (*k, *t) == key)
            && let Ok(n) = target_name(p.targetInfo.adapterId, p.targetInfo.id)
        {
            names.push((key.0, key.1, n.device_path.to_ascii_lowercase()));
        }
    }

    let mut paths = Vec::new();
    let mut modes = Vec::new();
    let mut used_sources = HashSet::new();
    let mut missing = Vec::new();
    // Of each picture: its adapter, source and mode, for the displays that
    // mirror it.
    let mut pictures = HashMap::new();

    for m in &layout.monitors {
        let want = m.device_path.to_ascii_lowercase();
        let Some((adapter, target_id)) = names
            .iter()
            .find(|(_, _, p)| *p == want)
            .map(|(a, t, _)| (*a, *t))
        else {
            missing.push(m.name.clone());
            continue;
        };
        let picture = m
            .mirrors
            .as_ref()
            .unwrap_or(&m.device_path)
            .to_ascii_lowercase();
        let mirrored = pictures.get(&picture).copied();
        let candidates: Vec<&DISPLAYCONFIG_PATH_INFO> = all
            .paths
            .iter()
            .filter(|p| luid_key(p.targetInfo.adapterId) == adapter && p.targetInfo.id == target_id)
            .filter(|p| {
                let source = (luid_key(p.sourceInfo.adapterId), p.sourceInfo.id);
                match mirrored {
                    Some((mirrored, _)) => source == mirrored,
                    None => !used_sources.contains(&source),
                }
            })
            .collect();
        // Prefer the source id that was used when the layout was captured.
        let Some(base) = candidates
            .iter()
            .find(|p| p.sourceInfo.id == m.source_id)
            .or_else(|| candidates.first())
        else {
            if mirrored.is_some() {
                bail!(
                    "'{}' can't show the same picture: the displays use different graphics adapters",
                    m.name
                );
            }
            bail!("no free display source for monitor '{}'", m.name);
        };
        let mut path = **base;
        used_sources.insert((luid_key(path.sourceInfo.adapterId), path.sourceInfo.id));

        path.flags = DISPLAYCONFIG_PATH_ACTIVE;
        path.sourceInfo.statusFlags = 0;
        path.targetInfo.statusFlags = 0;
        path.targetInfo.rotation = degrees_to_rotation(m.rotation);
        path.targetInfo.scaling = DISPLAYCONFIG_SCALING(m.scaling);
        path.targetInfo.refreshRate = dc_rational(m.refresh);
        path.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING(m.scanline_ordering);

        if let Some((_, mode)) = mirrored {
            path.sourceInfo.Anonymous.modeInfoIdx = mode;
        } else {
            let mut src = DISPLAYCONFIG_MODE_INFO {
                infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
                id: path.sourceInfo.id,
                adapterId: path.sourceInfo.adapterId,
                ..Default::default()
            };
            src.Anonymous.sourceMode = DISPLAYCONFIG_SOURCE_MODE {
                width: m.width,
                height: m.height,
                pixelFormat: DISPLAYCONFIG_PIXELFORMAT(m.pixel_format),
                position: POINTL { x: m.x, y: m.y },
            };
            path.sourceInfo.Anonymous.modeInfoIdx = modes.len() as u32;
            pictures.insert(
                picture,
                (
                    (luid_key(path.sourceInfo.adapterId), path.sourceInfo.id),
                    modes.len() as u32,
                ),
            );
            modes.push(src);
        }

        match (&m.timing, with_timing) {
            (Some(t), true) => {
                let mut tgt = DISPLAYCONFIG_MODE_INFO {
                    infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
                    id: path.targetInfo.id,
                    adapterId: path.targetInfo.adapterId,
                    ..Default::default()
                };
                let mut sig = DISPLAYCONFIG_VIDEO_SIGNAL_INFO {
                    pixelRate: t.pixel_rate,
                    hSyncFreq: dc_rational(t.hsync),
                    vSyncFreq: dc_rational(t.vsync),
                    activeSize: DISPLAYCONFIG_2DREGION {
                        cx: t.active_width,
                        cy: t.active_height,
                    },
                    totalSize: DISPLAYCONFIG_2DREGION {
                        cx: t.total_width,
                        cy: t.total_height,
                    },
                    scanLineOrdering: DISPLAYCONFIG_SCANLINE_ORDERING(t.scanline_ordering),
                    ..Default::default()
                };
                sig.Anonymous.videoStandard = t.video_standard;
                tgt.Anonymous.targetMode = DISPLAYCONFIG_TARGET_MODE {
                    targetVideoSignalInfo: sig,
                };
                path.targetInfo.Anonymous.modeInfoIdx = modes.len() as u32;
                modes.push(tgt);
            }
            _ => path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
        }
        paths.push(path);
    }

    if paths.is_empty() {
        bail!(
            "none of the profile's monitors are connected ({}); refusing to disable all displays",
            missing.join(", ")
        );
    }
    if !missing.is_empty() {
        if strict {
            bail!(
                "Selected displays disconnected: {}. Refresh displays and check your selection.",
                missing.join(", ")
            );
        }
        tracing::warn!("monitors not connected, skipping: {}", missing.join(", "));
    }
    Ok(RawConfig {
        paths,
        modes,
        scales: Vec::new(),
    })
}

const APPLY_FLAGS: SET_DISPLAY_CONFIG_FLAGS =
    SET_DISPLAY_CONFIG_FLAGS(SDC_USE_SUPPLIED_DISPLAY_CONFIG.0 | SDC_ALLOW_CHANGES.0);

fn set_config(cfg: &RawConfig, extra: SET_DISPLAY_CONFIG_FLAGS) -> Result<()> {
    if cfg.paths.is_empty() {
        bail!("refusing to apply a configuration with no active paths");
    }
    let flags = SET_DISPLAY_CONFIG_FLAGS(APPLY_FLAGS.0 | extra.0);
    let rc = unsafe { SetDisplayConfig(Some(&cfg.paths), Some(&cfg.modes), flags) };
    if rc != 0 {
        bail!("SetDisplayConfig({:#x}) failed with error {rc}", flags.0);
    }
    Ok(())
}

/// Snapshot the current configuration for rollback.
pub fn snapshot() -> Result<RawConfig> {
    let mut cfg = query(QDC_ONLY_ACTIVE_PATHS)?;
    cfg.scales = cfg
        .paths
        .iter()
        .filter_map(|p| {
            let name = target_name(p.targetInfo.adapterId, p.targetInfo.id).ok()?;
            Some((name.device_path, source_scale(p)?.current))
        })
        .collect();
    Ok(cfg)
}

/// Restore a snapshot taken in this session.
pub fn restore(snap: &RawConfig) -> Result<()> {
    set_config(snap, SDC_APPLY | SDC_SAVE_TO_DATABASE)?;
    apply_scales(snap.scales.iter().map(|(m, s)| (m.as_str(), *s)));
    Ok(())
}

/// Compare the live configuration with `layout`. Returns the list of
/// problems; empty means the monitor set matches.
fn verify(layout: &DisplayLayout, strict: bool) -> Result<Vec<String>> {
    let cur = capture_layout()?;
    let want = layout.monitor_set();
    let have = cur.monitor_set();
    let mut problems = Vec::new();
    if strict && !layout.same_primary(&cur) {
        problems.push("Windows did not activate the selected primary display".into());
    }
    for m in &layout.monitors {
        if !have.contains(&m.device_path.to_ascii_lowercase()) {
            problems.push(format!("'{}' is not active", m.name));
        }
    }
    for m in &cur.monitors {
        if !want.contains(&m.device_path.to_ascii_lowercase()) {
            problems.push(format!("'{}' is still active", m.name));
        }
    }
    if !layout.same_mirroring(&cur) {
        problems.push("Windows did not mirror the selected displays".into());
    }
    if cur.monitors.is_empty() {
        problems.push("no active displays".into());
    }
    // Mode differences are not fatal (SDC_ALLOW_CHANGES lets Windows adjust
    // them) but are reported so a silent change is visible.
    for want in &layout.monitors {
        let key = want.device_path.to_ascii_lowercase();
        let Some(got) = cur
            .monitors
            .iter()
            .find(|m| m.device_path.to_ascii_lowercase() == key)
        else {
            continue;
        };
        let refresh_off = (want.refresh.as_f64() - got.refresh.as_f64()).abs() > 0.5;
        if (want.width, want.height, want.x, want.y, want.rotation)
            != (got.width, got.height, got.x, got.y, got.rotation)
            || refresh_off
        {
            tracing::warn!(
                "'{}' differs from the saved layout: wanted {}x{}@{:.2}Hz at ({},{}) rot {}, got {}x{}@{:.2}Hz at ({},{}) rot {}",
                want.name,
                want.width,
                want.height,
                want.refresh.as_f64(),
                want.x,
                want.y,
                want.rotation,
                got.width,
                got.height,
                got.refresh.as_f64(),
                got.x,
                got.y,
                got.rotation
            );
        }
    }
    Ok(problems)
}

/// Build the configuration for `layout` and have Windows validate it
/// (`SDC_VALIDATE`) without changing anything.
fn validated_config(layout: &DisplayLayout, strict: bool) -> Result<RawConfig> {
    layout.validate()?;
    // Try exact timings first; fall back to letting Windows pick the timing
    // for the requested refresh rate if the driver rejects them.
    let cfg = build_config(layout, true, strict)?;
    match set_config(&cfg, SDC_VALIDATE) {
        Ok(()) => Ok(cfg),
        Err(e) => {
            tracing::warn!("exact timing rejected ({e:#}); retrying without target timings");
            let cfg = build_config(layout, false, strict)?;
            set_config(&cfg, SDC_VALIDATE).context("configuration failed validation")?;
            Ok(cfg)
        }
    }
}

/// Check that `layout` could be applied right now, without applying it.
pub fn validate_layout(layout: &DisplayLayout, strict: bool) -> Result<()> {
    validated_config(layout, strict).map(|_| ())
}

/// Apply a layout with validation, verification and automatic rollback.
pub fn apply_layout(layout: &DisplayLayout, strict: bool) -> Result<()> {
    let snap = snapshot().context("snapshotting current configuration")?;
    let cfg = validated_config(layout, strict)?;

    let applied = set_config(&cfg, SDC_APPLY | SDC_SAVE_TO_DATABASE);
    let problems = match &applied {
        Ok(()) => {
            verify(layout, strict).unwrap_or_else(|e| vec![format!("verification failed: {e:#}")])
        }
        Err(e) => vec![format!("{e:#}")],
    };
    // Monitors that are physically missing were skipped intentionally.
    let connected: HashSet<String> = list_monitors()
        .map(|v| {
            v.into_iter()
                .map(|m| m.device_path.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let problems: Vec<_> = problems
        .into_iter()
        .filter(|p| {
            strict
                || !layout.monitors.iter().any(|m| {
                    p == &format!("'{}' is not active", m.name)
                        && !connected.contains(&m.device_path.to_ascii_lowercase())
                })
        })
        .collect();

    if problems.is_empty() {
        apply_scales(
            layout
                .monitors
                .iter()
                .filter_map(|m| Some((m.device_path.as_str(), m.scale?))),
        );
        return Ok(());
    }
    tracing::error!(
        "display switch failed: {}; rolling back",
        problems.join("; ")
    );
    if let Err(e) = restore(&snap) {
        tracing::error!("rollback failed: {e:#}");
    }
    bail!("display switch failed: {}", problems.join("; "))
}

pub fn set_projection(mode: super::Projection, apply: bool) -> Result<()> {
    use super::Projection::*;
    let topology = match mode {
        PcOnly => SDC_TOPOLOGY_INTERNAL,
        Duplicate => SDC_TOPOLOGY_CLONE,
        Extend => SDC_TOPOLOGY_EXTEND,
        SecondOnly => SDC_TOPOLOGY_EXTERNAL,
    };
    let flags = topology | if apply { SDC_APPLY } else { SDC_VALIDATE };
    let rc = unsafe { SetDisplayConfig(None, None, flags) };
    if rc != 0 {
        bail!(
            "Projection mode '{}' failed (Windows error {rc})",
            mode.label()
        );
    }
    Ok(())
}

/// [`DisplayController`] backed by the real Windows API.
#[derive(Default)]
pub struct Win32Display;

impl DisplayController for Win32Display {
    type Snapshot = RawConfig;
    fn snapshot(&mut self) -> Result<RawConfig> {
        snapshot()
    }
    fn restore(&mut self, snap: &RawConfig) -> Result<()> {
        restore(snap)
    }
    fn current_layout(&mut self) -> Result<DisplayLayout> {
        capture_layout()
    }

    fn apply(&mut self, layout: &DisplayLayout, strict: bool) -> Result<()> {
        apply_layout(layout, strict)
    }

    fn mode_of(&mut self, monitor: &str) -> Result<MonitorLayout> {
        mode_of(monitor)
    }

    fn project(&mut self, mode: super::Projection) -> Result<()> {
        set_projection(mode, true)
    }

    fn get_input(&mut self, monitor: &str) -> Result<super::mccs::InputSource> {
        super::ddc::get_input(monitor)
    }

    fn set_input(&mut self, monitor: &str, input: super::mccs::InputSource) -> Result<()> {
        super::ddc::set_input(monitor, input)
    }
}

#[cfg(test)]
mod tests;
