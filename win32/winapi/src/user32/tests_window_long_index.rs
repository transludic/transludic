//! GetWindowLong/SetWindowLong of an offset outside the window's extra bytes (or an unknown
//! negative index): 0 with ERROR_INVALID_INDEX. Expected values ported from Wine's
//! dlls/user32/tests/static.c test_window_extra_data (403, 408: a static control's offset 0 from
//! the program) and Wine's dlls/win32u/window.c get_window_long (`!valid`: ERROR_INVALID_INDEX)
//! and server/window.c set_window_info (an offset < 0 or past extra_size - size:
//! ERROR_INVALID_INDEX).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP: u32 = 0x8000_0000;
const ERROR_INVALID_INDEX: u32 = 1413;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn create(ctx: &mut Context, class: u32) -> HWND {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// The call's result and last error, the error preset to 0xdeadbeef.
fn with_error(f: impl FnOnce() -> u32) -> (u32, u32) {
    crate::kernel32::set_last_error(0xdead_beef);
    let r = f();
    (r, crate::kernel32::last_error())
}

#[test]
fn window_long_outside_the_extra_bytes_is_an_invalid_index() {
    in_own_process(
        concat!(
            module_path!(),
            "::window_long_outside_the_extra_bytes_is_an_invalid_index"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            // A class with 4 extra window bytes.
            let name = STR + 0x400;
            crate::guest::write_bytes(&mut ctx.memory, name, b"LongIndexTest\0");
            let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 4, 0x40_0000, 0, 0, 0, 0, name, 0];
            ctx.memory.write(WCX, wcx);
            RegisterClassExA(ctx, WCX);
            let h = create(ctx, name);
            assert!(!h.is_null());

            // Inside: set and read back, no error.
            assert_eq!(
                with_error(|| SetWindowLongA(ctx, h, 0, 7)),
                (0, 0xdead_beef)
            );
            assert_eq!(with_error(|| GetWindowLongA(ctx, h, 0)), (7, 0xdead_beef));
            // Past the end, part-way past it, and an unknown negative index.
            for i in [4, 2, -100] {
                assert_eq!(
                    with_error(|| GetWindowLongA(ctx, h, i)),
                    (0, ERROR_INVALID_INDEX),
                    "GetWindowLongA({i})"
                );
                assert_eq!(
                    with_error(|| SetWindowLongA(ctx, h, i, 1)),
                    (0, ERROR_INVALID_INDEX),
                    "SetWindowLongA({i})"
                );
                assert_eq!(
                    with_error(|| SetWindowLongW(ctx, h, i, 1)),
                    (0, ERROR_INVALID_INDEX),
                    "SetWindowLongW({i})"
                );
            }
            assert_eq!(with_error(|| GetWindowLongA(ctx, h, 0)), (7, 0xdead_beef));

            // static.c:403/408: the program can't reach a static control's offset 0.
            let st = STR + 0x500;
            crate::guest::write_bytes(&mut ctx.memory, st, b"static\0");
            let s = create(ctx, st);
            assert!(!s.is_null());
            assert_eq!(
                with_error(|| GetWindowLongA(ctx, s, 0)),
                (0, ERROR_INVALID_INDEX)
            );
            assert_eq!(
                with_error(|| SetWindowLongA(ctx, s, 0, 1)),
                (0, ERROR_INVALID_INDEX)
            );
        },
    );
}
