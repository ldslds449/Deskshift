use super::common::*;
use deskshift::config::{Config, Rule, RuleEvent};
use deskshift::rules::RuleAction::{Restore, Temporary};
use deskshift::switching::{SwitchOutcome, Switcher};
use std::time::{Duration, Instant};

fn start(c: &Config) -> (Switcher<MockDisplay>, MockAudio) {
    let audio = speakers();
    *audio.defaults.borrow_mut() = [(); 3].map(|()| Some("{A}".into()));
    let mut d = kvm_display();
    d.inputs.insert("MON-A".into(), HDMI1);
    (Switcher::new(c, d).with_audio(audio.clone()), audio)
}

fn switch(s: &mut Switcher<MockDisplay>, name: &str) {
    let out = s.manual_switch(name);
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
}

fn default(a: &MockAudio) -> String {
    a.defaults.borrow()[0].clone().unwrap()
}

fn end(s: &mut Switcher<MockDisplay>) {
    assert!(!s.check_audio(Instant::now() + Duration::from_secs(60)));
    assert!(!s.audio_pending());
}

#[test]
fn a_new_display_does_not_take_over_the_audio() {
    let (mut s, a) = start(&config());
    switch(&mut s, "Desk B");
    assert!(s.check_audio(Instant::now()));
    assert!(a.log.borrow().is_empty());
    // Its audio device appears late and Windows selects it.
    a.windows_changes(&["{A}", "{B}", "{HDMI}"], "{HDMI}");
    assert!(s.check_audio(Instant::now()));
    assert_eq!(default(&a), "{A}");
    // Nothing more to correct.
    let writes = a.log.borrow().len();
    s.check_audio(Instant::now());
    assert_eq!(a.log.borrow().len(), writes);
}

#[test]
fn a_later_choice_of_the_user_is_kept() {
    let (mut s, a) = start(&config());
    switch(&mut s, "Desk B");
    s.check_audio(Instant::now());
    // Same devices, another default: that was not Windows.
    a.windows_changes(&["{A}", "{B}"], "{B}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{B}");
    end(&mut s);
    a.windows_changes(&["{A}", "{B}", "{USB}"], "{USB}");
    assert!(!s.check_audio(Instant::now()));
    assert_eq!(default(&a), "{USB}");
}

#[test]
fn keeping_the_audio_can_be_turned_off() {
    let mut c = config();
    c.settings.keep_audio = false;
    let (mut s, _) = start(&c);
    switch(&mut s, "Desk B");
    assert!(!s.audio_pending());
}

#[test]
fn the_selected_device_is_used_when_it_appears_late() {
    let mut c = audio_config("{HDMI}", "TV", true);
    c.settings.keep_audio = false;
    let (mut s, a) = start(&c);
    let out = s.manual_switch("Sound");
    assert!(
        matches!(&out, Some(SwitchOutcome::Switched { warnings, .. }) if warnings.len() == 1),
        "{out:?}"
    );
    a.windows_changes(&["{A}", "{B}", "{HDMI}"], "{A}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{HDMI}");
}

#[test]
fn audio_of_a_monitor_handed_over_returns_with_it() {
    let (mut s, a) = start(&kvm_config(true, true));
    a.windows_changes(&["{A}", "{HDMI}"], "{HDMI}");
    // Only an input changes. The monitor leaves with its audio device.
    switch(&mut s, "Laptop");
    a.windows_changes(&["{A}"], "{A}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{A}");
    end(&mut s);
    switch(&mut s, "Desk A");
    a.windows_changes(&["{A}", "{HDMI}"], "{A}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{HDMI}");
    end(&mut s);

    // Unless the user chose something else while it was gone.
    switch(&mut s, "Laptop");
    a.windows_changes(&["{A}", "{B}"], "{A}");
    s.check_audio(Instant::now());
    end(&mut s);
    a.windows_changes(&["{A}", "{B}"], "{B}");
    switch(&mut s, "Desk A");
    a.windows_changes(&["{A}", "{B}", "{HDMI}"], "{HDMI}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{B}");
}

#[test]
fn temporary_switch_restores_audio_that_returns_late() {
    let mut rule = Rule::device("", RuleEvent::Connected, "dock", "Sound");
    rule.restore_on_unplug = true;
    let mut c = audio_config("{B}", "{B}", true);
    c.rules.push(rule.clone());
    let (mut s, a) = start(&c);
    a.windows_changes(&["{B}", "{HDMI}"], "{HDMI}");
    s.on_rule(&Temporary(rule, "dock".into()), Instant::now())
        .unwrap();
    a.windows_changes(&["{B}"], "{B}");
    s.check_audio(Instant::now());
    let out = s.on_rule(
        &Restore(RuleEvent::Disconnected, "dock".into()),
        Instant::now(),
    );
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
    assert_eq!(default(&a), "{B}");
    a.windows_changes(&["{B}", "{HDMI}"], "{B}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{HDMI}");
}

#[test]
fn a_failed_switch_keeps_the_audio_too() {
    let (mut s, a) = start(&config());
    s.display_mut().fail = true;
    assert!(matches!(
        s.manual_switch("Desk B"),
        Some(SwitchOutcome::Failed { .. })
    ));
    a.windows_changes(&["{A}", "{B}", "{HDMI}"], "{HDMI}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{A}");
}

#[test]
fn the_list_is_followed_while_devices_come_and_go() {
    let mut c = audio_list(&["{HDMI}", "{B}", "{A}"], true);
    c.settings.keep_audio = false;
    let (mut s, a) = start(&c);
    switch(&mut s, "Sound");
    assert_eq!(default(&a), "{B}");
    // The preferred one appears late.
    a.windows_changes(&["{A}", "{B}", "{HDMI}"], "{B}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{HDMI}");
    // It leaves again and Windows picks another one than the list.
    a.windows_changes(&["{A}", "{B}"], "{A}");
    s.check_audio(Instant::now());
    assert_eq!(default(&a), "{B}");
}
