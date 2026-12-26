//! DeskShift command-line tool (console). The tray app is `deskshift.exe`.

#[cfg(not(windows))]
fn main() {
    eprintln!("DeskShift only runs on Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = app::main() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod app {
    use anyhow::{Context, Result, bail};
    use deskshift::audio::win32::{self as aud, Win32Audio};
    use deskshift::audio::{AudioDeviceInfo, AudioEndpoint, AudioFlow};
    use deskshift::config::{Config, Hotkey, MonitorInput, Rule, RuleEvent};
    use deskshift::display::ddc;
    use deskshift::display::mccs::InputSource;
    use deskshift::display::win32::{self as disp, Win32Display};
    use deskshift::input::InputKind;
    use deskshift::input::win32 as inp;
    use deskshift::platform::window::{Event, Flow, WindowOptions, run_message_loop};
    use deskshift::platform::{self, SingleInstance};
    use deskshift::rules::RuleEngine;
    use deskshift::switching::{AUDIO_CHECK_MS, SwitchOutcome, Switcher};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_F11, VK_F12,
    };

    const USAGE: &str = "\
DeskShift - switch displays based on which keyboard/mouse you use

USAGE: deskshift-cli [--config <file>] [-v] <command> [args]

COMMANDS:
  devices                 List keyboards and mice with their persistent ids
  monitors                List connected monitors and their current modes
  watch [--moves]         Print which device produces each input event
  assign <profile>        Press a key / click a button on the devices to
                          assign them to <profile> (creates it if needed)
  capture <profile>       Save the current Windows display layout to <profile>
  apply <profile> [--keep | --dry-run]
                          Apply <profile>'s layout. Reverts after 15 s unless
                          you press Enter (or pass --keep). --dry-run only asks
                          Windows to validate it
  profiles                Show configured profiles
  startup [on|off]        Show / set launch of deskshift.exe at sign-in

MONITOR INPUTS (DDC/CI):
  inputs                  List monitors with current / supported inputs
  set-input <mon> <input> [--force]
                          Switch a monitor's input now. --force is needed
                          if it would leave this PC with no visible display
  map-input <profile> <mon> <input|none>
                          Make <profile> switch <mon> to <input>
  home-input <mon> <input>
                          Record which input THIS PC uses on <mon>
  <mon>   = number from `inputs`, part of the name, or the monitor id
  <input> = HDMI1, HDMI2, DP1, DP2, DVI1, VGA1 ... or a code like 0x1B

AUDIO (default devices):
  audio                   List playback / recording devices (* = default)
  set-audio <output|input> <dev>
                          Make <dev> the default device now
  map-audio <profile> <output|input> <dev>... | none
                          Make <profile> select <dev> as the default. With
                          several, the first connected one is used
  <dev> = number from `audio`, part of the name, or the endpoint id

RULES:
  hotkey <profile> <keys|none>
                          Hotkey trigger that switches to <profile>,
                          e.g. hotkey Laptop Ctrl+Alt+Shift+2 (replaces
                          the profile's hotkey triggers; none removes them)

  rules                   List triggers (edit them in the settings window
                          or under [[rules]] in the config file)
  run                     Switch automatically in this console (Ctrl+C to
                          exit). deskshift.exe does the same from the tray
                            Ctrl+Alt+Shift+F12  emergency: restore the safe setup
                            Ctrl+Alt+Shift+F11  pause / resume auto switching

Config file: %APPDATA%\\DeskShift\\config.toml";

    struct Args {
        config: PathBuf,
        command: String,
        rest: Vec<String>,
    }

    fn parse_args() -> Result<Args> {
        let mut config = Config::default_path();
        let mut verbose = false;
        let mut positional = Vec::new();
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            match a.as_str() {
                "--config" | "-c" => config = it.next().context("--config needs a path")?.into(),
                "-v" | "--verbose" => verbose = true,
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                _ => positional.push(a),
            }
        }
        let filter = std::env::var("DESKSHIFT_LOG").unwrap_or_else(|_| {
            if verbose {
                "debug".into()
            } else {
                "info".into()
            }
        });
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
            .with_writer(std::io::stderr)
            .with_target(false)
            .init();
        if positional.is_empty() {
            println!("{USAGE}");
            std::process::exit(2);
        }
        let command = positional.remove(0);
        Ok(Args {
            config,
            command,
            rest: positional,
        })
    }

    pub fn main() -> Result<()> {
        let args = parse_args()?;
        let arg1 = || {
            args.rest
                .first()
                .cloned()
                .context("missing <profile> argument")
        };
        let flag = |f: &str| args.rest.iter().any(|a| a == f);
        match args.command.as_str() {
            "devices" => cmd_devices(),
            "monitors" => cmd_monitors(),
            "watch" => cmd_watch(flag("--moves")),
            "assign" => cmd_assign(&args.config, &arg1()?),
            "capture" => cmd_capture(&args.config, &arg1()?),
            "apply" => cmd_apply(&args.config, &arg1()?, flag("--keep"), flag("--dry-run")),
            "profiles" => cmd_profiles(&args.config),
            "run" => cmd_run(&args.config),
            "startup" => cmd_startup(args.rest.first().map(String::as_str)),
            "inputs" => cmd_inputs(&args.config),
            "set-input" => cmd_set_input(&args.config, &args.rest, flag("--force")),
            "map-input" => cmd_map_input(&args.config, &args.rest),
            "home-input" => cmd_home_input(&args.config, &args.rest),
            "rules" => cmd_rules(&args.config),
            "hotkey" => cmd_hotkey(&args.config, &args.rest),
            "audio" => cmd_audio(),
            "set-audio" => cmd_set_audio(&args.rest),
            "map-audio" => cmd_map_audio(&args.config, &args.rest),
            other => bail!("unknown command '{other}'\n\n{USAGE}"),
        }
    }

    fn cmd_devices() -> Result<()> {
        let devices = inp::list_devices()?;
        for d in &devices {
            let ids = match (d.vendor_id, d.product_id) {
                (Some(v), Some(p)) => format!(" [{v:04X}:{p:04X}]"),
                _ => String::new(),
            };
            println!(
                "{:<8} {}{}",
                d.kind,
                d.name.as_deref().unwrap_or("(unnamed)"),
                ids
            );
            println!("         {}", d.id);
        }
        println!(
            "\n{} device(s). Note: one physical device may expose several entries.",
            devices.len()
        );
        Ok(())
    }

    fn cmd_monitors() -> Result<()> {
        let monitors = disp::list_monitors()?;
        for m in &monitors {
            let state = if m.active { "active" } else { "inactive" };
            println!(
                "{} [{}{:04X}] via {} - {}{}",
                if m.name.is_empty() {
                    "(unnamed)"
                } else {
                    &m.name
                },
                m.edid_manufacturer,
                m.edid_product,
                m.connector,
                state,
                m.gdi_name
                    .as_ref()
                    .map(|g| format!(" as {g}"))
                    .unwrap_or_default()
            );
            if let Some(l) = &m.mode {
                println!(
                    "    {}x{} @ {:.2} Hz, pos ({}, {}), rotation {}°{}",
                    l.width,
                    l.height,
                    l.refresh.as_f64(),
                    l.x,
                    l.y,
                    l.rotation,
                    if l.is_primary() { ", PRIMARY" } else { "" }
                );
            }
            println!("    id: {}", m.device_path);
        }
        println!("\n{} monitor(s) connected.", monitors.len());
        Ok(())
    }

    fn names_by_id() -> HashMap<String, String> {
        inp::list_devices()
            .unwrap_or_default()
            .into_iter()
            .map(|d| {
                let label = format!(
                    "{} {}",
                    d.kind,
                    d.name.unwrap_or_else(|| "(unnamed)".into())
                );
                (d.id.to_ascii_lowercase(), label)
            })
            .collect()
    }

    fn cmd_watch(show_moves: bool) -> Result<()> {
        let names = names_by_id();
        println!("Watching input (Ctrl+C to stop). Key identities are never read.");
        if !show_moves {
            println!("Mouse movement is summarised once per device; pass --moves to show all.");
        }
        let mut moved: HashMap<Rc<str>, ()> = HashMap::new();
        run_message_loop(
            WindowOptions {
                class_name: "DeskShift.Cli",
                raw_input: true,
            },
            |_| Ok(()),
            move |_, ev| {
                match ev {
                    Event::Input { device, kind } => {
                        if kind == InputKind::MouseMove
                            && !show_moves
                            && moved.insert(device.clone(), ()).is_some()
                        {
                            return Flow::Continue;
                        }
                        let label = names
                            .get(&device.to_ascii_lowercase())
                            .map(String::as_str)
                            .unwrap_or("?");
                        println!("{:<13} {label}\n              {device}", kind.to_string());
                    }
                    Event::DeviceArrived(d) => println!("+ connected    {d}"),
                    Event::DeviceRemoved(d) => println!("- disconnected {d}"),
                    _ => {}
                }
                Flow::Continue
            },
        )
    }

    fn cmd_assign(config_path: &Path, profile: &str) -> Result<()> {
        let mut config = Config::load(config_path)?;
        let names = names_by_id();
        const TIMEOUT: u32 = 20_000;
        println!("Assigning devices to '{profile}'.");
        println!(
            "Press any key on its KEYBOARD and click a button on its MOUSE (within {} s).",
            TIMEOUT / 1000
        );
        println!("Any key works; which key you press is not recorded.");

        let found: Rc<std::cell::RefCell<(Option<String>, Option<String>)>> = Default::default();
        let f = found.clone();
        run_message_loop(
            WindowOptions {
                class_name: "DeskShift.Cli",
                raw_input: true,
            },
            |w| {
                w.set_timer(1, TIMEOUT);
                Ok(())
            },
            move |_, ev| {
                let mut f = f.borrow_mut();
                match ev {
                    Event::Input {
                        device,
                        kind: InputKind::KeyPress,
                    } if f.0.is_none() => {
                        println!(
                            "  keyboard: {}",
                            names
                                .get(&device.to_ascii_lowercase())
                                .map(String::as_str)
                                .unwrap_or(&device)
                        );
                        f.0 = Some(device.to_string());
                    }
                    Event::Input {
                        device,
                        kind: InputKind::MouseButton,
                    } if f.1.is_none() => {
                        println!(
                            "  mouse:    {}",
                            names
                                .get(&device.to_ascii_lowercase())
                                .map(String::as_str)
                                .unwrap_or(&device)
                        );
                        f.1 = Some(device.to_string());
                    }
                    Event::Timer(_) => return Flow::Quit,
                    _ => {}
                }
                if f.0.is_some() && f.1.is_some() {
                    Flow::Quit
                } else {
                    Flow::Continue
                }
            },
        )?;

        let (kbd, mouse) = found.borrow().clone();
        if kbd.is_none() && mouse.is_none() {
            bail!("no input detected; nothing assigned");
        }
        let name = config.profile_mut_or_create(profile).name.clone();
        for id in kbd.iter().chain(mouse.iter()) {
            for from in config.unassign_device(id, &name) {
                println!("(moved from '{from}')");
            }
            if config
                .used_devices(&name)
                .all(|d| !d.eq_ignore_ascii_case(id))
            {
                config
                    .rules
                    .push(Rule::device("", RuleEvent::Used, id, &name));
            }
        }
        config.save(config_path)?;
        platform::notify_config_changed();
        println!("Saved to {}", config_path.display());
        Ok(())
    }

    fn cmd_capture(config_path: &Path, profile: &str) -> Result<()> {
        let mut config = Config::load(config_path)?;
        let layout = disp::capture_layout()?;
        layout
            .validate()
            .context("current layout is not restorable")?;
        for m in &layout.monitors {
            println!(
                "  {} {}x{} @ {:.2} Hz at ({}, {}){}",
                m.name,
                m.width,
                m.height,
                m.refresh.as_f64(),
                m.x,
                m.y,
                if m.is_primary() { " primary" } else { "" }
            );
        }
        let p = config.profile_mut_or_create(profile);
        p.active_displays = false;
        p.capture(layout);
        for k in &p.keep_displays {
            println!("  {} is left as is.", k.name);
        }
        config.save(config_path)?;
        platform::notify_config_changed();
        println!(
            "Captured layout into '{profile}' ({}).",
            config_path.display()
        );
        Ok(())
    }

    fn cmd_apply(config_path: &Path, profile: &str, keep: bool, dry_run: bool) -> Result<()> {
        let config = Config::load(config_path)?;
        let p = config
            .profile(profile)
            .with_context(|| format!("no profile named '{profile}'"))?;
        if dry_run {
            if let Some(mode) = p.projection {
                disp::set_projection(mode, false)?;
                println!(
                    "Projection mode '{}' passed Windows validation.",
                    mode.label()
                );
            }
            if let Some(layout) = p.target_layout(disp::capture_layout)? {
                disp::validate_layout(&layout, p.active_displays)?;
                println!(
                    "'{}' display layout passed Windows validation (nothing was changed).",
                    p.name
                );
            }
            for i in &p.inputs {
                println!(
                    "Would switch '{}' to {} (not checked: DDC/CI has no dry run).",
                    i.name, i.input
                );
            }
            for flow in [AudioFlow::Output, AudioFlow::Input] {
                let choices = p.audio(flow);
                if choices.is_empty() {
                    continue;
                }
                let present = aud::list(flow).unwrap_or_default();
                match deskshift::audio::available(&present, choices).next() {
                    Some((a, _)) => println!("Would make '{}' the default {flow}.", a.label()),
                    None => println!(
                        "Would not change the default {flow}: '{}' NOT connected.",
                        audio_names(choices)
                    ),
                }
            }
            return Ok(());
        }
        if !p.inputs.is_empty() || keep || !p.changes_display() {
            // Input switches can't be reliably undone (the monitor may stop
            // answering once it shows another computer), so no auto-revert:
            // go through the same path as the tray, including the
            // "no visible display" safety check.
            if !keep && !p.inputs.is_empty() {
                bail!(
                    "'{}' switches monitor inputs, which can't be auto-reverted. \
                     Re-run with --keep to apply it (have the monitor's buttons within reach).",
                    p.name
                );
            }
            let mut switcher = Switcher::new(&config, Win32Display).with_audio(Win32Audio);
            return match switcher.manual_switch(&p.name) {
                Some(SwitchOutcome::Switched { warnings, .. }) => {
                    println!("Applied '{}'.", p.name);
                    for w in warnings {
                        println!("Warning: {w}");
                    }
                    if switcher.audio_pending() {
                        println!("Watching the audio devices for a few seconds...");
                        while switcher.check_audio(Instant::now()) {
                            std::thread::sleep(Duration::from_millis(AUDIO_CHECK_MS.into()));
                        }
                    }
                    Ok(())
                }
                Some(SwitchOutcome::Failed { error, .. }) => bail!(error),
                None => bail!("switch did not run"),
            };
        }
        let snap = disp::snapshot()?;
        let start = Instant::now();
        if let Some(mode) = p.projection {
            disp::set_projection(mode, true)?;
        } else if let Some(layout) = p.target_layout(disp::capture_layout)? {
            disp::apply_layout(&layout, p.active_displays)?;
        }
        println!(
            "Applied '{}' in {} ms.",
            p.name,
            start.elapsed().as_millis()
        );
        if p.has_audio() {
            println!("(Audio devices are only switched with --keep.)");
        }
        if keep {
            return Ok(());
        }

        const REVERT_SECS: u64 = 15;
        println!(
            "Press Enter within {REVERT_SECS} s to keep this configuration; otherwise it reverts."
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Only an actual line confirms. EOF / errors (closed or
            // redirected stdin) must fall through to the revert.
            let mut s = String::new();
            if matches!(std::io::stdin().read_line(&mut s), Ok(n) if n > 0) {
                let _ = tx.send(());
            }
        });
        if rx.recv_timeout(Duration::from_secs(REVERT_SECS)).is_ok() {
            println!("Kept.");
            return Ok(());
        }
        println!("No confirmation; reverting.");
        disp::restore(&snap).context("revert failed")?;
        println!("Reverted.");
        Ok(())
    }

    /// Resolve a monitor argument: 1-based number, name substring or id.
    fn find_monitor(query: &str) -> Result<disp::MonitorInfo> {
        let monitors = disp::list_monitors()?;
        if let Ok(n) = query.parse::<usize>() {
            return monitors
                .get(n.wrapping_sub(1))
                .cloned()
                .with_context(|| format!("no monitor #{n}"));
        }
        if let Some(m) = monitors
            .iter()
            .find(|m| m.device_path.eq_ignore_ascii_case(query))
        {
            return Ok(m.clone());
        }
        let q = query.to_lowercase();
        let hits: Vec<_> = monitors
            .iter()
            .filter(|m| m.name.to_lowercase().contains(&q))
            .collect();
        match hits.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!("no monitor matches '{query}' (see `inputs`)"),
            _ => bail!("'{query}' matches several monitors; use its number from `inputs`"),
        }
    }

    fn parse_input(s: &str) -> Result<InputSource> {
        InputSource::parse(s)
            .with_context(|| format!("unknown input '{s}' (try HDMI1, DP1 or 0x11)"))
    }

    fn cmd_inputs(config_path: &Path) -> Result<()> {
        let config = Config::load(config_path)?;
        println!("Querying monitors over DDC/CI (this can take a few seconds)...");
        let infos = ddc::probe(true)?;
        for (i, m) in infos.iter().enumerate() {
            println!(
                "\n#{} {}",
                i + 1,
                if m.name.is_empty() {
                    "(unnamed)"
                } else {
                    &m.name
                }
            );
            match &m.current {
                Ok(cur) => println!("    current input : {cur}"),
                Err(e) => println!("    current input : unavailable ({e})"),
            }
            match &m.supported {
                Some(v) if !v.is_empty() => println!(
                    "    supported     : {}",
                    v.iter().map(|i| i.label()).collect::<Vec<_>>().join(", ")
                ),
                _ if m.active => println!("    supported     : not reported by the monitor"),
                _ => {}
            }
            match config.home_input(&m.device_path) {
                Some(h) => println!("    this PC uses  : {h}"),
                None => println!("    this PC uses  : not recorded (see `home-input`)"),
            }
            println!("    id            : {}", m.device_path);
        }
        Ok(())
    }

    fn cmd_set_input(config_path: &Path, rest: &[String], force: bool) -> Result<()> {
        let args: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--")).collect();
        let [mon, input] = args.as_slice() else {
            bail!("usage: set-input <monitor> <input> [--force]")
        };
        let config = Config::load(config_path)?;
        let m = find_monitor(mon)?;
        let input = parse_input(input)?;
        if !m.active {
            bail!(
                "'{}' is not active on this PC; DDC/CI can only reach active displays",
                m.name
            );
        }
        let active = disp::list_monitors()?.iter().filter(|m| m.active).count();
        let leaves = config.home_input(&m.device_path).is_none_or(|h| h != input);
        if leaves && active <= 1 && !force {
            bail!(
                "'{}' is this PC's only active display; switching it to {input} would leave you with no \
                 visible screen, and many monitors can't be switched back over DDC/CI from an input they \
                 aren't showing. Re-run with --force if you have another way back (monitor buttons or the \
                 other computer).",
                m.name
            );
        }
        ddc::set_input(&m.device_path, input)?;
        println!("'{}' switched to {input}.", m.name);
        Ok(())
    }

    fn cmd_map_input(config_path: &Path, rest: &[String]) -> Result<()> {
        let [profile, mon, input] = rest else {
            bail!("usage: map-input <profile> <monitor> <input|none>")
        };
        let mut config = Config::load(config_path)?;
        if config.profile(profile).is_none() {
            bail!("no profile named '{profile}'");
        }
        let m = find_monitor(mon)?;
        let p = config.profile_mut_or_create(profile);
        let off_again = p
            .inputs
            .iter()
            .any(|i| i.off_again && i.monitor.eq_ignore_ascii_case(&m.device_path));
        p.inputs
            .retain(|i| !i.monitor.eq_ignore_ascii_case(&m.device_path));
        if !input.eq_ignore_ascii_case("none") {
            let input = parse_input(input)?;
            p.inputs.push(MonitorInput {
                monitor: m.device_path.clone(),
                name: m.name.clone(),
                input,
                off_again,
            });
            println!("'{}' will switch '{}' to {input}.", p.name, m.name);
            if config.home_input(&m.device_path).is_none() {
                // Assume the monitor is showing this PC right now.
                match ddc::get_input(&m.device_path) {
                    Ok(home) => {
                        config.set_home_input(&m.device_path, &m.name, home);
                        println!(
                            "Recorded {home} as this PC's input on '{}' (change with `home-input`).",
                            m.name
                        );
                    }
                    Err(_) => {
                        println!("Note: record this PC's input with `home-input {mon} <input>`.")
                    }
                }
            }
        } else {
            println!(
                "Removed the input switch for '{}' from '{}'.",
                m.name, p.name
            );
        }
        config.save(config_path)?;
        platform::notify_config_changed();
        Ok(())
    }

    fn cmd_home_input(config_path: &Path, rest: &[String]) -> Result<()> {
        let [mon, input] = rest else {
            bail!("usage: home-input <monitor> <input>")
        };
        let mut config = Config::load(config_path)?;
        let m = find_monitor(mon)?;
        let input = parse_input(input)?;
        config.set_home_input(&m.device_path, &m.name, input);
        config.save(config_path)?;
        platform::notify_config_changed();
        println!("This PC uses {input} on '{}'.", m.name);
        Ok(())
    }

    fn parse_flow(s: &str) -> Result<AudioFlow> {
        match s.to_ascii_lowercase().as_str() {
            "output" | "out" | "playback" | "speaker" | "speakers" => Ok(AudioFlow::Output),
            "input" | "in" | "recording" | "mic" | "microphone" => Ok(AudioFlow::Input),
            _ => bail!("expected output or input, got '{s}'"),
        }
    }

    /// Find an audio device by 1-based number (as listed by `audio`), id,
    /// or unique name substring.
    fn find_audio(flow: AudioFlow, spec: &str) -> Result<AudioDeviceInfo> {
        let devices = aud::list(flow)?;
        if let Ok(n) = spec.parse::<usize>()
            && n >= 1
            && n <= devices.len()
        {
            return Ok(devices[n - 1].clone());
        }
        if let Some(d) = devices.iter().find(|d| d.id.eq_ignore_ascii_case(spec)) {
            return Ok(d.clone());
        }
        let needle = spec.to_lowercase();
        let hits: Vec<_> = devices
            .iter()
            .filter(|d| d.name.to_lowercase().contains(&needle))
            .collect();
        match hits.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!("no {flow} device matches '{spec}' (see `audio`)"),
            _ => bail!(
                "'{spec}' matches several {flow} devices: {}",
                hits.iter()
                    .map(|d| d.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    fn cmd_audio() -> Result<()> {
        for flow in [AudioFlow::Output, AudioFlow::Input] {
            println!(
                "{}:",
                if flow == AudioFlow::Output {
                    "Playback (output)"
                } else {
                    "Recording (input)"
                }
            );
            let devices = aud::list(flow)?;
            if devices.is_empty() {
                println!("  (none)");
            }
            for (i, d) in devices.iter().enumerate() {
                println!(
                    "  {}{} {}\n       {}",
                    if d.is_default { "*" } else { " " },
                    i + 1,
                    d.name,
                    d.id
                );
            }
            let [_, multimedia, comms] = aud::role_defaults(flow)?;
            for (role, id) in [("multimedia", multimedia), ("communications", comms)] {
                if let Some(id) = id
                    && !devices.iter().any(|d| d.is_default && d.id == id)
                {
                    let name = devices
                        .iter()
                        .find(|d| d.id == id)
                        .map(|d| d.name.as_str())
                        .unwrap_or(&id);
                    println!("  ({role} default: {name})");
                }
            }
        }
        Ok(())
    }

    fn cmd_set_audio(rest: &[String]) -> Result<()> {
        let [flow, dev] = rest else {
            bail!("usage: set-audio <output|input> <device>")
        };
        let flow = parse_flow(flow)?;
        let d = find_audio(flow, dev)?;
        aud::set_default(&d.id)?;
        let now = aud::current_default(flow)?;
        if now.as_deref() != Some(d.id.as_str()) {
            bail!("Windows still reports another default {flow} device");
        }
        println!("Default {flow}: {}", d.name);
        Ok(())
    }

    const MAP_AUDIO_USAGE: &str = "usage: map-audio <profile> <output|input> <device>... | none";

    fn audio_names(list: &[AudioEndpoint]) -> String {
        let names: Vec<_> = list.iter().map(AudioEndpoint::label).collect();
        names.join(" > ")
    }

    fn cmd_map_audio(config_path: &Path, rest: &[String]) -> Result<()> {
        let [profile, flow, devs @ ..] = rest else {
            bail!("{MAP_AUDIO_USAGE}")
        };
        if devs.is_empty() {
            bail!("{MAP_AUDIO_USAGE}")
        }
        let flow = parse_flow(flow)?;
        let mut config = Config::load(config_path)?;
        if config.profile(profile).is_none() {
            bail!("no profile named '{profile}'");
        }
        let mut list: Vec<AudioEndpoint> = Vec::new();
        if !matches!(devs, [one] if one.eq_ignore_ascii_case("none")) {
            for dev in devs {
                let ep = find_audio(flow, dev)?.endpoint();
                if list.iter().any(|l| l.id == ep.id) {
                    bail!("'{}' is listed twice", ep.name);
                }
                list.push(ep);
            }
        }
        let p = config.profile_mut_or_create(profile);
        *p.audio_mut(flow) = list.clone();
        let name = p.name.clone();
        config.save(config_path)?;
        platform::notify_config_changed();
        match list.as_slice() {
            [] => println!("'{name}' no longer changes the {flow} device."),
            [one] => println!("'{name}' will select {} as the default {flow}.", one.name),
            _ => println!(
                "'{name}' will select the first connected {flow} of: {}",
                audio_names(&list)
            ),
        }
        Ok(())
    }

    fn cmd_hotkey(config_path: &Path, rest: &[String]) -> Result<()> {
        let [profile, keys] = rest else {
            bail!("usage: hotkey <profile> <keys|none>")
        };
        let mut config = Config::load(config_path)?;
        if config.profile(profile).is_none() {
            bail!("no profile named '{profile}'");
        }
        let hk = if keys.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(Hotkey::parse(keys).map_err(|e| anyhow::anyhow!(e))?)
        };
        let name = config
            .profile(profile)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        config
            .rules
            .retain(|r| !(r.event == RuleEvent::Hotkey && r.profile.eq_ignore_ascii_case(&name)));
        if let Some(hk) = hk {
            config
                .rules
                .push(Rule::hotkey(&format!("{hk} → {name}"), Some(hk), &name));
        }
        config.save(config_path)?;
        platform::notify_config_changed();
        match hk {
            Some(hk) => println!("{hk} now switches to '{name}'."),
            None => println!("Removed the hotkey triggers of '{name}'."),
        }
        Ok(())
    }

    fn cmd_rules(config_path: &Path) -> Result<()> {
        let config = Config::load(config_path)?;
        if config.rules.is_empty() {
            println!("No triggers.");
        }
        let mut names = names_by_id();
        if config.rules.iter().any(|r| r.device.starts_with("pnp:")) {
            names.extend(inp::pnp_devices()?);
        }
        for r in &config.rules {
            let off = if r.enabled { "" } else { " [disabled]" };
            if r.event == RuleEvent::Hotkey {
                let keys = r
                    .keys
                    .map(|k| k.to_string())
                    .unwrap_or_else(|| "(no keys)".into());
                println!(
                    "{}{off}: when {keys} is pressed -> activate '{}'",
                    r.describe(),
                    r.profile
                );
                continue;
            }
            let dev = names
                .iter()
                .find(|(id, _)| r.device_match.matches(&r.device, id))
                .map(|(_, name)| name.as_str())
                .unwrap_or("(not connected)");
            println!(
                "{}{off}: when {dev} is {}{} -> activate '{}'\n    {}: {}",
                r.describe(),
                r.event,
                if r.checks_startup() {
                    " (also at startup)"
                } else {
                    ""
                },
                r.profile,
                r.device_match.label(),
                r.device
            );
        }
        Ok(())
    }

    fn cmd_startup(arg: Option<&str>) -> Result<()> {
        match arg {
            None => {}
            Some("on") => platform::set_startup(true)?,
            Some("off") => platform::set_startup(false)?,
            Some(other) => bail!("expected 'on' or 'off', got '{other}'"),
        }
        println!(
            "Launch at sign-in: {}",
            match platform::startup() {
                platform::Startup::Off => "OFF",
                platform::Startup::Task => "ON (scheduled task)",
                platform::Startup::RunKey => "ON (Run registry key)",
            }
        );
        Ok(())
    }

    fn cmd_profiles(config_path: &Path) -> Result<()> {
        let config = Config::load(config_path)?;
        println!("Config: {}", config_path.display());
        if config.profiles.is_empty() {
            println!("No profiles. Use `assign` and `capture` to create one.");
        }
        let names = names_by_id();
        for p in &config.profiles {
            println!("\n[{}]", p.name);
            for d in config.used_devices(&p.name) {
                let label = names
                    .get(&d.to_ascii_lowercase())
                    .map(String::as_str)
                    .unwrap_or("(not connected)");
                println!("  device  {label}\n          {d}");
            }
            match &p.display {
                Some(l) => {
                    for m in &l.monitors {
                        println!(
                            "  monitor {} {}x{} @ {:.2} Hz ({}, {}){}",
                            m.name,
                            m.width,
                            m.height,
                            m.refresh.as_f64(),
                            m.x,
                            m.y,
                            if m.is_primary() { " primary" } else { "" }
                        );
                    }
                    for k in &p.keep_displays {
                        println!("  monitor {} left as is", k.name);
                    }
                    if p.keep_new {
                        for k in &p.off_displays {
                            println!("  monitor {} off", k.name);
                        }
                        println!("  new monitors left as is");
                    }
                }
                None => match p.projection {
                    Some(mode) => println!("  Projection mode: {}", mode.label()),
                    None => println!("  (no display layout captured)"),
                },
            }
            for i in &p.inputs {
                println!(
                    "  input   {} -> {}",
                    if i.name.is_empty() {
                        &i.monitor
                    } else {
                        &i.name
                    },
                    i.input
                );
            }
            for flow in [AudioFlow::Output, AudioFlow::Input] {
                let choices = p.audio(flow);
                if !choices.is_empty() {
                    println!("  audio   {flow}: {}", audio_names(choices));
                }
            }
        }
        Ok(())
    }

    const HOTKEY_EMERGENCY: i32 = 1;
    const HOTKEY_PAUSE: i32 = 2;
    const HOTKEY_TRIGGER_BASE: i32 = 100;
    const TIMER_DEFERRED: usize = 1;
    const TIMER_STARTUP: usize = 2;
    const TIMER_AUDIO: usize = 3;
    const TIMER_MISSING: usize = 4;
    const TIMER_WAIT: usize = 5;

    fn cmd_run(config_path: &Path) -> Result<()> {
        let config_path = config_path.to_path_buf();
        // Shares the tray app's single-instance mutex.
        let Some(_instance) = SingleInstance::acquire(platform::SERVICE_MUTEX)? else {
            bail!("DeskShift is already running (check the system tray)");
        };

        let config = Config::load(&config_path)?;
        if config.profiles.len() < 2 {
            tracing::warn!("fewer than two profiles configured; nothing to switch between");
        }
        let mut switcher = Switcher::new(&config, Win32Display).with_audio(Win32Audio);
        // Hotkey triggers are fixed for this run (restart `run` after editing).
        let profile_keys: Vec<(String, Option<Hotkey>)> = config
            .rules
            .iter()
            .map(|r| (r.profile.clone(), r.active_hotkey()))
            .collect();
        let setup_keys = profile_keys.clone();
        let connected = inp::list_devices()
            .unwrap_or_default()
            .into_iter()
            .map(|d| d.id);
        let mut rules = RuleEngine::new(&config.rules, connected);
        rules.set_waits(&config.profiles);
        tracing::info!(
            active = switcher.active_name().unwrap_or("(unknown)"),
            profiles = config.profiles.len(),
            "DeskShift running"
        );

        let check_startup = rules.checks_startup(RuleEvent::Connected);
        let check_missing = rules.checks_startup(RuleEvent::Disconnected);
        let initial_active = switcher.active_name().map(str::to_owned);
        run_message_loop(
            WindowOptions {
                class_name: platform::SERVICE_CLASS,
                raw_input: true,
            },
            |w| {
                w.publish_status(initial_active.as_deref(), !config.settings.auto_switch);
                if check_startup {
                    w.set_timer(TIMER_STARTUP, deskshift::service::STARTUP_CHECK_MS);
                }
                if check_missing {
                    w.set_timer(TIMER_MISSING, deskshift::service::MISSING_CHECK_MS);
                }
                let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
                if let Err(e) = w.register_hotkey(HOTKEY_EMERGENCY, mods, VK_F12.0 as u32) {
                    tracing::warn!("emergency hotkey unavailable: {e:#}");
                }
                if let Err(e) = w.register_hotkey(HOTKEY_PAUSE, mods, VK_F11.0 as u32) {
                    tracing::warn!("pause hotkey unavailable: {e:#}");
                }
                for (i, (name, hk)) in setup_keys.iter().enumerate() {
                    if let Some(hk) = hk {
                        let m = HOT_KEY_MODIFIERS(hk.modifiers() | MOD_NOREPEAT.0);
                        match w.register_hotkey(HOTKEY_TRIGGER_BASE + i as i32, m, hk.vk) {
                            Ok(()) => tracing::info!("{hk} switches to '{name}'"),
                            Err(e) => tracing::warn!("hotkey {hk} for '{name}' unavailable: {e:#}"),
                        }
                    }
                }
                Ok(())
            },
            move |w, ev| {
                let refresh = matches!(
                    ev,
                    Event::DisplayChanged
                        | Event::ConfigChanged
                        | Event::Timer(TIMER_STARTUP | TIMER_MISSING)
                        | Event::SetPaused(_)
                        | Event::Hotkey(HOTKEY_PAUSE)
                );
                let device_event = matches!(
                    ev,
                    Event::DevicesChanged
                        | Event::DeviceArrived(_)
                        | Event::DeviceRemoved(_)
                        | Event::Timer(TIMER_DEFERRED | TIMER_STARTUP | TIMER_MISSING | TIMER_WAIT)
                );
                let outcome = match ev {
                    Event::Input { device, kind } => {
                        switcher.on_input(&device, kind, Instant::now())
                    }
                    Event::Hotkey(HOTKEY_EMERGENCY) => {
                        tracing::warn!(
                            "emergency hotkey: restoring the safe setup, automatic switching paused"
                        );
                        switcher.restore_safe()
                    }
                    Event::Hotkey(id) if id >= HOTKEY_TRIGGER_BASE => {
                        let name = profile_keys
                            .get((id - HOTKEY_TRIGGER_BASE) as usize)
                            .map(|(n, _)| n.clone());
                        name.and_then(|n: String| switcher.manual_switch(&n))
                    }
                    Event::Hotkey(HOTKEY_PAUSE) => {
                        let engine = switcher.engine_mut();
                        let paused = !engine.is_paused();
                        engine.set_paused(paused);
                        tracing::info!(
                            "automatic switching {}",
                            if paused { "paused" } else { "resumed" }
                        );
                        None
                    }
                    Event::Hold(hold) => {
                        tracing::info!(
                            "automatic switching {} by settings window",
                            if hold { "held" } else { "released" }
                        );
                        switcher.engine_mut().set_external_hold(hold);
                        None
                    }
                    Event::SetPaused(paused) => {
                        switcher.engine_mut().set_paused(paused);
                        None
                    }
                    Event::ActivateProfile(index, key, reapply) => {
                        switcher.activate_saved(index, key, reapply)
                    }
                    Event::ConfigChanged => {
                        match Config::load(&config_path) {
                            Ok(c) => {
                                switcher.reload(&c);
                                rules.set_rules(&c.rules);
                                rules.set_waits(&c.profiles);
                                tracing::info!("configuration reloaded");
                            }
                            Err(e) => tracing::error!("reload failed: {e:#}"),
                        }
                        None
                    }
                    Event::DisplayChanged => {
                        switcher.redetect();
                        None
                    }
                    Event::Close => return Flow::Quit,
                    Event::DevicesChanged => switcher
                        .on_rules(&rules.devices_changed(), Instant::now())
                        .pop(),
                    Event::Timer(TIMER_WAIT) => {
                        w.kill_timer(TIMER_WAIT);
                        let now = Instant::now();
                        rules.take_due(now).and_then(|(since, actions)| {
                            switcher.on_waited(since, &actions, now).pop()
                        })
                    }
                    Event::Timer(TIMER_AUDIO) => {
                        if !switcher.check_audio(Instant::now()) {
                            w.kill_timer(TIMER_AUDIO);
                        }
                        None
                    }
                    Event::Timer(TIMER_DEFERRED) => {
                        w.kill_timer(TIMER_DEFERRED);
                        switcher.run_deferred(Instant::now())
                    }
                    Event::Timer(id @ (TIMER_STARTUP | TIMER_MISSING)) => {
                        w.kill_timer(id);
                        switcher.redetect();
                        let now = Instant::now();
                        let targets = if id == TIMER_STARTUP {
                            rules.startup(now)
                        } else {
                            rules.startup_missing(now)
                        };
                        switcher.on_startup(&targets, now)
                    }
                    Event::DeviceArrived(d) => {
                        tracing::debug!(device = %d, "input device connected");
                        let targets = rules.on_arrival(&d, Instant::now());
                        switcher.on_rules(&targets, Instant::now()).pop()
                    }
                    Event::DeviceRemoved(d) => {
                        tracing::info!(device = %d, "input device disconnected");
                        let targets = rules.on_removal(&d, Instant::now());
                        switcher.on_rules(&targets, Instant::now()).pop()
                    }
                    _ => None,
                };
                if device_event && let Some(wait) = rules.due_in(Instant::now()) {
                    switcher.drop_deferred();
                    w.set_timer(TIMER_WAIT, wait.as_millis() as u32 + 1);
                }
                if device_event && let Some(wait) = switcher.deferred_in(Instant::now()) {
                    w.set_timer(TIMER_DEFERRED, wait.as_millis() as u32 + 50);
                }
                if outcome.is_some() && switcher.audio_pending() {
                    w.set_timer(TIMER_AUDIO, AUDIO_CHECK_MS);
                }
                if refresh || outcome.is_some() {
                    w.publish_status(switcher.active_name(), switcher.engine().is_paused());
                }
                match outcome {
                    Some(SwitchOutcome::Switched { from, to, warnings }) => {
                        tracing::info!(from = from.as_deref().unwrap_or("(unknown)"), to = %to, "switched");
                        for w in warnings {
                            tracing::warn!("{w}");
                        }
                    }
                    Some(SwitchOutcome::Failed { to, error }) => {
                        tracing::error!(to = %to, "switch failed: {error}")
                    }
                    None => {}
                }
                Flow::Continue
            },
        )
    }
}
