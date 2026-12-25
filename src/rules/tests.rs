use super::*;

fn activate(name: &str) -> RuleAction {
    RuleAction::Activate(name.into())
}

fn rule(name: &str, event: RuleEvent, device: &str, profile: &str) -> Rule {
    Rule::device(name, event, device, profile)
}

fn rules() -> Vec<Rule> {
    vec![
        rule("away", RuleEvent::Disconnected, "KBD", "Laptop"),
        rule("back", RuleEvent::Connected, "KBD", "Desk A"),
    ]
}

#[test]
fn pnp_changes_ignore_initial_and_duplicate_notifications() {
    let mut engine = RuleEngine {
        rules: vec![
            rule("remove", RuleEvent::Disconnected, "pnp:USB", "Away"),
            rule("attach", RuleEvent::Connected, "pnp:USB", "Home"),
        ],
        last_fired: vec![None; 2],
        ..Default::default()
    };
    let now = Instant::now();
    assert!(engine.update_pnp(vec!["pnp:usb".into()], now).is_empty());
    assert!(engine.update_pnp(vec!["pnp:USB".into()], now).is_empty());
    assert_eq!(engine.update_pnp(vec![], now), [activate("Away")]);
    assert_eq!(
        engine.update_pnp(vec!["pnp:usb".into()], now),
        [activate("Home")]
    );
}

#[test]
fn pnp_temporary_rule_roundtrips_and_tracks_actual_device() {
    let mut r = rule(
        "usb",
        RuleEvent::Connected,
        r"pnp:usb\vid_abcd&pid_1234\one",
        "Desk",
    );
    let old = toml::to_string(&r).unwrap();
    assert!(!old.contains("restore_on_unplug"));
    assert_eq!(toml::from_str::<Rule>(&old).unwrap(), r);
    r.restore_on_unplug = true;
    r.device_match = DeviceMatch::Model;
    assert_eq!(
        toml::from_str::<Rule>(&toml::to_string(&r).unwrap()).unwrap(),
        r
    );
    let mut e = RuleEngine {
        rules: vec![r.clone()],
        last_fired: vec![None],
        ..Default::default()
    };
    let id = r"pnp:usb\vid_abcd&pid_1234\two".to_owned();
    let now = Instant::now();
    e.update_pnp(vec![], now);
    assert_eq!(
        e.update_pnp(vec![id.clone()], now),
        [RuleAction::Temporary(r, id.clone())]
    );
    assert_eq!(
        e.update_pnp(vec![], now),
        [RuleAction::Restore(RuleEvent::Disconnected, id)]
    );
}

#[test]
fn pnp_model_detects_another_unit() {
    let mut r = rule(
        "usb",
        RuleEvent::Connected,
        r"pnp:USB\VID_ABCD&PID_1234\one",
        "Desk",
    );
    r.device_match = DeviceMatch::Model;
    let mut e = RuleEngine {
        rules: vec![r],
        last_fired: vec![None],
        ..Default::default()
    };
    let now = Instant::now();
    e.update_pnp(vec![], now);
    assert_eq!(
        e.update_pnp(vec![r"pnp:USB\VID_ABCD&PID_1234\two".into()], now),
        [activate("Desk")]
    );
}

#[test]
fn initial_burst_is_ignored() {
    let t = Instant::now();
    let mut e = RuleEngine::new(&rules(), ["kbd".to_string()]);
    assert!(e.on_arrival("KBD", t).is_empty());
}

#[test]
fn unplug_and_replug_fire() {
    let t = Instant::now();
    let mut e = RuleEngine::new(&rules(), ["kbd".to_string()]);
    assert_eq!(e.on_removal("kbd", t), vec![activate("Laptop")]);
    assert_eq!(
        e.on_arrival("Kbd", t + Duration::from_secs(5)),
        vec![activate("Desk A")]
    );
}

#[test]
fn unknown_removal_and_other_devices_ignored() {
    let t = Instant::now();
    let mut e = RuleEngine::new(&rules(), Vec::<String>::new());
    assert!(e.on_removal("kbd", t).is_empty());
    assert!(e.on_arrival("mouse", t).is_empty());
}

#[test]
fn rule_cooldown_and_disabled() {
    let t = Instant::now();
    let mut r = rules();
    r.push(rule("off", RuleEvent::Connected, "KBD", "X"));
    r[2].enabled = false;
    r.push(Rule::hotkey("key", None, "Y"));
    let mut e = RuleEngine::new(&r, ["kbd".to_string()]);
    assert_eq!(e.on_removal("kbd", t), vec![activate("Laptop")]);
    // Flapping within the cooldown: arrival fires "back" once…
    assert_eq!(e.on_arrival("kbd", t), vec![activate("Desk A")]);
    // …and a second removal is reported too, or the final state would be
    // wrong. The switcher limits how often this really switches.
    assert_eq!(
        e.on_removal("kbd", t + Duration::from_secs(1)),
        vec![activate("Laptop")]
    );
    assert_eq!(
        e.on_arrival("kbd", t + Duration::from_secs(10)),
        vec![activate("Desk A")]
    );
}

#[test]
fn other_entries_of_the_same_hardware_do_not_repeat_a_rule() {
    let id = |n: u32| format!(r"\\?\HID#VID_ABCD&PID_1234&MI_0{n}#1#{{x}}");
    let t = Instant::now();
    let mut r = rule("away", RuleEvent::Disconnected, &id(0), "Laptop");
    r.device_match = DeviceMatch::Model;
    let mut e = RuleEngine::new(&[r], [id(0), id(1)]);
    assert_eq!(e.on_removal(&id(0), t), vec![activate("Laptop")]);
    assert!(e.on_removal(&id(1), t).is_empty());
}

#[test]
fn startup_only_reports_connected_devices_of_rules_that_ask() {
    let t = Instant::now();
    let mut r = rules();
    let mut e = RuleEngine::new(&r, ["kbd".to_string()]);
    assert!(!e.checks_startup(RuleEvent::Connected));
    assert!(e.startup(t).is_empty());
    assert!(e.startup_missing(t).is_empty());
    r.iter_mut().for_each(|r| r.at_startup = true);
    e = RuleEngine::new(&r, ["kbd".to_string()]);
    assert!(e.checks_startup(RuleEvent::Connected));
    assert_eq!(e.startup(t), [activate("Desk A")]);
    assert!(
        RuleEngine::new(&r, ["mouse".to_string()])
            .startup(t)
            .is_empty()
    );
    r[1].enabled = false;
    e = RuleEngine::new(&r, ["kbd".to_string()]);
    assert!(!e.checks_startup(RuleEvent::Connected));
    assert!(e.startup(t).is_empty());
}

#[test]
fn startup_reports_missing_devices() {
    let t = Instant::now();
    let mut r = rules();
    r.iter_mut().for_each(|r| r.at_startup = true);
    let engine = |connected: &[&str]| RuleEngine::new(&r, connected.iter().map(|d| d.to_string()));
    let mut e = engine(&["mouse"]);
    assert!(e.checks_startup(RuleEvent::Disconnected));
    assert!(e.startup(t).is_empty());
    assert_eq!(e.startup_missing(t), [activate("Laptop")]);
    // Connected, or connected late.
    assert!(engine(&["kbd"]).startup_missing(t).is_empty());
    let mut e = engine(&[]);
    e.on_arrival("kbd", t);
    assert!(e.startup_missing(t).is_empty());
    // Unplugged since the start: that already fired.
    let mut e = engine(&["kbd"]);
    assert_eq!(e.on_removal("kbd", t), [activate("Laptop")]);
    assert!(e.startup_missing(t).is_empty());
    // A device that was found decides.
    let mut other = r.clone();
    other[0].device = "gone".into();
    let mut e = RuleEngine::new(&other, ["kbd".to_string()]);
    assert_eq!(e.startup(t), [activate("Desk A")]);
    assert!(e.startup_missing(t).is_empty());
    // No device was chosen yet.
    other[0].device.clear();
    assert!(RuleEngine::new(&other, []).startup_missing(t).is_empty());
}

#[test]
fn missing_pnp_devices_need_a_successful_scan() {
    let mut r = rule("usb", RuleEvent::Disconnected, "pnp:usb", "Away");
    r.at_startup = true;
    let t = Instant::now();
    let mut e = RuleEngine {
        rules: vec![r],
        last_fired: vec![None],
        ..Default::default()
    };
    assert!(e.startup_missing(t).is_empty());
    e.update_pnp(vec!["pnp:other".into()], t);
    assert_eq!(e.startup_missing(t), [activate("Away")]);
}

#[test]
fn startup_covers_pnp_and_prefers_the_chosen_entry() {
    let id = |n: &str| format!(r"pnp:usb\vid_abcd&pid_1234\{n}");
    let mut r = rule("usb", RuleEvent::Connected, &id("two"), "Desk");
    r.device_match = DeviceMatch::Model;
    r.at_startup = true;
    r.restore_on_unplug = true;
    let t = Instant::now();
    let mut e = RuleEngine {
        rules: vec![r.clone()],
        last_fired: vec![None],
        ..Default::default()
    };
    e.update_pnp(vec![id("one"), id("two"), id("three")], t);
    assert_eq!(e.startup(t), [RuleAction::Temporary(r, id("two"))]);
}

#[test]
fn late_entries_of_a_device_found_at_startup_do_not_repeat_the_rule() {
    let id = |n: u32| format!(r"\\?\HID#VID_ABCD&PID_1234&MI_0{n}#1#{{x}}");
    let t = Instant::now();
    let mut r = rule("dock", RuleEvent::Connected, &id(0), "Desk");
    r.device_match = DeviceMatch::Model;
    r.at_startup = true;
    let mut e = RuleEngine::new(&[r], [id(0)]);
    assert_eq!(e.startup(t), [activate("Desk")]);
    assert!(e.on_arrival(&id(1), t).is_empty());
}

#[test]
fn a_profile_can_wait_and_the_device_can_change_back() {
    let mut laptop = Profile::new("laptop");
    laptop.wait_ms = 5000;
    let t = Instant::now();
    let s = |n| t + Duration::from_secs(n);
    let start = || {
        let mut e = RuleEngine::new(&rules(), ["kbd".to_string(), "mouse".into()]);
        e.set_waits(std::slice::from_ref(&laptop));
        assert!(e.on_removal("kbd", t).is_empty());
        e
    };
    let mut e = start();
    assert_eq!(e.due_in(s(2)), Some(Duration::from_secs(3)));
    assert!(e.on_removal("mouse", s(1)).is_empty());
    assert_eq!(e.take_due(s(4)), None);
    assert_eq!(e.take_due(s(5)), Some((t, vec![activate("Laptop")])));
    assert_eq!(e.due_in(s(6)), None);
    // The other profile doesn't wait, and the first is dropped.
    let mut e = start();
    assert_eq!(e.on_arrival("kbd", s(2)), [activate("Desk A")]);
    assert_eq!(e.due_in(s(2)), None);
    // The wait starts again with the next event.
    assert!(e.on_removal("kbd", s(3)).is_empty());
    assert_eq!(e.due_in(s(3)), Some(Duration::from_secs(5)));
    // Without a trigger for the way back.
    let mut e = start();
    e.rules[1].enabled = false;
    assert!(e.on_arrival("kbd", s(2)).is_empty());
    assert_eq!(e.due_in(s(2)), None);
}
