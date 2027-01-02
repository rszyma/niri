use std::thread::sleep;
use std::time::Duration;

use niri_config::{Action, Config};
use smithay::backend::input::{InputEvent, InputTime, KeyState, Keycode};
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::ClientId;
use super::*;
use crate::tests::test_input_backend::{TestInputBackend, TestKeyboardKeyEvent};

const KEY_A: u32 = 38;

fn set_up(binds: &str) -> Fixture {
    let config = format!(
        "input {{ keyboard {{ repeat-delay 1; repeat-rate 200; }}; }}
         binds {{\n{binds}\n}}"
    );
    let mut f = Fixture::with_config(Config::parse_mem(&config).unwrap());
    f.add_output(1, (1920, 1080));
    f
}

fn open_window(f: &mut Fixture, seat_version: u32) -> (ClientId, WlSurface) {
    let id = f.add_client_with_seat_version(seat_version);
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.roundtrip(id);

    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    (id, surface)
}

fn key(f: &mut Fixture, state: KeyState) {
    f.niri_state()
        .process_input_event(InputEvent::<TestInputBackend>::Keyboard {
            event: TestKeyboardKeyEvent {
                time: InputTime::from_micros(0),
                code: Keycode::new(KEY_A),
                state,
                count: 1,
            },
        });
}

fn hold(f: &mut Fixture) {
    for _ in 0..10 {
        sleep(Duration::from_millis(2));
        f.state.server.dispatch();
    }
}

fn repeats(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> usize {
    f.double_roundtrip(id);
    let events = f.client(id).state.format_recent_keyboard_events(surface);
    events.matches("repeated").count()
}

#[test]
fn repeats_for_new_client() {
    let mut f = set_up("");
    let (id, surface) = open_window(&mut f, 10);

    key(&mut f, KeyState::Pressed);
    hold(&mut f);
    assert!(f.niri().key_repeat.is_repeating());
    assert!(repeats(&mut f, id, &surface) > 0);

    key(&mut f, KeyState::Released);
    assert!(!f.niri().key_repeat.is_repeating());
}

#[test]
fn stops_without_focus() {
    let mut f = set_up("");

    key(&mut f, KeyState::Pressed);
    hold(&mut f);
    assert!(!f.niri().key_repeat.is_repeating());
}

#[test]
fn stops_for_old_client() {
    let mut f = set_up("");
    let (id, surface) = open_window(&mut f, 9);

    key(&mut f, KeyState::Pressed);
    hold(&mut f);
    assert!(!f.niri().key_repeat.is_repeating());
    assert_eq!(repeats(&mut f, id, &surface), 0);
}

#[test]
fn stops_for_suppressed_key() {
    let mut f = set_up("A repeat=false { focus-column-left; }");
    let (id, surface) = open_window(&mut f, 10);

    key(&mut f, KeyState::Pressed);
    hold(&mut f);
    assert!(!f.niri().key_repeat.is_repeating());
    assert_eq!(repeats(&mut f, id, &surface), 0);
}

#[test]
fn resumes_when_new_client_gets_focus() {
    let mut f = set_up("");
    let (new_id, new_surface) = open_window(&mut f, 10);
    let (_, _) = open_window(&mut f, 9);
    let _ = repeats(&mut f, new_id, &new_surface);

    key(&mut f, KeyState::Pressed);
    hold(&mut f);
    assert!(!f.niri().key_repeat.is_repeating());

    f.niri_state()
        .do_action(Action::FocusColumnLeft, false, InputTime::from_micros(0));
    hold(&mut f);
    assert!(f.niri().key_repeat.is_repeating());
    assert!(repeats(&mut f, new_id, &new_surface) > 0);
}

#[test]
fn does_not_resume_after_release() {
    let mut f = set_up("");
    let _ = open_window(&mut f, 10);
    let _ = open_window(&mut f, 9);

    key(&mut f, KeyState::Pressed);
    hold(&mut f);
    key(&mut f, KeyState::Released);

    f.niri_state()
        .do_action(Action::FocusColumnLeft, false, InputTime::from_micros(0));
    hold(&mut f);
    assert!(!f.niri().key_repeat.is_repeating());
}
