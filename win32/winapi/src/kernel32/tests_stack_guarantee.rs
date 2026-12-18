//! SetThreadStackGuarantee (vista.rs; review round 1 of crystc-fixes 8e75d679: implemented, not
//! refused). Expected values: Wine's dlls/kernel32/tests/thread.c test_SetThreadStackGuarantee
//! (lines 1167-1216), which carries Windows' values with no todo_wine; the reservation bound is
//! Wine's dlls/kernelbase/thread.c (a guarantee not below StackBase - DeallocationStack fails).

use super::*;

/// The TEB's GuaranteedStackBytes (x86).
const GUARANTEED_STACK_BYTES: u32 = 0xf78;
/// Where the test puts *StackSizeInBytes.
const SIZE_AT: u32 = 0x2_0000;

/// A context for thread `tid` with a TEB at `teb` whose stack reservation is `reserve` bytes.
fn thread(tid: u32, teb: u32, reserve: u32) -> runtime::Context {
    let mut ctx = crate::test_util::context();
    ctx.memory = runtime::Memory::leak_new(0x3_0000);
    ctx.memory.null_page = false;
    ctx.thread_id = tid;
    ctx.cpu.regs.fs_base = teb;
    let base = 0x0200_0000u32;
    ctx.memory.write::<u32>(teb + 4, base); // StackBase
    ctx.memory.write::<u32>(teb + 8, base - reserve); // StackLimit
    ctx
}

/// One call: (result, *size after, the TEB's GuaranteedStackBytes after).
fn call(ctx: &mut runtime::Context, size: u32) -> (bool, u32, u32) {
    ctx.memory.write::<u32>(SIZE_AT, size);
    let ret = SetThreadStackGuarantee(ctx, SIZE_AT);
    let teb = ctx.cpu.regs.fs_base;
    (
        ret,
        ctx.memory.read::<u32>(SIZE_AT),
        ctx.memory.read::<u32>(teb + GUARANTEED_STACK_BYTES),
    )
}

// Ported from Wine's dlls/kernel32/tests/thread.c test_SetThreadStackGuarantee (Windows values).
#[test]
fn set_thread_stack_guarantee_as_windows() {
    // Thread ids no other test uses: the guarantee is kept per thread id for the process.
    let mut ctx = thread(0x51a0_0001, 0x1_0000, 1 << 20);
    assert_eq!(call(&mut ctx, 0), (true, 0, 0));
    set_last_error(0);
    assert_eq!(call(&mut ctx, 0xdead_bef), (false, 0, 0));
    assert_eq!(last_error(), 87); // ERROR_INVALID_PARAMETER
    assert_eq!(call(&mut ctx, 200), (true, 0, 4096));
    assert_eq!(call(&mut ctx, 5000), (true, 4096, 8192));
    // Never lowered.
    assert_eq!(call(&mut ctx, 2000), (true, 8192, 8192));
    assert_eq!(call(&mut ctx, 10000), (true, 8192, 12288));
    assert_eq!(call(&mut ctx, 12288), (true, 12288, 12288));
    // A failed call still hands back the previous guarantee and keeps it.
    set_last_error(0);
    assert_eq!(call(&mut ctx, 0xdead_bef), (false, 12288, 12288));
    assert_eq!(last_error(), 87);

    // Another thread starts with no guarantee and doesn't see this one's.
    let mut other = thread(0x51a0_0002, 0x1_1000, 1 << 20);
    assert_eq!(call(&mut other, 0), (true, 0, 0));
    assert_eq!(call(&mut other, 1), (true, 0, 4096));
    assert_eq!(call(&mut ctx, 0), (true, 12288, 12288));
}

// Wine: dlls/kernelbase/thread.c SetThreadStackGuarantee: the rounded size must be below the
// whole reservation (StackBase - DeallocationStack).
#[test]
fn set_thread_stack_guarantee_is_bounded_by_the_reservation() {
    let mut ctx = thread(0x51a0_0003, 0x1_0000, 0x10_0000);
    set_last_error(0);
    assert_eq!(call(&mut ctx, 0x10_0000), (false, 0, 0));
    assert_eq!(last_error(), 87);
    // Rounded up to the reservation: also too big.
    assert_eq!(call(&mut ctx, 0x0f_f001), (false, 0, 0));
    assert_eq!(call(&mut ctx, 0x0f_f000), (true, 0, 0xf_f000));
}
