//! CRITICAL_SECTION.DebugInfo (Wine's kernel32 sync.c test_crit_section, 2946-2997): Windows 8 and
//! later leave it (void*)-1 unless RTL_CRITICAL_SECTION_FLAG_FORCE_DEBUG_INFO asks for one; a
//! forced one is a real pointer; DeleteCriticalSection sets it NULL.

use super::*;
use crate::test_util::{context, in_own_process};

const CS: u32 = 0x2000;
const FORCE_DEBUG_INFO: u32 = 0x1000_0000; // RTL_CRITICAL_SECTION_FLAG_FORCE_DEBUG_INFO
const NO_DEBUG_INFO: u32 = 0x0100_0000; // CRITICAL_SECTION_NO_DEBUG_INFO

fn zero(ctx: &mut runtime::Context) {
    for i in 0..6 {
        ctx.memory.write::<u32>(CS + 4 * i, 0);
    }
}

fn debug_info(ctx: &runtime::Context) -> u32 {
    ctx.memory.read::<u32>(CS)
}

#[test]
fn critical_section_debug_info() {
    in_own_process(
        concat!(module_path!(), "::critical_section_debug_info"),
        debug_info_checks,
    );
}

fn debug_info_checks() {
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    // A process heap for the forced RTL_CRITICAL_SECTION_DEBUG (alone, the test has none).
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    // A process heap in the 64 KB test memory, as a real process has (the forced
    // RTL_CRITICAL_SECTION_DEBUG comes from it, as RtlInitializeCriticalSectionEx's does).
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    zero(&mut ctx);
    InitializeCriticalSection(&mut ctx, CS);
    assert_eq!(debug_info(&ctx), u32::MAX);
    DeleteCriticalSection(&mut ctx, CS);
    assert_eq!(debug_info(&ctx), 0);

    for flags in [0, NO_DEBUG_INFO] {
        zero(&mut ctx);
        assert!(InitializeCriticalSectionEx(&mut ctx, CS, 0, flags));
        assert_eq!(debug_info(&ctx), u32::MAX);
        DeleteCriticalSection(&mut ctx, CS);
        assert_eq!(debug_info(&ctx), 0);
    }

    zero(&mut ctx);
    assert!(InitializeCriticalSectionAndSpinCount(&mut ctx, CS, 0));
    assert_eq!(debug_info(&ctx), u32::MAX);

    // Forced: a real RTL_CRITICAL_SECTION_DEBUG whose CriticalSection points back.
    zero(&mut ctx);
    assert!(InitializeCriticalSectionEx(
        &mut ctx,
        CS,
        0,
        FORCE_DEBUG_INFO
    ));
    let d = debug_info(&ctx);
    assert!(d != 0 && d != u32::MAX);
    assert_eq!(ctx.memory.read::<u32>(d + 4), CS);
    assert!(TryEnterCriticalSection(&mut ctx, CS));
    LeaveCriticalSection(&mut ctx, CS);
    // A program clearing it: entering still works, deleting leaves NULL.
    ctx.memory.write::<u32>(CS, 0);
    assert!(TryEnterCriticalSection(&mut ctx, CS));
    LeaveCriticalSection(&mut ctx, CS);
    DeleteCriticalSection(&mut ctx, CS);
    assert_eq!(debug_info(&ctx), 0);
    // A forced one kept: deleting frees it and leaves NULL.
    assert!(InitializeCriticalSectionEx(
        &mut ctx,
        CS,
        0,
        FORCE_DEBUG_INFO
    ));
    DeleteCriticalSection(&mut ctx, CS);
    assert_eq!(debug_info(&ctx), 0);
}
