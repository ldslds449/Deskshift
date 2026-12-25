use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::WindowsAndMessaging::*,
};

pub const MIN_SIZE: [f32; 2] = [680.0, 440.0];

#[derive(Default)]
pub struct Placement {
    viewport: Option<(Option<egui::Rect>, f32, bool)>,
    settle: Option<Instant>,
    previous: Option<(RECT, f32)>,
}

fn fit(start: i32, size: i32, minimum: i32, low: i32, high: i32) -> (i32, i32) {
    let size = size.max(minimum).min(high - low);
    (start.clamp(low, high - size), size)
}

impl Placement {
    pub fn invalidate(&mut self) {
        self.viewport = None;
    }

    pub fn check(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let now = Instant::now();
        let scale = ctx.pixels_per_point();
        let viewport = ctx.input(|i| {
            let v = i.viewport();
            (
                v.outer_rect,
                scale,
                v.minimized == Some(true) || v.maximized == Some(true),
            )
        });
        let immediate = self.viewport.is_none();
        if self.viewport.replace(viewport) != Some(viewport) {
            // Windows can finish moving the window after WM_DISPLAYCHANGE.
            self.settle = Some(now + Duration::from_millis(350));
        }
        if let Some(at) = self.settle {
            if now < at {
                ctx.request_repaint_after(at - now);
                if !immediate {
                    return;
                }
            } else {
                self.settle = None;
            }
        } else {
            return;
        }
        let Ok(handle) = frame.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(win.hwnd.get() as _);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut outer = RECT::default();
        let mut client = RECT::default();
        // The frame owns this HWND throughout the callback.
        unsafe {
            if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                self.previous = None;
                return;
            }
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool()
                || GetWindowRect(hwnd, &mut outer).is_err()
                || GetClientRect(hwnd, &mut client).is_err()
            {
                return;
            }
        }
        let work = info.rcWork;
        let width = outer.right - outer.left;
        let height = outer.bottom - outer.top;
        let border = width - client.right;
        let caption = height - client.bottom;
        let available = egui::vec2(
            (work.right - work.left - border) as f32,
            (work.bottom - work.top - caption) as f32,
        );
        if available.min_elem() <= 0.0 {
            return;
        }
        let min = egui::Vec2::from(MIN_SIZE).min(available / scale);
        let changed = self.previous.replace((work, scale)) != Some((work, scale));
        if changed {
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min));
        }
        let (x, w) = fit(
            outer.left,
            width,
            (min.x * scale).round() as i32 + border,
            work.left,
            work.right,
        );
        let (y, h) = fit(
            outer.top,
            height,
            (min.y * scale).round() as i32 + caption,
            work.top,
            work.bottom,
        );
        // Allow intentional overlap across displays while the title bar is reachable.
        let reachable = outer.top >= work.top
            && outer.top + caption <= work.bottom
            && outer.right.min(work.right) - outer.left.max(work.left) >= 100;
        if (w, h) == (width, height)
            && ((!changed && reachable) || (x, y) == (outer.left, outer.top))
        {
            return;
        }
        if let Err(err) =
            unsafe { SetWindowPos(hwnd, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER) }
        {
            tracing::warn!("Cannot reposition settings window: {err}");
        }
    }
}

#[cfg(test)]
mod tests;
