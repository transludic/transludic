//! GetEnvironmentStringsA (kernel32 exports it beside GetEnvironmentStrings: Wine's
//! dlls/kernel32/kernel32.spec; it was missing, so the import in Wine's process.c child,
//! doChild 461 "[EnvironmentA]", was a soft stub returning NULL and the section never came).
//! Expected values: Wine's dlls/kernel32/tests/environ.c test_GetEnvironmentStringsW 877-889
//! (each call a new copy, freed with FreeEnvironmentStrings) and dlls/kernelbase/process.c
//! GetEnvironmentStringsA (`name=value` strings, each terminated, then a nul).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

#[test]
fn environment_strings_a_is_the_ansi_block() {
    in_own_process(
        concat!(module_path!(), "::environment_strings_a_is_the_ansi_block"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            env_set("testenv1", Some("heis".into()));
            env_set("Testenv2", Some("dyo".into()));
            let a1 = GetEnvironmentStringsA(&mut ctx);
            let a2 = GetEnvironmentStringsA(&mut ctx);
            assert!(a1 != 0 && a2 != 0 && a1 != a2);
            let want = b"testenv1=heis\0Testenv2=dyo\0\0";
            let got = crate::guest::bytes(&ctx.memory, a1, want.len()).unwrap();
            assert_eq!(got, want);
            // The block ends at the final nul (heap memory past it may be zero anyway).
            let heap = GetProcessHeap(&mut ctx);
            assert_eq!(
                HeapSize(&mut ctx, heap, 0, Ptr::new(a1)),
                want.len() as u32,
                "the block's size, its final nul included"
            );
            assert!(FreeEnvironmentStringsA(&mut ctx, Ptr::new(a1)));
            assert!(FreeEnvironmentStringsA(&mut ctx, Ptr::new(a2)));
        },
    );
}
