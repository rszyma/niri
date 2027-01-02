use std::collections::BTreeMap;

use niri_config::{Action, Config, WorkspaceReference};
use proptest::prelude::*;
use smithay::backend::input::{InputEvent, InputTime};
use smithay::utils::Point;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::ClientId;
use super::*;
use crate::niri::{PointContents, RedrawState};
use crate::tests::test_input_backend::{TestInputBackend, TestPointerMotionEvent};

fn set_up() -> Fixture {
    let config = r##"
input { focus-follows-mouse; }
animations { off; }
workspace "1"
workspace "2"
"##;
    let mut f = Fixture::with_config(Config::parse_mem(config).unwrap());
    f.add_output(1, (1920, 1080));
    f
}

fn open_window(f: &mut Fixture) -> (ClientId, WlSurface) {
    let id = f.add_client();
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.roundtrip(id);

    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(900, 1000);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    (id, surface)
}

/// Pretends that a frame is on its way to the screen, so that motion does not redraw.
fn wait_for_vblank(f: &mut Fixture) {
    for state in f.niri().output_state.values_mut() {
        state.redraw_state = RedrawState::WaitingForVBlank {
            redraw_needed: false,
        };
    }
}

fn finish_frame(f: &mut Fixture) {
    for state in f.niri().output_state.values_mut() {
        state.redraw_state = RedrawState::Idle;
    }
}

fn frame_timer(f: &mut Fixture, redraw_needed: bool) {
    let output = f.niri_output(1);
    f.niri()
        .queue_delayed_redraw(&output, std::time::Duration::ZERO, redraw_needed);
}

fn motion(f: &mut Fixture, delta: (f64, f64)) {
    f.niri_state()
        .process_input_event(InputEvent::<TestInputBackend>::PointerMotion {
            event: TestPointerMotionEvent { delta },
        });
}

fn settle(f: &mut Fixture) {
    for _ in 0..3 {
        wait_for_vblank(f);
        motion(f, (0., 0.));
        f.state.server.dispatch();
    }
    wait_for_vblank(f);
}

fn will_skip(f: &mut Fixture) -> bool {
    f.niri().handled_plain_event && f.niri().refreshes_needed == 0
}

fn snapshot(f: &mut Fixture) -> (String, PointContents) {
    let niri = f.niri();
    let ipc = niri.ipc_server.as_ref().unwrap();
    let state = ipc.event_stream_state.borrow();
    let windows: BTreeMap<_, _> = state.windows.windows.iter().collect();
    let workspaces: BTreeMap<_, _> = state.workspaces.workspaces.iter().collect();
    let text = format!(
        "{:?} {windows:?} {workspaces:?} {:?} {:?}",
        niri.keyboard_focus,
        state.overview,
        niri.seat.get_pointer().unwrap().current_focus(),
    );
    (text, niri.pointer_contents.clone())
}

/// Runs one iteration and returns whether it skipped the refresh, which must change nothing.
fn iterate(f: &mut Fixture) -> bool {
    let skip = {
        let server = &mut f.state.server;
        server
            .event_loop
            .dispatch(std::time::Duration::ZERO, &mut server.state)
            .unwrap();
        let skip = will_skip(f);
        f.niri_state().refresh_and_flush_clients();
        skip
    };

    if skip {
        let refreshes_needed = f.niri().refreshes_needed;
        let before = snapshot(f);
        f.niri_state().refresh_and_flush_clients();
        let after = snapshot(f);
        assert_eq!(before.0, after.0);
        assert!(before.1 == after.1);
        f.niri().refreshes_needed = refreshes_needed;
    }
    wait_for_vblank(f);
    skip
}

#[test]
fn plain_motion_skips_refresh() {
    let mut f = set_up();
    let _ = open_window(&mut f);
    f.niri_state().move_cursor(Point::from((400., 400.)));
    settle(&mut f);

    motion(&mut f, (1., 1.));
    assert!(iterate(&mut f));
}

#[test]
fn frame_timer_and_redraw_skip_refresh() {
    let mut f = set_up();
    let _ = open_window(&mut f);
    f.niri_state().move_cursor(Point::from((400., 400.)));
    settle(&mut f);

    frame_timer(&mut f, true);
    assert!(iterate(&mut f));
    // The redraw must not have requested a refresh either.
    motion(&mut f, (1., 1.));
    assert!(iterate(&mut f));
}

#[test]
fn frame_timer_during_animation_refreshes() {
    let mut f = set_up();
    let _ = open_window(&mut f);
    settle(&mut f);

    let output = f.niri_output(1);
    let state = f.niri().output_state.get_mut(&output).unwrap();
    state.unfinished_animations_remain = true;
    frame_timer(&mut f, false);
    assert!(!iterate(&mut f));
}

#[test]
fn motion_to_other_window_refreshes() {
    let mut f = set_up();
    let _ = open_window(&mut f);
    let _ = open_window(&mut f);
    f.niri_state().move_cursor(Point::from((1400., 400.)));
    settle(&mut f);
    let first = f.niri().keyboard_focus.clone();

    motion(&mut f, (-1000., 0.));
    assert!(!iterate(&mut f));
    assert!(f.niri().keyboard_focus != first);
}

#[test]
fn client_request_with_motion_refreshes() {
    let mut f = set_up();
    let (id, surface) = open_window(&mut f);
    f.niri_state().move_cursor(Point::from((400., 400.)));
    settle(&mut f);

    f.client(id).window(&surface).set_title("changed");
    f.client(id).connection.flush().unwrap();
    motion(&mut f, (1., 1.));
    assert!(!iterate(&mut f));
    assert!(snapshot(&mut f).0.contains("changed"));
}

#[test]
fn idle_callback_with_motion_refreshes() {
    let mut f = set_up();
    let _ = open_window(&mut f);
    f.niri_state().move_cursor(Point::from((400., 400.)));
    settle(&mut f);

    f.niri().event_loop.insert_idle(|state| {
        let ws = WorkspaceReference::Name("2".into());
        state.do_action(Action::FocusWorkspace(ws, false), false, InputTime::now());
    });
    motion(&mut f, (1., 1.));
    assert!(!iterate(&mut f));
}

#[derive(Debug, Clone)]
enum Op {
    Motion(i32, i32),
    Workspace(bool),
    SetTitle(u8),
    Commit,
    ToggleFloating,
    ToggleOverview,
    FocusLeft,
    Open,
    Close,
    Redraw,
    FrameTimer(bool),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        12 => (-3..=3, -3..=3).prop_map(|(x, y)| Op::Motion(x, y)),
        3 => (-900..=900, -500..=500).prop_map(|(x, y)| Op::Motion(x, y)),
        1 => any::<bool>().prop_map(Op::Workspace),
        1 => any::<u8>().prop_map(Op::SetTitle),
        1 => Just(Op::Commit),
        1 => Just(Op::ToggleFloating),
        1 => Just(Op::ToggleOverview),
        1 => Just(Op::FocusLeft),
        1 => Just(Op::Open),
        1 => Just(Op::Close),
        3 => Just(Op::Redraw),
        3 => any::<bool>().prop_map(Op::FrameTimer),
    ]
}

fn action(f: &mut Fixture, action: Action) {
    f.niri()
        .event_loop
        .insert_idle(move |state| state.do_action(action, false, InputTime::now()));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn skipped_refresh_leaves_no_stale_state(
        ops in prop::collection::vec((op(), any::<bool>()), 1..60),
    ) {
        let mut f = set_up();
        let mut windows = vec![open_window(&mut f), open_window(&mut f)];
        f.niri_state().move_cursor(Point::from((400., 400.)));
        settle(&mut f);

        for (op, with_motion) in ops {
            match op {
                Op::Motion(x, y) => motion(&mut f, (f64::from(x), f64::from(y))),
                Op::Workspace(second) => {
                    let name = if second { "2" } else { "1" };
                    let ws = WorkspaceReference::Name(name.into());
                    action(&mut f, Action::FocusWorkspace(ws, false));
                }
                Op::SetTitle(n) => {
                    if let Some((id, surface)) = windows.first() {
                        let client = f.client(*id);
                        client.window(surface).set_title(&n.to_string());
                        client.connection.flush().unwrap();
                    }
                }
                Op::Commit => {
                    if let Some((id, surface)) = windows.last() {
                        let client = f.client(*id);
                        client.window(surface).commit();
                        client.connection.flush().unwrap();
                    }
                }
                Op::ToggleFloating => action(&mut f, Action::ToggleWindowFloating),
                Op::ToggleOverview => action(&mut f, Action::ToggleOverview),
                Op::FocusLeft => action(&mut f, Action::FocusColumnLeft),
                Op::Open => {
                    if windows.len() < 5 {
                        windows.push(open_window(&mut f));
                    }
                }
                Op::Close => {
                    if let Some((id, surface)) = windows.pop() {
                        let client = f.client(id);
                        client.window(&surface).attach_null();
                        client.window(&surface).commit();
                        client.connection.flush().unwrap();
                    }
                }
                Op::Redraw => {
                    finish_frame(&mut f);
                    f.niri().queue_redraw_all();
                }
                Op::FrameTimer(redraw_needed) => frame_timer(&mut f, redraw_needed),
            }
            if with_motion {
                motion(&mut f, (1., 0.));
            }
            iterate(&mut f);
        }
    }
}
