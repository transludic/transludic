//! The input method manager: there are no input methods, so no input contexts.

use runtime::Context;

/// Unreal detaches the IME from its viewport window (returns the previous context: none).
#[win32_derive::dllexport]
pub fn ImmAssociateContext(_ctx: &mut Context, _hWnd: u32, _hIMC: u32) -> u32 {
    0
}
