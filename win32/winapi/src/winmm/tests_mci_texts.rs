// SPDX-License-Identifier: Apache-2.0
//! The MCIERR texts (mci_texts.rs) and mciGetErrorStringA/W.
// Documentation: "MCIERR Return Values" and "mciGetErrorString" on learn.microsoft.com;
// codes from mmsystem.h.

use super::mci_texts;
use super::*;

const MCIERR_BASE: u32 = 256;
const MCIERR_CUSTOM_DRIVER_BASE: u32 = MCIERR_BASE + 256;

/// Every MCIERR code mmsystem.h defines that names an error, as offsets from MCIERR_BASE, but
/// MCIERR_NO_IDENTITY (94), which Microsoft's pages have no text for.
const HEADER_CODES: &[u32] = &[
    1, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 28,
    30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53,
    54, 55, 56, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 80, 81, 82, 83, 84, 85, 86, 87, 90, 91, 92,
    93,
];

const BUF: u32 = 0x3000;

fn narrow(ctx: &runtime::Context) -> String {
    let bytes = crate::guest::cstr(&ctx.memory, BUF).unwrap_or_default();
    String::from_utf8_lossy(bytes).into_owned()
}

fn wide(ctx: &runtime::Context) -> String {
    let mut units = Vec::new();
    for i in 0..300u32 {
        let u = ctx.memory.read::<u16>(BUF + 2 * i);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}

#[test]
fn every_header_code_has_a_short_text() {
    for &off in HEADER_CODES {
        let code = MCIERR_BASE + off;
        let Some(t) = mci_texts::text(code) else {
            panic!("MCIERR_BASE + {off} has no text");
        };
        assert!(!t.trim().is_empty(), "code {code} has an empty text");
        assert!(t.chars().count() < 128, "code {code}: text too long");
        assert!(t.is_ascii(), "code {code}: non-ASCII text");
    }
}

#[test]
fn only_header_codes_have_texts() {
    let mut named = 0;
    for code in 0..2 * MCIERR_CUSTOM_DRIVER_BASE {
        let known = HEADER_CODES.contains(&code.wrapping_sub(MCIERR_BASE));
        assert_eq!(mci_texts::text(code).is_some(), known, "code {code}");
        named += u32::from(known);
    }
    assert_eq!(named as usize, HEADER_CODES.len());
    assert_eq!(mci_texts::text(0), None);
    assert_eq!(mci_texts::text(MCIERR_BASE), None);
    assert_eq!(mci_texts::text(MCIERR_BASE + 27), None);
    assert_eq!(mci_texts::text(MCIERR_CUSTOM_DRIVER_BASE), None);
    assert_eq!(mci_texts::text(u32::MAX), None);
}

#[test]
fn texts_are_distinct_where_the_meaning_differs() {
    // Invalid device ID, invalid device name and device type required are different faults.
    let a = mci_texts::text(MCIERR_BASE + 1);
    let b = mci_texts::text(MCIERR_BASE + 7);
    let c = mci_texts::text(MCIERR_BASE + 31);
    assert!(a != b && b != c && a != c);
}

#[test]
fn get_error_string_known_code() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    for &off in HEADER_CODES {
        let code = MCIERR_BASE + off;
        let expected = mci_texts::text(code).unwrap_or_default();
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            BUF,
            &[0xAA; 300]
        ));
        assert!(mciGetErrorStringA(ctx, code, BUF, 128), "A {code}");
        assert_eq!(narrow(ctx), expected);
        assert!(mciGetErrorStringW(ctx, code, BUF, 128), "W {code}");
        assert_eq!(wide(ctx), expected);
    }
}

#[test]
fn get_error_string_unknown_code() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    for code in [
        0,
        1,
        MCIERR_BASE,
        MCIERR_BASE + 2,
        MCIERR_BASE + 27,
        MCIERR_CUSTOM_DRIVER_BASE,
        0xFFFF,
        u32::MAX,
    ] {
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            BUF,
            b"keep\0\0\0\0"
        ));
        assert!(!mciGetErrorStringA(ctx, code, BUF, 128), "A {code}");
        assert_eq!(narrow(ctx), "keep", "A {code} must leave the buffer alone");
        assert!(!mciGetErrorStringW(ctx, code, BUF, 128), "W {code}");
        assert_eq!(narrow(ctx), "keep", "W {code} must leave the buffer alone");
    }
}

#[test]
fn get_error_string_short_buffer() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let code = MCIERR_BASE + 7;
    let full = mci_texts::text(code).unwrap_or_default();
    // Room for 4 characters and the NUL: the text is cut and still terminated.
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xAA; 64]));
    assert!(mciGetErrorStringA(ctx, code, BUF, 5));
    assert_eq!(narrow(ctx), full[..4]);
    assert_eq!(
        ctx.memory.read::<u8>(BUF + 5),
        0xAA,
        "nothing past the buffer"
    );
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xAA; 64]));
    assert!(mciGetErrorStringW(ctx, code, BUF, 5));
    assert_eq!(wide(ctx), full[..4]);
    assert_eq!(
        ctx.memory.read::<u16>(BUF + 10),
        0xAAAA,
        "nothing past the buffer"
    );
    // A buffer of one character holds only the terminator (the return value for it is not
    // documented, so it is not asserted).
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xAA; 64]));
    let _ = mciGetErrorStringA(ctx, code, BUF, 1);
    assert_eq!(narrow(ctx), "");
    let _ = mciGetErrorStringW(ctx, code, BUF, 1);
    assert_eq!(wide(ctx), "");
    // A zero-length buffer is left untouched.
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, b"keep\0"));
    let _ = mciGetErrorStringA(ctx, code, BUF, 0);
    let _ = mciGetErrorStringW(ctx, code, BUF, 0);
    assert_eq!(narrow(ctx), "keep");
}

#[test]
fn get_error_string_null_buffer() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert!(!mciGetErrorStringA(ctx, MCIERR_BASE + 7, 0, 128));
    assert!(!mciGetErrorStringW(ctx, MCIERR_BASE + 7, 0, 128));
    assert!(!mciGetErrorStringA(ctx, 0, 0, 128));
}

/// MCIERR_NO_IDENTITY is in mmsystem.h but not on Microsoft's "MCIERR Return Values" pages: no
/// text of our own for it, and a line that says so.
#[test]
fn no_identity_has_no_text() {
    crate::test_util::in_own_process(concat!(module_path!(), "::no_identity_has_no_text"), || {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let code = MCIERR_BASE + 94;
        assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, b"keep\0"));
        assert!(!mciGetErrorStringA(ctx, code, BUF, 128));
        assert!(!mciGetErrorStringW(ctx, code, BUF, 128));
        assert_eq!(narrow(ctx), "keep");
        let logged = crate::faked::snapshot()
            .into_iter()
            .any(|(kind, _, what, _)| kind == "differs" && what.contains("MCIERR_NO_IDENTITY"));
        assert!(logged);
    });
}
