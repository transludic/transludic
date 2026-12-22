//! _getdrives (deusex-web issue 2164): Microsoft's msvcr80.dll imports it from msvcrt.dll.
//! Expected values: Wine's msvcrt.spec forwards it to kernel32.GetLogicalDrives, and Microsoft's
//! documentation gives the same bitmask (bit 0 = A:, bit 2 = C:).

use super::tests::ctx;
use super::*;

#[test]
fn getdrives_is_get_logical_drives() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::getdrives_is_get_logical_drives"),
        getdrives_is_get_logical_drives_body,
    );
}

fn getdrives_is_get_logical_drives_body() {
    let mut c = ctx();
    let mask = _getdrives(&mut c);
    assert_eq!(mask, crate::kernel32::GetLogicalDrives(&mut c));
    // C: is always mapped (the game's drive).
    assert_ne!(mask & (1 << 2), 0, "{mask:#x}");
    // No bits past Z:.
    assert_eq!(mask >> 26, 0, "{mask:#x}");
}

// provenance: clean (expected values: Wine's msvcrt.spec forward to kernel32.GetLogicalDrives;
// Microsoft's documentation, bit 3 = D:)
/// With a CD-ROM D: configured (THESEUS_CDROM, as kernel32/tests_drives.rs sets it), _getdrives
/// has D:'s bit as well as C:'s: a program walking its bits finds the disc.
#[test]
fn getdrives_has_the_cdrom() {
    crate::test_util::in_own_process(concat!(module_path!(), "::getdrives_has_the_cdrom"), || {
        // SAFETY: this child process runs only this test, on one thread, before the first
        // read of THESEUS_CDROM.
        unsafe { std::env::set_var("THESEUS_CDROM", "D,CD1,CD1") };
        let mut c = ctx();
        let mask = _getdrives(&mut c);
        assert_eq!(mask, 1 << 2 | 1 << 3, "{mask:#x}");
        assert_eq!(mask, crate::kernel32::GetLogicalDrives(&mut c));
    });
}
