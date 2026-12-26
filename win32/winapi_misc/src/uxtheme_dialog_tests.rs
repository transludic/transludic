//! EnableThemeDialogTexture and IsThemeDialogTextureEnabled: the flag checks of
//! test_EnableThemeDialogTexture, ported without its rendering parts (no visual style is
//! loaded here, so a dialog is never textured and the brush and pixel checks do not apply).
// Wine: dlls/uxtheme/tests/system.c test_EnableThemeDialogTexture (flags, invalid_flag_tests);
// MSDN EnableThemeDialogTexture, IsThemeDialogTextureEnabled; flag values from uxtheme.h.

use super::*;

const ETDT_ENABLE: u32 = 0x2;
const ETDT_USETABTEXTURE: u32 = 0x4;
const ETDT_USEAEROWIZARDTABTEXTURE: u32 = 0x8;
const ETDT_ENABLETAB: u32 = ETDT_ENABLE | ETDT_USETABTEXTURE;
const ETDT_ENABLEAEROWIZARDTAB: u32 = ETDT_ENABLE | ETDT_USEAEROWIZARDTABTEXTURE;
const ETDT_VALIDBITS_ALL: u32 =
    ETDT_DISABLE | ETDT_ENABLE | ETDT_USETABTEXTURE | ETDT_USEAEROWIZARDTABTEXTURE;

/// The flag values the test loops over, valid ones then bad ones.
const FLAGS: [u32; 9] = [
    ETDT_DISABLE,
    ETDT_ENABLE,
    ETDT_USETABTEXTURE,
    ETDT_USEAEROWIZARDTABTEXTURE,
    ETDT_ENABLETAB,
    ETDT_ENABLEAEROWIZARDTAB,
    0,
    ETDT_DISABLE | ETDT_ENABLE,
    ETDT_ENABLETAB | ETDT_ENABLEAEROWIZARDTAB,
];

// The test's invalid_flag_tests: (flag, enabled afterwards on a fresh dialog).
const INVALID_FLAG_TESTS: [(u32, bool); 7] = [
    (0, false),
    (ETDT_DISABLE | ETDT_ENABLE, false),
    (ETDT_ENABLETAB | ETDT_ENABLEAEROWIZARDTAB, true),
    (ETDT_USETABTEXTURE | ETDT_USEAEROWIZARDTABTEXTURE, true),
    (ETDT_VALIDBITS_ALL, false),
    (!ETDT_VALIDBITS_ALL, false),
    (!ETDT_VALIDBITS_ALL | ETDT_DISABLE, false),
];

/// HRESULT_FROM_WIN32(ERROR_INVALID_WINDOW_HANDLE).
const NOT_A_WINDOW: u32 = 0x8007_0578;

/// Runs `body` in a process of its own that can make windows.
fn with_windows(name: &str, body: fn(&mut Context)) {
    crate::test_util::in_own_process(name, || {
        let mut ctx = crate::test_util::context_of(4 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        crate::guest::write_bytes(&mut ctx.memory, 0x2_0000, b"STATIC\0");
        body(&mut ctx);
    });
}

/// A new window. (The Wine test does the same with a STATIC window and with dialogs.)
fn window(ctx: &mut Context) -> u32 {
    let hwnd = crate::user32::CreateWindowExA(
        ctx,
        0,
        crate::Ptr::new(0x2_0000),
        crate::Ptr::new(0x2_0000),
        0,
        0,
        0,
        <crate::user32::CW as crate::FromABIParam>::from_abi(100),
        <crate::user32::CW as crate::FromABIParam>::from_abi(100),
        crate::user32::HWND::from_raw(0),
        0,
        0,
        crate::Ptr::new(0),
    );
    assert_ne!(hwnd.to_raw(), 0);
    hwnd.to_raw()
}

#[test]
fn flag_values_match_the_header() {
    assert_eq!(ETDT_VALIDBITS, ETDT_VALIDBITS_ALL);
    assert_eq!(ETDT_VALIDBITS, 0xf);
}

#[test]
fn texture_is_off_by_default() {
    with_windows(
        concat!(module_path!(), "::texture_is_off_by_default"),
        |ctx| {
            let w = window(ctx);
            assert!(!IsThemeDialogTextureEnabled(ctx, w));
        },
    );
}

#[test]
fn enable_and_disable_return_s_ok_and_take_effect_at_once() {
    with_windows(
        concat!(
            module_path!(),
            "::enable_and_disable_return_s_ok_and_take_effect_at_once"
        ),
        |ctx| {
            let w = window(ctx);
            assert!(!IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(
                EnableThemeDialogTexture(ctx, w, ETDT_ENABLE | ETDT_USETABTEXTURE),
                S_OK
            );
            assert!(IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(EnableThemeDialogTexture(ctx, w, ETDT_DISABLE), S_OK);
            assert!(!IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(EnableThemeDialogTexture(ctx, w, ETDT_ENABLE), S_OK);
            assert!(IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(EnableThemeDialogTexture(ctx, w, ETDT_USETABTEXTURE), S_OK);
            assert!(IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(
                EnableThemeDialogTexture(ctx, w, ETDT_ENABLE | ETDT_USEAEROWIZARDTABTEXTURE),
                S_OK
            );
            assert!(IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(EnableThemeDialogTexture(ctx, w, ETDT_DISABLE), S_OK);
            assert!(!IsThemeDialogTextureEnabled(ctx, w));
        },
    );
}

#[test]
fn invalid_flags_on_a_fresh_window() {
    with_windows(
        concat!(module_path!(), "::invalid_flags_on_a_fresh_window"),
        |ctx| {
            for (flag, enabled) in INVALID_FLAG_TESTS {
                let w = window(ctx);
                assert_eq!(EnableThemeDialogTexture(ctx, w, flag), S_OK, "{flag:#x}");
                assert_eq!(
                    IsThemeDialogTextureEnabled(ctx, w),
                    enabled,
                    "flag {flag:#x}"
                );
            }
        },
    );
}

#[test]
fn every_pair_of_flags() {
    with_windows(concat!(module_path!(), "::every_pair_of_flags"), |ctx| {
        for first in FLAGS {
            for second in FLAGS {
                let w = window(ctx);
                assert_eq!(EnableThemeDialogTexture(ctx, w, first), S_OK);
                // Non-zero flags without ETDT_DISABLE turn the texture on.
                let after_first = first & ETDT_DISABLE == 0 && first != 0;
                assert_eq!(
                    IsThemeDialogTextureEnabled(ctx, w),
                    after_first,
                    "{first:#x}"
                );
                assert_eq!(EnableThemeDialogTexture(ctx, w, second), S_OK);
                // Zero flags leave the previous setting; any others replace it.
                let after_second = if second != 0 {
                    second & ETDT_DISABLE == 0
                } else {
                    after_first
                };
                assert_eq!(
                    IsThemeDialogTextureEnabled(ctx, w),
                    after_second,
                    "{first:#x} to {second:#x}"
                );
            }
        }
    });
}

#[test]
fn flags_outside_the_valid_bits_leave_the_setting() {
    with_windows(
        concat!(
            module_path!(),
            "::flags_outside_the_valid_bits_leave_the_setting"
        ),
        |ctx| {
            let w = window(ctx);
            assert_eq!(EnableThemeDialogTexture(ctx, w, ETDT_ENABLETAB), S_OK);
            assert_eq!(EnableThemeDialogTexture(ctx, w, !ETDT_VALIDBITS_ALL), S_OK);
            assert!(IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(
                EnableThemeDialogTexture(ctx, w, !ETDT_VALIDBITS_ALL | ETDT_DISABLE),
                S_OK
            );
            assert!(!IsThemeDialogTextureEnabled(ctx, w));
        },
    );
}

#[test]
fn windows_keep_separate_settings() {
    with_windows(
        concat!(module_path!(), "::windows_keep_separate_settings"),
        |ctx| {
            let (a, b) = (window(ctx), window(ctx));
            assert_eq!(EnableThemeDialogTexture(ctx, a, ETDT_ENABLETAB), S_OK);
            assert!(IsThemeDialogTextureEnabled(ctx, a));
            assert!(!IsThemeDialogTextureEnabled(ctx, b));
        },
    );
}

/// Wine run uxtheme.c ("NULL window", "no window"): flags that ask for a setting need a window;
/// flags that ask for nothing are S_OK with any handle.
#[test]
fn handles_that_are_no_window() {
    with_windows(
        concat!(module_path!(), "::handles_that_are_no_window"),
        |ctx| {
            for hwnd in [0, 0xdead_bee0] {
                for flags in [ETDT_ENABLETAB, ETDT_DISABLE] {
                    assert_eq!(
                        EnableThemeDialogTexture(ctx, hwnd, flags),
                        NOT_A_WINDOW,
                        "{hwnd:#x} {flags:#x}"
                    );
                }
                assert_eq!(EnableThemeDialogTexture(ctx, hwnd, 0), S_OK, "{hwnd:#x}");
                assert!(!IsThemeDialogTextureEnabled(ctx, hwnd), "{hwnd:#x}");
            }
        },
    );
}

/// The setting is the window's and goes with it, so a later window that gets the same handle
/// starts without one. Wine run uxtheme.c ("window", "destroyed", "destroyed window"): S_OK and
/// enabled, then not enabled, and the handle is no window's.
#[test]
fn the_setting_goes_with_the_window() {
    with_windows(
        concat!(module_path!(), "::the_setting_goes_with_the_window"),
        |ctx| {
            let w = window(ctx);
            assert_eq!(EnableThemeDialogTexture(ctx, w, ETDT_ENABLETAB), S_OK);
            assert!(crate::user32::DestroyWindow(
                ctx,
                crate::user32::HWND::from_raw(w)
            ));
            assert!(!IsThemeDialogTextureEnabled(ctx, w));
            assert_eq!(
                EnableThemeDialogTexture(ctx, w, ETDT_ENABLETAB),
                NOT_A_WINDOW
            );
            assert!(!with_dialog_texture(|on| on.contains(&w)));
        },
    );
}
