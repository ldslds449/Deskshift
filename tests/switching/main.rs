use deskshift::display::{MonitorLayout, Rational};
mod audio_switching;
mod audio_watch;
mod common;
mod deferred;
mod device_triggers;
mod display_configuration;
mod input_order;
#[path = "../common/monitor.rs"]
mod monitor;
mod restore_on_unplug;
mod safe_setup;
mod skip_unchanged;
mod startup;
mod wake_to_switch;
