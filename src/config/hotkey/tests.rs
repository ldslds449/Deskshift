use super::*;

#[test]
fn parse_and_format() {
    let h = Hotkey::parse("ctrl + alt + shift + 1").unwrap();
    assert_eq!(
        h,
        Hotkey {
            ctrl: true,
            alt: true,
            shift: true,
            win: false,
            vk: 0x31
        }
    );
    assert_eq!(h.to_string(), "Ctrl+Alt+Shift+1");
    assert_eq!(h.modifiers(), MOD_CONTROL | MOD_ALT | MOD_SHIFT);
    assert_eq!(
        Hotkey::parse("Win+Alt+F9").unwrap().to_string(),
        "Alt+Win+F9"
    );
    assert_eq!(
        Hotkey::parse("Ctrl+Alt+PgDn").unwrap().to_string(),
        "Ctrl+Alt+PageDown"
    );
    assert_eq!(Hotkey::parse("Ctrl+Numpad3").unwrap().vk, 0x63);
    assert_eq!(Hotkey::parse("alt+s").unwrap().vk, 0x53);
}

#[test]
fn every_listed_key_can_be_saved() {
    let all: Vec<_> = keys().collect();
    assert_eq!(all.len(), 26 + 10 + 24 + NAMED.len() + 10);
    for (vk, name) in all {
        let hk = Hotkey {
            ctrl: true,
            win: true,
            vk,
            ..Default::default()
        };
        assert_eq!(hk.check(), Ok(()));
        assert_eq!(Hotkey::parse(&hk.to_string()), Ok(hk), "{name}");
    }
}

#[test]
fn rejects_bad_hotkeys() {
    assert!(Hotkey::parse("Shift+1").is_err());
    assert!(Hotkey::parse("1").is_err());
    assert!(Hotkey::parse("Ctrl+Alt").is_err());
    assert!(Hotkey::parse("Ctrl+A+B").is_err());
    assert!(Hotkey::parse("Ctrl+Banana").is_err());
}

#[test]
fn gui_key_names() {
    // Names as reported by egui's Key::name().
    assert_eq!(
        Hotkey::from_parts(true, true, false, false, "Up")
            .unwrap()
            .vk,
        0x26
    );
    assert_eq!(
        Hotkey::from_parts(true, false, false, false, "F5")
            .unwrap()
            .vk,
        0x74
    );
    assert!(Hotkey::from_parts(false, false, true, false, "A").is_none());
}

#[test]
fn serde_as_string() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct T {
        k: Hotkey,
    }
    let t = T {
        k: Hotkey::parse("Ctrl+Alt+Shift+2").unwrap(),
    };
    let s = toml::to_string(&t).unwrap();
    assert_eq!(s.trim(), "k = \"Ctrl+Alt+Shift+2\"");
    assert_eq!(toml::from_str::<T>(&s).unwrap(), t);
    assert!(toml::from_str::<T>("k = \"Shift+2\"").is_err());
}

#[test]
fn common_app_shortcuts_are_flagged() {
    for (keys, taken) in [
        ("Ctrl+S", true),
        ("Ctrl+Shift+T", true),
        ("Alt+F4", true),
        ("Ctrl+Alt+1", false),
        ("Ctrl+Alt+Shift+S", false),
        ("Win+F9", false),
        ("Ctrl+F13", false),
    ] {
        assert_eq!(Hotkey::parse(keys).unwrap().likely_taken(), taken, "{keys}");
    }
}
