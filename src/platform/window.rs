//! Hidden top-level window + message loop.
//!
//! A (never shown) top-level window is used instead of a message-only
//! window because only top-level windows receive broadcast messages:
//! `WM_DISPLAYCHANGE`, `WM_POWERBROADCAST` and the shell's
//! `TaskbarCreated`. Raw input, timers, hotkeys and tray callbacks are
//! delivered to the same window.

use crate::input::{InputKind, win32 as raw};
use anyhow::{Context, Result};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Message id used for tray icon callbacks.
pub const WM_TRAY: u32 = WM_APP + 1;

/// Events delivered to the handler.
#[derive(Debug, Clone)]
pub enum Event {
    Input {
        device: Rc<str>,
        kind: InputKind,
    },
    DeviceArrived(Rc<str>),
    DevicesChanged,
    DeviceRemoved(Rc<str>),
    Timer(usize),
    Hotkey(i32),
    /// `WM_DISPLAYCHANGE`: resolution or monitor topology changed.
    DisplayChanged,
    /// System is about to sleep.
    Suspending,
    /// System resumed from sleep / hibernation.
    Resumed,
    /// Tray icon notification (`LOWORD(lParam)` with NOTIFYICON_VERSION_4),
    /// with the anchor point in screen coordinates.
    Tray {
        event: u32,
        x: i32,
        y: i32,
    },
    /// Explorer restarted; tray icons must be re-added.
    TaskbarCreated,
    /// Another DeskShift process asked us to reload the configuration.
    ConfigChanged,
    StatusChanged,
    WorkAreaChanged,
    /// Profile index, activation key, and whether to run it even if current.
    ActivateProfile(usize, usize, bool),
    /// Another DeskShift process asks to hold (true) / release (false)
    /// automatic switching.
    Hold(bool),
    /// The settings window pauses (true) / resumes (false) automatic switching.
    SetPaused(bool),
    /// `WM_CLOSE` / `WM_ENDSESSION`.
    Close,
}

pub enum Flow {
    Continue,
    Quit,
}

pub struct WindowOptions {
    /// Window class name; other processes locate us with `FindWindowW`.
    pub class_name: &'static str,
    /// Register for keyboard / mouse raw input.
    pub raw_input: bool,
}

type Handler = Box<dyn FnMut(&MessageWindow, Event) -> Flow>;

struct State {
    handler: RefCell<Handler>,
    /// Events that arrived while the handler was running.
    pending: RefCell<VecDeque<Event>>,
    /// Device handle → persistent id. Handles are only valid while the
    /// device is attached, so the cache is updated on arrival / removal.
    names: RefCell<HashMap<isize, Option<Rc<str>>>>,
    window: MessageWindow,
    msgs: super::Messages,
}

/// Handle to the hidden window. Only usable on the thread that created it.
#[derive(Clone, Copy)]
pub struct MessageWindow {
    hwnd: HWND,
}

impl MessageWindow {
    /// The hidden service caption is readable across processes without blocking its message loop.
    pub fn publish_status(&self, active: Option<&str>, paused: bool) {
        let prefix = if paused {
            super::PAUSED_PREFIX
        } else {
            super::ACTIVE_PREFIX
        };
        let title = super::wide(&format!("{prefix}{}", active.unwrap_or_default()));
        if let Err(e) = unsafe { SetWindowTextW(self.hwnd, PCWSTR(title.as_ptr())) } {
            tracing::warn!("Could not publish the status: {e}");
        } else {
            super::notify_status_changed();
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_timer(&self, id: usize, ms: u32) {
        unsafe { SetTimer(Some(self.hwnd), id, ms, None) };
    }

    pub fn kill_timer(&self, id: usize) {
        let _ = unsafe { KillTimer(Some(self.hwnd), id) };
    }

    pub fn register_hotkey(&self, id: i32, modifiers: HOT_KEY_MODIFIERS, vk: u32) -> Result<()> {
        unsafe { RegisterHotKey(Some(self.hwnd), id, modifiers, vk) }.context("RegisterHotKey")
    }

    pub fn unregister_hotkey(&self, id: i32) {
        let _ = unsafe { UnregisterHotKey(Some(self.hwnd), id) };
    }
}

fn lookup(state: &State, h: isize) -> Option<Rc<str>> {
    if h == 0 {
        return raw::device_id(0).map(Rc::from); // logs + None
    }
    state
        .names
        .borrow_mut()
        .entry(h)
        .or_insert_with(|| raw::device_id(h).map(Rc::from))
        .clone()
}

/// Must `ev` still be handled if it arrives while the handler is busy?
/// Input and clicks would be stale by then, and timers fire again.
fn keep_when_busy(ev: &Event) -> bool {
    !matches!(
        ev,
        Event::Input { .. } | Event::Hotkey(_) | Event::Timer(_) | Event::Tray { .. }
    )
}

fn dispatch(state: &State, ev: Event) {
    // Guard against re-entrancy (messages pumped while SetDisplayConfig or
    // the tray menu runs inside the handler). State changes wait until the
    // handler returns: losing an unplug would make the next plug look like
    // a duplicate.
    let Ok(mut h) = state.handler.try_borrow_mut() else {
        if keep_when_busy(&ev) {
            state.pending.borrow_mut().push_back(ev);
        } else {
            tracing::trace!(?ev, "re-entrant event dropped");
        }
        return;
    };
    let mut next = Some(ev);
    while let Some(ev) = next {
        if let Flow::Quit = h(&state.window, ev) {
            unsafe { PostQuitMessage(0) };
            return;
        }
        next = state.pending.borrow_mut().pop_front();
    }
}

fn loword(v: usize) -> u32 {
    (v & 0xffff) as u32
}

fn signed_words(v: usize) -> (i32, i32) {
    (
        (v & 0xffff) as u16 as i16 as i32,
        ((v >> 16) & 0xffff) as u16 as i16 as i32,
    )
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const State;
    let Some(state) = (unsafe { ptr.as_ref() }) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    match msg {
        WM_INPUT => {
            if let Some((h, kind)) = raw::read_input(lparam.0)
                && let Some(device) = lookup(state, h)
            {
                dispatch(state, Event::Input { device, kind });
            }
            // DefWindowProc performs required raw-input cleanup.
        }
        WM_DEVICECHANGE if wparam.0 == DBT_DEVNODES_CHANGED as usize => {
            dispatch(state, Event::DevicesChanged);
        }
        WM_INPUT_DEVICE_CHANGE => {
            let h = lparam.0;
            if wparam.0 as u32 == GIDC_ARRIVAL {
                state.names.borrow_mut().remove(&h);
                if let Some(id) = lookup(state, h) {
                    dispatch(state, Event::DeviceArrived(id));
                }
            } else if wparam.0 as u32 == GIDC_REMOVAL {
                let id = state.names.borrow_mut().remove(&h).flatten();
                if let Some(id) = id {
                    dispatch(state, Event::DeviceRemoved(id));
                }
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            dispatch(state, Event::Timer(wparam.0));
            return LRESULT(0);
        }
        WM_HOTKEY => {
            dispatch(state, Event::Hotkey(wparam.0 as i32));
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => dispatch(state, Event::DisplayChanged),
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
            dispatch(state, Event::WorkAreaChanged)
        }
        WM_POWERBROADCAST => {
            match wparam.0 as u32 {
                PBT_APMSUSPEND => dispatch(state, Event::Suspending),
                PBT_APMRESUMEAUTOMATIC => dispatch(state, Event::Resumed),
                _ => {}
            }
            return LRESULT(1);
        }
        WM_TRAY => {
            let (x, y) = signed_words(wparam.0);
            dispatch(
                state,
                Event::Tray {
                    event: loword(lparam.0 as usize),
                    x,
                    y,
                },
            );
            return LRESULT(0);
        }
        WM_CLOSE => {
            dispatch(state, Event::Close);
            return LRESULT(0);
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            dispatch(state, Event::Close);
            return LRESULT(0);
        }
        m if m != 0 && m == state.msgs.taskbar_created => dispatch(state, Event::TaskbarCreated),
        m if m != 0 && m == state.msgs.status_changed => {
            dispatch(state, Event::StatusChanged);
            return LRESULT(0);
        }
        m if m != 0 && m == state.msgs.config_changed => {
            dispatch(state, Event::ConfigChanged);
            return LRESULT(0);
        }
        m if m != 0 && m == state.msgs.activate_profile => {
            let (index, reapply) = (wparam.0 & !super::REAPPLY, wparam.0 & super::REAPPLY != 0);
            dispatch(
                state,
                Event::ActivateProfile(index, lparam.0 as usize, reapply),
            );
            return LRESULT(0);
        }
        m if m != 0 && m == state.msgs.hold => {
            dispatch(state, Event::Hold(wparam.0 != 0));
            return LRESULT(0);
        }
        m if m != 0 && m == state.msgs.set_paused => {
            dispatch(state, Event::SetPaused(wparam.0 != 0));
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Create the hidden window and run the message loop on the current thread
/// until the handler returns [`Flow::Quit`].
///
/// `setup` runs once before the loop (e.g. to add a tray icon or hotkeys).
pub fn run_message_loop(
    opts: WindowOptions,
    setup: impl FnOnce(&MessageWindow) -> Result<()>,
    handler: impl FnMut(&MessageWindow, Event) -> Flow + 'static,
) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class: Vec<u16> = opts.class_name.encode_utf16().chain(Some(0)).collect();
        let class_name = PCWSTR(class.as_ptr());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // Re-registration fails harmlessly if the class already exists.
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("DeskShift"),
            WS_POPUP, // never shown (no WS_VISIBLE)
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .context("CreateWindowExW")?;

        let window = MessageWindow { hwnd };
        let state = Box::new(State {
            handler: RefCell::new(Box::new(handler)),
            pending: RefCell::default(),
            names: RefCell::new(HashMap::new()),
            window,
            msgs: super::messages(),
        });
        let state_ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

        let result = (if opts.raw_input {
            raw::register(hwnd)
        } else {
            Ok(())
        })
        .and_then(|_| setup(&window))
        .map(|_| {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });

        if opts.raw_input {
            raw::unregister();
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        if opts.class_name == super::SERVICE_CLASS {
            super::notify_status_changed();
        }
        drop(Box::from_raw(state_ptr));
        result
    }
}

#[cfg(test)]
mod tests;
