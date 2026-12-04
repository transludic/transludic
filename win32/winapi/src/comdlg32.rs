//! Common dialogs: none are shown, as if the user cancelled.

use runtime::Context;

#[win32_derive::dllexport]
pub fn ChooseColorA(_ctx: &mut Context, _lpcc: u32) -> bool {
    false
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn GetSaveFileNameA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetSaveFileNameA", 0x0u32, a0)
}
