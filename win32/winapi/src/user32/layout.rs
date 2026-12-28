//! Structures a 64-bit program lays out differently from a 32-bit one (issue 3526). Offsets and
//! sizes: testdata/user32_64_layout.w64.wine.txt. A 32-bit caller's path is the Rust struct as
//! it is, after one test of the width.

use runtime::Context;

use crate::{POINT, Ptr};

use super::{HWND, MSG};

/// A message as the queue keeps it: MSG with the whole of a 64-bit program's wParam and lParam (a
/// 32-bit program's are zero-extended). MSG itself keeps 32-bit fields.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WideMsg {
    pub(crate) hwnd: HWND,
    pub(crate) message: u32,
    pub(crate) wParam: u64,
    pub(crate) lParam: u64,
    pub(crate) time: u32,
    pub(crate) pt: POINT,
}

impl From<MSG> for WideMsg {
    fn from(m: MSG) -> Self {
        WideMsg {
            hwnd: m.hwnd,
            message: m.message,
            wParam: m.wParam.into(),
            lParam: m.lParam.into(),
            time: m.time,
            pt: m.pt,
        }
    }
}

impl WideMsg {
    /// The low halves, as a 32-bit program's MSG.
    pub(crate) fn low(self) -> MSG {
        MSG {
            hwnd: self.hwnd,
            message: self.message,
            wParam: self.wParam as u32,
            lParam: self.lParam as u32,
            time: self.time,
            pt: self.pt,
        }
    }
}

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

/// The MSG at `at`; None if it isn't all the program's memory. The handle of a 64-bit MSG is cut to
/// its low half.
pub(crate) fn read_msg(ctx: &Context, at: u32) -> Option<WideMsg> {
    if !ctx.cpu.long_mode() {
        return Ptr::<MSG>::new(at).read(&ctx.memory).map(WideMsg::from);
    }
    let bytes = crate::guest::user_bytes(&ctx.memory, at, MSG64)?;
    let word = |offset: usize| {
        bytes
            .get(offset..)
            .and_then(|b| b.first_chunk::<4>())
            .map(|b| u32::from_le_bytes(*b))
    };
    let whole = |offset: usize| {
        bytes
            .get(offset..)
            .and_then(|b| b.first_chunk::<8>())
            .map(|b| u64::from_le_bytes(*b))
    };
    Some(WideMsg {
        hwnd: HWND::from_raw(word(0)?),
        message: word(8)?,
        wParam: whole(16)?,
        lParam: whole(24)?,
        time: word(32)?,
        pt: POINT {
            x: word(36)? as i32,
            y: word(40)? as i32,
        },
    })
}

/// Store `msg` at `at`; false, with nothing stored, if it isn't all the program's memory.
pub(crate) fn write_msg(ctx: &mut Context, at: u32, msg: impl Into<WideMsg>) -> bool {
    let msg: WideMsg = msg.into();
    if !ctx.cpu.long_mode() {
        return Ptr::<MSG>::new(at)
            .write(&mut ctx.memory, msg.low())
            .is_some();
    }
    let mut bytes = [0u8; MSG64];
    let mut put = |offset: usize, value: &[u8]| {
        for (d, s) in bytes.iter_mut().skip(offset).zip(value) {
            *d = *s;
        }
    };
    put(0, &crate::guest::handle64(msg.hwnd.to_raw()).to_le_bytes());
    put(8, &msg.message.to_le_bytes());
    put(16, &msg.wParam.to_le_bytes());
    put(24, &msg.lParam.to_le_bytes());
    put(32, &msg.time.to_le_bytes());
    put(36, &msg.pt.x.to_le_bytes());
    put(40, &msg.pt.y.to_le_bytes());
    crate::guest::write_user(&mut ctx.memory, at, &bytes)
}
