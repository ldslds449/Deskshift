#![cfg(windows)]

#[test]
fn present_windows_devices_have_selectable_ids() {
    let devices = deskshift::input::win32::pnp_devices().unwrap();
    assert!(!devices.is_empty());
    assert!(
        devices
            .iter()
            .all(|(id, label)| id.starts_with("pnp:") && !label.is_empty())
    );
}
