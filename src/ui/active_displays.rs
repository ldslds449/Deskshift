use super::{
    Action, InputSource, MonitorInfo, RichText, SettingsApp, TEST_REVERT, WARN, accent,
    centered_label, connected_layout, delete_button, disp, egui, fit_screens, home_combo, numbers,
    snap_display, trailing_row,
};
use crate::config::Profile;
use crate::display::{DisplayLayout, MonitorLayout, win32::DisplayMode};

/// Of the displays with a picture of their own, which come first.
pub(super) fn rectangles(layout: &DisplayLayout) -> Vec<egui::Rect> {
    layout
        .monitors
        .iter()
        .filter(|m| m.mirrors.is_none())
        .map(|m| {
            egui::Rect::from_min_size(
                egui::pos2(m.x as f32, m.y as f32),
                egui::vec2(m.width as f32, m.height as f32),
            )
        })
        .collect()
}

pub(super) fn arrange(layout: &mut DisplayLayout, primary: Option<usize>) {
    let primary = primary
        .and_then(|p| layout.monitors.get(p))
        .or_else(|| layout.primary());
    let primary = primary.map(|m| m.device_path.clone());
    layout.sync_mirrors();
    if layout.monitors.is_empty() {
        return;
    }
    let primary = layout
        .monitors
        .iter()
        .position(|m| {
            primary
                .as_ref()
                .map_or(m.is_primary(), |p| *p == m.device_path)
        })
        .unwrap_or(0);
    // Removing a middle display can leave a gap. Saved sources also need distinct positions.
    if !connected_layout(&rectangles(layout)) {
        let mut x = 0;
        for m in layout.monitors.iter_mut().filter(|m| m.mirrors.is_none()) {
            m.x = x;
            m.y = 0;
            x += m.width as i32;
        }
        layout.sync_mirrors();
    }
    let (x, y) = (layout.monitors[primary].x, layout.monitors[primary].y);
    for m in &mut layout.monitors {
        m.x -= x;
        m.y -= y;
    }
}

pub(super) fn deselect(layout: &mut DisplayLayout, index: usize) {
    if layout.monitors.len() > 1 {
        layout.monitors.remove(index);
        arrange(layout, None);
    }
}

/// Let the display at `index` show the same picture as the one at `source`,
/// or its own again. The picture gets a resolution both can show.
fn set_mirror(
    layout: &mut DisplayLayout,
    index: usize,
    source: Option<usize>,
    supported: &[Supported],
) {
    let Some(source) = source else {
        let mut own = layout.monitors.remove(index);
        own.mirrors = None;
        layout.append(own);
        return arrange(layout, None);
    };
    let (from, to) = (
        layout.monitors[index].clone(),
        layout.monitors[source].clone(),
    );
    let primary = from.is_primary() || to.is_primary();
    layout.monitors[index].mirrors = Some(to.device_path.clone());
    let source = |l: &DisplayLayout| {
        l.monitors
            .iter()
            .position(|m| m.device_path == to.device_path)
            .unwrap_or(0)
    };
    let at = primary.then(|| source(layout));
    arrange(layout, at);
    let modes = |m: &MonitorLayout| {
        supported
            .iter()
            .find(|s| s.monitor.eq_ignore_ascii_case(&m.device_path))
            .map_or(&[][..], |s| &s.modes)
    };
    let shows = |m: &MonitorLayout, w: u32, h: u32| {
        if modes(m).is_empty() {
            // It is off, so only its own mode is known: not a larger one.
            w * h <= m.width * m.height
        } else {
            modes(m).iter().any(|d| (d.width, d.height) == (w, h))
        }
    };
    if shows(&from, to.width, to.height) {
        return;
    }
    let own = DisplayMode {
        width: from.width,
        height: from.height,
        refresh: from.refresh,
    };
    let common = modes(&to)
        .iter()
        .copied()
        .find(|d| shows(&from, d.width, d.height));
    if let Some(mode) = common.or((from.width * from.height <= to.width * to.height).then_some(own))
    {
        let at = source(layout);
        set_mode(layout, at, mode, None);
    }
}

/// What an active monitor can do.
pub(super) struct Supported {
    monitor: String,
    modes: Vec<DisplayMode>,
    scales: Vec<u32>,
}

pub(super) fn all_modes(monitors: &[MonitorInfo]) -> Vec<Supported> {
    let supported = |m: &MonitorInfo| Supported {
        monitor: m.device_path.clone(),
        modes: disp::display_modes(m),
        scales: disp::display_scales(m),
    };
    monitors
        .iter()
        .filter(|m| m.active)
        .map(supported)
        .collect()
}

/// Change the mode of a display. Those to the right of it and below move
/// along, so the arrangement keeps its shape.
fn set_mode(
    layout: &mut DisplayLayout,
    index: usize,
    mode: DisplayMode,
    live: Option<&MonitorLayout>,
) {
    let primary = layout.monitors.iter().position(MonitorLayout::is_primary);
    let old = layout.monitors[index].clone();
    let (right, bottom) = (old.x + old.width as i32, old.y + old.height as i32);
    let m = &mut layout.monitors[index];
    (m.width, m.height, m.refresh) = (mode.width, mode.height, mode.refresh);
    if let Some(live) = live.filter(|l| mode.is(l) && l.rotation == old.rotation) {
        m.refresh = live.refresh;
        m.scaling = live.scaling;
        m.scanline_ordering = live.scanline_ordering;
        m.timing = live.timing.clone();
    } else {
        // The saved signal belongs to the old mode. Windows finds the new one.
        m.scaling = disp::SCALING_PREFERRED;
        m.scanline_ordering = disp::SCANLINE_PROGRESSIVE;
        m.timing = None;
    }
    let dx = mode.width as i32 - old.width as i32;
    let dy = mode.height as i32 - old.height as i32;
    for (j, other) in layout.monitors.iter_mut().enumerate() {
        if j != index && other.x >= right {
            other.x += dx;
        }
        if j != index && other.y >= bottom {
            other.y += dy;
        }
    }
    arrange(layout, primary);
}

/// One line about a saved display.
pub(super) fn describe(m: &MonitorLayout) -> String {
    let mut s = format!(
        "{}: {}",
        m.name,
        mode_label(m.width, m.height, m.refresh.as_f64())
    );
    if let Some(scale) = m.scale {
        s += &format!(" · {scale} %");
    }
    if m.mirrors.is_some() {
        s += " · Mirrored";
    }
    if m.is_primary() {
        s += " · Primary";
    }
    s
}

fn mode_label(width: u32, height: u32, refresh: f64) -> String {
    let hz = format!("{refresh:.2}");
    let hz = hz.trim_end_matches('0').trim_end_matches('.');
    format!("{width} × {height} · {hz} Hz")
}

struct Screen<'a> {
    path: &'a str,
    name: &'a str,
    live: Option<usize>,
    selected: Option<usize>,
    /// Left as it is.
    kept: bool,
    input: Option<InputSource>,
}

#[derive(Clone, Copy, PartialEq)]
enum Use {
    On,
    Off,
    Keep,
}

impl Use {
    fn label(self) -> &'static str {
        match self {
            Use::On => "On",
            Use::Off => "Off",
            Use::Keep => "Leave as is",
        }
    }
}

fn screens<'a>(p: &'a Profile, monitors: &'a [MonitorInfo]) -> Vec<Screen<'a>> {
    let mut rows = Vec::new();
    if let Some(layout) = &p.display {
        for (j, m) in layout.monitors.iter().enumerate() {
            rows.push(Screen {
                path: &m.device_path,
                name: &m.name,
                live: None,
                selected: Some(j),
                kept: false,
                input: None,
            });
        }
    }
    for (j, m) in monitors.iter().enumerate() {
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.path.eq_ignore_ascii_case(&m.device_path))
        {
            row.live = Some(j);
        } else {
            rows.push(Screen {
                path: &m.device_path,
                name: &m.name,
                live: Some(j),
                selected: None,
                kept: false,
                input: None,
            });
        }
    }
    for e in &p.inputs {
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.path.eq_ignore_ascii_case(&e.monitor))
        {
            row.input = Some(e.input);
        } else {
            rows.push(Screen {
                path: &e.monitor,
                name: &e.name,
                live: None,
                selected: None,
                kept: false,
                input: Some(e.input),
            });
        }
    }
    for k in p.keep_displays.iter().filter(|_| p.display.is_some()) {
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.path.eq_ignore_ascii_case(&k.monitor))
        {
            row.kept = true;
        } else {
            rows.push(Screen {
                path: &k.monitor,
                name: &k.name,
                live: None,
                selected: None,
                kept: true,
                input: None,
            });
        }
    }
    for row in &mut rows {
        row.kept |= p.is_new(row.path);
    }
    // Keep the same row numbers when a display is unchecked and re-enabled.
    rows.sort_by_key(|row| {
        row.live
            .map(|j| numbers::rank(&monitors[j]))
            .unwrap_or(usize::MAX)
    });
    rows
}

#[cfg(test)]
pub(super) fn row_names(p: &Profile, monitors: &[MonitorInfo]) -> Vec<String> {
    screens(p, monitors)
        .iter()
        .map(|r| r.name.to_owned())
        .collect()
}

/// What to do with a display that is off when its input has to be switched.
fn off_again_picker(
    ui: &mut egui::Ui,
    i: usize,
    p: &Profile,
    row: &Screen<'_>,
    actions: &mut Vec<Action>,
) {
    let Some(e) = p
        .inputs
        .iter()
        .find(|e| e.monitor.eq_ignore_ascii_case(row.path))
    else {
        return;
    };
    let label = |off_again| {
        if off_again {
            "Turn off again"
        } else {
            "Leave on"
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui.add_space(20.0);
        ui.label("If already off")
            .on_hover_text("Monitors only accept input changes while they are on, so the display is turned on first.");
        let mut next = e.off_again;
        egui::ComboBox::from_id_salt("off again")
            .width(140.0)
            .selected_text(label(next))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut next, false, label(false));
                ui.selectable_value(&mut next, true, label(true));
            })
            .response
            .accessible_name(format!("If {} is already off", row.name));
        if next != e.off_again {
            actions.push(Action::SetOffAgain(i, row.path.into(), next));
        }
        ui.weak("after turning it on to switch the input");
    });
}

impl SettingsApp {
    pub(super) fn display_configuration(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        actions: &mut Vec<Action>,
    ) {
        let p = &self.config.profiles[i];
        if trailing_row(
            ui,
            |ui| delete_button(ui, "Remove display configuration and input changes").clicked(),
            |ui| {
                centered_label(
                    ui,
                    RichText::new("Display configuration").size(15.0).strong(),
                );
                if ui
                    .button("Refresh")
                    .on_hover_text("Detect displays and read inputs")
                    .clicked()
                {
                    actions.push(Action::RefreshHardware);
                    actions.push(Action::ReadInputs);
                }
                numbers::numbers_button(ui, actions);
            },
        ) {
            actions.push(Action::RemoveDisplayConfiguration(i));
            return;
        }
        ui.add_space(4.0);
        let mut manage = p.display.is_some();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    p.projection.is_none(),
                    egui::Checkbox::new(&mut manage, "Set active displays and layout"),
                )
                .on_disabled_hover_text("Remove Projection mode to arrange displays")
                .changed()
            {
                actions.push(if manage {
                    Action::Capture(i)
                } else {
                    Action::ClearLayout(i)
                });
            }
            if p.display.is_some()
                && ui
                    .button("Use current layout")
                    .on_hover_text("Replace this arrangement with the active Windows displays")
                    .clicked()
            {
                actions.push(Action::Capture(i));
            }
        });
        let rows = screens(p, &self.monitors);
        let mut ready = true;
        let rects = if let Some(layout) = &p.display {
            if layout.validate().is_ok() {
                preview(ui, i, layout, &rows, actions)
            } else {
                ready = false;
                ui.colored_label(
                    WARN,
                    "Invalid arrangement. Choose Use current layout to reset it.",
                );
                vec![]
            }
        } else {
            ui.weak(if p.projection.is_some() {
                "Inputs change after Projection mode."
            } else {
                "Only inputs will change. Windows keeps the current layout."
            });
            vec![]
        };

        if rows.is_empty() {
            ui.label("No displays detected. Connect a display and refresh.");
        }
        for (n, row) in rows.iter().enumerate() {
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            let live = row.live.map(|j| &self.monitors[j]);
            let selected = row
                .selected
                .and_then(|j| p.display.as_ref()?.monitors.get(j));
            let state = match selected {
                Some(_) => Use::On,
                None if row.kept => Use::Keep,
                None => Use::Off,
            };
            let off = p.display.is_some() && state != Use::On;
            let name = if row.name.is_empty() {
                "Unnamed display"
            } else {
                row.name
            };
            let response = ui
                .push_id(("screen", i, row.path), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let title = RichText::new(format!("{} · {name}", n + 1)).strong();
                        if let Some(l) = &p.display {
                            let on = state == Use::On;
                            let last = on && l.monitors.len() == 1;
                            centered_label(ui, if state == Use::Off { title.weak() } else { title })
                                .on_hover_text(row.path);
                            let mut next = state;
                            egui::ComboBox::from_id_salt("use")
                                .width(120.0)
                                .selected_text(state.label())
                                .show_ui(ui, |ui| {
                                    for (option, help) in [
                                        (Use::On, "Turn this display on, arranged as above"),
                                        (Use::Off, "Turn this display off"),
                                        (Use::Keep, "Don't touch this display, whether it is on, off or disconnected"),
                                    ] {
                                        let hint = if row.path.is_empty() || option == Use::On {
                                            "Display unavailable"
                                        } else if last {
                                            "At least one display must be on"
                                        } else {
                                            "Set Input to Keep current first"
                                        };
                                        let allowed = option == state
                                            || !row.path.is_empty()
                                                && match option {
                                                    Use::On => live.is_some(),
                                                    Use::Off => !last,
                                                    // Its input can only be switched while it is on.
                                                    Use::Keep => !last && row.input.is_none(),
                                                };
                                        ui.add_enabled_ui(allowed, |ui| {
                                            ui.selectable_value(&mut next, option, option.label())
                                                .on_hover_text(help)
                                                .on_disabled_hover_text(hint);
                                        });
                                    }
                                })
                                .response
                                .accessible_name(format!("Use of {name}"));
                            if next != state {
                                match (next, row.selected, row.live) {
                                    (Use::Keep, ..) => actions.push(Action::KeepDisplay(i, row.path.into(), row.name.into())),
                                    (Use::Off, Some(j), _) => actions.push(Action::DisableDisplay(i, j)),
                                    (Use::Off, None, _) => actions.push(Action::UnkeepDisplay(i, row.path.into(), row.name.into())),
                                    (Use::On, _, Some(j)) => actions.push(Action::EnableDisplay(i, j)),
                                    (Use::On, _, None) => {}
                                }
                            }
                            if let (Some(j), Some(mode)) = (row.selected, selected) {
                                self.mirror_picker(ui, i, l, j, &rows, actions);
                                if mode.mirrors.is_none() && ui.radio(mode.is_primary(), "Primary").clicked() {
                                    let mut next = l.clone();
                                    arrange(&mut next, Some(j));
                                    actions.push(Action::Arrange(i, next));
                                }
                            }
                        } else {
                            ui.label(title).on_hover_text(row.path);
                        }
                        if let Some(m) = live {
                            ui.weak(&m.connector);
                            if let (Some(layout), Some(j), Some(mode)) = (&p.display, row.selected, selected) {
                                if mode.mirrors.is_none() {
                                    self.mode_picker(ui, i, layout, j, mode, m, actions);
                                }
                            } else if let Some(mode) = m.mode.as_ref() {
                                ui.label(format!(
                                    "{} × {} · {:.0} Hz",
                                    mode.width,
                                    mode.height,
                                    mode.refresh.as_f64()
                                ))
                                .on_hover_text(format!(
                                    "Position ({}, {}) · {}°",
                                    mode.x, mode.y, mode.rotation
                                ));
                            }
                        } else if self.watch.pending() {
                            ui.label("Checking…");
                        } else if state == Use::Keep && p.display.is_some() {
                            ui.weak("Disconnected");
                        } else {
                            ui.colored_label(WARN, "Disconnected");
                        }
                    });
                    if live.is_none() && (row.input.is_some() || p.active_displays && state != Use::Keep) {
                        ready = false;
                    }
                    let mirrored = p.display.as_ref().is_some_and(|l| l.is_mirrored(row.path));
                    if mirrored && row.input.is_some() {
                        ready = false;
                        ui.colored_label(WARN, "Inputs of displays with the same picture can't be switched. Choose Own picture, or set Input to Keep current.");
                    } else if row.kept && row.input.is_some() {
                        ready = false;
                        ui.colored_label(WARN, "Choose On or Off, or set Input to Keep current.");
                    } else if off && row.input.is_some() {
                        ui.weak("If this display is on, its input is switched before it is turned off.");
                    }
                    if row.kept {
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(20.0);
                            if p.is_new(row.path) {
                                ui.weak("New display.");
                            }
                            ui.weak("On, off or disconnected, it stays that way. If it is the primary display, it stays primary.")
                                .on_hover_text("The other displays are placed next to it if the arrangement above doesn't fit.");
                        });
                    }
                    if !row.kept && !mirrored || row.input.is_some() {
                        self.input_picker(ui, i, row, actions);
                    }
                    if !row.kept && (off || !p.changes_display()) {
                        off_again_picker(ui, i, p, row, actions);
                    }
                })
                .response;
            if ui.rect_contains_pointer(response.rect)
                && let Some(l) = &p.display
                && let Some(m) = row.selected.and_then(|j| l.monitors.get(j))
                && let Some(j) = l.monitors.iter().position(|o| {
                    o.device_path
                        .eq_ignore_ascii_case(m.mirrors.as_ref().unwrap_or(&m.device_path))
                })
                && let Some(rect) = rects.get(j)
            {
                ui.painter()
                    .rect_stroke(*rect, 4, (3.0, accent(ui)), egui::StrokeKind::Inside);
            }
        }
        if p.display.is_some() {
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                centered_label(ui, RichText::new("New displays").strong())
                    .on_hover_text("Displays this profile has no setting for yet, e.g. a projector connected later");
                let mut keep = p.keep_new;
                let label = |keep| if keep { Use::Keep.label() } else { "Turn off" };
                egui::ComboBox::from_id_salt(("new displays", i))
                    .width(120.0)
                    .selected_text(label(keep))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut keep, false, label(false));
                        ui.selectable_value(&mut keep, true, label(true));
                    })
                    .response
                    .accessible_name("New displays");
                if keep != p.keep_new {
                    actions.push(Action::SetKeepNew(i, keep));
                }
                ui.weak("Displays connected later that aren't listed above");
            });
        }
        ui.add_space(6.0);
        ui.separator();
        let away = p
            .inputs
            .iter()
            .any(|e| self.config.home_input(&e.monitor) != Some(e.input));
        if away {
            let mut allow = p.allow_no_display;
            ui.colored_label(
                WARN,
                "Changing a monitor input can hide this PC. Check the port connected to this PC.",
            );
            if ui
                .checkbox(&mut allow, "Allow leaving this PC with no visible display")
                .changed()
            {
                actions.push(Action::SetAllowNoDisplay(i, allow));
            }
        }
        ui.add_space(5.0);
        ui.horizontal_wrapped(|ui| {
            let testable =
                ready && self.work.is_none() && (p.display.is_some() || !p.inputs.is_empty());
            if ui
                .add_enabled(testable, egui::Button::new("Test configuration"))
                .clicked()
            {
                actions.push(if p.inputs.is_empty() {
                    Action::Test(i)
                } else {
                    Action::ConfirmDisplayTest(i)
                });
            }
            if ui.button("Windows display settings").clicked() {
                actions.push(Action::OpenDisplaySettings);
            }
        });
        if !ready {
            ui.colored_label(WARN, "Resolve missing or inactive displays before testing.");
        } else if p.display.is_none() && p.inputs.is_empty() {
            ui.weak("Choose an input or enable layout changes to add this action.");
        } else {
            ui.weak(format!(
                "Test for {} seconds. Choose Keep to stay on the new settings.",
                TEST_REVERT.as_secs()
            ));
        }
    }

    /// Show an own picture, or the same as another display that is on.
    fn mirror_picker(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        layout: &DisplayLayout,
        j: usize,
        rows: &[Screen<'_>],
        actions: &mut Vec<Action>,
    ) {
        if layout.monitors.len() < 2 {
            return;
        }
        let position = |path: &str| {
            layout
                .monitors
                .iter()
                .position(|m| m.device_path.eq_ignore_ascii_case(path))
        };
        let label = |source: Option<usize>| {
            source.map_or("Own picture".to_owned(), |s| {
                format!(
                    "Same as {}",
                    rows.iter().position(|r| r.selected == Some(s)).unwrap_or(s) + 1
                )
            })
        };
        let now = layout.monitors[j].mirrors.as_deref().and_then(position);
        let mut source = now;
        egui::ComboBox::from_id_salt("mirror")
            .width(120.0)
            .selected_text(label(now))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut source, None, label(None));
                for (s, m) in layout.monitors.iter().enumerate() {
                    if s != j && m.mirrors.is_none() {
                        ui.selectable_value(
                            &mut source,
                            Some(s),
                            format!("{} · {}", label(Some(s)), m.name),
                        );
                    }
                }
            })
            .response
            .on_hover_text(
                "Displays with the same picture share the resolution, scale and position.",
            )
            .accessible_name(format!("Picture of {}", layout.monitors[j].name));
        if source != now {
            let mut next = layout.clone();
            set_mirror(&mut next, j, source, &self.modes);
            actions.push(Action::Arrange(i, next));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn mode_picker(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        layout: &DisplayLayout,
        j: usize,
        mode: &MonitorLayout,
        live: &MonitorInfo,
        actions: &mut Vec<Action>,
    ) {
        let supported = self
            .modes
            .iter()
            .find(|s| s.monitor.eq_ignore_ascii_case(&live.device_path));
        let modes = supported.map_or(&[][..], |s| &s.modes);
        let current = mode_label(mode.width, mode.height, mode.refresh.as_f64());
        let position = format!("Position ({}, {}) · {}°", mode.x, mode.y, mode.rotation);
        if modes.is_empty() {
            ui.label(current)
                .on_hover_text(position)
                .on_hover_text("Turn this display on in Windows to choose another resolution.");
            return;
        }
        // Windows lists the modes as the display is turned now.
        let turned = live
            .mode
            .as_ref()
            .is_some_and(|l| l.rotation % 180 != mode.rotation % 180);
        egui::ComboBox::from_id_salt("mode")
            .width(200.0)
            .selected_text(current)
            .show_ui(ui, |ui| {
                let mirrors = layout
                    .monitors
                    .iter()
                    .filter(|m| m.mirrors.as_deref() == Some(&mode.device_path));
                let limits: Vec<_> = mirrors
                    .filter_map(|m| {
                        self.modes
                            .iter()
                            .find(|s| s.monitor.eq_ignore_ascii_case(&m.device_path))
                    })
                    .collect();
                for &(mut m) in modes {
                    // Every display with this picture has to show it.
                    if !limits.iter().all(|s| {
                        s.modes
                            .iter()
                            .any(|d| (d.width, d.height) == (m.width, m.height))
                    }) {
                        continue;
                    }
                    if turned {
                        (m.width, m.height) = (m.height, m.width);
                    }
                    let label = mode_label(m.width, m.height, m.refresh.as_f64());
                    if ui.selectable_label(m.is(mode), label).clicked() && !m.is(mode) {
                        let mut next = layout.clone();
                        set_mode(&mut next, j, m, live.mode.as_ref());
                        actions.push(Action::Arrange(i, next));
                    }
                }
            })
            .response
            .on_hover_text(position)
            .accessible_name(format!("Resolution of {}", mode.name));
        let scales = supported.map_or(&[][..], |s| &s.scales);
        if scales.is_empty() {
            return;
        }
        let mut scale = mode.scale;
        let label = |s: Option<u32>| s.map_or("Keep scale".into(), |s| format!("{s} %"));
        egui::ComboBox::from_id_salt("scale")
            .width(130.0)
            .selected_text(scale.map_or_else(|| label(None), |s| format!("Scale {s} %")))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut scale, None, "Keep scale")
                    .on_hover_text("Leave the scale to Windows");
                ui.separator();
                for &s in scales {
                    ui.selectable_value(&mut scale, Some(s), label(Some(s)));
                }
            })
            .response
            .on_hover_text("Size of text, apps and other items")
            .accessible_name(format!("Scale of {}", mode.name));
        if scale != mode.scale {
            let mut next = layout.clone();
            next.monitors[j].scale = scale;
            actions.push(Action::Arrange(i, next));
        }
    }

    fn input_picker(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        row: &Screen<'_>,
        actions: &mut Vec<Action>,
    ) {
        let home = self.config.home_input(row.path);
        let ddc = self.ddc_for(row.path);
        let current = ddc.and_then(|d| d.current.as_ref().ok()).copied();
        let extra: Vec<_> = [row.input, home, current].into_iter().flatten().collect();
        let options = self.input_options(row.path, &extra);
        let label = |input: InputSource| {
            if Some(input) == home {
                format!("{input} · This PC")
            } else {
                input.label()
            }
        };
        ui.horizontal_wrapped(|ui| {
            ui.add_space(20.0);
            ui.label("Input");
            let mut target = row.input;
            egui::ComboBox::from_id_salt("input")
                .width(180.0)
                .selected_text(target.map(label).unwrap_or_else(|| "Keep current".into()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut target, None, "Keep current");
                    ui.separator();
                    for &input in &options {
                        ui.selectable_value(&mut target, Some(input), label(input));
                    }
                })
                .response
                .accessible_name(format!("Input of {}", row.name));
            if target != row.input {
                actions.push(Action::SetInput(
                    i,
                    row.path.to_owned(),
                    row.name.to_owned(),
                    target,
                ));
            }
            if let Some(c) = current {
                ui.weak(format!("Detected: {c}"));
            }
            if row.input.is_some()
                && ddc
                    .and_then(|d| d.supported.as_ref())
                    .is_none_or(Vec::is_empty)
            {
                ui.weak("Port list unverified");
            }
        });
        if row.input.is_some() && home.is_none() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(20.0);
                ui.colored_label(WARN, "This PC uses");
                home_combo(ui, "home", home, &options, |sel| {
                    actions.push(Action::SetHome(row.path.into(), row.name.into(), sel))
                });
                ui.weak("Shared across profiles");
            });
        }
    }
}

fn preview(
    ui: &mut egui::Ui,
    i: usize,
    layout: &DisplayLayout,
    rows: &[Screen<'_>],
    actions: &mut Vec<Action>,
) -> Vec<egui::Rect> {
    let multiple = layout.screens() > 1;
    if multiple {
        ui.weak("Drag displays to arrange them. Edges snap together.");
    }
    let (area, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), if multiple { 168.0 } else { 80.0 }),
        egui::Sense::hover(),
    );
    let screens = rectangles(layout);
    let canvas = area.shrink(if multiple { 20.0 } else { 4.0 });
    let transform = fit_screens(&screens, canvas);
    let mut preview = screens.clone();
    let mut active = None;
    let mut invalid = false;
    if multiple {
        for (n, screen) in screens.iter().enumerate() {
            let id = ui.scope_id().with(("display", i, n));
            let response = ui
                .interact(transform.transform_rect(*screen), id, egui::Sense::drag())
                .on_hover_and_drag_cursor(egui::CursorIcon::Move);
            if response.hovered() {
                active = Some(n);
            }
            if response.drag_started()
                && let Some(origin) = ui.input(|input| input.pointer.press_origin())
            {
                ui.data_mut(|data| data.insert_temp(id, origin));
            }
            if (response.dragged() || response.drag_stopped())
                && let Some(start) = ui.data(|data| data.get_temp::<egui::Pos2>(id))
                && let Some(end) = response.interact_pointer_pos()
                && start.distance(end) > 3.0
            {
                active = Some(n);
                let scale = transform.scale().x;
                let desired = screen.min + (end - start) / scale;
                preview[n] = snap_display(&screens, n, desired, 7.0 / scale);
                invalid = !connected_layout(&preview);
                if response.drag_stopped() && !invalid {
                    let mut edited = layout.clone();
                    let primary = layout.monitors.iter().position(|m| m.is_primary()).unwrap();
                    for (m, rect) in edited.monitors.iter_mut().zip(&preview) {
                        let offset = rect.min - preview[primary].min;
                        m.x = offset.x as i32;
                        m.y = offset.y as i32;
                    }
                    actions.push(Action::Arrange(i, edited));
                }
                break;
            }
        }
    }
    let mut rects = Vec::new();
    let view = fit_screens(&preview, canvas);
    for (n, (m, screen)) in layout.monitors.iter().zip(preview).enumerate() {
        let rect = view.transform_rect(screen);
        rects.push(rect);
        let color = if m.is_primary() {
            accent(ui)
        } else {
            ui.visuals().text_color()
        };
        let color = if invalid { WARN } else { color };
        let opacity = if active == Some(n) { 0.35 } else { 0.12 };
        ui.painter()
            .rect_filled(rect, 4, color.gamma_multiply(opacity));
        ui.painter()
            .rect_stroke(rect, 4, (1.5, color), egui::StrokeKind::Inside);
        if rect.width().min(rect.height()) >= 20.0 {
            // With those that show the same picture.
            let number = layout
                .monitors
                .iter()
                .enumerate()
                .filter(|(k, o)| *k == n || o.mirrors.as_deref() == Some(&m.device_path))
                .map(|(k, _)| {
                    (rows.iter().position(|r| r.selected == Some(k)).unwrap_or(k) + 1).to_string()
                })
                .collect::<Vec<_>>()
                .join(" + ");
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if m.is_primary() && rect.width() > 82.0 && rect.height() > 46.0 {
                    format!("{number}\nPrimary")
                } else {
                    number
                },
                egui::FontId::proportional(16.0),
                color,
            );
        }
        if invalid && n == 0 {
            ui.colored_label(
                WARN,
                "Keep displays touching without overlap. This move won't be saved.",
            );
        }
    }
    rects
}

#[cfg(test)]
mod hardware_tests;
#[cfg(test)]
mod tests;
