// SPDX-License-Identifier: Apache-2.0
// is_window_unicode restates Wine's test data (found by the provenance review, issue 628 follow-
// up); the rest is this project's.
// Wine 12.0-rc1 dlls/user32/tests/win.c:
//   Copyright 2002 Bill Medland
//   Copyright 2002 Alexandre Julliard
//   Copyright 2003 Dmitry Timoshkov
//! The window, cursor and mouse with degenerate host values: a window 0x0, 1x1, 0 on one side or
//! huge, as a video mode change passes through (Halo moved its window to 0x0 while changing its
//! resolution, and the next mouse event panicked: min > max in Mouse::at's clamp).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use crate::test_util::{context, in_own_process};
use crate::user32::HWND;

const SIZES: [(u32, u32); 8] = [
    (0, 0),
    (1, 1),
    (0, 480),
    (640, 0),
    (1, 480),
    (641, 479),
    (100_000, 100_000),
    (u32::MAX, u32::MAX),
];

/// Positions in, around and far outside any window.
const POSITIONS: [(i32, i32); 6] = [
    (0, 0),
    (-5, -5),
    (3, 3),
    (100_000, 100_000),
    (i32::MAX, i32::MIN),
    (i32::MIN, i32::MAX),
];

fn window(w: u32, h: u32) {
    crate::user32::state().create_host_window(HWND::from_raw(1), "edge", 0, 0, w, h);
}

/// The cursor's position in any window size is inside the window as host_window_size reports
/// it, which is never 0 on a side.
#[test]
fn mouse_at_in_degenerate_windows() {
    in_own_process(
        concat!(module_path!(), "::mouse_at_in_degenerate_windows"),
        || {
            for (w, h) in SIZES {
                window(w, h);
                let (sw, sh) = crate::user32::host_window_size().unwrap();
                assert!(sw >= 1 && sh >= 1, "{w}x{h}: host_window_size {sw}x{sh}");
                for (x, y) in POSITIONS {
                    let m = crate::user32::state().input.borrow().mouse.at(x, y);
                    let (mx, my) = ((sw as i32).max(1) as u32, (sh as i32).max(1) as u32);
                    assert!(
                        m.x < mx && m.y < my,
                        "{w}x{h} at ({x}, {y}): {}, {}",
                        m.x,
                        m.y
                    );
                }
            }
        },
    );
}

/// A touch or unlocked pointer (MouseTo) and plain moves reach the message queue in any window
/// size without a panic, homing or not.
#[test]
fn mouse_messages_in_degenerate_windows() {
    in_own_process(
        concat!(module_path!(), "::mouse_messages_in_degenerate_windows"),
        || {
            let _ctx = context(); // (the trace configuration, which message handling reads)
            for (w, h) in SIZES {
                window(w, h);
                let mut queue = crate::user32::state().message_queue.borrow_mut();
                for (x, y) in POSITIONS {
                    for home in [false, true] {
                        queue.enqueue_message(host::Message::MouseTo { x, y, home });
                    }
                    let mouse = crate::user32::state().input.borrow().mouse.at(x, y);
                    queue.enqueue_message(host::Message::MouseMove(mouse));
                    queue.enqueue_message(host::Message::MouseMotion(x, y));
                }
                queue.messages.clear();
            }
        },
    );
}

/// A rebase (the pointer re-entered the game, the page came back) moves user32's cursor with no
/// motion: a program that reads DirectInput's relative motion (Halo) sees only what the pointer
/// moves after it, not the stale distance from where the pointer was last seen. Issue 324.
#[test]
fn rebase_is_no_motion() {
    in_own_process(concat!(module_path!(), "::rebase_is_no_motion"), || {
        let _ctx = context();
        window(640, 480);
        let mut queue = crate::user32::state().message_queue.borrow_mut();
        let to = |x, y| host::Message::MouseTo { x, y, home: false };
        queue.enqueue_message(to(100, 100));
        queue.enqueue_message(to(110, 100));
        let input = || {
            crate::user32::state()
                .input
                .borrow_mut()
                .mouse
                .take_motion()
        };
        assert_eq!(input(), (10, 0), "a move of 10 is motion of 10");
        // The pointer left and came back elsewhere: a rebase there, then a move of 5.
        queue.enqueue_message(host::Message::MouseRebase { x: 400, y: 300 });
        queue.enqueue_message(to(405, 300));
        assert_eq!(input(), (5, 0), "only the move after the rebase is motion");
        let mouse = &crate::user32::state().input.borrow().mouse;
        assert_eq!((mouse.x, mouse.y), (405, 300), "user32's cursor follows");
        queue.messages.clear();
    });
}

/// What a DirectInput mouse reads (GetDeviceState's lX/lY: Mouse::take_state) for an unlocked
/// pointer's moves (MouseTo without homing), in a program that draws no cursor of its own through
/// WM_MOUSEMOVE (Halo): exactly the pointer's motion, lY 0 for a horizontal move. A homing MouseTo
/// pins the cursor far up and left first: a large motion a 3D view turns by, which is why the page
/// homes only for a click and takes a fresh reference (MouseRebase) otherwise. Issue 324.
#[test]
fn dinput_reads_unlocked_moves() {
    in_own_process(
        concat!(module_path!(), "::dinput_reads_unlocked_moves"),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            let read = || {
                crate::user32::state()
                    .input
                    .borrow_mut()
                    .mouse
                    .take_state()
                    .0
            };
            queue.enqueue_message(host::Message::MouseRebase { x: 320, y: 240 });
            assert_eq!(read(), (0, 0), "a rebase is no motion");
            for n in [1, 4, 8, 40] {
                queue.enqueue_message(host::Message::MouseTo {
                    x: 320 + n,
                    y: 240,
                    home: false,
                });
                assert_eq!(read(), (n, 0), "a move of {n} px right: lX {n}, lY 0");
                queue.enqueue_message(host::Message::MouseTo {
                    x: 320,
                    y: 240,
                    home: false,
                });
                assert_eq!(read(), (-n, 0), "and back");
            }
            queue.enqueue_message(host::Message::MouseTo {
                x: 320,
                y: 247,
                home: false,
            });
            assert_eq!(read(), (0, 7), "a move of 7 px down: lX 0, lY 7");
            // Homing: the first read is the far move up and left.
            queue.enqueue_message(host::Message::MouseTo {
                x: 328,
                y: 247,
                home: true,
            });
            let (hx, hy) = read();
            assert!(
                hx < -1000 && hy < -1000,
                "a homing MouseTo reads as a large motion: {hx}, {hy}"
            );
            queue.messages.clear();
        },
    );
}

/// A program that accelerates each GetDeviceState read's motion (THESEUS_DINPUT_ACCEL, Halo's
/// menu cursor: trunc(v + k·v·|v|)) gets a move without homing in reads it moves its cursor by
/// exactly the pointer's distance, either way, so that cursor stays under the pointer between
/// clicks and a click needn't home (a homing turns a 3D view). Issue 331.
#[test]
fn dinput_accelerated_moves_are_exact() {
    in_own_process(
        concat!(module_path!(), "::dinput_accelerated_moves_are_exact"),
        || {
            // SAFETY: this test's own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_DINPUT_ACCEL", "0.05") };
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            let gain = |v: i32| (v as f64 * (1.0 + 0.05 * v.abs() as f64)) as i32;
            // What the program's cursor moves by over every read the move queued.
            let drawn = || {
                let mut sum = (0, 0);
                for _ in 0..16 {
                    let ((dx, dy), _) =
                        crate::user32::state().input.borrow_mut().mouse.take_state();
                    sum = (sum.0 + gain(dx), sum.1 + gain(dy));
                }
                sum
            };
            queue.enqueue_message(host::Message::MouseRebase { x: 300, y: 200 });
            assert_eq!(drawn(), (0, 0));
            for (dx, dy) in [(8, 0), (-8, 0), (40, 0), (-37, 12), (0, -100), (200, 150)] {
                let (x0, y0) = {
                    let m = &crate::user32::state().input.borrow().mouse;
                    (m.x, m.y)
                };
                queue.enqueue_message(host::Message::MouseTo {
                    x: x0 + dx,
                    y: y0 + dy,
                    home: false,
                });
                assert_eq!(drawn(), (dx, dy), "a move of ({dx}, {dy})");
            }
            queue.messages.clear();
        },
    );
}

/// MoveWindow's size as Wine's SetWindowPos takes it (dlls/win32u/window.c: 0..=32767): the
/// program's window is that size (GetClientRect, 0x0 included), while the host window, which
/// can't show 0 pixels, keeps its size for a 0 width or height.
#[test]
fn move_window_degenerate_sizes() {
    in_own_process(
        concat!(module_path!(), "::move_window_degenerate_sizes"),
        || {
            let mut ctx = context();
            window(640, 480);
            let hwnd = HWND::from_raw(1);
            for (w, h, want, client) in [
                (0, 0, (640, 480), (0, 0)),
                (-1, 300, (640, 480), (0, 300)),
                (300, 0, (640, 480), (300, 0)),
                (1, 1, (1, 1), (1, 1)),
                (1 << 20, 1 << 20, (32767, 32767), (32767, 32767)),
            ] {
                crate::user32::MoveWindow(&mut ctx, hwnd, 0, 0, w, h, false);
                assert!(crate::user32::GetClientRect(
                    &mut ctx,
                    hwnd,
                    crate::Ptr::new(0x3000)
                ));
                let r = ctx.memory.read::<crate::RECT>(0x3000);
                assert_eq!(
                    (r.right, r.bottom),
                    client,
                    "client after MoveWindow to {w}x{h}"
                );
                let win = crate::user32::state()
                    .window
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .clone();
                let got = (win.borrow().width, win.borrow().height);
                assert_eq!(got, want, "MoveWindow to {w}x{h}");
            }
        },
    );
}

/// GetSystemMetrics for indexes past the table (SM_REMOTESESSION, SM_SHUTTINGDOWN, a garbage
/// one) is 0, as on Windows 2000, not a panic.
#[test]
fn system_metrics_out_of_range() {
    let mut ctx = context();
    for index in [100, 0x1000, 0x2000, 0x2001, u32::MAX] {
        assert_eq!(
            crate::user32::GetSystemMetrics(&mut ctx, index),
            0,
            "index {index:#x}"
        );
    }
    assert_eq!(crate::user32::GetSystemMetrics(&mut ctx, 2), 16); // SM_CXVSCROLL
}

/// SetTimer's WM_TIMER reaches a GetMessage loop (before, only PeekMessage made them, so
/// GetMessage waited for input forever), and SetTimer(NULL, id of a thread timer) replaces that
/// timer instead of adding another.
#[test]
fn get_message_gets_wm_timer() {
    in_own_process(
        concat!(module_path!(), "::get_message_gets_wm_timer"),
        || {
            use crate::user32::{GetMessageW, KillTimer, SetTimer};
            let mut ctx = context();
            let msg_at = 0x2000;
            let null = HWND::from_raw(0);
            let id = SetTimer(&mut ctx, null, 0, 20, crate::Ptr::new(0));
            assert_ne!(id, 0);
            assert_eq!(SetTimer(&mut ctx, null, id, 30, crate::Ptr::new(0)), id);
            // (No window: its WM_PAINT would come first, until validated.)
            let start = std::time::Instant::now();
            let mut msg = [0u32; 3];
            for _ in 0..4 {
                assert_eq!(
                    GetMessageW(&mut ctx, crate::Ptr::new(msg_at), null, 0, 0),
                    1
                );
                msg = ctx.memory.read(msg_at);
                if msg[1] == 0x113 {
                    break;
                }
            }
            assert_eq!(msg[1], 0x113, "WM_TIMER"); // message
            assert_eq!(msg[2], id); // wParam
            assert!(start.elapsed().as_secs() < 5);
            assert!(KillTimer(&mut ctx, null, id));
            assert!(
                !KillTimer(&mut ctx, null, id),
                "one timer, replaced, not two"
            );
        },
    );
}

/// DispatchMessage of a thread message (hwnd 0, as PostThreadMessage queues), with no window
/// class registered: nothing to call, 0 (it panicked unwrapping the missing class).
#[test]
fn dispatch_thread_message() {
    in_own_process(concat!(module_path!(), "::dispatch_thread_message"), || {
        use crate::user32::DispatchMessageW;
        let mut ctx = context();
        let msg_at = 0x2000;
        ctx.memory
            .write::<[u32; 7]>(msg_at, [0, 0x400, 1, 2, 0, 0, 0]);
        assert_eq!(DispatchMessageW(&mut ctx, crate::Ptr::new(msg_at)), 0);
    });
}

/// GetDC and ReleaseDC of the desktop before any window exists (Deus Ex's launcher): a memory
/// DC, released without a window to flush (it panicked unwrapping the missing window).
#[test]
fn desktop_dc_without_window() {
    in_own_process(
        concat!(module_path!(), "::desktop_dc_without_window"),
        || {
            use crate::user32::{GetDC, ReleaseDC};
            let mut ctx = context();
            let desktop = HWND::from_raw(crate::user32::DESKTOP_HWND);
            let dc = GetDC(&mut ctx, desktop);
            assert!(!dc.is_null());
            assert_eq!(ReleaseDC(&mut ctx, desktop, dc), 1);
        },
    );
}

/// Host mouse motion at the i32 extremes: the motion beyond the window's edge is computed
/// wrapping, not overflowing.
#[test]
fn extreme_mouse_motion() {
    in_own_process(concat!(module_path!(), "::extreme_mouse_motion"), || {
        let _ctx = context();
        window(640, 480);
        let mut queue = crate::user32::state().message_queue.borrow_mut();
        for (dx, dy) in [(i32::MAX, i32::MIN), (i32::MIN, i32::MAX), (1, -1)] {
            queue.enqueue_message(host::Message::MouseMotion(dx, dy));
        }
        queue.messages.clear();
    });
}

/// While the screen and the desktop are two sizes, asking for the screen's size records the
/// divergence in the faked-feature registry (and never silently).
#[test]
fn screen_desktop_split_is_faked() {
    in_own_process(
        concat!(module_path!(), "::screen_desktop_split_is_faked"),
        || {
            let mut ctx = context();
            crate::user32::GetSystemMetrics(&mut ctx, 0);
            let snap = crate::faked::snapshot_json();
            if crate::user32::screen() != crate::user32::desktop_size() {
                assert!(snap.contains("SM_CXSCREEN"), "{snap}");
            }
        },
    );
}

/// CharNextA (Wine: dlls/kernelbase/string.c CharNextExA): one byte on in a single-byte code
/// page, and never past the terminator.
#[test]
fn char_next_a() {
    let mut ctx = context();
    let p = 0x2000;
    ctx.memory.write::<[u8; 3]>(p, *b"a\xe9\0");
    assert_eq!(crate::user32::CharNextA(&mut ctx, p), p + 1);
    assert_eq!(crate::user32::CharNextA(&mut ctx, p + 1), p + 2);
    assert_eq!(crate::user32::CharNextA(&mut ctx, p + 2), p + 2);
}

// provenance: wine-data dlls/user32/tests/win.c test_IsWindowUnicode (lines ~6580-6625) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// IsWindowUnicode (Wine: dlls/user32/tests/win.c test_IsWindowUnicode): a window is Unicode as
/// its class was registered (W or A), SetWindowLongW/A(GWL_WNDPROC) makes it W or A, and a handle
/// that isn't a window is FALSE.
#[test]
fn is_window_unicode() {
    in_own_process(concat!(module_path!(), "::is_window_unicode"), || {
        use crate::user32::{IsWindowUnicode, SetWindowLongA, SetWindowLongW, WndInfo, state};
        let mut ctx = context();
        let info = |unicode| WndInfo {
            class: 0xc000,
            wndproc: 0x1234,
            unicode,
            style: 0,
            ex_style: 0,
            parent: 0,
            owner: 0,
            id: 0,
            hinstance: 0,
            userdata: 0,
            extra: vec![],
            rect: crate::RECT::default(),
            visible: false,
            style_hidden: false,
            tid: 0,
        };
        {
            let mut ws = state().windows.borrow_mut();
            ws.windows.insert(0x10010, info(true));
            ws.windows.insert(0x10014, info(false));
        }
        let (w, a) = (HWND::from_raw(0x10010), HWND::from_raw(0x10014));
        assert!(IsWindowUnicode(&mut ctx, w));
        assert!(!IsWindowUnicode(&mut ctx, a));
        assert!(!IsWindowUnicode(&mut ctx, HWND::from_raw(0xdead)));
        assert_eq!(SetWindowLongW(&mut ctx, a, -4, 0x5678), 0x1234);
        assert!(IsWindowUnicode(&mut ctx, a));
        SetWindowLongA(&mut ctx, w, -4, 0x5678);
        assert!(!IsWindowUnicode(&mut ctx, w));
        // Other indexes leave it.
        SetWindowLongA(&mut ctx, a, -21, 7);
        assert!(IsWindowUnicode(&mut ctx, a));
    });
}

/// LoadImageA with types and flags Wine's cursoricon tests pass (dlls/user32/tests/cursoricon.c
/// test_LoadImage): an unknown type (IMAGE_ENHMETAFILE 3, 0x55) is 0 as in Wine's LoadImageW,
/// LR_LOADFROMFILE is refused, an icon is a handle; none panics.
#[test]
fn load_image_types() {
    use crate::Ptr;
    let mut ctx = context();
    let load =
        |ctx: &mut _, typ, flags| crate::user32::LoadImageA(ctx, 0, Ptr::new(1), typ, 0, 0, flags);
    assert!(load(&mut ctx, 3, 0).is_null());
    assert!(load(&mut ctx, 0x55, 0).is_null());
    assert!(load(&mut ctx, 0, 0x10).is_null());
    assert!(!load(&mut ctx, 1, 0).is_null());
    assert!(!load(&mut ctx, 2, 0x8000).is_null());
}

/// LoadImageA(IMAGE_BITMAP, LR_LOADFROMFILE) on Wine's cursoricon.c test_LoadImage files: the
/// 1x1 1 bpp bmpimage (bits at bfOffBits, a white pixel) and the 24 bpp core-header one load,
/// with the last error 0; too high, too wide and broken biSize ones, and a file that isn't a
/// bitmap, are 0 (last error 0 too); a missing file is 0.
// provenance: wine-data dlls/user32/tests/cursoricon.c bmpimage, bmpcoreimage, test_LoadImageFile
#[test]
fn load_image_bitmap_from_file() {
    use crate::{
        Ptr,
        handle::HANDLE,
        kernel32::{last_error, set_last_error},
        test_util::in_own_process,
    };
    use runtime::Context;
    in_own_process(
        concat!(module_path!(), "::load_image_bitmap_from_file"),
        || {
            const NAME: u32 = 0x1_0000;
            const BM: u32 = 0x1_0100;
            let dir = std::env::temp_dir().join(format!("u32-loadimg-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            // (The names and the GetObject buffer sit past 0x10000, so not MAKEINTRESOURCE; the
            // bits are copied into the process heap.)
            let mut ctx = crate::test_util::context_with(0x40_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x1_0000);
            let bmpimage: [u8; 70] = [
                0x42, 0x4d, 0x46, 0x00, 0x00, 0x00, 0xDE, 0xAD, 0xBE, 0xEF, 0x42, 0x00, 0x00, 0x00,
                0x28, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00,
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x12, 0x0b, 0x00, 0x00,
                0x12, 0x0b, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0xff, 0xff,
                0xff, 0x00, 0x55, 0x55, 0x55, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00,
            ];
            let bmpcoreimage: [u8; 38] = [
                0x42, 0x4d, 0x1e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1a, 0x00, 0x00, 0x00,
                0x0c, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x18, 0x00, 0xff, 0xff,
                0xff, 0x00, 0, 0, 0, 0, 0, 0, 0, 0,
            ];
            let load = |ctx: &mut Context, file: &str, bytes: Option<&[u8]>| {
                if let Some(b) = bytes {
                    std::fs::write(file, b).unwrap();
                }
                crate::guest::write_bytes(&mut ctx.memory, NAME, file.as_bytes());
                ctx.memory.write::<u8>(NAME + file.len() as u32, 0);
                set_last_error(0xdead_beef);
                let h = crate::user32::LoadImageA(ctx, 0, Ptr::new(NAME), 0, 0, 0, 0x10);
                (h, last_error())
            };
            // (test_LoadImageBitmap: GetObject's size, and the pixel through a 24 bpp DIB.)
            let pixel = |ctx: &mut Context, h: HANDLE| {
                assert_eq!(crate::gdi32::GetObjectA(ctx, h, 24, BM), 24);
                assert_eq!(ctx.memory.read::<[u32; 2]>(BM + 4), [1, 1]);
                let mut bi = [0u8; 44];
                bi[0] = 40;
                bi[4] = 1;
                bi[8] = 1;
                bi[12] = 1;
                bi[14] = 24;
                crate::guest::write_bytes(&mut ctx.memory, BM + 0x40, &bi);
                ctx.memory.write::<u32>(BM + 0x80, 0);
                let dc = crate::gdi32::CreateCompatibleDC(ctx, HANDLE::null());
                let lines = crate::gdi32::GetDIBits(ctx, dc, h, 0, 1, BM + 0x80, BM + 0x40, 0);
                assert_eq!(lines, 1);
                ctx.memory.read::<u32>(BM + 0x80) & 0xff_ffff
            };
            let (h, err) = load(ctx, "test.bmp", Some(&bmpimage));
            assert!(!h.is_null(), "bmpimage loads");
            assert_eq!(err, 0);
            assert_eq!(pixel(ctx, h), 0xff_ffff, "bits from bfOffBits: white");
            // A file bitmap is a device bitmap: GetObject gives a BITMAP (24 bytes), no bits
            // pointer. LR_CREATEDIBSECTION makes a DIB section: the DIBSECTION (84 bytes), bmBits
            // set (Windows: GetObject's documented DIBSECTION for a DIB section; Wine's
            // BITMAP_Load calls CreateDIBSection for it).
            assert_eq!(crate::gdi32::GetObjectA(ctx, h, 84, BM), 24);
            assert_eq!(ctx.memory.read::<u32>(BM + 20), 0, "a DDB's bmBits");
            set_last_error(0xdead_beef);
            let dib = crate::user32::LoadImageA(ctx, 0, Ptr::new(NAME), 0, 0, 0, 0x2010);
            assert!(!dib.is_null(), "LR_CREATEDIBSECTION loads");
            assert_eq!(crate::gdi32::GetObjectA(ctx, dib, 84, BM), 84);
            assert_ne!(ctx.memory.read::<u32>(BM + 20), 0, "the section's bmBits");
            assert_eq!(pixel(ctx, dib), 0xff_ffff);
            assert!(crate::gdi32::DeleteObject(ctx, dib));
            let (h, err) = load(ctx, "core.bmp", Some(&bmpcoreimage));
            assert!(!h.is_null(), "bmpcoreimage loads");
            assert_eq!(err, 0);
            assert_eq!(pixel(ctx, h), 0xff_ffff);
            let mut b = bmpimage;
            b[22] = 0;
            b[24] = 1; // biHeight 65536
            assert_eq!(load(ctx, "high.bmp", Some(&b)), (HANDLE::null(), 0));
            let mut b = bmpimage;
            b[18] = 0;
            b[20] = 1; // biWidth 65536
            assert_eq!(load(ctx, "wide.bmp", Some(&b)), (HANDLE::null(), 0));
            for size in [
                0u32,
                11,
                13,
                39,
                41,
                107,
                109,
                123,
                125,
                26,
                116,
                0xdead_beef,
                0xffff_ffff,
            ] {
                let mut b = bmpimage;
                b[14..18].copy_from_slice(&size.to_le_bytes());
                assert_eq!(
                    load(ctx, "size.bmp", Some(&b)),
                    (HANDLE::null(), 0),
                    "biSize {size}"
                );
            }
            // (Ours: bits shorter than the header says (cut short, bfOffBits past the end, a
            // negative biWidth) are refused, never a bitmap bigger than its bits. Wine's SetDIBits
            // would read past the file's mapping.)
            assert_eq!(
                load(ctx, "short.bmp", Some(&bmpimage[..68])),
                (HANDLE::null(), 0),
                "bits cut short"
            );
            let mut b = bmpimage;
            b[10] = 0xff; // bfOffBits 255, past the end
            assert_eq!(
                load(ctx, "off.bmp", Some(&b)),
                (HANDLE::null(), 0),
                "bfOffBits"
            );
            let mut b = bmpimage;
            b[18..22].copy_from_slice(&(-1i32).to_le_bytes());
            assert_eq!(
                load(ctx, "negw.bmp", Some(&b)),
                (HANDLE::null(), 0),
                "biWidth -1"
            );
            assert_eq!(
                load(ctx, "test.gif", Some(b"GIF87a\x02\x00\x02\x00")),
                (HANDLE::null(), 0)
            );
            assert!(load(ctx, "missing.bmp", None).0.is_null());
        },
    );
}

/// The first relative motion (pointer lock, a script's `look:`) is motion, even with no mouse
/// event before it: DirectInput's relative axes report every count the mouse moved since the last
/// read. Expected values: MS docs, DIMOUSESTATE lX/lY ("relative axis: the change since the last
/// read"); Wine: dlls/dinput/mouse.c dinput_mouse_hook_rawinput adds each raw lLastX/lLastY to
/// state->lX/lY with no first-event exception, and mouse_acquire only zeroes them. Crysis lost a
/// script's first look: (issue 2287). An absolute first position (MouseMove, MouseTo) is still no
/// motion: there is nothing to move from (`move_to`).
#[test]
fn first_relative_motion_is_read() {
    in_own_process(
        concat!(module_path!(), "::first_relative_motion_is_read"),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            crate::user32::state()
                .input
                .borrow_mut()
                .set_buffer_size(false, 64);
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            let read = || {
                crate::user32::state()
                    .input
                    .borrow_mut()
                    .mouse
                    .take_state()
                    .0
            };
            let buffered = || {
                let (events, _) = crate::user32::state().input.borrow_mut().take_events(
                    false,
                    usize::MAX,
                    false,
                    false,
                );
                // DIMOFS_X 0, DIMOFS_Y 4 (dinput.h).
                events
                    .iter()
                    .map(|e| (e.ofs, e.data as i32))
                    .collect::<Vec<_>>()
            };
            queue.enqueue_message(host::Message::MouseMotion(0, 300));
            assert_eq!(read(), (0, 300), "the first motion: lY 300");
            assert_eq!(buffered(), vec![(4, 300)], "and its buffered event");
            queue.enqueue_message(host::Message::MouseMotion(200, 0));
            assert_eq!(read(), (200, 0), "the next: lX 200");
            assert_eq!(buffered(), vec![(0, 200)]);
            queue.messages.clear();
        },
    );
}

/// The first relative motion, past the window's edge (user32's cursor starts at the top-left
/// corner): all of it reaches DirectInput, as in `first_relative_motion_is_read`.
#[test]
fn first_relative_motion_beyond_edge_is_read() {
    in_own_process(
        concat!(
            module_path!(),
            "::first_relative_motion_beyond_edge_is_read"
        ),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            queue.enqueue_message(host::Message::MouseMotion(-50, -20));
            let motion = crate::user32::state()
                .input
                .borrow_mut()
                .mouse
                .take_state()
                .0;
            assert_eq!(
                motion,
                (-50, -20),
                "the first motion, left and up of the corner"
            );
            queue.messages.clear();
        },
    );
}

/// A first absolute position stays no motion (the counterpart of the two tests above).
#[test]
fn first_absolute_position_is_no_motion() {
    in_own_process(
        concat!(module_path!(), "::first_absolute_position_is_no_motion"),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            let mouse = crate::user32::state().input.borrow().mouse.at(300, 200);
            queue.enqueue_message(host::Message::MouseMove(mouse));
            let motion = crate::user32::state()
                .input
                .borrow_mut()
                .mouse
                .take_state()
                .0;
            assert_eq!(motion, (0, 0), "a first position is no motion");
            queue.messages.clear();
        },
    );
}
