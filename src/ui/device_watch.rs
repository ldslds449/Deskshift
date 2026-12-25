use super::*;
use std::sync::{Arc, OnceLock};

enum Change {
    Devices,
    Resume,
    Display,
    WorkArea,
    Status,
}

struct Snapshot {
    devices: Option<(Vec<DeviceInfo>, Vec<(String, String)>)>,
    monitors: Result<Vec<MonitorInfo>>,
    modes: Vec<active_displays::Supported>,
}

impl Snapshot {
    fn read(full: bool) -> Result<Self> {
        let monitors = disp::list_monitors();
        Ok(Self {
            modes: monitors
                .as_deref()
                .map(active_displays::all_modes)
                .unwrap_or_default(),
            devices: if full {
                Some((inp::list_devices()?, inp::pnp_devices()?))
            } else {
                None
            },
            monitors,
        })
    }
}

#[derive(Default)]
struct Schedule {
    next: Option<Instant>,
    confirm: bool,
    full: bool,
}

impl Schedule {
    fn changed(&mut self, now: Instant, devices: bool) {
        self.next = Some(now + Duration::from_millis(650));
        self.full |= devices;
        self.confirm |= devices;
    }

    fn due(&mut self, now: Instant) -> bool {
        if self.next.is_none_or(|at| at > now) {
            return false;
        }
        // USB hubs may enumerate their children after the first notification.
        self.next = self.confirm.then_some(now + Duration::from_millis(1800));
        self.confirm = false;
        true
    }
}

pub(super) struct Watch {
    events: Receiver<Change>,
    hwnd: Arc<OnceLock<isize>>,
    pub(super) input: Receiver<String>,
    schedule: Schedule,
    scan: Option<Receiver<Result<Snapshot>>>,
    stale: bool,
}

impl Watch {
    pub(super) fn start(ctx: egui::Context) -> Self {
        let (tx, events) = mpsc::channel();
        let (keys, input) = mpsc::sync_channel(1);
        let hwnd = Arc::new(OnceLock::new());
        let handle = hwnd.clone();
        std::thread::spawn(move || {
            let initial = tx.clone();
            let wake = ctx.clone();
            let result = run_message_loop(
                WindowOptions {
                    class_name: platform::WATCH_CLASS,
                    raw_input: false,
                },
                |w| {
                    let _ = handle.set(w.hwnd().0 as isize);
                    let _ = initial.send(Change::Status);
                    wake.request_repaint();
                    Ok(())
                },
                move |_, ev| {
                    let change = match ev {
                        Event::DevicesChanged => Change::Devices,
                        Event::DisplayChanged => Change::Display,
                        Event::WorkAreaChanged => Change::WorkArea,
                        Event::StatusChanged => Change::Status,
                        Event::Resumed => Change::Resume,
                        Event::Input {
                            device,
                            kind: InputKind::KeyPress | InputKind::MouseButton,
                        } => {
                            if keys.try_send(device.to_string()).is_ok() {
                                ctx.request_repaint();
                            }
                            return Flow::Continue;
                        }
                        Event::Close => return Flow::Quit,
                        _ => return Flow::Continue,
                    };
                    if tx.send(change).is_err() {
                        return Flow::Quit;
                    }
                    ctx.request_repaint();
                    Flow::Continue
                },
            );
            if let Err(e) = result {
                tracing::error!("Device notifications failed: {e:#}");
            }
        });
        Self {
            events,
            hwnd,
            input,
            schedule: Schedule::default(),
            scan: None,
            stale: false,
        }
    }

    pub(super) fn listen(&self) -> Result<()> {
        let hwnd = self
            .hwnd
            .get()
            .ok_or_else(|| anyhow::anyhow!("Device listener is not ready"))?;
        let _ = self.input.try_recv();
        inp::register(windows::Win32::Foundation::HWND(*hwnd as _))
    }

    pub(super) fn pending(&self) -> bool {
        self.schedule.next.is_some() || self.scan.is_some()
    }

    pub(super) fn display_changed(&mut self, ctx: &egui::Context) {
        self.stale = true;
        self.schedule.changed(Instant::now(), false);
        ctx.request_repaint();
    }

    pub(super) fn refresh(&mut self, ctx: &egui::Context) {
        self.stale = true;
        self.schedule.next = Some(Instant::now());
        self.schedule.full = true;
        ctx.request_repaint();
    }
}

impl SettingsApp {
    pub(super) fn poll_devices(&mut self, ctx: &egui::Context) {
        let watch = &mut self.watch;
        let mut status = false;
        while let Ok(change) = watch.events.try_recv() {
            match change {
                Change::Status => status = true,
                Change::WorkArea => self.placement.invalidate(),
                Change::Display | Change::Devices | Change::Resume => {
                    if !matches!(change, Change::Devices) {
                        self.placement.invalidate();
                    }
                    status |= matches!(change, Change::Resume);
                    watch.stale = true;
                    watch
                        .schedule
                        .changed(Instant::now(), !matches!(change, Change::Display));
                }
            }
        }
        if status
            || ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::WindowFocused(true)))
            })
        {
            self.service_running = platform::service_running();
            let status = platform::service_status();
            self.paused = status.as_ref().map(|s| s.paused);
            self.active_profile = status.and_then(|s| s.active);
        }
        if let Some(rx) = &watch.scan {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Device scan interrupted"))
                }
            };
            watch.scan = None;
            // A newer event or manual refresh supersedes this snapshot.
            if !watch.stale {
                if watch.schedule.next.is_none() {
                    watch.schedule.full = false;
                }
                match result {
                    Ok(snapshot) => {
                        if let Some((devices, pnp)) = snapshot.devices {
                            self.devices = devices;
                            self.pnp = pnp;
                            self.clear_device_cache();
                        }
                        match snapshot.monitors {
                            Ok(monitors) => {
                                self.monitors = monitors;
                                self.modes = snapshot.modes;
                            }
                            Err(e) => tracing::warn!("Display scan failed: {e:#}"),
                        }
                        if !self.watch.pending() {
                            self.refresh_audio();
                        }
                    }
                    Err(e) if !watch.pending() => {
                        self.set_status(format!("Device scan failed: {e:#}"), true)
                    }
                    Err(_) => {}
                }
            }
        }
        let watch = &mut self.watch;
        let now = Instant::now();
        if watch.schedule.due(now) {
            let (tx, rx) = mpsc::channel();
            watch.scan = Some(rx);
            watch.stale = false;
            let ctx = ctx.clone();
            let full = watch.schedule.full;
            std::thread::spawn(move || {
                let _ = tx.send(Snapshot::read(full));
                ctx.request_repaint();
            });
        } else if let Some(at) = watch.schedule.next {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }
}

#[cfg(test)]
mod tests;
