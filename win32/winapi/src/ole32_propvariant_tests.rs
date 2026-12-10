//! PropVariantClear (issue 1108), against Wine's dlls/combase/combase.c PropVariantClear: the
//! payload freed, the PROPVARIANT zeroed, STG_E_INVALIDPARAMETER for a type that isn't one.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn prop_variant_clear_frees_and_zeroes() {
    in_own_process(
        concat!(module_path!(), "::prop_variant_clear_frees_and_zeroes"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x8000, 0x4000);
            let alloc = |ctx: &mut Context| {
                crate::kernel32::lock()
                    .process_heap
                    .try_alloc(&mut ctx.memory, 32)
                    .unwrap()
            };
            let pv = 0x2000;
            // VT_LPWSTR: the string's block comes back (the next allocation of its size reuses it).
            let s = alloc(&mut ctx);
            ctx.memory.write::<[u32; 4]>(pv, [31, 0, s, 0]);
            assert_eq!(PropVariantClear(&mut ctx, pv), 0);
            assert_eq!(ctx.memory.read::<[u32; 4]>(pv), [0; 4]);
            assert_eq!(alloc(&mut ctx), s);
            // VT_I4: nothing to free, zeroed.
            ctx.memory.write::<[u32; 4]>(pv, [3, 0, 42, 0]);
            assert_eq!(PropVariantClear(&mut ctx, pv), 0);
            assert_eq!(ctx.memory.read::<[u32; 4]>(pv), [0; 4]);
            // Not a type: STG_E_INVALIDPARAMETER, still zeroed.
            ctx.memory.write::<[u32; 4]>(pv, [0x7fff, 0, 1, 2]);
            assert_eq!(PropVariantClear(&mut ctx, pv), 0x8003_0057);
            assert_eq!(ctx.memory.read::<[u32; 4]>(pv), [0; 4]);
            // NULL: S_OK.
            assert_eq!(PropVariantClear(&mut ctx, 0), 0);
        },
    );
}
