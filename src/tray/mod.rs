//! Native notification-area (system tray) icon and popup menu.

use crate::platform::window::WM_TRAY;
use anyhow::{Result, bail};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HGDIOBJ};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

const ICON_ID: u32 = 1;

/// One entry of the tray popup menu.
pub enum MenuItem {
    /// Disabled informational line.
    Label(String),
    Item {
        id: u32,
        text: String,
        checked: bool,
        radio: bool,
        enabled: bool,
    },
    Separator,
}

impl MenuItem {
    pub fn item(id: u32, text: impl Into<String>) -> Self {
        MenuItem::Item {
            id,
            text: text.into(),
            checked: false,
            radio: false,
            enabled: true,
        }
    }
    pub fn check(id: u32, text: impl Into<String>, checked: bool) -> Self {
        MenuItem::Item {
            id,
            text: text.into(),
            checked,
            radio: false,
            enabled: true,
        }
    }
    pub fn radio(id: u32, text: impl Into<String>, checked: bool, enabled: bool) -> Self {
        MenuItem::Item {
            id,
            text: text.into(),
            checked,
            radio: true,
            enabled,
        }
    }
}

/// Menu text as UTF-16. A single `&` would underline the next letter.
fn menu_text(text: &str) -> Vec<u16> {
    text.replace('&', "&&")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let max = dst.len() - 1;
    let mut n = 0;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16()).take(max) {
        *d = c;
        n += 1;
    }
    dst[n] = 0;
}

pub fn icon_image(size: u32) -> Result<image::RgbaImage> {
    let icon = image::load_from_memory_with_format(
        include_bytes!("../../assets/deskshift.ico"),
        image::ImageFormat::Ico,
    )?;
    Ok(icon
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .into_rgba8())
}

fn make_icon(size: i32, paused: bool) -> Result<HICON> {
    let s = size.max(16) as usize;
    let mut px = icon_image(s as u32)?;
    // Win32 expects premultiplied BGRA. Keep the paused state grey.
    for pixel in px.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let premul = |v: u8| ((v as u16 * a as u16 + 127) / 255) as u8;
        let [r, g, b] = if paused { [145; 3] } else { [r, g, b] };
        pixel.0 = [premul(b), premul(g), premul(r), a];
    }
    unsafe {
        let color = CreateBitmap(s as i32, s as i32, 1, 32, Some(px.as_ptr().cast()));
        let mask_bits = vec![0u8; s.div_ceil(16) * 2 * s];
        let mask = CreateBitmap(s as i32, s as i32, 1, 1, Some(mask_bits.as_ptr().cast()));
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        Ok(icon?)
    }
}

/// The DeskShift tray icon. Removed from the notification area on drop.
pub struct TrayIcon {
    hwnd: HWND,
    normal: HICON,
    paused: HICON,
    tooltip: String,
    is_paused: bool,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let mut t = Self {
            hwnd,
            normal: make_icon(size, false)?,
            paused: make_icon(size, true)?,
            tooltip: "DeskShift".into(),
            is_paused: false,
            added: false,
        };
        // At sign-in the taskbar may not be ready yet. Keep the icon so it
        // can be added later.
        if let Err(e) = t.add() {
            tracing::warn!("tray icon not added yet: {e:#}");
        }
        Ok(t)
    }

    pub fn is_added(&self) -> bool {
        self.added
    }

    fn base(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn fill(&self, d: &mut NOTIFYICONDATAW) {
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = if self.is_paused {
            self.paused
        } else {
            self.normal
        };
        copy_wide(&mut d.szTip, &self.tooltip);
    }

    /// (Re-)add the icon, e.g. after Explorer restarted (`TaskbarCreated`).
    pub fn add(&mut self) -> Result<()> {
        self.added = false;
        let mut d = self.base();
        self.fill(&mut d);
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                // Already present (e.g. duplicate TaskbarCreated): modify.
                if !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                    bail!("Shell_NotifyIcon(NIM_ADD) failed");
                }
            }
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
        self.added = true;
        Ok(())
    }

    pub fn update(&mut self, tooltip: &str, paused: bool) {
        if tooltip == self.tooltip && paused == self.is_paused {
            return;
        }
        self.tooltip = tooltip.to_string();
        self.is_paused = paused;
        let mut d = self.base();
        self.fill(&mut d);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    /// Show a balloon / toast notification.
    pub fn notify(&self, title: &str, text: &str, error: bool) {
        let mut d = self.base();
        d.uFlags = NIF_INFO;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        d.dwInfoFlags = if error { NIIF_ERROR } else { NIIF_INFO };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    /// Show `items` as a popup menu at the cursor and return the chosen id.
    pub fn show_menu(&self, items: &[MenuItem]) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for item in items {
                let _ = match item {
                    MenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                    MenuItem::Label(text) => {
                        let w = menu_text(text);
                        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(w.as_ptr()))
                    }
                    MenuItem::Item {
                        id,
                        text,
                        checked,
                        radio,
                        enabled,
                    } => {
                        let w = menu_text(text);
                        let mut flags = MF_STRING;
                        if *checked {
                            flags |= MF_CHECKED;
                        }
                        if !*enabled {
                            flags |= MF_GRAYED;
                        }
                        let r = AppendMenuW(menu, flags, *id as usize, PCWSTR(w.as_ptr()));
                        if *radio && *checked {
                            let _ = CheckMenuRadioItem(menu, *id, *id, *id, MF_BYCOMMAND.0);
                        }
                        r
                    }
                };
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // Required so the menu closes when the user clicks elsewhere.
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                None,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            (cmd.0 != 0).then_some(cmd.0 as u32)
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let d = self.base();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            let _ = DestroyIcon(self.normal);
            let _ = DestroyIcon(self.paused);
        }
    }
}

#[cfg(test)]
mod tests;
