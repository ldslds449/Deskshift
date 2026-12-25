//! Switching the input of a display that is off turns it on first.

use super::common::*;
use super::monitor::test_monitor;
use deskshift::config::{Config, MonitorInput, Rule, RuleEvent};
use deskshift::display::DisplayLayout;
use deskshift::rules::RuleAction::{Activate, Restore, Temporary};
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::Instant;

/// "Give" turns MON-B off and switches its input. MON-A is on, MON-B is off.
fn give(off_again: bool) -> (Config, MockDisplay) {
    let mut c = Config::default();
    let p = c.profile_mut_or_create("Give");
    p.display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0)],
    });
    p.inputs = vec![MonitorInput {
        monitor: "MON-B".into(),
        name: "B".into(),
        input: DP1,
        off_again,
    }];
    let mut d = kvm_display();
    d.off.push(test_monitor("MON-B", 0));
    for m in ["MON-A", "MON-B"] {
        c.set_home_input(m, m, HDMI1);
        d.inputs.insert(m.into(), HDMI1);
    }
    set_cooldown(&mut c, 0);
    (c, d)
}

/// The same without a layout.
fn inputs_only(off_again: bool) -> (Config, MockDisplay) {
    let (mut c, d) = give(off_again);
    c.profiles[0].display = None;
    (c, d)
}

fn switched(out: Option<SwitchOutcome>) {
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
}

fn error(out: Option<SwitchOutcome>) -> String {
    match out {
        Some(SwitchOutcome::Failed { error, .. }) => error,
        other => panic!("{other:?}"),
    }
}

fn on(s: &mut Switcher<MockDisplay>) -> Vec<(String, i32)> {
    s.display_mut()
        .current
        .monitors
        .iter()
        .map(|m| (m.device_path.clone(), m.x))
        .collect()
}

fn a() -> (String, i32) {
    ("MON-A".into(), 0)
}

fn b() -> (String, i32) {
    ("MON-B".into(), 1920)
}

#[test]
fn it_is_left_on_and_stays_on_when_applied_again() {
    for (c, d) in [give(false), inputs_only(false)] {
        let mut s = Switcher::new(&c, d);
        switched(s.manual_switch("Give"));
        assert_eq!(s.display_mut().ops, ["apply", "set MON-B DisplayPort-1"]);
        assert_eq!(on(&mut s), [a(), b()]);
        // Windows reports the change, and the settings are saved.
        assert!(!s.redetect());
        s.reload(&c);
        assert_eq!(s.active_name(), Some("Give"));
        switched(s.on_trigger("Give", Instant::now()));
        assert_eq!(on(&mut s), [a(), b()]);
        assert_eq!(s.display_mut().inputs["MON-B"], DP1);
    }
}

#[test]
fn it_can_be_turned_off_again() {
    for (c, d) in [give(true), inputs_only(true)] {
        let mut s = Switcher::new(&c, d);
        switched(s.manual_switch("Give"));
        assert_eq!(
            s.display_mut().ops,
            ["apply", "set MON-B DisplayPort-1", "apply"]
        );
        assert_eq!(on(&mut s), [a()]);
        s.display_mut().ops.clear();
        // It isn't turned on once more.
        switched(s.on_trigger("Give", Instant::now()));
        assert!(!s.display_mut().ops.iter().any(|o| o.starts_with("set")));
        assert_eq!(on(&mut s), [a()]);
    }
}

#[test]
fn a_restart_recognizes_a_display_left_on_by_its_input() {
    let (c, mut d) = give(false);
    d.current.monitors.push(test_monitor("MON-B", 1920));
    // Nothing was switched yet: MON-B still shows this PC.
    let mut s = Switcher::new(&c, d);
    assert_eq!(s.active_name(), None);
    switched(s.manual_switch("Give"));
    assert_eq!(s.display_mut().ops, ["set MON-B DisplayPort-1", "apply"]);
    assert_eq!(on(&mut s), [a()]);

    let (c, mut d) = give(false);
    d.current.monitors.push(test_monitor("MON-B", 1920));
    d.inputs.insert("MON-B".into(), DP1);
    let mut s = Switcher::new(&c, d);
    assert_eq!(s.active_name(), Some("Give"));
    switched(s.on_trigger("Give", Instant::now()));
    assert_eq!(on(&mut s), [a(), b()]);
}

#[test]
fn a_disconnected_display_is_reported_before_anything_changes() {
    for (c, mut d) in [give(false), inputs_only(true)] {
        d.off.clear();
        let mut s = Switcher::new(&c, d);
        let e = error(s.manual_switch("Give"));
        assert!(
            e.contains("'B' is off") && e.contains("not connected"),
            "{e}"
        );
        assert!(s.display_mut().ops.is_empty());
    }
}

#[test]
fn failures_put_everything_back() {
    // The display can't be turned on.
    let (c, mut d) = give(false);
    d.fail_after = Some(0);
    let mut s = Switcher::new(&c, d);
    assert_eq!(error(s.manual_switch("Give")), "mock failure");
    assert!(s.display_mut().ops.is_empty());
    // It can't be turned off again: its input is restored while it is on.
    for (c, mut d) in [give(true), inputs_only(true)] {
        d.fail_after = Some(1);
        let mut s = Switcher::new(&c, d);
        assert_eq!(error(s.manual_switch("Give")), "mock failure");
        assert_eq!(
            s.display_mut().ops,
            [
                "apply",
                "set MON-B DisplayPort-1",
                "set MON-B HDMI-1",
                "apply"
            ]
        );
        assert_eq!(on(&mut s), [a()]);
    }
}

#[test]
fn a_monitor_may_disconnect_when_its_input_changes() {
    let (c, mut d) = give(true);
    d.vanishes = Some("MON-B".into());
    let mut s = Switcher::new(&c, d);
    switched(s.manual_switch("Give"));
    assert_eq!(s.display_mut().ops, ["apply", "set MON-B DisplayPort-1"]);
}

#[test]
fn displays_that_are_on_and_off_are_both_switched() {
    let (mut c, mut d) = give(true);
    let mut other = c.profiles[0].inputs[0].clone();
    other.monitor = "MON-C".into();
    c.profiles[0].inputs.push(other);
    d.current.monitors.push(test_monitor("MON-C", 1920));
    d.inputs.insert("MON-C".into(), HDMI1);
    d.fail_after = Some(1);
    let original = d.current.clone();
    let mut s = Switcher::new(&c, d);
    assert_eq!(error(s.manual_switch("Give")), "mock failure");
    assert_eq!(
        s.display_mut().ops,
        [
            "set MON-C DisplayPort-1",
            "apply",
            "set MON-B DisplayPort-1",
            "set MON-B HDMI-1",
            "apply",
            "set MON-C HDMI-1"
        ]
    );
    assert_eq!(s.display_mut().current, original);
    s.display_mut().ops.clear();
    switched(s.manual_switch("Give"));
    assert_eq!(
        s.display_mut().ops,
        [
            "set MON-C DisplayPort-1",
            "apply",
            "set MON-B DisplayPort-1",
            "apply"
        ]
    );
    assert_eq!(on(&mut s), [a()]);
}

#[test]
fn a_temporary_switch_restores_the_input_and_turns_it_off() {
    for (off_again, (c, d)) in [
        (false, give(false)),
        (true, give(true)),
        (false, inputs_only(false)),
        (true, inputs_only(true)),
    ] {
        let mut rule = Rule::device("", RuleEvent::Connected, "dock", "Give");
        rule.restore_on_unplug = true;
        let original = d.current.clone();
        let mut s = Switcher::new(&c, d);
        // Without this the layout alone would make it the active profile.
        s.engine_mut().set_active(None);
        switched(s.on_rule(&Temporary(rule, "dock".into()), Instant::now()));
        assert_eq!(on(&mut s).len(), if off_again { 1 } else { 2 });
        s.display_mut().ops.clear();
        switched(s.on_rule(
            &Restore(RuleEvent::Disconnected, "dock".into()),
            Instant::now(),
        ));
        let wake: &[&str] = if off_again { &["apply"] } else { &[] };
        assert_eq!(
            s.display_mut().ops,
            [wake, &["set MON-B HDMI-1", "apply"]].concat()
        );
        assert_eq!(s.display_mut().current, original);
    }
}

#[test]
fn only_inputs_of_displays_that_are_on_never_touch_the_layout() {
    let (c, mut d) = inputs_only(true);
    d.current.monitors.push(test_monitor("MON-B", 1920));
    let mut s = Switcher::new(&c, d);
    switched(s.manual_switch("Give"));
    assert_eq!(s.display_mut().ops, ["set MON-B DisplayPort-1"]);
}

#[test]
fn starting_does_not_turn_on_a_display_the_profile_turned_off() {
    let (c, d) = give(false);
    let mut s = Switcher::new(&c, d);
    assert_eq!(s.active_name(), Some("Give"));
    switched(s.on_startup(&[Activate("Give".into())], Instant::now()));
    assert!(!s.display_mut().ops.iter().any(|o| o.starts_with("set")));
    assert_eq!(on(&mut s), [a()]);
}

#[test]
fn a_display_on_this_pcs_input_is_not_left_on() {
    let (mut c, mut d) = give(false);
    c.profiles[0].inputs[0].input = HDMI1;
    d.current.monitors.push(test_monitor("MON-B", 1920));
    assert_eq!(Switcher::new(&c, d).active_name(), None);
}
