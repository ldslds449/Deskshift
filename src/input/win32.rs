//! Raw Input API wrapper: device enumeration, registration and `WM_INPUT`
//! parsing. The window that receives the messages lives in
//! `platform::window`.

use super::{DeviceKind, InputKind};
use anyhow::{Context, Result, bail};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_GetManufacturerString, HidD_GetProductString, HidD_GetSerialNumberString,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// Present Windows device instances, including non-input devices.
pub fn pnp_ids() -> Result<Vec<String>> {
    let flags = CM_GETIDLIST_FILTER_PRESENT;
    for _ in 0..5 {
        let mut len = 0;
        let status = unsafe { CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR::null(), flags) };
        if status != CR_SUCCESS {
            bail!("Device list size failed: {status:?}");
        }
        let mut buf = vec![0u16; len as usize];
        match unsafe { CM_Get_Device_ID_ListW(PCWSTR::null(), &mut buf, flags) } {
            CR_BUFFER_SMALL => continue,
            CR_SUCCESS => {
                return Ok(buf
                    .split(|&c| c == 0)
                    .take_while(|id| !id.is_empty())
                    .map(|id| format!("pnp:{}", String::from_utf16_lossy(id)))
                    .collect());
            }
            status => bail!("Device scan failed: {status:?}"),
        }
    }
    bail!("Devices changed during the scan. Try refreshing again.")
}

pub fn pnp_devices() -> Result<Vec<(String, String)>> {
    let mut devices = Vec::new();
    for id in pnp_ids()? {
        let wide: Vec<_> = id[4..].encode_utf16().chain(Some(0)).collect();
        let mut node = 0;
        if unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(wide.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) }
            != CR_SUCCESS
        {
            continue;
        }
        let property = |key| {
            let mut buf = [0u16; 512];
            let mut size = std::mem::size_of_val(&buf) as u32;
            let status = unsafe {
                CM_Get_DevNode_Registry_PropertyW(
                    node,
                    key,
                    None,
                    Some(buf.as_mut_ptr().cast()),
                    &mut size,
                    0,
                )
            };
            (status == CR_SUCCESS)
                .then(|| String::from_utf16_lossy(buf.split(|&c| c == 0).next().unwrap()))
        };
        let class = property(CM_DRP_CLASS).unwrap_or_else(|| "Device".into());
        let name = property(CM_DRP_FRIENDLYNAME)
            .or_else(|| property(CM_DRP_DEVICEDESC))
            .unwrap_or_else(|| id[4..].to_owned());
        devices.push((id, format!("{class} · {name}")));
    }
    devices.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(devices)
}

/// A physical input device as reported by Raw Input.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub kind: DeviceKind,
    /// Persistent id: the device interface path from `RIDI_DEVICENAME`.
    pub id: String,
    pub name: Option<String>,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
}

fn device_path(h: HANDLE) -> Option<String> {
    unsafe {
        let mut len = 0u32; // characters, for RIDI_DEVICENAME
        GetRawInputDeviceInfoW(Some(h), RIDI_DEVICENAME, None, &mut len);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        let r = GetRawInputDeviceInfoW(
            Some(h),
            RIDI_DEVICENAME,
            Some(buf.as_mut_ptr().cast()),
            &mut len,
        );
        if r == u32::MAX || r == 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

/// Read the HID product / manufacturer strings. Opening with zero access
/// rights is permitted even for keyboards and mice that the system holds
/// exclusively. Fails for non-HID (e.g. PS/2 or RDP) devices.
pub(super) fn hid_string(path: &str, serial: bool) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let read = |f: unsafe fn(HANDLE, *mut core::ffi::c_void, u32) -> u8| {
            let mut buf = [0u16; 128];
            if f(h, buf.as_mut_ptr().cast(), (buf.len() * 2) as u32) != 0 {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
                (!s.is_empty()).then_some(s)
            } else {
                None
            }
        };
        if serial {
            let serial = read(HidD_GetSerialNumberString);
            let _ = CloseHandle(h);
            return serial.filter(|s| !s.chars().all(|c| c == '0'));
        }
        let product = read(HidD_GetProductString);
        let maker = read(HidD_GetManufacturerString);
        let _ = CloseHandle(h);
        match (maker, product) {
            (Some(m), Some(p)) if !p.starts_with(&m) => Some(format!("{m} {p}")),
            (_, Some(p)) => Some(p),
            (Some(m), None) => Some(m),
            _ => None,
        }
    }
}

/// Extract `VID_xxxx` / `PID_xxxx` (USB) or `VID&02xxxx_PID&xxxx` (Bluetooth)
/// from a device path.
pub fn parse_vid_pid(path: &str) -> (Option<u16>, Option<u16>) {
    let upper = path.to_ascii_uppercase();
    let find = |tag: &str| -> Option<u16> {
        let i = upper.find(tag)? + tag.len();
        let rest = &upper[i..];
        let hex: String = match rest.strip_prefix('&') {
            // Bluetooth form `VID&0002046D`: vendor-id source prefix, then
            // the 4-digit id — keep the last four digits.
            Some(r) => {
                let all: String = r.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                all.get(all.len().saturating_sub(4)..)
                    .unwrap_or("")
                    .to_string()
            }
            None => rest
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .take(4)
                .collect(),
        };
        (hex.len() == 4)
            .then(|| u16::from_str_radix(&hex, 16).ok())
            .flatten()
    };
    let vid = find("VID_").or_else(|| find("VID"));
    let pid = find("PID_").or_else(|| find("PID"));
    (vid, pid)
}

fn describe(h: HANDLE, kind: DeviceKind) -> Option<DeviceInfo> {
    let id = device_path(h)?;
    let (vendor_id, product_id) = parse_vid_pid(&id);
    Some(DeviceInfo {
        kind,
        name: hid_string(&id, false),
        id,
        vendor_id,
        product_id,
    })
}

/// Enumerate attached keyboards and mice (`GetRawInputDeviceList`).
pub fn list_devices() -> Result<Vec<DeviceInfo>> {
    let size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut list = Vec::new();
    for _ in 0..5 {
        let mut n = 0u32;
        if unsafe { GetRawInputDeviceList(None, &mut n, size) } == u32::MAX {
            bail!(
                "GetRawInputDeviceList failed: {}",
                windows::core::Error::from_thread()
            );
        }
        list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let r = unsafe { GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, size) };
        if r != u32::MAX {
            list.truncate(r as usize);
            break;
        }
        // Device list changed between calls; retry.
    }
    let mut out: Vec<DeviceInfo> = list
        .iter()
        .filter_map(|d| {
            let kind = match d.dwType {
                RIM_TYPEKEYBOARD => DeviceKind::Keyboard,
                RIM_TYPEMOUSE => DeviceKind::Mouse,
                _ => return None,
            };
            describe(d.hDevice, kind)
        })
        .collect();
    out.sort_by(|a, b| (a.kind as u8, &a.id).cmp(&(b.kind as u8, &b.id)));
    Ok(out)
}

/// Register `hwnd` for background keyboard and mouse raw input.
///
/// Uses `RIDEV_INPUTSINK` (receive input while in the background) and
/// `RIDEV_DEVNOTIFY` (connect / disconnect notifications). Never uses
/// `RIDEV_NOLEGACY` or `RIDEV_CAPTUREMOUSE`, so normal input is untouched.
/// Registration is per process: the last registration for a usage wins.
pub fn register(hwnd: HWND) -> Result<()> {
    let flags = RIDEV_INPUTSINK | RIDEV_DEVNOTIFY;
    let devices = [
        // Generic Desktop page (0x01): mouse (0x02), keyboard (0x06).
        RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: flags,
            hwndTarget: hwnd,
        },
        RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: flags,
            hwndTarget: hwnd,
        },
    ];
    unsafe { RegisterRawInputDevices(&devices, std::mem::size_of::<RAWINPUTDEVICE>() as u32) }
        .context("RegisterRawInputDevices")
}

/// Undo [`register`].
pub fn unregister() {
    let remove = [
        RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        },
        RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        },
    ];
    let _ =
        unsafe { RegisterRawInputDevices(&remove, std::mem::size_of::<RAWINPUTDEVICE>() as u32) };
}

/// Persistent id for a raw input device handle, or `None` for injected /
/// synthetic input (null handle) and devices that vanished.
pub fn device_id(h: isize) -> Option<String> {
    if h == 0 {
        // Injected (SendInput), remote-desktop or some touchpad input.
        tracing::debug!("input with no device handle (injected/synthetic); ignored");
        return None;
    }
    device_path(HANDLE(h as _))
}

/// Translate a `WM_INPUT` packet (its `lParam`) into the originating device
/// handle and the activity kind. Only the *kind* of activity is extracted;
/// key identities are never read.
pub fn read_input(lparam: isize) -> Option<(isize, InputKind)> {
    let header = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let mut size = 0u32;
    let hraw = HRAWINPUT(lparam as _);
    unsafe { GetRawInputData(hraw, RID_INPUT, None, &mut size, header) };
    if size == 0 {
        return None;
    }
    // u64 storage gives the alignment RAWINPUT requires.
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    let r = unsafe {
        GetRawInputData(
            hraw,
            RID_INPUT,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            header,
        )
    };
    if r == u32::MAX || (r as usize) < std::mem::size_of::<RAWINPUTHEADER>() {
        return None;
    }
    let raw = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
    let kind = match RID_DEVICE_INFO_TYPE(raw.header.dwType) {
        RIM_TYPEKEYBOARD => {
            let kb = unsafe { raw.data.keyboard };
            if kb.Flags as u32 & RI_KEY_BREAK != 0 {
                return None; // key release
            }
            InputKind::KeyPress
        }
        RIM_TYPEMOUSE => {
            let m = unsafe { raw.data.mouse };
            let buttons = unsafe { m.Anonymous.Anonymous.usButtonFlags } as u32;
            const DOWN: u32 = RI_MOUSE_LEFT_BUTTON_DOWN
                | RI_MOUSE_RIGHT_BUTTON_DOWN
                | RI_MOUSE_MIDDLE_BUTTON_DOWN
                | RI_MOUSE_BUTTON_4_DOWN
                | RI_MOUSE_BUTTON_5_DOWN;
            if buttons & DOWN != 0 {
                InputKind::MouseButton
            } else if buttons & (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) != 0 {
                InputKind::MouseWheel
            } else if m.lLastX != 0 || m.lLastY != 0 {
                InputKind::MouseMove
            } else {
                return None; // button release or empty packet
            }
        }
        _ => return None,
    };
    Some((raw.header.hDevice.0 as isize, kind))
}

#[cfg(test)]
mod tests;
