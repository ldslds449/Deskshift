use super::*;

#[test]
fn pnp_id_decoding() {
    // "GSM" = 0x1E6D big-endian; stored little-endian as 0x6D1E.
    assert_eq!(decode_pnp_id(0x6D1E), "GSM");
}

#[test]
fn rotation_roundtrip() {
    for d in [0, 90, 180, 270] {
        assert_eq!(rotation_to_degrees(degrees_to_rotation(d)), d);
    }
}

/// Nothing is applied. Without `SDC_ALLOW_CHANGES` Windows has to accept
/// exactly the requested mode.
#[test]
#[ignore = "requires an interactive Windows desktop"]
fn listed_modes_are_valid() {
    for m in list_monitors().unwrap().iter().filter(|m| m.active) {
        let start = std::time::Instant::now();
        let modes = display_modes(m);
        println!("{}: {} modes in {:?}", m.name, modes.len(), start.elapsed());
        assert!(!modes.is_empty());
        let mode = m.mode.clone().unwrap();
        println!(
            "  current {}x{} {:.3}, listed: {}",
            mode.width,
            mode.height,
            mode.refresh.as_f64(),
            modes.iter().any(|d| d.is(&mode))
        );
        for d in &modes {
            let mut one = mode.clone();
            (one.x, one.y, one.width, one.height, one.refresh) =
                (0, 0, d.width, d.height, d.refresh);
            (one.scaling, one.scanline_ordering, one.timing) =
                (SCALING_PREFERRED, SCANLINE_PROGRESSIVE, None);
            let cfg = build_config(
                &DisplayLayout {
                    monitors: vec![one],
                },
                false,
                true,
            )
            .unwrap();
            let run = |extra: SET_DISPLAY_CONFIG_FLAGS| unsafe {
                SetDisplayConfig(
                    Some(&cfg.paths),
                    Some(&cfg.modes),
                    SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG | extra,
                )
            };
            println!(
                "  {}x{} {:.2}: exact {} / with changes {}",
                d.width,
                d.height,
                d.refresh.as_f64(),
                run(Default::default()),
                run(SDC_ALLOW_CHANGES)
            );
        }
    }
}

#[test]
fn scale_steps_are_relative_to_the_recommended_one() {
    // Recommended 150 %, now 100 %, up to 225 %.
    let s = decode_scale(-2, -2, 3).unwrap();
    assert_eq!(
        s,
        Scale {
            current: 100,
            recommended: 2,
            max: 5
        }
    );
    assert_eq!([100, 150, 225].map(|p| scale_step(&s, p)), [-2, 0, 3]);
    // More than this resolution allows, and a value Windows doesn't offer.
    assert_eq!([500, 160, 50].map(|p| scale_step(&s, p)), [3, 0, -2]);
    assert_eq!(decode_scale(0, 0, 0).unwrap().current, 100);
    for (min, current, max) in [
        (1, 0, 3),
        (i32::MIN, 0, 0),
        (-2, 0, 40),
        (-2, 0, -1),
        (-2, 0, i32::MAX),
    ] {
        assert_eq!(decode_scale(min, current, max), None);
    }
}

/// Only reads: compares the undocumented request with the documented DPI.
#[test]
#[ignore = "requires an interactive Windows desktop"]
fn scale_matches_the_documented_dpi() {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::*;
    let _ = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    for m in list_monitors().unwrap().iter().filter(|m| m.active) {
        let mode = m.mode.as_ref().unwrap();
        let (mut x, mut y) = (0, 0);
        unsafe {
            let h = MonitorFromPoint(
                windows::Win32::Foundation::POINT {
                    x: mode.x + 10,
                    y: mode.y + 10,
                },
                MONITOR_DEFAULTTONULL,
            );
            GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut x, &mut y).unwrap();
        }
        println!(
            "{}: {:?} %, DPI {x}, offers {:?}",
            m.name,
            mode.scale,
            display_scales(m)
        );
        assert_eq!(mode.scale, Some(x * 100 / 96));
    }
}

/// Only validates: turning on each connected display that is off.
#[test]
#[ignore = "requires an interactive Windows desktop"]
fn displays_that_are_off_can_be_added() {
    let current = capture_layout().unwrap();
    for m in list_monitors().unwrap().iter().filter(|m| !m.active) {
        let mut layout = current.clone();
        layout.append(mode_of(&m.device_path).unwrap());
        println!("{}: {:?}", m.name, layout.monitors.last());
        validated_config(&layout, true).unwrap();
    }
}

/// Only validates: every pair of connected displays with the same picture.
#[test]
#[ignore = "requires an interactive Windows desktop"]
fn displays_can_be_mirrored() {
    let all = list_monitors().unwrap();
    let modes: Vec<_> = all.iter().map(|m| selection_mode(m).unwrap()).collect();
    for (i, a) in modes.iter().enumerate() {
        for b in &modes[i + 1..] {
            for (w, h) in [(2560, 1440), (1920, 1080), (1280, 720)] {
                let mut l = DisplayLayout {
                    monitors: vec![a.clone(), b.clone()],
                };
                let first = &mut l.monitors[0];
                (first.x, first.y, first.width, first.height) = (0, 0, w, h);
                (first.scaling, first.timing) = (SCALING_PREFERRED, None);
                l.monitors[1].mirrors = Some(a.device_path.clone());
                l.monitors[1].scaling = SCALING_PREFERRED;
                l.sync_mirrors();
                println!(
                    "{} + {} at {w}x{h}: {:?}",
                    a.name,
                    b.name,
                    validate_layout(&l, true)
                );
            }
        }
    }
}
