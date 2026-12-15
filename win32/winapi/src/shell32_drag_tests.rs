//! shell32's drag and drop against Wine 12: deusex-web tools/wineprobe/tlj_misc1.c and its
//! .wine.txt (an HDROP holding "a.txt", "dir\b.dat", "c", in ANSI and in Unicode).
// provenance: clean tools/wineprobe/tlj_misc1.c (Wine 12 run outputs)

use super::*;
use crate::test_util::{context_with, in_own_process};

const NAMES: &[u8] = b"a.txt\0dir\\b.dat\0c\0\0";
const BUF: u32 = 0x18000;

/// The probe's make_drop: a DROPFILES (pFiles 20, pt (5, 6), fWide) and the names after it.
fn make_drop(ctx: &mut Context, wide: bool) -> u32 {
    let mut block = Vec::new();
    for v in [20u32, 5, 6, 0, wide as u32] {
        block.extend(v.to_le_bytes());
    }
    for &b in NAMES {
        if wide {
            block.extend((b as u16).to_le_bytes());
        } else {
            block.push(b);
        }
    }
    let h = crate::kernel32::GlobalAlloc(
        ctx,
        crate::kernel32::GMEM::MOVEABLE | crate::kernel32::GMEM::ZEROINIT,
        block.len() as u32,
    );
    let p = crate::kernel32::GlobalLock(ctx, h);
    assert!(crate::guest::write_bytes(&mut ctx.memory, p, &block));
    crate::kernel32::GlobalUnlock(ctx, h);
    h
}

fn x_fill(ctx: &mut Context) {
    crate::guest::write_bytes(&mut ctx.memory, BUF, &[b'x'; 64]);
}

fn setup() -> Context {
    let ctx = context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
    ctx
}

/// Every "ansi ..." and "wide ..." line: the same results for both kinds of list.
#[test]
fn drag_query_file_as_wine() {
    in_own_process(concat!(module_path!(), "::drag_query_file_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        for wide in [false, true] {
            let h = make_drop(ctx, wide);
            // "count: 3", "count buf: 3", "1 size: 9".
            assert_eq!(DragQueryFileA(ctx, h, u32::MAX, 0, 0), 3);
            assert_eq!(DragQueryFileA(ctx, h, u32::MAX, BUF, 64), 3);
            assert_eq!(DragQueryFileA(ctx, h, 1, 0, 0), 9);
            // "1: 9 'dir\b.dat'".
            x_fill(ctx);
            assert_eq!(DragQueryFileA(ctx, h, 1, BUF, 64), 9);
            assert_eq!(ctx.memory.read_str(BUF), "dir\\b.dat");
            // "1 len 4: 3 64 69 72 00 78".
            x_fill(ctx);
            assert_eq!(DragQueryFileA(ctx, h, 1, BUF, 4), 3);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, BUF, 5).unwrap(),
                &[0x64, 0x69, 0x72, 0x00, 0x78]
            );
            // "2: 1 'c'", "3: 0 78" (the buffer untouched).
            x_fill(ctx);
            assert_eq!(DragQueryFileA(ctx, h, 2, BUF, 64), 1);
            assert_eq!(ctx.memory.read_str(BUF), "c");
            x_fill(ctx);
            assert_eq!(DragQueryFileA(ctx, h, 3, BUF, 64), 0);
            assert_eq!(ctx.memory.read::<u8>(BUF), b'x');
            // "DragQueryFileW 0: 5 'a.txt'", "0 len 3: 2 'a.'", "W count: 3".
            assert_eq!(DragQueryFileW(ctx, h, 0, BUF, 64), 5);
            assert_eq!(
                String::from_utf16_lossy(&ctx.memory.read_wstr(BUF).into_vec()),
                "a.txt"
            );
            assert_eq!(DragQueryFileW(ctx, h, 0, BUF, 3), 2);
            assert_eq!(
                String::from_utf16_lossy(&ctx.memory.read_wstr(BUF).into_vec()),
                "a."
            );
            assert_eq!(DragQueryFileW(ctx, h, u32::MAX, 0, 0), 3);
            // DragFinish frees the block: the heap hands the same block out again (a moveable
            // HDROP's data block, not its handle).
            let block = crate::kernel32::GlobalLock(ctx, h);
            crate::kernel32::GlobalUnlock(ctx, h);
            DragFinish(ctx, h);
            let size = 20 + NAMES.len() as u32 * if wide { 2 } else { 1 };
            let again = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::empty(), size);
            assert_eq!(again, block, "DragFinish freed the HDROP");
            crate::kernel32::GlobalFree(ctx, crate::Ptr::new(again));
        }
        // "DragQueryFileA NULL: 0".
        assert_eq!(DragQueryFileA(ctx, 0, u32::MAX, 0, 0), 0);
    });
}

/// "exstyle before: 0", "accept: 0x10", "no accept: 0"; a handle that isn't a window is left
/// alone.
#[test]
fn drag_accept_files_as_wine() {
    in_own_process(
        concat!(module_path!(), "::drag_accept_files_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hwnd = 0x10014;
            let info = crate::user32::WndInfo {
                class: 0xc000,
                wndproc: 0x1234,
                unicode: false,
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
            crate::user32::state()
                .windows
                .borrow_mut()
                .windows
                .insert(hwnd, info);
            let w = HWND::from_raw(hwnd);
            let ex = |ctx: &mut Context| crate::user32::GetWindowLongA(ctx, w, GWL_EXSTYLE) & 0x10;
            assert_eq!(ex(ctx), 0);
            DragAcceptFiles(ctx, w, true);
            assert_eq!(ex(ctx), 0x10);
            DragAcceptFiles(ctx, w, false);
            assert_eq!(ex(ctx), 0);
            DragAcceptFiles(ctx, HWND::from_raw(0xdead), true);
        },
    );
}
