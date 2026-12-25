//! DeskShift tray application (no console window).
//!
//! `deskshift.exe`                 run in the system tray
//! `deskshift.exe --settings`      open the settings window
//! `--config <file>`               use a non-default configuration file
//!
//! The command-line tool is `deskshift-cli.exe`.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("DeskShift only runs on Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    use deskshift::config::Config;
    use deskshift::platform;

    let mut config = Config::default_path();
    let mut settings = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--settings" => settings = true,
            "--config" => {
                if let Some(p) = args.next() {
                    config = p.into();
                }
            }
            _ => {}
        }
    }

    platform::init_file_logging(if settings {
        "settings.log"
    } else {
        "deskshift.log"
    });
    let result = if settings {
        deskshift::ui::run(config)
    } else {
        deskshift::service::run(config)
    };
    if let Err(e) = result {
        tracing::error!("{e:#}");
        show_error(&format!("{e:#}"));
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn show_error(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{PCWSTR, w};
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("DeskShift"),
            MB_OK | MB_ICONERROR,
        );
    }
}
