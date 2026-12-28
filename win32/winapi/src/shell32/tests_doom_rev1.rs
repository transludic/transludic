// provenance: clean (recorded rows of a review probe, user32/testdata/doom_rev_gui.wine.txt)
//! SHAppBarMessage against a further recorded row:
//! "# shell32: build_module Loaded L"C:\\windows\\system32\\shell32.dll" ...: builtin".

use super::*;
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::row;
use crate::test_util::in_own_process;

const REV: &str = include_str!("../user32/testdata/doom_rev_gui.wine.txt");
const DATA: u32 = 0x1_0000;

#[test]
fn a_larger_app_bar_structure_is_accepted() {
    in_own_process(
        concat!(module_path!(), "::a_larger_app_bar_structure_is_accepted"),
        || {
            let ctx = &mut crate::test_util::context_of(0x2_0000);
            ctx.memory.write::<[u8; 64]>(DATA, [0; 64]);
            // A 32-bit program's APPBARDATA has 36 bytes. ABM_GETSTATE.
            ctx.memory.write::<u32>(DATA, 36 + 8);
            SetLastError(ctx, 0xdead_beef);
            let state = SHAppBarMessage(ctx, 4, DATA);
            let got = format!("{state}, error {:x}", GetLastError(ctx));
            assert_eq!(got, row(REV, "SHAppBarMessage ABM_GETSTATE, cbSize 8 over"));
        },
    );
}
