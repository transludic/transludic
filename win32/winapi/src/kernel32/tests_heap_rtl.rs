use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn heap_realloc_null_lock_user_info_walk_and_phys_mem() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_realloc_null_lock_user_info_walk_and_phys_mem"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }

            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);

            // HeapReAlloc(heap, 0, NULL, 1) -> NULL with NO_ERROR (0).
            set_last_error(0xdead_beef);
            assert_eq!(
                HeapReAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), crate::Ptr::new(0), 1),
                0
            );
            assert_eq!(last_error(), 0);

            // HeapLock / HeapUnlock & ntdll RtlGetNtGlobalFlags.
            assert!(HeapLock(&mut ctx, heap));
            assert!(HeapUnlock(&mut ctx, heap));
            assert!(!HeapLock(&mut ctx, 0x1234));
            assert_eq!(last_error(), 6);
            assert_eq!(crate::ntdll::RtlGetNtGlobalFlags(&mut ctx), 0);

            // User info padding: flags 0xc00|ADD_USER_INFO, set value & flags, verify guest slot
            // at ptr + size + 4 and round-trip via RtlGetUserInfoHeap.
            let sz = 0x100u32;
            let p = HeapAlloc(
                &mut ctx,
                heap,
                HEAP_FLAGS::from_bits_truncate(0x0d00), // 0xc00 | ADD_USER_INFO
                sz,
            );
            assert_ne!(p, 0);
            let val_out = 0x2000;
            let flags_out = 0x2004;
            assert!(crate::ntdll::RtlGetUserInfoHeap(
                &mut ctx, heap, 0, p, val_out, flags_out
            ));
            assert_eq!(ctx.memory.read::<u32>(val_out), 0);
            assert_eq!(ctx.memory.read::<u32>(flags_out), 0x0c00);

            assert!(crate::ntdll::RtlSetUserValueHeap(
                &mut ctx,
                heap,
                0,
                p,
                0xdead_beef
            ));
            assert_eq!(ctx.memory.read::<u32>(p + sz + 4), 0xdead_beef);
            ctx.memory.write::<u32>(p + sz + 4, 0xdead_bee0);
            assert!(crate::ntdll::RtlSetUserFlagsHeap(
                &mut ctx, heap, 0, p, 0x400, 0x200
            ));
            assert!(!crate::ntdll::RtlSetUserFlagsHeap(
                &mut ctx, heap, 0, p, 0, 0x1000
            ));
            assert_eq!(last_error(), 87);
            assert!(crate::ntdll::RtlGetUserInfoHeap(
                &mut ctx, heap, 0, p, val_out, flags_out
            ));
            assert_eq!(ctx.memory.read::<u32>(val_out), 0xdead_bee0);
            assert_eq!(ctx.memory.read::<u32>(flags_out), 0x0a00);

            // Moving HeapReAlloc on a HEAP_ADD_USER_INFO block preserves padding, user value, and user flags.
            let p2 = HeapReAlloc(
                &mut ctx,
                heap,
                HEAP_FLAGS::empty(),
                crate::Ptr::new(p),
                0x200,
            );
            assert_ne!(p2, 0);
            assert_ne!(p2, p);
            ctx.memory.write::<u32>(val_out, 0);
            ctx.memory.write::<u32>(flags_out, 0);
            assert!(crate::ntdll::RtlGetUserInfoHeap(
                &mut ctx, heap, 0, p2, val_out, flags_out
            ));
            assert_eq!(ctx.memory.read::<u32>(val_out), 0xdead_bee0);
            assert_eq!(ctx.memory.read::<u32>(flags_out), 0x0a00);
            let p = p2;

            // RtlWalkHeap sees region + busy block with RTL_HEAP_ENTRY_COMMITTED|BLOCK|BUSY.
            let entry = 0x2100;
            ctx.memory.write::<u32>(entry, 0);
            let mut saw_busy = false;
            while crate::ntdll::RtlWalkHeap(&mut ctx, heap, entry) == 0 {
                let data = ctx.memory.read::<u32>(entry);
                let wflags = ctx.memory.read::<u16>(entry + 10);
                if data == p {
                    assert_eq!(wflags, 0x4011);
                    saw_busy = true;
                }
            }
            assert!(saw_busy);

            // GetPhysicallyInstalledSystemMemory
            let kb_out = 0x2200;
            assert!(!GetPhysicallyInstalledSystemMemory(&mut ctx, 0));
            assert_eq!(last_error(), 87);
            assert!(GetPhysicallyInstalledSystemMemory(&mut ctx, kb_out));
            assert!(ctx.memory.read::<u64>(kb_out) > 0);

            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(p)));
            assert!(HeapDestroy(&mut ctx, heap));
        },
    );
}
