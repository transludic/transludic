//! SendMessageA to a window whose class RegisterClassA registered calls its window procedure and
//! returns what that returns, nested sends too. Expected values: Wine 12, deusex-web's
//! tools/wineprobe/user32_registerclass_send.c (popup: 13 calls a send with wParam 12).

use runtime::{Cont, ContFn, Context};
use std::cell::Cell;

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process, in_own_process_with_env},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const CLASS: u32 = 0x1_0100;
const WNDPROC: u32 = 0x50_0000;
const WM_USER: u32 = 0x400;

thread_local! {
    static SEEN: Cell<u32> = const { Cell::new(0) };
}

/// WM_USER: wParam plus the result of a send with one less, 1000 + lParam at 0.
fn wndproc(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let [hwnd, msg, w, l] = std::array::from_fn(|_| ctx.pop32());
    ctx.cpu.regs.eax = match (msg, w) {
        (WM_USER, _) => {
            SEEN.set(SEEN.get() + 1);
            match w {
                0 => 1000 + l,
                _ => w + SendMessageA(ctx, HWND::from_raw(hwnd), WM_USER, w - 1, l),
            }
        }
        _ => 1, // (WM_NCCREATE goes on)
    };
    ctx.indirect32(ret)
}

fn send() {
    let mut ctx = context_of(0x20_0000);
    let ctx = &mut ctx;
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    let blocks = crate::reserved::with_reserved(vec![(WNDPROC, wndproc as ContFn)]);
    ctx.blocks = Box::leak(blocks.into_boxed_slice());
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"sent\0");
    for i in 0..10 {
        ctx.memory.write::<u32>(CLASS + 4 * i, 0);
    }
    ctx.memory.write::<u32>(CLASS + 4, WNDPROC);
    ctx.memory.write::<u32>(CLASS + 36, NAME);
    RegisterClassA(ctx, Ptr::new(CLASS));
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(NAME),
        0x8000_0000, // WS_POPUP
        0,
        0,
        CW::from_abi(320),
        CW::from_abi(200),
        HWND::null(),
        0,
        0,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    assert_eq!(SendMessageA(ctx, h, WM_USER, 12, 5), 1000 + 5 + 78);
    assert_eq!(SEEN.get(), 13);
}

#[test]
#[ignore = "issue 3061: the single host window has no window procedure to send to"]
fn send_message_calls_the_window_procedure() {
    in_own_process(
        concat!(module_path!(), "::send_message_calls_the_window_procedure"),
        send,
    );
}

/// The same with every class's windows in the window table (THESEUS_CLASS_WINDOWS=1).
#[test]
fn send_message_calls_the_window_procedure_class_windows() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::send_message_calls_the_window_procedure_class_windows"
        ),
        &[("THESEUS_CLASS_WINDOWS", "1")],
        send,
    );
}
