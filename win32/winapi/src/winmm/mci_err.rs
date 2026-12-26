// SPDX-License-Identifier: Apache-2.0
//! mciGetErrorStringA and mciGetErrorStringW: the MCIERR texts of winmm's string table
//! (mci_texts.rs), copied as LoadString copies a resource string.
// provenance-default: wine-informed dlls/winmm/mci.c mciGetErrorStringA, mciGetErrorStringW

use runtime::Context;

/// The units of `text` LoadString keeps in a buffer of `len` units: at most `len` - 1, the last
/// one for the NUL.
fn kept(len: u32) -> usize {
    usize::try_from(len).unwrap_or(usize::MAX).saturating_sub(1)
}

/// The text for a code. The one code of mmsystem.h that Microsoft's pages have no text for says so.
fn text(code: u32) -> Option<&'static str> {
    const MCIERR_NO_IDENTITY: u32 = 256 + 94;
    if code == MCIERR_NO_IDENTITY {
        crate::faked::faked!(
            kind: "differs",
            "winmm",
            "mciGetErrorString(MCIERR_NO_IDENTITY): FALSE, no documented text is known for it"
        );
    }
    super::mci_texts::text(code)
}

/// A NULL buffer, a zero length, a code outside MCIERR_BASE..=MCIERR_CUSTOM_DRIVER_BASE or one
/// without a text is FALSE; else the text, cut to `uLength` - 1 bytes and NUL-terminated, and
/// TRUE when LoadStringA copied at least one character.
// Source for the codes with a text: Microsoft, MCIERR Return Values.
// Wine: dlls/winmm/mci.c mciGetErrorStringA (LoadStringA(hWinMM32Instance, dwError, ...) > 0)
#[win32_derive::dllexport]
pub fn mciGetErrorStringA(ctx: &mut Context, dwError: u32, lpstrBuffer: u32, uLength: u32) -> bool {
    if lpstrBuffer == 0 || uLength == 0 {
        return false;
    }
    let Some(text) = text(dwError) else {
        return false;
    };
    let mut bytes: Vec<u8> = text.bytes().take(kept(uLength)).collect();
    let copied = bytes.len();
    bytes.push(0);
    if !crate::guest::write_bytes(&mut ctx.memory, lpstrBuffer, &bytes) {
        crate::guest::bad_pointer("mciGetErrorStringA", lpstrBuffer);
        return false;
    }
    copied > 0
}

/// mciGetErrorStringA's rules in UTF-16 units.
// Source for the codes with a text: Microsoft, MCIERR Return Values.
// Wine: dlls/winmm/mci.c mciGetErrorStringW (LoadStringW(hWinMM32Instance, wError, ...) > 0)
#[win32_derive::dllexport]
pub fn mciGetErrorStringW(ctx: &mut Context, wError: u32, lpstrBuffer: u32, uLength: u32) -> bool {
    if lpstrBuffer == 0 || uLength == 0 {
        return false;
    }
    let Some(text) = text(wError) else {
        return false;
    };
    let units: Vec<u16> = text.encode_utf16().take(kept(uLength)).collect();
    let mut bytes = Vec::new();
    for u in units.iter().chain(std::iter::once(&0)) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpstrBuffer, &bytes) {
        crate::guest::bad_pointer("mciGetErrorStringW", lpstrBuffer);
        return false;
    }
    !units.is_empty()
}
