//! `Host::wake` while SDL's event queue is full (ticket 3628): it still ends the wait going on or
//! the next one. SDL_PushEvent fails then (its documentation names the full queue as a common
//! reason), so the wake has to reach `wait` without a place in that queue. In a process of its
//! own: the queue is the process's.
use super::{Host, MainThread};
use crate::SingleThreader;
use sdl3_sys as sdl;
use std::time::Duration;

const CHILD: &str = "HOST_WAKE_FULL_CHILD";
/// More than SDL's queue holds (65535 events).
const MORE_THAN_FULL: u32 = 70_000;

/// Whether SDL took an event of type `typ`.
fn push(typ: sdl::events::SDL_EventType) -> bool {
    // SAFETY: all zeroes is a valid SDL_Event, and SDL copies what is pushed.
    unsafe {
        let mut event: sdl::events::SDL_Event = std::mem::zeroed();
        event.r#type = typ.0;
        sdl::events::SDL_PushEvent(&mut event)
    }
}

#[test]
fn a_wake_with_a_full_queue_ends_wait() {
    if std::env::var_os(CHILD).is_some() {
        return in_the_child();
    }
    let name = concat!(module_path!(), "::a_wake_with_a_full_queue_ends_wait");
    let name = name.split_once("::").map_or(name, |(_, path)| path);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .env("SDL_VIDEO_DRIVER", "dummy")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

fn in_the_child() {
    // not a limit: the wait ends as soon as the queue is read; this only ends a hung run.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(60));
        eprintln!("hung: the wake was lost, wait never returned");
        std::process::exit(3);
    });
    let host = Host {
        main_thread: SingleThreader::new(MainThread::new(true)),
        headless: true,
    };
    // Events that are no input for the program (wait goes on to the next one), until SDL takes
    // no more.
    let mut pushed = 0;
    while pushed < MORE_THAN_FULL && push(sdl::events::SDL_EventType::CLIPBOARD_UPDATE) {
        pushed += 1;
    }
    assert!(pushed < MORE_THAN_FULL, "SDL's queue never filled up");
    host.wake();
    assert!(host.wait().is_none());
}
