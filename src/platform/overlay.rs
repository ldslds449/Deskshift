//! Large numbers shown for a moment on each screen, to tell them apart.
//!
//! The windows never take the focus and let clicks through.

use anyhow::{Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("DeskShift.Number");

/// What to show on the screen at this position (physical pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub number: String,
    pub name: String,
}

/// Show the labels for `time` on a thread of their own. Does nothing while
/// earlier ones are still visible.
pub fn show(labels: Vec<Label>, time: Duration) {
    static VISIBLE: AtomicBool = AtomicBool::new(false);
    if labels.is_empty() || VISIBLE.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = run(&labels, time) {
            tracing::warn!("Could not show the display numbers: {e:#}");
        }
        VISIBLE.store(false, Ordering::Release);
    });
}

/// Bottom left corner, like Windows does it.
fn place(l: &Label) -> (i32, i32, i32) {
    let short = l.width.min(l.height) as i32;
    let (size, margin) = (short * 3 / 10, short / 20);
    (l.x + margin, l.y + l.height as i32 - margin - size, size)
}

fn run(labels: &[Label], time: Duration) -> Result<()> {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Fails harmlessly if the class exists from an earlier time.
        RegisterClassExW(&wc);
        let mut windows = Vec::new();
        let mut result = Ok(());
        for l in labels {
            let (x, y, size) = place(l);
            // The text to draw is the caption: number, line break, name.
            let text = super::wide(&format!("{}\n{}", l.number, l.name));
            let created = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                CLASS,
                PCWSTR(text.as_ptr()),
                WS_POPUP,
                x,
                y,
                size,
                size,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .context("CreateWindowExW");
            match created {
                Ok(hwnd) => {
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    windows.push(hwnd);
                }
                Err(e) => result = Err(e),
            }
        }
        if !windows.is_empty() && SetTimer(None, 0, time.as_millis() as u32, None) != 0 {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                // The thread timer above has no window.
                if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                    let _ = KillTimer(None, msg.wParam.0);
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
        for hwnd in windows {
            let _ = DestroyWindow(hwnd);
        }
        result
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg != WM_PAINT {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut area = RECT::default();
        let _ = GetClientRect(hwnd, &mut area);
        let brush = CreateSolidBrush(COLORREF(0x0030_2018));
        FillRect(dc, &area, brush);
        let _ = DeleteObject(brush.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut buf = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let len = GetWindowTextW(hwnd, &mut buf) as usize;
        let mut lines = buf[..len].splitn(2, |&c| c == '\n' as u16);
        let size = area.bottom;
        let split = size * 3 / 4;
        let number = RECT {
            bottom: split,
            ..area
        };
        let name = RECT {
            top: split,
            left: size / 20,
            right: area.right - size / 20,
            ..area
        };
        // Mirrored screens share a label such as "1 | 2".
        let text = lines.next().unwrap_or_default();
        let height = if text.len() <= 2 {
            size * 7 / 10
        } else {
            size * 3 / 10
        };
        line(dc, text, number, height, 600);
        line(dc, lines.next().unwrap_or_default(), name, size / 10, 400);
        let _ = EndPaint(hwnd, &ps);
    }
    LRESULT(0)
}

/// Draw one centred line of text.
unsafe fn line(dc: HDC, text: &[u16], mut area: RECT, height: i32, weight: i32) {
    if text.is_empty() {
        return;
    }
    let mut font = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight,
        lfQuality: ANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (to, c) in font.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
        *to = c;
    }
    unsafe {
        let font = CreateFontIndirectW(&font);
        let old = SelectObject(dc, font.into());
        DrawTextW(
            dc,
            &mut text.to_vec(),
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_stay_inside_their_screen() {
        for (x, y, width, height) in [
            (-1920, 0, 1920, 1080),
            (0, 0, 2560, 1440),
            (2560, -400, 1080, 1920),
        ] {
            let l = Label {
                x,
                y,
                width,
                height,
                number: "1".into(),
                name: String::new(),
            };
            let (left, top, size) = place(&l);
            assert!(size > 100);
            assert!(left > x && left + size < x + width as i32);
            assert!(top > y && top + size < y + height as i32);
        }
    }
}
