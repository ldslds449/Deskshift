use super::*;

#[test]
fn embedded_icons_load() -> Result<()> {
    for size in [16, 20, 24, 32, 40, 48, 64] {
        let image = icon_image(size)?;
        assert_eq!(image.dimensions(), (size, size));
        assert_eq!(image.get_pixel(0, 0).0[3], 0);
        // Lanczos resampling can soften the center at tray sizes.
        assert!(image.get_pixel(size / 2, size / 2).0[3] >= 240, "{size}px");
    }
    for paused in [false, true] {
        let icon = make_icon(16, paused)?;
        unsafe { DestroyIcon(icon)? };
    }
    Ok(())
}

#[test]
fn icon_survives_a_taskbar_that_is_not_ready() -> Result<()> {
    // Adding fails without a valid window, as it does before Explorer is up.
    let mut tray = TrayIcon::new(HWND::default())?;
    assert!(!tray.is_added());
    assert!(tray.add().is_err());
    Ok(())
}

#[test]
fn ampersands_in_profile_names_are_shown() {
    let text = String::from_utf16(&menu_text("R&D\tCtrl+Alt+1")).unwrap();
    assert_eq!(text, "R&&D\tCtrl+Alt+1\0");
}
