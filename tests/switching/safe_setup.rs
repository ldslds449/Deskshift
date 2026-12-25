use super::common::*;
use super::monitor::test_monitor;
use deskshift::config::{AudioEndpoint, SafeSetup};
use deskshift::display::DisplayLayout;
use deskshift::input::InputKind;
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::Instant;

fn warnings(out: Option<SwitchOutcome>) -> Vec<String> {
    match out {
        Some(SwitchOutcome::Switched { to, warnings, .. }) if to == "safe setup" => warnings,
        other => panic!("{other:?}"),
    }
}

#[test]
fn without_a_saved_setup_all_displays_return_to_this_pc() {
    let mut d = kvm_display();
    // Handed to the laptop.
    d.inputs.insert("mon-a".into(), DP1);
    let mut s = Switcher::new(&kvm_config(true, true), d);
    assert!(warnings(s.restore_safe()).is_empty());
    assert_eq!(s.display_mut().ops, ["Extend", "set mon-a HDMI-1"]);
    // The next key press must not undo it.
    assert!(s.engine().is_paused());
    assert!(
        s.on_input("kbd-a", InputKind::KeyPress, Instant::now())
            .is_none()
    );
    // Already on the right input: nothing to send.
    s.display_mut().ops.clear();
    s.restore_safe();
    assert_eq!(s.display_mut().ops, ["Extend"]);
}

#[test]
fn the_saved_setup_needs_no_profile() {
    let layout = DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0), test_monitor("MON-B", 1920)],
    };
    let c = deskshift::config::Config {
        safety: Some(SafeSetup {
            display: Some(layout.clone()),
            audio_output: Some(AudioEndpoint {
                id: "{B}".into(),
                name: String::new(),
            }),
            audio_input: None,
        }),
        ..Default::default()
    };
    let audio = speakers();
    let mut s = Switcher::new(&c, kvm_display()).with_audio(audio.clone());
    assert!(warnings(s.restore_safe()).is_empty());
    assert_eq!(s.display_mut().current, layout);
    assert_eq!(*audio.log.borrow(), ["output {B}"]);

    // It can't be applied: turn on everything instead, and say so.
    s.display_mut().fail = true;
    s.display_mut().ops.clear();
    assert!(warnings(s.restore_safe())[0].contains("mock failure"));
    assert_eq!(s.display_mut().ops, ["Extend"]);
    s.display_mut().fail_projection = true;
    assert!(matches!(
        s.restore_safe(),
        Some(SwitchOutcome::Failed { .. })
    ));
}
