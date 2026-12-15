//! Vectored exception handlers and the exception EnterCriticalSection raises on a LockSemaphore
//! that isn't a handle. Expected values from Wine's tests: kernel32 sync.c test_crit_section
//! (3007-3022: LockCount 0 and LockSemaphore 0xdeadbeef make EnterCriticalSection raise
//! STATUS_INVALID_HANDLE, noncontinuable, no parameters, to the vectored handler, with LockCount
//! left nonzero) and ntdll exception.c test_vectored_continue_handler (10242-10265: handles are
//! non-NULL and distinct; removing one twice, or an unknown one, fails). The vectored handlers'
//! order and verdicts follow Wine's ntdll exception.c call_vectored_handlers / dispatch_exception.

use super::*;
use crate::test_util::{CALLBACK_C, context, in_own_process};

const CS: u32 = 0x2000;
const FS: u32 = 0x5000;
const FRAME: u32 = 0x5100;
const VEH: u32 = 0x1500;

fn setup() -> runtime::Context {
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    ctx.thread_id = 1;
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
    ctx.memory.write::<u32>(FRAME + 4, CALLBACK_C);
    ctx.memory.write::<u32>(FS, FRAME);
    ctx
}

/// EnterCriticalSection(CS) as a program's call: the builtin's redirect, if any.
fn enter(ctx: &mut runtime::Context) -> u32 {
    ctx.push32(CS);
    ctx.call_builtin(0x40_1000, EnterCriticalSection_stdcall);
    std::mem::take(&mut ctx.redirect)
}

#[test]
fn vectored_handler_handles() {
    in_own_process(
        concat!(module_path!(), "::vectored_handler_handles"),
        || {
            let mut ctx = setup();
            let h1 = AddVectoredExceptionHandler(&mut ctx, 1, 0xdead_beef);
            let h2 = AddVectoredExceptionHandler(&mut ctx, 1, 0xdead_beef);
            assert_ne!(h1, 0);
            assert_ne!(h2, 0);
            assert_ne!(h1, h2);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, h1), 1);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, h2), 1);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, h1), 0);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, 0x1122_3344), 0);
        },
    );
}

#[test]
fn enter_with_a_bad_lock_semaphore_raises() {
    in_own_process(
        concat!(module_path!(), "::enter_with_a_bad_lock_semaphore_raises"),
        || {
            let mut ctx = setup();
            assert!(InitializeCriticalSectionEx(&mut ctx, CS, 0, 0));
            ctx.memory.write::<u32>(CS + 16, 0xdead_beef); // LockSemaphore
            ctx.memory.write::<u32>(CS + 4, 0); // LockCount
            let veh = AddVectoredExceptionHandler(&mut ctx, 1, VEH);
            let esp = ctx.cpu.regs.esp;
            assert_eq!(enter(&mut ctx), VEH, "the vectored handler runs first");
            assert_ne!(ctx.memory.read::<u32>(CS + 4), 0, "LockCount (sync.c 3016)");
            let sp = ctx.cpu.regs.esp;
            let m = &ctx.memory;
            assert_eq!(m.read::<u32>(sp), VEH_AFTER_HANDLER);
            let ptrs = m.read::<u32>(sp + 4);
            let (rec, cx) = (m.read::<u32>(ptrs), m.read::<u32>(ptrs + 4));
            assert_eq!(
                m.read::<u32>(rec),
                0xc000_0008,
                "STATUS_INVALID_HANDLE (3017)"
            );
            assert_eq!(m.read::<u32>(rec + 16), 0, "no parameters (3018)");
            assert_eq!(m.read::<u32>(rec + 4), 1, "EXCEPTION_NONCONTINUABLE (3019)");
            assert_eq!(
                m.read::<u32>(rec + 12),
                0x40_1000,
                "ExceptionAddress: the caller"
            );
            assert_eq!(
                m.read::<u32>(cx + 0xc4),
                esp,
                "Context.Esp: after the stdcall return"
            );

            // The handler searches on (returns 0, popping its argument): the fs:[0] chain is next.
            ctx.cpu.regs.esp = sp + 8;
            ctx.cpu.regs.eax = 0;
            veh_after_handler(&mut ctx);
            let sp = ctx.cpu.regs.esp;
            assert_eq!(ctx.memory.read::<u32>(sp), SEH_AFTER_HANDLER);
            assert_eq!(ctx.memory.read::<u32>(sp + 4), rec);
            assert_eq!(ctx.memory.read::<u32>(sp + 8), FRAME);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, veh), 1);
        },
    );
}

/// EXCEPTION_CONTINUE_EXECUTION from a vectored handler resumes with the context.
#[test]
fn vectored_handler_continues_execution() {
    in_own_process(
        concat!(module_path!(), "::vectored_handler_continues_execution"),
        || {
            let mut ctx = setup();
            AddVectoredExceptionHandler(&mut ctx, 0, VEH);
            ctx.cpu.regs.ebx = 0x1234;
            let esp = ctx.cpu.regs.esp;
            // (Eip: an address with a block, which the test's dispatch can resolve.)
            let to = raise(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            assert_eq!(to, VEH);
            let sp = ctx.cpu.regs.esp;
            ctx.cpu.regs.esp = sp + 8;
            ctx.cpu.regs.eax = 0xffff_ffff;
            ctx.cpu.regs.ebx = 0;
            veh_after_handler(&mut ctx);
            assert_eq!(ctx.cpu.regs.esp, esp);
            assert_eq!(ctx.cpu.regs.ebx, 0x1234);
        },
    );
}

/// A section whose LockCount says held with no LockSemaphore (a zeroed section: Wine would wait
/// on the address for good) is entered as before (faked!), without an exception.
#[test]
fn zeroed_section_is_entered() {
    in_own_process(
        concat!(module_path!(), "::zeroed_section_is_entered"),
        || {
            let mut ctx = setup();
            for i in 0..6 {
                ctx.memory.write::<u32>(CS + 4 * i, 0);
            }
            assert_eq!(enter(&mut ctx), 0);
            assert_eq!(ctx.memory.read::<u32>(CS + 12), 1, "OwningThread");
            assert_eq!(ctx.memory.read::<u32>(CS + 8), 1, "RecursionCount");
        },
    );
}
