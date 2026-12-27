use std::collections::{HashMap, HashSet};
use std::io::{BufRead as _, ErrorKind};
use std::iter::Peekable;
use std::path::Path;
use std::{env, slice};

use anyhow::{anyhow, bail, Context};
use niri_config::OutputName;
use niri_ipc::socket::Socket;
use niri_ipc::{
    Action, Cast, CastKind, CastTarget, Event, KeyboardLayouts, LogicalOutput, Mode, Output,
    OutputConfigChanged, OutputRenderTimes, Overview, Request, Response, Transform, Window,
    WindowLayout,
};
use serde_json::json;

use crate::cli::Msg;
use crate::utils::version;

pub fn handle_msg(mut msg: Msg, json: bool, print_request: bool) -> anyhow::Result<()> {
    // For actions taking paths, prepend the niri CLI's working directory.
    if let Msg::Action {
        action:
            Action::Screenshot { path, .. }
            | Action::ScreenshotScreen { path, .. }
            | Action::ScreenshotWindow { path, .. },
    } = &mut msg
    {
        if let Some(path) = path {
            ensure_absolute_path(path).context("error making the path absolute")?;
        }
    }

    let request = match &msg {
        Msg::Version => Request::Version,
        Msg::Outputs => Request::Outputs,
        Msg::FocusedWindow => Request::FocusedWindow,
        Msg::FocusedOutput => Request::FocusedOutput,
        Msg::PickWindow => Request::PickWindow,
        Msg::PickColor => Request::PickColor,
        Msg::Action { action } => Request::Action(action.clone()),
        Msg::Output { output, action } => Request::Output {
            output: output.clone(),
            action: action.clone(),
        },
        Msg::Workspaces => Request::Workspaces,
        Msg::Windows => Request::Windows,
        Msg::Layers => Request::Layers,
        Msg::KeyboardLayouts => Request::KeyboardLayouts,
        Msg::EventStream => Request::EventStream,
        Msg::RequestError => Request::ReturnError,
        Msg::OverviewState => Request::OverviewState,
        Msg::Casts => Request::Casts,
        Msg::RawRequest => {
            let mut buf = Vec::new();
            let mut stdin = std::io::stdin().lock();
            stdin
                .read_until(b'\n', &mut buf)
                .context("error reading from stdin")?;
            serde_json::from_slice(&buf).context("error parsing request JSON from stdin")?
        }
        Msg::RenderTimes => Request::RenderTimes,
    };

    if print_request {
        let json_str =
            serde_json::to_string(&request).context("error formatting request as JSON")?;
        println!("{json_str}");
        return Ok(());
    }

    let is_event_stream = matches!(request, Request::EventStream);
    let mut socket = Socket::connect().context("error connecting to the niri socket")?;

    let result = socket.send(request);

    // For errors that can be caused by a version mismatch between the running niri instance and
    // the niri msg CLI, we will try to fetch and compare the versions.
    let check_compositor_version = match &result {
        Err(err) => {
            // Response JSON parsing errors.
            matches!(
                err.kind(),
                ErrorKind::InvalidData | ErrorKind::UnexpectedEof
            )
        }
        // Error returned from niri.
        Ok(Err(_)) => true,
        _ => false,
    };

    let compositor_version = if check_compositor_version && !matches!(msg, Msg::Version) {
        // Reconnect to support older niri versions with one request per connection.
        Socket::connect()
            .and_then(|mut socket| socket.send(Request::Version))
            .ok()
    } else {
        None
    };

    // Default SIGPIPE so that our prints don't panic on stdout closing.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    // Check for CLI-server version mismatch to add helpful context.
    match compositor_version {
        Some(Ok(Response::Version(compositor_version))) => {
            let cli_version = version();
            if cli_version != compositor_version {
                eprintln!("Running niri compositor has a different version from the niri CLI:");
                eprintln!("Compositor version: {compositor_version}");
                eprintln!("CLI version:        {cli_version}");
                eprintln!("Did you forget to restart niri after an update?");
                eprintln!();
            }
        }
        Some(_) => {
            eprintln!("Unable to get the running niri compositor version.");
            eprintln!("Did you forget to restart niri after an update?");
            eprintln!();
        }
        None => {
            // Communication error, or the original request was already a version request, or the
            // original request had succeeded. Don't add irrelevant context.
        }
    }

    let reply = result.context("error communicating with niri")?;
    let response = reply.map_err(|err_msg| anyhow!(err_msg).context("niri returned an error"))?;

    match msg {
        Msg::RequestError => {
            bail!("unexpected response: expected an error, got {response:?}");
        }
        Msg::Version => {
            let Response::Version(compositor_version) = response else {
                bail!("unexpected response: expected Version, got {response:?}");
            };

            let cli_version = version();

            if json {
                println!(
                    "{}",
                    json!({
                        "compositor": compositor_version,
                        "cli": cli_version,
                    })
                );
                return Ok(());
            }

            if cli_version != compositor_version {
                eprintln!("Running niri compositor has a different version from the niri CLI.");
                eprintln!("Did you forget to restart niri after an update?");
                eprintln!();
            }

            println!("Compositor version: {compositor_version}");
            println!("CLI version:        {cli_version}");
        }
        Msg::Outputs => {
            let Response::Outputs(outputs) = response else {
                bail!("unexpected response: expected Outputs, got {response:?}");
            };

            if json {
                let output =
                    serde_json::to_string(&outputs).context("error formatting response")?;
                println!("{output}");
                return Ok(());
            }

            let mut outputs = outputs
                .into_values()
                .map(|out| (OutputName::from_ipc_output(&out), out))
                .collect::<Vec<_>>();
            outputs.sort_unstable_by(|a, b| a.0.compare(&b.0));

            for (_name, output) in outputs.into_iter() {
                print_output(output)?;
                println!();
            }
        }
        Msg::FocusedWindow => {
            let Response::FocusedWindow(window) = response else {
                bail!("unexpected response: expected FocusedWindow, got {response:?}");
            };

            if json {
                let window = serde_json::to_string(&window).context("error formatting response")?;
                println!("{window}");
                return Ok(());
            }

            if let Some(window) = window {
                print_window(&window);
            } else {
                println!("No window is focused.");
            }
        }
        Msg::Windows => {
            let Response::Windows(mut windows) = response else {
                bail!("unexpected response: expected Windows, got {response:?}");
            };

            if json {
                let windows =
                    serde_json::to_string(&windows).context("error formatting response")?;
                println!("{windows}");
                return Ok(());
            }

            windows.sort_unstable_by_key(|a| a.id);

            for window in windows {
                print_window(&window);
                println!();
            }
        }
        Msg::Layers => {
            let Response::Layers(mut layers) = response else {
                bail!("unexpected response: expected Layers, got {response:?}");
            };

            if json {
                let layers = serde_json::to_string(&layers).context("error formatting response")?;
                println!("{layers}");
                return Ok(());
            }

            layers.sort_by(|a, b| {
                Ord::cmp(&a.output, &b.output)
                    .then_with(|| Ord::cmp(&a.layer, &b.layer))
                    .then_with(|| Ord::cmp(&a.namespace, &b.namespace))
            });
            let mut iter = layers.iter().peekable();

            let print = |surface: &niri_ipc::LayerSurface| {
                println!("    Surface:");
                println!("      Namespace: \"{}\"", surface.namespace);

                let interactivity = match surface.keyboard_interactivity {
                    niri_ipc::LayerSurfaceKeyboardInteractivity::None => "none",
                    niri_ipc::LayerSurfaceKeyboardInteractivity::Exclusive => "exclusive",
                    niri_ipc::LayerSurfaceKeyboardInteractivity::OnDemand => "on-demand",
                };
                println!("      Keyboard interactivity: {interactivity}");
            };

            let print_layer = |iter: &mut Peekable<slice::Iter<niri_ipc::LayerSurface>>,
                               output: &str,
                               layer| {
                let mut empty = true;
                while let Some(surface) = iter.next_if(|s| s.output == output && s.layer == layer) {
                    empty = false;
                    println!();
                    print(surface);
                }
                if empty {
                    println!(" (empty)\n");
                } else {
                    println!();
                }
            };

            while let Some(surface) = iter.peek() {
                let output = &surface.output;
                println!("Output \"{output}\":");

                print!("  Background layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Background);

                print!("  Bottom layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Bottom);

                print!("  Top layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Top);

                print!("  Overlay layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Overlay);
            }
        }
        Msg::FocusedOutput => {
            let Response::FocusedOutput(output) = response else {
                bail!("unexpected response: expected FocusedOutput, got {response:?}");
            };

            if json {
                let output = serde_json::to_string(&output).context("error formatting response")?;
                println!("{output}");
                return Ok(());
            }

            if let Some(output) = output {
                print_output(output)?;
            } else {
                println!("No output is focused.");
            }
        }
        Msg::PickWindow => {
            let Response::PickedWindow(window) = response else {
                bail!("unexpected response: expected PickedWindow, got {response:?}");
            };

            if json {
                let window = serde_json::to_string(&window).context("error formatting response")?;
                println!("{window}");
                return Ok(());
            }

            if let Some(window) = window {
                print_window(&window);
            } else {
                println!("No window selected.");
            }
        }
        Msg::PickColor => {
            let Response::PickedColor(color) = response else {
                bail!("unexpected response: expected PickedColor, got {response:?}");
            };

            if json {
                let color = serde_json::to_string(&color).context("error formatting response")?;
                println!("{color}");
                return Ok(());
            }

            if let Some(color) = color {
                let [r, g, b] = color.rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);

                println!("Picked color: rgb({r}, {g}, {b})",);
                println!("Hex: #{r:02x}{g:02x}{b:02x}");
            } else {
                println!("No color was picked.");
            }
        }
        Msg::Action { .. } => {
            let Response::Handled = response else {
                bail!("unexpected response: expected Handled, got {response:?}");
            };
        }
        Msg::Output { output, .. } => {
            let Response::OutputConfigChanged(response) = response else {
                bail!("unexpected response: expected OutputConfigChanged, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            if response == OutputConfigChanged::OutputWasMissing {
                println!("Output \"{output}\" is not connected.");
                println!("The change will apply when it is connected.");
            }
        }
        Msg::Workspaces => {
            let Response::Workspaces(mut response) = response else {
                bail!("unexpected response: expected Workspaces, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            if response.is_empty() {
                println!("No workspaces.");
                return Ok(());
            }

            response.sort_by_key(|ws| ws.idx);
            response.sort_by(|a, b| a.output.cmp(&b.output));

            let mut current_output = if let Some(output) = response[0].output.as_deref() {
                println!("Output \"{output}\":");
                Some(output)
            } else {
                println!("No output:");
                None
            };

            for ws in &response {
                if ws.output.as_deref() != current_output {
                    let output = ws.output.as_deref().context(
                        "invalid response: workspace with no output \
                         following a workspace with an output",
                    )?;
                    current_output = Some(output);
                    println!("\nOutput \"{output}\":");
                }

                let is_active = if ws.is_active { " * " } else { "   " };
                let idx = ws.idx;
                let name = if let Some(name) = ws.name.as_deref() {
                    format!(" \"{name}\"")
                } else {
                    String::new()
                };
                println!("{is_active}{idx}{name}");
            }
        }
        Msg::KeyboardLayouts => {
            let Response::KeyboardLayouts(response) = response else {
                bail!("unexpected response: expected KeyboardLayouts, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            let KeyboardLayouts { names, current_idx } = response;
            let current_idx = usize::from(current_idx);

            println!("Keyboard layouts:");
            for (idx, name) in names.iter().enumerate() {
                let is_active = if idx == current_idx { " * " } else { "   " };
                println!("{is_active}{idx} {name}");
            }
        }
        Msg::EventStream => {
            let Response::Handled = response else {
                bail!("unexpected response: expected Handled, got {response:?}");
            };

            if !json {
                println!("Started reading events.");
            }

            let mut read_event = socket.read_events();
            loop {
                let event = read_event().context("error reading event from niri")?;

                if json {
                    let event = serde_json::to_string(&event).context("error formatting event")?;
                    println!("{event}");
                    continue;
                }

                match event {
                    Event::WorkspacesChanged { workspaces } => {
                        println!("Workspaces changed: {workspaces:?}");
                    }
                    Event::WorkspaceUrgencyChanged { id, urgent } => {
                        println!("Workspace {id}: urgency changed to {urgent}");
                    }
                    Event::WorkspaceActivated { id, focused } => {
                        let word = if focused { "focused" } else { "activated" };
                        println!("Workspace {word}: {id}");
                    }
                    Event::WorkspaceActiveWindowChanged {
                        workspace_id,
                        active_window_id,
                    } => {
                        println!(
                            "Workspace {workspace_id}: \
                             active window changed to {active_window_id:?}"
                        );
                    }
                    Event::WindowsChanged { windows } => {
                        println!("Windows changed: {windows:?}");
                    }
                    Event::WindowOpenedOrChanged { window } => {
                        println!("Window opened or changed: {window:?}");
                    }
                    Event::WindowClosed { id } => {
                        println!("Window closed: {id}");
                    }
                    Event::WindowFocusChanged { id } => {
                        println!("Window focus changed: {id:?}");
                    }
                    Event::WindowFocusTimestampChanged {
                        id,
                        focus_timestamp,
                    } => {
                        println!("Window {id}: focus timestamp changed to {focus_timestamp:?}");
                    }
                    Event::WindowUrgencyChanged { id, urgent } => {
                        println!("Window {id}: urgency changed to {urgent}");
                    }
                    Event::WindowLayoutsChanged { changes } => {
                        println!("Window layouts changed: {changes:?}");
                    }
                    Event::KeyboardLayoutsChanged { keyboard_layouts } => {
                        println!("Keyboard layouts changed: {keyboard_layouts:?}");
                    }
                    Event::KeyboardLayoutSwitched { idx } => {
                        println!("Keyboard layout switched: {idx}");
                    }
                    Event::OverviewOpenedOrClosed { is_open: opened } => {
                        println!("Overview toggled: {opened}");
                    }
                    Event::ConfigLoaded { failed } => {
                        let status = if failed {
                            "with an error"
                        } else {
                            "successfully"
                        };
                        println!("Config loaded {status}");
                    }
                    Event::ScreenshotCaptured { path } => {
                        let mut parts = vec![];
                        parts.push("copied to clipboard".to_string());
                        if let Some(path) = &path {
                            parts.push(format!("saved to {path}"));
                        }
                        let description = parts.join(" and ");
                        println!("Screenshot captured: {description}");
                    }
                    Event::CastsChanged { casts } => {
                        println!("Casts changed: {casts:?}");
                    }
                    Event::CastStartedOrChanged { cast } => {
                        println!("Cast started or changed: {cast:?}");
                    }
                    Event::CastStopped { stream_id } => {
                        println!("Cast stopped: stream id {stream_id}");
                    }
                    Event::TouchpadToggled { on } => {
                        println!("Touchpad enabled: {on}");
                    }
                }
            }
        }
        Msg::OverviewState => {
            let Response::OverviewState(response) = response else {
                bail!("unexpected response: expected Overview, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            let Overview { is_open } = response;
            if is_open {
                println!("Overview is open.");
            } else {
                println!("Overview is closed.");
            }
        }
        Msg::Casts => {
            let Response::Casts(mut casts) = response else {
                bail!("unexpected response: expected Casts, got {response:?}");
            };

            if json {
                let casts = serde_json::to_string(&casts).context("error formatting response")?;
                println!("{casts}");
                return Ok(());
            }

            if casts.is_empty() {
                println!("No screencasts.");
                return Ok(());
            }

            casts.sort_by_key(|c| (c.session_id, c.stream_id));
            for cast in casts {
                print_cast(&cast);
                println!();
            }
        }
        Msg::RawRequest => {
            let output = serde_json::to_string(&response).context("error formatting response")?;
            println!("{output}");

            if is_event_stream {
                let mut read_event = socket.read_events();
                loop {
                    let event = read_event().context("error reading event from niri")?;
                    let event = serde_json::to_string(&event).context("error formatting event")?;
                    println!("{event}");
                }
            }
        }
        Msg::RenderTimes => {
            let Response::RenderTimes(times) = response else {
                bail!("unexpected response: expected RenderTimes, got {response:?}");
            };
            watch_render_times(times, json)?;
        }
    }

    Ok(())
}

/// Prints render time statistics every second, each over the frames since the previous print.
///
/// One aligned line per output, under a column header which repeats every
/// `RENDER_TIMES_HEADER_EVERY` lines and after each missed VBlank's line. An idle output prints
/// one line until it is busy again. JSON has all values, also the ones without a column.
fn watch_render_times(
    mut times: HashMap<String, OutputRenderTimes>,
    json: bool,
) -> anyhow::Result<()> {
    const RENDER_TIMES_HEADER_EVERY: usize = 20;

    let mut previous: HashMap<String, OutputRenderTimes> = HashMap::new();
    let mut lines_since_header = None;
    // Labels change with the VRR state, so the width only grows to keep the columns aligned.
    let mut name_width = 0;
    let mut idle: HashSet<String> = HashSet::new();
    let mut last_shown: HashMap<String, u64> = HashMap::new();
    if !json {
        println!("{RENDER_TIMES_LEGEND}");
    }
    loop {
        if json {
            retain_new_frames(&mut times, &mut last_shown);
            let line = serde_json::to_string(&times).context("error formatting response")?;
            println!("{line}");
        } else {
            let mut names: Vec<_> = times.keys().cloned().collect();
            names.sort();
            let widest = names
                .iter()
                .map(|name| render_times_label(name, &times[name]).len())
                .max()
                .unwrap_or(0);
            if widest > name_width {
                name_width = widest;
                lines_since_header = None;
            }
            for name in names {
                let t = &times[&name];
                if let Some(note) = render_times_note(&name, t, previous.get(&name)) {
                    println!("{note}");
                    lines_since_header = None;
                }
                if let Some(note) = render_times_settings_note(&name, t, previous.get(&name)) {
                    println!("{note}");
                    lines_since_header = None;
                }
                // The counters run since niri started, so the first ones are only a baseline.
                let Some(prev) = previous.insert(name.clone(), t.clone()) else {
                    continue;
                };
                if let Some(note) = render_times_budget_note(&name, t, &prev) {
                    println!("{note}");
                }
                let label = render_times_label(&name, t);
                if is_render_idle(t, &prev) {
                    if idle.insert(name) {
                        println!("{label:name_width$} idle");
                    }
                    continue;
                }
                idle.remove(&name);
                let (line, misses) = format_render_times(&label, name_width, t, &prev);

                if lines_since_header.is_none_or(|lines| lines >= RENDER_TIMES_HEADER_EVERY) {
                    println!("{}", render_times_header(name_width));
                    lines_since_header = Some(0);
                }
                println!("{line}");
                lines_since_header = lines_since_header.map(|lines| lines + 1);

                for miss in &misses {
                    println!("{miss}");
                }
                if !misses.is_empty() {
                    // Show the header again, so that the columns stay identifiable.
                    lines_since_header = None;
                }
            }
        }

        std::thread::sleep(std::time::Duration::from_secs(1));
        let mut socket = Socket::connect().context("error connecting to the niri socket")?;
        let reply = socket
            .send(Request::RenderTimes)
            .context("error communicating with niri")?;
        let response =
            reply.map_err(|err_msg| anyhow!(err_msg).context("niri returned an error"))?;
        let Response::RenderTimes(next) = response else {
            bail!("unexpected response: expected RenderTimes, got {response:?}");
        };
        times = next;
    }
}

const RENDER_TIMES_LEGEND: &str = "\
Each line covers one second, times are in ms. An output with 5 frames or fewer is idle.
  just-in-time   frames which niri started as late as it safely could; it starts the others
                 at once, such as when a window draws later than that, or after idling
  ready -> shown from when the GPU finished a new frame of the focused window until the
                 VBlank which showed it
  latency saved  against starting each frame right after the VBlank before it
";

/// Leaves out the frames of earlier replies, so that each frame is in one line only.
///
/// By their time and not their number, which starts again at 1 when the output reconnects or niri
/// restarts.
fn retain_new_frames(
    times: &mut HashMap<String, OutputRenderTimes>,
    last_shown: &mut HashMap<String, u64>,
) {
    for (name, t) in times {
        if let Some(last) = last_shown.get(name) {
            t.recent_frames.retain(|frame| frame.shown_us > *last);
        }
        if let Some(frame) = t.recent_frames.last() {
            last_shown.insert(name.clone(), frame.shown_us);
        }
    }
}

/// Whether an output showed so few frames since `prev` that their times say little.
fn is_render_idle(t: &OutputRenderTimes, prev: &OutputRenderTimes) -> bool {
    const IDLE_FRAMES: u64 = 5;
    t.presented.saturating_sub(prev.presented) <= IDLE_FRAMES
        && t.missed == prev.missed
        && t.dropped == prev.dropped
        && t.held == prev.held
}

/// A line with the `max-render-time` settings in use, when they changed since `prev`.
fn render_times_settings_note(
    name: &str,
    t: &OutputRenderTimes,
    prev: Option<&OutputRenderTimes>,
) -> Option<String> {
    let settings = |t: &OutputRenderTimes| {
        if t.adaptive {
            let headroom = t.headroom_us as f64 / 1000.;
            format!("adaptive, headroom {headroom:.2} ms")
        } else if let Some(budget) = t.budget_us {
            let fixed = budget.saturating_sub(t.blank_us.unwrap_or(0));
            format!("{:.2} ms", fixed as f64 / 1000.)
        } else {
            String::from("off")
        }
    };
    let now = settings(t);
    if prev.is_some_and(|prev| settings(prev) == now) {
        return None;
    }
    Some(format!("* {name}: max-render-time {now}"))
}

/// A line explaining why the budget rose, when it did by a millisecond or more since `prev`.
fn render_times_budget_note(
    name: &str,
    t: &OutputRenderTimes,
    prev: &OutputRenderTimes,
) -> Option<String> {
    const MIN_RISE_US: u64 = 1000;
    let (budget, before) = (t.budget_us?, prev.budget_us?);
    if !t.adaptive || budget < before + MIN_RISE_US {
        return None;
    }
    let render = budget.saturating_sub(t.blank_us.unwrap_or(0) + t.miss_margin_us);
    let ms = |us: u64| us as f64 / 1000.;
    Some(format!(
        "* {name}: niri now starts {:.2} ms before the VBlank instead of {:.2}, \
         as a niri render took up to {:.2} ms (plus {:.2} ms margin)",
        ms(budget),
        ms(before),
        ms(render),
        ms(t.miss_margin_us),
    ))
}

fn render_times_label(name: &str, t: &OutputRenderTimes) -> String {
    if t.vrr_fixed {
        format!("{name} (VRR fixed)")
    } else if t.vrr {
        format!("{name} (VRR)")
    } else {
        name.to_owned()
    }
}

/// A line with the refresh rate and VRR state of an output, when they changed since `prev`.
fn render_times_note(
    name: &str,
    t: &OutputRenderTimes,
    prev: Option<&OutputRenderTimes>,
) -> Option<String> {
    let state = |t: &OutputRenderTimes| {
        (
            t.refresh_interval_us,
            t.vrr,
            t.vrr_fixed,
            t.vrr_slack_us,
            t.blank_us,
        )
    };
    if prev.is_some_and(|prev| state(prev) == state(t)) {
        return None;
    }
    let note = if t.vrr_fixed {
        String::from(
            "the driver fixed the refresh rate despite VRR, so late frames miss a whole refresh; \
             niri composites right after the VBlank until frames come at the full rate again",
        )
    } else if t.vrr {
        let slack = t.vrr_slack_us.unwrap_or(0) as f64 / 1000.;
        format!(
            "VRR, the display waits up to {slack:.2} ms for a late frame; \
             later ones cost a whole refresh"
        )
    } else {
        match t.blank_us {
            Some(blank) => format!(
                "no VRR, late frames miss a whole refresh; frames are due {:.2} ms before \
                 the VBlank, when its blank starts",
                blank as f64 / 1000.
            ),
            None => String::from("no VRR, late frames miss a whole refresh"),
        }
    };
    let hz = match t.refresh_interval_us {
        Some(us) if us > 0 => format!("{:.1} Hz, ", 1_000_000. / us as f64),
        _ => String::new(),
    };
    Some(format!("* {name}: {hz}{note}"))
}

/// The two-line column header for `format_render_times`.
fn render_times_header(name_width: usize) -> String {
    format!(
        "{:name_width$} {:>5} | {:^12} | {:^6} | {:^27} | {:^13} | {:^13} | {:^7} |\n\
         {:name_width$} {:>5} | {:>12} | {:>6} | {:>7} {:>7} {:>11} | {:>6} {:>6} | {:>13} | {:>7} | \
         notes",
        "",
        "",
        "started",
        "missed",
        "window frame ready -> shown",
        "niri render",
        "niri starts",
        "latency",
        "",
        "fps",
        "just-in-time",
        "vblank",
        "avg",
        "max",
        "max change",
        "avg",
        "max",
        "before vblank",
        "saved",
    )
}

/// A time in milliseconds, right-aligned in 6 characters (`>99` above that), or `-` without one.
fn fmt_render_ms(us: Option<u64>) -> String {
    match us {
        Some(us) if us >= 99_995 => format!("{:>6}", ">99"),
        Some(us) => format!("{:>6.2}", us as f64 / 1000.),
        None => format!("{:>6}", "-"),
    }
}

/// Formats one second of render times: the aligned line for `render_times_header`, and a line
/// for each VBlank missed since `prev`.
fn format_render_times(
    name: &str,
    name_width: usize,
    t: &OutputRenderTimes,
    prev: &OutputRenderTimes,
) -> (String, Vec<String>) {
    let ms = |us: u64| us as f64 / 1000.;
    let since = |now: u64, then: fn(&OutputRenderTimes) -> u64| now.saturating_sub(then(prev));
    let torn = since(t.torn, |p| p.torn);

    if t.budget_us.is_none() {
        let mut line = format!("{name:name_width$} max-render-time is 0, nothing measured");
        if torn > 0 {
            line.push_str(&format!(", {torn} torn"));
        }
        return (line, Vec::new());
    }

    // Stock niri composites right after the VBlank, a refresh before the frame is shown.
    // Late frames that delayed their VBlank or missed it save that much less.
    let new_lags = since(t.shown_lagged, |p| p.shown_lagged) as usize;
    let lags = &t.recent_shown_lag_us[t.recent_shown_lag_us.len().saturating_sub(new_lags)..];
    let saved = match (t.refresh_interval_us, lags.is_empty()) {
        (Some(refresh), false) => {
            let lag = lags.iter().sum::<u64>() / lags.len() as u64;
            format!("{:>6.2}", (refresh as f64 - lag as f64) / 1000.)
        }
        _ => format!("{:>6}", "-"),
    };
    let new_frames = since(t.frames, |p| p.frames);
    let new_missed = since(t.missed, |p| p.missed);
    let presented = since(t.presented, |p| p.presented);
    let unmeasured = since(t.unmeasured, |p| p.unmeasured);
    let dropped = since(t.dropped, |p| p.dropped);
    let held = since(t.held, |p| p.held);

    let window = &t.recent_us[t.recent_us.len().saturating_sub(new_frames as usize)..];
    let render_avg = (!window.is_empty()).then(|| window.iter().sum::<u64>() / window.len() as u64);
    let render_max = window.iter().max().copied();

    let new_aged = since(t.content_aged, |p| p.content_aged) as usize;
    let ages = &t.recent_content_age_us[t.recent_content_age_us.len().saturating_sub(new_aged)..];
    let age_avg = (!ages.is_empty()).then(|| ages.iter().sum::<u64>() / ages.len() as u64);
    let age_jump = ages.windows(2).map(|pair| pair[0].abs_diff(pair[1])).max();

    // Gaps of over 2.5 refreshes come from idling, not from the display.
    let new_gaps = since(t.vblank_gapped, |p| p.vblank_gapped) as usize;
    let is_shown = |gap: &u64| {
        t.refresh_interval_us
            .is_none_or(|refresh| *gap <= refresh * 5 / 2)
    };
    let window = &t.recent_vblank_gap_us[t.recent_vblank_gap_us.len().saturating_sub(new_gaps)..];
    // Without VRR, gaps are whole refreshes, and change whenever clients skip one.
    let gap_change = window
        .windows(2)
        .filter(|pair| pair.iter().all(is_shown))
        .map(|pair| pair[0].abs_diff(pair[1]))
        .max();

    let mut line = format!(
        "{name:name_width$} {presented:>5} | {delayed:>12} | {new_missed:>6} | \
         {age_avg:>7} {age_max:>7} {age_jump:>11} | {render_avg} {render_max} | \
         {budget:>13} | {saved:>7} |",
        delayed = presented.saturating_sub(unmeasured),
        age_avg = fmt_render_ms(age_avg),
        age_max = fmt_render_ms(ages.iter().max().copied()),
        age_jump = fmt_render_ms(age_jump),
        render_avg = fmt_render_ms(render_avg),
        render_max = fmt_render_ms(render_max),
        budget = fmt_render_ms(t.budget_us),
    );
    let mut notes = Vec::new();
    if let Some(change) = gap_change.filter(|change| t.vrr && !t.vrr_fixed && *change > 0) {
        notes.push(format!("refresh varied by {:.2}", ms(change)));
    }
    if torn > 0 {
        notes.push(format!("{torn} torn, shown at once"));
    }
    if dropped > 0 {
        notes.push(format!("{dropped} dropped, done too late"));
    }
    if held > 0 {
        notes.push(format!("{held} held for the next refresh"));
    }
    if t.adaptive && t.miss_margin_us > t.headroom_us {
        let extra = ms(t.miss_margin_us - t.headroom_us);
        notes.push(format!("starts {extra:.2} earlier after misses"));
    }
    if !notes.is_empty() {
        line.push(' ');
        line.push_str(&notes.join(", "));
    }

    let misses = t
        .misses
        .iter()
        .filter(|miss| miss.number > prev.missed)
        .map(|miss| {
            let woke = match miss.wake_late_us {
                Some(us) => format!("timer {:.2} late", ms(us)),
                None => String::from("no timer"),
            };
            let kind = if miss.direct_scanout {
                "direct scanout"
            } else {
                "composited"
            };
            let repeated = if miss.repeated {
                ", refresh repeated"
            } else {
                ""
            };
            format!(
                "! {name} miss #{} in {} frames: shown {:.2} late, niri render {:.2}, {woke}, {kind}{repeated}",
                miss.number,
                t.frames,
                ms(miss.late_by_us),
                ms(miss.render_us),
            )
        })
        .collect();

    (line, misses)
}

fn print_output(output: Output) -> anyhow::Result<()> {
    let Output {
        name,
        make,
        model,
        serial,
        physical_size,
        modes,
        current_mode,
        is_custom_mode,
        vrr_supported,
        vrr_enabled,
        logical,
        max_bpc,
    } = output;

    let serial = serial.as_deref().unwrap_or("Unknown");
    println!(r#"Output "{make} {model} {serial}" ({name})"#);

    let print_qualifier = |is_preferred: bool, is_current: bool, is_custom_mode: bool| {
        let mut qualifier = Vec::new();
        if is_current {
            qualifier.push("current");
            if is_custom_mode {
                qualifier.push("custom");
            };
        };

        if is_preferred {
            qualifier.push("preferred");
        };

        if qualifier.is_empty() {
            String::new()
        } else {
            format!(" ({})", qualifier.join(", "))
        }
    };

    if let Some(current) = current_mode {
        let mode = *modes
            .get(current)
            .context("invalid response: current mode does not exist")?;
        let Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
        } = mode;
        let refresh = refresh_rate as f64 / 1000.;

        // This is technically the current mode, but the println below already specifies that.
        let qualifier = print_qualifier(is_preferred, false, is_custom_mode);
        println!("  Current mode: {width}x{height} @ {refresh:.3} Hz{qualifier}");
    } else {
        println!("  Disabled");
    }

    if vrr_supported {
        let enabled = if vrr_enabled { "enabled" } else { "disabled" };
        println!("  Variable refresh rate: supported, {enabled}");
    } else {
        println!("  Variable refresh rate: not supported");
    }

    if let Some((width, height)) = physical_size {
        println!("  Physical size: {width}x{height} mm");
    } else {
        println!("  Physical size: unknown");
    }

    if let Some(logical) = logical {
        let LogicalOutput {
            x,
            y,
            width,
            height,
            scale,
            transform,
        } = logical;
        println!("  Logical position: {x}, {y}");
        println!("  Logical size: {width}x{height}");
        println!("  Scale: {scale}");

        let transform = match transform {
            Transform::Normal => "normal",
            Transform::_90 => "90° counter-clockwise",
            Transform::_180 => "180°",
            Transform::_270 => "270° counter-clockwise",
            Transform::Flipped => "flipped horizontally",
            Transform::Flipped90 => "90° counter-clockwise, flipped horizontally",
            Transform::Flipped180 => "flipped vertically",
            Transform::Flipped270 => "270° counter-clockwise, flipped horizontally",
        };
        println!("  Transform: {transform}");
    }

    if let Some(max_bpc) = max_bpc {
        println!("  Max bits per channel: {max_bpc}");
    }

    println!("  Available modes:");
    for (idx, mode) in modes.into_iter().enumerate() {
        let Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
        } = mode;
        let refresh = refresh_rate as f64 / 1000.;

        let is_current = Some(idx) == current_mode;
        let qualifier = print_qualifier(is_preferred, is_current, is_custom_mode);

        println!("    {width}x{height}@{refresh:.3}{qualifier}");
    }
    Ok(())
}

fn print_window(window: &Window) {
    let focused = if window.is_focused { " (focused)" } else { "" };
    let urgent = if window.is_urgent { " (urgent)" } else { "" };
    println!("Window ID {}:{focused}{urgent}", window.id);

    if let Some(title) = &window.title {
        println!("  Title: \"{title}\"");
    } else {
        println!("  Title: (unset)");
    }

    if let Some(app_id) = &window.app_id {
        println!("  App ID: \"{app_id}\"");
    } else {
        println!("  App ID: (unset)");
    }

    println!(
        "  Is floating: {}",
        if window.is_floating { "yes" } else { "no" }
    );

    if let Some(pid) = window.pid {
        println!("  PID: {pid}");
    } else {
        println!("  PID: (unknown)");
    }

    if let Some(workspace_id) = window.workspace_id {
        println!("  Workspace ID: {workspace_id}");
    } else {
        println!("  Workspace ID: (none)");
    }

    let WindowLayout {
        pos_in_scrolling_layout,
        tile_size,
        window_size,
        tile_pos_in_workspace_view,
        window_offset_in_tile,
    } = window.layout;

    println!("  Layout:");
    println!(
        "    Tile size: {} x {}",
        fmt_rounded(tile_size.0),
        fmt_rounded(tile_size.1)
    );

    if let Some(pos) = pos_in_scrolling_layout {
        println!("    Scrolling position: column {}, tile {}", pos.0, pos.1);
    }

    if let Some(pos) = tile_pos_in_workspace_view {
        println!(
            "    Workspace-view position: {}, {}",
            fmt_rounded(pos.0),
            fmt_rounded(pos.1)
        );
    }

    println!("    Window size: {} x {}", window_size.0, window_size.1);
    println!(
        "    Window offset in tile: {} x {}",
        fmt_rounded(window_offset_in_tile.0),
        fmt_rounded(window_offset_in_tile.1)
    );
}

fn print_cast(cast: &Cast) {
    let active = if cast.is_active { "" } else { " (inactive)" };
    println!("Cast stream ID {}:{active}", cast.stream_id);
    println!("  Session ID: {}", cast.session_id);

    let kind = match cast.kind {
        CastKind::PipeWire => "PipeWire",
        CastKind::WlrScreencopy => "wlr-screencopy",
        CastKind::ExtImageCopyCapture => "ext-image-copy-capture",
        CastKind::ExtImageCopyCaptureCursor => "ext-image-copy-capture (cursor)",
    };
    println!("  Kind: {kind}");

    match &cast.target {
        CastTarget::Nothing {} => {
            println!("  Target: nothing (cleared)");
        }
        CastTarget::Output { name } => {
            println!("  Target: output \"{name}\"");
        }
        CastTarget::Window { id } => {
            println!("  Target: window {id}");
        }
    }

    if cast.is_dynamic_target {
        println!("  Dynamic cast target");
    }

    if let Some(pid) = cast.pid {
        println!("  PID: {pid}");
    }

    if let Some(node_id) = cast.pw_node_id {
        println!("  PipeWire node ID: {node_id}");
    }
}

fn fmt_rounded(x: f64) -> String {
    let r = x.round();
    if (r - x).abs() <= 0.005 {
        format!("{r}")
    } else {
        format!("{x:.2}")
    }
}

fn ensure_absolute_path(path: &mut String) -> anyhow::Result<()> {
    let p = Path::new(path);
    if p.is_relative() {
        let mut cwd = env::current_dir().context("error getting current working directory")?;
        cwd.push(p);
        match cwd.into_os_string().into_string() {
            Ok(absolute) => *path = absolute,
            Err(cwd) => bail!("couldn't convert absolute path to string: {cwd:?}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;

    use super::*;

    fn render_times(frames: u64, missed: u64) -> OutputRenderTimes {
        OutputRenderTimes {
            adaptive: true,
            refresh_interval_us: Some(5556),
            vrr: false,
            vrr_slack_us: None,
            blank_us: None,
            vrr_fixed: false,
            budget_us: Some(970),
            miss_margin_us: 810,
            headroom_us: 700,
            frames,
            missed,
            presented: frames,
            unmeasured: 0,
            not_presented: 0,
            dropped: 0,
            held: 0,
            tearing: false,
            torn: 0,
            misses: Vec::new(),
            content_aged: frames,
            recent_content_age_us: Vec::new(),
            vblank_gapped: frames,
            recent_vblank_gap_us: Vec::new(),
            shown_lagged: frames,
            recent_shown_lag_us: Vec::new(),
            recent_us: Vec::new(),
            recent_frames: Vec::new(),
            content_commits: 0,
            focused_window: None,
            recent_presses: Vec::new(),
            monotonic_us: 0,
            unix_us: 0,
        }
    }

    #[test]
    fn test_retain_new_frames() {
        let mut last_shown = HashMap::new();
        // Frames as (number, shown_us), and the numbers that are left of them.
        let mut retain = |name: &str, frames: &[(u64, u64)]| -> Vec<u64> {
            let mut t = render_times(0, 0);
            t.recent_frames = frames
                .iter()
                .map(|&(number, shown_us)| niri_ipc::ShownFrame {
                    number,
                    window_id: None,
                    ready_us: None,
                    started_us: shown_us,
                    queued_us: shown_us,
                    shown_us,
                    delayed: false,
                    direct_scanout: false,
                    torn: false,
                })
                .collect();
            let mut times = HashMap::from([(name.to_owned(), t)]);
            retain_new_frames(&mut times, &mut last_shown);
            times[name].recent_frames.iter().map(|f| f.number).collect()
        };

        assert_eq!(retain("DP-1", &[(1, 100), (2, 200)]), [1, 2]);
        assert_eq!(retain("DP-1", &[(1, 100), (2, 200), (3, 300)]), [3]);
        // Nothing new, then a frame after idling.
        assert_eq!(retain("DP-1", &[(2, 200), (3, 300)]), [0; 0]);
        assert_eq!(retain("DP-1", &[(4, 9000)]), [4]);
        // Other outputs count on their own.
        assert_eq!(retain("DP-2", &[(1, 150)]), [1]);
        // After a restart of niri, the numbers start again, also when they pass the last one.
        assert_eq!(retain("DP-1", &[(1, 9100), (2, 9200)]), [1, 2]);
        assert_eq!(retain("DP-1", &[(1, 9100), (2, 9200), (3, 9300)]), [3]);
        assert_eq!(
            retain("DP-1", &[(1, 9400), (2, 9500), (3, 9600), (4, 9700)]),
            [1, 2, 3, 4]
        );
    }

    #[test]
    fn test_format_render_times() {
        let prev = render_times(1000, 2);
        let mut t = render_times(1003, 3);
        t.recent_us = vec![40, 50, 160];
        t.recent_content_age_us = vec![2630, 4740, 3930];
        // The last gap is from idling, so it is left out.
        t.recent_vblank_gap_us = vec![5560, 11_120, 250_000];
        // The last frame missed its VBlank, so it saved a refresh less.
        t.recent_shown_lag_us = vec![1000, 1000, 6560];
        t.misses = vec![niri_ipc::RenderMiss {
            number: 3,
            late_by_us: 5560,
            repeated: false,
            render_us: 140,
            wake_late_us: Some(0),
            direct_scanout: true,
        }];
        let (line, misses) = format_render_times("HDMI-A-2", 8, &t, &prev);

        // Idle: nothing rendered, no new content, and a frame without the delay.
        let mut idle = render_times(1004, 3);
        idle.frames = 1003;
        idle.content_aged = 1003;
        idle.unmeasured = 1;
        let (idle_line, _) = format_render_times("HDMI-A-2", 8, &idle, &t);

        assert_snapshot!(
            format!("{}\n{line}\n{}\n{idle_line}", render_times_header(8), misses.join("\n")),
            @"
                       |   started    | missed | window frame ready -> shown |  niri render  |  niri starts  | latency |
                   fps | just-in-time | vblank |     avg     max  max change |    avg    max | before vblank |   saved | notes
        HDMI-A-2     3 |            3 |      1 |    3.77    4.74        2.11 |   0.08   0.16 |          0.97 |    2.70 | starts 0.11 earlier after misses
        ! HDMI-A-2 miss #3 in 1003 frames: shown 5.56 late, niri render 0.14, timer 0.00 late, direct scanout
        HDMI-A-2     1 |            0 |      0 |       -       -           - |      -      - |          0.97 |       - | starts 0.11 earlier after misses
        "
        );
    }

    #[test]
    fn test_format_render_times_vrr() {
        let prev = render_times(1000, 1);
        let mut t = render_times(1003, 3);
        t.vrr = true;
        t.vrr_slack_us = Some(15_270);
        t.recent_vblank_gap_us = vec![5560, 6760, 5900];
        t.recent_us = vec![40, 50, 160];
        t.recent_content_age_us = vec![2630, 4740, 3930];
        t.misses = vec![
            niri_ipc::RenderMiss {
                number: 2,
                late_by_us: 310,
                repeated: false,
                render_us: 140,
                wake_late_us: Some(0),
                direct_scanout: true,
            },
            niri_ipc::RenderMiss {
                number: 3,
                late_by_us: 20_830,
                repeated: true,
                render_us: 140,
                wake_late_us: Some(0),
                direct_scanout: false,
            },
        ];
        let label = render_times_label("HDMI-A-2", &t);
        let (line, misses) = format_render_times(&label, label.len(), &t, &prev);

        assert_snapshot!(
            format!("{line}\n{}", misses.join("\n")),
            @"
        HDMI-A-2 (VRR)     3 |            3 |      2 |    3.77    4.74        2.11 |   0.08   0.16 |          0.97 |       - | refresh varied by 1.20, starts 0.11 earlier after misses
        ! HDMI-A-2 (VRR) miss #2 in 1003 frames: shown 0.31 late, niri render 0.14, timer 0.00 late, direct scanout
        ! HDMI-A-2 (VRR) miss #3 in 1003 frames: shown 20.83 late, niri render 0.14, timer 0.00 late, composited, refresh repeated
        "
        );
    }

    #[test]
    fn test_render_times_budget_note() {
        let mut prev = render_times(1000, 0);
        prev.blank_us = Some(620);
        prev.budget_us = Some(9120);
        prev.miss_margin_us = 800;
        let mut t = prev.clone();
        t.budget_us = Some(11_090);

        assert_eq!(render_times_budget_note("eDP-1", &prev, &t), None);
        assert_snapshot!(
            render_times_budget_note("eDP-1", &t, &prev).unwrap(),
            @"* eDP-1: niri now starts 11.09 ms before the VBlank instead of 9.12, as a niri render took up to 9.67 ms (plus 0.80 ms margin)"
        );
    }

    #[test]
    fn test_render_times_settings_note() {
        let adaptive = render_times(1000, 0);
        let mut headroom = adaptive.clone();
        headroom.headroom_us = 200;
        let mut fixed = adaptive.clone();
        fixed.adaptive = false;
        fixed.blank_us = Some(620);
        fixed.budget_us = Some(3620);
        let mut off = fixed.clone();
        off.budget_us = None;

        assert_snapshot!(
            [
                render_times_settings_note("eDP-1", &adaptive, None),
                render_times_settings_note("eDP-1", &adaptive, Some(&adaptive)),
                render_times_settings_note("eDP-1", &headroom, Some(&adaptive)),
                render_times_settings_note("eDP-1", &fixed, Some(&headroom)),
                render_times_settings_note("eDP-1", &off, Some(&fixed)),
            ]
            .map(|note| note.unwrap_or_else(|| String::from("-")))
            .join("\n"),
            @"
        * eDP-1: max-render-time adaptive, headroom 0.70 ms
        -
        * eDP-1: max-render-time adaptive, headroom 0.20 ms
        * eDP-1: max-render-time 3.00 ms
        * eDP-1: max-render-time off
        "
        );
    }

    #[test]
    fn test_is_render_idle() {
        let prev = render_times(1000, 2);
        assert!(is_render_idle(&render_times(1005, 2), &prev));
        assert!(!is_render_idle(&render_times(1006, 2), &prev));
        assert!(!is_render_idle(&render_times(1001, 3), &prev));
    }

    #[test]
    fn test_render_times_note() {
        let mut t = render_times(1000, 0);
        t.vrr = true;
        t.vrr_slack_us = Some(4170);
        let mut fixed = t.clone();
        fixed.vrr_fixed = true;

        assert_snapshot!(
            [
                render_times_note("HDMI-A-2", &t, None),
                render_times_note("HDMI-A-2", &t, Some(&t)),
                render_times_note("HDMI-A-2", &fixed, Some(&t)),
            ]
            .map(|note| note.unwrap_or_else(|| String::from("-")))
            .join("\n"),
            @"
        * HDMI-A-2: 180.0 Hz, VRR, the display waits up to 4.17 ms for a late frame; later ones cost a whole refresh
        -
        * HDMI-A-2: 180.0 Hz, the driver fixed the refresh rate despite VRR, so late frames miss a whole refresh; niri composites right after the VBlank until frames come at the full rate again
        "
        );
    }

    #[test]
    fn test_fmt_rounded() {
        assert_snapshot!(fmt_rounded(1.9), @"1.90");
        assert_snapshot!(fmt_rounded(1.994), @"1.99");
        assert_snapshot!(fmt_rounded(1.996), @"2");
        assert_snapshot!(fmt_rounded(2.0), @"2");
        assert_snapshot!(fmt_rounded(2.004), @"2");
        assert_snapshot!(fmt_rounded(2.006), @"2.01");
        assert_snapshot!(fmt_rounded(2.1), @"2.10");
    }
}
