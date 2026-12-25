//! Unit tests for extended clipboard APIs (sequence numbers, format names, viewers, listeners).

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_POPUP: u32 = 0x8000_0000;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

#[test]
fn clipboard_counts_seq_priority_and_names() {
    in_own_process(
        concat!(module_path!(), "::clipboard_counts_seq_priority_and_names"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            write_cstr(ctx, 0x1_0000, b"static");
            let wnd = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0000),
                Ptr::new(0),
                WS_POPUP,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!wnd.is_null());

            let seq0 = GetClipboardSequenceNumber(ctx);
            assert!(GetOpenClipboardWindow(ctx).is_null());
            assert!(OpenClipboard(ctx, wnd));
            assert_eq!(GetOpenClipboardWindow(ctx), wnd);

            assert!(EmptyClipboard(ctx));
            let seq1 = GetClipboardSequenceNumber(ctx);
            assert!(seq1 > seq0);
            assert_eq!(CountClipboardFormats(ctx), 0);

            // Register W format and read back via GetClipboardFormatNameA/W.
            let name_w: Vec<u8> = "CustomClipFmt\0"
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, 0x1_0100, &name_w);
            let fmt = RegisterClipboardFormatW(ctx, 0x1_0100);
            assert!(fmt >= 0xc000);

            let len_a = GetClipboardFormatNameA(ctx, fmt, 0x1_0200, 64);
            assert_eq!(len_a, 13);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, 0x1_0200, 13).unwrap(),
                b"CustomClipFmt"
            );
            let len_w = GetClipboardFormatNameW(ctx, fmt, 0x1_0300, 64);
            assert_eq!(len_w, 13);
            // Builtin format < 0xc000 has no registered name.
            assert_eq!(GetClipboardFormatNameA(ctx, 1, 0x1_0200, 64), 0);

            // SetClipboardData increments count & sequence; GetPriorityClipboardFormat & GetUpdatedClipboardFormats see it.
            assert_eq!(SetClipboardData(ctx, fmt, 0x1234), 0x1234);
            assert_eq!(CountClipboardFormats(ctx), 1);
            assert!(GetClipboardSequenceNumber(ctx) > seq1);

            ctx.memory.write::<u32>(0x1_0400, 1); // CF_TEXT
            ctx.memory.write::<u32>(0x1_0404, fmt);
            assert_eq!(GetPriorityClipboardFormat(ctx, 0x1_0400, 2), fmt as i32);

            let out_cnt = 0x1_0500;
            let out_buf = 0x1_0510;
            assert!(GetUpdatedClipboardFormats(ctx, out_buf, 4, out_cnt));
            assert_eq!(ctx.memory.read::<u32>(out_cnt), 1);
            assert_eq!(ctx.memory.read::<u32>(out_buf), fmt);

            assert!(CloseClipboard(ctx));
            assert!(GetOpenClipboardWindow(ctx).is_null());

            // Viewer & listener registration
            assert!(GetClipboardViewer(ctx).is_null());
            assert!(SetClipboardViewer(ctx, wnd).is_null());
            assert_eq!(GetClipboardViewer(ctx), wnd);
            assert!(ChangeClipboardChain(ctx, wnd, HWND::null()));
            assert!(GetClipboardViewer(ctx).is_null());

            assert!(AddClipboardFormatListener(ctx, wnd));
            assert!(!AddClipboardFormatListener(ctx, wnd)); // duplicate rejected
            assert!(RemoveClipboardFormatListener(ctx, wnd));
            assert!(!RemoveClipboardFormatListener(ctx, wnd)); // already removed

            DestroyWindow(ctx, wnd);
        },
    );
}
