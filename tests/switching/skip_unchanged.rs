//! What is already as the profile wants it isn't set again.

use super::common::*;
use deskshift::switching::{SwitchOutcome, Switcher};

fn switch(s: &mut Switcher<MockDisplay>, name: &str) -> Vec<String> {
    let out = s.manual_switch(name);
    assert!(
        matches!(out, Some(SwitchOutcome::Switched { .. })),
        "{out:?}"
    );
    std::mem::take(&mut s.display_mut().ops)
}

#[test]
fn an_input_is_switched_only_if_the_monitor_shows_another() {
    let mut d = kvm_display();
    d.inputs.insert("MON-A".into(), HDMI1);
    let mut s = Switcher::new(&kvm_config(true, true), d);
    assert!(switch(&mut s, "Desk A").is_empty());
    assert_eq!(switch(&mut s, "Laptop"), ["set MON-A DisplayPort-1"]);
    assert!(switch(&mut s, "Laptop").is_empty());
    // It had no signal and went back by itself.
    s.display_mut().inputs.insert("MON-A".into(), HDMI1);
    assert_eq!(switch(&mut s, "Laptop"), ["set MON-A DisplayPort-1"]);
    // Some monitors always report the same input: don't trust it after
    // sending another one.
    s.display_mut().inputs.insert("MON-A".into(), HDMI1);
    assert_eq!(switch(&mut s, "Desk A"), ["set MON-A HDMI-1"]);
    // It doesn't answer.
    s.display_mut().inputs.clear();
    assert_eq!(switch(&mut s, "Desk A"), ["set MON-A HDMI-1"]);
}

#[test]
fn a_layout_is_applied_only_if_it_differs() {
    let mut s = Switcher::new(&config(), kvm_display());
    assert!(switch(&mut s, "Desk A").is_empty());
    s.display_mut().current.monitors[0].width = 1280;
    assert_eq!(switch(&mut s, "Desk A"), ["apply"]);
}

#[test]
fn a_projection_is_repeated_only_after_a_change() {
    use deskshift::display::Projection;
    let mut c = config();
    c.profile_mut_or_create("Extend").projection = Some(Projection::Extend);
    set_cooldown(&mut c, 0);
    let mut s = Switcher::new(&c, kvm_display());
    assert_eq!(switch(&mut s, "Extend"), ["Extend"]);
    assert!(switch(&mut s, "Extend").is_empty());
    s.display_mut()
        .current
        .monitors
        .push(super::monitor::test_monitor("MON-B", 1920));
    assert_eq!(switch(&mut s, "Extend"), ["Extend"]);
}

#[test]
fn an_audio_device_is_selected_only_if_a_role_differs() {
    let audio = speakers();
    let mut s = Switcher::new(&audio_config("{A}", "Speakers", false), kvm_display())
        .with_audio(audio.clone());
    // The communications role uses another device.
    switch(&mut s, "Sound");
    assert_eq!(audio.log.borrow().len(), 1);
    switch(&mut s, "Sound");
    assert_eq!(audio.log.borrow().len(), 1);
}
