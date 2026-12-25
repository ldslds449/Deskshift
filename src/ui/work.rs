//! Slow hardware changes run on their own thread, so that the window keeps
//! responding. Only one runs at a time.

use super::*;

pub(super) enum Done {
    /// A display test was applied and waits for an answer.
    Tested(Result<TestRun>),
    /// The settings from before a test are back.
    Reverted { inputs: bool, result: Result<()> },
    /// A monitor's input was switched.
    Switched {
        name: String,
        input: InputSource,
        result: Result<()>,
    },
}

pub(super) struct Work {
    pub label: String,
    /// Changes the display layout: nothing else can be done meanwhile.
    pub modal: bool,
    done: Receiver<Done>,
}

impl Work {
    pub fn start(
        ctx: &egui::Context,
        label: String,
        modal: bool,
        job: impl FnOnce() -> Done + Send + 'static,
    ) -> Self {
        let (tx, done) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
        Self { label, modal, done }
    }

    /// The result once it is there. `Some(None)`: the thread died.
    fn poll(&self) -> Option<Option<Done>> {
        match self.done.try_recv() {
            Ok(done) => Some(Some(done)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }

    /// Wait for the result.
    pub fn finish(self) -> Option<Done> {
        self.done.recv().ok()
    }
}

impl SettingsApp {
    pub(super) fn start_test(&mut self, ctx: &egui::Context, i: usize, inputs: bool) {
        if self.work.is_some() || self.test.is_some() {
            return;
        }
        self.set_hold(true);
        let config = self.config.clone();
        self.work = Some(Work::start(
            ctx,
            "Applying the display settings...".into(),
            true,
            move || Done::Tested(TestRun::begin(&config, i, inputs)),
        ));
    }

    pub(super) fn revert_test(&mut self, ctx: &egui::Context) {
        // Both the countdown and the button can ask for this.
        let Some(t) = self.test.take() else { return };
        self.work = Some(Work::start(
            ctx,
            "Restoring the previous display settings...".into(),
            true,
            move || Done::Reverted {
                inputs: !t.original_inputs.is_empty(),
                result: t.restore(),
            },
        ));
    }

    pub(super) fn switch_input(
        &mut self,
        ctx: &egui::Context,
        monitor: String,
        name: String,
        input: InputSource,
    ) {
        if self.work.is_some() {
            return;
        }
        self.status = None;
        self.work = Some(Work::start(
            ctx,
            format!("Switching '{name}' to {input}..."),
            false,
            move || Done::Switched {
                result: ddc::set_input(&monitor, input),
                name,
                input,
            },
        ));
    }

    pub(super) fn poll_work(&mut self, ctx: &egui::Context) {
        let Some(done) = self.work.as_ref().and_then(Work::poll) else {
            return;
        };
        self.work = None;
        let mut inputs_changed = false;
        match done {
            Some(Done::Tested(Ok(test))) => self.test = Some(test),
            Some(Done::Tested(Err(e))) => self.set_status(format!("Test failed: {e:#}"), true),
            Some(Done::Reverted { inputs, result }) => {
                inputs_changed = inputs;
                match result {
                    Ok(()) => self.set_status("Restored the previous display settings.", false),
                    Err(e) => self.set_status(
                        format!(
                            "Revert failed: {e:#}. Check monitor buttons or use Ctrl+Alt+Shift+F12."
                        ),
                        true,
                    ),
                }
            }
            Some(Done::Switched {
                name,
                input,
                result,
            }) => {
                inputs_changed = true;
                match result {
                    Ok(()) => {
                        self.set_status(format!("Switched '{name}' to {input}."), false);
                        // Lets the tray re-detect the active desk.
                        platform::notify_config_changed();
                    }
                    Err(e) => self.set_status(format!("Could not switch '{name}': {e:#}"), true),
                }
            }
            None => self.set_status("The change was interrupted. Check your displays.", true),
        }
        if inputs_changed {
            self.start_ddc_probe(ctx);
        }
        self.set_hold(self.waiting());
        self.watch.display_changed(ctx);
    }

    /// The window is closing: never leave a test layout behind.
    pub(super) fn finish_work(&mut self) {
        if let Some(Done::Tested(Ok(test))) = self.work.take().and_then(Work::finish) {
            self.test = Some(test);
        }
        if let Some(t) = self.test.take()
            && let Err(e) = t.restore()
        {
            tracing::error!("Display restore failed: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests;
