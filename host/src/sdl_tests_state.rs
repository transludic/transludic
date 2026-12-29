// SPDX-License-Identifier: Apache-2.0
//! The host window's frame and state as the program's window has them (sdl_window.rs `set_frame`,
//! `set_state`, `heard`; deusex-web issue 3597). With an X server and the small window manager of
//! sdl_tests_wm.c, since SDL's dummy display keeps no states. Expected values: the window
//! manager's (Extended Window Manager Hints 1.5) and what the program asked for.
use super::super::{Host, MainThread};
use super::{Display, StateChange, Window, WindowState, display, use_vulkan};
use crate::{Message, SingleThreader};
use sdl::video::SDL_WindowFlags as Flags;
use sdl3_sys as sdl;

const CHILD: &str = "HOST_STATE_CHILD";
/// The display less the window manager's bar.
const BAR: u32 = 24;

struct Wm(std::process::Child, std::path::PathBuf);

impl Drop for Wm {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

impl Wm {
    fn exe() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("sdl_wm_{}", std::process::id()))
    }

    fn new() -> Wm {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sdl_tests_wm.c");
        let exe = Self::exe();
        let cc = std::process::Command::new("cc")
            .args(["-O1", "-Wall", "-Wextra", "-Werror", "-o"])
            .args([&exe, &src])
            .arg("-lX11")
            .status();
        assert!(cc.unwrap().success());
        let mut wm = std::process::Command::new(&exe)
            .stdout(std::process::Stdio::piped())
            // (Else it would keep the test's output open when that is aborted.)
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        let out = wm.stdout.take().unwrap();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut ready).unwrap();
        assert_eq!(ready, "ready\n");
        Wm(wm, exe)
    }
}

fn in_own_process(name: &str, driver: &str, test: fn(&Host)) {
    if std::env::var_os(CHILD).is_some() {
        let _wm = (driver == "x11").then(Wm::new);
        return test(&Host {
            main_thread: SingleThreader::new(MainThread::new(false)),
            headless: false,
        });
    }
    let module = module_path!().split_once("::").map_or("", |(_, path)| path);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{name}")])
        .args(["--include-ignored", "--nocapture"])
        .env(CHILD, "1")
        .env("SDL_VIDEO_DRIVER", driver)
        .env("SDL_AUDIO_DRIVER", "dummy")
        .env("SDL_RENDER_DRIVER", "software")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// The states told until nothing more comes, and whose doing they are when they are dealt with.
fn heard(host: &Host, window: &Window) -> Vec<(WindowState, StateChange)> {
    let mut all = vec![];
    let mut quiet = 0;
    while quiet < 20 {
        let state = match host.poll() {
            Some(Message::Minimized) => WindowState::Minimized,
            Some(Message::Restored { maximized: true }) => WindowState::Maximized,
            Some(Message::Restored { maximized: false }) => WindowState::Normal,
            Some(_) => continue,
            None => {
                quiet += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
        };
        quiet = 0;
        all.push((state, window.vulkan().heard(state)));
    }
    all
}

fn flag(flag: Flags) -> bool {
    unsafe { sdl::video::SDL_GetWindowFlags(sdl_window()) & flag != 0 }
}

/// The only one.
fn sdl_window() -> *mut sdl::video::SDL_Window {
    unsafe {
        let mut n = 0;
        let all = sdl::video::SDL_GetWindows(&mut n);
        assert_eq!(n, 1);
        let window = *all;
        sdl::stdinc::SDL_free(all.cast());
        window
    }
}

fn place() -> (i32, i32) {
    let mut at = (-1, -1);
    unsafe { sdl::video::SDL_GetWindowPosition(sdl_window(), &mut at.0, &mut at.1) };
    at
}

fn window(host: &Host) -> (Window, Display) {
    use_vulkan();
    let mut window = host.create_window("window", 320, 240);
    window.set_frame(true, true);
    heard(host, &window);
    (window, display().unwrap())
}

#[test]
#[ignore = "needs an X server"]
fn x11_states() {
    in_own_process("x11_states", "x11", |host| {
        use {StateChange::*, WindowState::*};
        let (mut window, d) = window(host);
        let vulkan = window.vulkan();
        let last = |told: Vec<(WindowState, StateChange)>| told.last().copied();

        // The program's own changes reach the window, and aren't the user's when SDL tells of them.
        vulkan.set_state(Maximized);
        assert_eq!(vulkan.client_size(), Some((d.width, d.height - BAR)));
        assert_eq!(vulkan.state(), Some(Maximized));
        let told = heard(host, &window);
        assert_eq!(last(told.clone()), Some((Maximized, Programs)), "{told:?}");
        assert!(told.iter().all(|t| t.1 != Users), "{told:?}");
        vulkan.set_state(Minimized);
        let told = heard(host, &window);
        assert_eq!(told, [(Minimized, Programs)]);
        // From minimized, and from maximized before that, to neither.
        vulkan.set_state(Normal);
        window.resize(400, 300);
        let told = heard(host, &window);
        assert!(told.iter().all(|t| t.1 != Users), "{told:?}");
        assert_eq!(vulkan.state(), Some(Normal));
        assert_eq!(vulkan.client_size(), Some((400, 300)));

        // There and back before SDL is asked for events: nobody hears of the user.
        vulkan.set_state(Minimized);
        vulkan.set_state(Normal);
        let told = heard(host, &window);
        assert!(told.iter().all(|t| t.1 != Users), "{told:?}");
        assert_eq!(vulkan.state(), Some(Normal));

        // The user's (SDL's calls without ours are no different from the window manager's button).
        unsafe { sdl::video::SDL_MaximizeWindow(sdl_window()) };
        let told = heard(host, &window);
        assert_eq!(last(told.clone()), Some((Maximized, Users)), "{told:?}");
        // A size that the program insists on takes the state away.
        vulkan.set_state(Normal);
        window.resize(200, 100);
        assert_eq!(vulkan.client_size(), Some((200, 100)));
        // The user does again what the program did last.
        unsafe { sdl::video::SDL_MinimizeWindow(sdl_window()) };
        assert_eq!(last(heard(host, &window)), Some((Minimized, Users)));
        unsafe { sdl::video::SDL_RestoreWindow(sdl_window()) };
        assert_eq!(last(heard(host, &window)), Some((Normal, Users)));
    });
}

#[test]
#[ignore = "needs an X server"]
fn x11_covers_the_display() {
    in_own_process("x11_covers_the_display", "x11", |host| {
        use WindowState::*;
        let (mut window, d) = window(host);
        let vulkan = window.vulkan();
        // The usual order: the style, then the size.
        for _ in 0..2 {
            window.set_frame(false, false);
            assert!(flag(Flags::BORDERLESS) && !flag(Flags::FULLSCREEN));
            window.resize(d.width, d.height);
            assert_eq!(vulkan.client_size(), Some((d.width, d.height)));
            assert!(flag(Flags::FULLSCREEN));
            assert_eq!(place(), (0, 0));
            let told = heard(host, &window);
            assert!(told.iter().all(|t| t.1 != StateChange::Users), "{told:?}");
            // Its frame alone changes nothing about it.
            window.set_frame(false, true);
            assert!(window.frame().2);

            window.set_frame(true, true);
            window.resize(400, 300);
            assert_eq!(vulkan.client_size(), Some((400, 300)));
            assert!(!flag(Flags::BORDERLESS) && !flag(Flags::FULLSCREEN));
        }
        // Without a caption, but of another size.
        window.set_frame(false, false);
        window.resize(d.width, d.height);
        window.resize(500, 400);
        assert_eq!(vulkan.client_size(), Some((500, 400)));
        assert!(flag(Flags::BORDERLESS) && !flag(Flags::FULLSCREEN));
        // As large as the display, with a caption.
        window.set_frame(true, true);
        window.resize(d.width, d.height);
        assert!(!flag(Flags::FULLSCREEN));
        window.resize(500, 400);
        heard(host, &window);

        // Minimized while it covers the display, and back.
        window.set_frame(false, false);
        window.resize(d.width, d.height);
        heard(host, &window);
        vulkan.set_state(Minimized);
        heard(host, &window);
        assert_eq!(vulkan.state(), Some(Minimized));
        vulkan.set_state(Normal);
        heard(host, &window);
        assert_eq!(vulkan.state(), Some(Normal));
        assert_eq!(vulkan.client_size(), Some((d.width, d.height)));
        assert!(flag(Flags::FULLSCREEN));

        // The frame changes while the window is minimized: it has it when it is back.
        window.set_frame(true, true);
        window.resize(500, 400);
        vulkan.set_state(Minimized);
        heard(host, &window);
        window.set_frame(false, true);
        assert!(!flag(Flags::BORDERLESS));
        vulkan.set_state(Normal);
        heard(host, &window);
        assert_eq!(vulkan.client_size(), Some((500, 400)));
        assert!(flag(Flags::BORDERLESS));
    });
}

#[path = "sdl_tests_state_review.rs"]
mod review;
