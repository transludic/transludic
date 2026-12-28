// provenance: clean (recorded rows of a review probe, winapi's doom_rev_plain.wine.txt)
//! SetupDiGetDeviceInterfaceDetailW against further recorded rows:
//! "# setupapi: build_module Loaded L"C:\\windows\\system32\\setupapi.dll" ...: builtin".

use super::*;
use crate::kernel32::last_error;
use crate::recorded3625::row;

const REV: &str = include_str!("../../../winapi/src/user32/testdata/doom_rev_plain.wine.txt");
const DATA: u32 = 0x1_0000;
const DETAIL: u32 = 0x1_0100;
const SIZE: u32 = 0x1_0800;

/// Every interface is one that was never enumerated here, and for such a one the recording has
/// the same error whatever the detail buffer is.
#[test]
fn an_interface_that_was_never_enumerated_comes_before_the_buffer() {
    let ctx = &mut crate::test_util::context_of(0x2_0000);
    // SP_DEVICE_INTERFACE_DATA.cbSize of a 32-bit program.
    ctx.memory.write::<u32>(DATA, 28);
    for (label, detail, length, cb) in [
        ("detail cbSize 4", DETAIL, 1200, 4),
        ("detail cbSize 5", DETAIL, 1200, 5),
        ("detail cbSize 6", DETAIL, 1200, 6),
        ("detail cbSize 8", DETAIL, 1200, 8),
        ("NULL with a length", 0, 100, 6),
    ] {
        ctx.memory.write::<u32>(DETAIL, cb);
        ctx.memory.write::<u32>(SIZE, 7);
        // (The probe's set is the empty one of SetupDiCreateDeviceInfoList; ours is 1.)
        let ok = SetupDiGetDeviceInterfaceDetailW(ctx, 1, DATA, detail, length, SIZE, 0);
        let size = ctx.memory.read::<u32>(SIZE);
        let got = format!("{ok}, error {:x}, size {size}", last_error());
        let label = format!("SetupDiGetDeviceInterfaceDetailW never enumerated, {label}");
        assert_eq!(got, row(REV, &label), "{label}");
    }
}
