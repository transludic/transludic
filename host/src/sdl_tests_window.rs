// SPDX-License-Identifier: Apache-2.0
//! Which picture the native window has, SDL's renderer or Vulkan (sdl_window.rs), and what the
//! program hears of the user's changes to it. Each test in a process of its own: whether the
//! program uses Vulkan, and SDL's thread, are the process's. On SDL's dummy display, which has no
//! native window for Vulkan, except the ignored one, which needs an X server (`DISPLAY`).
use super::{Host, MainThread, NativeWindow, NoNative, Surface, Window, use_vulkan};
use crate::{Message, SingleThreader};
use sdl3_sys as sdl;
use std::time::Duration;

const CHILD: &str = "HOST_WINDOW_CHILD";
const LONG: Duration = Duration::from_secs(60);
const RED: [u8; 4] = [200, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 200, 255];

fn in_own_process(name: &str, driver: &str, test: fn(&Host)) {
    in_own_process_with(name, driver, "software", test);
}

/// `render`: SDL's render driver.
fn in_own_process_with(name: &str, driver: &str, render: &str, test: fn(&Host)) {
    if std::env::var_os(CHILD).is_some() {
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
        .env("SDL_RENDER_DRIVER", render)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// A 2 x 1 frame of these pixels, drawn and shown.
fn draw(window: &mut Window, surface: &mut Surface, left: [u8; 4], right: [u8; 4]) {
    surface.set_pixels(&[left, right].concat(), 8);
    window.render(surface);
}

/// The leftmost pixel in the native window.
fn shown(host: &Host) -> Option<[u8; 4]> {
    let pixels = host.window_pixels()?.2;
    pixels.first_chunk().copied()
}

/// What SDL would say of the user's change to the only window.
fn event(typ: sdl::events::SDL_EventType) {
    let mut e = sdl::events::SDL_Event::default();
    e.window.r#type = typ;
    assert!(unsafe { sdl::events::SDL_PushEvent(&mut e) });
}

/// The messages about the window's size and state that wait.
fn heard(host: &Host) -> Vec<&'static str> {
    let mut all = vec![];
    // (`poll` says None for an event that is nothing to the program, too: until SDL has no more.)
    loop {
        let m = host.poll();
        if m.is_none() && !unsafe { sdl::events::SDL_HasEvents(0, u32::MAX) } {
            break;
        }
        all.push(match m {
            Some(Message::Resized) => "resized",
            Some(Message::Minimized) => "minimized",
            Some(Message::Restored { maximized: true }) => "maximized",
            Some(Message::Restored { maximized: false }) => "restored",
            _ => continue,
        });
    }
    all
}

fn change_everything() {
    use sdl::events::SDL_EventType as T;
    for t in [
        T::WINDOW_RESIZED,
        T::WINDOW_MINIMIZED,
        T::WINDOW_RESTORED,
        T::WINDOW_MAXIMIZED,
    ] {
        event(t);
    }
}

#[test]
fn without_vulkan_as_ever() {
    in_own_process("without_vulkan_as_ever", "dummy", |host| {
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        // One colour is a picture like any other here.
        draw(&mut window, &mut surface, RED, RED);
        assert_eq!(shown(host), Some(RED));
        change_everything();
        assert_eq!(heard(host), [""; 0], "nobody told such a program before");
        assert!(!window.take_hidden());
    });
}

#[test]
fn changes_by_the_user() {
    in_own_process("changes_by_the_user", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 320, 200);
        heard(host);
        use sdl::events::SDL_EventType as T;
        // SDL says one change with several events, some of them halfway: the program hears one.
        for (said, hears) in [
            (&[T::WINDOW_RESIZED][..], "resized"),
            (
                &[T::WINDOW_RESIZED, T::WINDOW_PIXEL_SIZE_CHANGED],
                "resized",
            ),
            (&[T::WINDOW_MINIMIZED], "minimized"),
            (&[T::WINDOW_RESTORED], "restored"),
            (&[T::WINDOW_RESIZED, T::WINDOW_MAXIMIZED], "maximized"),
            (&[T::WINDOW_MAXIMIZED, T::WINDOW_RESIZED], "maximized"),
            (&[T::WINDOW_RESTORED, T::WINDOW_MAXIMIZED], "maximized"),
        ] {
            said.iter().for_each(|&t| event(t));
            assert_eq!(heard(host), [hears], "{said:?}");
        }
        assert_eq!(window.client_size(), Some((320, 200)));
        window.resize(400, 300);
        assert_eq!(window.client_size(), Some((400, 300)));
    });
}

#[test]
fn a_renderer_when_something_is_drawn() {
    in_own_process("a_renderer_when_something_is_drawn", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, RED);
        assert_eq!(shown(host), None, "an erased background is no picture");
        draw(&mut window, &mut surface, RED, BLUE);
        assert_eq!(shown(host), Some(RED));
        draw(&mut window, &mut surface, BLUE, BLUE);
        assert_eq!(shown(host), Some(BLUE), "from then on everything is shown");

        // Vulkan takes the window over: the renderer goes, though this display has nothing for it.
        let vulkan = window.vulkan();
        assert_eq!(vulkan.acquire(LONG), Err(NoNative::Driver));
        assert!(!vulkan.in_use());
        assert_eq!(shown(host), None);
        // And 2D has it back, with a surface made for the renderer before.
        draw(&mut window, &mut surface, RED, BLUE);
        assert_eq!(shown(host), Some(RED));
    });
}

#[test]
fn drawn_on_another_thread() {
    in_own_process("drawn_on_another_thread", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        std::thread::scope(|s| {
            s.spawn(|| draw(&mut window, &mut surface, RED, BLUE));
        });
        assert_eq!(shown(host), None, "a renderer is made on SDL's thread only");
        heard(host);
        assert_eq!(shown(host), Some(RED), "the frame that asked for it");
    });
}

#[test]
fn taken_over_from_another_thread() {
    in_own_process("taken_over_from_another_thread", "dummy", |host| {
        use_vulkan();
        let mut window = host.create_window("window", 2, 1);
        let mut surface = window.create_surface(2, 1);
        draw(&mut window, &mut surface, RED, BLUE);
        let vulkan = window.vulkan();

        // SDL's thread is waiting for that one: not for ever, and the picture stays.
        let other = vulkan.clone();
        let got = std::thread::spawn(move || other.acquire(Duration::from_millis(50)));
        assert_eq!(got.join().unwrap(), Err(NoNative::Busy));
        heard(host);
        assert_eq!(shown(host), Some(RED));

        // It looks for events meanwhile.
        let got = std::thread::spawn(move || vulkan.acquire(LONG));
        while !got.is_finished() {
            heard(host);
            std::thread::yield_now();
        }
        assert_eq!(got.join().unwrap(), Err(NoNative::Driver));
        assert_eq!(shown(host), None);
    });
}

/// sdl_tests_present.c: a swapchain on this window, presented from; and what the X server shows.
struct Presenter {
    present: PresentFn,
    pixel: PixelFn,
}

type PresentFn = unsafe extern "C" fn(*mut std::ffi::c_void, u64, u32) -> i32;
type PixelFn = unsafe extern "C" fn(*mut std::ffi::c_void, u64) -> u32;

impl Presenter {
    fn new() -> Presenter {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sdl_tests_present.c");
        let lib = std::env::temp_dir().join(format!("sdl_present_{}.so", std::process::id()));
        let cc = std::process::Command::new("cc")
            .args(["-shared", "-fPIC", "-O1", "-Wall", "-Werror", "-o"])
            .args([&lib, &src])
            .args(["-lvulkan", "-lX11"])
            .status();
        assert!(cc.unwrap().success());
        let name = std::ffi::CString::new(lib.to_str().unwrap()).unwrap();
        unsafe {
            let object = sdl::loadso::SDL_LoadObject(name.as_ptr());
            let of = |name: &std::ffi::CStr| {
                sdl::loadso::SDL_LoadFunction(object, name.as_ptr()).expect("sdl_tests_present.c")
            };
            let (present, pixel) = (of(c"present"), of(c"pixel"));
            std::fs::remove_file(&lib).unwrap();
            Presenter {
                present: std::mem::transmute::<unsafe extern "C" fn(), PresentFn>(present),
                pixel: std::mem::transmute::<unsafe extern "C" fn(), PixelFn>(pixel),
            }
        }
    }

    /// Vulkan draws `rgb` in the window from another thread while SDL's looks for events.
    fn present(&self, host: &Host, native: NativeWindow, rgb: u32) {
        let NativeWindow::Xlib { display, window } = native else {
            panic!("{native:?}")
        };
        let f = self.present;
        let t = std::thread::spawn(move || unsafe { f(display as _, window, rgb) });
        while !t.is_finished() {
            heard(host);
            std::thread::yield_now();
        }
        assert_eq!(t.join().unwrap(), 0, "the VkResult or line that failed");
        self.shows(native, rgb);
    }

    /// The X server's window shows `rgb`, by now or soon.
    fn shows(&self, native: NativeWindow, rgb: u32) {
        let NativeWindow::Xlib { display, window } = native else {
            panic!("{native:?}")
        };
        let mut last = 0;
        for _ in 0..500 {
            last = unsafe { (self.pixel)(display as _, window) };
            if last == rgb {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("shows {last:06x}, not {rgb:06x}");
    }
}

/// With an X server and a Vulkan driver: the window goes from 2D to Vulkan and back, twice, and
/// each time shows what was drawn last. Once per render driver: they treat the window differently.
fn x11(host: &Host) {
    use_vulkan();
    let vk = Presenter::new();
    let mut window = host.create_window("window", 320, 240);
    let mut surface = window.create_surface(2, 1);
    let vulkan = window.vulkan();
    // What the X server has of a frame that SDL's renderer drew. (The one for OpenGL may show it
    // in a way that leaves nothing to read.)
    let readable = std::env::var("SDL_RENDER_DRIVER").as_deref() != Ok("opengl");
    let drawn = |window: &Window, colour| {
        if readable {
            vk.shows(window.native_now().unwrap(), colour);
        }
    };
    for _ in 0..2 {
        draw(&mut window, &mut surface, RED, BLUE);
        drawn(&window, 0x00c8_0000);

        // SDL may have put another X window in the place of the one before, for its renderer: the
        // handles are those of the window as it is without one.
        let native = vulkan.acquire(LONG).unwrap();
        assert_eq!(window.native_now(), Some(native));
        assert!(vulkan.in_use());
        assert!(!window.take_hidden());
        vk.present(host, native, 0x00c0_40ff);
        // Kept out, and said once.
        draw(&mut window, &mut surface, RED, BLUE);
        assert!(window.take_hidden());
        assert!(!window.take_hidden());
        std::thread::sleep(Duration::from_millis(100));
        vk.shows(native, 0x00c0_40ff);

        // A second surface on the window while the first is there.
        assert_eq!(vulkan.acquire(LONG), Ok(native));
        vulkan.release();
        assert!(vulkan.in_use());
        vulkan.release();
        assert!(!vulkan.in_use());
        draw(&mut window, &mut surface, BLUE, RED);
        drawn(&window, 0x0000_00c8);
    }

    // The program's size is the window's from the call on, though X11 takes its time.
    for size in [(400, 300), (320, 240), (500, 200)] {
        window.resize(size.0, size.1);
        assert_eq!(window.client_size(), Some(size));
    }
}

#[test]
#[ignore = "needs an X server"]
fn x11_software() {
    in_own_process_with("x11_software", "x11", "software", x11);
}

#[test]
#[ignore = "needs an X server"]
fn x11_opengl() {
    in_own_process_with("x11_opengl", "x11", "opengl", x11);
}

#[test]
#[ignore = "needs an X server"]
fn x11_vulkan() {
    in_own_process_with("x11_vulkan", "x11", "vulkan", x11);
}
