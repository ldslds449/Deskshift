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
