//! `Host::wake` (ticket 3628): it ends SDL's thread's `wait`, and `poll` skips its event and
//! goes on to the input queued behind it. On SDL's event queue alone (headless), in a process of
//! its own: the queue is the process's.
use super::{Host, LOSE_PUSH, MainThread, PUSHES};
use crate::{Message, SingleThreader};
use sdl3_sys as sdl;
use std::{sync::atomic::Ordering, time::Duration};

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

/// `body` in a process of its own, on a headless host with an empty queue.
fn in_own_process(name: &str, body: fn(&Host)) {
    if std::env::var_os(CHILD).is_some() {
        // not a limit: every wait ends at once or after one repeat; this only ends a hung run.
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
        return body(&host);
    }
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

#[test]
fn a_wake_whose_push_is_lost_still_ends_wait() {
    let name = concat!(
        module_path!(),
        "::a_wake_whose_push_is_lost_still_ends_wait"
    );
    in_own_process(name, |host| {
        std::thread::scope(|s| {
            s.spawn(|| {
                // (So that the wait has begun; a wake before it ends it too.)
                std::thread::sleep(Duration::from_millis(300));
                LOSE_PUSH.store(true, Ordering::SeqCst);
                host.wake();
            });
            assert!(host.wait().is_none());
        });
        // Seen: the repeats end. (The sleeps only give a timer that went on time to show.)
        std::thread::sleep(Duration::from_millis(200));
        let pushes = PUSHES.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(PUSHES.load(Ordering::SeqCst), pushes);
    });
}

#[test]
fn a_full_queue_loses_no_wake() {
    let name = concat!(module_path!(), "::a_full_queue_loses_no_wake");
    in_own_process(name, |host| {
        // More than SDL keeps: the later pushes, and the wake's own, are refused.
        for _ in 0..70_000 {
            // SAFETY: as in `push`.
            unsafe {
                let mut event: sdl::events::SDL_Event = std::mem::zeroed();
                event.r#type = sdl::events::SDL_EventType::USER.0;
                sdl::events::SDL_PushEvent(&mut event);
            }
        }
        std::thread::scope(|s| {
            s.spawn(|| host.wake());
        });
        assert!(host.wait().is_none());
    });
}

#[test]
fn a_wake_ends_wait_and_poll_skips_it() {
    let name = concat!(module_path!(), "::a_wake_ends_wait_and_poll_skips_it");
    in_own_process(name, wake_and_input);
}

fn wake_and_input(host: &Host) {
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
