//! _getdrives (deusex-web issue 2164): Microsoft's msvcr80.dll imports it from msvcrt.dll.
//! Expected values: Wine's msvcrt.spec forwards it to kernel32.GetLogicalDrives, and Microsoft's
//! documentation gives the same bitmask (bit 0 = A:, bit 2 = C:).

use super::tests::ctx;
use super::*;

#[test]
fn getdrives_is_get_logical_drives() {
    let mut c = ctx();
    let mask = _getdrives(&mut c);
    assert_eq!(mask, crate::kernel32::GetLogicalDrives(&mut c));
    // C: is always mapped (the game's drive).
    assert_ne!(mask & (1 << 2), 0, "{mask:#x}");
    // No bits past Z:.
    assert_eq!(mask >> 26, 0, "{mask:#x}");
}
