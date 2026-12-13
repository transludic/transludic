//! A window whose procedure is the builtin DefWindowProcA/W (a predefined class such as "edit"
//! gets the program's DefWindowProcW): SendMessageA/W, DispatchMessage and CallWindowProc reach
//! it as the message's kind. Wine: the class procedure is a builtin winproc with both
//! procedures (dlls/win32u/class.c builtin_classes, dlls/user32/winproc.c), so SendMessageA's
//! text is ANSI there and WM_GETTEXT writes at most wParam bytes (issue 1422: Wine's edit.c
//! test_EM_GETHANDLE got UTF-16 written into its 42-byte stack buffer and crashed on return).

use runtime::{ContFn, Context};

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const BUF: u32 = 0x1_0400;
const IMPORTED_W: u32 = 0x50_0000;
const IMPORTED_A: u32 = 0x50_0010;
const WM_SETTEXT: u32 = 0x000c;
const WM_GETTEXT: u32 = 0x000d;
const WM_GETTEXTLENGTH: u32 = 0x000e;

/// A program importing DefWindowProcA and W (Wine's user32 tests do).
fn ctx() -> Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    let mut t = ctx.blocks.to_vec();
    t.push((IMPORTED_W, DefWindowProcW_stdcall as ContFn));
    t.push((IMPORTED_A, DefWindowProcA_stdcall as ContFn));
    ctx.blocks = Box::leak(crate::reserved::with_reserved(t).into_boxed_slice());
    ctx
}

fn edit(ctx: &mut Context) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, STR + 0x100, b"edit\0");
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR + 0x100),
        Ptr::new(0),
        0x0000_0004, // ES_MULTILINE
        0,
        0,
        CW::from_abi(300),
        CW::from_abi(300),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// Wine's edit.c test_EM_GETHANDLE, its first lines: WM_SETTEXT of an ANSI string through
/// SendMessageA, then its length (15) and WM_GETTEXT into a 42-byte buffer (15, the string, and
/// nothing written past the terminator).
#[test]
fn send_message_a_to_def_window_proc_w() {
    in_own_process(
        concat!(module_path!(), "::send_message_a_to_def_window_proc_w"),
        || {
            let mut ctx = ctx();
            let ctx = &mut ctx;
            let h = edit(ctx);
            let s = b"1111+1111+1111#\0";
            crate::guest::write_bytes(&mut ctx.memory, STR, s);
            assert_eq!(SendMessageA(ctx, h, WM_SETTEXT, 0, STR), 1);
            assert_eq!(SendMessageA(ctx, h, WM_GETTEXTLENGTH, 0, 0), 15);
            crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 96]);
            assert_eq!(SendMessageA(ctx, h, WM_GETTEXT, 42, BUF), 15);
            let got: Vec<u8> = (0..96).map(|i| ctx.memory.read::<u8>(BUF + i)).collect();
            assert_eq!(&got[..16], s);
            assert!(
                got[16..].iter().all(|&b| b == 0xcc),
                "written past the text: {got:x?}"
            );
            // And W: the same text, wide.
            assert_eq!(SendMessageW(ctx, h, WM_GETTEXTLENGTH, 0, 0), 15);
            crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 96]);
            assert_eq!(SendMessageW(ctx, h, WM_GETTEXT, 42, BUF), 15);
            let got: Vec<u16> = (0..16)
                .map(|i| ctx.memory.read::<u16>(BUF + 2 * i))
                .collect();
            let want: Vec<u16> = s.iter().map(|&b| b as u16).collect();
            assert_eq!(got, want);
        },
    );
}
