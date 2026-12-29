// SPDX-License-Identifier: Apache-2.0
//! When the native window shows a new gamma ramp (issue 3329): with the program's next frame, so a
//! fade with a ramp per frame presents once per frame, and by itself once the program presents
//! nothing for `RAMP_WAIT`. On SDL's dummy display and software renderer, whose window keeps the
//! pixels presented last, in a process of its own (the window's frame and SDL's thread are the
//! process's).
use super::{Host, MainThread, RAMP_WAIT};
use crate::{Lut, SingleThreader};
use sdl3_sys as sdl;
use std::time::{Duration, Instant};

const CHILD: &str = "HOST_GAMMA_WAIT_CHILD";

/// Every level halved.
fn half() -> Option<Lut> {
    Lut::new(&std::array::from_fn(|i| ((i % 256) as u16) << 7))
}

#[test]
fn a_new_ramp_waits_for_the_next_frame_but_not_for_long() {
    if std::env::var_os(CHILD).is_some() {
        return in_the_child();
    }
    let name = concat!(
        module_path!(),
        "::a_new_ramp_waits_for_the_next_frame_but_not_for_long"
    );
    let name = name.split_once("::").map_or(name, |(_, path)| path);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .env("SDL_VIDEO_DRIVER", "dummy")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .env("SDL_RENDER_DRIVER", "software")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

fn in_the_child() {
    let host = Host {
        main_thread: SingleThreader::new(MainThread::new(false)),
        headless: false,
    };
    let mut window = host.create_window("gamma", 1, 1);
    let mut surface = window.create_surface(1, 1);
    surface.set_pixels(&[200, 100, 50, 255], 4);
    let window_now = || host.window_pixels().expect("a window is shown").2;
    let (drawn, toned) = ([200, 100, 50, 255], [100, 50, 25, 255]);
    // (A machine under load may take longer than the wait between two lines: then nothing is
    // known about the first of them, and the round is made again.)
    let mut rounds = 0;
    loop {
        let start = Instant::now();
        window.render(&mut surface);
        assert_eq!(window_now(), drawn, "a frame without a ramp");
        host.set_gamma(half());
        let set = window_now();
        while host.poll().is_some() {}
        let polled = window_now();
        window.render(&mut surface);
        let next = window_now();
        host.set_gamma(None);
        let reset = window_now();
        if start.elapsed() < RAMP_WAIT {
            assert_eq!(set, drawn, "shown before the program's next frame");
            assert_eq!(polled, drawn, "shown while the next frame may still come");
            assert_eq!(next, toned, "the program's next frame");
            assert_eq!(reset, toned, "the ramp taken away: as long");
            break;
        }
        rounds += 1;
        assert!(rounds < 50, "never fast enough to tell");
        std::thread::sleep(RAMP_WAIT);
        host.set_gamma(None);
    }

    // No frame comes: shown when the program next looks for messages.
    std::thread::sleep(RAMP_WAIT);
    while host.poll().is_some() {}
    assert_eq!(window_now(), drawn, "no ramp, by poll");
    // The program still presents nothing: at once now.
    host.set_gamma(half());
    assert_eq!(window_now(), toned, "at once after a pause");
    host.set_gamma(None);
    assert_eq!(window_now(), drawn, "and again");

    // A program that waits for a message meanwhile: shown before one comes.
    window.render(&mut surface);
    host.set_gamma(half());
    let key = std::thread::spawn(|| {
        std::thread::sleep(RAMP_WAIT + Duration::from_millis(200));
        unsafe {
            let mut event: sdl::events::SDL_Event = std::mem::zeroed();
            event.r#type = sdl::events::SDL_EventType::QUIT.0;
            assert!(sdl::events::SDL_PushEvent(&mut event));
        }
    });
    while !matches!(host.wait(), Some(crate::Message::Quit)) {}
    assert_eq!(window_now(), toned, "by wait");
    key.join().unwrap();

    // Set by a thread that isn't SDL's: that one shows it.
    std::thread::scope(|s| {
        s.spawn(|| host.set_gamma(None));
    });
    assert_eq!(window_now(), toned, "another thread draws nothing");
    while host.poll().is_some() {}
    assert_eq!(window_now(), drawn, "SDL's thread does");
}
