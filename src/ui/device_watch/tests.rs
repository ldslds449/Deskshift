use super::*;

#[test]
fn bursts_settle_then_confirm_once() {
    let mut schedule = Schedule::default();
    let now = Instant::now();
    schedule.changed(now, true);
    schedule.changed(now + Duration::from_millis(500), false);
    assert!(schedule.full);
    assert!(!schedule.due(now + Duration::from_millis(700)));
    assert!(schedule.due(now + Duration::from_millis(1200)));
    assert!(schedule.due(now + Duration::from_secs(3)));
    assert!(!schedule.due(now + Duration::from_secs(5)));
}

#[test]
fn display_only_changes_skip_usb_and_confirmation() {
    let mut schedule = Schedule::default();
    let now = Instant::now();
    schedule.changed(now, false);
    assert!(schedule.due(now + Duration::from_secs(1)));
    assert!(!schedule.full);
    assert!(schedule.next.is_none());
}
