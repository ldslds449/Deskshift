use super::*;

#[test]
fn trigger_switch_accepts_clicks_on_label_and_track() {
    let ctx = egui::Context::default();
    let mut enabled = false;
    let mut rect = egui::Rect::NOTHING;
    for step in 0..3 {
        let mut input = egui::RawInput::default();
        if step > 0 {
            let pos = rect.left_center() + egui::vec2(if step == 1 { 110.0 } else { 30.0 }, 0.0);
            input.events.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
        ctx.run_ui(input, |ui| {
            rect = labeled_switch(ui, "This trigger", &mut enabled).rect;
        })
        .drop_without_applying_deltas();
        assert_eq!(enabled, step == 1);
    }
}

#[test]
fn drag_snaps_to_edges_and_rejects_overlap_and_gaps() {
    let main = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
    let right = main.translate(egui::vec2(1920.0, 0.0));
    let above = snap_display(&[main, right], 1, egui::pos2(15.0, -950.0), 20.0);
    assert_eq!(above.min, egui::pos2(0.0, -1080.0));
    assert!(connected_layout(&[main, right, above]));
    assert!(!connected_layout(&[right, above]));
    assert!(!connected_layout(&[main, right, right]));
}

#[test]
fn preview_preserves_left_monitor_and_aspect_ratio() {
    let size = egui::vec2(1600.0, 900.0);
    let left = egui::Rect::from_min_size(egui::pos2(-1600.0, 0.0), size);
    let main = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 120.0));
    let fit = fit_screens(&[left, main], area);
    assert_eq!(
        fit.transform_rect(left).right(),
        fit.transform_rect(main).left()
    );
    assert_eq!(fit.transform_rect(main).size(), egui::vec2(160.0, 90.0));
}

#[test]
fn monitor_details_fit_long_paths_with_and_without_signal() {
    for (width, active) in [(340.0, false), (340.0, true), (680.0, true)] {
        let m = MonitorInfo {
            name: "Test".into(),
            device_path: "DISPLAY#".repeat(24),
            edid_manufacturer: "ABC".into(),
            edid_product: 123,
            connector: "DisplayPort (embedded)".into(),
            adapter_path: String::new(),
            target_id: 5,
            active,
            gdi_name: active.then(|| r"\\.\DISPLAY1".into()),
            mode: active.then(|| crate::display::layout::test_monitor("test", 0)),
        };
        egui::__run_test_ui(|ui| {
            ui.set_width(width);
            monitor_details(ui, &m);
            assert!(ui.min_rect().width() <= width + 1.0, "{:?}", ui.min_rect());
        });
    }
}

#[test]
fn profile_summary_wraps_inside_sidebar() {
    egui::__run_test_ui(|ui| {
        ui.set_width(210.0);
        let card = list_item(
            ui,
            "Desk 1",
            "Device unplugged",
            "Monitor input · Audio · Display layout",
            false,
            true,
        );
        assert!(card.rect.width() <= 211.0);
    });
}

#[test]
fn plug_triggers_fit_narrow_and_wide_cards() {
    let cx = TriggerCtx {
        chosen_hotkey: Hotkey::default(),
        device_rules: vec![],
        checking: false,
        devices: vec![("mouse".into(), "Long device name ".repeat(12))],
        identifying: None,
        identify_left: (0.0, 0),
        recording: None,
        held: Default::default(),
        hotkey_error: None,
        auto_switch: true,
    };
    for event in [RuleEvent::Connected, RuleEvent::Disconnected] {
        let mut rule = Rule::device("", event, "mouse", "Desk");
        rule.restore_on_unplug = event == RuleEvent::Connected;
        rule.restore_on_replug = event == RuleEvent::Disconnected;
        rule.at_startup = true;
        for width in [380.0, 680.0] {
            egui::__run_test_ui(|ui| {
                ui.set_width(width);
                item_row(ui, |ui| {
                    trigger_row(ui, 0, &mut rule, &cx, &[], &mut vec![])
                });
                assert!(ui.min_rect().width() <= width + 1.0, "{:?}", ui.min_rect());
            });
        }
    }
}

#[test]
#[ignore = "reads the connected Windows monitors without switching inputs"]
fn check_settings_layouts() {
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = SettingsApp::new(&cc, "target/ui-test-unused.toml".into());
    cc.egui_ctx
        .run_ui(Default::default(), |ui| {
            let refresh = ui.button("Refresh devices").rect;
            let layout = ui.button("Use current layout").rect;
            assert_eq!(layout.height(), refresh.height());
            let activate = ui.add(primary_button("Apply now", 112.0)).rect;
            let delete = ui.add(secondary_button(ui, "Delete profile", 112.0)).rect;
            let save = ui.add(primary_button("Save", 100.0)).rect;
            let remove = delete_button(ui, "Remove").rect;
            println!(
                "Use current layout {:?}, Refresh {:?}, Apply now {:?}, Delete {:?}, Save {:?}, Remove {:?}",
                layout.size(),
                refresh.size(),
                activate.size(),
                delete.size(),
                save.size(),
                remove.size()
            );
            assert!(refresh.height() >= 32.0 && remove.height() >= 32.0 && remove.width() >= 32.0);
            assert_eq!(activate.size(), delete.size());
            assert_eq!(activate.height(), save.height());
        })
        .drop_without_applying_deltas();
    let mut p = crate::config::Profile::new("Desk");
    p.inputs = (0..12)
        .map(|i| MonitorInput {
            monitor: i.to_string(),
            name: format!("Display {i} with a long monitor name"),
            input: InputSource(17),
            off_again: false,
        })
        .collect();
    p.audio_output = (0..3)
        .map(|i| audio::AudioEndpoint {
            id: format!("missing {i}"),
            name: "Long audio device name ".repeat(10),
        })
        .collect();
    p.audio_input = p.audio_output[..1].to_vec();
    app.config.rules = vec![Rule::device("", RuleEvent::Connected, "mouse", "Desk")];
    app.config.rules[0].at_startup = true;
    app.config.rules.push(Rule::hotkey("", None, "Desk"));
    p.display = Some(crate::display::DisplayLayout {
        monitors: vec![crate::display::layout::test_monitor("0", 0)],
    });
    p.keep_displays = vec![KeptDisplay {
        monitor: "kept".into(),
        name: "Long kept display name ".repeat(3),
    }];
    app.config.profiles = vec![p];
    app.selected = Some(0);
    app.active_profile = Some("Desk".into());
    let mut actions = vec![];
    for size in [placement::MIN_SIZE, [960.0, 680.0]] {
        for page in 0..9 {
            app.test = (page == 7).then(|| TestRun {
                woken: vec![],
                profile: "Long profile name ".repeat(10),
                snapshot: None,
                original_inputs: vec![],
                notes: vec!["Windows uses another mode".into()],
                deadline: Instant::now() + TEST_REVERT,
            });
            app.work = (page == 8).then(|| {
                let label = "Restoring the previous display settings...".into();
                work::Work::start(&cc.egui_ctx, label, true, || {
                    work::Done::Tested(Err(anyhow::anyhow!("")))
                })
            });
            app.recording_hotkey = (page == 0).then_some(1);
            app.confirm_delete = (page == 3).then_some(0);
            app.confirm_close = page == 4;
            app.confirm_input =
                (page == 5).then(|| ("id".into(), "Monitor".into(), InputSource(17)));
            app.confirm_test = (page == 6).then_some(0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                ..Default::default()
            };
            for _ in 0..2 {
                cc.egui_ctx
                    .run_ui(input.clone(), |ui| {
                        match page {
                            0 => app.profiles_tab(ui, &mut actions),
                            1 => app.monitors_tab(ui, &mut actions),
                            2 => app.settings_tab(ui, &mut actions),
                            _ => app.modals(ui.ctx(), &mut actions),
                        }
                        assert!(
                            ui.min_rect().width() <= size[0] + 1.0,
                            "page {page}: {:?}",
                            ui.min_rect()
                        );
                    })
                    .drop_without_applying_deltas();
            }
            if page >= 3 {
                let id = [
                    "delete",
                    "close",
                    "switch_input",
                    "test_inputs",
                    "test",
                    "work",
                ][page - 3];
                let rect = cc
                    .egui_ctx
                    .memory(|m| m.area_rect(egui::Id::unique(id)))
                    .unwrap();
                assert!(
                    input.screen_rect.unwrap().contains_rect(rect),
                    "{id}: {rect:?}"
                );
            }
        }
    }
    assert!(actions.is_empty());
}

#[test]
fn typing_through_another_profile_name_does_not_merge_triggers() {
    let mut c = Config::default();
    for name in ["Desk 1", "Desk 2"] {
        c.profile_mut_or_create(name);
        c.rules.push(Rule::hotkey("", None, name));
    }
    let mut edit = NameEdit {
        profile: 1,
        original: "Desk 2".into(),
        text: String::new(),
    };
    for (text, name, ok) in [
        ("Desk ", "Desk ", true),
        ("Desk 1", "Desk 2", false),
        ("", "Desk 2", false),
        ("Desk 10", "Desk 10", true),
    ] {
        edit.change(&mut c, text.into());
        assert_eq!(c.profiles[1].name, name);
        assert_eq!(c.rules[1].profile, name);
        assert_eq!(c.rules[0].profile, "Desk 1");
        assert_eq!(edit.error(&c).is_none(), ok);
    }
}

#[test]
fn disabled_triggers_are_mentioned_in_the_summary() {
    let mut c = Config::default();
    let p = c.profile_mut_or_create("Desk").clone();
    assert_eq!(trigger_summary(&c, &p), "Tray menu only");
    let mut off = Rule::hotkey("", Some(Hotkey::parse("Ctrl+Alt+1").unwrap()), "desk");
    off.enabled = false;
    c.rules.push(off);
    assert_eq!(trigger_summary(&c, &p), "1 disabled");
    c.rules.push(Rule::hotkey(
        "",
        Some(Hotkey::parse("Ctrl+Alt+2").unwrap()),
        "Desk",
    ));
    assert_eq!(trigger_summary(&c, &p), "Ctrl+Alt+2 · 1 disabled");
}

#[test]
fn escape_answers_a_dialog_but_a_click_beside_it_does_not() {
    let ctx = egui::Context::default();
    let run = |events: Vec<egui::Event>| {
        let mut escaped = false;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            escaped |= dialog(ui.ctx(), "test", |ui| {
                ui.label("Sure?");
            });
        })
        .drop_without_applying_deltas();
        escaped
    };
    run(vec![]);
    let pos = egui::pos2(5.0, 5.0);
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    assert!(!run(vec![
        egui::Event::PointerMoved(pos),
        click(true),
        click(false)
    ]));
    assert!(run(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]));
}

#[test]
fn moving_and_duplicating_keep_the_selection_on_its_profile() {
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = SettingsApp::new(&cc, "target/ui-test-unused.toml".into());
    let ctx = &cc.egui_ctx;
    for n in ["A", "B", "C"] {
        app.config.profile_mut_or_create(n);
    }
    let names = |app: &SettingsApp| {
        app.config
            .profiles
            .iter()
            .map(|p| p.name.clone())
            .collect::<Vec<_>>()
            .join(",")
    };
    app.selected = Some(1);
    app.display_draft = Some(0);
    app.apply(ctx, Action::MoveProfile(1, 0));
    assert_eq!(
        (names(&app).as_str(), app.selected, app.display_draft),
        ("B,A,C", Some(0), Some(1))
    );
    app.apply(ctx, Action::DuplicateProfile(0));
    assert_eq!(
        (names(&app).as_str(), app.selected, app.display_draft),
        ("B,B copy,A,C", Some(1), Some(2))
    );
}

#[test]
fn background_work_holds_switching_until_its_result_is_handled() {
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = SettingsApp::new(&cc, "target/ui-test-unused.toml".into());
    let ctx = &cc.egui_ctx;
    let run = || TestRun {
        woken: vec![],
        profile: "Desk".into(),
        snapshot: None,
        original_inputs: vec![],
        notes: vec!["Windows uses another mode".into()],
        deadline: Instant::now() + TEST_REVERT,
    };
    let settle = |app: &mut SettingsApp| {
        let end = Instant::now() + Duration::from_secs(5);
        while app.work.is_some() && Instant::now() < end {
            app.poll_work(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.work.is_none());
    };
    app.work = Some(work::Work::start(ctx, "x".into(), true, move || {
        work::Done::Tested(Ok(run()))
    }));
    assert!(app.waiting());
    settle(&mut app);
    assert!(app.test.is_some() && app.waiting());
    // The countdown and the button may both ask to revert.
    app.apply(ctx, Action::RevertTest);
    app.apply(ctx, Action::RevertTest);
    assert!(app.test.is_none() && app.waiting());
    settle(&mut app);
    assert!(!app.waiting() && app.status.as_ref().is_some_and(|s| !s.error));
    // Closing the window while a test is being applied still reverts it.
    app.work = Some(work::Work::start(ctx, "x".into(), true, move || {
        work::Done::Tested(Ok(run()))
    }));
    app.finish_work();
    assert!(app.work.is_none() && app.test.is_none());
}

#[test]
fn a_hotkey_can_be_chosen_or_pressed() {
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = SettingsApp::new(&cc, "target/ui-test-unused.toml".into());
    let ctx = &cc.egui_ctx;
    let hk = |s: &str| Hotkey::parse(s).unwrap();
    app.config.rules = vec![
        Rule::hotkey("", Some(hk("Ctrl+Alt+1")), "A"),
        Rule::hotkey("", None, "B"),
    ];
    app.apply(ctx, Action::RecordHotkey(Some(1)));
    // Starts with a combination that is rarely taken, without a key.
    assert!(app.chosen_hotkey.ctrl && app.chosen_hotkey.alt && app.chosen_hotkey.vk == 0);
    // Refused ones keep the prompt open.
    for refused in [
        app.chosen_hotkey,
        hk("Ctrl+Alt+Shift+F12"),
        hk("Ctrl+Alt+1"),
    ] {
        app.apply(ctx, Action::UseHotkey(1, refused));
        assert!(app.hotkey_error.is_some() && app.recording_hotkey == Some(1));
        assert_eq!(app.config.rules[1].keys, None);
    }
    app.apply(ctx, Action::ChooseHotkey(hk("Win+F9")));
    assert!(app.hotkey_error.is_none());
    app.apply(ctx, Action::UseHotkey(1, app.chosen_hotkey));
    assert_eq!(app.config.rules[1].keys, Some(hk("Win+F9")));
    assert!(app.recording_hotkey.is_none());

    // Changing it starts with the current one.
    app.apply(ctx, Action::RecordHotkey(Some(1)));
    assert_eq!(app.chosen_hotkey, hk("Win+F9"));
    let mut press = |key, modifiers| {
        let events = vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }];
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.poll_hotkey(ui.ctx()))
            .drop_without_applying_deltas();
        (app.hotkey_error.is_some(), app.config.rules[1].keys)
    };
    // Moving through the controls is not an attempt.
    let none = egui::Modifiers::NONE;
    assert_eq!(press(egui::Key::Tab, none), (false, Some(hk("Win+F9"))));
    assert_eq!(press(egui::Key::A, none), (true, Some(hk("Win+F9"))));
    let ctrl_alt = egui::Modifiers::CTRL | egui::Modifiers::ALT;
    assert_eq!(
        press(egui::Key::B, ctrl_alt),
        (false, Some(hk("Ctrl+Alt+B")))
    );
}
