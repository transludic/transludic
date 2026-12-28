//! `Host::wake` (ticket 3628): it ends SDL's thread's `wait`, and `poll` skips its event and
//! goes on to the input queued behind it. On SDL's event queue alone (headless), in a process of
//! its own: the queue is the process's.
use super::{Host, MainThread};
use crate::{Message, SingleThreader};
use sdl3_sys as sdl;
use std::time::Duration;

const CHILD: &str = "HOST_WAKE_CHILD";

fn push(typ: sdl::events::SDL_EventType) {
    // SAFETY: all zeroes is a valid SDL_Event, and SDL copies what is pushed.
    unsafe {
        let mut event: sdl::events::SDL_Event = std::mem::zeroed();
        event.r#type = typ.0;
        assert!(sdl::events::SDL_PushEvent(&mut event));
    }
}

fn drain() {
    // SAFETY: SDL is set up on this thread.
    unsafe {
        sdl::events::SDL_PumpEvents();
        sdl::events::SDL_FlushEvents(
            sdl::events::SDL_EventType::FIRST.0,
            sdl::events::SDL_EventType::LAST.0,
        );
    }
}

#[test]
fn a_wake_ends_wait_and_poll_skips_it() {
    if std::env::var_os(CHILD).is_some() {
        return in_the_child();
    }
    let name = concat!(module_path!(), "::a_wake_ends_wait_and_poll_skips_it");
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
    // not a limit: every wait below ends at once; this only ends a hung run.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        eprintln!("hung: wait never returned");
        std::process::exit(3);
    });
    let host = Host {
        main_thread: SingleThreader::new(MainThread::new(true)),
        headless: true,
    };
    drain();

    // poll: the wake in front of input isn't "nothing more".
    host.wake();
    host.wake();
    push(sdl::events::SDL_EventType::QUIT);
    assert!(matches!(host.poll(), Some(Message::Quit)));
    assert!(host.poll().is_none());

    // A wake alone is nothing to poll.
    host.wake();
    assert!(host.poll().is_none());

    // wait: a wake already queued ends it; the input behind it is the next wait's.
    host.wake();
    push(sdl::events::SDL_EventType::QUIT);
    assert!(host.wait().is_none());
    assert!(matches!(host.wait(), Some(Message::Quit)));

    // A wake from another thread ends a wait going on (or about to begin).
    std::thread::scope(|s| {
        s.spawn(|| {
            // (So that the wait has begun; a wake before it ends it too.)
            std::thread::sleep(Duration::from_millis(100));
            host.wake();
        });
        assert!(host.wait().is_none());
    });
}
