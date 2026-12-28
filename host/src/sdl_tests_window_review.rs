// SPDX-License-Identifier: Apache-2.0
//! Review of the window under Vulkan (deusex-web plans/VULKAN.md 4.1, 4.4): waiting for SDL while
//! another thread wants the window, sizes that follow each other, a display with two pixels to a unit.
use super::super::Host;
use super::{MainThread, NoNative, UNITS, Window, use_vulkan};
use crate::SingleThreader;
use sdl3_sys as sdl;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const CHILD: &str = "HOST_WINDOW_REVIEW_CHILD";

/// As SDL_cocoawindow.m Cocoa_SyncWindow: SDL_PumpEvents until the window is as asked. (X11's and
/// Wayland's read the display's events only.)
static LIKE_COCOA: AtomicBool = AtomicBool::new(false);

#[unsafe(no_mangle)]
unsafe extern "C" fn SDL_SyncWindow(window: *mut sdl::video::SDL_Window) -> bool {
    if LIKE_COCOA.load(Relaxed) {
        unsafe { sdl::events::SDL_PumpEvents() };
        return true;
    }
    unsafe {
        let real = libc::dlsym(libc::RTLD_NEXT, c"SDL_SyncWindow".as_ptr());
        assert!(!real.is_null());
        let real: unsafe extern "C" fn(*mut sdl::video::SDL_Window) -> bool =
            std::mem::transmute(real);
        real(window)
    }
}

fn in_own_process(name: &str, driver: &str, test: fn(&Host)) {
    if std::env::var_os(CHILD).is_some() {
        return test(&Host {
            main_thread: SingleThreader::new(MainThread::new(false)),
            headless: false,
        });
    }
    let module = module_path!().split_once("::").map_or("", |(_, path)| path);
    let mut child = std::process::Command::new("timeout")
        .arg("60")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{name}")])
        .args(["--include-ignored", "--nocapture"])
        .env(CHILD, "1")
        .env("SDL_VIDEO_DRIVER", driver)
        .env("SDL_AUDIO_DRIVER", "dummy")
        .env("SDL_RENDER_DRIVER", "software")
        .spawn()
        .unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "{status} (124: it hung)");
}

fn drain(host: &Host) {
    loop {
        if host.poll().is_none() && !unsafe { sdl::events::SDL_HasEvents(0, u32::MAX) } {
            return;
        }
    }
}

/// SDL's thread asks for the window's size (the user sized it) while another thread makes a
/// Vulkan surface on a window with a 2D picture.
#[test]
fn size_asked_while_a_surface_is_made() {
    in_own_process("size_asked_while_a_surface_is_made", "dummy", |host| {
        use_vulkan();
        LIKE_COCOA.store(true, Relaxed);
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        surface.set_pixels(&[200, 0, 0, 255, 0, 0, 200, 255], 8);
        window.render(&mut surface);
        assert!(host.window_pixels().is_some());
        let vulkan = window.vulkan();
        let t = std::thread::spawn(move || vulkan.acquire(Duration::from_secs(5)));
        // It has asked SDL's thread to take the renderer down, and waits.
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        eprintln!("asking for the size");
        assert_eq!(window.client_size(), Some((2, 1)));
        eprintln!("got the size after {:?}", start.elapsed());
        while !t.is_finished() {
            drain(host);
            std::thread::yield_now();
        }
        assert_eq!(t.join().unwrap(), Err(NoNative::Driver));
    });
}

/// The same with a 2D frame another thread drew: SDL's thread is to make the renderer for it.
#[test]
fn size_asked_while_a_frame_waits() {
    in_own_process("size_asked_while_a_frame_waits", "dummy", |host| {
        use_vulkan();
        LIKE_COCOA.store(true, Relaxed);
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        std::thread::scope(|s| {
            s.spawn(|| {
                surface.set_pixels(&[200, 0, 0, 255, 0, 0, 200, 255], 8);
                window.render(&mut surface);
            });
        });
        eprintln!("asking for the size");
        assert_eq!(window.client_size(), Some((2, 1)));
        eprintln!("got the size");
    });
}

fn sizes_in_a_row(host: &Host, sizes: &[(u32, u32)]) {
    use_vulkan();
    let mut window: Window = host.create_window("window", 320, 240);
    window.client_size();
    drain(host);
    for &(w, h) in sizes {
        window.resize(w, h);
    }
    let last = *sizes.last().unwrap();
    assert_eq!(window.client_size(), Some(last), "the last size asked for");
    drain(host);
    assert_eq!(window.client_size(), Some(last));
}

/// The program sizes its window twice before SDL has heard of the first from the X server.
#[test]
#[ignore = "needs an X server"]
fn x11_back_to_the_old_size() {
    in_own_process("x11_back_to_the_old_size", "x11", |host| {
        sizes_in_a_row(host, &[(400, 300), (320, 240)]);
    });
}

/// A Retina display: two pixels to each of SDL's units, and a program that counts pixels.
#[test]
fn odd_sizes_at_two_pixels_a_unit() {
    in_own_process("odd_sizes_at_two_pixels_a_unit", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 320, 240);
        UNITS.store(2f32.to_bits(), Relaxed);
        for size in [(640, 480), (641, 480), (401, 301)] {
            window.resize(size.0, size.1);
            assert_eq!(window.client_size(), Some(size), "the program's own size");
        }
    });
}

#[test]
fn a_size_at_five_quarters_of_a_pixel_a_unit() {
    in_own_process(
        "a_size_at_five_quarters_of_a_pixel_a_unit",
        "dummy",
        |host| {
            use_vulkan();
            let mut window = host.create_window("window", 320, 240);
            UNITS.store(1.25f32.to_bits(), Relaxed);
            let wrong: Vec<_> = (640..=650)
                .filter(|&w| {
                    window.resize(w, 480);
                    window.client_size() != Some((w, 480))
                })
                .collect();
            assert_eq!(wrong, [0; 0], "widths that come back as others");
        },
    );
}

/// One colour drawn after the last surface is gone: the window has no other picture now.
#[test]
fn one_colour_after_the_surface() {
    in_own_process("one_colour_after_the_surface", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        surface.set_pixels(&[200, 0, 0, 255, 0, 0, 200, 255], 8);
        window.render(&mut surface);
        assert!(host.window_pixels().is_some());
        let _ = window.vulkan().acquire(Duration::from_secs(1));
        assert!(!window.vulkan().in_use());
        surface.set_pixels(&[0, 0, 0, 255, 0, 0, 0, 255], 8);
        window.render(&mut surface);
        let black = host.window_pixels().map(|p| p.2);
        assert_eq!(black, Some(vec![0, 0, 0, 255, 0, 0, 0, 255]));
    });
}

/// A program that doesn't use Vulkan has the window it always had (these pass; they are here
/// because nothing else notices a change).
#[test]
fn the_window_without_vulkan() {
    in_own_process("the_window_without_vulkan", "dummy", |host| {
        use sdl::video::SDL_WindowFlags;
        let window = host.create_window("window", 320, 240);
        let v = super::lock(&window.0.view);
        let flags = unsafe { sdl::video::SDL_GetWindowFlags(v.window) };
        assert_eq!(flags & SDL_WindowFlags::RESIZABLE, SDL_WindowFlags(0));
        assert_ne!(
            flags & SDL_WindowFlags::HIGH_PIXEL_DENSITY,
            SDL_WindowFlags(0)
        );
        let mut mode = sdl::surface::SDL_ScaleMode::LINEAR;
        assert!(unsafe { sdl::render::SDL_GetDefaultTextureScaleMode(v.renderer, &mut mode) });
        assert_eq!(mode, sdl::surface::SDL_ScaleMode::NEAREST);
        assert!(v.native.is_none());
        assert_eq!([0., 100.7, 639.9].map(super::mouse), [0, 100, 639]);
    });
}

/// The picture a new gamma ramp shows again goes with its renderer (passes too).
#[test]
fn no_picture_of_a_renderer_that_is_gone() {
    in_own_process("no_picture_of_a_renderer_that_is_gone", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        surface.set_pixels(&[200, 0, 0, 255, 0, 0, 200, 255], 8);
        window.render(&mut surface);
        assert!(super::lock(&super::SHOWN).is_some());
        let _ = window.vulkan().acquire(Duration::from_secs(1));
        assert!(super::lock(&super::SHOWN).is_none());
    });
}

const RED: [u8; 4] = [200, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 200, 255];

fn draw(window: &mut Window, surface: &mut super::Surface, left: [u8; 4], right: [u8; 4]) {
    surface.set_pixels(&[left, right].concat(), 8);
    window.render(surface);
}

fn shown(host: &Host) -> Option<Vec<u8>> {
    host.window_pixels().map(|p| p.2)
}

/// Another thread draws a picture and clears it to one colour before SDL's thread looks: the last
/// frame stays.
#[test]
fn cleared_while_the_picture_waits() {
    in_own_process("cleared_while_the_picture_waits", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        std::thread::scope(|s| {
            s.spawn(|| {
                draw(&mut window, &mut surface, RED, BLUE);
                draw(&mut window, &mut surface, BLUE, BLUE);
            });
        });
        drain(host);
        assert_eq!(shown(host), Some([BLUE, BLUE].concat()));
    });
}

/// Another thread draws, then SDL's own does before it looks for events: the newer frame stays.
#[test]
fn the_newer_frame_stays() {
    in_own_process("the_newer_frame_stays", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        std::thread::scope(|s| {
            s.spawn(|| draw(&mut window, &mut surface, RED, BLUE));
        });
        draw(&mut window, &mut surface, BLUE, RED);
        assert_eq!(shown(host), Some([BLUE, RED].concat()));
        drain(host);
        assert_eq!(shown(host), Some([BLUE, RED].concat()));
    });
}

/// Pixels given to a surface that is never rendered (an off-screen DirectDraw surface) aren't
/// shown, whichever thread gives them.
#[test]
fn uploaded_but_not_rendered() {
    in_own_process("uploaded_but_not_rendered", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        std::thread::scope(|s| {
            s.spawn(|| surface.set_pixels(&[RED, BLUE].concat(), 8));
        });
        drain(host);
        assert_eq!(shown(host), None);
    });
}

/// A picture given to its surface before Vulkan took the window over is shown when it is rendered
/// again after the last surface.
#[test]
fn rendered_again_after_the_surface() {
    in_own_process("rendered_again_after_the_surface", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, BLUE);
        let _ = window.vulkan().acquire(Duration::from_secs(1));
        window.render(&mut surface);
        assert_eq!(shown(host), Some([RED, BLUE].concat()));
    });
}

/// The window that the player is in gets its first 2D picture: he hasn't left the program, which
/// would hear so (WM_ACTIVATEAPP, WM_KILLFOCUS).
#[test]
#[ignore = "needs an X server"]
fn x11_focus_when_the_renderer_comes() {
    if std::env::var_os(CHILD).is_some() {
        // SAFETY: in its own process, before SDL starts.
        unsafe { std::env::set_var("SDL_RENDER_DRIVER", "opengl") };
    }
    in_own_process("x11_focus_when_the_renderer_comes", "x11", |host| {
        use_vulkan();
        let focus = |host: &Host| {
            let mut all = vec![];
            for _ in 0..50 {
                loop {
                    match host.poll() {
                        Some(crate::Message::Activate) => all.push("on"),
                        Some(crate::Message::Deactivate) => all.push("off"),
                        None if !unsafe { sdl::events::SDL_HasEvents(0, u32::MAX) } => break,
                        _ => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            all
        };
        let mut window = host.create_window("window", 320, 240);
        let first = focus(host);
        assert_eq!(first.last(), Some(&"on"), "the X server gave it the focus");
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, BLUE);
        assert_eq!(focus(host), [""; 0], "the focus never changed hands");
    });
}

#[path = "sdl_tests_window_review2.rs"]
mod second;
