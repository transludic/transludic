//! Common dialogs: none are shown, as if the user cancelled.

use runtime::Context;

#[win32_derive::dllexport]
pub fn ChooseColorA(_ctx: &mut Context, _lpcc: u32) -> bool {
    false
}
