use deskshift::config::{Activity, Config, Hotkey, MonitorInput, Profile, Rule, RuleEvent};
use deskshift::display::mccs::InputSource;
use deskshift::display::{DisplayLayout, MonitorLayout, Rational, SignalTiming};

fn temp_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("deskshift-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("sub").join("config.toml")
}

const KBD_A: &str =
    r"\\?\HID#VID_1234&PID_5678&MI_00#8&1a2b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";

fn sample() -> Config {
    let mut c = Config::default();
    let mut a = Profile::new("Desk A");
    a.cooldown_ms = Some(1234);
    a.debounce_ms = Some(0);
    a.display = Some(DisplayLayout {
        monitors: vec![MonitorLayout {
            mirrors: None,
            name: "Monitor A".into(),
            device_path:
                r"\\?\DISPLAY#ABC1234#4&1a2b3c4d&0&UID1234#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                    .into(),
            adapter_path: String::new(),
            source_id: 1,
            width: 2560,
            height: 1440,
            x: 0,
            y: 0,
            rotation: 90,
            refresh: Rational {
                num: 60000,
                den: 1001,
            },
            scaling: 1,
            scanline_ordering: 1,
            pixel_format: 4,
            scale: Some(150),
            timing: Some(SignalTiming {
                pixel_rate: 241_500_000,
                hsync: Rational {
                    num: 60000,
                    den: 272,
                },
                vsync: Rational {
                    num: 60000,
                    den: 1001,
                },
                active_width: 2560,
                active_height: 1440,
                total_width: 2720,
                total_height: 1481,
                video_standard: 1,
                scanline_ordering: 1,
            }),
        }],
    });
    c.profiles.push(a);
    let mut laptop = Profile::new("Laptop");
    laptop.inputs.push(MonitorInput {
        off_again: false,
        monitor: "MON".into(),
        name: "Monitor A".into(),
        input: InputSource(0x0F),
    });
    laptop.inputs.push(MonitorInput {
        off_again: false,
        monitor: "MON2".into(),
        name: String::new(),
        input: InputSource(0x1B),
    });
    laptop.allow_no_display = true;
    laptop.audio_output = vec![
        deskshift::config::AudioEndpoint {
            id: "{0.0.0.00000000}.{abc}".into(),
            name: "喇叭 (Audio A)".into(),
        },
        deskshift::config::AudioEndpoint {
            id: "{0.0.0.00000000}.{aaa}".into(),
            name: "Audio B".into(),
        },
    ];
    laptop.audio_input = vec![deskshift::config::AudioEndpoint {
        id: "{0.0.1.00000000}.{def}".into(),
        name: String::new(),
    }];
    c.safety = Some(deskshift::config::SafeSetup {
        display: c.profiles[0].display.clone(),
        audio_output: laptop.audio_output.first().cloned(),
        audio_input: None,
    });
    c.profiles.push(laptop);
    c.profiles.push(Profile::new("Desk B"));
    c.set_home_input("MON", "Monitor A", InputSource(0x11));
    let mut kbd = Rule::device("", RuleEvent::Used, KBD_A, "Desk A");
    kbd.set_activity(Activity {
        mouse_move: true,
        ..Activity::default()
    });
    c.rules.push(kbd);
    c.rules.push(Rule::device(
        "",
        RuleEvent::Used,
        r"\\?\HID#VID_1234&PID_9ABC&MI_00#7&1a2b3c4&0&0000#{378de44c-56ef-11d1-bc8c-00a0c91405dd}",
        "Desk A",
    ));
    c.rules.push(Rule::device(
        "away",
        RuleEvent::Disconnected,
        "KBD",
        "Laptop",
    ));
    c.rules.push(Rule::hotkey(
        "to laptop",
        Some(Hotkey::parse("Ctrl+Alt+Shift+S").unwrap()),
        "Laptop",
    ));
    c
}

#[test]
fn roundtrip_preserves_everything() {
    let path = temp_path("roundtrip");
    let c = sample();
    c.save(&path).unwrap();
    let loaded = Config::load(&path).unwrap();
    assert_eq!(loaded, c);
    assert!(
        !path.with_extension("toml.tmp").exists(),
        "temp file left behind"
    );
}

#[test]
fn missing_file_gives_defaults() {
    let path = temp_path("missing");
    assert_eq!(Config::load(&path).unwrap(), Config::default());
}

#[test]
fn partial_file_fills_defaults() {
    let path = temp_path("partial");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "[settings]\nauto_switch = false\n\n[[profiles]]\nname = \"X\"\n",
    )
    .unwrap();
    let c = Config::load(&path).unwrap();
    assert_eq!(
        (c.profiles[0].cooldown_ms(), c.profiles[0].debounce_ms()),
        (2000, 500)
    );
    assert_eq!(c.profiles[0].name, "X");
    assert!(c.profiles[0].display.is_none());
}

#[test]
fn invalid_config_is_rejected_on_load_and_save() {
    let path = temp_path("invalid");
    let mut c = sample();
    // Using the same keyboard can't switch to two profiles.
    c.rules.push(Rule::device(
        "",
        RuleEvent::Used,
        &KBD_A.to_lowercase(),
        "Desk B",
    ));
    assert!(c.save(&path).is_err());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, toml::to_string(&c).unwrap()).unwrap();
    assert!(Config::load(&path).is_err());
}

#[test]
fn rule_with_missing_profile_rejected() {
    let mut c = sample();
    c.rules[0].profile = "Nope".into();
    assert!(c.validate().is_err());
}

#[test]
fn hand_written_input_names_accepted() {
    let path = temp_path("names");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "[[profiles]]\nname = \"L\"\n[[profiles.inputs]]\nmonitor = \"M\"\ninput = \"dp1\"\n\n[[monitors]]\nmonitor = \"M\"\nhome_input = 17\n",
    )
    .unwrap();
    let c = Config::load(&path).unwrap();
    assert_eq!(c.profiles[0].inputs[0].input, InputSource(0x0F));
    assert_eq!(c.home_input("m"), Some(InputSource(0x11)));
}

#[test]
fn old_profile_hotkey_file_loads_as_trigger() {
    let path = temp_path("legacy-hotkey");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "[[profiles]]\nname = \"Laptop\"\nhotkey = \"Ctrl+Alt+Shift+2\"\n\n[[rules]]\nname = \"away\"\nevent = \"disconnected\"\ndevice = \"KBD\"\nprofile = \"Laptop\"\n",
    )
    .unwrap();
    let c = Config::load(&path).unwrap();
    assert_eq!(c.rules.len(), 2);
    assert_eq!(c.rules[0].event, RuleEvent::Disconnected);
    assert_eq!(
        c.rules[1].active_hotkey(),
        Some(Hotkey::parse("Ctrl+Alt+Shift+2").unwrap())
    );
    // Saved in the new form only, and stable across another load.
    c.save(&path).unwrap();
    let again = Config::load(&path).unwrap();
    assert_eq!(again, c);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("Ctrl+Alt+Shift+2").count(), 2, "{text}"); // rule name + keys
}

#[test]
fn old_keyboards_and_mice_load_as_used_triggers() {
    let path = temp_path("legacy-devices");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "[[profiles]]\nname = \"Desk A\"\nkeyboards = [\"K1\"]\nmice = [\"M1\"]\n",
    )
    .unwrap();
    let c = Config::load(&path).unwrap();
    assert_eq!(
        c.used_devices("Desk A").collect::<Vec<_>>(),
        vec!["K1", "M1"]
    );
    c.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("keyboards") && text.contains("event = \"used\""),
        "{text}"
    );
    assert_eq!(Config::load(&path).unwrap(), c);
}

#[test]
fn old_global_activity_moves_onto_used_triggers() {
    let path = temp_path("legacy-activity");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "[settings.triggers]\nmouse_move = true\nmouse_wheel = false\n\n[[profiles]]\nname = \"A\"\nkeyboards = [\"K\"]\n\n\
         [[rules]]\nevent = \"disconnected\"\ndevice = \"K\"\nprofile = \"A\"\n",
    )
    .unwrap();
    let c = Config::load(&path).unwrap();
    let used = c.rules.iter().find(|r| r.event == RuleEvent::Used).unwrap();
    assert!(
        used.activity().mouse_move && !used.activity().mouse_wheel && used.activity().key_press
    );
    // Other trigger kinds are untouched.
    assert!(
        c.rules
            .iter()
            .find(|r| r.event == RuleEvent::Disconnected)
            .unwrap()
            .activity
            .is_none()
    );
    c.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("[settings.triggers]"), "{text}");
    assert_eq!(Config::load(&path).unwrap(), c);
}

#[test]
fn default_activity_is_not_written() {
    let mut r = Rule::device("", RuleEvent::Used, "K", "A");
    r.set_activity(Activity::default());
    assert!(r.activity.is_none());
}

/// The settings window compares the file with what it saved to notice
/// outside edits, so unfinished entries must also come back unchanged.
#[test]
fn unfinished_config_roundtrips() {
    let path = temp_path("unfinished");
    let mut c = sample();
    c.profiles.push(Profile::new(" Spaces & symbols "));
    c.rules.push(Rule::hotkey("", None, "Desk B"));
    for event in [
        RuleEvent::Used,
        RuleEvent::Connected,
        RuleEvent::Disconnected,
    ] {
        let mut r = Rule::device("", event, "", "Desk B");
        r.enabled = false;
        r.restore_on_unplug = true;
        r.restore_on_replug = true;
        r.at_startup = true;
        r.activity = Some(Activity::default());
        c.rules.push(r);
    }
    c.save(&path).unwrap();
    let loaded = Config::load(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(loaded, c);
}

#[test]
fn saving_automation_keeps_the_rest_of_the_file() {
    let path = temp_path("automation");
    let mut c = sample();
    c.save(&path).unwrap();
    Config::save_auto_switch(&path, false).unwrap();
    c.settings.auto_switch = false;
    assert_eq!(Config::load(&path).unwrap(), c);
    std::fs::write(&path, "broken = [").unwrap();
    assert!(Config::save_auto_switch(&path, true).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken = [");
}

/// Same check with the config of the user running the tests (read only).
#[test]
#[ignore = "reads the real configuration"]
fn real_config_roundtrips() {
    let c = Config::load(&Config::default_path()).unwrap();
    let path = temp_path("real");
    c.save(&path).unwrap();
    let loaded = Config::load(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(loaded == c, "the saved file does not load back unchanged");
}

#[test]
fn old_global_timing_moves_to_the_profiles() {
    let path = temp_path("timing");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = "[settings]\ncooldown_ms = 5\ndebounce_ms = 7\n\n[[profiles]]\nname = \"X\"\n\n[[profiles]]\nname = \"Y\"\ncooldown_ms = 9\n";
    std::fs::write(&path, old).unwrap();
    let c = Config::load(&path).unwrap();
    let timing = |c: &Config| {
        c.profiles
            .iter()
            .map(|p| (p.cooldown_ms(), p.debounce_ms()))
            .collect::<Vec<_>>()
    };
    assert_eq!(timing(&c), [(5, 7), (9, 7)]);
    c.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap(), c);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.split("[[profiles]]").next().unwrap().contains("_ms"),
        "{text}"
    );
}

#[test]
fn a_single_audio_device_of_older_files_becomes_a_list() {
    let path = temp_path("audio");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = "[[profiles]]\nname = \"X\"\n\n[profiles.audio_output]\nid = \"{a}\"\nname = \"Speakers\"\n\n[profiles.audio_input]\nid = \"{m}\"\n";
    std::fs::write(&path, old).unwrap();
    let c = Config::load(&path).unwrap();
    let p = &c.profiles[0];
    assert_eq!(p.audio_output.len(), 1);
    assert_eq!(p.audio_output[0].name, "Speakers");
    assert_eq!(p.audio_input[0].id, "{m}");
    c.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap(), c);
}
