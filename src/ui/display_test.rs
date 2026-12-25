use super::{Config, InputSource, MonitorInput, RawConfig, TEST_REVERT, TestRun, ddc, disp};
use crate::config::Profile;
use crate::display::{settle_deadline, settled};
use crate::switching::plan::InputPlan;
use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::time::Instant;

impl TestRun {
    pub(super) fn begin(config: &Config, index: usize, inputs: bool) -> Result<Self> {
        let p = &config.profiles[index];
        let mut test = Self {
            profile: p.name.clone(),
            snapshot: if p.changes_display() {
                Some(disp::snapshot()?)
            } else {
                None
            },
            original_inputs: Vec::new(),
            woken: Vec::new(),
            notes: Vec::new(),
            deadline: Instant::now(),
        };
        if let Err(e) = test.switch(config, p, inputs) {
            // Without inputs a failed layout change has already been undone.
            if inputs && let Err(restore) = test.restore() {
                bail!("{e:#}. Restore failed: {restore:#}. Check the monitor buttons.");
            }
            return Err(e);
        }
        test.deadline = Instant::now() + TEST_REVERT;
        Ok(test)
    }

    fn switch(&mut self, config: &Config, p: &Profile, inputs: bool) -> Result<()> {
        let current = disp::capture_layout()?;
        let on = current.monitor_set();
        let target = p.target_layout(|| Ok(current.clone()))?;
        let plan = if inputs {
            InputPlan::new(p, &on, None)
        } else {
            InputPlan::default()
        };
        if inputs {
            // Check before changing anything. Windows decides which displays
            // a projection mode uses.
            if p.projection.is_none() {
                let mut stays = target
                    .as_ref()
                    .map_or_else(|| on.clone(), |l| l.monitor_set());
                stays.extend(plan.left_on());
                check_visible(config, p, &stays)?;
            }
        }
        let target = plan.layout(target, &current, disp::mode_of)?;
        if !plan.wake.is_empty() && self.snapshot.is_none() {
            self.snapshot = Some(disp::snapshot()?);
        }
        if inputs {
            // Their display is about to be turned off.
            self.switch_inputs(&plan.first, &on, ddc::get_input, ddc::set_input)?;
        }
        if let Some(mode) = p.projection {
            disp::set_projection(mode, true)?;
        } else if let Some(layout) = target {
            disp::apply_layout(&layout, p.active_displays)?;
            self.woken = plan.wake.iter().map(|e| e.monitor.clone()).collect();
            if let Ok(got) = disp::capture_layout() {
                self.notes = disp::mode_differences(&layout, &got);
            }
        }
        if inputs {
            let deadline = self.snapshot.is_some().then(settle_deadline);
            let on = disp::capture_layout()?.monitor_set();
            let mut stays = on.clone();
            stays.retain(|m| !plan.off_again(m));
            check_visible(config, p, &stays)?;
            self.switch_inputs(
                &plan.after_layout(),
                &on,
                |m| settled(deadline, || ddc::get_input(m)),
                |m, input| settled(deadline, || ddc::set_input(m, input)),
            )?;
            if plan.wake.iter().any(|e| e.off_again)
                && let Some(layout) = plan.turn_off_again(disp::capture_layout()?)
            {
                disp::apply_layout(&layout, p.active_displays)?;
            }
        }
        Ok(())
    }

    fn switch_inputs(
        &mut self,
        targets: &[&MonitorInput],
        on: &HashSet<String>,
        read: impl Fn(&str) -> Result<InputSource>,
        mut write: impl FnMut(&str, InputSource) -> Result<()>,
    ) -> Result<()> {
        let mut pending = Vec::new();
        for target in targets {
            if !on.contains(&target.monitor.to_ascii_lowercase()) {
                bail!("{} is not active", target.name);
            }
            let input = read(&target.monitor)
                .with_context(|| format!("Cannot read the original input for {}", target.name))?;
            if input != target.input {
                pending.push((target, input));
            }
        }
        for (target, input) in pending {
            self.original_inputs.push(MonitorInput {
                input,
                ..(*target).clone()
            });
            write(&target.monitor, target.input)
                .with_context(|| format!("Cannot switch {}", target.name))?;
        }
        Ok(())
    }

    pub(super) fn restore(&self) -> Result<()> {
        let woken = self.wake_again();
        let on = match &self.snapshot {
            Some(_) => disp::capture_layout().ok().map(|l| l.monitor_set()),
            None => None,
        };
        let deadline = (!self.woken.is_empty()).then(settle_deadline);
        let restored = self.restore_with(
            on,
            |m, input| settled(deadline, || ddc::set_input(m, input)),
            disp::restore,
        );
        match (woken, restored) {
            (Err(w), Err(r)) => bail!("{w:#}; {r:#}"),
            (woken, restored) => woken.and(restored),
        }
    }

    /// Displays that were off before and are off again now have to be on to
    /// restore their input. Restoring the layout turns them off.
    fn wake_again(&self) -> Result<()> {
        if self.woken.is_empty() {
            return Ok(());
        }
        let mut layout = disp::capture_layout()?;
        let on = layout.monitors.len();
        for m in &self.woken {
            if layout.find(m).is_none() && self.original_inputs.iter().any(|e| e.monitor == *m) {
                layout.append(
                    disp::mode_of(m).context("Could not turn on a display to restore its input")?,
                );
            }
        }
        if layout.monitors.len() > on {
            disp::apply_layout(&layout, false)?;
        }
        Ok(())
    }

    /// `on`: the active displays, if the layout has to be restored too.
    fn restore_with(
        &self,
        on: Option<HashSet<String>>,
        mut write: impl FnMut(&str, InputSource) -> Result<()>,
        restore_layout: impl FnOnce(&RawConfig) -> Result<()>,
    ) -> Result<()> {
        // DDC/CI only reaches active displays: those that are off now have to
        // wait until the layout is back.
        let (first, later): (Vec<_>, Vec<_>) = self.original_inputs.iter().rev().partition(|e| {
            on.as_ref()
                .is_none_or(|on| on.contains(&e.monitor.to_ascii_lowercase()))
        });
        let mut errors = Vec::new();
        for e in first {
            if let Err(err) = write(&e.monitor, e.input) {
                errors.push(format!("{} to {}: {err:#}", e.name, e.input));
            }
        }
        if let Some(snapshot) = &self.snapshot
            && let Err(err) = restore_layout(snapshot)
        {
            errors.push(format!("Display layout: {err:#}"));
        }
        let deadline = Some(settle_deadline());
        for e in later {
            if let Err(err) = settled(deadline, || write(&e.monitor, e.input)) {
                errors.push(format!("{} to {}: {err:#}", e.name, e.input));
            }
        }
        if !errors.is_empty() {
            bail!("{}", errors.join("; "));
        }
        Ok(())
    }
}

fn check_visible(config: &Config, p: &Profile, on: &HashSet<String>) -> Result<()> {
    if p.hides_pc(on, |m| config.home_input(m)) {
        bail!("This would leave no visible display. Check the ports or explicitly allow it.");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
