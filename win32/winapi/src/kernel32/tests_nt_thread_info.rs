use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn nt_query_and_set_information_thread_and_veh() {
    in_own_process(
        concat!(
            module_path!(),
            "::nt_query_and_set_information_thread_and_veh"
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
            lock().process_heap = crate::heap::Heap::new(0x80_0000, 0x10_0000);
            ctx.thread_id = 1;
            let first = lock().objects.add(first_thread_object(1));
            ctx.thread_handle = first.to_raw();
            lock().init_thread(&mut ctx, 0x2000);
            let teb = ctx.cpu.regs.fs_base;

            // ThreadBasicInformation (0) returns ExitStatus, TebBaseAddress, ClientId.
            let tbi = 0x3000;
            let ret_len = 0x3040;
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(
                    &mut ctx,
                    crate::HANDLE::from_raw(0xffff_fffe),
                    0,
                    tbi,
                    28,
                    ret_len,
                ),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(ret_len), 28);
            assert_eq!(ctx.memory.read::<u32>(tbi), 259); // STILL_ACTIVE
            assert_eq!(ctx.memory.read::<u32>(tbi + 4), teb);
            assert_eq!(ctx.memory.read::<u32>(tbi + 12), 1);

            // Wrong length -> STATUS_INFO_LENGTH_MISMATCH (0xc0000004).
            assert_eq!(
                crate::ntdll::NtQueryInformationThread(
                    &mut ctx,
                    crate::HANDLE::from_raw(0xffff_fffe),
                    0,
                    tbi,
                    16,
                    0,
                ),
                0xc000_0004
            );

            // NtSetInformationThread(ThreadAffinityMask = 4) accepts ~0 and rejects 0.
            let mask_ptr = 0x3080;
            ctx.memory.write::<u32>(mask_ptr, u32::MAX);
            assert_eq!(
                crate::ntdll::NtSetInformationThread(
                    &mut ctx,
                    crate::HANDLE::from_raw(0xffff_fffe),
                    4,
                    mask_ptr,
                    4,
                ),
                0
            );
            ctx.memory.write::<u32>(mask_ptr, 0);
            assert_eq!(
                crate::ntdll::NtSetInformationThread(
                    &mut ctx,
                    crate::HANDLE::from_raw(0xffff_fffe),
                    4,
                    mask_ptr,
                    4,
                ),
                0xc000_000d
            );

            // RtlAdd/RemoveVectoredExceptionHandler round-trip.
            let vh = crate::ntdll::RtlAddVectoredExceptionHandler(&mut ctx, 1, 0x401000);
            assert_ne!(vh, 0);
            assert_eq!(
                crate::ntdll::RtlRemoveVectoredExceptionHandler(&mut ctx, vh),
                1
            );
            assert_eq!(
                crate::ntdll::RtlRemoveVectoredExceptionHandler(&mut ctx, vh),
                0
            );
        },
    );
}
