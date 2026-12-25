use super::*;

#[test]
fn placement_stops_after_settling_and_restarts_on_display_change() {
    let mut placement = Placement::default();
    let frame = eframe::Frame::_new_kittest();
    let ctx = egui::Context::default();
    placement.check(&ctx, &frame);
    assert!(placement.settle.is_some());
    placement.settle = Some(Instant::now());
    placement.check(&ctx, &frame);
    placement.check(&ctx, &frame);
    assert!(placement.settle.is_none());
    placement.invalidate();
    placement.check(&ctx, &frame);
    assert!(placement.settle.is_some());
}

#[test]
fn fits_after_display_changes() {
    assert_eq!(fit(1920, 860, 680, 0, 1280), (420, 860));
    assert_eq!(fit(-2000, 20, 680, -1280, 0), (-1280, 680));
    assert_eq!(fit(300, 900, 680, 40, 640), (40, 600));
    assert_eq!(fit(100, 860, 680, 0, 1280), (100, 860));
}
