//! Unit tests covering independent code review findings on gconf/user32.

use crate::{
    FromABIParam, HANDLE, Ptr, RECT, gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const HWND_MESSAGE: u32 = (-3i32) as u32;
const HWND_BROADCAST: u32 = 0xffff;

const WM_CLOSE: u32 = 0x0010;
const WM_SETFONT: u32 = 0x0030;
const WM_GETFONT: u32 = 0x0031;
const WM_NCCREATE: u32 = 0x0081;
const WM_PRINTCLIENT: u32 = 0x0318;
const WM_APP: u32 = 0x8000;

const LB_ADDSTRING: u32 = 0x0180;
const LB_SETCURSEL: u32 = 0x0186;
const LB_GETCOUNT: u32 = 0x018b;
const DDL_POSTMSGS: u32 = 0x2000;
const DDL_DRIVES: u32 = 0x4000;

const IMAGE_CURSOR: u32 = 2;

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
fn review_sysparams_drag_i32_min_and_cymaximized() {
    in_own_process(
        concat!(
            module_path!(),
            "::review_sysparams_drag_i32_min_and_cymaximized"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Blocker 1: i32::MIN must not panic on abs().
            assert!(SystemParametersInfoA(ctx, 76, 0x8000_0000, 0, 0));
            assert!(SystemParametersInfoA(ctx, 77, 0x8000_0000, 0, 0));
            assert_eq!(GetSystemMetrics(ctx, 68), i32::MAX);
            assert_eq!(GetSystemMetrics(ctx, 69), i32::MAX);

            // Nit 6: SM_CYMAXIMIZED tracks live SM_CYFRAME, and bad trailing iPaddedBorderWidth fails.
            let base_cymax = GetSystemMetrics(ctx, 62);
            let ncm = 0x1_0000;
            ctx.memory.write::<u32>(ncm, 340);
            assert!(SystemParametersInfoA(ctx, 41, 340, ncm, 0));
            ctx.memory.write::<i32>(ncm + 4, 3); // iBorderWidth 1 -> 3 (+2 on SM_CYFRAME -> +4 on SM_CYMAXIMIZED)
            assert!(SystemParametersInfoA(ctx, 42, 340, ncm, 0));
            assert_eq!(GetSystemMetrics(ctx, 62), base_cymax + 4);
        },
    );
}

#[test]
fn review_clipboard_format_name_a_cp1252_and_bad_ptr() {
    in_own_process(
        concat!(
            module_path!(),
            "::review_clipboard_format_name_a_cp1252_and_bad_ptr"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Register "café" (U+00E9 -> 0xe9 in CP1252).
            let name_w: Vec<u8> = "caf\u{00e9}\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, 0x1_0000, &name_w);
            let fmt = RegisterClipboardFormatW(ctx, 0x1_0000);
            assert!(fmt >= 0xc000);

            let out = 0x1_0100;
            assert_eq!(GetClipboardFormatNameA(ctx, fmt, out, 16), 4);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, out, 5).unwrap(),
                b"caf\xe9\0"
            );

            // Unmapped guest pointer fails cleanly instead of panicking on NUL write.
            assert_eq!(GetClipboardFormatNameA(ctx, fmt, 0xf000_0000, 16), 0);
        },
    );
}

#[test]
fn review_stdctrl_bad_nccreate_nested_close_and_clip_preserve() {
    in_own_process(
        concat!(
            module_path!(),
            "::review_stdctrl_bad_nccreate_nested_close_and_clip_preserve"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            write_cstr(ctx, 0x1_0000, b"static");
            let st = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0000),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!st.is_null());

            // Blocker 3: bad lParam in WM_NCCREATE returns 0 cleanly without panicking.
            assert_eq!(SendMessageA(ctx, st, WM_NCCREATE, 0, 0xf000_0000), 0);

            // Nit 7: WM_PRINTCLIENT preserves a pre-existing clip region on the caller's HDC.
            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let clip = gdi32::CreateRectRgn(ctx, 2, 3, 10, 11);
            gdi32::SelectClipRgn(ctx, hdc, clip);
            SendMessageA(ctx, st, WM_PRINTCLIENT, hdc.to_raw(), 0);
            let got = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
            assert_eq!(gdi32::GetClipRgn(ctx, hdc, got), 1);
            let rptr = 0x1_0200;
            gdi32::GetRgnBox(ctx, got, Ptr::new(rptr));
            assert_eq!(
                ctx.memory.read::<RECT>(rptr),
                RECT {
                    left: 2,
                    top: 3,
                    right: 10,
                    bottom: 11,
                }
            );
            gdi32::DeleteObject(ctx, clip);
            gdi32::DeleteObject(ctx, got);
            gdi32::DeleteDC(ctx, hdc);

            // Blocker 4: WM_CLOSE -> DefWindowProc -> DestroyWindow -> WM_NCDESTROY runs
            // static_proc cleanly (no IN_STDCTRL_DEF guard blocking nested dispatch).
            SendMessageA(ctx, st, WM_SETFONT, 0x1234, 0);
            assert_eq!(SendMessageA(ctx, st, WM_GETFONT, 0, 0), 0x1234);
            SendMessageA(ctx, st, WM_CLOSE, 0, 0);
            assert!(!IsWindow(ctx, st));
        },
    );
}

#[test]
fn review_dlgdir_safety_long_item_empty_spec_and_postmsgs() {
    in_own_process(
        concat!(
            module_path!(),
            "::review_dlgdir_safety_long_item_empty_spec_and_postmsgs"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            write_cstr(ctx, 0x1_0000, b"#32770");
            write_cstr(ctx, 0x1_0020, b"LISTBOX");
            let dlg = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0000),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(200),
                CW::from_abi(200),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let lb = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0020),
                Ptr::new(0),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                CW::from_abi(100),
                CW::from_abi(100),
                dlg,
                77,
                0x40_0000,
                Ptr::new(0),
            );

            // Blocker 7a: unreadable spec_ptr fails cleanly instead of acting like "*".
            assert_eq!(DlgDirListA(ctx, dlg, 0xf000_0000, 77, 0, DDL_DRIVES), 0);

            // Blocker 7b: empty "" in a 1-byte buffer does not overwrite byte 1 with '*'.
            let empty_spec = 0x1_0100;
            ctx.memory.write::<u8>(empty_spec, 0);
            ctx.memory.write::<u8>(empty_spec + 1, 0xCC);
            assert_eq!(DlgDirListA(ctx, dlg, empty_spec, 77, 0, DDL_DRIVES), 1);
            assert_eq!(ctx.memory.read::<u8>(empty_spec), 0);
            assert_eq!(ctx.memory.read::<u8>(empty_spec + 1), 0xCC);

            // Blocker 5: DDL_POSTMSGS safely populates without dangling stack pointer.
            let spec = 0x1_0120;
            write_cstr(ctx, spec, b"*.bin");
            assert_eq!(
                DlgDirListA(ctx, dlg, spec, 77, 0, DDL_POSTMSGS | DDL_DRIVES),
                1
            );
            assert!(SendMessageA(ctx, lb, LB_GETCOUNT, 0, 0) >= 1);

            // Blocker 6: DlgDirSelectExA handles items > 1024 chars without stack overflow.
            let long_item_addr = 0x2_0000;
            let mut long_name = vec![b'a'; 2500];
            long_name.extend_from_slice(b".txt\0");
            crate::guest::write_bytes(&mut ctx.memory, long_item_addr, &long_name);
            let idx = SendMessageA(ctx, lb, LB_ADDSTRING, 0, long_item_addr);
            SendMessageA(ctx, lb, LB_SETCURSEL, idx, 0);
            let out = 0x2_2000;
            assert!(!DlgDirSelectExA(ctx, dlg, out, 3000, 77));
            assert_eq!(crate::guest::bytes(&ctx.memory, out, 4).unwrap(), b"aaaa");
            assert_eq!(
                crate::guest::bytes(&ctx.memory, out + 2500, 5).unwrap(),
                b".txt\0"
            );

            DestroyWindow(ctx, dlg);
        },
    );
}

#[test]
fn review_nits_broadcast_keyname_dmsize_and_cursor_copy() {
    in_own_process(
        concat!(
            module_path!(),
            "::review_nits_broadcast_keyname_dmsize_and_cursor_copy"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Nit 1: HWND_BROADCAST must skip HWND_MESSAGE windows.
            write_cstr(ctx, 0x1_0000, b"static");
            let msg_only = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0000),
                Ptr::new(0),
                WS_POPUP,
                0,
                0,
                CW::from_abi(10),
                CW::from_abi(10),
                HWND::from_raw(HWND_MESSAGE),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!msg_only.is_null());
            assert!(PostMessageA(
                ctx,
                HWND::from_raw(HWND_BROADCAST),
                WM_APP,
                0,
                0
            ));
            let msg_buf = 0x1_0100;
            assert!(!PeekMessageA(
                ctx,
                Ptr::new(msg_buf),
                msg_only,
                WM_APP,
                WM_APP,
                1
            ));
            DestroyWindow(ctx, msg_only);

            // Nit 2: dont_care folds modifier keys (Right Ctrl/Alt/Shift) but keeps Up/Home/Delete.
            let buf = 0x1_0200;
            let dont_care = 1 << 25;
            let ext = 1 << 24;
            assert_eq!(
                GetKeyNameTextA(ctx, (0x1d << 16) | ext | dont_care, buf, 32),
                4
            );
            assert_eq!(crate::guest::bytes(&ctx.memory, buf, 5).unwrap(), b"Ctrl\0");
            assert_eq!(
                GetKeyNameTextA(ctx, (0x38 << 16) | ext | dont_care, buf, 32),
                3
            );
            assert_eq!(crate::guest::bytes(&ctx.memory, buf, 4).unwrap(), b"Alt\0");
            assert_eq!(
                GetKeyNameTextA(ctx, (0x48 << 16) | ext | dont_care, buf, 32),
                2
            );
            assert_eq!(crate::guest::bytes(&ctx.memory, buf, 3).unwrap(), b"Up\0");

            // Nit 3: EnumDisplaySettingsExA with dmSize=41 must not write past byte 41.
            let dm = 0x1_0300;
            ctx.memory.write::<[u8; 64]>(dm, [0xCC; 64]);
            ctx.memory.write::<u16>(dm + 36, 41);
            assert!(EnumDisplaySettingsExA(ctx, 0, u32::MAX, dm, 0));
            assert_eq!(ctx.memory.read::<u8>(dm + 40), 0x20 | 0x80);
            assert_eq!(ctx.memory.read::<u8>(dm + 41), 0xCC);
            assert_eq!(ctx.memory.read::<u8>(dm + 42), 0xCC);
            assert_eq!(ctx.memory.read::<u8>(dm + 43), 0xCC);

            // Nit 4: CopyImage(IMAGE_CURSOR) on stand-in cursor produces a cursor (fIcon == 0).
            let cur = LoadCursorW(ctx, 0, Ptr::new(32512));
            let copy = CopyImage(ctx, cur, IMAGE_CURSOR, 16, 16, 0);
            assert_ne!(copy, 0);
            let info = 0x1_0400;
            assert!(GetIconInfo(ctx, copy, info));
            assert_eq!(ctx.memory.read::<u32>(info), 0); // fIcon == FALSE (cursor)
            let mask = ctx.memory.read::<u32>(info + 12);
            if mask != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(mask));
            }
            DestroyCursor(ctx, copy);
        },
    );
}
