use super::*;

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn validate_connected_displays_without_applying() {
    use crate::display::win32::{list_monitors, selection_mode, validate_layout};
    let monitors = list_monitors().unwrap();
    assert!(!monitors.is_empty());
    let mut all = DisplayLayout::default();
    for m in &monitors {
        let mode = selection_mode(m).unwrap();
        let mut one = DisplayLayout {
            monitors: vec![mode.clone()],
        };
        arrange(&mut one, None);
        validate_layout(&one, true).unwrap();
        let mut inactive = m.clone();
        inactive.mode = None;
        let preferred = selection_mode(&inactive).unwrap();
        validate_layout(
            &DisplayLayout {
                monitors: vec![preferred],
            },
            true,
        )
        .unwrap();
        all.monitors.push(mode);
    }
    for i in 0..monitors.len() {
        arrange(&mut all, Some(i));
        validate_layout(&all, true).unwrap();
    }
    println!(
        "Validated {} displays individually and as primary",
        monitors.len()
    );
    let mut p = Profile::new("Desk");
    p.display = Some(all.clone());
    assert_eq!(screens(&p, &monitors).len(), monitors.len());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = SettingsApp::new(
        &cc,
        std::path::PathBuf::from("target/display-test-unused.toml"),
    );
    app.config.profiles = vec![p];
    app.monitors = monitors;
    for width in [380.0, 680.0] {
        egui::__run_test_ui(|ui| {
            ui.set_width(width);
            app.display_configuration(ui, 0, &mut Vec::new());
            assert!(ui.min_rect().width() <= width + 1.0, "{:?}", ui.min_rect());
        });
    }
}
