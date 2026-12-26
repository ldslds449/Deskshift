use super::common::*;
use deskshift::switching::{SwitchOutcome, Switcher};
#[test]
fn audio_only_profile_switches_default_device() {
    let audio = speakers();
    let log = audio.log.clone();
    let mut s = Switcher::new(
        &audio_config("{b}", "Headset", false),
        MockDisplay::default(),
    )
    .with_audio(audio);
    let out = s.manual_switch("Sound");
    assert!(
        matches!(&out, Some(SwitchOutcome::Switched { warnings, .. }) if warnings.is_empty()),
        "{out:?}"
    );
    assert_eq!(*log.borrow(), vec!["output {B}"]);
}

#[test]
fn missing_audio_device_is_only_a_warning() {
    let audio = speakers();
    let log = audio.log.clone();
    let display = MockDisplay::default();
    let mut s = Switcher::new(&audio_config("{X}", "Gone", true), display).with_audio(audio);
    let out = s.manual_switch("Sound");
    assert!(
        matches!(&out, Some(SwitchOutcome::Switched { warnings, .. }) if warnings.len() == 1),
        "{out:?}"
    );
    assert!(log.borrow().is_empty());
    assert_eq!(s.active_name(), Some("Sound"));
}

#[test]
fn audio_falls_back_to_name_when_id_changed() {
    let audio = speakers();
    let log = audio.log.clone();
    let mut s = Switcher::new(
        &audio_config("{old}", "Headset", false),
        MockDisplay::default(),
    )
    .with_audio(audio);
    assert!(matches!(
        s.manual_switch("Sound"),
        Some(SwitchOutcome::Switched { .. })
    ));
    assert_eq!(*log.borrow(), vec!["output {B}"]);
}

#[test]
fn failed_layout_skips_audio() {
    let audio = speakers();
    let log = audio.log.clone();
    let display = MockDisplay {
        fail: true,
        ..Default::default()
    };
    let mut s = Switcher::new(&audio_config("{A}", "Speakers", true), display).with_audio(audio);
    assert!(matches!(
        s.manual_switch("Sound"),
        Some(SwitchOutcome::Failed { .. })
    ));
    assert!(log.borrow().is_empty());
}

/// Switch to a profile with these devices; returns the warnings and the log.
fn switch_to(ids: &[&str], with_layout: bool) -> (Vec<String>, Vec<String>) {
    let audio = speakers();
    let log = audio.log.clone();
    let mut s = Switcher::new(&audio_list(ids, with_layout), MockDisplay::default());
    s = s.with_audio(audio);
    let Some(SwitchOutcome::Switched { warnings, .. }) = s.manual_switch("Sound") else {
        panic!("not switched");
    };
    let log = log.borrow().clone();
    (warnings, log)
}

#[test]
fn the_first_connected_audio_device_is_used() {
    let none = Vec::<String>::new;
    // The order of the list counts, not the one of Windows ({A}, {B}).
    assert_eq!(
        switch_to(&["{B}", "{A}"], false),
        (none(), vec!["output {B}".into()])
    );
    // Using a fallback is not a problem worth a warning, nor worth waiting.
    let start = std::time::Instant::now();
    assert_eq!(
        switch_to(&["{X}", "{B}", "{A}"], true),
        (none(), vec!["output {B}".into()])
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn one_warning_if_no_audio_device_of_the_list_is_connected() {
    let (warnings, log) = switch_to(&["{X}", "{Y}"], false);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("{X}") && warnings[0].contains("{Y}"));
    assert!(log.is_empty());
}
