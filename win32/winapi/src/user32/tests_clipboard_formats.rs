//! The clipboard's synthesized formats, delayed rendering, who may set data, and a clipboard left
//! open by a thread that ended.
//!
//! Order, sizes and errors: Wine's dlls/user32/tests/clipboard.c (test_synthesized,
//! set_clipboard_data_thread, test_ClipboardOwner). The rules: Microsoft's "Clipboard Formats",
//! "Standard Clipboard Formats" (CF_LOCALE) and "Clipboard Operations" (delayed rendering). The
//! bytes of converted text: code pages 1252 and 437.

use std::{cell::RefCell, rc::Rc};

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_WAVE: u32 = 12;
const CF_UNICODETEXT: u32 = 13;
const CF_LOCALE: u32 = 16;
const CF_DIBV5: u32 = 17;

const WM_RENDERFORMAT: u32 = 0x0305;
const WS_POPUP: u32 = 0x8000_0000;
const ERROR_NOT_FOUND: u32 = 1168;
const ERROR_CLIPBOARD_NOT_OPEN: u32 = 1418;

/// The data the test window renders CF_UNICODETEXT with, when asked to.
const RENDERED: &[u8] = b"o\0k\0\0\0";

fn setup() -> runtime::Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
    ctx
}

fn global(ctx: &mut runtime::Context, bytes: &[u8]) -> u32 {
    let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, bytes.len() as u32);
    assert_ne!(h, 0);
    let p = crate::kernel32::GlobalLock(ctx, h);
    crate::guest::write_bytes(&mut ctx.memory, p, bytes);
    crate::kernel32::GlobalUnlock(ctx, h);
    h
}

fn global_bytes(ctx: &mut runtime::Context, h: u32) -> Vec<u8> {
    assert_ne!(h, 0, "no data");
    let size = crate::kernel32::GlobalSize(ctx, h);
    let p = crate::kernel32::GlobalLock(ctx, h);
    let bytes = crate::guest::bytes(&ctx.memory, p, size as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    crate::kernel32::GlobalUnlock(ctx, h);
    bytes
}

fn formats(ctx: &mut runtime::Context) -> Vec<u32> {
    let mut seen = Vec::new();
    let mut format = 0;
    loop {
        format = EnumClipboardFormats(ctx, format);
        if format == 0 || seen.len() > 16 {
            return seen;
        }
        seen.push(format);
    }
}

/// Open with no window, empty, set `set` (data, or NULL for an empty slice), close.
fn put(ctx: &mut runtime::Context, set: &[(u32, &[u8])]) {
    assert!(OpenClipboard(ctx, HWND::null()));
    assert!(EmptyClipboard(ctx));
    for &(format, bytes) in set {
        let h = if bytes.is_empty() {
            0
        } else {
            global(ctx, bytes)
        };
        assert_eq!(SetClipboardData(ctx, format, h), h);
    }
    assert!(CloseClipboard(ctx));
}

/// A window whose procedure notes each WM_RENDERFORMAT's format, and while `render` is set
/// answers it with CF_UNICODETEXT.
fn rendering_window(
    ctx: &mut runtime::Context,
    render: Rc<std::cell::Cell<bool>>,
) -> (HWND, Rc<RefCell<Vec<u32>>>) {
    let asked: Rc<RefCell<Vec<u32>>> = Rc::default();
    let seen = asked.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, args| {
            let (hwnd, msg, w, l) = (args[0], args[1], args[2], args[3]);
            if msg == WM_RENDERFORMAT {
                seen.borrow_mut().push(w);
                if render.get() {
                    let h = global(ctx, RENDERED);
                    assert_eq!(SetClipboardData(ctx, CF_UNICODETEXT, h), h);
                }
                ctx.cpu.regs.eax = 0;
                return;
            }
            ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l);
        }));
    });
    let class = 0x1_0100;
    crate::guest::write_bytes(&mut ctx.memory, class, b"ClipFormats\0");
    let wc = 0x1_0200;
    ctx.memory.write::<[u32; 12]>(
        wc,
        [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, class, 0],
    );
    assert_ne!(RegisterClassExA(ctx, wc), 0);
    (window(ctx, class), asked)
}

fn window(ctx: &mut runtime::Context, class: u32) -> HWND {
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(40),
        CW::from_abi(40),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd
}

fn static_window(ctx: &mut runtime::Context) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, 0x1_0000, b"Static\0");
    window(ctx, 0x1_0000)
}

#[test]
fn text_formats_are_made_from_each_other() {
    in_own_process(
        concat!(module_path!(), "::text_formats_are_made_from_each_other"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert!(OpenClipboard(ctx, HWND::null()));
            assert!(EmptyClipboard(ctx));
            let text = global(ctx, b"test\0\0\0\0\0\0");
            assert_eq!(SetClipboardData(ctx, CF_TEXT, text), text);
            assert_eq!(CountClipboardFormats(ctx), 1, "nothing more until closed");
            assert!(!IsClipboardFormatAvailable(ctx, CF_UNICODETEXT));
            assert!(CloseClipboard(ctx));

            assert_eq!(CountClipboardFormats(ctx), 4);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(
                formats(ctx),
                [CF_TEXT, CF_LOCALE, CF_OEMTEXT, CF_UNICODETEXT]
            );
            let seq = GetClipboardSequenceNumber(ctx);
            assert_eq!(GetClipboardData(ctx, CF_TEXT), text);
            let locale = GetClipboardData(ctx, CF_LOCALE);
            assert_eq!(global_bytes(ctx, locale), 0x0409u32.to_le_bytes());
            let oem = GetClipboardData(ctx, CF_OEMTEXT);
            assert_eq!(global_bytes(ctx, oem), b"test\0\0\0\0\0\0");
            let wide = GetClipboardData(ctx, CF_UNICODETEXT);
            assert_eq!(
                global_bytes(ctx, wide),
                b"t\0e\0s\0t\0\0\0\0\0\0\0\0\0\0\0\0\0"
            );
            assert_eq!(GetClipboardData(ctx, CF_UNICODETEXT), wide, "made once");
            assert_eq!(GetClipboardSequenceNumber(ctx), seq);
            assert!(CloseClipboard(ctx));
        },
    );
}

#[test]
fn text_goes_through_the_code_pages() {
    in_own_process(
        concat!(module_path!(), "::text_goes_through_the_code_pages"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // e acute, euro sign, CR, LF.
            put(ctx, &[(CF_UNICODETEXT, b"\xe9\0\xac\x20\r\0\n\0\0\0")]);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(
                formats(ctx),
                [CF_UNICODETEXT, CF_LOCALE, CF_TEXT, CF_OEMTEXT]
            );
            let ansi = GetClipboardData(ctx, CF_TEXT);
            assert_eq!(global_bytes(ctx, ansi), b"\xe9\x80\r\n\0");
            // 437 has no euro sign.
            let oem = GetClipboardData(ctx, CF_OEMTEXT);
            assert_eq!(global_bytes(ctx, oem), b"\x82?\r\n\0");
            assert!(CloseClipboard(ctx));

            put(ctx, &[(CF_OEMTEXT, b"\x82\r\n\0")]);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(
                formats(ctx),
                [CF_OEMTEXT, CF_LOCALE, CF_TEXT, CF_UNICODETEXT]
            );
            let ansi = GetClipboardData(ctx, CF_TEXT);
            assert_eq!(global_bytes(ctx, ansi), b"\xe9\r\n\0");
            assert!(CloseClipboard(ctx));
        },
    );
}

#[test]
fn replacing_the_source_leaves_the_made_text() {
    in_own_process(
        concat!(
            module_path!(),
            "::replacing_the_source_leaves_the_made_text"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            put(ctx, &[(CF_TEXT, b"one\0")]);
            assert!(OpenClipboard(ctx, HWND::null()));
            let wide = GetClipboardData(ctx, CF_UNICODETEXT);
            assert_eq!(global_bytes(ctx, wide), b"o\0n\0e\0\0\0");
            let two = global(ctx, b"two\0");
            assert_eq!(SetClipboardData(ctx, CF_TEXT, two), two);
            let wide = GetClipboardData(ctx, CF_UNICODETEXT);
            // (testdata/clip_made.wine.txt, "replaced".)
            assert_eq!(global_bytes(ctx, wide), b"o\0n\0e\0\0\0");
            assert!(CloseClipboard(ctx));
        },
    );
}

#[test]
fn a_promise_is_rendered_when_asked_for() {
    in_own_process(
        concat!(module_path!(), "::a_promise_is_rendered_when_asked_for"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let render = Rc::new(std::cell::Cell::new(false));
            let (owner, asked) = rendering_window(ctx, render.clone());
            assert!(OpenClipboard(ctx, owner));
            assert!(EmptyClipboard(ctx));
            assert_eq!(SetClipboardData(ctx, CF_UNICODETEXT, 0), 0);
            assert!(CloseClipboard(ctx));
            assert!(asked.borrow().is_empty());

            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(
                formats(ctx),
                [CF_UNICODETEXT, CF_LOCALE, CF_TEXT, CF_OEMTEXT]
            );
            assert_ne!(GetClipboardData(ctx, CF_LOCALE), 0);
            assert!(asked.borrow().is_empty(), "the locale is no promise");
            // A window that doesn't answer is asked again each time, for the source's format.
            assert_eq!(GetClipboardData(ctx, CF_TEXT), 0);
            assert_eq!(GetClipboardData(ctx, CF_TEXT), 0);
            assert_eq!(*asked.borrow(), [CF_UNICODETEXT, CF_UNICODETEXT]);

            render.set(true);
            asked.borrow_mut().clear();
            let seq = GetClipboardSequenceNumber(ctx);
            let text = GetClipboardData(ctx, CF_TEXT);
            assert_eq!(global_bytes(ctx, text), b"ok\0");
            let wide = GetClipboardData(ctx, CF_UNICODETEXT);
            assert_eq!(global_bytes(ctx, wide), RENDERED);
            assert_eq!(*asked.borrow(), [CF_UNICODETEXT], "rendered once");
            assert_eq!(GetClipboardSequenceNumber(ctx), seq);
            assert!(CloseClipboard(ctx));
            assert!(DestroyWindow(ctx, owner));
        },
    );
}

#[test]
fn an_owner_that_goes_takes_its_promises() {
    in_own_process(
        concat!(module_path!(), "::an_owner_that_goes_takes_its_promises"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let owner = static_window(ctx);
            assert!(OpenClipboard(ctx, owner));
            assert!(EmptyClipboard(ctx));
            assert_eq!(SetClipboardData(ctx, CF_UNICODETEXT, 0), 0);
            assert!(CloseClipboard(ctx));
            assert_eq!(CountClipboardFormats(ctx), 4);
            assert!(DestroyWindow(ctx, owner));
            assert_eq!(CountClipboardFormats(ctx), 1);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(formats(ctx), [CF_LOCALE]);
            crate::kernel32::set_last_error(0xdead);
            assert_eq!(GetClipboardData(ctx, CF_TEXT), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_NOT_FOUND);
            assert!(CloseClipboard(ctx));
        },
    );
}

#[test]
fn who_may_set_data() {
    in_own_process(concat!(module_path!(), "::who_may_set_data"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let w = static_window(ctx);
        let main = ctx.thread_id;
        let other = main.wrapping_add(7);

        assert!(OpenClipboard(ctx, w));
        ctx.thread_id = other;
        crate::kernel32::set_last_error(0xdead);
        assert_eq!(SetClipboardData(ctx, CF_WAVE, 0), 0);
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_CLIPBOARD_NOT_OPEN);
        assert!(!IsClipboardFormatAvailable(ctx, CF_WAVE), "no owner yet");

        ctx.thread_id = main;
        assert!(EmptyClipboard(ctx));
        ctx.thread_id = other;
        let data = global(ctx, &[0; 4]);
        assert_eq!(
            SetClipboardData(ctx, CF_WAVE, data),
            data,
            "open with the owner"
        );
        crate::kernel32::set_last_error(0xdead);
        assert_eq!(GetClipboardData(ctx, CF_WAVE), 0, "reading is the opener's");
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_CLIPBOARD_NOT_OPEN);
        ctx.thread_id = main;
        assert_eq!(GetClipboardData(ctx, CF_WAVE), data);
        assert!(CloseClipboard(ctx));

        // Open with no window and owned by none: the same rule.
        assert!(OpenClipboard(ctx, HWND::null()));
        assert!(EmptyClipboard(ctx));
        ctx.thread_id = other;
        let data = global(ctx, &[0; 4]);
        assert_eq!(SetClipboardData(ctx, CF_WAVE, data), data);
        ctx.thread_id = main;
        assert!(CloseClipboard(ctx));
        assert_eq!(SetClipboardData(ctx, CF_WAVE, data), 0, "not open");
    });
}

#[test]
fn a_thread_that_ends_leaves_the_clipboard_closed() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_thread_that_ends_leaves_the_clipboard_closed"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let w = static_window(ctx);
            let main = ctx.thread_id;
            let other = main.wrapping_add(7);

            // Opened with the desktop window.
            ctx.thread_id = other;
            let desktop = GetDesktopWindow(ctx);
            assert!(OpenClipboard(ctx, desktop));
            assert!(EmptyClipboard(ctx));
            ctx.thread_id = main;
            crate::user32::thread_exited(other);
            assert!(GetOpenClipboardWindow(ctx).is_null());
            assert_eq!(GetClipboardOwner(ctx), desktop);
            assert!(OpenClipboard(ctx, w));
            assert!(CloseClipboard(ctx));

            // Opened with a window of its own, which goes with it.
            ctx.thread_id = other;
            let its = static_window(ctx);
            assert!(OpenClipboard(ctx, its));
            assert!(EmptyClipboard(ctx));
            crate::user32::thread_ended(ctx, other);
            ctx.thread_id = main;
            assert!(GetOpenClipboardWindow(ctx).is_null());
            assert!(GetClipboardOwner(ctx).is_null());
            assert!(OpenClipboard(ctx, w));
            assert!(CloseClipboard(ctx));
        },
    );
}

#[test]
fn bitmap_formats_are_listed_but_not_converted() {
    in_own_process(
        concat!(
            module_path!(),
            "::bitmap_formats_are_listed_but_not_converted"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            put(ctx, &[(CF_DIB, &[0; 48])]);
            assert_eq!(CountClipboardFormats(ctx), 3);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(formats(ctx), [CF_DIB, CF_BITMAP, CF_DIBV5]);
            // A difference from Windows, which converts them: logged.
            assert_eq!(GetClipboardData(ctx, CF_BITMAP), 0);
            assert_eq!(GetClipboardData(ctx, CF_DIBV5), 0);
            assert!(CloseClipboard(ctx));
        },
    );
}
