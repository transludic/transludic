//! Without the `interp` feature: no interpreter; dispatch panics on untranslated code.

use crate::Context;

pub fn interp_enabled() -> bool {
    false
}

#[inline(always)]
pub fn accepts(_: &Context, _: u32) -> bool {
    false
}

#[inline(always)]
pub fn try_run(_: &mut Context, _: u32) -> Option<u32> {
    None
}

pub fn set_heap_code(_: bool) {}
