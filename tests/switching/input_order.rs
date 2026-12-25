use super::common::*;
use super::monitor::test_monitor;
use deskshift::config::{Config, MonitorInput, Rule, RuleEvent};
use deskshift::display::DisplayLayout;
use deskshift::rules::RuleAction::{Restore, Temporary};
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::Instant;

fn input(monitor: &str) -> MonitorInput {
    MonitorInput {
        monitor: monitor.into(),
        name: monitor.into(),
        input: DP1,
        off_again: false,
    }
}

/// "Give" keeps MON-A on, turns MON-B off and switches the input of `inputs`.
fn give(inputs: &[&str]) -> (Config, MockDisplay) {
    let mut c = Config::default();
    let p = c.profile_mut_or_create("Give");
    p.display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0)],
    });
    p.inputs = inputs.iter().map(|m| input(m)).collect();
    let mut d = kvm_display();
    d.current.monitors.push(test_monitor("MON-B", 1920));
    for m in ["MON-A", "MON-B"] {
        c.set_home_input(m, m, HDMI1);
        d.inputs.insert(m.into(), HDMI1);
    }
    set_cooldown(&mut c, 0);
    (c, d)
}

fn switched(out: Option<SwitchOutcome>) -> bool {
    matches!(out, Some(SwitchOutcome::Switched { .. }))
}

fn error(out: Option<SwitchOutcome>) -> String {
    match out {
        Some(SwitchOutcome::Failed { error, .. }) => error,
        other => panic!("{other:?}"),
    }
}

#[test]
fn input_of_a_display_to_turn_off_is_switched_first_and_only_once() {
    let (c, d) = give(&["MON-B"]);
    let mut s = Switcher::new(&c, d);
    assert!(switched(s.manual_switch("Give")));
    assert_eq!(s.display_mut().ops, ["set MON-B DisplayPort-1", "apply"]);
    // Triggers apply a profile with inputs again. MON-B is off by then.
    assert!(switched(s.on_trigger("Give", Instant::now())));
    assert_eq!(s.display_mut().ops.len(), 2);
    // The profile is recognized after a restart although MON-B can't be read.
    let current = s.display_mut().current.clone();
    let s = Switcher::new(
        &c,
        MockDisplay {
            current,
            ..Default::default()
        },
    );
    assert_eq!(s.active_name(), Some("Give"));
}

#[test]
fn failed_layout_switches_the_input_back() {
    let (c, mut d) = give(&["MON-B"]);
    d.fail = true;
    let mut s = Switcher::new(&c, d);
    assert_eq!(error(s.manual_switch("Give")), "mock failure");
    assert_eq!(
        s.display_mut().ops,
        ["set MON-B DisplayPort-1", "set MON-B HDMI-1"]
    );
}

#[test]
fn failed_later_input_restores_the_layout_before_the_first_input() {
    let (mut c, d) = give(&["MON-B", "MON-C"]);
    // MON-C is left as is and not connected, so its input fails at the end.
    c.profiles[0]
        .keep_displays
        .push(deskshift::config::KeptDisplay {
            monitor: "MON-C".into(),
            name: String::new(),
        });
    let original = d.current.clone();
    let mut s = Switcher::new(&c, d);
    assert!(error(s.manual_switch("Give")).contains("'MON-C' is not active"));
    assert_eq!(
        s.display_mut().ops,
        [
            "set MON-B DisplayPort-1",
            "apply",
            "apply",
            "set MON-B HDMI-1"
        ]
    );
    assert_eq!(s.display_mut().current, original);
}

#[test]
fn hiding_every_display_is_refused_before_anything_changes() {
    let (c, d) = give(&["MON-A", "MON-B"]);
    let mut s = Switcher::new(&c, d);
    assert!(error(s.manual_switch("Give")).contains("no visible display"));
    assert!(s.display_mut().ops.is_empty());
}

#[test]
fn monitors_get_time_to_answer_after_a_layout_change() {
    let (mut c, mut d) = give(&["MON-A"]);
    c.profiles[0].allow_no_display = true;
    d.busy = 2;
    let mut s = Switcher::new(&c, d);
    assert!(switched(s.manual_switch("Give")));
    assert_eq!(s.display_mut().ops, ["apply", "set MON-A DisplayPort-1"]);
    // Nothing disturbs the monitors if only an input changes.
    c.profiles[0].display = None;
    let (_, mut d) = give(&[]);
    d.busy = 1;
    let mut s = Switcher::new(&c, d);
    assert!(error(s.manual_switch("Give")).contains("I2C error"));
}

#[test]
fn temporary_switch_restores_the_input_of_a_display_it_turned_off() {
    let (mut c, d) = give(&["MON-A", "MON-B"]);
    c.profiles[0].allow_no_display = true;
    let mut rule = Rule::device("", RuleEvent::Connected, "dock", "Give");
    rule.restore_on_unplug = true;
    let original = d.current.clone();
    let mut s = Switcher::new(&c, d);
    let now = Instant::now();
    assert!(switched(s.on_rule(&Temporary(rule, "dock".into()), now)));
    assert_eq!(
        s.display_mut().ops,
        [
            "set MON-B DisplayPort-1",
            "apply",
            "set MON-A DisplayPort-1"
        ]
    );
    s.display_mut().ops.clear();
    assert!(switched(s.on_rule(
        &Restore(RuleEvent::Disconnected, "dock".into()),
        Instant::now()
    )));
    assert_eq!(
        s.display_mut().ops,
        ["set MON-A HDMI-1", "apply", "set MON-B HDMI-1"]
    );
    assert_eq!(s.display_mut().current, original);
}
