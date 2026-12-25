use super::*;
use crate::config::{Rule, RuleEvent};
use crate::rules::RuleEngine;
use std::time::Instant;

const FIRST: &str = r"pnp:USB\VID_1234&PID_5678\PORT1";
const MOVED: &str = r"pnp:usb\vid_1234&pid_5678\port2";

#[test]
fn match_scope_and_persistence() {
    let mut rule = Rule::device("", RuleEvent::Connected, FIRST, "Desk");
    let old = toml::to_string(&rule).unwrap();
    assert!(!old.contains("device_match"));
    assert_eq!(
        toml::from_str::<Rule>(&old).unwrap().device_match,
        DeviceMatch::Exact
    );
    assert!(!DeviceMatch::Exact.matches(FIRST, MOVED));
    assert!(DeviceMatch::Model.matches(FIRST, MOVED));
    assert!(!DeviceMatch::Model.matches(FIRST, &MOVED.replace("5678", "5679")));
    assert!(!DeviceMatch::Model.matches("unknown", "unknown"));
    for mode in [DeviceMatch::Model, DeviceMatch::Physical("serial".into())] {
        rule.device_match = mode;
        assert_eq!(
            toml::from_str::<Rule>(&toml::to_string(&rule).unwrap()).unwrap(),
            rule
        );
    }
}

#[test]
fn physical_removal_uses_cached_identity_and_never_falls_back_to_model() {
    let mut rule = Rule::device("", RuleEvent::Disconnected, FIRST, "Desk");
    rule.device_match = DeviceMatch::Physical("one".into());
    let mut engine = RuleEngine::new(&[rule.clone()], [MOVED.to_string()]);
    IDS.with_borrow_mut(|ids| ids.insert(MOVED.into(), Some("two".into())));
    assert!(!rule.device_match.matches(FIRST, MOVED));
    IDS.with_borrow_mut(|ids| ids.insert(MOVED.into(), Some("one".into())));
    assert_eq!(
        engine.on_removal(MOVED, Instant::now()),
        [crate::rules::RuleAction::Activate("Desk".into())]
    );
    assert!(IDS.with_borrow(|ids| !ids.contains_key(MOVED)));
}
