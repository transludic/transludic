//! MessageBoxExA: MessageBoxA with a language for the buttons.

use runtime::Context;

use crate::{Ptr, user32::HWND};

// provenance: wine-informed dlls/user32/msgbox.c MessageBoxExA (LGPL-2.1-or-later)
/// MessageBoxExA: as MessageBoxA (the text surfaced in the log and the crash report, IDOK); the
/// language id only picks the buttons' captions, and no box is drawn here.
// Wine: dlls/user32/msgbox.c MessageBoxExA (MessageBoxIndirectA with dwLanguageId; MessageBoxA
// is MessageBoxExA(LANG_NEUTRAL), so the two answer alike)
#[win32_derive::dllexport]
pub fn MessageBoxExA(
    ctx: &mut Context,
    hWnd: HWND,
    lpText: Ptr<u8>,
    lpCaption: Ptr<u8>,
    uType: u32, /* MESSAGEBOX_STYLE */
    _wLanguageId: u32,
) -> u32 /* MESSAGEBOX_RESULT */ {
    super::MessageBoxA(ctx, hWnd, lpText, lpCaption, uType)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's MessageBoxA is MessageBoxExA(LANG_NEUTRAL) (dlls/user32/msgbox.c): any language
    /// answers as MessageBoxA does.
    #[test]
    fn message_box_ex_is_message_box() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::message_box_ex_is_message_box"),
            || {
                let mut ctx = crate::test_util::context();
                assert!(crate::guest::write_cstr(&mut ctx.memory, 0x2000, b"text"));
                assert!(crate::guest::write_cstr(
                    &mut ctx.memory,
                    0x2100,
                    b"caption"
                ));
                let (t, c) = (Ptr::new(0x2000), Ptr::new(0x2100));
                let a = crate::user32::MessageBoxA(&mut ctx, HWND::null(), t, c, 0);
                for lang in [0, 0x409, 0x407] {
                    let (t, c) = (Ptr::new(0x2000), Ptr::new(0x2100));
                    assert_eq!(MessageBoxExA(&mut ctx, HWND::null(), t, c, 0, lang), a);
                }
            },
        );
    }
}
