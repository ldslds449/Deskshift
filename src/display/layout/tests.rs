use super::*;

#[test]
fn empty_layout_rejected() {
    assert_eq!(DisplayLayout::default().validate(), Err(LayoutError::Empty));
}

#[test]
fn layout_requires_primary() {
    let l = DisplayLayout {
        monitors: vec![test_monitor("A", 1920)],
    };
    assert_eq!(l.validate(), Err(LayoutError::NoPrimary));
}

#[test]
fn duplicate_monitor_rejected_case_insensitive() {
    let l = DisplayLayout {
        monitors: vec![test_monitor("a", 0), test_monitor("A", 1920)],
    };
    assert!(matches!(
        l.validate(),
        Err(LayoutError::DuplicateMonitor(_))
    ));
}

#[test]
fn valid_layout() {
    let l = DisplayLayout {
        monitors: vec![test_monitor("A", 0), test_monitor("B", 1920)],
    };
    assert_eq!(l.validate(), Ok(()));
    assert_eq!(l.primary().unwrap().device_path, "A");
}

fn layout(monitors: &[(&str, i32)]) -> DisplayLayout {
    DisplayLayout {
        monitors: monitors.iter().map(|(n, x)| test_monitor(n, *x)).collect(),
    }
}

fn positions(l: &DisplayLayout) -> Vec<(&str, i32, i32)> {
    l.monitors
        .iter()
        .map(|m| (m.name.as_str(), m.x, m.y))
        .collect()
}

fn keep_k(path: &str) -> bool {
    path.eq_ignore_ascii_case("k")
}

#[test]
fn kept_display_stays_on_or_off() {
    let saved = layout(&[("a", 0)]);
    // Off or disconnected: not part of the result.
    let l = saved.around_kept(&layout(&[("a", 0), ("b", 1920)]), keep_k);
    assert_eq!(positions(&l), [("a", 0, 0)]);
    // On: keeps its mode and its place next to the others. It comes first,
    // so that it also keeps its display source.
    let mut current = layout(&[("a", 0), ("K", -1920)]);
    current.monitors[1].refresh.num = 75;
    let l = saved.around_kept(&current, keep_k);
    assert_eq!(positions(&l), [("K", -1920, 0), ("a", 0, 0)]);
    assert_eq!(l.monitors[0].refresh.num, 75);
    l.validate().unwrap();
}

#[test]
fn kept_primary_display_stays_primary_and_in_place() {
    let l = layout(&[("a", 0)]).around_kept(&layout(&[("a", -1920), ("k", 0)]), keep_k);
    assert_eq!(positions(&l), [("k", 0, 0), ("a", -1920, 0)]);
    // Nothing in common to line up on: the new display goes next to it.
    let l = layout(&[("a", 0)]).around_kept(&layout(&[("k", 0)]), keep_k);
    assert_eq!(l.primary().unwrap().name, "k");
    assert_eq!(positions(&l)[1].1.abs(), 1920);
}

#[test]
fn other_displays_move_as_a_group_when_they_do_not_fit() {
    // k sits where the saved arrangement wants b.
    let saved = layout(&[("a", 0), ("b", 1920)]);
    let l = saved.around_kept(&layout(&[("a", 0), ("k", 1920)]), keep_k);
    l.validate().unwrap();
    let at = |n: &str| l.monitors.iter().find(|m| m.name == n).unwrap();
    assert_eq!((at("b").x - at("a").x, at("b").y), (1920, at("a").y));
    for m in ["a", "b"] {
        assert!(!overlap(at("k"), at(m)));
    }
    assert!(fits(&l.monitors[1..], &l.monitors[..1], (0, 0)));
    // Turning off the display between two others closes the gap.
    let l = layout(&[("a", 0)]).around_kept(&layout(&[("a", 0), ("b", 1920), ("k", 3840)]), keep_k);
    assert_eq!(positions(&l), [("k", 1920, 0), ("a", 0, 0)]);
}

#[test]
fn restoring_uses_the_earlier_primary_and_the_present_kept_displays() {
    // Before: a (primary) + b. Now only k and c are on.
    let before = layout(&[("a", 0), ("b", 1920)]);
    let l = before.restored_around_kept(&layout(&[("k", 0), ("c", 1920)]), keep_k);
    assert_eq!(l.primary().unwrap().name, "a");
    assert_eq!(l.monitor_set().len(), 3);
    // The kept display was primary before and is gone.
    let l = layout(&[("k", 0), ("a", 1920)]).restored_around_kept(&layout(&[("c", 0)]), keep_k);
    assert_eq!(positions(&l), [("a", 0, 0)]);
}

#[test]
fn mirrored_kept_displays_are_put_side_by_side() {
    let l =
        layout(&[("a", 0)]).around_kept(&layout(&[("k1", 0), ("k2", 0)]), |p| p.starts_with('k'));
    assert!(!overlap(&l.monitors[0], &l.monitors[1]));
    assert_eq!(l.monitors.iter().filter(|m| m.is_primary()).count(), 1);
}

fn mirror(monitors: &[(&str, i32)], pairs: &[(usize, &str)]) -> DisplayLayout {
    let mut l = layout(monitors);
    for (i, source) in pairs {
        l.monitors[*i].mirrors = Some(source.to_string());
    }
    l.sync_mirrors();
    l
}

#[test]
fn mirrors_follow_their_source() {
    let l = mirror(&[("a", 7), ("b", 0), ("c", 1920)], &[(0, "B")]);
    assert_eq!(positions(&l), [("b", 0, 0), ("c", 1920, 0), ("a", 0, 0)]);
    assert_eq!((l.validate(), l.screens()), (Ok(()), 2));
    // A chain, and a source that is gone.
    let l = mirror(&[("a", 0), ("b", 0), ("c", 0)], &[(0, "b"), (1, "c")]);
    assert_eq!(l.screens(), 1);
    assert!(l.same_picture("a", "c"));
    let l = mirror(&[("a", 0), ("b", 0)], &[(0, "gone"), (1, "gone")]);
    assert_eq!((l.screens(), l.validate()), (1, Ok(())));
    // Each other.
    let l = mirror(&[("a", 0), ("b", 0)], &[(0, "b"), (1, "a")]);
    assert_eq!((l.screens(), l.validate()), (1, Ok(())));
    let mut l = layout(&[("a", 0), ("b", 0)]);
    l.monitors[1].mirrors = Some("gone".into());
    assert!(matches!(l.validate(), Err(LayoutError::InvalidMirror(_))));
}

#[test]
fn mirroring_counts_when_comparing_but_not_who_mirrors_whom() {
    let ab = mirror(&[("a", 0), ("b", 0)], &[(1, "a")]);
    let ba = mirror(&[("a", 0), ("b", 0)], &[(0, "b")]);
    let extended = layout(&[("a", 0), ("b", 1920)]);
    assert!(ab.same_mirroring(&ba) && ab.same_primary(&ba) && ab.is_applied(&ba));
    assert!(!ab.same_mirroring(&extended) && !ab.is_applied(&extended));
}

#[test]
fn mirrors_are_kept_around_other_displays() {
    // Two mirroring displays, set by the profile, next to a kept one.
    let saved = mirror(&[("a", 0), ("b", 0)], &[(1, "a")]);
    let l = saved.around_kept(&layout(&[("K", 0)]), keep_k);
    l.validate().unwrap();
    assert!(l.same_picture("a", "b") && !l.same_picture("a", "K"));
    assert_eq!(l.screens(), 2);
    // The kept one mirrored a display of the profile: it gets its own picture.
    let l = layout(&[("a", 0)]).around_kept(&mirror(&[("a", 0), ("K", 0)], &[(1, "a")]), keep_k);
    l.validate().unwrap();
    assert_eq!(l.screens(), 2);
    assert!(!overlap(&l.monitors[0], &l.monitors[1]));
}
