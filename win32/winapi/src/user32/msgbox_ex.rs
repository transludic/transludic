//! MessageBoxExA: MessageBoxA with a language for the buttons.

use runtime::Context;

use crate::{Ptr, user32::HWND};

// provenance: wine-informed dlls/user32/msgbox.c MessageBoxExA (LGPL-2.1-or-later)
/// MessageBoxExA: as MessageBoxA (the text surfaced in the log and the crash report, IDOK); the
/// language id only picks the buttons' captions, and no box is drawn here.
// Wine: dlls/user32/msgbox.c MessageBoxExA (MessageBoxIndirectA with dwLanguageId; MessageBoxA
// is MessageBoxExA(LANG_NEUTRAL), so the two answer alike)
#[win32_derive::dllexport(nolock)]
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

// provenance: clean tools/wineprobe/user32_msgbox_ex.c (Wine 12 run outputs)
#[cfg(test)]
mod tests {
    use super::*;

    /// Wine 12's answers (deusex-web tools/wineprobe/user32_msgbox_ex.c): an MB_OK box,
    /// accepted, returns IDOK through MessageBoxA and through MessageBoxExA in any language.
    /// We draw no box and answer as an accepted one.
    const PROBE: &str = include_str!("msgbox_ex_wine_probe.txt");

    fn probe(name: &str) -> u32 {
        PROBE
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(" ret="))
            .and_then(|v| v.split(' ').next())
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("{name} not in the probe"))
    }

    #[test]
    fn message_box_ex_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::message_box_ex_as_wine"),
            || {
                // SAFETY: in its own process (in_own_process), single-threaded here.
                unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
                let mut ctx = crate::test_util::context();
                assert!(crate::guest::write_cstr(&mut ctx.memory, 0x2000, b"text"));
                assert!(crate::guest::write_cstr(
                    &mut ctx.memory,
                    0x2100,
                    b"caption"
                ));
                let (t, c) = (Ptr::new(0x2000), Ptr::new(0x2100));
                assert_eq!(
                    crate::user32::MessageBoxA(&mut ctx, HWND::null(), t, c, 0),
                    probe("msgbox_a")
                );
                for (lang, name) in [
                    (0, "msgbox_ex_0"),
                    (0x409, "msgbox_ex_409"),
                    (0x407, "msgbox_ex_407"),
                ] {
                    let (t, c) = (Ptr::new(0x2000), Ptr::new(0x2100));
                    assert_eq!(
                        MessageBoxExA(&mut ctx, HWND::null(), t, c, 0, lang),
                        probe(name)
                    );
                }
            },
        );
    }
}
