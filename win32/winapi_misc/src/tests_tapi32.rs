//! lineNegotiateAPIVersion's out pointer (ticket 1259).

use super::*;

/// include/tapi.h:89 LINEERR_INVALPOINTER.
const INVALPOINTER: u32 = 0x8000_0035;

/// Microsoft lineNegotiateAPIVersion: a NULL `lpdwAPIVersion` is LINEERR_INVALPOINTER, and nothing
/// is written anywhere.
#[test]
fn a_null_version_pointer_is_invalid() {
    let mut ctx = crate::test_util::context();
    assert_eq!(
        lineNegotiateAPIVersion(&mut ctx, 1, 0, 0x10003, 0x30000, 0, 0x2100),
        INVALPOINTER
    );
}

/// A valid pointer gets the highest version asked for and the call succeeds.
#[test]
fn a_valid_version_pointer_gets_the_high_version() {
    let mut ctx = crate::test_util::context();
    assert_eq!(
        lineNegotiateAPIVersion(&mut ctx, 1, 0, 0x10003, 0x30000, 0x2000, 0x2100),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(0x2000), 0x30000);
}
