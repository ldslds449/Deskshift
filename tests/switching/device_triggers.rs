use super::common::*;
use super::monitor::test_monitor;
use deskshift::switching::{SwitchOutcome, Switcher};
use deskshift::{display::DisplayLayout, input::InputKind};
use std::time::Instant;
#[test]
fn switcher_detects_initial_and_switches() {
    let display = MockDisplay {
        current: DisplayLayout {
            monitors: vec![test_monitor("MON-A", 0)],
        },
        ..Default::default()
    };
    let mut s = Switcher::new(&config(), display);
    assert_eq!(s.active_name(), Some("Desk A"));
    assert_eq!(
        s.on_input("kbd-a", InputKind::KeyPress, Instant::now()),
        None
    );
    assert_eq!(
        s.on_input("unknown", InputKind::KeyPress, Instant::now()),
        None
    );
    let out = s.on_input("MOUSE-B", InputKind::MouseButton, Instant::now());
    assert_eq!(
        out,
        Some(SwitchOutcome::Switched {
            from: Some("Desk A".into()),
            to: "Desk B".into(),
            warnings: vec![]
        })
    );
    assert_eq!(s.active_name(), Some("Desk B"));
    assert_eq!(s.display_mut().applied.len(), 1);
}

#[test]
fn switcher_failure_keeps_previous_profile() {
    let display = MockDisplay {
        current: DisplayLayout {
            monitors: vec![test_monitor("MON-A", 0)],
        },
        fail: true,
        ..Default::default()
    };
    let mut s = Switcher::new(&config(), display);
    let out = s.on_input("mouse-b", InputKind::MouseButton, Instant::now());
    assert!(matches!(out, Some(SwitchOutcome::Failed { .. })));
    assert_eq!(s.active_name(), Some("Desk A"));
}

#[test]
fn profile_without_layout_never_applies() {
    let mut s = Switcher::new(&config(), MockDisplay::default());
    let out = s.on_input("kbd-empty", InputKind::KeyPress, Instant::now());
    assert!(matches!(out, Some(SwitchOutcome::Failed { .. })));
    assert!(s.display_mut().applied.is_empty());
}

#[test]
fn redetect_and_reload() {
    let display = MockDisplay {
        current: DisplayLayout {
            monitors: vec![test_monitor("MON-A", 0)],
        },
        ..Default::default()
    };
    let mut s = Switcher::new(&config(), display);
    // User changes displays manually to B's monitor.
    s.display_mut().current = DisplayLayout {
        monitors: vec![test_monitor("MON-B", 0)],
    };
    assert!(s.redetect());
    assert_eq!(s.active_name(), Some("Desk B"));
    // Unknown layout -> no active profile.
    s.display_mut().current = DisplayLayout::default();
    assert!(s.redetect());
    assert_eq!(s.active_name(), None);
    // Reload keeps pause state and picks up new devices.
    s.engine_mut().set_paused(true);
    let mut c = config();
    use_device(&mut c, "kbd-new", "Desk B");
    s.reload(&c);
    assert!(s.engine().is_paused());
    s.engine_mut().set_paused(false);
    assert!(matches!(
        s.on_input("kbd-new", InputKind::KeyPress, Instant::now()),
        Some(SwitchOutcome::Switched { .. })
    ));
}

#[test]
fn saved_auto_switch_changes_apply_on_reload() {
    let mut c = config();
    let mut s = Switcher::new(&c, MockDisplay::default());
    c.settings.auto_switch = false;
    s.reload(&c);
    assert!(s.engine().is_paused());
    c.settings.auto_switch = true;
    s.reload(&c);
    assert!(!s.engine().is_paused());
}
#[test]
fn activate_saved_checks_the_selected_profile_even_when_paused() {
    let c = config();
    let mut s = Switcher::new(&c, MockDisplay::default());
    s.engine_mut().set_paused(true);
    let key = c.profiles[1].activation_key().unwrap();
    for i in [0, usize::MAX] {
        assert!(matches!(
            s.activate_saved(i, key, true),
            Some(SwitchOutcome::Failed { .. })
        ));
    }
    assert!(
        matches!(s.activate_saved(1, key, false), Some(SwitchOutcome::Switched { to, .. }) if to == "Desk B")
    );
    assert_eq!(s.activate_saved(1, key, false), None);
    assert!(
        matches!(s.activate_saved(1, key, true), Some(SwitchOutcome::Switched { to, .. }) if to == "Desk B")
    );
    assert!(
        matches!(s.activate_saved(0, c.profiles[0].activation_key().unwrap(), false),
        Some(SwitchOutcome::Switched { to, .. }) if to == "Desk A")
    );
}

#[test]
fn manual_switch_by_name() {
    let mut s = Switcher::new(&config(), MockDisplay::default());
    s.engine_mut().set_paused(true);
    assert!(matches!(
        s.manual_switch("desk b"),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(s.manual_switch("missing"), None);
}

#[test]
fn what_counts_as_use_is_per_trigger() {
    let mut c = config();
    // Desk B's mouse also switches on movement; Desk A's keyboard doesn't
    // react to it (keyboards never move anyway, but the flag is per device).
    let r = c.rules.iter_mut().find(|r| r.device == "mouse-b").unwrap();
    r.set_activity(deskshift::config::Activity {
        mouse_move: true,
        ..Default::default()
    });
    let display = MockDisplay {
        current: DisplayLayout {
            monitors: vec![test_monitor("MON-A", 0)],
        },
        ..Default::default()
    };
    let mut s = Switcher::new(&c, display);
    assert_eq!(s.active_name(), Some("Desk A"));
    let out = s.on_input("mouse-b", InputKind::MouseMove, Instant::now());
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
    // Movement doesn't count for the default trigger of kbd-a's desk.
    let mut c2 = config();
    let r = c2.rules.iter_mut().find(|r| r.device == "kbd-a").unwrap();
    r.set_activity(deskshift::config::Activity {
        key_press: false,
        ..Default::default()
    });
    let display = MockDisplay {
        current: DisplayLayout {
            monitors: vec![test_monitor("MON-B", 0)],
        },
        ..Default::default()
    };
    let mut s = Switcher::new(&c2, display);
    assert_eq!(
        s.on_input("kbd-a", InputKind::KeyPress, Instant::now()),
        None
    );
    assert!(
        s.on_input("kbd-a", InputKind::MouseButton, Instant::now())
            .is_some()
    );
}
