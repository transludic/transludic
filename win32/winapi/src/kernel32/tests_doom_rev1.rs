// provenance: clean (recorded rows of a review probe, user32/testdata/doom_rev_plain.wine.txt)
//! QueryActCtxW against further recorded rows:
//! "# kernel32: build_module Loaded L"C:\\windows\\system32\\kernel32.dll" ...: builtin".

use super::*;
use crate::Uptr;
use crate::recorded3625::row;
use crate::test_util::in_own_process;

const REV: &str = include_str!("../user32/testdata/doom_rev_plain.wine.txt");

const BASE: u32 = 0x2_0000;
const BUF: u32 = 0x3_0000;
const GOT: u32 = 0x3_1000;

#[test]
fn a_context_by_module_or_address_needs_a_module() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_context_by_module_or_address_needs_a_module"
        ),
        || {
            let ctx = &mut crate::test_util::context_of(0x4_0000);
            init_state(BASE, 0..0);
            // The program's image: e_lfanew, then SizeOfImage in the NT header.
            ctx.memory.write::<u32>(BASE + 0x3c, 0x40);
            ctx.memory.write::<u32>(BASE + 0x40 + 0x50, 0x1000);
            for (label, flags, handle) in [
                ("flag 8, NULL, class 1", 8, 0),
                ("flag 0x10, NULL, class 1", 0x10, 0),
                ("flag 0x10, address in no module, class 1", 0x10, 0x7000),
                ("flag 8, no module, class 1", 8, 0x7000),
            ] {
                ctx.memory.write::<u32>(GOT, 7);
                SetLastError(ctx, 0xdead_beef);
                let ok = QueryActCtxW(ctx, flags, Uptr(handle), 0, 1, BUF, Uptr(4096), GOT);
                let error = GetLastError(ctx);
                let size = ctx.memory.read::<u32>(GOT);
                let got = format!("{}, error {error:x}, size {size}", u32::from(ok));
                assert_eq!(got, row(REV, &format!("QueryActCtxW {label}")), "{label}");
            }
        },
    );
}
