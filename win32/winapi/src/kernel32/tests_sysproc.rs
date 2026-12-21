//! NtQuerySystemInformation(SystemProcessInformation) (it was STATUS_INVALID_INFO_CLASS, so
//! Wine's toolhelp.c get_id_thread failed at 241 "got 0xc0000003", then 256, 273 and 284).
//! Expected values: Wine's toolhelp.c get_id_thread 233-284 (the size query with a NULL buffer
//! of size 0 is STATUS_INFO_LENGTH_MISMATCH with the needed size; this process is in the list,
//! UniqueProcessId its id; its threads' ClientId.UniqueThread in the order the TH32CS_SNAPTHREAD
//! snapshot lists them) and winternl.h's 32-bit SYSTEM_PROCESS_INFORMATION /
//! SYSTEM_THREAD_INFORMATION offsets; dlls/ntdll/unix/system.c get_system_process_info
//! (NextEntryOffset 0 for the last entry, ProcessName after the threads).

use super::*;
use crate::test_util::{context, in_own_process};

const BUF: u32 = 0x3000;
const RET_LEN: u32 = 0x2ff0;
const TE: u32 = 0x2f00;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;

#[test]
fn process_class_lists_this_process_and_its_threads_in_snapshot_order() {
    in_own_process(
        concat!(
            module_path!(),
            "::process_class_lists_this_process_and_its_threads_in_snapshot_order"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().next_thread_id = 4; // threads 1, 2 and 3 alive
            let me = GetCurrentProcessId(&mut ctx);

            // The size query get_id_thread starts with: NULL buffer, size 0.
            ctx.memory.write::<u32>(RET_LEN, 0);
            let st = crate::ntdll::NtQuerySystemInformation(&mut ctx, 5, 0, 0, RET_LEN);
            assert_eq!(st, STATUS_INFO_LENGTH_MISMATCH);
            let need = ctx.memory.read::<u32>(RET_LEN);
            assert!(need >= 0xb8 + 3 * 0x40, "needed size {need:#x}");
            assert_eq!(need % 8, 0, "entries are 8-aligned");
            // One byte short: still a mismatch.
            let st = crate::ntdll::NtQuerySystemInformation(&mut ctx, 5, BUF, need - 1, RET_LEN);
            assert_eq!(st, STATUS_INFO_LENGTH_MISMATCH);

            let st = crate::ntdll::NtQuerySystemInformation(&mut ctx, 5, BUF, need, RET_LEN);
            assert_eq!(st, 0, "STATUS_SUCCESS");
            let rd = |ctx: &runtime::Context, off: u32| ctx.memory.read::<u32>(BUF + off);
            assert_eq!(rd(&ctx, 0), 0, "NextEntryOffset: the last entry");
            assert_eq!(rd(&ctx, 4), 3, "dwThreadCount");
            assert_eq!(rd(&ctx, 0x44), me, "UniqueProcessId");
            let tids: Vec<u32> = (0..3)
                .map(|i| {
                    assert_eq!(
                        rd(&ctx, 0xb8 + i * 0x40 + 0x20),
                        me,
                        "ClientId.UniqueProcess"
                    );
                    rd(&ctx, 0xb8 + i * 0x40 + 0x24)
                })
                .collect();

            // The same order as Thread32First/Next (get_id_thread 273-284).
            let snap = CreateToolhelp32Snapshot(&mut ctx, 4, 0);
            ctx.memory.write::<u32>(TE, 28);
            let mut listed = vec![];
            let mut more = Thread32First(&mut ctx, snap, TE);
            while more {
                listed.push(ctx.memory.read::<u32>(TE + 8));
                more = Thread32Next(&mut ctx, snap, TE);
            }
            assert_eq!(tids, listed);
            assert_eq!(tids, vec![1, 2, 3]);

            // ProcessName: Length, MaximumLength = Length + 2, Buffer inside the entry, after ti[].
            let lens = rd(&ctx, 0x38);
            assert_eq!(lens >> 16, (lens & 0xffff) + 2);
            assert_eq!(rd(&ctx, 0x3c), BUF + 0xb8 + 3 * 0x40);
        },
    );
}
