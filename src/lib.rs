//! DeskShift: switch display configurations based on which physical
//! keyboard or mouse is being used.
//!
//! Windows-specific code is isolated in `input::win32` and
//! `display::win32`; everything else is platform-independent and unit
//! tested.

/// The version and the commit it was built from.
pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match env!("DESKSHIFT_BUILD") {
        "" => version.to_owned(),
        build => format!("{version} ({build})"),
    }
}

pub mod audio;
pub mod config;
pub mod display;
pub mod input;
#[cfg(windows)]
pub mod platform;
pub mod profile;
pub mod rules;
#[cfg(windows)]
pub mod service;
pub mod switching;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod ui;
