//! IsDBCSLeadByte/IsDBCSLeadByteEx (Microsoft's d3dx9_27 imports IsDBCSLeadByte). The expected
//! values come from Microsoft's documentation (code page 1252 is single-byte, so nothing is a
//! lead byte), the lead-byte ranges of Windows' double-byte code pages (their CPINFO LeadByte
//! pairs: 932 81-9F and E0-FC; 936, 949 and 950 81-FE; 1361 84-D3, D8-DE and E0-F9) and Wine's
//! dlls/kernelbase/locale.c (UTF-8 has no DBCS table; an unknown code page is
//! ERROR_INVALID_PARAMETER).

use crate::{
    kernel32::{last_error, set_last_error},
    kernel32::{IsDBCSLeadByte, IsDBCSLeadByteEx},
    test_util::{context, context_of, in_own_process},
};

#[test]
fn dbcs_lead_bytes() {
    let mut ctx = context_of(0x1000);
    let ctx = &mut ctx;
    for b in [0x00, 0x41, 0x81, 0xe0, 0xfe] {
        assert!(!IsDBCSLeadByte(ctx, b));
        for cp in [0, 1, 1252, 437, 65001, 1250, 1251, 866, 28591, 20866] {
            assert!(!IsDBCSLeadByteEx(ctx, cp, b));
        }
    }
    // Wine's single-byte tables: FALSE and the last error untouched.
    set_last_error(0xdead);
    assert!(!IsDBCSLeadByteEx(ctx, 1251, 0x81));
    assert_eq!(last_error(), 0xdead);
    set_last_error(0);
    assert!(!IsDBCSLeadByteEx(ctx, 12345, 0x81));
    assert_eq!(last_error(), 87);
}

#[test]
fn double_byte_lead_ranges() {
    let mut ctx = context();
    let cases: &[(u32, &[(u32, u32)])] = &[
        (932, &[(0x81, 0x9f), (0xe0, 0xfc)]),
        (936, &[(0x81, 0xfe)]),
        (949, &[(0x81, 0xfe)]),
        (950, &[(0x81, 0xfe)]),
        (1361, &[(0x84, 0xd3), (0xd8, 0xde), (0xe0, 0xf9)]),
    ];
    for &(cp, ranges) in cases {
        for b in 0..=0xffu32 {
            let want = ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&b));
            assert_eq!(IsDBCSLeadByteEx(&mut ctx, cp, b), want, "{cp} {b:#x}");
        }
    }
    // Only the BYTE counts.
    assert!(IsDBCSLeadByteEx(&mut ctx, 932, 0x1234_5681));
}

#[test]
fn a_code_page_without_a_table_is_invalid() {
    in_own_process(
        concat!(module_path!(), "::a_code_page_without_a_table_is_invalid"),
        || {
            let mut ctx = context();
            for cp in [42u32, 12345] {
                set_last_error(0);
                assert!(!IsDBCSLeadByteEx(&mut ctx, cp, 0x81));
                assert_eq!(last_error(), 87, "{cp}: ERROR_INVALID_PARAMETER");
            }
            assert!(
                crate::faked::snapshot().is_empty(),
                "nothing faked for these"
            );
        },
    );
}

#[test]
fn an_untabled_double_byte_code_page_is_logged() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_untabled_double_byte_code_page_is_logged"
        ),
        || {
            let mut ctx = context();
            // EUC-JP: 0x8e and 0xa1-0xfe lead on Windows; winapi has no table for it.
            assert!(!IsDBCSLeadByteEx(&mut ctx, 20932, 0xa1));
            assert!(crate::faked::snapshot().iter().any(|&(_, area, what, n)| {
                area == "kernel32" && what.starts_with("IsDBCSLeadByteEx:") && n == 1
            }));
        },
    );
}
