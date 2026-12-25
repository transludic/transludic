// Wine: dlls/ntdll/heap.c RtlReAllocateHeap, RtlGetUserInfoHeap, RtlSetUserValueHeap
use super::*;
use crate::test_util::{context, in_own_process};

/// C5: In-place grow (with and without HEAP_ZERO_MEMORY), in-place shrink, plain shrink, and
/// >BIN_SIZE_MAX in-place grow of a HEAP_ADD_USER_INFO block must preserve its user value at
/// `block + new_size + 4`.
#[test]
fn heap_realloc_in_place_preserves_user_value() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_realloc_in_place_preserves_user_value"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            let h = HeapCreate(&mut ctx, 0, 0x4_0000, 0x10_0000);
            assert_ne!(h, 0);

            let get_user_val = |ctx: &mut runtime::Context, ptr: u32| -> u32 {
                let val_out = 0x2000;
                let flags_out = 0x2004;
                ctx.memory.write::<u32>(val_out, 0);
                assert!(crate::ntdll::RtlGetUserInfoHeap(
                    ctx, h, 0, ptr, val_out, flags_out
                ));
                ctx.memory.read::<u32>(val_out)
            };

            const USER_VAL: u32 = 0x1234_abcd;
            const USER_VAL2: u32 = 0x5678_ef01;

            // 1. Plain shrink (no REALLOC_IN_PLACE_ONLY).
            let p = HeapAlloc(&mut ctx, h, HEAP_FLAGS::ADD_USER_INFO, 64);
            assert_ne!(p, 0);
            // Fill payload with non-zero bytes so leftover data is distinct from USER_VAL.
            for i in 0..64u32 {
                ctx.memory.write::<u8>(p + i, 0xaa);
            }
            assert!(crate::ntdll::RtlSetUserValueHeap(
                &mut ctx, h, 0, p, USER_VAL
            ));
            assert_eq!(get_user_val(&mut ctx, p), USER_VAL);

            let p_shrunk = HeapReAlloc(&mut ctx, h, HEAP_FLAGS::empty(), crate::Ptr::new(p), 24);
            assert_eq!(p_shrunk, p);
            assert_eq!(
                get_user_val(&mut ctx, p_shrunk),
                USER_VAL,
                "plain shrink must preserve user value"
            );

            // 2. In-place shrink (REALLOC_IN_PLACE_ONLY).
            let p_shrunk2 = HeapReAlloc(
                &mut ctx,
                h,
                HEAP_FLAGS::REALLOC_IN_PLACE_ONLY,
                crate::Ptr::new(p_shrunk),
                12,
            );
            assert_eq!(p_shrunk2, p);
            assert_eq!(
                get_user_val(&mut ctx, p_shrunk2),
                USER_VAL,
                "REALLOC_IN_PLACE_ONLY shrink must preserve user value"
            );

            // 3. In-place grow (REALLOC_IN_PLACE_ONLY | ZERO_MEMORY) — ZERO_MEMORY overwrites
            //    the old padding offset, so the value must be saved before growing/zeroing.
            let p_grown = HeapReAlloc(
                &mut ctx,
                h,
                HEAP_FLAGS::REALLOC_IN_PLACE_ONLY | HEAP_FLAGS::ZERO_MEMORY,
                crate::Ptr::new(p_shrunk2),
                48,
            );
            assert_eq!(p_grown, p);
            assert_eq!(
                get_user_val(&mut ctx, p_grown),
                USER_VAL,
                "REALLOC_IN_PLACE_ONLY grow with ZERO_MEMORY must preserve user value"
            );
            assert!(HeapFree(&mut ctx, h, 0, crate::Ptr::new(p_grown)));

            // 4. Large (> BIN_SIZE_MAX = 0x8000) in-place grow without REALLOC_IN_PLACE_ONLY.
            let big = HeapAlloc(&mut ctx, h, HEAP_FLAGS::ADD_USER_INFO, 0x9000);
            assert_ne!(big, 0);
            assert!(crate::ntdll::RtlSetUserValueHeap(
                &mut ctx, h, 0, big, USER_VAL2
            ));
            let big_grown = HeapReAlloc(
                &mut ctx,
                h,
                HEAP_FLAGS::ZERO_MEMORY,
                crate::Ptr::new(big),
                0xa000,
            );
            assert_eq!(big_grown, big, "large block should grow in place");
            assert_eq!(
                get_user_val(&mut ctx, big_grown),
                USER_VAL2,
                "large in-place grow must preserve user value"
            );
            assert!(HeapFree(&mut ctx, h, 0, crate::Ptr::new(big_grown)));
            assert!(HeapDestroy(&mut ctx, h));
        },
    );
}
