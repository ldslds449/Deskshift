use super::common::*;
use super::monitor::test_monitor;
use deskshift::config::{Config, Rule};
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::Instant;
fn temporary_rule(profile: &str) -> deskshift::config::Rule {
    let mut r = deskshift::config::Rule::device(
        "",
        deskshift::config::RuleEvent::Connected,
        "mouse",
        profile,
    );
    r.restore_on_unplug = true;
    r
}

#[test]
fn unplug_restores_live_layout_and_audio_roles_even_during_cooldown() {
    let mut c = audio_config("{B}", "Headset", true);
    set_cooldown(&mut c, 5000);
    c.rules.push(temporary_rule("Sound"));
    let mut rules = deskshift::rules::RuleEngine::new(&c.rules, []);
    let audio = speakers();
    let log = audio.log.clone();
    let mut display = kvm_display();
    display.current.monitors[0].device_path = "unsaved".into();
    let original = display.current.clone();
    let mut s = Switcher::new(&c, display).with_audio(audio);
    let now = Instant::now();
    for _ in 0..2 {
        let plug = rules.on_arrival("MOUSE", now);
        assert!(matches!(
            s.on_rule(&plug[0], now),
            Some(SwitchOutcome::Switched { .. })
        ));
        assert_ne!(s.display_mut().current, original);
        assert!(rules.on_arrival("mouse", now).is_empty());
        s.reload(&c);
        let unplug = rules.on_removal("mouse", now);
        assert!(matches!(
            s.on_rule(&unplug[0], now),
            Some(SwitchOutcome::Switched { .. })
        ));
        assert_eq!(s.display_mut().current, original);
        assert_eq!(
            log.take(),
            ["output {B}", "output {A}", "output {A}", "output {C}"]
        );
    }
}

#[test]
fn only_the_triggering_device_restores_the_original_input() {
    use deskshift::rules::RuleAction::*;
    let mut s = Switcher::new(&kvm_config(true, true), kvm_display());
    let now = Instant::now();
    let plug = Temporary(temporary_rule("Laptop"), "mouse1".into());
    assert!(matches!(
        s.on_rule(&plug, now),
        Some(SwitchOutcome::Failed { .. })
    ));
    assert!(s.display_mut().ops.is_empty());
    s.display_mut().inputs.insert("MON-A".into(), HDMI1);
    s.on_rule(&plug, Instant::now()).unwrap();
    assert!(
        s.on_rule(
            &Restore(deskshift::config::RuleEvent::Disconnected, "mouse2".into()),
            now
        )
        .is_none()
    );
    assert_eq!(s.display_mut().inputs["MON-A"], DP1);
    s.on_rule(
        &Restore(deskshift::config::RuleEvent::Disconnected, "mouse1".into()),
        now,
    )
    .unwrap();
    assert_eq!(s.display_mut().inputs["MON-A"], HDMI1);
}

#[test]
fn manual_switch_or_disabled_rule_cancels_restore() {
    use deskshift::rules::RuleAction::*;
    for manual in [true, false] {
        let mut c = config();
        let r = temporary_rule("Desk B");
        c.rules.push(r.clone());
        let mut s = Switcher::new(&c, kvm_display());
        let now = Instant::now();
        s.on_rule(&Temporary(r, "mouse".into()), now).unwrap();
        if manual {
            s.manual_switch("Desk A").unwrap();
        } else {
            c.rules.last_mut().unwrap().enabled = false;
            s.reload(&c);
        }
        assert!(
            s.on_rule(
                &Restore(deskshift::config::RuleEvent::Disconnected, "mouse".into()),
                now
            )
            .is_none()
        );
    }
}

#[test]
fn reconnect_restores_only_when_the_triggering_mouse_returns() {
    let mut c = audio_config("{B}", "Headset", true);
    let mut rule = deskshift::config::Rule::device(
        "",
        deskshift::config::RuleEvent::Disconnected,
        "mouse",
        "Sound",
    );
    rule.restore_on_replug = true;
    c.rules.push(rule);
    let mut rules = deskshift::rules::RuleEngine::new(&c.rules, ["mouse".into()]);
    let mut display = kvm_display();
    display.current.monitors[0].device_path = "unsaved".into();
    let original = display.current.clone();
    let mut s = Switcher::new(&c, display).with_audio(speakers());
    let now = Instant::now();
    s.on_rule(&rules.on_removal("mouse", now)[0], now).unwrap();
    assert_ne!(s.display_mut().current, original);
    assert!(s.on_rule(&rules.on_arrival("other", now)[0], now).is_none());
    s.on_rule(&rules.on_arrival("mouse", now)[0], now).unwrap();
    assert_eq!(s.display_mut().current, original);
}

#[test]
fn restore_leaves_a_kept_display_as_it_is_now() {
    use deskshift::config::KeptDisplay;
    // Starts with A on; the profile turns on B, leaving K alone.
    for (before, after) in [(false, true), (true, false), (true, true)] {
        let mut c = config();
        let p = c.profile_mut_or_create("Desk B");
        p.active_displays = true;
        p.keep_displays.push(KeptDisplay {
            monitor: "MON-K".into(),
            name: "K".into(),
        });
        let mut r = Rule::device(
            "",
            deskshift::config::RuleEvent::Connected,
            "dock",
            "Desk B",
        );
        r.restore_on_unplug = true;
        c.rules.push(r);
        let mut c: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
        c.migrate();
        c.validate().unwrap();
        let mut d = kvm_display();
        let k = test_monitor("MON-K", 1920);
        if before {
            d.current.monitors.push(k.clone());
        }
        let mut s = Switcher::new(&c, d);
        let mut e = deskshift::rules::RuleEngine::new(&c.rules, []);
        let now = Instant::now();
        s.on_rules(&e.on_arrival("dock", now), now);
        assert_eq!(s.active_name(), Some("Desk B"));
        let on = |s: &mut Switcher<MockDisplay>, m: &str| {
            s.display_mut().current.monitor_set().contains(m)
        };
        assert!(on(&mut s, "mon-b") && !on(&mut s, "mon-a"));
        assert_eq!(on(&mut s, "mon-k"), before);
        // It is connected or removed meanwhile; the profile stays current.
        let set = &mut s.display_mut().current.monitors;
        set.retain(|m| m.device_path != "MON-K");
        if after {
            set.push(k);
        }
        s.redetect();
        assert_eq!(s.active_name(), Some("Desk B"));
        s.on_rules(&e.on_removal("dock", now), now);
        assert!(on(&mut s, "mon-a") && !on(&mut s, "mon-b"));
        assert_eq!(on(&mut s, "mon-k"), after);
        s.display_mut().current.validate().unwrap();
    }
}

#[test]
fn a_display_cannot_be_both_set_and_kept() {
    let mut c = config();
    let p = c.profile_mut_or_create("Desk B");
    p.keep_displays.push(deskshift::config::KeptDisplay {
        monitor: "mon-b".into(),
        name: String::new(),
    });
    assert!(c.validate().is_err());
}

#[test]
fn restore_leaves_a_new_display_on() {
    use deskshift::config::KeptDisplay;
    let mut c = config();
    let p = c.profile_mut_or_create("Desk B");
    p.set_keep_new(
        true,
        vec![KeptDisplay {
            monitor: "MON-A".into(),
            name: "A".into(),
        }],
    );
    let mut r = Rule::device(
        "",
        deskshift::config::RuleEvent::Connected,
        "dock",
        "Desk B",
    );
    r.restore_on_unplug = true;
    c.rules.push(r);
    let c: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
    c.validate().unwrap();
    let mut s = Switcher::new(&c, kvm_display());
    let mut e = deskshift::rules::RuleEngine::new(&c.rules, []);
    let on = |s: &mut Switcher<MockDisplay>, m: &[&str]| {
        assert_eq!(
            s.display_mut().current.monitor_set(),
            m.iter().map(|m| m.to_string()).collect()
        );
    };
    let now = Instant::now();
    s.on_rules(&e.on_arrival("dock", now), now);
    on(&mut s, &["mon-b"]);
    s.display_mut()
        .current
        .monitors
        .push(test_monitor("TV", 1920));
    assert!(!s.redetect());
    // Applied again, and restored: the new display stays on.
    s.on_rules(&e.on_removal("dock", now), now);
    on(&mut s, &["mon-a", "tv"]);
    s.manual_switch("Desk B").unwrap();
    on(&mut s, &["mon-b", "tv"]);
}
