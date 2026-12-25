use super::{
    ServiceStatus, read_status,
    window::{Flow, WindowOptions, run_message_loop},
};

#[test]
fn status_follows_service_changes() {
    run_message_loop(
        WindowOptions {
            class_name: "DeskShift.TestStatus",
            raw_input: false,
        },
        |window| {
            assert_eq!(read_status(window.hwnd()), None);
            for name in [Some("Desk A"), Some("工作桌 🖥"), None] {
                for paused in [false, true] {
                    window.publish_status(name, paused);
                    let active = name.map(str::to_owned);
                    assert_eq!(
                        read_status(window.hwnd()),
                        Some(ServiceStatus { active, paused })
                    );
                }
            }
            unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) };
            Ok(())
        },
        |_, _| Flow::Continue,
    )
    .unwrap();
}
