//! The numbers of the displays: in the profile editor, on the Monitors tab
//! and, on request, on the screens themselves.

use super::*;
use crate::platform::overlay::Label;

/// How long the numbers stay on the screens.
pub(super) const NUMBERS_TIME: Duration = Duration::from_secs(4);

/// Sort key: active displays by their Windows number, then the others.
pub(super) fn rank(m: &MonitorInfo) -> usize {
    m.gdi_name
        .as_deref()
        .and_then(|g| g.rsplit_once("DISPLAY"))
        .and_then(|(_, n)| n.parse().ok())
        .unwrap_or(usize::MAX - 1)
}

/// Connected displays in the order of their numbers, which start at 1.
pub(super) fn numbered(monitors: &[MonitorInfo]) -> Vec<&MonitorInfo> {
    let mut v: Vec<_> = monitors.iter().collect();
    v.sort_by_key(|m| rank(m));
    v
}

/// One label per screen. Mirrored displays show the same picture, so they
/// share one.
pub(super) fn labels(monitors: &[MonitorInfo]) -> Vec<Label> {
    let mut out: Vec<Label> = Vec::new();
    for (n, m) in numbered(monitors).into_iter().enumerate() {
        let Some(mode) = &m.mode else { continue };
        let number = (n + 1).to_string();
        if let Some(l) = out.iter_mut().find(|l| (l.x, l.y) == (mode.x, mode.y)) {
            l.number = format!("{} | {number}", l.number);
            l.name = format!("{} | {}", l.name, m.name);
        } else {
            out.push(Label {
                x: mode.x,
                y: mode.y,
                width: mode.width,
                height: mode.height,
                number,
                name: m.name.clone(),
            });
        }
    }
    out
}

impl SettingsApp {
    pub(super) fn show_numbers(&mut self) {
        // Number what is connected right now, on the screens and here.
        match disp::list_monitors() {
            Ok(monitors) => {
                self.monitors = monitors;
                platform::overlay::show(labels(&self.monitors), NUMBERS_TIME);
            }
            Err(e) => self.set_status(format!("Could not read the displays: {e:#}"), true),
        }
    }
}

pub(super) fn numbers_button(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    if ui
        .button("Show numbers")
        .on_hover_text("Show each display's number on its screen for a few seconds")
        .clicked()
    {
        actions.push(Action::ShowNumbers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, gdi: Option<u32>, x: i32) -> MonitorInfo {
        MonitorInfo {
            name: name.into(),
            device_path: name.into(),
            edid_manufacturer: String::new(),
            edid_product: 0,
            connector: String::new(),
            adapter_path: String::new(),
            target_id: 0,
            active: gdi.is_some(),
            gdi_name: gdi.map(|n| format!(r"\\.\DISPLAY{n}")),
            mode: gdi.map(|_| crate::display::layout::test_monitor(name, x)),
        }
    }

    #[test]
    fn numbers_on_screens_match_the_profile_editor() {
        // Windows numbers can have gaps and exceed one digit.
        let monitors = [
            monitor("off", None, 0),
            monitor("ten", Some(10), 1920),
            monitor("two", Some(2), 0),
        ];
        let shown: Vec<_> = labels(&monitors)
            .into_iter()
            .map(|l| (l.number, l.name, l.x))
            .collect();
        assert_eq!(
            shown,
            [
                ("1".into(), "two".into(), 0),
                ("2".into(), "ten".into(), 1920)
            ]
        );
        let names: Vec<_> = numbered(&monitors)
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        let p = crate::config::Profile::new("P");
        assert_eq!(names, active_displays::row_names(&p, &monitors));
    }

    #[test]
    fn mirrored_displays_share_a_label() {
        let l = labels(&[monitor("a", Some(1), 0), monitor("b", Some(2), 0)]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].number, "1 | 2");
    }
}
