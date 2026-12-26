use super::monitor::test_monitor;
use deskshift::audio::{AudioController, AudioDeviceInfo, AudioEndpoint, AudioFlow};
use deskshift::config::{Config, Profile};
use deskshift::display::{DisplayController, DisplayLayout, mccs::InputSource};
use std::cell::RefCell;
use std::rc::Rc;
#[derive(Default)]
pub(super) struct MockDisplay {
    pub(super) current: DisplayLayout,
    pub(super) applied: Vec<DisplayLayout>,
    pub(super) fail: bool,
    /// Fail once this many layouts were applied.
    pub(super) fail_after: Option<usize>,
    /// Connected displays that are off.
    pub(super) off: Vec<deskshift::display::MonitorLayout>,
    /// Disconnects when its input is switched.
    pub(super) vanishes: Option<String>,
    pub(super) fail_projection: bool,
    pub(super) inputs: std::collections::HashMap<String, InputSource>,
    /// Fail this many input switches first, like monitors without a signal.
    pub(super) busy: u32,
    /// Operation log: "apply" / "set <monitor> <input>".
    pub(super) ops: Vec<String>,
}

impl MockDisplay {
    /// DDC/CI only reaches active displays.
    fn require_active(&self, monitor: &str) -> anyhow::Result<()> {
        let on = self
            .current
            .monitor_set()
            .contains(&monitor.to_ascii_lowercase());
        anyhow::ensure!(on, "{monitor} is not active");
        Ok(())
    }
}

impl DisplayController for MockDisplay {
    type Snapshot = DisplayLayout;
    fn snapshot(&mut self) -> anyhow::Result<DisplayLayout> {
        self.current_layout()
    }
    fn restore(&mut self, layout: &DisplayLayout) -> anyhow::Result<()> {
        self.apply(layout, true)
    }
    fn mode_of(&mut self, monitor: &str) -> anyhow::Result<deskshift::display::MonitorLayout> {
        self.current
            .monitors
            .iter()
            .chain(&self.off)
            .find(|m| m.device_path == monitor)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("it is not connected"))
    }
    fn project(&mut self, mode: deskshift::display::Projection) -> anyhow::Result<()> {
        anyhow::ensure!(!self.fail_projection, "cannot project");
        self.ops.push(mode.label().into());
        Ok(())
    }
    fn current_layout(&mut self) -> anyhow::Result<DisplayLayout> {
        Ok(self.current.clone())
    }
    fn apply(&mut self, layout: &DisplayLayout, _strict: bool) -> anyhow::Result<()> {
        if self.fail {
            anyhow::bail!("mock failure");
        }
        if self.fail_after == Some(self.applied.len()) {
            self.fail_after = None;
            anyhow::bail!("mock failure");
        }
        self.applied.push(layout.clone());
        self.current = layout.clone();
        self.ops.push("apply".into());
        Ok(())
    }
    fn get_input(&mut self, monitor: &str) -> anyhow::Result<InputSource> {
        self.require_active(monitor)?;
        self.inputs
            .get(monitor)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("no ddc"))
    }
    fn set_input(&mut self, monitor: &str, input: InputSource) -> anyhow::Result<()> {
        self.require_active(monitor)?;
        if self.busy > 0 {
            self.busy -= 1;
            anyhow::bail!("I2C error");
        }
        self.inputs.insert(monitor.to_string(), input);
        if self.vanishes.as_deref() == Some(monitor) {
            self.current.monitors.retain(|m| m.device_path != monitor);
        }
        self.ops.push(format!("set {monitor} {}", input.label()));
        Ok(())
    }
}

pub(super) const HDMI1: InputSource = InputSource(0x11);
pub(super) const DP1: InputSource = InputSource(0x0F);

/// Desk A: MON-A layout + MON-A→HDMI1 (home). Laptop: MON-A→DP1 only.
pub(super) fn kvm_config(allow: bool, home: bool) -> Config {
    use deskshift::config::MonitorInput;
    let mut c = Config::default();
    use_device(&mut c, "kbd-a", "Desk A");
    let a = c.profile_mut_or_create("Desk A");
    a.display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0)],
    });
    a.inputs.push(MonitorInput {
        off_again: false,
        monitor: "MON-A".into(),
        name: "A".into(),
        input: HDMI1,
    });
    let l = c.profile_mut_or_create("Laptop");
    l.inputs.push(MonitorInput {
        off_again: false,
        monitor: "MON-A".into(),
        name: "A".into(),
        input: DP1,
    });
    l.allow_no_display = allow;
    if home {
        c.set_home_input("MON-A", "A", HDMI1);
    }
    set_cooldown(&mut c, 0);
    c
}

pub(super) fn kvm_display() -> MockDisplay {
    MockDisplay {
        current: DisplayLayout {
            monitors: vec![test_monitor("MON-A", 0)],
        },
        ..Default::default()
    }
}
pub(super) fn config() -> Config {
    let mut c = Config::default();
    c.profile_mut_or_create("Desk A").display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-A", 0)],
    });
    c.profile_mut_or_create("Desk B").display = Some(DisplayLayout {
        monitors: vec![test_monitor("MON-B", 0)],
    });
    c.profiles.push(Profile::new("Empty"));
    use_device(&mut c, "kbd-a", "Desk A");
    use_device(&mut c, "mouse-b", "Desk B");
    use_device(&mut c, "kbd-empty", "Empty");
    set_cooldown(&mut c, 0);
    c
}

/// Of every profile, and no debounce.
pub(super) fn set_cooldown(c: &mut Config, ms: u64) {
    for p in &mut c.profiles {
        p.cooldown_ms = Some(ms);
        p.debounce_ms = Some(0);
    }
}

/// Add a "keyboard / mouse used" trigger.
pub(super) fn use_device(c: &mut Config, device: &str, profile: &str) {
    c.profile_mut_or_create(profile);
    c.rules.push(deskshift::config::Rule::device(
        "",
        deskshift::config::RuleEvent::Used,
        device,
        profile,
    ));
}
#[derive(Clone, Default)]
pub(super) struct MockAudio {
    pub(super) outputs: Rc<RefCell<Vec<AudioDeviceInfo>>>,
    pub(super) defaults: Rc<RefCell<[Option<String>; 3]>>,
    /// "output <id>" per set_default call.
    pub(super) log: Rc<RefCell<Vec<String>>>,
}

impl AudioController for MockAudio {
    fn defaults(&mut self, _: AudioFlow) -> anyhow::Result<[Option<String>; 3]> {
        Ok(self.defaults.borrow().clone())
    }
    fn restore_defaults(
        &mut self,
        flow: AudioFlow,
        ids: &[Option<String>; 3],
    ) -> anyhow::Result<()> {
        for (role, id) in ids.iter().enumerate() {
            let Some(id) = id else { continue };
            // {C} stands for a device of the communications role.
            let present = id == "{C}" || self.outputs.borrow().iter().any(|d| d.id == *id);
            anyhow::ensure!(present, "{id} is not present");
            self.log.borrow_mut().push(format!("{flow} {id}"));
            self.defaults.borrow_mut()[role] = Some(id.clone());
        }
        Ok(())
    }
    fn list(&mut self, flow: AudioFlow) -> anyhow::Result<Vec<AudioDeviceInfo>> {
        Ok(if flow == AudioFlow::Output {
            self.outputs.borrow().clone()
        } else {
            Vec::new()
        })
    }
    fn set_default(&mut self, flow: AudioFlow, id: &str) -> anyhow::Result<()> {
        self.log.borrow_mut().push(format!("{flow} {id}"));
        *self.defaults.borrow_mut() = [(); 3].map(|()| Some(id.to_owned()));
        Ok(())
    }
}

impl MockAudio {
    /// A device appears or disappears and Windows picks `default`.
    pub(super) fn windows_changes(&self, present: &[&str], default: &str) {
        *self.outputs.borrow_mut() = present.iter().map(|id| output(id, id)).collect();
        *self.defaults.borrow_mut() = [(); 3].map(|()| Some(default.to_owned()));
    }
}

fn output(id: &str, name: &str) -> AudioDeviceInfo {
    AudioDeviceInfo {
        id: id.into(),
        name: name.into(),
        flow: AudioFlow::Output,
        is_default: false,
    }
}

pub(super) fn speakers() -> MockAudio {
    MockAudio {
        outputs: Rc::new(RefCell::new(vec![
            output("{A}", "Speakers"),
            output("{B}", "Headset"),
        ])),
        defaults: Rc::new(RefCell::new([
            Some("{A}".into()),
            Some("{A}".into()),
            Some("{C}".into()),
        ])),
        ..Default::default()
    }
}

/// A profile "Sound" with these devices, most wanted first.
pub(super) fn audio_list(ids: &[&str], with_layout: bool) -> Config {
    let mut c = audio_config("", "", with_layout);
    c.profile_mut_or_create("Sound").audio_output = ids
        .iter()
        .map(|id| AudioEndpoint {
            id: (*id).into(),
            name: String::new(),
        })
        .collect();
    c
}

pub(super) fn audio_config(id: &str, name: &str, with_layout: bool) -> Config {
    let mut c = config();
    let p = c.profile_mut_or_create("Sound");
    p.audio_output = vec![AudioEndpoint {
        id: id.into(),
        name: name.into(),
    }];
    if with_layout {
        p.display = Some(DisplayLayout {
            monitors: vec![test_monitor("MON-B", 0)],
        });
    }
    set_cooldown(&mut c, 0);
    c
}
