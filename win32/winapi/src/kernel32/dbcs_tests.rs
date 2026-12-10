//! IsDBCSLeadByte/IsDBCSLeadByteEx. The expected values come from Microsoft's documentation
//! (code page 1252 is single-byte, so nothing is a lead byte) and from Wine's
//! dlls/kernelbase/locale.c (UTF-8 has no DBCS table; an unknown code page is
//! ERROR_INVALID_PARAMETER).

use crate::{
    kernel32::{last_error, set_last_error},
    kernel32::{IsDBCSLeadByte, IsDBCSLeadByteEx},
    test_util::context_of,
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
