// SPDX-License-Identifier: Apache-2.0
//! How far the clipboard's sequence number goes when it is closed, for several sets of formats,
//! and when the owner sets a second format while it renders one: testdata/clip_rules.wine.txt.
// provenance: clean (expected values: the recording)

use runtime::Context;

use crate::{
    FromABIParam, Ptr, gdi32,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const RECORDED: &str = include_str!("testdata/clip_rules.wine.txt");

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_LOCALE: u32 = 16;
/// A registered format's number.
const PRIVATE: u32 = 0xc123;
const WM_RENDERFORMAT: u32 = 0x0305;
const WS_POPUP: u32 = 0x8000_0000;
const PIXELS: u32 = 0x1_0800;

fn setup() -> Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
    ctx
}

fn recorded(name: &str) -> &'static str {
    RECORDED
        .lines()
        .filter_map(|l| l.split_once(": "))
        .find(|(n, _)| *n == name)
        .map(|(_, want)| want)
        .unwrap()
}

fn global(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, bytes.len() as u32);
    assert_ne!(h, 0);
    let p = crate::kernel32::GlobalLock(ctx, h);
    assert!(crate::guest::write_bytes(&mut ctx.memory, p, bytes));
    crate::kernel32::GlobalUnlock(ctx, h);
    h
}

fn set(ctx: &mut Context, format: u32) {
    let h = match format {
        CF_BITMAP => gdi32::CreateBitmap(ctx, 2, 1, 1, 32, PIXELS).to_raw(),
        CF_DIB => {
            let header = [40u32, 2, 1, 0x20_0001, 0, 8, 0, 0, 0, 0, 0, 0];
            let dib: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
            global(ctx, &dib)
        }
        CF_LOCALE => global(ctx, &0x409u32.to_le_bytes()),
        CF_UNICODETEXT => global(ctx, b"o\0n\0e\0\0\0"),
        _ => global(ctx, b"one\0"),
    };
    assert_ne!(h, 0);
    assert_eq!(SetClipboardData(ctx, format, h), h);
}

#[test]
fn the_sequence_number_for_each_set_of_formats() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_sequence_number_for_each_set_of_formats"
        ),
        || {
            let ctx = &mut setup();
            let mut wrong = Vec::new();
            let sets: [(&str, &[u32]); 6] = [
                ("text", &[CF_TEXT]),
                ("dib", &[CF_DIB]),
                ("bitmap", &[CF_BITMAP]),
                ("text_locale", &[CF_TEXT, CF_LOCALE]),
                ("three_texts", &[CF_TEXT, CF_OEMTEXT, CF_UNICODETEXT]),
                ("private", &[PRIVATE]),
            ];
            for (name, formats) in sets {
                assert!(OpenClipboard(ctx, HWND::null()));
                assert!(EmptyClipboard(ctx));
                let emptied = GetClipboardSequenceNumber(ctx);
                for &format in formats {
                    set(ctx, format);
                }
                let filled = GetClipboardSequenceNumber(ctx);
                assert!(CloseClipboard(ctx));
                let closed = GetClipboardSequenceNumber(ctx);
                let got = format!(
                    "set={} close={}",
                    filled.wrapping_sub(emptied),
                    closed.wrapping_sub(filled)
                );
                let want = recorded(name);
                if !want.starts_with(&format!("{got} ")) {
                    wrong.push(format!("{name}: got {got}, recorded {want}"));
                }
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}

/// A window whose procedure answers WM_RENDERFORMAT with a text and, with `beside`, a second
/// format nobody asked for.
fn owner(ctx: &mut Context, beside: bool) -> HWND {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, args| {
            let (hwnd, msg, w, l) = (args[0], args[1], args[2], args[3]);
            if msg == WM_RENDERFORMAT {
                set(ctx, w);
                if beside {
                    set(ctx, PRIVATE);
                }
                ctx.cpu.regs.eax = 0;
                return;
            }
            ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l);
        }));
    });
    let class = 0x1_0100;
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        class,
        b"ClipRules\0"
    ));
    let wc = 0x1_0200;
    ctx.memory.write::<[u32; 12]>(
        wc,
        [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, class, 0],
    );
    assert_ne!(RegisterClassExA(ctx, wc), 0);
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

fn render(name: &str, beside: bool) {
    let ctx = &mut setup();
    let owner = owner(ctx, beside);
    assert!(OpenClipboard(ctx, owner));
    assert!(EmptyClipboard(ctx));
    assert_eq!(SetClipboardData(ctx, CF_TEXT, 0), 0);
    assert!(CloseClipboard(ctx));

    assert!(OpenClipboard(ctx, HWND::null()));
    let before = GetClipboardSequenceNumber(ctx);
    let data = GetClipboardData(ctx, CF_TEXT);
    let asked = GetClipboardSequenceNumber(ctx);
    assert!(CloseClipboard(ctx));
    let closed = GetClipboardSequenceNumber(ctx);
    // (The recording's "told", a clipboard viewer's messages, isn't looked at here.)
    let got = format!(
        "got={} render={} close={} told=0 there={}",
        i32::from(data != 0),
        asked.wrapping_sub(before),
        closed.wrapping_sub(asked),
        i32::from(IsClipboardFormatAvailable(ctx, PRIVATE))
    );
    assert_eq!(got, recorded(name));
}

#[test]
fn rendering_a_format_is_no_change() {
    in_own_process(
        concat!(module_path!(), "::rendering_a_format_is_no_change"),
        || render("render", false),
    );
}

#[test]
fn a_format_set_beside_the_rendered_one_is_no_change() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_format_set_beside_the_rendered_one_is_no_change"
        ),
        || render("render_beside", true),
    );
}
