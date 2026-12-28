// SPDX-License-Identifier: Apache-2.0
//! Review of deusex-web issue 3597: what the host's window does when its state changes meanwhile.
//! Expected values: what the program asked for last; SDL_video.h ("This function should only be
//! called on the main thread" of SDL_SyncWindow, SDL_MinimizeWindow, SDL_SetWindowBordered ...).
use super::*;
use std::sync::{Mutex, atomic::AtomicUsize, atomic::Ordering::SeqCst};

fn ends_within(seconds: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        eprintln!("still not back after {seconds} s");
        std::process::abort();
    });
}

/// The user minimizes the window and SDL hasn't looked for events since; the program changes its
/// frame (as many do when they lose the focus).
#[test]
#[ignore = "needs an X server"]
fn x11r_frame_of_one_just_minimized() {
    in_own_process("review::x11r_frame_of_one_just_minimized", "x11", |host| {
        let (mut window, _) = window(host);
        ends_within(5);
        // (From another client of the X server, as the window manager's button.)
        let id = unsafe {
            sdl::properties::SDL_GetNumberProperty(
                sdl::video::SDL_GetWindowProperties(sdl_window()),
                sdl::video::SDL_PROP_WINDOW_X11_WINDOW_NUMBER,
                0,
            )
        };
        let out = std::process::Command::new(Wm::exe())
            .arg(id.to_string())
            .status()
            .unwrap();
        assert!(out.success());
        std::thread::sleep(std::time::Duration::from_millis(200));
        window.set_frame(false, false);
        eprintln!("back");
        let told = heard(host, &window);
        assert_eq!(
            told.last(),
            Some(&(WindowState::Minimized, StateChange::Users))
        );
        unsafe { sdl::video::SDL_RestoreWindow(sdl_window()) };
        heard(host, &window);
        window.vulkan().client_size();
        assert!(flag(Flags::BORDERLESS));
    });
}

static ELSEWHERE: AtomicUsize = AtomicUsize::new(0);
static MAIN: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);

unsafe extern "C" fn seen(_: *mut std::ffi::c_void, _: *mut sdl::events::SDL_Event) -> bool {
    if Some(std::thread::current().id()) != *MAIN.lock().unwrap() {
        ELSEWHERE.fetch_add(1, SeqCst);
    }
    true
}

/// A program's second thread minimizes and restores its window: SDL's events are taken from the
/// window system on SDL's thread only, which may be at it.
#[test]
#[ignore = "needs an X server"]
fn x11r_state_from_another_thread() {
    in_own_process("review::x11r_state_from_another_thread", "x11", |host| {
        let (window, _) = window(host);
        *MAIN.lock().unwrap() = Some(std::thread::current().id());
        assert!(unsafe { sdl::events::SDL_AddEventWatch(Some(seen), std::ptr::null_mut()) });
        let vulkan = window.vulkan();
        let other = std::thread::spawn(move || {
            for _ in 0..5 {
                vulkan.set_state(WindowState::Minimized);
                vulkan.set_state(WindowState::Normal);
            }
        });
        while !other.is_finished() {
            host.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        other.join().unwrap();
        heard(host, &window);
        assert_eq!(
            ELSEWHERE.load(SeqCst),
            0,
            "events taken on the other thread"
        );
        assert_eq!(window.vulkan().state(), Some(WindowState::Normal));
    });
}

/// The window has the size it had when it begins to cover the display on its way back.
#[test]
#[ignore = "needs an X server"]
fn x11r_covers_on_its_way_back() {
    in_own_process("review::x11r_covers_on_its_way_back", "x11", |host| {
        let (mut window, d) = window(host);
        let vulkan = window.vulkan();
        vulkan.set_state(WindowState::Minimized);
        heard(host, &window);
        window.set_frame(false, false);
        window.resize(d.width, d.height);
        vulkan.set_state(WindowState::Normal);
        heard(host, &window);
        vulkan.client_size();
        // (SDL asks the window manager, whose answer takes a while.)
        heard(host, &window);
        assert_eq!(vulkan.client_size(), Some((d.width, d.height)));
        assert!(flag(Flags::FULLSCREEN));
    });
}

/// Another thread maximizes the window, and gives it the size it takes that to have until SDL's
/// thread has seen to it: that size isn't one that takes the state away.
#[test]
#[ignore = "needs an X server"]
fn x11r_maximized_from_another_thread() {
    in_own_process(
        "review::x11r_maximized_from_another_thread",
        "x11",
        |host| {
            let (mut window, d) = window(host);
            let vulkan = window.vulkan();
            std::thread::scope(|s| {
                s.spawn(|| {
                    vulkan.set_state(WindowState::Maximized);
                    vulkan.maximized_as(d.width - 8, d.height - 32);
                    window.resize(d.width - 8, d.height - 32);
                });
            });
            heard(host, &window);
            assert_eq!(vulkan.state(), Some(WindowState::Maximized));
            assert_eq!(vulkan.client_size(), Some((d.width, d.height - BAR)));
        },
    );
}
