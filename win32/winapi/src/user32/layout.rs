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

/// A CREATESTRUCT's fields in its order, each as wide as the program has it: lpCreateParams,
/// hInstance, hMenu, hwndParent, cy, cx, y, x, style, lpszName, lpszClass, dwExStyle.
pub(crate) type CreateStruct = [u64; 12];

/// Each field's offset in a 64-bit program's CREATESTRUCT, and whether it is 8 bytes there.
const CREATESTRUCT64: [(usize, bool); 12] = [
    (0, true),
    (8, true),
    (16, true),
    (24, true),
    (32, false),
    (36, false),
    (40, false),
    (44, false),
    (48, false),
    (56, true),
    (64, true),
    (72, false),
];

/// sizeof(CREATESTRUCT).
pub(crate) fn createstruct_size(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 80 } else { 48 }
}

/// Field `i`'s offset and whether it is 8 bytes, for the running program.
fn createstruct_field(long_mode: bool, i: usize) -> (usize, bool) {
    if long_mode {
        CREATESTRUCT64.get(i).copied().unwrap_or((0, false))
    } else {
        (i.saturating_mul(4), false)
    }
}

/// Store a CREATESTRUCT at `at`; false, with nothing stored, if it isn't all guest memory.
pub(crate) fn write_createstruct(ctx: &mut Context, at: u32, cs: &CreateStruct) -> bool {
    let long_mode = ctx.cpu.long_mode();
    let mut bytes = vec![0u8; createstruct_size(ctx) as usize];
    for (i, value) in cs.iter().enumerate() {
        let (offset, whole) = createstruct_field(long_mode, i);
        let len = if whole { 8 } else { 4 };
        for (d, s) in bytes
            .iter_mut()
            .skip(offset)
            .take(len)
            .zip(value.to_le_bytes())
        {
            *d = s;
        }
    }
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes)
}

thread_local! {
    /// Where the 32-bit copy of a 64-bit program's CREATESTRUCT is while a built-in control's
    /// procedure has it (0: none), so a DefWindowProc it passes the copy to reads it as such.
    static NARROW_CREATESTRUCT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Set where the 32-bit copy is; the place set before.
pub(crate) fn set_narrow_createstruct(at: u32) -> u32 {
    NARROW_CREATESTRUCT.replace(at)
}

/// The CREATESTRUCT at `at`; None if it isn't all the program's memory.
pub(crate) fn read_createstruct(ctx: &Context, at: u32) -> Option<CreateStruct> {
    let narrow = at != 0 && NARROW_CREATESTRUCT.get() == at;
    let long_mode = ctx.cpu.long_mode() && !narrow;
    let size = if long_mode { 80 } else { 48 };
    let bytes = crate::guest::user_bytes(&ctx.memory, at, size)?;
    let mut cs = [0; 12];
    for (i, value) in cs.iter_mut().enumerate() {
        let (offset, whole) = createstruct_field(long_mode, i);
        *value = field(bytes, offset, whole)?;
    }
    Some(cs)
}

/// The 4 or 8 bytes of `bytes` at `offset`.
fn field(bytes: &[u8], offset: usize, whole: bool) -> Option<u64> {
    let from = bytes.get(offset..)?;
    if whole {
        from.first_chunk::<8>().map(|b| u64::from_le_bytes(*b))
    } else {
        from.first_chunk::<4>()
            .map(|b| u64::from(u32::from_le_bytes(*b)))
    }
}

/// A 64-bit program's WNDCLASSEX by the 32-bit one's field numbers (cbSize, style, lpfnWndProc,
/// cbClsExtra, cbWndExtra, hInstance, hIcon, hCursor, hbrBackground, lpszMenuName,
/// lpszClassName, hIconSm): each one's offset and whether it is 8 bytes. A WNDCLASS is fields
/// 1 to 10, `style` at 0 and the others where a WNDCLASSEX has them.
const WNDCLASSEX64: [(usize, bool); 12] = [
    (0, false),
    (4, false),
    (8, true),
    (16, false),
    (20, false),
    (24, true),
    (32, true),
    (40, true),
    (48, true),
    (56, true),
    (64, true),
    (72, true),
];

/// Where field `i` is: in a WNDCLASSEX (`ex`) or a WNDCLASS.
fn wndclass_field(ex: bool, i: usize) -> (usize, bool) {
    if i == 1 && !ex {
        return (0, false);
    }
    WNDCLASSEX64.get(i).copied().unwrap_or((0, false))
}

/// A 64-bit program's WNDCLASSEX (`ex`) or WNDCLASS at `at` as a 32-bit WNDCLASSEX's fields; a
/// WNDCLASS has cbSize 48 and no small icon, a WNDCLASSEX has cbSize 48 for 80 and 0 for
/// anything else. None: not the program's memory, or a pointer or handle above 4 GB, which
/// isn't one of its own.
pub(crate) fn read_wndclass64(ctx: &Context, at: u32, ex: bool) -> Option<[u32; 12]> {
    let bytes = crate::guest::user_bytes(&ctx.memory, at, if ex { 80 } else { 72 })?;
    let mut out = [0u32; 12];
    let fields = if ex { 0..12 } else { 1..11 };
    for (i, value) in out.iter_mut().enumerate() {
        if !fields.contains(&i) {
            continue;
        }
        let (offset, whole) = wndclass_field(ex, i);
        let v = field(bytes, offset, whole)?;
        let Ok(v) = u32::try_from(v) else {
            log::warn!("WNDCLASS: a pointer or handle of {v:#x} isn't the program's");
            return None;
        };
        *value = v;
    }
    let cb = if !ex || out.first() == Some(&80) {
        48
    } else {
        0
    };
    if let Some(first) = out.first_mut() {
        *first = cb;
    }
    Some(out)
}

/// Store a 32-bit WNDCLASSEX's fields as a 64-bit program's WNDCLASSEX (`ex`, all but cbSize,
/// which stays as the program set it) or WNDCLASS at `at`; false if a field isn't guest memory.
pub(crate) fn write_wndclass64(ctx: &mut Context, at: u32, fields: &[u32; 12], ex: bool) -> bool {
    let last = if ex { 12 } else { 11 };
    for (i, &value) in fields.iter().enumerate().take(last).skip(1) {
        let (offset, whole) = wndclass_field(ex, i);
        let bytes = u64::from(value).to_le_bytes();
        let Some(bytes) = bytes.get(..if whole { 8 } else { 4 }) else {
            return false;
        };
        let to = at.wrapping_add(offset as u32);
        if !crate::guest::write_user(&mut ctx.memory, to, bytes) {
            return false;
        }
    }
    true
}
