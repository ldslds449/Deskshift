use super::{MonitorLayout, Rational};
pub(crate) fn test_monitor(path: &str, x: i32) -> MonitorLayout {
    MonitorLayout {
        name: path.to_string(),
        device_path: path.to_string(),
        adapter_path: String::new(),
        source_id: 0,
        width: 1920,
        height: 1080,
        x,
        y: 0,
        rotation: 0,
        refresh: Rational { num: 60, den: 1 },
        scaling: 1,
        scanline_ordering: 1,
        pixel_format: 4,
        scale: None,
        mirrors: None,
        timing: None,
    }
}
