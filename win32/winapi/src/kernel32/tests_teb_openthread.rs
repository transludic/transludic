use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn teb_page_zeroed_and_open_thread() {
    in_own_process(
        concat!(module_path!(), "::teb_page_zeroed_and_open_thread"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x100_0000);
            init_state(0x100_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x100_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            // Pre-dirty guest memory where TEB will land, then init_thread: ReservedForOle (0xf80)
            // and GuaranteedStackBytes (0xf78) must be zero.
            let peb = 0x2000;
            ctx.thread_id = 1;
            let first = lock().objects.add(first_thread_object(1));
            ctx.thread_handle = first.to_raw();
            lock().init_thread(&mut ctx, peb);
            let teb = ctx.cpu.regs.fs_base;
            assert_eq!(ctx.memory.read::<u32>(teb + 0xf78), 0);
            assert_eq!(ctx.memory.read::<u32>(teb + 0xf80), 0);

            // OpenThread on own thread succeeds and returns a handle CloseHandle can close.
            let h = OpenThread(&mut ctx, 0x001f_03ff, false, 1);
            assert!(!h.is_null());
            assert_eq!(thread::thread_id_of(&ctx, h), Some(1));
            assert!(CloseHandle(&mut ctx, h));

            // Invalid thread id -> NULL, ERROR_INVALID_PARAMETER (87).
            assert!(OpenThread(&mut ctx, 0x001f_03ff, false, 9999).is_null());
            assert_eq!(last_error(), 87);
            assert!(OpenThread(&mut ctx, 0x001f_03ff, false, 0).is_null());
            assert_eq!(last_error(), 87);
        },
    );
}
