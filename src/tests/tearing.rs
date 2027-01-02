use std::time::Duration;

use niri_config::debug::MaxRenderTime;
use niri_config::Config;
use smithay::backend::renderer::element::{
    Id, RenderElementPresentationState, RenderElementState, RenderElementStates,
};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_protocols::wp::tearing_control::v1::client::wp_tearing_control_v1::PresentationHint;
use smithay::wayland::seat::WaylandFocus as _;

use super::*;
use crate::frame_clock::FrameClock;
use crate::niri::{QueuedFrame, RedrawState};
use crate::utils::get_monotonic_time;

const ZERO_COPY: RenderElementPresentationState = RenderElementPresentationState::ZeroCopy;
const RENDERED: RenderElementPresentationState =
    RenderElementPresentationState::Rendering { reason: None };
const SKIPPED: RenderElementPresentationState = RenderElementPresentationState::Skipped;

fn parse(config: &str) -> Config {
    Config::parse_mem(config).unwrap()
}

/// Whether a window under `rule` may tear when its surface has the given state.
fn may_tear(
    rule: &str,
    hint: Option<PresentationHint>,
    fullscreen: bool,
    presentation_state: RenderElementPresentationState,
) -> bool {
    may_tear_when(rule, hint, fullscreen, presentation_state, false)
}

fn may_tear_when(
    rule: &str,
    hint: Option<PresentationHint>,
    fullscreen: bool,
    presentation_state: RenderElementPresentationState,
    late: bool,
) -> bool {
    may_tear_with(rule, hint, fullscreen, presentation_state, late, false)
}

fn may_tear_with(
    rule: &str,
    hint: Option<PresentationHint>,
    fullscreen: bool,
    presentation_state: RenderElementPresentationState,
    late: bool,
    animating: bool,
) -> bool {
    // The second rule only makes the protocol available, whatever the first one is.
    let config = format!(
        "window-rule {{ {rule}; }}\n\
         window-rule {{ match app-id=\"^other$\"; allow-tearing true; }}"
    );
    let mut f = Fixture::with_config(parse(&config));
    f.add_output(1, (1920, 1080));

    let id = f.add_client();
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    if fullscreen {
        window.set_fullscreen(None);
    }
    window.commit();
    f.roundtrip(id);

    if let Some(hint) = hint {
        let state = &f.client(id).state;
        let manager = state.tearing_control.as_ref().unwrap();
        let control = manager.get_tearing_control(&surface, &state.qh, ());
        control.set_presentation_hint(hint);
    }
    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(1920, 1080);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    f.niri_complete_animations();

    let output = f.niri_output(1);
    let niri = f.niri();
    let output_state = niri.output_state.get_mut(&output).unwrap();
    output_state.late_for = late.then(get_monotonic_time);
    output_state.unfinished_animations_remain = animating;
    let mapped = niri.layout.windows().next().unwrap().1;
    let states = RenderElementStates {
        states: [(
            Id::from_wayland_resource(&*mapped.window.wl_surface().unwrap()),
            RenderElementState {
                visible_area: 1920 * 1080,
                presentation_state,
                needs_capture: false,
            },
        )]
        .into_iter()
        .collect(),
    };
    niri.may_tear(&output, &states)
}

#[test]
fn rule_and_client_hint_decide_tearing() {
    let on = "allow-tearing true";
    let off = "allow-tearing false";
    let by_hint = "allow-tearing \"client-hint\"";
    let no_hint = None;
    let vsync = Some(PresentationHint::Vsync);
    let tearing = Some(PresentationHint::Async);

    for (rule, hint, expected) in [
        ("opacity 1.0", no_hint, false),
        ("opacity 1.0", tearing, false),
        (off, tearing, false),
        (on, no_hint, true),
        (on, vsync, true),
        (on, tearing, true),
        (by_hint, no_hint, false),
        (by_hint, vsync, false),
        (by_hint, tearing, true),
    ] {
        assert_eq!(
            may_tear(rule, hint, true, ZERO_COPY),
            expected,
            "{rule}, {hint:?}"
        );
    }
}

#[test]
fn only_visible_fullscreen_window_tears() {
    let rule = "allow-tearing true";
    for (state, expected) in [(ZERO_COPY, true), (RENDERED, true), (SKIPPED, false)] {
        assert_eq!(may_tear(rule, None, true, state), expected, "{state:?}");
        assert!(!may_tear(rule, None, false, state), "{state:?}");
    }
}

#[test]
fn composited_frames_do_not_tear_during_animations() {
    let rule = "allow-tearing true";
    assert!(may_tear_with(rule, None, true, ZERO_COPY, false, true));
    assert!(!may_tear_with(rule, None, true, RENDERED, false, true));
}

#[test]
fn adaptive_vsync_tears_only_for_late_frames() {
    let rule = "allow-tearing \"adaptive-vsync\"";
    let tearing = Some(PresentationHint::Async);
    assert!(!may_tear(rule, None, true, ZERO_COPY));
    assert!(!may_tear(rule, tearing, true, ZERO_COPY));
    assert!(may_tear_when(rule, None, true, ZERO_COPY, true));
    assert!(!may_tear_when(rule, None, true, RENDERED, true));
    assert!(!may_tear_when(
        "allow-tearing false",
        None,
        true,
        ZERO_COPY,
        true
    ));
}

#[test]
fn tearing_control_is_offered_once_a_rule_allows_tearing() {
    let mut f = Fixture::with_config(parse("window-rule { allow-tearing false; }"));
    let id = f.add_client();
    assert!(f.client(id).state.tearing_control.is_none());

    // A late frame tears whether the client asks for it or not.
    let config = parse("window-rule { allow-tearing \"adaptive-vsync\"; }");
    f.niri_state().reload_config(Ok(config));
    let id = f.add_client();
    assert!(f.client(id).state.tearing_control.is_none());

    let config = parse("window-rule { allow-tearing \"client-hint\"; }");
    f.niri_state().reload_config(Ok(config));
    let id = f.add_client();
    assert!(f.client(id).state.tearing_control.is_some());
}

#[test]
fn render_delay_stops_while_tearing() {
    let mut f = Fixture::with_config(parse("debug { max-render-time 1; }"));
    f.add_output(1, (1920, 1080));
    f.dispatch();
    let output = f.niri_output(1);
    let niri = f.niri();

    let refresh = Duration::from_millis(100);
    let state = niri.output_state.get_mut(&output).unwrap();
    state.frame_clock = FrameClock::new(Some(refresh), false);

    let mut show = |torn, late_for| {
        let state = niri.output_state.get_mut(&output).unwrap();
        state.redraw_state = RedrawState::Idle;
        state.render_start = None;
        if let Some(token) = state.render_delay_timer.take() {
            niri.event_loop.remove(token);
        }
        let vblank = state.frame_shown(get_monotonic_time(), torn, late_for);
        niri.schedule_after_vblank(&output, vblank, true, true);

        let state = &niri.output_state[&output];
        let delayed = state.render_delay_timer.is_some();
        let queued = matches!(state.redraw_state, RedrawState::Queued);
        (delayed, queued, state.render_start.is_some())
    };

    let held_back = (true, false, false);
    // At once, and not measured.
    let at_once = (false, true, false);
    assert_eq!(show(false, None), held_back);
    assert_eq!(show(true, None), at_once);
    assert_eq!(show(true, None), at_once);
    assert_eq!(show(false, None), held_back);
    // A late frame stands in for the one of its VBlank, so the next one is paced.
    assert_eq!(show(true, Some(get_monotonic_time())), held_back);
}

/// Redraws for a commit 30 ms before the blank, which is too late for a normal flip.
fn redraw_for_late_commit(after_redraw_without_damage: bool) -> RedrawState {
    let ms = Duration::from_millis;
    let mut f = Fixture::with_config(parse(
        "window-rule { allow-tearing \"adaptive-vsync\"; }\ndebug { max-render-time 1; }",
    ));
    f.add_output(1, (1920, 1080));
    let id = f.add_client();
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.set_fullscreen(None);
    window.commit();
    f.roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(1920, 1080);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    f.niri_complete_animations();

    let output = f.niri_output(1);
    let state = f.niri_state();
    state.backend.headless().async_flips = true;
    let niri = &mut state.niri;
    let now = get_monotonic_time();
    let token = niri
        .event_loop
        .insert_source(Timer::from_duration(ms(50)), |_, _, _| TimeoutAction::Drop)
        .unwrap();

    let output_state = niri.output_state.get_mut(&output).unwrap();
    if let Some(token) = output_state.render_delay_timer.take() {
        niri.event_loop.remove(token);
    }
    output_state.render_start = None;
    output_state.frame_clock = FrameClock::new(Some(ms(100)), false);
    output_state.frame_clock.presented(now - ms(50));
    output_state.render_times.set_blank(ms(20), ms(20));
    output_state.render_times.record_commit_redraw(now, ms(50));
    output_state.render_times.record_queued(QueuedFrame {
        window: None,
        commit: None,
        start: now - ms(51),
        queued: now - ms(51),
        delayed: false,
        direct_scanout: true,
        torn: false,
    });
    output_state.render_times.record_shown(Some(now - ms(50)));
    output_state.redraw_state = if after_redraw_without_damage {
        RedrawState::WaitingForEstimatedVBlankAndQueued(token)
    } else {
        RedrawState::Queued
    };

    niri.redraw_queued_outputs(&mut state.backend);
    let output_state = niri.output_state.get_mut(&output).unwrap();
    assert_eq!(
        output_state.render_delay_timer.is_some(),
        matches!(
            output_state.redraw_state,
            RedrawState::WaitingForVBlank { .. }
        )
    );
    std::mem::take(&mut output_state.redraw_state)
}

#[test]
fn late_frame_waits_for_the_blank() {
    for after_redraw_without_damage in [false, true] {
        let state = redraw_for_late_commit(after_redraw_without_damage);
        assert!(
            matches!(
                state,
                RedrawState::WaitingForVBlank {
                    redraw_needed: true
                }
            ),
            "after a redraw without damage: {after_redraw_without_damage}, {state:?}"
        );
    }
}

#[test]
fn render_times_tell_the_settings() {
    let mut f = Fixture::with_config(parse(
        r##"
        output "headless-1" { variable-refresh-rate on-demand=true; }
        debug { max-render-time "adaptive"; }
        window-rule { allow-tearing "adaptive-vsync"; variable-refresh-rate "fullscreen-only"; }
        "##,
    ));
    f.add_output(1, (1920, 1080));
    f.add_output(2, (1920, 1080));
    let settings =
        |f: &mut Fixture, output: &str| f.niri().ipc_render_times()[output].settings.clone();

    let without_window = settings(&mut f, "headless-1");
    assert_eq!(without_window.max_render_time, "adaptive");
    assert_eq!(without_window.variable_refresh_rate, "on-demand");
    assert_eq!(without_window.window_allow_tearing, None);
    assert_eq!(settings(&mut f, "headless-2").variable_refresh_rate, "off");

    let id = f.add_client();
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.ack_last_and_commit();
    f.double_roundtrip(id);

    let with_window = settings(&mut f, "headless-1");
    assert_eq!(
        with_window.window_allow_tearing.as_deref(),
        Some("adaptive-vsync")
    );
    assert_eq!(
        with_window.window_variable_refresh_rate.as_deref(),
        Some("fullscreen-only")
    );

    f.niri().config.borrow_mut().debug.max_render_time = MaxRenderTime::Ms(6.5);
    assert_eq!(settings(&mut f, "headless-1").max_render_time, "6.5");
}
