//! Vectored exception handlers and the exception EnterCriticalSection raises on a LockSemaphore
//! that isn't a handle. Expected values from Wine's tests: kernel32 sync.c test_crit_section
//! (3007-3022: LockCount 0 and LockSemaphore 0xdeadbeef make EnterCriticalSection raise
//! STATUS_INVALID_HANDLE, noncontinuable, no parameters, to the vectored handler, with LockCount
//! left nonzero). The handle checks are ntdll exception.c test_vectored_continue_handler's
//! (10231-10264: handles non-NULL and distinct; removing one twice, or an unknown one, fails),
//! which tests the continue-handler list: Wine's add_vectored_handler / remove_vectored_handler
//! serve both lists. The vectored handlers' order, verdicts and reference counts (a handler
//! removed while it runs stays listed until it returns) follow Wine's ntdll exception.c
//! call_vectored_handlers / remove_vectored_handler / dispatch_exception; a continued
//! EnterCriticalSection exception raised again, Wine's ntdll exception.c raise_status (RtlRaiseStatus
//! loops on RtlRaiseException and never returns).

use super::*;
use crate::test_util::{CALLBACK_1, CALLBACK_C, ON_CALLBACK, context, in_own_process};
use std::{cell::RefCell, rc::Rc};

const CS: u32 = 0x2000;
const FS: u32 = 0x5000;
const FRAME: u32 = 0x5100;
// Distinct 1-arg stdcall VEH handler addresses (`VEH` uses `CALLBACK_1`; `VEH2` and `VEH3` are
// registered in `setup()` with the same 1-arg stdcall convention).
const VEH: u32 = CALLBACK_1;
const VEH2: u32 = 0x40_1000;
const VEH3: u32 = 0x40_2000;

fn veh_cb<const ADDR: u32>(ctx: &mut runtime::Context) -> runtime::Cont {
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.memory.read::<u32>(esp);
    let arg0 = ctx.memory.read::<u32>(esp + 4);
    let mut f = ON_CALLBACK.with(|c| c.borrow_mut().take());
    if let Some(f) = f.as_mut() {
        f(ctx, ADDR, [arg0, 0, 0, 0, 0]);
    }
    ON_CALLBACK.with(|c| *c.borrow_mut() = f);
    ctx.cpu.regs.esp = esp + 8; // stdcall(EXCEPTION_POINTERS*) pops return address + 1 arg
    ctx.indirect32(ret)
}

fn setup() -> runtime::Context {
    let mut ctx = context();
    ctx.blocks = runtime::CodeMap::join([
        ctx.blocks,
        runtime::CodeMap::made(&[
            (VEH2, veh_cb::<VEH2> as runtime::ContFn),
            (VEH3, veh_cb::<VEH3> as runtime::ContFn),
        ]),
    ]);
    init_state(0x40_0000, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    ctx.thread_id = 1;
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
    ctx.memory.write::<u32>(FRAME + 4, CALLBACK_C);
    ctx.memory.write::<u32>(FS, FRAME);
    ctx
}

/// EnterCriticalSection(CS) as a program's call: the builtin's redirect, if any. The call's
/// return address (eip_context: tc passes the call's next_ip) is CALLBACK_C, an address with a
/// block: a continued exception resumes there, so the test's dispatch must resolve it.
fn enter(ctx: &mut runtime::Context) -> u32 {
    ctx.push32(CS);
    ctx.call_builtin(CALLBACK_C, EnterCriticalSection_stdcall);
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
            let order = Rc::new(RefCell::new(Vec::<u32>::new()));
            let rec_seen = Rc::new(RefCell::new(0u32));
            let ord = order.clone();
            let rec_s = rec_seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    ord.borrow_mut().push(addr);
                    if addr == VEH {
                        assert_ne!(ctx.memory.read::<u32>(CS + 4), 0, "LockCount (sync.c 3016)");
                        let ptrs = a[0];
                        let m = &ctx.memory;
                        let (rec, cx) = (m.read::<u32>(ptrs), m.read::<u32>(ptrs + 4));
                        assert_eq!(
                            m.read::<u32>(rec),
                            0xc000_0008,
                            "STATUS_INVALID_HANDLE (3017)"
                        );
                        assert_eq!(m.read::<u32>(rec + 16), 0, "no parameters (3018)");
                        assert_eq!(m.read::<u32>(rec + 4), 1, "EXCEPTION_NONCONTINUABLE (3019)");
                        assert_ne!(cx, 0);
                        *rec_s.borrow_mut() = rec;
                        // Search on (returns 0): the fs:[0] chain runs next.
                        ctx.cpu.regs.eax = 0;
                    } else if addr == CALLBACK_C {
                        assert_eq!(a[0], *rec_s.borrow(), "SEH gets same record");
                        assert_eq!(a[1], FRAME, "SEH gets head frame");
                        ctx.redirect = CALLBACK_C;
                    }
                }))
            });
            assert_eq!(enter(&mut ctx), CALLBACK_C, "final SEH transfer redirected");
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            assert_eq!(*order.borrow(), vec![VEH, CALLBACK_C]);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, veh), 1);
        },
    );
}

/// EXCEPTION_CONTINUE_EXECUTION from a vectored handler resumes with the context in place
/// (no redirect / unwind when Eip and Esp match the caller).
#[test]
fn vectored_handler_continues_execution() {
    in_own_process(
        concat!(module_path!(), "::vectored_handler_continues_execution"),
        || {
            let mut ctx = setup();
            AddVectoredExceptionHandler(&mut ctx, 0, VEH);
            ctx.cpu.regs.ebx = 0x1234;
            let esp = ctx.cpu.regs.esp;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    assert_eq!(addr, VEH);
                    ctx.cpu.regs.ebx = 0;
                    ctx.cpu.regs.eax = 0xffff_ffff; // EXCEPTION_CONTINUE_EXECUTION
                }))
            });
            let res = dispatch_exception(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            assert_eq!(res, DispatchResult::ContinueHere);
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

/// The dispatch goes on after the running handler whatever it adds or removes (Wine
/// call_vectored_handlers: list_next of the running entry, which its reference keeps listed): a
/// handler added at the head meanwhile isn't called, the running one isn't called twice, and one
/// that removes itself is followed by the next, then really removed once it returns.
#[test]
fn dispatch_goes_on_after_the_running_handler() {
    in_own_process(
        concat!(
            module_path!(),
            "::dispatch_goes_on_after_the_running_handler"
        ),
        || {
            let mut ctx = setup();
            let a = AddVectoredExceptionHandler(&mut ctx, 0, VEH);
            let b = AddVectoredExceptionHandler(&mut ctx, 0, VEH2);
            let esp = ctx.cpu.regs.esp;
            let order = Rc::new(RefCell::new(Vec::<u32>::new()));
            let added_c = Rc::new(RefCell::new(0u32));
            let ord = order.clone();
            let c_cell = added_c.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    ord.borrow_mut().push(addr);
                    if addr == VEH {
                        // A adds C at the head, then searches on: B, not A again and not C.
                        *c_cell.borrow_mut() = AddVectoredExceptionHandler(ctx, 1, VEH3);
                        ctx.cpu.regs.eax = 0;
                    } else if addr == VEH2 {
                        // B removes itself while it runs: still TRUE; the search goes on to the chain.
                        assert_eq!(RemoveVectoredExceptionHandler(ctx, b), 1);
                        ctx.cpu.regs.eax = 0;
                    } else if addr == CALLBACK_C {
                        // fs:[0] chain after the last vectored handler: continue execution.
                        ctx.cpu.regs.eax = 0;
                    }
                }));
            });
            let res = dispatch_exception(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(res, DispatchResult::ContinueHere);
            assert_eq!(*order.borrow(), vec![VEH, VEH2, CALLBACK_C]);
            let c = *added_c.borrow();
            assert_ne!(c, 0);
            // B is gone once it returned; A and C stay.
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, b), 0);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, a), 1);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, c), 1);

            // A removing itself mid-dispatch is followed by the next one, not skipped past.
            let mut ctx = setup();
            let a = AddVectoredExceptionHandler(&mut ctx, 0, VEH);
            let b = AddVectoredExceptionHandler(&mut ctx, 0, VEH2);
            let esp = ctx.cpu.regs.esp;
            let order = Rc::new(RefCell::new(Vec::<u32>::new()));
            let ord = order.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    ord.borrow_mut().push(addr);
                    if addr == VEH {
                        assert_eq!(RemoveVectoredExceptionHandler(ctx, a), 1);
                        ctx.cpu.regs.eax = 0;
                    } else if addr == VEH2 {
                        ctx.cpu.regs.eax = 0xffff_ffff; // EXCEPTION_CONTINUE_EXECUTION
                    }
                }));
            });
            let res = dispatch_exception(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(res, DispatchResult::ContinueHere);
            assert_eq!(*order.borrow(), vec![VEH, VEH2]);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, a), 0);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, b), 1);
        },
    );
}

/// A NULL vectored handler is skipped (faked!; Windows faults in the dispatcher): the next
/// handler, or the fs:[0] chain, gets the exception, never a jump to address 0.
#[test]
fn null_vectored_handler_is_skipped() {
    in_own_process(
        concat!(module_path!(), "::null_vectored_handler_is_skipped"),
        || {
            let mut ctx = setup();
            let n = AddVectoredExceptionHandler(&mut ctx, 0, 0);
            assert_ne!(n, 0);
            let esp = ctx.cpu.regs.esp;
            let order = Rc::new(RefCell::new(Vec::<u32>::new()));
            let ord = order.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    ord.borrow_mut().push(addr);
                    ctx.cpu.regs.eax = 0; // ExceptionContinueExecution on the frame handler
                }));
            });
            let res = dispatch_exception(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(res, DispatchResult::ContinueHere);
            assert_eq!(*order.borrow(), vec![CALLBACK_C], "the frame handler");

            // A NULL one ahead of a real one: the real one runs.
            let n2 = AddVectoredExceptionHandler(&mut ctx, 0, VEH2);
            let esp = ctx.cpu.regs.esp;
            order.borrow_mut().clear();
            let ord = order.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    ord.borrow_mut().push(addr);
                    ctx.cpu.regs.eax = 0xffff_ffff; // EXCEPTION_CONTINUE_EXECUTION
                }));
            });
            let res = dispatch_exception(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(res, DispatchResult::ContinueHere);
            assert_eq!(*order.borrow(), vec![VEH2]);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, n), 1);
            assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, n2), 1);
        },
    );
}

/// A vectored handler continuing EnterCriticalSection's exception gets the same exception again
/// (Wine exception.c raise_status: `for (;;) RtlRaiseException(&rec)`, so RtlEnterCriticalSection
/// never reaches `done:`): the first vectored handler is called with the same record, and the
/// section stays another thread's.
#[test]
fn continued_enter_raises_again() {
    in_own_process(
        concat!(module_path!(), "::continued_enter_raises_again"),
        || {
            let mut ctx = setup();
            assert!(InitializeCriticalSectionEx(&mut ctx, CS, 0, 0));
            ctx.memory.write::<u32>(CS + 16, 0xdead_beef); // LockSemaphore
            ctx.memory.write::<u32>(CS + 4, 0); // LockCount
            ctx.memory.write::<u32>(CS + 12, 7); // OwningThread: another thread
            let _a = AddVectoredExceptionHandler(&mut ctx, 1, VEH);
            let calls = Rc::new(RefCell::new(Vec::<u32>::new()));
            let cs = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    assert_eq!(addr, VEH);
                    let rec = ctx.memory.read::<u32>(a[0]);
                    assert_eq!(ctx.memory.read::<u32>(rec), 0xc000_0008);
                    assert_eq!(ctx.memory.read::<u32>(CS + 12), 7, "OwningThread unchanged");
                    assert_eq!(
                        ctx.memory.read::<u32>(CS + 8),
                        0,
                        "RecursionCount unchanged"
                    );
                    let mut list = cs.borrow_mut();
                    list.push(rec);
                    if list.len() == 1 {
                        // First time: answer EXCEPTION_CONTINUE_EXECUTION -> RtlRaiseStatus
                        // must raise the exact same record again!
                        ctx.cpu.regs.eax = 0xffff_ffff;
                    } else {
                        // Second time: stop the loop via non-local transfer.
                        ctx.redirect = CALLBACK_C;
                    }
                }))
            });
            assert_eq!(enter(&mut ctx), CALLBACK_C);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            let list = calls.borrow();
            assert_eq!(list.len(), 2, "VEH called twice on RtlRaiseStatus continue");
            assert_eq!(list[0], list[1], "the same record raised again");
        },
    );
}

/// H99: `dispatch_exception` releases the current handler and acquires the next handler's
/// reference atomically under ONE `vectored()` lock, so a concurrent `AddVectoredExceptionHandler`
/// prepend from another thread cannot shift indices and run an already-visited handler twice.
#[test]
fn h99_concurrent_prepend_during_veh_never_runs_handler_twice() {
    crate::test_util::in_own_process_with_env(
        concat!(
            module_path!(),
            "::h99_concurrent_prepend_during_veh_never_runs_handler_twice"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut ctx = setup();
            let a = AddVectoredExceptionHandler(&mut ctx, 0, VEH);
            let b = AddVectoredExceptionHandler(&mut ctx, 0, VEH2);
            assert_ne!(a, 0);
            assert_ne!(b, 0);

            let (in_veh_tx, in_veh_rx) = std::sync::mpsc::channel::<()>();
            let (prepended_tx, prepended_rx) = std::sync::mpsc::channel::<u32>();
            let mem2 = ctx.memory.unsafe_clone();
            let prepender = std::thread::spawn(move || {
                in_veh_rx.recv().unwrap();
                let mut wctx = context();
                wctx.memory = mem2;
                let h = AddVectoredExceptionHandler(&mut wctx, 1, VEH3);
                prepended_tx.send(h).unwrap();
            });

            let order = Rc::new(RefCell::new(Vec::<u32>::new()));
            let ord = order.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    ord.borrow_mut().push(addr);
                    if addr == VEH {
                        in_veh_tx.send(()).unwrap();
                        let h = prepended_rx.recv().unwrap();
                        assert_ne!(h, 0);
                        ctx.cpu.regs.eax = 0; // EXCEPTION_CONTINUE_SEARCH
                    } else if addr == VEH2 {
                        ctx.cpu.regs.eax = 0xffff_ffff; // EXCEPTION_CONTINUE_EXECUTION
                    } else {
                        ctx.cpu.regs.eax = 0;
                    }
                }));
            });

            let esp = ctx.cpu.regs.esp;
            let res = dispatch_exception(&mut ctx, 0xe000_0001, 0, &[], CALLBACK_C, esp);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            prepender.join().unwrap();

            assert_eq!(res, DispatchResult::ContinueHere);
            assert_eq!(
                *order.borrow(),
                vec![VEH, VEH2],
                "H99: concurrent prepend shifted VEH dispatch and re-ran a handler"
            );
        },
    );
}

/// sync.c 3014-3017 as interpreted code: `if (!(code = setjmp(buf))) EnterCriticalSection(&cs);`
/// with a vectored handler that leaves by longjmp(buf, ExceptionCode). setjmp's second result is
/// that code, STATUS_INVALID_HANDLE, and the stack is setjmp's. (With 0 there the program enters
/// again without end: the second pass stops at the ud2.)
#[test]
fn longjmp_out_of_enters_exception_keeps_its_value() {
    use runtime::{Cont, RETURN_FROM_X86_ADDR32};
    const SETJMP: u32 = 0xfafb_0000;
    const LONGJMP: u32 = 0xfafb_0010;
    const ENTER: u32 = 0xfafb_0020;
    const CODE: u32 = 0x3000;
    const HANDLER: u32 = 0x3100;
    const BUF: u32 = 0x3200;
    const PASS: u32 = 0x3300;
    fn put(ctx: &mut runtime::Context, at: &mut u32, bytes: &[u8]) {
        for &b in bytes {
            ctx.memory.write::<u8>(*at, b);
            *at += 1;
        }
    }
    fn push(ctx: &mut runtime::Context, at: &mut u32, v: u32) {
        put(ctx, at, &[0x68]);
        put(ctx, at, &v.to_le_bytes());
    }
    fn call(ctx: &mut runtime::Context, at: &mut u32, to: u32) {
        let next = *at + 5;
        put(ctx, at, &[0xe8]);
        put(ctx, at, &to.wrapping_sub(next).to_le_bytes());
    }
    in_own_process(
        concat!(
            module_path!(),
            "::longjmp_out_of_enters_exception_keeps_its_value"
        ),
        || {
            runtime::interp_api::set_heap_code(true);
            let mut ctx = setup();
            ctx.blocks = runtime::CodeMap::made(&[
                (SETJMP, crate::msvcrt::_setjmp3_stdcall as runtime::ContFn),
                (LONGJMP, crate::msvcrt::longjmp_stdcall),
                (ENTER, EnterCriticalSection_stdcall),
                (RETURN_FROM_X86_ADDR32, |ctx| ctx.return_from_x86()),
            ]);
            assert!(InitializeCriticalSectionEx(&mut ctx, CS, 0, 0));
            ctx.memory.write::<u32>(CS + 16, 0xdead_beef); // LockSemaphore
            ctx.memory.write::<u32>(CS + 4, 0); // LockCount
            AddVectoredExceptionHandler(&mut ctx, 1, HANDLER);
            ctx.memory.write::<u32>(PASS, 1);

            let c = &mut ctx;
            let mut at = CODE;
            push(c, &mut at, BUF);
            call(c, &mut at, SETJMP);
            put(c, &mut at, &[0x83, 0xc4, 0x04]); // add esp, 4
            put(c, &mut at, &[0x85, 0xc0]); // test eax, eax
            put(c, &mut at, &[0x75, 0x14]); // jnz: the ret below
            put(c, &mut at, &[0xff, 0x0d]); // dec dword [PASS]
            put(c, &mut at, &PASS.to_le_bytes());
            put(c, &mut at, &[0x78, 0x0a]); // js: the ud2 below
            push(c, &mut at, CS);
            call(c, &mut at, ENTER);
            put(c, &mut at, &[0x0f, 0x0b]); // ud2: entered twice, or no exception
            put(c, &mut at, &[0xc3]); // ret
            let mut at = HANDLER;
            put(c, &mut at, &[0x8b, 0x44, 0x24, 0x04]); // mov eax, [esp+4]: EXCEPTION_POINTERS
            put(c, &mut at, &[0x8b, 0x00]); // mov eax, [eax]: the record
            put(c, &mut at, &[0xff, 0x30]); // push dword [eax]: ExceptionCode
            push(c, &mut at, BUF);
            call(c, &mut at, LONGJMP);
            put(c, &mut at, &[0x0f, 0x0b]); // ud2

            let esp = ctx.cpu.regs.esp;
            ctx.call32_x86(Cont(runtime::Context::enter_func, CODE), vec![]);
            assert_eq!(ctx.cpu.regs.eax, 0xc000_0008, "setjmp's second result");
            assert_eq!(ctx.cpu.regs.esp, esp, "the stack is setjmp's");
        },
    );
}
