//! Toolhelp snapshots (CreateToolhelp32Snapshot, Process32*/Thread32* were unimplemented, so
//! GetProcAddress gave NULL and Wine's process.c child, doChild 441, jumped to address 0).
//! Expected values: Wine's process.c test_Toolhelp 1255-1260 (the child's own entry:
//! cntUsage, th32DefaultHeapID, th32ModuleID and dwFlags 0; pcPriClassBase 6 or 8) and doChild
//! 441-451 (its own process id is in the list); toolhelp.c test_process/test_thread 154-161 and
//! 358-361 (a snapshot without a list returns no entry: Process32First/Thread32First FALSE) and
//! 191/338 (the calling thread is listed); dlls/kernel32/toolhelp.c process_next/next_thread
//! (dwSize too small: ERROR_INSUFFICIENT_BUFFER; past the end: ERROR_NO_MORE_FILES), and
//! CreateToolhelp32Snapshot's ERROR_CALL_NOT_IMPLEMENTED for a heap-list-only snapshot.

use super::*;
use crate::test_util::{context, in_own_process};

const PE: u32 = 0x2000;
const TE: u32 = 0x2200;
const PE_SIZE: u32 = 296; // sizeof(PROCESSENTRY32), 32-bit
const TE_SIZE: u32 = 28; // sizeof(THREADENTRY32)

#[test]
fn snapshot_lists_this_process_and_its_threads() {
    in_own_process(
        concat!(
            module_path!(),
            "::snapshot_lists_this_process_and_its_threads"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = GetCurrentProcessId(&mut ctx);
            let tid = GetCurrentThreadId(&mut ctx);

            // TH32CS_SNAPPROCESS: this process, as doChild and test_Toolhelp read it.
            let snap = CreateToolhelp32Snapshot(&mut ctx, 2, 0);
            assert_ne!(snap, 0xffff_ffff);
            ctx.memory.write::<u32>(PE, PE_SIZE);
            assert!(Process32First(&mut ctx, snap, PE));
            let field = |ctx: &runtime::Context, i: u32| ctx.memory.read::<u32>(PE + 4 * i);
            assert_eq!(field(&ctx, 2), me, "th32ProcessID");
            assert_eq!(field(&ctx, 1), 0, "cntUsage");
            assert_eq!(field(&ctx, 3), 0, "th32DefaultHeapID");
            assert_eq!(field(&ctx, 4), 0, "th32ModuleID");
            assert!(field(&ctx, 5) >= 1, "cntThreads");
            assert!([6, 8].contains(&field(&ctx, 7)), "pcPriClassBase");
            assert_eq!(field(&ctx, 8), 0, "dwFlags");
            set_last_error(0xdead_beef);
            assert!(!Process32Next(&mut ctx, snap, PE));
            assert_eq!(last_error(), 18); // ERROR_NO_MORE_FILES
            // First starts over; a dwSize too small is ERROR_INSUFFICIENT_BUFFER.
            assert!(Process32First(&mut ctx, snap, PE));
            ctx.memory.write::<u32>(PE, PE_SIZE - 1);
            assert!(!Process32First(&mut ctx, snap, PE));
            assert_eq!(last_error(), 122);
            // No thread list in a process snapshot.
            ctx.memory.write::<u32>(TE, TE_SIZE);
            set_last_error(0xdead_beef);
            assert!(!Thread32First(&mut ctx, snap, TE));
            assert_eq!(last_error(), 18);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(snap)));

            // TH32CS_SNAPTHREAD: the calling thread is listed, owned by this process; no
            // process list.
            let snap = CreateToolhelp32Snapshot(&mut ctx, 4, 0);
            assert_ne!(snap, 0xffff_ffff);
            assert!(Thread32First(&mut ctx, snap, TE));
            let mut found = false;
            loop {
                let (id, owner) = (
                    ctx.memory.read::<u32>(TE + 8),
                    ctx.memory.read::<u32>(TE + 12),
                );
                assert_eq!(owner, me);
                found |= id == tid;
                if !Thread32Next(&mut ctx, snap, TE) {
                    break;
                }
            }
            assert!(found);
            assert_eq!(last_error(), 18);
            ctx.memory.write::<u32>(PE, PE_SIZE);
            assert!(!Process32First(&mut ctx, snap, PE));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(snap)));

            // Not a snapshot: FALSE, ERROR_INVALID_HANDLE. Heap lists alone aren't supported.
            set_last_error(0xdead_beef);
            assert!(!Process32First(&mut ctx, 0x7777, PE));
            assert_eq!(last_error(), 6);
            assert_eq!(CreateToolhelp32Snapshot(&mut ctx, 1, 0), 0xffff_ffff);
            assert_eq!(last_error(), 120); // ERROR_CALL_NOT_IMPLEMENTED
        },
    );
}
