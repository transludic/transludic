//! InitOnceBeginInitialize on a word that is neither 0 nor a state (ticket 3585).
//! Recording: testdata/once_and_fds.wine.txt and .w64.wine.txt.

use super::*;
use crate::test_util::{context, in_own_process};

const ONCE: u32 = 0x2000;
const PENDING: u32 = 0x2010;
const CHECK_ONLY: u32 = 1;
const ASYNC: u32 = 2;
const UNTOUCHED: u32 = 7;

#[test]
fn begin_on_an_uninitialised_word() {
    in_own_process(
        concat!(module_path!(), "::begin_on_an_uninitialised_word"),
        || {
            let mut ctx = context();
            ctx.memory.write::<u32>(ONCE, 0x1000);
            ctx.memory.write::<u32>(PENDING, UNTOUCHED);
            SetLastError(&mut ctx, 0xdead_beef);
            // Row "begin, flags 1, word 0x1000: returned 0, pending 7, last error 31,
            // word 0x1000".
            assert!(!InitOnceBeginInitialize(
                &mut ctx, ONCE, CHECK_ONLY, PENDING, 0
            ));
            assert_eq!(GetLastError(&mut ctx), 31);
            assert_eq!(ctx.memory.read::<u32>(PENDING), UNTOUCHED);
            assert_eq!(ctx.memory.read::<u32>(ONCE), 0x1000);
            // Rows "begin, flags 2" and "flags 0, word 0x1000: no return within 3 s": ours
            // begins as for a word of 0.
            for (flags, word) in [(ASYNC, 3), (0, 1)] {
                ctx.memory.write::<u32>(ONCE, 0x1000);
                ctx.memory.write::<u32>(PENDING, UNTOUCHED);
                assert!(InitOnceBeginInitialize(&mut ctx, ONCE, flags, PENDING, 0));
                assert_eq!(ctx.memory.read::<u32>(PENDING), 1, "flags {flags}");
                assert_eq!(ctx.memory.read::<u32>(ONCE), word, "flags {flags}");
            }
        },
    );
}

/// The same from 64-bit code, on the recording's word ("begin, flags 0/2, word 0x1000") and,
/// since the whole 8-byte word is compared there, on one whose low half is 0 (ours: no recording).
#[cfg(feature = "x64")]
#[test]
fn begin_on_an_uninitialised_word_x64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::begin_on_an_uninitialised_word_x64"),
        || {
            let mut ctx = context();
            let poison = 0x7777_7777_0000_0000;
            for word in [0x1000u64, 0x5_0000_0000] {
                ctx.memory.write::<u64>(ONCE, word);
                ctx.memory.write::<u32>(PENDING, UNTOUCHED);
                let args = [
                    poison | u64::from(ONCE),
                    poison,
                    poison | u64::from(PENDING),
                    0,
                ];
                assert_eq!(
                    call_win64(&mut ctx, InitOnceBeginInitialize_win64, &args) as u32,
                    1
                );
                assert_eq!(ctx.memory.read::<u32>(PENDING), 1, "{word:#x}");
                assert_eq!(ctx.memory.read::<u64>(ONCE), 1, "{word:#x}");
            }
        },
    );
}
