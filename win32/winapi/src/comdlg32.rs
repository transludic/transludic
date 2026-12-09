//! Common dialogs: none are shown, as if the user cancelled.

use runtime::Context;

#[win32_derive::dllexport]
pub fn ChooseColorA(_ctx: &mut Context, _lpcc: u32) -> bool {
    false
}

// provenance-begin: wine-data/fact dlls/comdlg32/comdlg32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn GetSaveFileNameA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetSaveFileNameA", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GetFileTitleA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetFileTitleA", 0xffffffffu32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetOpenFileNameA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetOpenFileNameA", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn PrintDlgA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!PrintDlgA", 0x0u32, a0)
}
// provenance-end
