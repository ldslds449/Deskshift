use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::HashMap};

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMatch {
    #[default]
    Exact,
    Physical(String),
    Model,
}

impl DeviceMatch {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Exact => "Exact device",
            Self::Physical(_) => "Same physical device",
            Self::Model => "Same model",
        }
    }
    pub fn is_exact(&self) -> bool {
        *self == Self::Exact
    }

    pub fn matches(&self, saved: &str, current: &str) -> bool {
        if saved.starts_with("pnp:") != current.starts_with("pnp:") {
            return false;
        }
        match self {
            Self::Exact => saved.eq_ignore_ascii_case(current),
            Self::Model => model(saved).is_some_and(|key| model(current).as_ref() == Some(&key)),
            Self::Physical(id) => {
                model(saved).is_some_and(|key| model(current).as_ref() == Some(&key))
                    && physical_id(current).as_ref() == Some(id)
            }
        }
    }
}

fn instance(path: &str) -> Option<String> {
    if let Some(id) = path.strip_prefix("pnp:") {
        return Some(id.to_ascii_lowercase());
    }
    let path = path.strip_prefix(r"\\?\")?;
    let id = path.split_once("#{").map_or(path, |(id, _)| id);
    Some(id.replace('#', "\\").to_ascii_lowercase())
}

fn hardware(id: &str) -> Option<String> {
    #[cfg(windows)]
    if id.contains("_vid&") {
        let (v, p) = super::win32::parse_vid_pid(id.split('\\').nth(1)?);
        return Some(format!("vid_{:04x}&pid_{:04x}", v?, p?));
    }
    let mut parts = id.split('\\').nth(1)?.split('&');
    let vendor = parts.next()?;
    let product = parts.next()?;
    let (v, p) = if vendor.starts_with("ven_") {
        ("ven_", "dev_")
    } else {
        ("vid_", "pid_")
    };
    for code in [vendor.strip_prefix(v)?, product.strip_prefix(p)?] {
        if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some(format!("{vendor}&{product}"))
}

pub fn model(path: &str) -> Option<String> {
    let id = instance(path)?;
    Some(format!("{}\\{}", id.split_once('\\')?.0, hardware(&id)?))
}

// Keep the identity until removal: Windows can no longer query a detached device.
thread_local! {
    static IDS: RefCell<HashMap<String, Option<String>>> = RefCell::default();
}

pub fn forget_identity(path: &str) {
    IDS.with_borrow_mut(|ids| ids.remove(&path.to_ascii_lowercase()));
}

pub fn physical_id(path: &str) -> Option<String> {
    let key = path.to_ascii_lowercase();
    if let Some(id) = IDS.with_borrow(|ids| ids.get(&key).cloned()) {
        return id;
    }
    let instance = instance(path)?;
    let hardware = hardware(&instance)?;
    #[cfg(windows)]
    let id = unique_node(&instance, &hardware).or_else(|| {
        if path.starts_with("pnp:") || !instance.starts_with("hid\\") {
            return None;
        }
        super::win32::hid_string(path, true).map(|serial| format!("{hardware}:{serial}"))
    });
    #[cfg(not(windows))]
    let id = None::<String>;
    IDS.with_borrow_mut(|ids| ids.insert(key, id.clone()));
    id
}

#[cfg(windows)]
fn unique_node(instance: &str, model: &str) -> Option<String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;
    let wide: Vec<_> = instance.encode_utf16().chain(Some(0)).collect();
    let mut node = 0;
    unsafe {
        if CM_Locate_DevNodeW(
            &mut node,
            windows::core::PCWSTR(wide.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        ) != CR_SUCCESS
        {
            return None;
        }
        // HID collections can inherit a serial from their USB parent, never from a hub.
        for _ in 0..8 {
            let mut buf = [0u16; 512];
            if CM_Get_Device_IDW(node, &mut buf, 0) != CR_SUCCESS {
                break;
            }
            let id = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0)?])
                .to_ascii_lowercase();
            if hardware(&id).as_deref() != Some(model) {
                break;
            }
            let mut caps = 0u32;
            let mut size = 4;
            if CM_Get_DevNode_Registry_PropertyW(
                node,
                CM_DRP_CAPABILITIES,
                None,
                Some((&raw mut caps).cast()),
                &mut size,
                0,
            ) == CR_SUCCESS
                && caps & CM_DEVCAP_UNIQUEID.0 != 0
            {
                return Some(id);
            }
            let child = node;
            if CM_Get_Parent(&mut node, child, 0) != CR_SUCCESS {
                break;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
