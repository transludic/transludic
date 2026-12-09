//! The input method manager: there are no input methods, so no input contexts.

use runtime::Context;

/// Unreal detaches the IME from its viewport window (returns the previous context: none).
#[win32_derive::dllexport]
pub fn ImmAssociateContext(_ctx: &mut Context, _hWnd: u32, _hIMC: u32) -> u32 {
    0
}

// provenance-begin: wine-data/fact dlls/imm32/imm32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn ImmGetCandidateListW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetCandidateListW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ImmGetCompositionStringW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetCompositionStringW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ImmGetContext(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetContext", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn ImmGetIMEFileNameA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetIMEFileNameA", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn ImmNotifyIME(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmNotifyIME", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ImmReleaseContext(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmReleaseContext", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn ImmSetCandidateWindow(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmSetCandidateWindow", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn ImmSetCompositionStringW(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!(
        "imm32!ImmSetCompositionStringW",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5
    )
}

#[win32_derive::dllexport]
pub fn ImmSetCompositionWindow(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmSetCompositionWindow", 0x0u32, a0, a1)
}
// provenance-end
