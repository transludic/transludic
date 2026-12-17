//! GetRawInputBuffer. Expected values ported from Wine's dlls/user32/tests/input.c
//! test_GetRawInputBuffer (attribution only; 32-bit, so sizeof(RAWINPUT) of a mouse event is
//! 16 + 24): argument errors, an empty queue, a buffer too small (filled and emptied anyway,
//! -1), one exactly big enough plus one byte, and GetMessageTime following what was taken.

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const DEVS: u32 = 0x1_0000;
const SIZE: u32 = 0x1_0100;
const BUF: u32 = 0x1_1000;
const BUF_SIZE: u32 = 16 * 40;
const RAWINPUT_SIZE: u32 = 40;
const MOUSEEVENTF_MOVE: u32 = 1;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    super::rawinput::reset();
    ctx
}

fn buffer(ctx: &mut Context, data: u32, size: u32, header: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(SIZE, size);
    let got = GetRawInputBuffer(ctx, data, SIZE, header);
    (got, ctx.memory.read::<u32>(SIZE))
}

fn last_error(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

/// RAWINPUT number `i` in BUF (each 40 bytes, DWORD-aligned): dwType, wParam, lLastX.
fn rawinput(ctx: &Context, i: u32) -> (u32, u32, i32) {
    let at = BUF + i * RAWINPUT_SIZE;
    let h = ctx.memory.read::<[u32; 4]>(at);
    (h[0], h[3], ctx.memory.read::<i32>(at + 16 + 12))
}

#[test]
fn get_raw_input_buffer() {
    in_own_process(concat!(module_path!(), "::get_raw_input_buffer"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        create_host_window("rib", 100, 100);
        // (The host window starts invalid: validated, or WM_PAINT comes back forever.)
        ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
        assert!(SetCursorPos(ctx, 50, 50));
        ctx.memory.write::<u32>(DEVS, 1 | 2 << 16); // HID generic mouse
        ctx.memory.write::<u32>(DEVS + 4, 0);
        ctx.memory.write::<u32>(DEVS + 8, 0);
        assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));

        // Argument errors: no size, header sizes other than sizeof(RAWINPUTHEADER).
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(GetRawInputBuffer(ctx, 0, 0, 16), u32::MAX);
        assert_eq!(last_error(ctx), 87);
        for header in [0, 17, 24] {
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(buffer(ctx, BUF, BUF_SIZE, header).0, u32::MAX);
            assert_eq!(last_error(ctx), 87);
        }

        // No input.
        let t1 = GetMessageTime(ctx);
        assert_eq!(buffer(ctx, 0, BUF_SIZE, 16), (0, 0));
        assert_eq!(buffer(ctx, BUF, 0, 16), (0, 0));
        assert_eq!(buffer(ctx, BUF, BUF_SIZE, 16), (0, 0));

        // One move: its size; a zero size is too small and takes nothing.
        mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 0, 0, 0xdeadbeef);
        assert_eq!(GetMessageTime(ctx), t1);
        assert_eq!(buffer(ctx, 0, BUF_SIZE, 16), (0, RAWINPUT_SIZE));
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(buffer(ctx, BUF, 0, 16), (u32::MAX, RAWINPUT_SIZE));
        assert_eq!(last_error(ctx), 122);
        assert_eq!(GetMessageTime(ctx), t1);
        // Exactly sizeof(RAWINPUT): an error, but the buffer is filled and emptied.
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(
            buffer(ctx, BUF, RAWINPUT_SIZE, 16),
            (u32::MAX, RAWINPUT_SIZE)
        );
        assert_eq!(last_error(ctx), 122);
        assert_eq!(rawinput(ctx, 0), (0, 0, 5));
        assert_eq!(buffer(ctx, 0, BUF_SIZE, 16), (0, 0));

        // sizeof(RAWINPUT) + 1 succeeds and leaves the size as given.
        mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 0, 0, 0xfeedcafe);
        ctx.memory.write::<[u32; 10]>(BUF, [0; 10]);
        assert_eq!(
            buffer(ctx, BUF, RAWINPUT_SIZE + 1, 16),
            (1, RAWINPUT_SIZE + 1)
        );
        assert_eq!(rawinput(ctx, 0), (0, 0, 5));
        assert_eq!(buffer(ctx, 0, BUF_SIZE, 16), (0, 0));

        // Two moves in a big buffer: both, in order; nothing left for GetMessage.
        mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 0, 0, 0);
        mouse_event(ctx, MOUSEEVENTF_MOVE, 7, 0, 0, 0);
        assert_eq!(buffer(ctx, BUF, BUF_SIZE, 16), (2, BUF_SIZE));
        assert_eq!(rawinput(ctx, 0), (0, 0, 5));
        assert_eq!(rawinput(ctx, 1), (0, 0, 7));
        const MSG: u32 = 0x1_0200;
        let mut inputs = 0;
        while PeekMessageA(ctx, Ptr::new(MSG), HWND::null(), 0, 0, 1) {
            inputs += (ctx.memory.read::<u32>(MSG + 4) == 0xff) as u32;
        }
        assert_eq!(inputs, 0);
    });
}
