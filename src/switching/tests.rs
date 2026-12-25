use super::*;

fn timing(cooldown: u64, debounce: u64) -> Timing {
    Timing {
        cooldown: Duration::from_millis(cooldown),
        debounce: Duration::from_millis(debounce),
    }
}

fn cfg() -> EngineConfig {
    EngineConfig {
        timing: vec![timing(1000, 300); 3],
        auto_switch: true,
    }
}

fn ms(base: Instant, n: u64) -> Instant {
    base + Duration::from_millis(n)
}

#[test]
fn switches_to_other_profile() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    assert_eq!(e.on_input(Some(1), true, t), Decision::Switch(1));
    e.finish_switch(true, t);
    assert_eq!(e.active(), Some(1));
}

#[test]
fn unassigned_and_active_are_ignored() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    assert_eq!(
        e.on_input(None, true, t),
        Decision::Ignore(IgnoreReason::UnassignedDevice)
    );
    assert_eq!(
        e.on_input(Some(0), true, t),
        Decision::Ignore(IgnoreReason::AlreadyActive)
    );
}

#[test]
fn mouse_move_disabled_by_default() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    assert_eq!(
        e.on_input(Some(1), false, t),
        Decision::Ignore(IgnoreReason::TriggerDisabled)
    );
    assert!(matches!(e.on_input(Some(1), true, t), Decision::Switch(1)));
}

#[test]
fn concurrent_switch_prevented() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), None);
    assert_eq!(e.on_input(Some(1), true, t), Decision::Switch(1));
    assert_eq!(
        e.on_input(Some(0), true, t),
        Decision::Ignore(IgnoreReason::SwitchInProgress)
    );
    assert!(!e.begin_manual(0));
}

#[test]
fn cooldown_blocks_until_elapsed() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    assert_eq!(e.on_input(Some(1), true, t), Decision::Switch(1));
    e.finish_switch(true, t);
    assert_eq!(
        e.on_input(Some(0), true, ms(t, 999)),
        Decision::Ignore(IgnoreReason::Cooldown)
    );
    assert_eq!(e.on_input(Some(0), true, ms(t, 1000)), Decision::Switch(0));
}

#[test]
fn cooldown_applies_after_failure_too() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    assert_eq!(e.on_input(Some(1), true, t), Decision::Switch(1));
    e.finish_switch(false, t);
    assert_eq!(e.active(), Some(0));
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 10)),
        Decision::Ignore(IgnoreReason::Cooldown)
    );
}

#[test]
fn debounce_protects_active_desk() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    // Active desk typing (movement counts as activity too).
    e.on_input(Some(0), false, t);
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 299)),
        Decision::Ignore(IgnoreReason::Debounce)
    );
    assert_eq!(e.on_input(Some(1), true, ms(t, 300)), Decision::Switch(1));
}

#[test]
fn paused_blocks_auto_but_not_manual() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    e.set_paused(true);
    assert_eq!(
        e.on_input(Some(1), true, t),
        Decision::Ignore(IgnoreReason::Paused)
    );
    assert!(e.begin_manual(1));
    e.finish_switch(true, t);
    assert_eq!(e.active(), Some(1));
}

#[test]
fn hold_blocks_auto_until_expired_or_released() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    e.hold_until(ms(t, 500));
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 499)),
        Decision::Ignore(IgnoreReason::Held)
    );
    assert_eq!(e.on_input(Some(1), true, ms(t, 500)), Decision::Switch(1));
    e.finish_switch(true, t);
    e.set_external_hold(true);
    assert_eq!(
        e.on_input(Some(0), true, ms(t, 5000)),
        Decision::Ignore(IgnoreReason::Held)
    );
    e.set_external_hold(false);
    assert_eq!(e.on_input(Some(0), true, ms(t, 5000)), Decision::Switch(0));
}

#[test]
fn set_active_ignored_during_switch() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    assert_eq!(e.on_input(Some(1), true, t), Decision::Switch(1));
    e.set_active(None);
    e.finish_switch(true, t);
    assert_eq!(e.active(), Some(1));
    e.set_active(None);
    assert_eq!(e.active(), None);
}

#[test]
fn no_ping_pong_with_alternating_input() {
    // Two desks producing interleaved input must not switch faster than
    // the cooldown allows.
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    let mut switches = 0;
    for i in 0..100u64 {
        let p = (i % 2) as usize;
        let now = ms(t, i * 20);
        if let Decision::Switch(_) = e.on_input(Some(p), true, now) {
            switches += 1;
            e.finish_switch(true, now);
        }
    }
    // 2 seconds of input, 1 s cooldown → at most 2 switches.
    assert!(switches <= 2, "switched {switches} times");
}

#[test]
fn repeated_failures_back_off_until_success() {
    let t = Instant::now();
    let mut e = SwitchEngine::new(cfg(), Some(0));
    let fail = |e: &mut SwitchEngine, at| {
        assert_eq!(e.on_input(Some(1), true, at), Decision::Switch(1));
        e.finish_switch(false, at);
    };
    fail(&mut e, t);
    fail(&mut e, ms(t, 1_000)); // the first retry only waits for the cooldown
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 10_999)),
        Decision::Ignore(IgnoreReason::Backoff)
    );
    fail(&mut e, ms(t, 11_000));
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 70_999)),
        Decision::Ignore(IgnoreReason::Backoff)
    );
    // Other profiles and manual switches aren't affected.
    assert_eq!(
        e.on_input(Some(2), true, ms(t, 13_000)),
        Decision::Switch(2)
    );
    e.finish_switch(true, ms(t, 13_000));
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 14_000)),
        Decision::Switch(1)
    );
}

#[test]
fn timing_is_that_of_the_profile_switched_to() {
    let t = Instant::now();
    let timing = vec![timing(5_000, 100), timing(1_000, 3_000)];
    let mut e = SwitchEngine::new(
        EngineConfig {
            timing,
            auto_switch: true,
        },
        Some(0),
    );
    // Leaving 0 only takes its own short pause in typing.
    e.on_input(Some(0), true, t);
    assert_eq!(
        e.on_input(Some(1), true, ms(t, 99)),
        Decision::Ignore(IgnoreReason::Debounce)
    );
    assert_eq!(e.on_input(Some(1), true, ms(t, 100)), Decision::Switch(1));
    e.finish_switch(true, ms(t, 100));
    assert_eq!(
        e.on_input(Some(0), true, ms(t, 1_099)),
        Decision::Ignore(IgnoreReason::Cooldown)
    );
    e.on_input(Some(1), true, ms(t, 1_100));
    assert_eq!(
        e.on_input(Some(0), true, ms(t, 4_099)),
        Decision::Ignore(IgnoreReason::Debounce)
    );
    assert_eq!(e.on_input(Some(0), true, ms(t, 4_100)), Decision::Switch(0));
    e.finish_switch(true, ms(t, 4_100));
    assert_eq!(
        e.on_trigger(1, ms(t, 9_099), false),
        Decision::Ignore(IgnoreReason::Cooldown)
    );
    assert_eq!(e.on_trigger(1, ms(t, 9_100), false), Decision::Switch(1));
}
