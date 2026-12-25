//! Plug / unplug events blocked by the cooldown or the hold after resume.
use super::common::*;
use super::monitor::test_monitor;
use deskshift::config::{Config, Rule, RuleEvent};
use deskshift::display::{DisplayLayout, Projection};
use deskshift::input::InputKind;
use deskshift::rules::RuleEngine;
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::{Duration, Instant};

const KBD: &str = "kbd";

fn secs(t: Instant, s: u64) -> Instant {
    t + Duration::from_secs(s)
}

fn dock() -> (Config, Switcher<MockDisplay>, RuleEngine) {
    let mut c = config();
    set_cooldown(&mut c, 2000);
    let mut r = Rule::device("", RuleEvent::Connected, KBD, "Desk B");
    r.restore_on_unplug = true;
    c.rules.push(r);
    let s = Switcher::new(&c, kvm_display());
    let rules = RuleEngine::new(&c.rules, []);
    (c, s, rules)
}

fn kvm() -> (Switcher<MockDisplay>, RuleEngine) {
    let mut c = config();
    set_cooldown(&mut c, 2000);
    c.rules
        .push(Rule::device("", RuleEvent::Disconnected, KBD, "Desk B"));
    c.rules
        .push(Rule::device("", RuleEvent::Connected, KBD, "Desk A"));
    let s = Switcher::new(&c, kvm_display());
    (s, RuleEngine::new(&c.rules, [KBD.into()]))
}

#[test]
fn quick_replug_is_performed_after_the_cooldown() {
    let (mut s, mut rules) = kvm();
    let t = Instant::now();
    assert_eq!(s.on_rules(&rules.on_removal(KBD, t), t).len(), 1);
    assert_eq!(s.active_name(), Some("Desk B"));
    assert!(s.on_rules(&rules.on_arrival(KBD, t), t).is_empty());
    assert!(s.deferred_in(t).unwrap() > Duration::from_secs(1));
    // Too early: keeps waiting.
    assert_eq!(s.run_deferred(t), None);
    assert!(s.deferred_in(t).is_some());
    assert!(s.run_deferred(secs(t, 3)).is_some());
    assert_eq!(s.active_name(), Some("Desk A"));
    assert_eq!(s.deferred_in(secs(t, 3)), None);
}

#[test]
fn newer_choices_and_pause_cancel_a_waiting_event() {
    for manual in [true, false] {
        let (mut s, mut rules) = kvm();
        let t = Instant::now();
        s.on_rules(&rules.on_removal(KBD, t), t);
        s.on_rules(&rules.on_arrival(KBD, t), t);
        assert!(s.deferred_in(t).is_some());
        if manual {
            s.manual_switch("Desk B").unwrap();
        } else {
            s.engine_mut().set_paused(true);
        }
        assert_eq!(s.run_deferred(secs(t, 5)), None);
        assert_eq!(s.deferred_in(secs(t, 5)), None);
        assert_eq!(s.active_name(), Some("Desk B"));
    }
}

#[test]
fn second_device_of_the_same_desk_is_not_repeated() {
    let mut c = kvm_config(true, true);
    set_cooldown(&mut c, 2000);
    for d in ["kbd", "mouse"] {
        c.rules
            .push(Rule::device("", RuleEvent::Disconnected, d, "Laptop"));
    }
    let mut s = Switcher::new(&c, kvm_display());
    let mut rules = RuleEngine::new(&c.rules, ["kbd".into(), "mouse".into()]);
    let t = Instant::now();
    assert_eq!(s.on_rules(&rules.on_removal("kbd", t), t).len(), 1);
    assert!(s.on_rules(&rules.on_removal("mouse", t), t).is_empty());
    assert_eq!(s.deferred_in(t), None);
}

#[test]
fn restore_survives_usb_reenumeration_after_resume() {
    let (_, mut s, mut rules) = dock();
    let original = s.display_mut().current.clone();
    let t = Instant::now();
    s.on_rules(&rules.on_arrival(KBD, t), t);
    assert_ne!(s.display_mut().current, original);
    let wake = secs(t, 100);
    s.engine_mut().hold_until(secs(wake, 5));
    // The device disappears and comes back while switching is on hold.
    assert!(s.on_rules(&rules.on_removal(KBD, wake), wake).is_empty());
    assert!(s.deferred_in(wake).is_some());
    assert!(s.on_rules(&rules.on_arrival(KBD, wake), wake).is_empty());
    assert_eq!(s.deferred_in(wake), None);
    assert_ne!(s.display_mut().current, original);
    // A real unplug later still restores.
    let later = secs(wake, 60);
    assert_eq!(s.on_rules(&rules.on_removal(KBD, later), later).len(), 1);
    assert_eq!(s.display_mut().current, original);
}

#[test]
fn unplug_during_the_resume_hold_restores_afterwards() {
    let (_, mut s, mut rules) = dock();
    let original = s.display_mut().current.clone();
    let t = Instant::now();
    s.on_rules(&rules.on_arrival(KBD, t), t);
    s.engine_mut().hold_until(secs(t, 5));
    assert!(s.on_rules(&rules.on_removal(KBD, t), t).is_empty());
    assert!(matches!(
        s.run_deferred(secs(t, 6)),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.display_mut().current, original);
}

#[test]
fn device_that_left_again_does_not_switch_later() {
    let (_, mut s, mut rules) = dock();
    let t = Instant::now();
    s.engine_mut().hold_until(secs(t, 5));
    s.on_rules(&rules.on_arrival(KBD, t), t);
    assert!(s.deferred_in(t).is_some());
    s.on_rules(&rules.on_removal(KBD, t), t);
    assert_eq!(s.deferred_in(t), None);
}

#[test]
fn failed_inputs_put_the_layout_back() {
    use deskshift::config::MonitorInput;
    let mut c = config();
    let p = c.profile_mut_or_create("Desk B");
    p.allow_no_display = true;
    p.inputs = ["MON-B", "missing"]
        .map(|m| MonitorInput {
            monitor: m.into(),
            name: m.into(),
            input: DP1,
            off_again: false,
        })
        .into();
    let mut d = kvm_display();
    d.inputs.insert("MON-B".into(), HDMI1);
    let original = d.current.clone();
    let mut s = Switcher::new(&c, d);
    // "missing" isn't active, so the profile fails after MON-B was switched.
    assert!(matches!(
        s.manual_switch("Desk B"),
        Some(SwitchOutcome::Failed { .. })
    ));
    assert_eq!(s.display_mut().current, original);
    assert_eq!(s.display_mut().inputs["MON-B"], HDMI1);
    assert_eq!(s.active_name(), Some("Desk A"));
}

#[test]
fn projection_profile_is_left_when_the_display_changes() {
    let mut c = Config::default();
    c.profile_mut_or_create("TV").projection = Some(Projection::Extend);
    use_device(&mut c, KBD, "TV");
    set_cooldown(&mut c, 0);
    let mut d = kvm_display();
    d.current = DisplayLayout {
        monitors: vec![test_monitor("A", 0), test_monitor("B", 1920)],
    };
    let mut s = Switcher::new(&c, d);
    s.manual_switch("TV").unwrap();
    assert!(!s.redetect());
    s.reload(&c);
    assert_eq!(s.active_name(), Some("TV"));
    // Win+P to Duplicate: same monitors, now sharing one position.
    s.display_mut().current.monitors[1].x = 0;
    assert!(s.redetect());
    assert_eq!(s.active_name(), None);
    assert!(
        s.on_input(KBD, InputKind::KeyPress, Instant::now())
            .is_some()
    );
    assert!(!s.redetect());
}

#[test]
fn the_last_of_several_quick_changes_wins() {
    let (mut s, mut rules) = kvm();
    let t = Instant::now();
    // Unplug, plug, unplug: stay on the unplugged desk.
    s.on_rules(&rules.on_removal(KBD, t), t);
    s.on_rules(&rules.on_arrival(KBD, t), t);
    assert!(s.deferred_in(t).is_some());
    s.on_rules(&rules.on_removal(KBD, t), t);
    assert_eq!(s.deferred_in(t), None);
    assert_eq!(s.active_name(), Some("Desk B"));
    // A bounce during the resume hold ends where it started.
    s.engine_mut().hold_until(secs(t, 5));
    s.on_rules(&rules.on_arrival(KBD, t), t);
    assert!(s.deferred_in(t).is_some());
    s.on_rules(&rules.on_removal(KBD, t), t);
    assert_eq!(s.deferred_in(t), None);
}

#[test]
fn a_switch_during_the_wait_wins() {
    use deskshift::rules::RuleAction::Activate;
    let action = [Activate("Desk B".into())];
    let mut s = Switcher::new(&config(), kvm_display());
    let since = Instant::now();
    s.manual_switch("Desk A").unwrap();
    assert!(s.on_waited(since, &action, Instant::now()).is_empty());
    assert_eq!(s.active_name(), Some("Desk A"));
    let since = Instant::now();
    assert_eq!(s.on_waited(since, &action, Instant::now()).len(), 1);
    assert_eq!(s.active_name(), Some("Desk B"));
}
