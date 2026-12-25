use super::*;

#[test]
fn old_inputs_and_layout_share_a_row_even_when_disconnected() {
    use crate::config::MonitorInput;
    let mut p = Profile::new("Desk");
    p.inputs.push(MonitorInput {
        off_again: false,
        monitor: "ABC".into(),
        name: "Panel".into(),
        input: InputSource(0x11),
    });
    assert!(screens(&p, &[])[0].selected.is_none());
    p.display = Some(DisplayLayout {
        monitors: vec![crate::display::layout::test_monitor("abc", 0)],
    });
    let rows = screens(&p, &[]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].selected, Some(0));
    assert_eq!(rows[0].input, Some(InputSource(0x11)));
    assert!(rows[0].live.is_none());
    assert!(!p.active_displays);
}

#[test]
fn select_primary_remove_middle_and_keep_last() {
    use crate::display::layout::test_monitor;
    let mut l = DisplayLayout {
        monitors: vec![
            test_monitor("a", 0),
            test_monitor("b", 1920),
            test_monitor("c", 3840),
        ],
    };
    arrange(&mut l, Some(2));
    assert_eq!(l.monitors[0].x, -3840);
    deselect(&mut l, 1);
    assert!(connected_layout(&rectangles(&l)));
    assert_eq!(l.primary().unwrap().name, "c");
    deselect(&mut l, 1);
    deselect(&mut l, 0);
    assert_eq!(l.primary().unwrap().name, "a");
    assert_eq!(l.monitors.len(), 1);
    l.monitors.push(test_monitor("b", 0));
    arrange(&mut l, None);
    assert!(connected_layout(&rectangles(&l)));
    assert_eq!(l.primary().unwrap().name, "a");
}

#[test]
fn kept_displays_have_a_row_even_when_disconnected() {
    let mut p = Profile::new("Desk");
    p.keep_displays.push(crate::config::KeptDisplay {
        monitor: "K".into(),
        name: "Panel".into(),
    });
    assert!(screens(&p, &[]).is_empty());
    p.display = Some(DisplayLayout {
        monitors: vec![crate::display::layout::test_monitor("a", 0)],
    });
    let rows = screens(&p, &[]);
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].kept && rows[1].kept && rows[1].selected.is_none());
    p.keep_new = true;
    assert!(!screens(&p, &[])[0].kept);
}

#[test]
fn changing_a_mode_moves_the_neighbours_and_drops_the_old_signal() {
    use crate::display::{Rational, layout::test_monitor};
    let mut l = DisplayLayout {
        // Left, primary, right, and one below the left.
        monitors: vec![
            test_monitor("left", -1920),
            test_monitor("main", 0),
            test_monitor("right", 1920),
            MonitorLayout {
                y: 1080,
                ..test_monitor("below", -1920)
            },
        ],
    };
    let live = l.monitors[0].clone();
    let mode = DisplayMode {
        width: 2560,
        height: 1440,
        refresh: Rational { num: 144, den: 1 },
    };
    set_mode(&mut l, 0, mode, Some(&live));
    let at: Vec<_> = l.monitors.iter().map(|m| (m.x, m.y)).collect();
    assert_eq!(at, [(-2560, 0), (0, 0), (1920, 0), (-2560, 1440)]);
    assert_eq!(l.primary().unwrap().name, "main");
    assert_eq!(
        (l.monitors[0].width, l.monitors[0].refresh.num),
        (2560, 144)
    );
    assert!(l.monitors[0].timing.is_none());
    assert_eq!(l.monitors[0].scaling, disp::SCALING_PREFERRED);
    // Back to the mode in use: with its exact settings.
    let mode = DisplayMode {
        width: 1920,
        height: 1080,
        refresh: Rational { num: 60, den: 1 },
    };
    set_mode(&mut l, 0, mode, Some(&live));
    assert_eq!(l.monitors[0], live);
    assert_eq!(l.monitors[3].y, 1080);
}

#[test]
fn mode_labels_keep_fractions() {
    assert_eq!(
        mode_label(1920, 1080, 60_000.0 / 1001.0),
        "1920 × 1080 · 59.94 Hz"
    );
    assert_eq!(mode_label(1920, 1080, 60.0), "1920 × 1080 · 60 Hz");
    assert_eq!(mode_label(1920, 1080, 100.0), "1920 × 1080 · 100 Hz");
}

#[test]
fn displays_can_show_the_same_picture() {
    use crate::display::{Rational, layout::test_monitor};
    let hz = Rational { num: 60, den: 1 };
    let modes = |name: &str, sizes: &[(u32, u32)]| Supported {
        monitor: name.into(),
        modes: sizes
            .iter()
            .map(|&(width, height)| DisplayMode {
                width,
                height,
                refresh: hz,
            })
            .collect(),
        scales: vec![],
    };
    let big = MonitorLayout {
        width: 2560,
        height: 1440,
        ..test_monitor("big", 0)
    };
    let start = DisplayLayout {
        monitors: vec![
            big,
            test_monitor("small", 2560),
            test_monitor("third", 4480),
        ],
    };
    let supported = [
        modes("big", &[(2560, 1440), (1920, 1200), (1920, 1080)]),
        modes("small", &[(1920, 1080)]),
    ];
    // Known modes, or only the size of the smaller one.
    for supported in [&supported[..], &[]] {
        let mut l = start.clone();
        set_mirror(&mut l, 1, Some(0), supported);
        l.validate().unwrap();
        let at: Vec<_> = l
            .monitors
            .iter()
            .map(|m| (m.name.as_str(), m.x, m.width, m.height))
            .collect();
        assert_eq!(
            at,
            [
                ("big", 0, 1920, 1080),
                ("third", 1920, 1920, 1080),
                ("small", 0, 1920, 1080)
            ]
        );
        assert_eq!(rectangles(&l).len(), 2);
        // Its own picture again: next to the others.
        set_mirror(&mut l, 2, None, supported);
        assert!(connected_layout(&rectangles(&l)));
        assert_eq!(l.screens(), 3);
    }
    // The primary display mirrors another: that becomes the primary one.
    let mut l = start.clone();
    set_mirror(&mut l, 0, Some(1), &supported);
    assert_eq!(l.primary().unwrap().name, "small");
    assert_eq!(l.monitors[0].width, 1920);
    // Without the mirrored display the other takes over.
    let small = l.monitors.iter().position(|m| m.name == "small").unwrap();
    deselect(&mut l, small);
    l.validate().unwrap();
    assert_eq!(
        (l.screens(), l.primary().unwrap().name.as_str()),
        (2, "big")
    );
}
