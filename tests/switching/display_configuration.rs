use super::common::*;
use super::monitor::test_monitor;
use deskshift::switching::{SwitchOutcome, Switcher};
use deskshift::{config::Config, display::DisplayLayout, input::InputKind};
use std::time::Instant;
#[test]
fn leaving_only_display_requires_consent() {
    let mut s = Switcher::new(&kvm_config(false, true), kvm_display());
    let out = s.manual_switch("Laptop").unwrap();
    assert!(matches!(out, SwitchOutcome::Failed { .. }), "{out:?}");
    assert!(s.display_mut().ops.is_empty());

    let mut s = Switcher::new(&kvm_config(true, true), kvm_display());
    assert!(matches!(
        s.manual_switch("Laptop"),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.display_mut().ops, vec!["set MON-A DisplayPort-1"]);
}

#[test]
fn switching_back_home_is_not_leaving() {
    let mut s = Switcher::new(&kvm_config(true, true), kvm_display());
    s.manual_switch("Laptop").unwrap();
    // Monitor kept hot-plug: Windows still lists it, so redetect must
    // not override the inputs-only "Laptop" profile.
    assert!(!s.redetect());
    assert_eq!(s.active_name(), Some("Laptop"));
    // Desk A keyboard → back to HDMI1 (the layout is already right).
    let out = s.on_input("kbd-a", InputKind::KeyPress, Instant::now());
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
    assert_eq!(s.display_mut().ops[1..], ["set MON-A HDMI-1".to_string()]);
}

#[test]
fn startup_on_other_computer_is_not_detected_as_home() {
    // Signed in while the monitor shows the laptop (hot-plug kept).
    let mut d = kvm_display();
    d.inputs.insert("MON-A".into(), DP1);
    let mut s = Switcher::new(&kvm_config(true, true), d);
    assert_eq!(s.active_name(), None);
    let out = s.on_input("kbd-a", InputKind::KeyPress, Instant::now());
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
    assert_eq!(s.display_mut().ops.last().unwrap(), "set MON-A HDMI-1");
}

#[test]
fn startup_detection_verified_when_input_matches() {
    let mut d = kvm_display();
    d.inputs.insert("MON-A".into(), HDMI1);
    let s = Switcher::new(&kvm_config(true, true), d);
    assert_eq!(s.active_name(), Some("Desk A"));
}

#[test]
fn trigger_reapplies_input_profile_even_if_believed_active() {
    let mut d = kvm_display();
    d.inputs.insert("MON-A".into(), HDMI1);
    let mut s = Switcher::new(&kvm_config(true, true), d);
    assert_eq!(s.active_name(), Some("Desk A"));
    // Someone switched the monitor by hand; the rule must still act.
    s.display_mut().inputs.insert("MON-A".into(), DP1);
    assert!(matches!(
        s.on_trigger("Desk A", Instant::now()),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.display_mut().inputs["MON-A"], HDMI1);
}

#[test]
fn unknown_home_input_is_conservative() {
    let mut s = Switcher::new(&kvm_config(false, false), kvm_display());
    assert!(matches!(
        s.manual_switch("Laptop"),
        Some(SwitchOutcome::Failed { .. })
    ));
    assert!(s.display_mut().ops.is_empty());
}

#[test]
fn trigger_respects_pause_and_active() {
    let mut d = kvm_display();
    d.inputs.insert("MON-A".into(), HDMI1);
    let mut s = Switcher::new(&kvm_config(true, true), d);
    assert_eq!(s.active_name(), Some("Desk A"));
    s.engine_mut().set_paused(true);
    assert_eq!(s.on_trigger("Desk A", Instant::now()), None);
    s.engine_mut().set_paused(false);
    s.engine_mut().set_paused(true);
    assert_eq!(s.on_trigger("Laptop", Instant::now()), None);
    s.engine_mut().set_paused(false);
    assert!(matches!(
        s.on_trigger("Laptop", Instant::now()),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.on_trigger("missing", Instant::now()), None);
}
#[test]
fn active_displays_distinguish_primary_and_reject_empty_selection() {
    let mut c = Config::default();
    for (name, offset) in [("Left", 0), ("Right", -1920)] {
        let p = c.profile_mut_or_create(name);
        p.active_displays = true;
        p.display = Some(DisplayLayout {
            monitors: vec![test_monitor("a", offset), test_monitor("b", offset + 1920)],
        });
    }
    let mut c: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
    c.validate().unwrap();
    let mut s = Switcher::new(&c, MockDisplay::default());
    for (i, name) in ["Left", "Right"].into_iter().enumerate() {
        assert!(matches!(
            s.manual_switch(name),
            Some(SwitchOutcome::Switched { .. })
        ));
        assert_eq!(
            deskshift::profile::detect_active(&c.profiles, &s.display_mut().current),
            Some(i)
        );
    }
    c.profiles[0].display = Some(DisplayLayout::default());
    assert!(c.validate().is_err());
}

#[test]
fn projection_round_trips_and_switches_without_a_layout() {
    for mode in deskshift::display::Projection::ALL {
        let mut c = Config::default();
        c.profile_mut_or_create("Project").projection = Some(mode);
        let mut c: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        c.validate().unwrap();
        let mut s = Switcher::new(&c, MockDisplay::default());
        assert!(matches!(
            s.manual_switch("Project"),
            Some(SwitchOutcome::Switched { .. })
        ));
        assert_eq!(s.display_mut().ops, [mode.label()]);
        c.profiles[0].display = Some(DisplayLayout::default());
        assert!(c.validate().is_err());
    }
}

#[test]
fn profiles_that_only_differ_in_resolution_are_told_apart() {
    let mut c = Config::default();
    for (name, width) in [("Work", 1920), ("Game", 1280)] {
        let mut m = test_monitor("a", 0);
        m.width = width;
        c.profile_mut_or_create(name).display = Some(DisplayLayout { monitors: vec![m] });
    }
    let current = c.profiles[1].display.clone().unwrap();
    let detect = |l: &DisplayLayout| deskshift::profile::detect_active(&c.profiles, l);
    assert_eq!(detect(&current), Some(1));
    // Neither: unknown, but one profile alone still matches in any mode.
    let mut other = current;
    other.monitors[0].width = 800;
    assert_eq!(detect(&other), None);
    assert_eq!(
        deskshift::profile::detect_active(&c.profiles[..1], &other),
        Some(0)
    );
}

#[test]
fn mirrored_displays_are_applied_but_their_inputs_are_refused() {
    let mut c = kvm_config(true, true);
    let layout = c.profiles[0].display.as_mut().unwrap();
    layout.monitors.push(test_monitor("MON-B", 0));
    layout.monitors[1].mirrors = Some("MON-A".into());
    let input = c.profiles[0].inputs.pop().unwrap();
    let c: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
    let mut s = Switcher::new(&c, kvm_display());
    assert!(matches!(
        s.manual_switch("Desk A"),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.display_mut().ops, ["apply"]);
    assert!(!s.redetect());
    // Windows extends them instead, e.g. with Win+P.
    let b = s.display_mut().current.monitors.last_mut().unwrap();
    (b.mirrors, b.x) = (None, 1920);
    assert!(s.redetect());
    assert_eq!(s.active_name(), None);

    let mut c = c.clone();
    c.profiles[0].inputs.push(input);
    let mut s = Switcher::new(&c, kvm_display());
    assert!(
        matches!(s.manual_switch("Desk A"), Some(SwitchOutcome::Failed { error, .. }) if error.contains("same picture"))
    );
    assert!(s.display_mut().ops.is_empty());
}
