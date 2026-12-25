use super::*;

#[test]
fn device_used_for_two_profiles_rejected() {
    let mut c = Config::default();
    c.profile_mut_or_create("A");
    c.profile_mut_or_create("B");
    c.rules.push(Rule::device("", RuleEvent::Used, "X", "A"));
    c.rules.push(Rule::device("", RuleEvent::Used, "x", "B"));
    assert!(c.validate().is_err());
    // Disabled triggers don't count; plug triggers may share devices.
    c.rules[1].enabled = false;
    c.rules
        .push(Rule::device("", RuleEvent::Disconnected, "x", "B"));
    assert!(c.validate().is_ok());
}

#[test]
fn unassign_then_assign() {
    let mut c = Config::default();
    c.profile_mut_or_create("A");
    c.profile_mut_or_create("B");
    c.rules.push(Rule::device("", RuleEvent::Used, "X", "A"));
    assert_eq!(c.unassign_device("x", "B"), vec!["A"]);
    c.rules.push(Rule::device("", RuleEvent::Used, "X", "B"));
    assert!(c.validate().is_ok());
    assert_eq!(c.device_owner("x"), Some("B"));
    assert_eq!(c.used_devices("a").count(), 0);
}

#[test]
fn legacy_keyboards_and_mice_migrate_to_used_triggers() {
    let text = "[[profiles]]\nname = \"Desk A\"\nkeyboards = [\"K\"]\nmice = [\"M\"]\n";
    let mut c: Config = toml::from_str(text).unwrap();
    c.migrate();
    c.migrate();
    assert_eq!(c.used_devices("Desk A").collect::<Vec<_>>(), vec!["K", "M"]);
    let out = toml::to_string_pretty(&c).unwrap();
    assert!(!out.contains("keyboards") && !out.contains("mice"), "{out}");
    assert!(out.contains("event = \"used\""), "{out}");
}

#[test]
fn old_safe_profile_becomes_a_separate_setup() {
    let mut c = Config::default();
    let layout = DisplayLayout {
        monitors: vec![crate::display::layout::test_monitor("a", 0)],
    };
    c.profile_mut_or_create("Desk").display = Some(layout.clone());
    c.settings.legacy_safe_profile = Some("desk".into());
    c.migrate();
    assert_eq!(c.safety.as_ref().unwrap().display, Some(layout));
    // Later changes of the profile don't matter.
    c.profiles.clear();
    c.validate().unwrap();
    let c: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
    assert!(c.safety.is_some() && c.settings.legacy_safe_profile.is_none());
    // It doesn't matter if the profile is gone.
    let mut c = Config::default();
    c.settings.legacy_safe_profile = Some("nope".into());
    c.migrate();
    assert_eq!(c.safety, None);
}

fn hk(s: &str) -> Option<Hotkey> {
    Some(Hotkey::parse(s).unwrap())
}

#[test]
fn duplicate_and_reserved_hotkeys_rejected() {
    let mut c = Config::default();
    c.profile_mut_or_create("A");
    c.profile_mut_or_create("B");
    c.rules.push(Rule::hotkey("a", hk("Ctrl+Alt+1"), "A"));
    c.rules.push(Rule::hotkey("b", hk("Ctrl+Alt+2"), "B"));
    assert!(c.validate().is_ok());
    c.rules[1].keys = hk("Alt+Ctrl+1");
    assert!(c.validate().is_err());
    // A disabled duplicate does not register, so it does not clash.
    c.rules[1].enabled = false;
    assert!(c.validate().is_ok());
    c.rules[1].keys = hk("Ctrl+Alt+Shift+F12");
    assert!(c.validate().is_err());
}

#[test]
fn legacy_profile_hotkey_migrates_to_trigger() {
    let text = "[[profiles]]\nname = \"Laptop\"\nhotkey = \"Ctrl+Alt+Shift+2\"\n";
    let mut c: Config = toml::from_str(text).unwrap();
    c.migrate();
    c.migrate(); // idempotent
    assert_eq!(c.rules.len(), 1);
    assert_eq!(c.rules[0].event, RuleEvent::Hotkey);
    assert_eq!(
        c.hotkeys_for("laptop").collect::<Vec<_>>(),
        vec![Hotkey::parse("Ctrl+Alt+Shift+2").unwrap()]
    );
    let out = toml::to_string_pretty(&c).unwrap();
    assert!(
        !out.contains("[[profiles]]\nname = \"Laptop\"\nhotkey"),
        "{out}"
    );
    assert!(out.contains("event = \"hotkey\""), "{out}");
    assert!(out.contains("keys = \"Ctrl+Alt+Shift+2\""), "{out}");
}

#[test]
fn renaming_past_another_name_keeps_triggers_apart() {
    let mut c = Config::default();
    for name in ["Desk 1", "Desk 2"] {
        c.profile_mut_or_create(name);
        c.rules.push(Rule::device("", RuleEvent::Used, name, name));
    }
    let before = c.clone();
    for bad in ["desk 1", " Desk 1 ", "", "  "] {
        assert!(c.rename_profile(1, bad).is_err());
        assert_eq!(c, before);
    }
    c.rename_profile(1, "Desk 10").unwrap();
    assert_eq!(c.rules[0].profile, "Desk 1");
    assert_eq!(c.rules[1].profile, "Desk 10");
    c.rename_profile(1, "DESK 10").unwrap();
    c.validate().unwrap();
}

#[test]
fn backups_never_overwrite_each_other() {
    let dir = std::env::temp_dir().join(format!("deskshift-backup-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let mut made = Vec::new();
    for text in ["first", "second"] {
        std::fs::write(&path, text).unwrap();
        made.push((Config::back_up(&path).unwrap(), text));
    }
    assert_ne!(made[0].0, made[1].0);
    for (backup, text) in &made {
        assert_eq!(std::fs::read_to_string(backup).unwrap(), *text);
    }
    assert!(Config::back_up(&dir.join("missing.toml")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn duplicating_copies_actions_under_a_free_name_without_triggers() {
    let mut c = Config::default();
    c.profile_mut_or_create("Desk").projection = Some(crate::display::Projection::Extend);
    c.profile_mut_or_create("Other");
    c.profile_mut_or_create("desk COPY 2");
    c.rules.push(Rule::device("", RuleEvent::Used, "X", "Desk"));
    assert_eq!(c.duplicate_profile(0), 1);
    assert_eq!(c.duplicate_profile(0), 1);
    let names: Vec<_> = c.profiles.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        ["Desk", "Desk copy 3", "Desk copy", "Other", "desk COPY 2"]
    );
    assert_eq!(c.profiles[1].projection, c.profiles[0].projection);
    assert_eq!(c.rules.len(), 1);
    c.validate().unwrap();
}
