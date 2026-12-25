//! Tests that NtSetInformationThread(ThreadPriority) uses absolute priorities 1..=31 separately
//! from GetThreadPriority / SetThreadPriority's relative base priority -15..=15 (C38).

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn nt_set_thread_priority_is_absolute_and_preserves_get_thread_priority() {
    in_own_process(
        concat!(
            module_path!(),
            "::nt_set_thread_priority_is_absolute_and_preserves_get_thread_priority"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x100_0000);
            init_state(0x100_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x100_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            ctx.thread_id = 1;
            let first = lock().objects.add(first_thread_object(1));
            ctx.thread_handle = first.to_raw();
            lock().init_thread(&mut ctx, 0x2000);

            let cur = crate::HANDLE::from_raw(0xffff_fffe);
            let prio_ptr = 0x3080;
            let tbi = 0x3000;
            let ret_len = 0x3040;

            // Invalid absolute priorities (< 1 or > 31) fail with STATUS_INVALID_PARAMETER.
            for bad in [-15i32, -1, 0, 32] {
                ctx.memory.write::<i32>(prio_ptr, bad);
                assert_eq!(
                    crate::ntdll::NtSetInformationThread(&mut ctx, cur, 2, prio_ptr, 4),
                    0xc000_000d,
                    "bad priority {bad} must fail with STATUS_INVALID_PARAMETER"
                );
            }

            // Realtime priority (>= 16) in NORMAL_PRIORITY_CLASS fails with STATUS_PRIVILEGE_NOT_HELD.
            ctx.memory.write::<i32>(prio_ptr, 16);
            assert_eq!(
                crate::ntdll::NtSetInformationThread(&mut ctx, cur, 2, prio_ptr, 4),
                0xc000_0061
            );

            // Setting absolute priority 10 succeeds, updates ThreadBasicInformation.Priority (+20),
            // and leaves GetThreadPriority() / BasePriority (+24) at the relative value (0), so a
            // GetThreadPriority -> SetThreadPriority round-trip still succeeds.
            ctx.memory.write::<i32>(prio_ptr, 10);
            assert_eq!(
                crate::ntdll::NtSetInformationThread(&mut ctx, cur, 2, prio_ptr, 4),
                0
            );
            let rel = GetThreadPriority(&mut ctx, cur) as i32;
            assert_eq!(rel, 0);
            assert!(SetThreadPriority(&mut ctx, cur, rel as u32));

            ctx.memory.write::<i32>(prio_ptr, 10);
            assert_eq!(
                crate::ntdll::NtSetInformationThread(&mut ctx, cur, 2, prio_ptr, 4),
                0
            );
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(&mut ctx, cur, 0, tbi, 28, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<i32>(tbi + 20), 10);
            assert_eq!(ctx.memory.read::<i32>(tbi + 24), 0);

            // SetThreadPriority(+2) updates both relative BasePriority (+24) and absolute Priority (+20).
            assert!(SetThreadPriority(&mut ctx, cur, 2));
            assert_eq!(GetThreadPriority(&mut ctx, cur) as i32, 2);
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(&mut ctx, cur, 0, tbi, 28, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<i32>(tbi + 20), 10); // NORMAL(8) + 2
            assert_eq!(ctx.memory.read::<i32>(tbi + 24), 2);

            // R32: changing the process priority class must update the thread's reported absolute
            // priority immediately from its relative base priority (Wine: server/process.c:1627).
            assert!(SetThreadPriority(&mut ctx, cur, 1)); // THREAD_PRIORITY_ABOVE_NORMAL
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(&mut ctx, cur, 0, tbi, 28, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<i32>(tbi + 20), 9); // NORMAL(8) + 1
            assert!(SetPriorityClass(
                &mut ctx,
                0xffff_ffff,
                0x80 // HIGH_PRIORITY_CLASS (base 13)
            ));
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(&mut ctx, cur, 0, tbi, 28, ret_len),
                0
            );
            assert_eq!(
                ctx.memory.read::<i32>(tbi + 20),
                14,
                "absolute priority must follow SetPriorityClass(HIGH) -> 13 + 1"
            );
            assert_eq!(ctx.memory.read::<i32>(tbi + 24), 1);
            assert!(SetPriorityClass(
                &mut ctx,
                0xffff_ffff,
                0x20 // NORMAL_PRIORITY_CLASS (base 8)
            ));
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(&mut ctx, cur, 0, tbi, 28, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<i32>(tbi + 20), 9);
        },
    );
}
