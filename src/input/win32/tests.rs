use super::parse_vid_pid;

#[test]
fn usb_vid_pid() {
    let p =
        r"\\?\HID#VID_046D&PID_C52B&MI_00#8&2c1a0b5&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
    assert_eq!(parse_vid_pid(p), (Some(0x046D), Some(0xC52B)));
}

#[test]
fn bluetooth_vid_pid() {
    let p = r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0002046d_PID&b023#9&1#{378de44c}";
    assert_eq!(parse_vid_pid(p), (Some(0x046D), Some(0xB023)));
}

#[test]
fn no_vid_pid() {
    assert_eq!(
        parse_vid_pid(r"\\?\ACPI#PNP0303#4&1#{884b96c3}"),
        (None, None)
    );
}
