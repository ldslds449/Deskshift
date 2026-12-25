use super::*;
use crate::display::layout::test_monitor;

fn config() -> Config {
    use crate::config::{Rule, RuleEvent};
    let mut c = Config::default();
    let mut a = Profile::new("A");
    a.display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0)],
    });
    let mut b = Profile::new("B");
    b.display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-B", 0)],
    });
    c.profiles = vec![a, b];
    let used = |d: &str, p: &str| Rule::device("", RuleEvent::Used, d, p);
    c.rules.push(used(r"\\?\HID#VID_046D&PID_C31C#7&1", "A"));
    c.rules.push(used(r"\\?\HID#VID_046D&PID_C077#7&2", "A"));
    c.rules.push(used(r"\\?\HID#VID_1234&PID_0001#8&1", "B"));
    let mut off = used(r"\\?\HID#VID_9999&PID_0001#8&1", "B");
    off.enabled = false;
    c.rules.push(off);
    c
}

fn profiles() -> Vec<Profile> {
    config().profiles
}

#[test]
fn model_follows_port_changes_and_exact_takes_priority() {
    let mut c = config();
    c.rules[0].device_match = DeviceMatch::Model;
    let moved = r"\\?\HID#VID_046D&PID_C31C#8&3#{abc}";
    assert_eq!(ProfileResolver::new(&c).resolve(moved), Some(0));
    c.rules[2].device = moved.into();
    assert_eq!(ProfileResolver::new(&c).resolve(moved), Some(1));
    c.rules[2].device_match = DeviceMatch::Model;
    assert!(c.validate().is_err());
}

#[test]
fn resolves_assigned_devices_case_insensitively() {
    let r = ProfileResolver::new(&config());
    assert_eq!(r.resolve(r"\\?\hid#vid_046d&pid_c31c#7&1"), Some(0));
    assert_eq!(r.resolve(r"\\?\HID#VID_046D&PID_C077#7&2"), Some(0));
    assert_eq!(r.resolve(r"\\?\HID#VID_1234&PID_0001#8&1"), Some(1));
}

#[test]
fn unassigned_device_resolves_to_none() {
    let r = ProfileResolver::new(&config());
    assert_eq!(r.resolve(r"\\?\HID#VID_FFFF&PID_FFFF#1"), None);
    // Disabled triggers are ignored.
    assert_eq!(r.resolve(r"\\?\HID#VID_9999&PID_0001#8&1"), None);
}

#[test]
fn detects_active_profile_from_monitor_set() {
    let p = profiles();
    let cur = DisplayLayout {
        monitors: vec![test_monitor("mon-b", 0)],
    };
    assert_eq!(detect_active(&p, &cur), Some(1));
    let both = DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0), test_monitor("MON-B", 1920)],
    };
    assert_eq!(detect_active(&p, &both), None);
}

#[test]
fn kept_displays_do_not_affect_detection_but_exact_matches_win() {
    let mut p = profiles();
    let kept = |m: &str| crate::config::KeptDisplay {
        monitor: m.into(),
        name: m.into(),
    };
    p[0].keep_displays.push(kept("mon-k"));
    p[0].active_displays = true;
    let on = |m: &[(&str, i32)]| DisplayLayout {
        monitors: m.iter().map(|(n, x)| test_monitor(n, *x)).collect(),
    };
    assert_eq!(detect_active(&p, &on(&[("MON-A", 0)])), Some(0));
    assert_eq!(
        detect_active(&p, &on(&[("MON-A", 0), ("MON-K", 1920)])),
        Some(0)
    );
    assert_eq!(
        detect_active(&p, &on(&[("MON-A", 1920), ("MON-K", 0)])),
        Some(0)
    );
    assert_eq!(
        detect_active(&p, &on(&[("MON-A", 0), ("MON-B", 1920)])),
        None
    );
    p[1].display = Some(on(&[("MON-A", 0), ("MON-K", 1920)]));
    assert_eq!(
        detect_active(&p, &on(&[("MON-A", 0), ("MON-K", 1920)])),
        Some(1)
    );
}

#[test]
fn capture_leaves_kept_displays_out() {
    let mut p = Profile::new("P");
    p.keep_displays.push(crate::config::KeptDisplay {
        monitor: "K".into(),
        name: "K".into(),
    });
    let l = |m: &[(&str, i32)]| DisplayLayout {
        monitors: m.iter().map(|(n, x)| test_monitor(n, *x)).collect(),
    };
    p.capture(l(&[("k", 0), ("a", 1920)]));
    let saved = p.display.as_ref().unwrap();
    assert_eq!(saved.monitors.len(), 1);
    assert_eq!(saved.primary().unwrap().name, "a");
    assert!(p.keeps("k"));
    // Nothing else is on: it has to be part of the layout.
    p.capture(l(&[("k", 0)]));
    assert_eq!(p.display.as_ref().unwrap().monitors[0].name, "k");
    assert!(!p.keeps("k"));
}

#[test]
fn new_displays_can_be_left_alone() {
    let known = |m: &str| crate::config::KeptDisplay {
        monitor: m.into(),
        name: m.into(),
    };
    let on = |m: &[(&str, i32)]| DisplayLayout {
        monitors: m.iter().map(|(n, x)| test_monitor(n, *x)).collect(),
    };
    let mut p = Profile::new("P");
    p.display = Some(on(&[("A", 0)]));
    let tv = on(&[("a", 0), ("tv", 1920)]);
    assert!(p.turns_off("tv") && !p.matches_layout(&tv));
    p.set_keep_new(true, vec![known("A"), known("B")]);
    assert_eq!(p.off_displays, [known("B")]);
    assert!(p.is_new("TV") && p.matches_layout(&tv));
    assert!(p.turns_off("b") && !p.keeps("a"));
    let target = p
        .target_layout(|| Ok(on(&[("B", 0), ("TV", 1920)])))
        .unwrap()
        .unwrap();
    assert_eq!(
        target.monitor_set(),
        ["a".to_string(), "tv".to_string()].into()
    );
    target.validate().unwrap();
    // The displays that are on now become the layout, also new ones. The
    // others are off, not new.
    p.capture(on(&[("TV", 0), ("B", 1920)]));
    assert_eq!(p.display.as_ref().unwrap().monitors.len(), 2);
    assert_eq!(p.off_displays, [known("A")]);
    p.set_keep_new(false, vec![]);
    assert!(p.off_displays.is_empty() && p.turns_off("x"));
}

#[test]
fn a_layout_is_applied_only_if_every_setting_is() {
    let l = DisplayLayout {
        monitors: vec![test_monitor("A", 0), test_monitor("B", 1920)],
    };
    let mut now = l.clone();
    now.monitors.reverse();
    now.monitors[1].device_path = "a".into();
    now.monitors[1].scale = Some(125);
    assert!(l.is_applied(&now));
    let changed = |f: fn(&mut crate::display::MonitorLayout)| {
        let mut l = l.clone();
        f(&mut l.monitors[1]);
        !l.is_applied(&now)
    };
    assert!(changed(|m| m.x += 1));
    assert!(changed(|m| m.width = 2560));
    assert!(changed(|m| m.rotation = 90));
    assert!(changed(|m| m.refresh.num += m.refresh.den));
    assert!(changed(|m| m.scale = Some(150)));
    assert!(changed(|m| m.device_path = "C".into()));
    now.monitors.pop();
    assert!(!l.is_applied(&now));
}

#[test]
fn mirrored_and_extended_displays_are_different_profiles() {
    let extended = DisplayLayout {
        monitors: vec![test_monitor("A", 0), test_monitor("B", 1920)],
    };
    let mut mirrored = extended.clone();
    mirrored.monitors[1].mirrors = Some("A".into());
    mirrored.sync_mirrors();
    let p: Vec<_> = [&extended, &mirrored]
        .map(|l| Profile {
            display: Some(l.clone()),
            active_displays: true,
            ..Profile::new("P")
        })
        .into();
    assert_eq!(detect_active(&p, &extended), Some(0));
    assert_eq!(detect_active(&p, &mirrored), Some(1));
    let text = toml::to_string(&mirrored).unwrap();
    assert_eq!(toml::from_str::<DisplayLayout>(&text).unwrap(), mirrored);
}
