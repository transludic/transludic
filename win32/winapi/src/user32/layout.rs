//! Structures a 64-bit program lays out differently from a 32-bit one (issue 3526). Offsets and
//! sizes: testdata/user32_64_layout.w64.wine.txt. A 32-bit caller's path is the Rust struct as
//! it is, after one test of the width.

use runtime::Context;

use crate::{POINT, Ptr};

use super::{HWND, MSG};

const WM_TIMER: u32 = 0x0113;
/// sizeof(MSG) for a 64-bit program; its fields are hwnd at 0, message at 8, wParam at 16,
/// lParam at 24, time at 32 and pt at 36.
const MSG64: usize = 48;

pub(crate) fn msg_size(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() {
        MSG64 as u32
    } else {
        std::mem::size_of::<MSG>() as u32
    }
}

/// Whether a whole MSG at `at` is the program's memory.
pub(crate) fn msg_valid(ctx: &Context, at: u32) -> bool {
    if !ctx.cpu.long_mode() {
        return Ptr::<MSG>::new(at).valid(&ctx.memory);
    }
    crate::guest::user_bytes(&ctx.memory, at, MSG64).is_some()
}

/// The MSG at `at`; None if it isn't all the program's memory. The handle, wParam and lParam of
/// a 64-bit MSG are cut to their low halves.
pub(crate) fn read_msg(ctx: &Context, at: u32) -> Option<MSG> {
    if !ctx.cpu.long_mode() {
        return Ptr::<MSG>::new(at).read(&ctx.memory);
    }
    let bytes = crate::guest::user_bytes(&ctx.memory, at, MSG64)?;
    let word = |offset: usize| {
        bytes
            .get(offset..)
            .and_then(|b| b.first_chunk::<4>())
            .map(|b| u32::from_le_bytes(*b))
    };
    Some(MSG {
        hwnd: HWND::from_raw(word(0)?),
        message: word(8)?,
        wParam: word(16)?,
        lParam: word(24)?,
        time: word(32)?,
        pt: POINT {
            x: word(36)? as i32,
            y: word(40)? as i32,
        },
    })
}

/// Store `msg` at `at`; false, with nothing stored, if it isn't all the program's memory.
pub(crate) fn write_msg(ctx: &mut Context, at: u32, msg: MSG) -> bool {
    if !ctx.cpu.long_mode() {
        return Ptr::<MSG>::new(at).write(&mut ctx.memory, msg).is_some();
    }
    crate::faked::faked!(
        "user32",
        "a 64-bit program's MSG: wParam and lParam are the low 32 bits of what was posted (by it or by another process)"
    );
    // A handle is sign- or zero-extended by its kind, and so is a WM_TIMER's id (recorded:
    // "settimer.minus1" in testdata/user32_64_values.w64.wine.txt); everything else the system
    // puts in a message is a DWORD, zero-extended (MAKEWPARAM, MAKELPARAM).
    let wparam = if msg.message == WM_TIMER {
        msg.wParam as i32 as i64 as u64
    } else {
        u64::from(msg.wParam)
    };
    let mut bytes = [0u8; MSG64];
    let mut put = |offset: usize, value: &[u8]| {
        for (d, s) in bytes.iter_mut().skip(offset).zip(value) {
            *d = *s;
        }
    };
    put(0, &crate::guest::handle64(msg.hwnd.to_raw()).to_le_bytes());
    put(8, &msg.message.to_le_bytes());
    put(16, &wparam.to_le_bytes());
    put(24, &u64::from(msg.lParam).to_le_bytes());
    put(32, &msg.time.to_le_bytes());
    put(36, &msg.pt.x.to_le_bytes());
    put(40, &msg.pt.y.to_le_bytes());
    crate::guest::write_user(&mut ctx.memory, at, &bytes)
}
