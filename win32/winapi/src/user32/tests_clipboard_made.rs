// SPDX-License-Identifier: Apache-2.0
//! Texts and bitmaps the clipboard makes from what a program set: after the source is replaced
//! with the clipboard still open, from which of two sources, how far the sequence number goes,
//! and a bitmap made from a DIB: testdata/clip_made.wine.txt.
// provenance: clean (expected values: the recording)

use runtime::Context;

use crate::{
    gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const RECORDED: &str = include_str!("testdata/clip_made.wine.txt");

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const OBJECT: u32 = 0x1_0000;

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

fn set(ctx: &mut Context, format: u32, bytes: &[u8]) {
    let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, bytes.len() as u32);
    assert_ne!(h, 0);
    let p = crate::kernel32::GlobalLock(ctx, h);
    assert!(crate::guest::write_bytes(&mut ctx.memory, p, bytes));
    crate::kernel32::GlobalUnlock(ctx, h);
    assert_eq!(SetClipboardData(ctx, format, h), h);
}

/// The text of `format`, up to its end.
fn text(ctx: &mut Context, format: u32) -> String {
    let h = GetClipboardData(ctx, format);
    if h == 0 {
        return "none".to_string();
    }
    let p = crate::kernel32::GlobalLock(ctx, h);
    let step = if format == CF_UNICODETEXT { 2 } else { 1 };
    let got = std::iter::successors(Some(p), |at| at.checked_add(step))
        .map(|at| ctx.memory.read::<u8>(at))
        .take_while(|&b| b != 0)
        .map(char::from)
        .collect();
    crate::kernel32::GlobalUnlock(ctx, h);
    got
}

fn put(ctx: &mut Context, sources: &[(u32, &[u8])]) {
    assert!(OpenClipboard(ctx, HWND::null()));
    assert!(EmptyClipboard(ctx));
    for (format, bytes) in sources {
        set(ctx, *format, bytes);
    }
    assert!(CloseClipboard(ctx));
}

#[test]
fn a_made_text_stays_when_its_source_is_replaced() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_made_text_stays_when_its_source_is_replaced"
        ),
        || {
            let ctx = &mut setup();
            put(ctx, &[(CF_TEXT, b"one\0")]);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(text(ctx, CF_UNICODETEXT), recorded("before"));
            set(ctx, CF_TEXT, b"two\0");
            assert_eq!(text(ctx, CF_UNICODETEXT), recorded("replaced"));
            assert!(CloseClipboard(ctx));
            assert!(OpenClipboard(ctx, HWND::null()));
            assert_eq!(text(ctx, CF_UNICODETEXT), recorded("reopened"));
            assert!(CloseClipboard(ctx));
        },
    );
}

#[test]
fn the_source_a_text_is_made_from() {
    in_own_process(
        concat!(module_path!(), "::the_source_a_text_is_made_from"),
        || {
            let ctx = &mut setup();
            let ansi: (u32, &[u8]) = (CF_TEXT, b"ansi\0");
            let oem: (u32, &[u8]) = (CF_OEMTEXT, b"oem\0");
            let wide: (u32, &[u8]) = (CF_UNICODETEXT, b"u\0n\0i\0\0\0");
            let mut wrong = Vec::new();
            for (name, sources, format) in [
                ("text_of_oem_and_unicode", [oem, wide], CF_TEXT),
                ("unicode_of_text_and_oem", [ansi, oem], CF_UNICODETEXT),
                ("oem_of_text_and_unicode", [ansi, wide], CF_OEMTEXT),
            ] {
                put(ctx, &sources);
                assert!(OpenClipboard(ctx, HWND::null()));
                let got = text(ctx, format);
                assert!(CloseClipboard(ctx));
                if got != recorded(name) {
                    wrong.push(format!("{name}: got {got}, recorded {}", recorded(name)));
                }
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}

#[test]
fn the_sequence_number_when_one_text_is_set() {
    in_own_process(
        concat!(module_path!(), "::the_sequence_number_when_one_text_is_set"),
        || {
            let ctx = &mut setup();
            assert!(OpenClipboard(ctx, HWND::null()));
            assert!(EmptyClipboard(ctx));
            let emptied = GetClipboardSequenceNumber(ctx);
            set(ctx, CF_TEXT, b"one\0");
            let filled = GetClipboardSequenceNumber(ctx);
            assert!(CloseClipboard(ctx));
            let closed = GetClipboardSequenceNumber(ctx);
            let got = format!(
                "set={} close={}",
                filled.wrapping_sub(emptied),
                closed.wrapping_sub(filled)
            );
            assert_eq!(got, recorded("sequence"));
        },
    );
}

/// CF_BITMAP is said to be there for a CF_DIB; the bitmap it gives.
#[test]
fn a_bitmap_is_made_from_a_dib() {
    in_own_process(
        concat!(module_path!(), "::a_bitmap_is_made_from_a_dib"),
        || {
            let ctx = &mut setup();
            // 2 x 1 pixels of 32 bits: red, green.
            let header = [
                40u32, 2, 1, 0x20_0001, 0, 8, 0, 0, 0, 0, 0xff_0000, 0x00_ff00,
            ];
            let dib: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
            put(ctx, &[(CF_DIB, &dib)]);
            assert!(OpenClipboard(ctx, HWND::null()));
            assert!(IsClipboardFormatAvailable(ctx, CF_BITMAP));
            let h = GetClipboardData(ctx, CF_BITMAP);
            assert_ne!(h, 0, "no bitmap; recorded {}", recorded("bitmap_of_dib"));
            let bitmap = gdi32::HGDIOBJ::from_raw(h);
            assert_eq!(gdi32::GetObjectW(ctx, bitmap, 24, OBJECT), 24);
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            gdi32::SelectObject(ctx, dc, bitmap);
            let got = format!(
                "got=1 type={} w={} h={} {:06x} {:06x}",
                gdi32::GetObjectType(ctx, bitmap),
                ctx.memory.read::<i32>(OBJECT + 4),
                ctx.memory.read::<i32>(OBJECT + 8),
                gdi32::GetPixel(ctx, dc, 0, 0),
                gdi32::GetPixel(ctx, dc, 1, 0)
            );
            assert_eq!(got, recorded("bitmap_of_dib"));
            gdi32::DeleteDC(ctx, dc);
            assert!(CloseClipboard(ctx));
        },
    );
}
