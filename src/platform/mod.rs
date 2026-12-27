//! Process-level Windows integration: the hidden message window,
//! single-instance guards, inter-process notifications, launch at startup
//! and file locations.

pub mod overlay;
mod startup_task;
pub mod window;

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, IsIconic, PostMessageW, RegisterWindowMessageW,
    SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
};
use windows::core::{PCWSTR, w};

/// Window class of the background (tray) process.
pub const SERVICE_CLASS: &str = "DeskShift.Service";
pub const WATCH_CLASS: &str = "DeskShift.SettingsDevices";
const ACTIVE_PREFIX: &str = "DeskShift.Active:";
const PAUSED_PREFIX: &str = "DeskShift.Paused:";
/// Set in the profile index of an activation request for the current profile.
const REAPPLY: usize = 1 << 31;
/// Window title of the settings window.
pub const SETTINGS_TITLE: &str = "DeskShift Settings";

/// Registered window message ids (`RegisterWindowMessageW`), shared by all
/// processes in the session.
#[derive(Clone, Copy, Debug)]
pub struct Messages {
    pub taskbar_created: u32,
    pub config_changed: u32,
    pub activate_profile: u32,
    pub status_changed: u32,
    pub hold: u32,
    pub set_paused: u32,
}

pub fn messages() -> Messages {
    static M: OnceLock<Messages> = OnceLock::new();
    *M.get_or_init(|| unsafe {
        Messages {
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            config_changed: RegisterWindowMessageW(w!("DeskShift.ConfigChanged")),
            activate_profile: RegisterWindowMessageW(w!("DeskShift.ActivateProfile")),
            status_changed: RegisterWindowMessageW(w!("DeskShift.StatusChanged")),
            hold: RegisterWindowMessageW(w!("DeskShift.Hold")),
            set_paused: RegisterWindowMessageW(w!("DeskShift.SetPaused")),
        }
    })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A named mutex held for the lifetime of the process.
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    /// Returns `Ok(None)` if another process already holds `name`.
    pub fn acquire(name: &str) -> Result<Option<Self>> {
        let n = wide(name);
        let h = unsafe { CreateMutexW(None, true, PCWSTR(n.as_ptr())) }.context("CreateMutexW")?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(h);
            }
            return Ok(None);
        }
        Ok(Some(Self(h)))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub const SERVICE_MUTEX: &str = "Local\\DeskShift.SingleInstance";
pub const SETTINGS_MUTEX: &str = "Local\\DeskShift.Settings";

fn find_service() -> Option<windows::Win32::Foundation::HWND> {
    let class = wide(SERVICE_CLASS);
    unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }.ok()
}

/// Is the background process running?
pub fn service_running() -> bool {
    find_service().is_some()
}

fn notify_status_changed() {
    let class = wide(WATCH_CLASS);
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) } {
        let _ =
            unsafe { PostMessageW(Some(hwnd), messages().status_changed, WPARAM(0), LPARAM(0)) };
    }
}

/// What the background process is doing, as shown in the settings window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServiceStatus {
    pub active: Option<String>,
    pub paused: bool,
}

pub fn service_status() -> Option<ServiceStatus> {
    read_status(find_service()?)
}

fn read_status(hwnd: windows::Win32::Foundation::HWND) -> Option<ServiceStatus> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
    let len = unsafe { GetWindowTextLengthW(hwnd) } as usize;
    let mut buf = vec![0; len + 2];
    let read = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    if read > len {
        return None;
    }
    let title = String::from_utf16(&buf[..read]).ok()?;
    let (name, paused) = match title.strip_prefix(ACTIVE_PREFIX) {
        Some(name) => (name, false),
        None => (title.strip_prefix(PAUSED_PREFIX)?, true),
    };
    let active = (!name.is_empty()).then(|| name.to_owned());
    Some(ServiceStatus { active, paused })
}

#[cfg(test)]
mod tests;

/// Ask the background process to run `profile`; `reapply` runs it even if
/// it is the current one.
pub fn activate_profile(
    index: usize,
    profile: &crate::config::Profile,
    reapply: bool,
) -> Result<()> {
    let h = find_service().context("DeskShift is not running. Start it first.")?;
    let msg = messages().activate_profile;
    anyhow::ensure!(msg != 0, "Could not register the activation message");
    let key = profile.activation_key()?;
    let index = index | if reapply { REAPPLY } else { 0 };
    unsafe { PostMessageW(Some(h), msg, WPARAM(index), LPARAM(key as isize)) }?;
    Ok(())
}

/// Ask the running background process to reload its configuration.
/// Silently does nothing if it isn't running.
pub fn notify_config_changed() {
    if let Some(h) = find_service() {
        let _ = unsafe { PostMessageW(Some(h), messages().config_changed, WPARAM(0), LPARAM(0)) };
    }
}

/// Ask the running background process to hold / release automatic
/// switching (e.g. while the settings window identifies devices).
pub fn notify_hold(hold: bool) {
    if let Some(h) = find_service() {
        let _ = unsafe { PostMessageW(Some(h), messages().hold, WPARAM(hold as usize), LPARAM(0)) };
    }
}

/// Pause / resume automatic switching in the running background process.
pub fn notify_paused(paused: bool) {
    if let Some(h) = find_service() {
        let _ = unsafe {
            PostMessageW(
                Some(h),
                messages().set_paused,
                WPARAM(paused as usize),
                LPARAM(0),
            )
        };
    }
}

/// Bring an existing window with this title to the foreground.
pub fn activate_window(title: &str) -> bool {
    let t = wide(title);
    match unsafe { FindWindowW(PCWSTR::null(), PCWSTR(t.as_ptr())) } {
        Ok(h) => unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            SetForegroundWindow(h).as_bool()
        },
        Err(_) => false,
    }
}

/// Ask the settings window (if open) to close, as if its X was clicked:
/// it still offers to save unsaved changes. Only a window owned by a
/// process running the same executable name as this one is touched.
pub fn close_settings_window() {
    let t = wide(SETTINGS_TITLE);
    let Ok(h) = (unsafe { FindWindowW(PCWSTR::null(), PCWSTR(t.as_ptr())) }) else {
        return;
    };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if pid == 0 || !same_exe_name(pid) {
        return;
    }
    let _ = unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Does process `pid` run an executable with the same file name as ours?
fn same_exe_name(pid: u32) -> bool {
    let Ok(ours) = std::env::current_exe() else {
        return false;
    };
    let Ok(proc) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            proc,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    unsafe {
        let _ = CloseHandle(proc);
    }
    if ok.is_err() {
        return false;
    }
    let theirs = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    match (theirs.file_name(), ours.file_name()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("DeskShift");
/// Where Settings > Apps > Startup records apps the user switched off.
const APPROVED_KEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

/// True if the user disabled DeskShift in Settings > Apps > Startup (or
/// Task Manager). The first byte of the value is odd when disabled.
fn disabled_by_user() -> bool {
    let mut buf = [0u8; 16];
    let mut size = buf.len() as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED_KEY,
            RUN_VALUE,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    rc == ERROR_SUCCESS && size > 0 && buf[0] & 1 == 1
}

/// Path of the tray executable (`deskshift.exe`) next to the running
/// binary, so the CLI also registers the tray app rather than itself.
pub fn tray_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating executable")?;
    let tray = exe.with_file_name("deskshift.exe");
    if !tray.exists() {
        bail!("{} not found", tray.display());
    }
    Ok(tray)
}

/// The command line in the `Run` key, if there is one.
fn run_entry() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (rc == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..end]))
}

fn delete_run_entry() -> Result<()> {
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
    // ERROR_FILE_NOT_FOUND (2): already absent.
    if rc != ERROR_SUCCESS && rc.0 != 2 {
        bail!("removing startup registry value failed: {rc:?}");
    }
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// How this copy of DeskShift starts when the user signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    Off,
    /// A scheduled task: right after sign-in.
    Task,
    /// The `Run` registry key, if tasks can't be used: with the other
    /// startup apps, some time after sign-in.
    RunKey,
}

pub fn startup() -> Startup {
    let Ok(exe) = tray_exe() else {
        return Startup::Off;
    };
    match startup_task::current() {
        Ok(Some((path, true))) if same_path(&path, &exe) => return Startup::Task,
        Ok(_) => {}
        Err(e) => tracing::warn!("startup task: {e:#}"),
    }
    let command = format!("\"{}\"", exe.display());
    if run_entry().is_some_and(|c| c.eq_ignore_ascii_case(&command)) && !disabled_by_user() {
        Startup::RunKey
    } else {
        Startup::Off
    }
}

pub fn startup_enabled() -> bool {
    startup() != Startup::Off
}

/// Start at sign-in or not. Turning it on takes over from other copies;
/// turning it off leaves those alone unless they no longer exist.
pub fn set_startup(enabled: bool) -> Result<()> {
    let exe = tray_exe()?;
    if !enabled {
        let ours = |path: &Path| same_path(path, &exe) || !path.exists();
        if run_entry().is_some_and(|c| ours(Path::new(c.trim_matches('"')))) {
            delete_run_entry()?;
        }
        if startup_task::current()?.is_some_and(|(path, _)| ours(&path)) {
            startup_task::remove()?;
        }
        return Ok(());
    }
    match startup_task::create(&exe) {
        // Not both: it would be started twice.
        Ok(()) => return delete_run_entry(),
        Err(e) => tracing::warn!("using the Run key instead of a task: {e:#}"),
    }
    let data = wide(&format!("\"{}\"", exe.display()));
    let rc = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if rc != ERROR_SUCCESS {
        bail!("writing startup registry value failed: {rc:?}");
    }
    // Clear a "disabled in Startup apps" marker so enabling here wins.
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, RUN_VALUE) };
    Ok(())
}

/// `%LOCALAPPDATA%\DeskShift`
pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("DeskShift")
}

/// Log to `%LOCALAPPDATA%\DeskShift\deskshift.log` (truncated when larger
/// than 1 MiB at startup). Used by the console-less processes.
pub fn init_file_logging(file_name: &str) {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(file_name);
    let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(&path);
    let filter = std::env::var("DESKSHIFT_LOG").unwrap_or_else(|_| "info".into());
    let builder = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false)
        .with_ansi(false);
    match file {
        Ok(f) => builder.with_writer(std::sync::Mutex::new(f)).init(),
        Err(_) => builder.with_writer(std::io::sink).init(),
    }
}
