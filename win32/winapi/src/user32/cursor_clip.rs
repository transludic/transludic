//! ClipCursor / GetClipCursor: the cursor's clip rect.

use runtime::Context;

use crate::{Ptr, RECT};

/// (Red: as before, ClipCursor ignores the rect.)
#[win32_derive::dllexport]
pub fn ClipCursor(_ctx: &mut Context, _lpRect: Ptr<RECT>) -> bool {
    true
}

/// (Red: as before, unimplemented.)
#[win32_derive::dllexport]
pub fn GetClipCursor(_ctx: &mut Context, _lpRect: Ptr<RECT>) -> bool {
    false
}
