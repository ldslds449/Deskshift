//! Devices that are already plugged in when DeskShift starts.
use super::common::*;
use deskshift::config::{Config, Rule, RuleEvent};
use deskshift::display::DisplayController;
use deskshift::rules::RuleEngine;
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::{Duration, Instant};

const DOCK: &str = "dock";
const MOUSE: &str = "mouse";

/// Starts on Desk A's layout with both devices connected.
fn start(rules: &[(&str, &str, bool)]) -> (Config, Switcher<MockDisplay>, RuleEngine) {
    let mut c = config();
    for (device, profile, restore) in rules {
        let mut r = Rule::device("", RuleEvent::Connected, device, profile);
        r.at_startup = true;
        r.restore_on_unplug = *restore;
        c.rules.push(r);
    }
    let s = Switcher::new(&c, kvm_display());
    assert_eq!(s.active_name(), Some("Desk A"));
    let e = RuleEngine::new(&c.rules, [DOCK.into(), MOUSE.into()]);
    (c, s, e)
}

fn check(s: &mut Switcher<MockDisplay>, e: &mut RuleEngine) -> Option<SwitchOutcome> {
    let now = Instant::now();
    s.on_startup(&e.startup(now), now)
}

#[test]
fn switches_and_restores_on_unplug() {
    let (_, mut s, mut e) = start(&[(DOCK, "Desk B", true)]);
    let before = s.display_mut().current_layout().unwrap();
    assert!(matches!(
        check(&mut s, &mut e),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.active_name(), Some("Desk B"));
    let now = Instant::now();
    s.on_rules(&e.on_removal(DOCK, now), now);
    assert_eq!(s.active_name(), Some("Desk A"));
    assert_eq!(s.display_mut().current, before);
}

#[test]
fn highest_profile_wins_even_if_already_active() {
    let (_, mut s, mut e) = start(&[(MOUSE, "Desk B", false), (DOCK, "Desk A", false)]);
    assert_eq!(check(&mut s, &mut e), None);
    assert_eq!(s.active_name(), Some("Desk A"));
}

#[test]
fn active_profile_is_neither_applied_again_nor_restored() {
    let (_, mut s, mut e) = start(&[(DOCK, "Desk A", true)]);
    assert_eq!(check(&mut s, &mut e), None);
    let now = Instant::now();
    assert!(s.on_rules(&e.on_removal(DOCK, now), now).is_empty());
    assert!(s.display_mut().applied.is_empty());
}

#[test]
fn pause_and_newer_switches_win() {
    let (_, mut s, mut e) = start(&[(DOCK, "Desk B", false)]);
    s.engine_mut().set_paused(true);
    assert_eq!(check(&mut s, &mut e), None);
    s.engine_mut().set_paused(false);
    assert_eq!(s.deferred_in(Instant::now()), None);

    let (_, mut s, mut e) = start(&[(DOCK, "Desk B", false)]);
    s.manual_switch("Desk A").unwrap();
    assert_eq!(check(&mut s, &mut e), None);
    assert_eq!(s.active_name(), Some("Desk A"));
}

#[test]
fn waits_for_the_hold_after_resume() {
    let (_, mut s, mut e) = start(&[(DOCK, "Desk B", false)]);
    let now = Instant::now();
    s.engine_mut().hold_until(now + Duration::from_secs(5));
    assert_eq!(s.on_startup(&e.startup(now), now), None);
    assert!(s.run_deferred(now + Duration::from_secs(6)).is_some());
    assert_eq!(s.active_name(), Some("Desk B"));
}

#[test]
fn a_missing_device_switches_and_restores_on_reconnect() {
    let mut c = config();
    let mut r = Rule::device("", RuleEvent::Disconnected, DOCK, "Desk B");
    r.at_startup = true;
    r.restore_on_replug = true;
    c.rules.push(r);
    let mut s = Switcher::new(&c, kvm_display());
    let mut e = RuleEngine::new(&c.rules, [MOUSE.into()]);
    let now = Instant::now();
    assert!(matches!(
        s.on_startup(&e.startup_missing(now), now),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.active_name(), Some("Desk B"));
    let now = Instant::now();
    s.on_rules(&e.on_arrival(DOCK, now), now);
    assert_eq!(s.active_name(), Some("Desk A"));

    // A switch since the start is newer.
    let mut s = Switcher::new(&c, kvm_display());
    let mut e = RuleEngine::new(&c.rules, [MOUSE.into()]);
    s.manual_switch("Desk A").unwrap();
    let now = Instant::now();
    assert_eq!(s.on_startup(&e.startup_missing(now), now), None);
}
