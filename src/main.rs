//! DeskShift tray application (no console window).
//!
//! `deskshift.exe`                 run in the system tray
//! `deskshift.exe --settings`      open the settings window
//! `deskshift.exe --activate <name>` switch to a profile in the running tray app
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
#[derive(Debug, Default, PartialEq)]
struct Args {
    config: Option<std::path::PathBuf>,
    settings: bool,
    /// The profile to switch to; empty if its name is missing.
    activate: Option<String>,
}

#[cfg(windows)]
fn parse(args: impl Iterator<Item = String>) -> Args {
    let mut out = Args::default();
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--settings" => out.settings = true,
            "--config" => out.config = args.next().map(Into::into).or(out.config),
            "--activate" => {
                let name = args.next_if(|n| !n.starts_with("--"));
                out.activate = Some(name.unwrap_or_default());
            }
            _ => {}
        }
    }
    out
}

#[cfg(windows)]
fn main() {
    use deskshift::config::Config;
    use deskshift::platform;

    let args = parse(std::env::args().skip(1));
    let config = args.config.unwrap_or_else(Config::default_path);
    if let Some(name) = args.activate {
        // The tray app does the work and writes the log.
        if let Err(e) = deskshift::service::activate(&config, &name) {
            show_error(&format!("{e:#}"));
            std::process::exit(1);
        }
        return;
    }
    let settings = args.settings;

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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let parse = |a: &[&str]| parse(a.iter().map(|s| s.to_string()));
        assert_eq!(parse(&[]), Args::default());
        assert!(parse(&["--settings"]).settings);
        for args in [
            ["--activate", "Desk A", "--config", "c.toml"],
            ["--config", "c.toml", "--activate", "Desk A"],
        ] {
            let args = parse(&args);
            assert_eq!(args.activate.as_deref(), Some("Desk A"));
            assert_eq!(args.config, Some("c.toml".into()));
        }
        // Without a name this must not start the tray app.
        for args in [&["--activate"][..], &["--activate", "--config", "c.toml"]] {
            assert_eq!(parse(args).activate.as_deref(), Some(""));
        }
    }
}
