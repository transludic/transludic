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

// Each test uses window handles of its own range: the settings are global.
const FRESH: u32 = 0x7100_0000;
const INVALID: u32 = 0x7200_0000;
const PAIRS: u32 = 0x7300_0000;
const MISC: u32 = 0x7400_0000;

#[test]
fn flag_values_match_the_header() {
    assert_eq!(ETDT_VALIDBITS, ETDT_VALIDBITS_ALL);
    assert_eq!(ETDT_VALIDBITS, 0xf);
}

#[test]
fn texture_is_off_by_default() {
    let mut ctx = crate::test_util::context();
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, FRESH));
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, FRESH + 1));
}

#[test]
fn enable_and_disable_return_s_ok_and_take_effect_at_once() {
    let mut ctx = crate::test_util::context();
    let w = MISC;
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(
        EnableThemeDialogTexture(&mut ctx, w, ETDT_ENABLE | ETDT_USETABTEXTURE),
        S_OK
    );
    assert!(IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(EnableThemeDialogTexture(&mut ctx, w, ETDT_DISABLE), S_OK);
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(EnableThemeDialogTexture(&mut ctx, w, ETDT_ENABLE), S_OK);
    assert!(IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(
        EnableThemeDialogTexture(&mut ctx, w, ETDT_USETABTEXTURE),
        S_OK
    );
    assert!(IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(
        EnableThemeDialogTexture(&mut ctx, w, ETDT_ENABLE | ETDT_USEAEROWIZARDTABTEXTURE),
        S_OK
    );
    assert!(IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(EnableThemeDialogTexture(&mut ctx, w, ETDT_DISABLE), S_OK);
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, w));
}

#[test]
fn invalid_flags_on_a_fresh_window() {
    let mut ctx = crate::test_util::context();
    for (i, &(flag, enabled)) in INVALID_FLAG_TESTS.iter().enumerate() {
        let w = INVALID + i as u32;
        assert_eq!(
            EnableThemeDialogTexture(&mut ctx, w, flag),
            S_OK,
            "{flag:#x}"
        );
        assert_eq!(
            IsThemeDialogTextureEnabled(&mut ctx, w),
            enabled,
            "flag {flag:#x}"
        );
    }
}

#[test]
fn every_pair_of_flags() {
    let mut ctx = crate::test_util::context();
    for (i, &first) in FLAGS.iter().enumerate() {
        for (j, &second) in FLAGS.iter().enumerate() {
            let w = PAIRS + (i * FLAGS.len() + j) as u32;
            assert_eq!(EnableThemeDialogTexture(&mut ctx, w, first), S_OK);
            // Non-zero flags without ETDT_DISABLE turn the texture on.
            let after_first = first & ETDT_DISABLE == 0 && first != 0;
            assert_eq!(
                IsThemeDialogTextureEnabled(&mut ctx, w),
                after_first,
                "{first:#x}"
            );
            assert_eq!(EnableThemeDialogTexture(&mut ctx, w, second), S_OK);
            // Zero flags leave the previous setting; any others replace it.
            let after_second = if second != 0 {
                second & ETDT_DISABLE == 0
            } else {
                after_first
            };
            assert_eq!(
                IsThemeDialogTextureEnabled(&mut ctx, w),
                after_second,
                "{first:#x} to {second:#x}"
            );
        }
    }
}

#[test]
fn flags_outside_the_valid_bits_leave_the_setting() {
    let mut ctx = crate::test_util::context();
    let w = MISC + 1;
    assert_eq!(EnableThemeDialogTexture(&mut ctx, w, ETDT_ENABLETAB), S_OK);
    assert_eq!(
        EnableThemeDialogTexture(&mut ctx, w, !ETDT_VALIDBITS_ALL),
        S_OK
    );
    assert!(IsThemeDialogTextureEnabled(&mut ctx, w));
    assert_eq!(
        EnableThemeDialogTexture(&mut ctx, w, !ETDT_VALIDBITS_ALL | ETDT_DISABLE),
        S_OK
    );
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, w));
}

#[test]
fn windows_keep_separate_settings() {
    let mut ctx = crate::test_util::context();
    let (a, b) = (MISC + 2, MISC + 3);
    assert_eq!(EnableThemeDialogTexture(&mut ctx, a, ETDT_ENABLETAB), S_OK);
    assert!(IsThemeDialogTextureEnabled(&mut ctx, a));
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, b));
}

#[test]
fn null_window() {
    let mut ctx = crate::test_util::context();
    assert_eq!(
        EnableThemeDialogTexture(&mut ctx, 0, ETDT_ENABLETAB),
        E_HANDLE
    );
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, 0));
}
