// SPDX-License-Identifier: Apache-2.0
//! SysAllocStringLen from a 64-bit caller: the same 4 bytes of length, in bytes, before the
//! characters (Microsoft, "BSTR": "a four-byte integer" that "contains the number of bytes").

use super::*;
use crate::test_util::{call_win64, context, in_own_process};

const SRC: u32 = 0x2000;

#[test]
fn sys_alloc_string_len_for_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::sys_alloc_string_len_for_a_64_bit_caller"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let ctx = &mut ctx;
            // "a\0b"
            for (at, u) in (SRC..).step_by(2).zip([0x61u16, 0, 0x62]) {
                ctx.memory.write::<u16>(at, u);
            }
            for (src, len) in [(u64::from(SRC), 3u32), (0, 3), (0, 0)] {
                // (A UINT's upper half is not part of it.)
                let args = [src, 0xdead_beef_0000_0000 | u64::from(len)];
                let s = call_win64(ctx, SysAllocStringLen_win64, &args) as u32;
                assert_ne!(s, 0, "{src:#x} {len}");
                assert_eq!(ctx.memory.read::<u32>(s - 4), len * 2);
                assert_eq!(ctx.memory.read::<u16>(s + len * 2), 0);
                if src != 0 {
                    assert_eq!(ctx.memory.read::<[u16; 3]>(s), [0x61, 0, 0x62]);
                }
            }
        },
    );
}
