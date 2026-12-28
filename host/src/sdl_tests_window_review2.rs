// SPDX-License-Identifier: Apache-2.0
//! Second review: SDL's software renderer, and a picture from before vulkan-1 was loaded.
use super::*;

/// As x11_focus_when_the_renderer_comes, with SDL's software renderer: that shows its picture
/// through another render driver, OpenGL's first (SDL_video.c SDL_CreateWindowTexture), unless
/// SDL_FRAMEBUFFER_ACCELERATION says no.
#[test]
#[ignore = "needs an X server"]
fn x11_focus_with_the_software_renderer() {
    in_own_process(
        "second::x11_focus_with_the_software_renderer",
        "x11",
        |host| {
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
            let before = window.native_now();
            let mut surface = window.create_surface(2, 1);
            draw(&mut window, &mut surface, RED, BLUE);
            assert_eq!(focus(host), [""; 0], "the focus never changed hands");
            assert_eq!(window.native_now(), before, "the native window");
        },
    );
}

/// A picture uploaded before vulkan-1 was loaded, presented again after a surface came and went,
/// isn't there any more (deusex-web issue 3607): that is said, once.
#[test]
fn a_picture_from_before_vulkan_is_logged() {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    struct Warnings;
    impl log::Log for Warnings {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            SAID.lock().unwrap().push(r.args().to_string());
        }
        fn flush(&self) {}
    }
    in_own_process(
        "second::a_picture_from_before_vulkan_is_logged",
        "dummy",
        |host| {
            log::set_logger(&Warnings).unwrap();
            log::set_max_level(log::LevelFilter::Warn);
            let mut window = host.create_window("window", 2, 1);
            let mut surface = window.create_surface(2, 1);
            draw(&mut window, &mut surface, RED, BLUE);
            assert_eq!(shown(host), Some([RED, BLUE].concat()));
            use_vulkan();
            assert_eq!(
                window.vulkan().acquire(Duration::ZERO),
                Err(NoNative::Driver)
            );
            assert_eq!(host.window_pixels().map(|p| p.2.len()), None);
            SAID.lock().unwrap().clear();
            for _ in 0..2 {
                window.render(&mut surface);
            }
            let said = std::mem::take(&mut *SAID.lock().unwrap());
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("2D picture isn't shown"), "{said:?}");
            // What is drawn from now on is shown again.
            draw(&mut window, &mut surface, BLUE, RED);
            assert_eq!(shown(host), Some([BLUE, RED].concat()));
        },
    );
}

/// The same picture after each of several surfaces: its pixels outlive every renderer.
#[test]
fn shown_again_after_every_surface() {
    in_own_process("second::shown_again_after_every_surface", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, BLUE);
        for n in 0..3 {
            assert_eq!(
                window.vulkan().acquire(Duration::ZERO),
                Err(NoNative::Driver)
            );
            assert_eq!(shown(host), None);
            // Another picture brings the renderer, so that this one's pixels go to a new texture.
            let mut other = window.create_surface(2, 1);
            draw(&mut window, &mut other, BLUE, RED);
            window.render(&mut surface);
            assert_eq!(shown(host), Some([RED, BLUE].concat()), "surface {n}");
        }
    });
}

/// A picture uploaded before vulkan-1 was loaded, presented again after a surface came and went.
#[test]
#[ignore = "issue 3607: the picture is gone, and that is logged"]
fn a_picture_from_before_vulkan() {
    in_own_process("second::a_picture_from_before_vulkan", "dummy", |host| {
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, BLUE);
        assert_eq!(shown(host), Some([RED, BLUE].concat()));
        use_vulkan();
        let vulkan = window.vulkan();
        assert_eq!(vulkan.acquire(Duration::ZERO), Err(NoNative::Driver));
        assert_eq!(host.window_pixels().map(|p| p.2.len()), None);
        window.render(&mut surface);
        assert_eq!(shown(host), Some([RED, BLUE].concat()));
    });
}

/// The hint that keeps SDL's software renderer from OpenGL is for X11, which has a framebuffer of
/// its own. SDL's Wayland has none (3.4.14: no CreateWindowFramebuffer in SDL_waylandvideo.c), so
/// with the hint its software renderer can't be made at all. ("dummy" stands for any other driver.)
#[test]
fn framebuffer_hint_only_on_x11() {
    in_own_process("second::framebuffer_hint_only_on_x11", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, BLUE);
        assert_eq!(shown(host), Some([RED, BLUE].concat()));
        let hint =
            unsafe { sdl::hints::SDL_GetHint(sdl::hints::SDL_HINT_FRAMEBUFFER_ACCELERATION) };
        assert!(hint.is_null(), "set for a driver that isn't x11");
    });
}

/// A frame of one colour after only Vulkan drew isn't shown (render_later): that is said, once.
#[test]
fn a_skipped_single_colour_is_logged() {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    struct Lines;
    impl log::Log for Lines {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            SAID.lock().unwrap().push(r.args().to_string());
        }
        fn flush(&self) {}
    }
    in_own_process(
        "second::a_skipped_single_colour_is_logged",
        "dummy",
        |host| {
            log::set_logger(&Lines).unwrap();
            log::set_max_level(log::LevelFilter::Info);
            use_vulkan();
            let mut window = host.create_window("window", 2, 1);
            let mut surface = window.create_surface(2, 1);
            assert_eq!(
                window.vulkan().acquire(Duration::ZERO),
                Err(NoNative::Driver)
            );
            SAID.lock().unwrap().clear();
            for _ in 0..2 {
                draw(&mut window, &mut surface, RED, RED);
            }
            assert_eq!(host.window_pixels().map(|p| p.2.len()), None, "skipped");
            let said = std::mem::take(&mut *SAID.lock().unwrap());
            assert_eq!(said.len(), 1, "{said:?}");
        },
    );
}
