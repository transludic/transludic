//! Session ids: WTSGetActiveConsoleSessionId and ProcessIdToSessionId (both were missing:
//! Wine's process.c test_session_info called pWTSGetActiveConsoleSessionId through a NULL
//! pointer, ending the file at 4237). Expected values: Wine's dlls/kernel32/tests/process.c
//! 4231-4242 (ProcessIdToSessionId of the current process succeeds; the active console
//! session is read), Wine's server/process.h default_session_id (1, every process's session),
//! dlls/kernelbase/process.c ProcessIdToSessionId (another id goes through OpenProcess:
//! an id that names nothing is NtOpenProcess's STATUS_INVALID_CID, ERROR_INVALID_PARAMETER),
//! dlls/ntdll/unix/process.c ProcessSessionInformation (a DWORD; another size is
//! STATUS_INFO_LENGTH_MISMATCH) and include/winternl.h PEB32 (SessionId at 0x1d4).

use super::*;
use crate::kernel32;
use crate::test_util::{context_with, in_own_process};

const OUT: u32 = 0x2100;
const ERROR_INVALID_PARAMETER: u32 = 87;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;

fn process() -> runtime::Context {
    let mut ctx = context_with(0x800_0000);
    kernel32::init_state(0, 0..0);
    kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    kernel32::lock().init_process(&mut ctx);
    ctx
}

#[test]
fn the_current_process_is_in_session_1() {
    in_own_process(
        concat!(module_path!(), "::the_current_process_is_in_session_1"),
        || {
            let mut ctx = process();
            let peb = ctx.memory.read::<u32>(ctx.cpu.regs.fs_base + 0x30);
            assert_eq!(ctx.memory.read::<u32>(peb + 0x1d4), 1, "PEB SessionId");

            // process.c 4235-4236: ProcessIdToSessionId of GetCurrentProcessId succeeds.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            let me = GetCurrentProcessId(&mut ctx);
            assert!(ProcessIdToSessionId(&mut ctx, me, OUT));
            assert_eq!(ctx.memory.read::<u32>(OUT), 1);
            // process.c 4239: the console's session, the process's own (Peb->SessionId).
            assert_eq!(WTSGetActiveConsoleSessionId(&mut ctx), 1);

            // Both read the PEB, as Wine's do.
            ctx.memory.write::<u32>(peb + 0x1d4, 7);
            assert!(ProcessIdToSessionId(&mut ctx, me, OUT));
            assert_eq!(ctx.memory.read::<u32>(OUT), 7);
            assert_eq!(WTSGetActiveConsoleSessionId(&mut ctx), 7);
        },
    );
}

#[test]
fn another_process_id_goes_through_open_process() {
    in_own_process(
        concat!(
            module_path!(),
            "::another_process_id_goes_through_open_process"
        ),
        || {
            let mut ctx = process();
            let other = GetCurrentProcessId(&mut ctx).wrapping_add(0x4000);
            ctx.memory.write::<u32>(OUT, 0x1234);
            set_last_error(0xdead_beef);
            assert!(!ProcessIdToSessionId(&mut ctx, other, OUT));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0x1234);
        },
    );
}

#[test]
fn process_session_information_is_a_dword() {
    in_own_process(
        concat!(module_path!(), "::process_session_information_is_a_dword"),
        || {
            let mut ctx = process();
            let me = crate::HANDLE::from_raw(CURRENT_PROCESS_HANDLE);
            let len_at = OUT + 0x10;
            ctx.memory.write::<u32>(len_at, 0);
            let st = crate::ntdll::NtQueryInformationProcess(&mut ctx, me, 24, OUT, 4, len_at);
            assert_eq!(st, 0);
            assert_eq!(ctx.memory.read::<u32>(OUT), 1);
            assert_eq!(ctx.memory.read::<u32>(len_at), 4);
            ctx.memory.write::<u32>(OUT, 0x5555);
            let st = crate::ntdll::NtQueryInformationProcess(&mut ctx, me, 24, OUT, 8, len_at);
            assert_eq!(st, STATUS_INFO_LENGTH_MISMATCH);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0x5555);
        },
    );
}
