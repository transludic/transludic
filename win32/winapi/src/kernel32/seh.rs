//! Structured exception handling: RaiseException and RtlUnwind over the fs:[0] handler chain,
//! enough for Visual C++ exceptions (_CxxThrowException) and __try/__except
//! (_except_handler3) in translated code.
//!
//! RaiseException runs vectored handlers, SEH filters, and continue-execution handlers nested on
//! top of the live compiled frames, as Windows does. When a handler returns
//! ExceptionContinueExecution without redirecting elsewhere, control resumes directly in the
//! caller's live host frame with no unwind. Only the final transfer to a catch / `__except` block
//! (or an edited CONTEXT.Eip) becomes a single JUMP (`ctx.redirect`).
//!
//! RtlUnwind calls handlers in unwind mode, which always return, so it runs them nested.

use runtime::{Cont, Context};
use std::fmt::Write;

const EXCEPTION_NONCONTINUABLE: u32 = 1;
const EH_UNWINDING: u32 = 2;
const EH_EXIT_UNWIND: u32 = 4;
const STATUS_UNWIND: u32 = 0xc000_0027;
const CXX_EXCEPTION: u32 = 0xe06d_7363;

/// Where handlers called by RaiseException return to (see program::run).
pub const SEH_AFTER_HANDLER: u32 = 0xfafa_0001;
/// The handler of the dispatcher's own registration frame (see call_handler).
pub const SEH_NESTED_HANDLER: u32 = 0xfafa_0002;
/// Where vectored exception handlers called by the dispatcher return to (see call_vectored).
pub const VEH_AFTER_HANDLER: u32 = 0xfafa_0009;
/// Where 64-bit vectored exception handlers return to (see call_vectored64).
pub const VEH64_AFTER_HANDLER: u32 = 0xfafa_000a;

const RECORD_SIZE: u32 = 80; // EXCEPTION_RECORD: code flags record address nparams info[15]
const CONTEXT_SIZE: u32 = 0x2cc;
// Dispatch state after the record and context: current frame, dispatcher context, the
// dispatcher's registration frame (next, handler), the vectored handlers' EXCEPTION_POINTERS
// (record, context), the vectored handler running (its handle), and whether a vectored handler
// continuing the exception raises it again (RtlRaiseStatus's loop: 1; 0 for none).
const STATE_SIZE: u32 = 32;
const STATE_DISPATCHER_FRAME: u32 = 8;
const STATE_POINTERS: u32 = 16;
const STATE_VEH: u32 = 24;
const STATE_RERAISE: u32 = 28;
/// How far below the stack a raise puts its record, context and state (64 bytes of slack).
const RAISE_BELOW: u32 = 0x40 + RECORD_SIZE + CONTEXT_SIZE + STATE_SIZE;
/// The dispatch state's dispatcher context (its second DWORD), from the record.
const STATE_DISPATCHER_CONTEXT: u32 = RECORD_SIZE + CONTEXT_SIZE + 4;
/// A vectored handler's verdict: EXCEPTION_CONTINUE_EXECUTION (-1); anything else searches on.
const EXCEPTION_CONTINUE_EXECUTION: u32 = 0xffff_ffff;

// CONTEXT offsets.
const CTX_EDI: u32 = 0x9c;
const CTX_ESI: u32 = 0xa0;
const CTX_EBX: u32 = 0xa4;
const CTX_EDX: u32 = 0xa8;
const CTX_ECX: u32 = 0xac;
const CTX_EAX: u32 = 0xb0;
const CTX_EBP: u32 = 0xb4;
const CTX_EIP: u32 = 0xb8;
const CTX_EFLAGS: u32 = 0xc0;
const CTX_ESP: u32 = 0xc4;

fn chain_head(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(ctx.cpu.regs.fs_base)
}

fn set_chain_head(ctx: &mut Context, frame: u32) {
    let fs = ctx.cpu.regs.fs_base;
    ctx.memory.write::<u32>(fs, frame);
}

fn is_chain_end(frame: u32) -> bool {
    frame == 0 || frame == 0xffff_ffff
}

fn write_context(ctx: &mut Context, at: u32, eip: u32, esp: u32) {
    for o in (0..CONTEXT_SIZE).step_by(4) {
        ctx.memory.write::<u32>(at + o, 0);
    }
    let r = ctx.cpu.regs;
    ctx.memory.write::<u32>(at, 0x1_003f); // CONTEXT_FULL | FLOATING_POINT | DEBUG_REGISTERS...
    for (o, v) in [
        (CTX_EDI, r.edi),
        (CTX_ESI, r.esi),
        (CTX_EBX, r.ebx),
        (CTX_EDX, r.edx),
        (CTX_ECX, r.ecx),
        (CTX_EAX, r.eax),
        (CTX_EBP, r.ebp),
        (CTX_EIP, eip),
        (CTX_EFLAGS, ctx.cpu.flags.bits()),
        (CTX_ESP, esp),
    ] {
        ctx.memory.write::<u32>(at + o, v);
    }
}

/// A description of an exception for logs: the code, and for a C++ exception the thrown
/// type and, for UE1's `throw TCHAR*`, the message.
fn describe(ctx: &Context, record: u32) -> String {
    let code = ctx.memory.read::<u32>(record);
    let address = ctx.memory.read::<u32>(record + 12);
    let mut s = String::with_capacity(80);
    write!(s, "exception {code:#010x} at {address:#x}").unwrap();
    if code == CXX_EXCEPTION && ctx.memory.read::<u32>(record + 16) >= 3 {
        let object = ctx.memory.read::<u32>(record + 24);
        let throw_info = ctx.memory.read::<u32>(record + 28);
        // ThrowInfo: attributes, pmfnUnwind, pForwardCompat, pCatchableTypeArray.
        let types = (throw_info != 0)
            .then(|| ctx.memory.read::<u32>(throw_info + 12))
            .unwrap_or_default();
        if types != 0 && ctx.memory.read::<u32>(types) > 0 {
            let ct = ctx.memory.read::<u32>(types + 4);
            let td = ctx.memory.read::<u32>(ct + 4);
            if td != 0 {
                write!(s, " (C++ {})", ctx.memory.read_str(td + 8)).unwrap();
            }
        }
        // `throw L"..."`: the object holds a pointer to the string.
        if object != 0 {
            let p = ctx.memory.read::<u32>(object);
            if p > 0x1000 && (p as usize) < ctx.memory.bytes.len() {
                let msg = ctx.memory.read_wstr(p).to_string_lossy();
                if !msg.is_empty() && msg.chars().take(80).all(|c| !c.is_control()) {
                    write!(s, ": {:?}", msg.chars().take(200).collect::<String>()).unwrap();
                }
            }
        }
    }
    s
}

/// Set up the call of `frame`'s handler for the exception dispatch whose record is at `base`,
/// returning the handler's address.
fn call_handler(ctx: &mut Context, base: u32, frame: u32) -> u32 {
    if is_chain_end(frame) {
        let what = describe(ctx, base);
        panic!("unhandled {what}");
    }
    let state = base + RECORD_SIZE + CONTEXT_SIZE;
    ctx.memory.write::<u32>(state, frame);
    let handler = ctx.memory.read::<u32>(frame + 4);
    // Like Windows' dispatcher, register a frame of our own while the handler runs: the
    // Visual C++ runtime relies on it (_UnwindNestedFrames saves and re-links fs:[0] around
    // RtlUnwind, and _JumpToContinuation unlinks one frame, "NT's frame", before resuming).
    let d = state + STATE_DISPATCHER_FRAME;
    let head = chain_head(ctx);
    ctx.memory.write::<u32>(d, head);
    ctx.memory.write::<u32>(d + 4, SEH_NESTED_HANDLER);
    set_chain_head(ctx, d);
    ctx.cpu.regs.esp = base;
    // handler(record, frame, context, dispatcher_context), cdecl.
    ctx.push32(state + 4);
    ctx.push32(base + RECORD_SIZE);
    ctx.push32(frame);
    ctx.push32(base);
    ctx.push32(SEH_AFTER_HANDLER);
    handler
}

/// Raise an exception: build its record and context below the stack and start calling the
/// handlers. `ret` is where RaiseException would return to, `esp_after` the stack pointer
/// after it returns.
pub(crate) fn raise(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
) -> u32 {
    raise_with(ctx, code, flags, args, ret, esp_after, false)
}

/// RtlRaiseStatus (EnterCriticalSection's raise): `raise`, but a vectored handler continuing the
/// exception doesn't resume the raiser: the same record is dispatched again from the first
/// vectored handler, as Wine's raise_status loops `for (;;) RtlRaiseException(&rec)` and never
/// returns.
// Wine: dlls/ntdll/exception.c raise_status, RtlRaiseStatus
pub(crate) fn raise_status(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
) -> u32 {
    raise_with(ctx, code, flags, args, ret, esp_after, true)
}

/// Outcome of nested exception dispatch (`dispatch_exception` / `dispatch_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DispatchResult {
    /// A handler answered `ExceptionContinueExecution` with `Eip == ret` and `Esp == esp_after`:
    /// CONTEXT registers have been restored and the live compiled caller continues directly with
    /// no unwind or `ctx.redirect`.
    ContinueHere,
    /// A handler transferred control non-locally (`__except`, C++ catch continuation, `longjmp`,
    /// or `ExceptionContinueExecution` with an edited `Eip` / `Esp`). `ctx.cpu.regs` are already
    /// set for the target, and the caller issues the single final `JUMP` (`ctx.redirect`).
    Transfer(u32),
}

/// Build the EXCEPTION_RECORD, CONTEXT, and dispatch state below the guest stack and return `base`.
fn prepare_dispatch(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
    reraise: bool,
) -> u32 {
    let below = ctx.cpu.regs.esp.min(esp_after);
    let base = below.wrapping_sub(RAISE_BELOW) & !0xf;
    let at = |off: u32| base.wrapping_add(off);
    ctx.memory.write::<u32>(base, code);
    ctx.memory
        .write::<u32>(at(4), flags & EXCEPTION_NONCONTINUABLE);
    ctx.memory.write::<u32>(at(8), 0);
    ctx.memory.write::<u32>(at(12), ret);
    let n = args.len().min(15);
    ctx.memory.write::<u32>(at(16), n as u32);
    for (i, off) in (20u32..).step_by(4).take(15).enumerate() {
        ctx.memory
            .write::<u32>(at(off), args.get(i).copied().unwrap_or(0));
    }
    write_context(ctx, at(RECORD_SIZE), ret, esp_after);
    ctx.memory.write::<u32>(at(STATE_DISPATCHER_CONTEXT), 0);
    log::info!("RaiseException: {}", describe(ctx, base));
    if crate::bot::on() {
        crate::bot::event(format!(
            "{{\"kind\":\"exception\",\"code\":\"{code:#x}\",\"at\":\"{ret:#x}\"}}"
        ));
    }
    let state = base.wrapping_add(RECORD_SIZE + CONTEXT_SIZE);
    ctx.memory
        .write::<u32>(state.wrapping_add(STATE_POINTERS), base);
    ctx.memory.write::<u32>(
        state.wrapping_add(STATE_POINTERS + 4),
        base.wrapping_add(RECORD_SIZE),
    );
    ctx.memory
        .write::<u32>(state.wrapping_add(STATE_RERAISE), u32::from(reraise));
    base
}

/// Run vectored handlers and the `fs:[0]` SEH chain nested on top of live compiled frames.
/// Only a final non-local transfer returns `DispatchResult::Transfer(target)`.
pub(crate) fn dispatch_exception(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
) -> DispatchResult {
    dispatch_nested(ctx, code, flags, args, ret, esp_after, false)
}

/// `RtlRaiseStatus` (`EnterCriticalSection`'s raise): like `dispatch_exception`, except a vectored
/// handler returning `EXCEPTION_CONTINUE_EXECUTION` restarts dispatch from the first vectored
/// handler with the same record (Wine `raise_status`: `for (;;) RtlRaiseException(&rec)`).
pub(crate) fn dispatch_status(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
) -> DispatchResult {
    dispatch_nested(ctx, code, flags, args, ret, esp_after, true)
}

fn dispatch_nested(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
    reraise: bool,
) -> DispatchResult {
    let base = prepare_dispatch(ctx, code, flags, args, ret, esp_after, reraise);
    let state = base.wrapping_add(RECORD_SIZE + CONTEXT_SIZE);
    let ctx_addr = base.wrapping_add(RECORD_SIZE);
    let ptrs = state.wrapping_add(STATE_POINTERS);
    'dispatch: loop {
        // Phase 1: vectored exception handlers (stdcall(EXCEPTION_POINTERS *)).
        let mut idx = 0usize;
        loop {
            let picked = {
                let mut v = vectored();
                let mut i = idx;
                loop {
                    match v.get_mut(i) {
                        Some(e) if e.func == 0 => {
                            crate::faked::faked!(
                                "kernel32",
                                "vectored exception handler NULL: skipped (Windows: an access violation in the dispatcher)"
                            );
                            i = i.saturating_add(1);
                        }
                        Some(e) => {
                            e.count = e.count.saturating_add(1);
                            break Some((e.handle, e.func));
                        }
                        None => break None,
                    }
                }
            };
            let Some((handle, func)) = picked else {
                break;
            };
            ctx.memory
                .write::<u32>(state.wrapping_add(STATE_VEH), handle);
            ctx.cpu.regs.esp = base;
            let f = ctx.indirect32(func);
            let res = ctx.call_seh_handler(f, &[ptrs]);
            let (next_idx, free) = {
                let mut v = vectored();
                match v.iter().position(|e| e.handle == handle) {
                    Some(i) => {
                        if release(&mut v, i) {
                            v.remove(i);
                            (i, true)
                        } else {
                            (i.saturating_add(1), false)
                        }
                    }
                    None => (v.len(), false),
                }
            };
            if free {
                crate::d3dim::heap_free(ctx, handle);
            }
            match res {
                Err(target) => return DispatchResult::Transfer(target),
                Ok(()) => {
                    if ctx.cpu.regs.eax == EXCEPTION_CONTINUE_EXECUTION {
                        if ctx.memory.read::<u32>(state.wrapping_add(STATE_RERAISE)) != 0 {
                            log::info!("RaiseException (RtlRaiseStatus, continued): raised again");
                            continue 'dispatch;
                        }
                        let (eip, esp) = restore_context_regs(ctx, ctx_addr);
                        if eip == ret && esp == esp_after {
                            return DispatchResult::ContinueHere;
                        }
                        return DispatchResult::Transfer(eip);
                    }
                    idx = next_idx;
                }
            }
        }

        // Phase 2: frame-based SEH handlers on `fs:[0]` (cdecl(rec, frame, ctx, disp)).
        let mut frame = chain_head(ctx);
        loop {
            if is_chain_end(frame) {
                let what = describe(ctx, base);
                panic!("unhandled {what}");
            }
            ctx.memory.write::<u32>(state, frame);
            let handler = ctx.memory.read::<u32>(frame.wrapping_add(4));
            let d = state.wrapping_add(STATE_DISPATCHER_FRAME);
            let head = chain_head(ctx);
            ctx.memory.write::<u32>(d, head);
            ctx.memory
                .write::<u32>(d.wrapping_add(4), SEH_NESTED_HANDLER);
            set_chain_head(ctx, d);
            ctx.cpu.regs.esp = base;
            // Push cdecl args so `call_seh_handler` stops when `ret` returns to `base - 16`.
            for a in [state.wrapping_add(4), ctx_addr, frame, base] {
                ctx.push32(a);
            }
            let f = ctx.indirect32(handler);
            let res = ctx.call_seh_handler(f, &[]);
            match res {
                Err(target) => return DispatchResult::Transfer(target),
                Ok(()) => {
                    let prev_head = ctx.memory.read::<u32>(d);
                    set_chain_head(ctx, prev_head);
                    match ctx.cpu.regs.eax {
                        1 => {
                            // ExceptionContinueSearch: on to the next frame.
                            frame = ctx.memory.read::<u32>(frame);
                        }
                        0 => {
                            // ExceptionContinueExecution: resume with the (possibly edited) context.
                            if ctx.memory.read::<u32>(base.wrapping_add(4))
                                & EXCEPTION_NONCONTINUABLE
                                != 0
                            {
                                panic!(
                                    "handler continued a noncontinuable {}",
                                    describe(ctx, base)
                                );
                            }
                            let (eip, esp) = restore_context_regs(ctx, ctx_addr);
                            if eip == ret && esp == esp_after {
                                return DispatchResult::ContinueHere;
                            }
                            return DispatchResult::Transfer(eip);
                        }
                        verdict => panic!(
                            "exception handler disposition {verdict} for {}",
                            describe(ctx, base)
                        ),
                    }
                }
            }
        }
    }
}

fn raise_with(
    ctx: &mut Context,
    code: u32,
    flags: u32,
    args: &[u32],
    ret: u32,
    esp_after: u32,
    reraise: bool,
) -> u32 {
    let base = prepare_dispatch(ctx, code, flags, args, ret, esp_after, reraise);
    call_vectored(ctx, base, 0)
}

// ---- vectored exception handlers
//
// provenance: wine-informed dlls/ntdll/exception.c add_vectored_handler, remove_vectored_handler,
// call_vectored_handlers, dispatch_exception
// Wine: the vectored handlers run before the frame-based ones, first-added-with-`first` at the
// head; each gets an EXCEPTION_POINTERS; EXCEPTION_CONTINUE_EXECUTION resumes with the context
// (NtContinue, no noncontinuable check there) and stops the search, anything else goes on to the
// next one and then to the fs:[0] chain. The handle is a process-heap block (Wine's
// VECTORED_HANDLER, 16 bytes on 32-bit). Each entry has Wine's reference count: 1 while
// registered, one more while its handler runs; RemoveVectoredExceptionHandler drops one, so a
// handler removed while it runs stays in the list until it returns, and the search goes on
// after it (Wine's list_next of the running entry), whatever was added or removed meanwhile.

/// A registered vectored handler.
#[derive(Clone, Copy)]
struct Veh {
    handle: u32,
    func: u32,
    /// Wine's VECTORED_HANDLER count: registration plus running calls.
    count: u32,
}

/// The vectored exception handlers in call order.
static VECTORED: std::sync::Mutex<Vec<Veh>> = std::sync::Mutex::new(Vec::new());

fn vectored() -> std::sync::MutexGuard<'static, Vec<Veh>> {
    VECTORED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Drop one reference of the entry at `i`: true when none is left (the entry is to go).
fn release(v: &mut [Veh], i: usize) -> bool {
    v.get_mut(i).is_some_and(|e| {
        e.count = e.count.saturating_sub(1);
        e.count == 0
    })
}

/// Set up the call of the vectored handler at `index` (or, past the last, of the fs:[0] chain's
/// head) for the dispatch whose record is at `base`, returning its address.
fn call_vectored(ctx: &mut Context, base: u32, index: usize) -> u32 {
    let picked = {
        let mut v = vectored();
        let mut i = index;
        loop {
            match v.get_mut(i) {
                Some(e) if e.func == 0 => {
                    // Windows and Wine call it and fault in the dispatcher; returning here would
                    // leave the program with esp inside the exception's frame.
                    crate::faked::faked!(
                        "kernel32",
                        "vectored exception handler NULL: skipped (Windows: an access violation in the dispatcher)"
                    );
                    i = i.saturating_add(1);
                }
                Some(e) => {
                    e.count = e.count.saturating_add(1);
                    break Some((e.handle, e.func));
                }
                None => break None,
            }
        }
    };
    let Some((handle, func)) = picked else {
        let head = chain_head(ctx);
        return call_handler(ctx, base, head);
    };
    let state = base.wrapping_add(RECORD_SIZE + CONTEXT_SIZE);
    ctx.memory
        .write::<u32>(state.wrapping_add(STATE_VEH), handle);
    ctx.cpu.regs.esp = base;
    // handler(EXCEPTION_POINTERS *), stdcall: on return esp is `base` again.
    ctx.push32(state.wrapping_add(STATE_POINTERS));
    ctx.push32(VEH_AFTER_HANDLER);
    func
}

/// Restore GPRs and flags from the (possibly edited) CONTEXT at `c`, returning `(eip, esp)`.
fn restore_context_regs(ctx: &mut Context, c: u32) -> (u32, u32) {
    let m = &ctx.memory;
    let r = &mut ctx.cpu.regs;
    r.edi = m.read::<u32>(c.wrapping_add(CTX_EDI));
    r.esi = m.read::<u32>(c.wrapping_add(CTX_ESI));
    r.ebx = m.read::<u32>(c.wrapping_add(CTX_EBX));
    r.edx = m.read::<u32>(c.wrapping_add(CTX_EDX));
    r.ecx = m.read::<u32>(c.wrapping_add(CTX_ECX));
    r.eax = m.read::<u32>(c.wrapping_add(CTX_EAX));
    r.ebp = m.read::<u32>(c.wrapping_add(CTX_EBP));
    r.esp = m.read::<u32>(c.wrapping_add(CTX_ESP));
    let eip = m.read::<u32>(c.wrapping_add(CTX_EIP));
    let eflags = m.read::<u32>(c.wrapping_add(CTX_EFLAGS));
    let esp = r.esp;
    ctx.cpu.flags = runtime::Flags::from_bits_truncate(eflags);
    (eip, esp)
}

/// Resume after an exception with the (possibly edited) CONTEXT at `c`.
fn continue_with_context(ctx: &mut Context, c: u32) -> Cont {
    let (eip, _) = restore_context_regs(ctx, c);
    ctx.indirect32(eip)
}

/// Where a vectored handler returns to: act on its verdict in eax.
pub fn veh_after_handler(ctx: &mut Context) -> Cont {
    // The handler popped our address and its argument: esp is the dispatch's base again.
    let base = ctx.cpu.regs.esp;
    let state = base.wrapping_add(RECORD_SIZE + CONTEXT_SIZE);
    let handle = ctx.memory.read::<u32>(state.wrapping_add(STATE_VEH));
    // The next handler: the one after this one (still listed: its running call holds a
    // reference), found by handle, whatever the handler added or removed meanwhile.
    let (next, free) = {
        let mut v = vectored();
        match v.iter().position(|e| e.handle == handle) {
            Some(i) => {
                if release(&mut v, i) {
                    // Removed while it ran: gone now.
                    v.remove(i);
                    (i, true)
                } else {
                    (i.saturating_add(1), false)
                }
            }
            None => (v.len(), false),
        }
    };
    if free {
        crate::d3dim::heap_free(ctx, handle);
    }
    if ctx.cpu.regs.eax == EXCEPTION_CONTINUE_EXECUTION {
        if ctx.memory.read::<u32>(state.wrapping_add(STATE_RERAISE)) != 0 {
            // RtlRaiseStatus never returns: the same record again, from the first handler.
            // (Wine's loop captures a fresh context there; this one keeps the handler's edits.)
            log::info!("RaiseException (RtlRaiseStatus, continued): raised again");
            let to = call_vectored(ctx, base, 0);
            return ctx.indirect32(to);
        }
        return continue_with_context(ctx, base.wrapping_add(RECORD_SIZE));
    }
    let to = call_vectored(ctx, base, next);
    ctx.indirect32(to)
}

/// AddVectoredExceptionHandler: a handle (non-NULL) for RemoveVectoredExceptionHandler, NULL
/// when the process heap is full.
// Wine: dlls/ntdll/exception.c RtlAddVectoredExceptionHandler (add_vectored_handler)
#[win32_derive::dllexport]
pub fn AddVectoredExceptionHandler(ctx: &mut Context, First: u32, Handler: u32) -> u32 {
    let handle = crate::d3dim::heap_alloc(ctx, 16);
    if handle != 0 {
        ctx.memory.write::<u32>(handle.wrapping_add(8), Handler);
        let mut v = vectored();
        let e = Veh {
            handle,
            func: Handler,
            count: 1,
        };
        if First != 0 {
            v.insert(0, e);
        } else {
            v.push(e);
        }
    }
    handle
}

/// RemoveVectoredExceptionHandler: TRUE when `Handle` was registered (and is now gone).
// Wine: dlls/ntdll/exception.c RtlRemoveVectoredExceptionHandler (remove_vectored_handler)
#[win32_derive::dllexport]
pub fn RemoveVectoredExceptionHandler(ctx: &mut Context, Handle: u32) -> u32 {
    // Wine: the reference goes; a handler that is running stays listed (and its block
    // allocated) until it returns (veh_after_handler).
    let (found, free) = {
        let mut v = vectored();
        match v.iter().position(|e| e.handle == Handle) {
            Some(i) => {
                if release(&mut v, i) {
                    v.remove(i);
                    (true, true)
                } else {
                    (true, false)
                }
            }
            None => (false, false),
        }
    };
    if free {
        crate::d3dim::heap_free(ctx, Handle);
    }
    u32::from(found)
}

const EXCEPTION_INT_DIVIDE_BY_ZERO: u32 = 0xc000_0094;

/// runtime's divide-error hook (Context::divide_error, issue 1526): a zero divisor raises
/// EXCEPTION_INT_DIVIDE_BY_ZERO through the handler chain, the record's ExceptionAddress and the
/// CONTEXT's Eip the faulting instruction (a fault, so ContinueExecution retries it), no
/// parameters; the first handler runs next.
// provenance: wine-informed dlls/ntdll/unix/signal_i386.c fpe_handler
// Wine: TRAP_x86_DIVIDE -> EXCEPTION_INT_DIVIDE_BY_ZERO, ExceptionAddress = EIP. Wine raises the
// same code for a quotient overflow (the same trap); we keep the translation's truncated
// result for that instead (faked!, logged), so a game whose emulation overflows somewhere keeps
// running as before rather than dying in its CRT's filter.
pub fn seh_divide_error(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
    if !zero {
        crate::faked::faked!(
            "kernel32",
            "integer divide overflow: truncated, no EXCEPTION_INT_DIVIDE_BY_ZERO raised (issue 1526)"
        );
        return runtime::default_divide_error(ctx, ip, next, zero);
    }
    let esp = ctx.cpu.regs.esp;
    let to = match dispatch_exception(ctx, EXCEPTION_INT_DIVIDE_BY_ZERO, 0, &[], ip, esp) {
        DispatchResult::ContinueHere => ip,
        DispatchResult::Transfer(target) => target,
    };
    if to != next || ctx.cpu.regs.esp != esp {
        ctx.unwinding = true;
        ctx.jumped = true;
    }
    Some(to)
}

const EXCEPTION_ILLEGAL_INSTRUCTION: u32 = 0xc000_001d;

/// runtime's invalid-opcode hook (Context::illegal_instruction, deusex-web issue 2821): bytes
/// that are no instruction (or ud2) raise EXCEPTION_ILLEGAL_INSTRUCTION through the handler
/// chain, the record's ExceptionAddress and the CONTEXT's Eip the instruction itself (a fault),
/// no parameters; the first handler runs next. A program probing for an instruction set inside
/// a __try gets its handler, and one that jumped into data dies in its own unhandled-exception
/// filter with this code, as on Windows.
// provenance: wine-informed dlls/ntdll/unix/signal_i386.c segv_handler
// Wine: TRAP_x86_PRIVINFLT -> EXCEPTION_ILLEGAL_INSTRUCTION, ExceptionAddress = EIP.
pub fn seh_illegal_instruction(ctx: &mut Context, ip: u32) -> Option<u32> {
    log::warn!(
        "invalid opcode at {ip:#x} ({:02x?}): EXCEPTION_ILLEGAL_INSTRUCTION raised",
        ctx.memory.read::<[u8; 8]>(ip)
    );
    let esp = ctx.cpu.regs.esp;
    let to = match dispatch_exception(ctx, EXCEPTION_ILLEGAL_INSTRUCTION, 0, &[], ip, esp) {
        DispatchResult::ContinueHere => ip,
        DispatchResult::Transfer(target) => target,
    };
    ctx.unwinding = true;
    ctx.jumped = true;
    Some(to)
}

// ---- 64-bit trap exception delivery through vectored handlers (deusex-web issue 3123).
//
// x64 ABI structs (winnt.h):
// - EXCEPTION_RECORD64: 152 bytes (padded to 0xa0 for 16-byte CONTEXT alignment):
//     +0x00 ExceptionCode (u32), +0x04 ExceptionFlags (u32), +0x08 ExceptionRecord (u64),
//     +0x10 ExceptionAddress (u64), +0x18 NumberParameters (u32), +0x20 ExceptionInformation[15]
// - CONTEXT64: 0x4d0 bytes, 16-byte aligned:
//     +0x30 ContextFlags (u32), +0x34 MxCsr (u32), +0x44 EFlags (u32),
//     +0x78..+0xf8 Rax..R15 (16 x u64), +0xf8 Rip (u64), +0x1a0..+0x2a0 Xmm0..Xmm15 (16 x u128)
// - EXCEPTION_POINTERS64: 16 bytes (+0x00 ExceptionRecord u64, +0x08 ContextRecord u64).

#[cfg(feature = "x64")]
mod veh64 {
    use super::*;

    const RECORD64_SIZE: u32 = 0xa0;
    const CONTEXT64_SIZE: u32 = 0x4d0;
    const STATE64_SIZE: u32 = 0x20;
    const STATE64_HANDLE: u32 = 0x10;
    const STATE64_CODE: u32 = 0x14;
    const STATE64_IP: u32 = 0x18;
    const RAISE64_BELOW: u32 = 0x80 + RECORD64_SIZE + CONTEXT64_SIZE + STATE64_SIZE;

    const CTX64_FLAGS: u32 = 0x30;
    const CTX64_MXCSR: u32 = 0x34;
    const CTX64_EFLAGS: u32 = 0x44;
    const CTX64_RAX: u32 = 0x78;
    const CTX64_RIP: u32 = 0xf8;
    const CTX64_XMM0: u32 = 0x1a0;
    const CONTEXT_AMD64_FULL: u32 = 0x0010_000f;

    fn write_context64(ctx: &mut Context, at: u32, rip: u32) {
        for o in (0..CONTEXT64_SIZE).step_by(4) {
            ctx.memory.write::<u32>(at.wrapping_add(o), 0);
        }
        ctx.memory
            .write::<u32>(at.wrapping_add(CTX64_FLAGS), CONTEXT_AMD64_FULL);
        ctx.memory
            .write::<u32>(at.wrapping_add(CTX64_MXCSR), 0x1f80);
        ctx.memory
            .write::<u32>(at.wrapping_add(CTX64_EFLAGS), ctx.cpu.flags.bits());
        let r = &ctx.cpu64.regs;
        let gprs = [
            r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r8, r.r9, r.r10, r.r11,
            r.r12, r.r13, r.r14, r.r15,
        ];
        for (i, v) in gprs.into_iter().enumerate() {
            ctx.memory
                .write::<u64>(at.wrapping_add(CTX64_RAX + 8 * i as u32), v);
        }
        ctx.memory
            .write::<u64>(at.wrapping_add(CTX64_RIP), rip as u64);
        let xmm = ctx.cpu64.xmm;
        for (i, v) in xmm.into_iter().enumerate() {
            ctx.memory
                .write::<u128>(at.wrapping_add(CTX64_XMM0 + 16 * i as u32), v);
        }
    }

    fn continue_with_context64(ctx: &mut Context, c: u32) -> Cont {
        let m = &ctx.memory;
        let mut gprs = [0u64; 16];
        for (i, slot) in gprs.iter_mut().enumerate() {
            *slot = m.read::<u64>(c.wrapping_add(CTX64_RAX + 8 * i as u32));
        }
        let eflags = m.read::<u32>(c.wrapping_add(CTX64_EFLAGS));
        let rip = m.read::<u64>(c.wrapping_add(CTX64_RIP)) as u32;
        let mut xmm = [0u128; 16];
        for (i, slot) in xmm.iter_mut().enumerate() {
            *slot = m.read::<u128>(c.wrapping_add(CTX64_XMM0 + 16 * i as u32));
        }
        let r = &mut ctx.cpu64.regs;
        [
            r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r8, r.r9, r.r10, r.r11,
            r.r12, r.r13, r.r14, r.r15,
        ] = gprs;
        ctx.cpu.flags = runtime::Flags::from_bits_truncate(eflags);
        ctx.cpu64.xmm = xmm;
        ctx.indirect32(rip)
    }

    fn call_vectored64(ctx: &mut Context, base: u32, index: usize) -> Option<u32> {
        let picked = {
            let mut v = vectored();
            let mut i = index;
            loop {
                match v.get_mut(i) {
                    Some(e) if e.func == 0 => {
                        crate::faked::faked!(
                            "kernel32",
                            "vectored exception handler NULL: skipped (Windows: an access violation in the dispatcher)"
                        );
                        i = i.saturating_add(1);
                    }
                    Some(e) => {
                        e.count = e.count.saturating_add(1);
                        break Some((e.handle, e.func));
                    }
                    None => break None,
                }
            }
        };
        let (handle, func) = picked?;
        let state = base.wrapping_add(RECORD64_SIZE + CONTEXT64_SIZE);
        ctx.memory
            .write::<u32>(state.wrapping_add(STATE64_HANDLE), handle);
        // Win64 ABI: rcx = EXCEPTION_POINTERS*, 32-byte shadow space below `base` (16-byte
        // aligned), then return address pushed so rsp % 16 == 8 at handler entry.
        ctx.cpu64.regs.rcx = state as u64;
        ctx.cpu64.regs.rsp = base.wrapping_sub(0x20) as u64;
        ctx.push64(VEH64_AFTER_HANDLER as u64);
        Some(func)
    }

    pub fn trap(ctx: &mut Context, code: u32, ip: u32) -> Option<u32> {
        if vectored().is_empty() {
            return None;
        }
        let base = (ctx.cpu64.regs.rsp as u32).wrapping_sub(RAISE64_BELOW) & !0xf;
        for o in (0..RECORD64_SIZE).step_by(4) {
            ctx.memory.write::<u32>(base.wrapping_add(o), 0);
        }
        ctx.memory.write::<u32>(base, code);
        ctx.memory.write::<u64>(base.wrapping_add(0x10), ip as u64);
        let cx = base.wrapping_add(RECORD64_SIZE);
        write_context64(ctx, cx, ip);
        let state = cx.wrapping_add(CONTEXT64_SIZE);
        ctx.memory.write::<u64>(state, base as u64);
        ctx.memory.write::<u64>(state.wrapping_add(8), cx as u64);
        ctx.memory
            .write::<u32>(state.wrapping_add(STATE64_CODE), code);
        ctx.memory.write::<u32>(state.wrapping_add(STATE64_IP), ip);
        call_vectored64(ctx, base, 0)
    }

    pub fn after_handler(ctx: &mut Context) -> Cont {
        let base = (ctx.cpu64.regs.rsp as u32).wrapping_add(0x20);
        let cx = base.wrapping_add(RECORD64_SIZE);
        let state = cx.wrapping_add(CONTEXT64_SIZE);
        let handle = ctx.memory.read::<u32>(state.wrapping_add(STATE64_HANDLE));
        let (next, free) = {
            let mut v = vectored();
            match v.iter().position(|e| e.handle == handle) {
                Some(i) => {
                    if release(&mut v, i) {
                        v.remove(i);
                        (i, true)
                    } else {
                        (i.saturating_add(1), false)
                    }
                }
                None => (v.len(), false),
            }
        };
        if free {
            crate::d3dim::heap_free(ctx, handle);
        }
        if ctx.cpu64.regs.rax as u32 == EXCEPTION_CONTINUE_EXECUTION {
            return continue_with_context64(ctx, cx);
        }
        if let Some(to) = call_vectored64(ctx, base, next) {
            return ctx.indirect32(to);
        }
        let code = ctx.memory.read::<u32>(state.wrapping_add(STATE64_CODE));
        let ip = ctx.memory.read::<u32>(state.wrapping_add(STATE64_IP));
        runtime::note_failure("trap64", ip);
        panic!("unhandled exception {code:#010x} at {ip:#x}");
    }
}

/// runtime's 64-bit trap hook (Context::trap64, deusex-web issue 3123): delivers `int3`
/// (`0x80000003`), `int1` (`0x80000004`) and `ud2` (`0xc000001d`) through registered
/// vectored exception handlers with an x64 EXCEPTION_RECORD and CONTEXT.
pub fn seh64_trap(ctx: &mut Context, code: u32, ip: u32) -> Option<u32> {
    #[cfg(feature = "x64")]
    {
        veh64::trap(ctx, code, ip)
    }
    #[cfg(not(feature = "x64"))]
    {
        let _ = (ctx, code, ip);
        None
    }
}

/// Where a 64-bit vectored handler returns to: act on its verdict in eax.
pub fn veh64_after_handler(ctx: &mut Context) -> Cont {
    #[cfg(feature = "x64")]
    {
        veh64::after_handler(ctx)
    }
    #[cfg(not(feature = "x64"))]
    {
        let _ = ctx;
        unreachable!("veh64_after_handler called without feature x64")
    }
}

/// RaiseException (a raw builtin: it runs handlers nested and only sets ctx.redirect on a final
/// non-local transfer). Called like any builtin, with a marker return address at [esp] and the
/// real one in eip_context.
pub fn RaiseException_stdcall(ctx: &mut Context) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.cpu.regs.eip_context;
    let code = ctx.memory.read::<u32>(esp + 4);
    let flags = ctx.memory.read::<u32>(esp + 8);
    // provenance: wine-informed dlls/kernelbase/debug.c RaiseException
    // Wine: the parameters are copied only when there are some and a pointer to them
    // (`if (count && args)`), at most EXCEPTION_MAXIMUM_PARAMETERS; NULL args is 0 parameters.
    let pargs = ctx.memory.read::<u32>(esp + 16);
    let nargs = if pargs == 0 {
        0
    } else {
        ctx.memory.read::<u32>(esp + 12).min(15)
    };
    let args: Vec<u32> = (0..nargs)
        .map(|i| {
            if pargs != 0 {
                ctx.memory.read::<u32>(pargs + 4 * i)
            } else {
                0
            }
        })
        .collect();
    match dispatch_exception(ctx, code, flags, &args, ret, esp + 4 + 16) {
        DispatchResult::ContinueHere => {}
        DispatchResult::Transfer(target) => ctx.redirect = target,
    }
    Cont(Context::return_from_x86, 0)
}

/// Where a handler called by RaiseException returns to: act on its verdict in eax.
pub fn seh_after_handler(ctx: &mut Context) -> Cont {
    // The handler's `ret` popped our address; its cdecl arguments are still on the stack.
    let base = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    let state = base + RECORD_SIZE + CONTEXT_SIZE;
    let frame = ctx.memory.read::<u32>(state);
    // Unlink the dispatcher's frame (see call_handler).
    let d = state + STATE_DISPATCHER_FRAME;
    let next = ctx.memory.read::<u32>(d);
    set_chain_head(ctx, next);
    match ctx.cpu.regs.eax {
        1 => {
            // ExceptionContinueSearch: on to the next frame.
            let next = ctx.memory.read::<u32>(frame);
            let handler = call_handler(ctx, base, next);
            ctx.indirect32(handler)
        }
        0 => {
            // ExceptionContinueExecution: resume with the (possibly edited) context.
            if ctx.memory.read::<u32>(base + 4) & EXCEPTION_NONCONTINUABLE != 0 {
                panic!("handler continued a noncontinuable {}", describe(ctx, base));
            }
            continue_with_context(ctx, base + RECORD_SIZE)
        }
        d => panic!(
            "exception handler disposition {d} for {}",
            describe(ctx, base)
        ),
    }
}

/// The dispatcher frame's handler: nothing to do, for exceptions or unwinds.
pub fn seh_nested_handler(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32(); // cdecl: the caller removes the arguments
    ctx.cpu.regs.eax = 1; // ExceptionContinueSearch
    ctx.indirect32(ret)
}

// provenance: wine-informed dlls/ntdll/signal_i386.c __regs_RtlUnwind (lines 302-356) (borderline: see plans/PROVENANCE_INVENTORY.md)
// Wine: dlls/ntdll/signal_i386.c __regs_RtlUnwind
/// RtlUnwind: call each handler above `TargetFrame` in unwind mode and unlink it. Unwind
/// handlers run destructors and __finally blocks and return, so they run nested.
#[win32_derive::dllexport]
pub fn RtlUnwind(
    ctx: &mut Context,
    TargetFrame: u32,
    _TargetIp: u32,
    ExceptionRecord: u32,
    ReturnValue: u32,
) {
    // The callers (_global_unwind2, __CxxFrameHandler) continue right after the call, which is
    // where TargetIp points.
    let saved = ctx.cpu.regs;
    // Wine's RtlUnwind captures the caller's CONTEXT: Eip is where RtlUnwind returns to, Esp
    // the stack pointer after it returns (stdcall, 4 arguments), and Eax the return value
    // (`context->Eax = retval`). A call from translated code has a marker at [esp] and the
    // real return address in eip_context (as the dllexport wrapper's trace has it).
    let ret = match ctx.memory.read::<u32>(saved.esp) {
        runtime::RETURN_FROM_X86_ADDR32 => saved.eip_context,
        r => r,
    };
    let record = if ExceptionRecord != 0 {
        ExceptionRecord
    } else {
        // Wine: code STATUS_UNWIND, flags 0, no nested record or parameters, and the address
        // the CONTEXT's Eip.
        let base = (ctx.cpu.regs.esp - 0x40 - RECORD_SIZE) & !0xf;
        for o in (0..RECORD_SIZE).step_by(4) {
            ctx.memory.write::<u32>(base + o, 0);
        }
        ctx.memory.write::<u32>(base, STATUS_UNWIND);
        ctx.memory.write::<u32>(base.wrapping_add(12), ret);
        ctx.cpu.regs.esp = base;
        base
    };
    let mut flags = ctx.memory.read::<u32>(record + 4) | EH_UNWINDING;
    if TargetFrame == 0 {
        flags |= EH_EXIT_UNWIND;
    }
    ctx.memory.write::<u32>(record + 4, flags);
    // A CONTEXT and a dispatcher context for the handlers, below everything in use.
    let ctx_addr = (ctx.cpu.regs.esp - 0x40 - CONTEXT_SIZE - 16) & !0xf;
    write_context(ctx, ctx_addr, ret, saved.esp.wrapping_add(20));
    ctx.memory
        .write::<u32>(ctx_addr.wrapping_add(CTX_EAX), ReturnValue);
    ctx.cpu.regs.esp = ctx_addr;
    let mut frame = chain_head(ctx);
    while !is_chain_end(frame) && frame != TargetFrame {
        let handler = ctx.memory.read::<u32>(frame + 4);
        let esp = ctx.cpu.regs.esp;
        // Handlers are cdecl: push the arguments here so that call32_x86's run ends when the
        // handler returns (it waits for esp to come back to where it was).
        for a in [ctx_addr + CONTEXT_SIZE, ctx_addr, frame, record] {
            ctx.push32(a);
        }
        let f = ctx.indirect32(handler);
        ctx.call32_x86(f, vec![]);
        ctx.cpu.regs.esp = esp;
        let next = ctx.memory.read::<u32>(frame);
        set_chain_head(ctx, next);
        frame = next;
    }
    // provenance: wine-informed dlls/ntdll/signal_i386.c RtlUnwind
    // Wine's RtlUnwind resumes the caller through NtContinue(context): the registers it was
    // called with, and the CONTEXT's Eax, which starts as ReturnValue and which handlers may
    // change (Wine's ntdll test_unwind: a handler's `context->Eax += 1` is what it returns).
    let mut regs = saved;
    regs.eax = ctx.memory.read::<u32>(ctx_addr.wrapping_add(CTX_EAX));
    ctx.cpu.regs = regs;
}

#[cfg(test)]
#[path = "seh_divide_tests.rs"]
mod tests_divide;

#[cfg(test)]
#[path = "seh_illegal_tests.rs"]
mod tests_illegal;

#[cfg(test)]
#[path = "seh_refused_tests.rs"]
mod tests_refused;

#[cfg(test)]
mod tests {
    // provenance: wine-data dlls/ntdll/tests/exception.c test_unwind, unwind_handler (i386 test
    // expectations)
    use super::*;
    use crate::test_util::{CALLBACK_C, ON_CALLBACK, RET, STACK, context, push_call};
    use std::{cell::RefCell, rc::Rc};

    const FS: u32 = 0x5000;
    const FRAME2: u32 = 0x5100; // frames[0]: the newer one, the chain's head
    const FRAME1: u32 = 0x5108; // frames[1]

    #[test]
    fn exception_description() {
        let mut ctx = context();
        let record = 0x5000;
        ctx.memory.write::<u32>(record, 5);
        ctx.memory.write::<u32>(record + 12, 0x10ab);
        assert_eq!(describe(&ctx, record), "exception 0x00000005 at 0x10ab");
        ctx.memory.write::<u32>(record, CXX_EXCEPTION);
        ctx.memory.write::<u32>(record + 16, 3);
        ctx.memory.write::<u32>(record + 24, 0);
        ctx.memory.write::<u32>(record + 28, 0);
        assert_eq!(describe(&ctx, record), "exception 0xe06d7363 at 0x10ab");

        // ThrowInfo, catchable type array, catchable type and descriptor.
        ctx.memory.write::<u32>(record + 28, 0x5100);
        ctx.memory.write::<u32>(0x510c, 0x5200);
        ctx.memory.write::<u32>(0x5200, 1);
        ctx.memory.write::<u32>(0x5204, 0x5300);
        ctx.memory.write::<u32>(0x5304, 0x5400);
        let ty = "LongName".repeat(16);
        ctx.memory[0x5408..][..ty.len()].copy_from_slice(ty.as_bytes());
        ctx.memory.write::<u8>(0x5408 + ty.len() as u32, 0);
        ctx.memory.write::<u32>(record + 24, 0x5500);
        ctx.memory.write::<u32>(0x5500, 0x5600);
        for (i, c) in "hello\0".encode_utf16().enumerate() {
            ctx.memory.write::<u16>(0x5600 + 2 * i as u32, c);
        }
        assert_eq!(
            describe(&ctx, record),
            format!("exception 0xe06d7363 at 0x10ab (C++ {ty}): \"hello\"")
        );
    }

    /// What each unwind handler saw: (frame, code, flags, ExceptionAddress, context Eip,
    /// context Eax, context Esp). Like Wine's unwind_handler, it adds 1 to the CONTEXT's Eax and returns
    /// ExceptionContinueSearch.
    fn unwind_handlers() -> Rc<RefCell<Vec<[u32; 7]>>> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx, _, a| {
                let (rec, frame, cx) = (a[0], a[1], a[2]);
                let m = &ctx.memory;
                s.borrow_mut().push([
                    frame,
                    m.read::<u32>(rec),
                    m.read::<u32>(rec + 4),
                    m.read::<u32>(rec + 12),
                    m.read::<u32>(cx + CTX_EIP),
                    m.read::<u32>(cx + CTX_EAX),
                    m.read::<u32>(cx + CTX_ESP),
                ]);
                let eax = m.read::<u32>(cx + CTX_EAX);
                ctx.memory.write::<u32>(cx + CTX_EAX, eax.wrapping_add(1));
                ctx.cpu.regs.eax = 1; // ExceptionContinueSearch
            }))
        });
        seen
    }

    /// RtlUnwind called as the guest would: its arguments and a return address (RET) on the
    /// stack. The eax it leaves.
    fn rtl_unwind(ctx: &mut Context, target: u32, record: u32, retval: u32) -> u32 {
        let esp = ctx.cpu.regs.esp;
        push_call(ctx, &[target, RET, record, retval]);
        ctx.cpu.regs.eax = 0x1234_5678;
        RtlUnwind(ctx, target, RET, record, retval);
        assert_eq!(
            ctx.cpu.regs.esp,
            esp - 20,
            "registers restored as at the call"
        );
        ctx.cpu.regs.esp = esp;
        ctx.cpu.regs.eax
    }

    fn two_frames() -> Context {
        let mut ctx = context();
        ctx.cpu.regs.fs_base = FS;
        // frame1 above the original chain end, frame2 above frame1 (Wine test_unwind).
        ctx.memory.write::<u32>(FRAME1, 0xffff_ffff);
        ctx.memory.write::<u32>(FRAME1 + 4, CALLBACK_C);
        ctx.memory.write::<u32>(FRAME2, FRAME1);
        ctx.memory.write::<u32>(FRAME2 + 4, CALLBACK_C);
        ctx.memory.write::<u32>(FS, FRAME2);
        ctx
    }

    /// Wine test_unwind: unwinding to the current frame calls nothing and returns the value;
    /// unwinding to frame1 calls frame2's handler with STATUS_UNWIND, a CONTEXT whose Eip is
    /// where RtlUnwind returns to and whose Eax is the return value, and RtlUnwind returns
    /// the handler's edited Eax (0xDEAD0001), leaving frame1 at the head.
    #[test]
    fn rtl_unwind_as_wine_test_unwind() {
        let mut ctx = two_frames();
        let seen = unwind_handlers();

        assert_eq!(rtl_unwind(&mut ctx, FRAME2, 0, 0xDEAD_0000), 0xDEAD_0000);
        assert_eq!(ctx.memory.read::<u32>(FS), FRAME2);
        assert!(seen.borrow().is_empty(), "no handler below the target");

        assert_eq!(rtl_unwind(&mut ctx, FRAME1, 0, 0xDEAD_0000), 0xDEAD_0001);
        assert_eq!(ctx.memory.read::<u32>(FS), FRAME1);
        assert_eq!(
            *seen.borrow(),
            vec![[
                FRAME2,
                STATUS_UNWIND,
                EH_UNWINDING,
                RET,
                RET,
                0xDEAD_0000,
                STACK, // after RtlUnwind returns
            ]]
        );
        ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    }

    /// A NULL target frame unwinds the whole chain with EH_EXIT_UNWIND (Wine __regs_RtlUnwind:
    /// `EH_UNWINDING | (pEndFrame ? 0 : EH_EXIT_UNWIND)`), each handler seeing the Eax the
    /// previous one left; a caller's record is used as given, its flags or-ed.
    #[test]
    fn rtl_unwind_exit_unwind_with_record() {
        let mut ctx = two_frames();
        let seen = unwind_handlers();
        let rec = 0x5200;
        for o in (0..RECORD_SIZE).step_by(4) {
            ctx.memory.write::<u32>(rec + o, 0);
        }
        ctx.memory.write::<u32>(rec, CXX_EXCEPTION);
        ctx.memory.write::<u32>(rec + 4, EXCEPTION_NONCONTINUABLE);
        ctx.memory.write::<u32>(rec + 12, 0x4242);

        assert_eq!(rtl_unwind(&mut ctx, 0, rec, 7), 9);
        assert_eq!(ctx.memory.read::<u32>(FS), 0xffff_ffff);
        let flags = EXCEPTION_NONCONTINUABLE | EH_UNWINDING | EH_EXIT_UNWIND;
        assert_eq!(
            *seen.borrow(),
            vec![
                [FRAME2, CXX_EXCEPTION, flags, 0x4242, RET, 7, STACK],
                [FRAME1, CXX_EXCEPTION, flags, 0x4242, RET, 8, STACK],
            ]
        );
        assert_eq!(ctx.memory.read::<u32>(rec + 4), flags);
        ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    }

    /// RaiseException as Wine's kernelbase debug.c has it (and deusex-web's
    /// tools/wineprobe/kernel32_seh.wine.txt): only EXCEPTION_NONCONTINUABLE of
    /// the flags is kept; the parameters are copied only when there's a count and a pointer
    /// (`if (count && args)`), at most EXCEPTION_MAXIMUM_PARAMETERS (15); the first handler
    /// is called with (record, frame, context, dispatcher) and the CONTEXT resumes at the
    /// caller.
    #[test]
    fn raise_exception_record_as_wine() {
        let args_at = 0x5400u32;
        for (count, pargs, want_n) in [
            (20, args_at, 15),
            (3, args_at, 3),
            (3, 0, 0),
            (0, args_at, 0),
        ] {
            let mut ctx = two_frames();
            for i in 0..20u32 {
                ctx.memory.write::<u32>(args_at + 4 * i, 0x100 + i);
            }
            let esp = ctx.cpu.regs.esp;
            let seen = Rc::new(RefCell::new(false));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    assert_eq!(addr, CALLBACK_C, "the head frame's handler runs first");
                    let sp = ctx.cpu.regs.esp;
                    let m = &ctx.memory;
                    let (rec, frame, cx) = (a[0], a[1], a[2]);
                    assert_eq!(frame, FRAME2);
                    assert_eq!(
                        [
                            m.read::<u32>(rec),
                            m.read::<u32>(rec + 4),
                            m.read::<u32>(rec + 8),
                            m.read::<u32>(rec + 12)
                        ],
                        // Flags 0xfffffffe keep nothing (Wine probe tools/wineprobe/kernel32_seh:
                        // "raise flags fffffffe: ... flags 0").
                        [0xE000_0001, 0, 0, 0x4321]
                    );
                    assert_eq!(
                        m.read::<u32>(rec + 16),
                        want_n,
                        "count {count}, args {pargs:#x}"
                    );
                    for i in 0..15u32 {
                        let want = if i < want_n { 0x100 + i } else { 0 };
                        assert_eq!(m.read::<u32>(rec + 20 + 4 * i), want, "parameter {i}");
                    }
                    assert_eq!(
                        m.read::<u32>(cx + CTX_EIP),
                        0x4321,
                        "the CONTEXT resumes at the caller"
                    );
                    assert_eq!(
                        m.read::<u32>(cx + CTX_ESP),
                        esp,
                        "with its arguments popped"
                    );
                    // The dispatcher's own frame heads the chain while the handler runs.
                    let head = m.read::<u32>(FS);
                    assert_eq!(
                        [m.read::<u32>(head), m.read::<u32>(head + 4)],
                        [FRAME2, SEH_NESTED_HANDLER]
                    );
                    assert!(sp < esp - 0x40, "the record is below the caller's stack");
                    *s.borrow_mut() = true;
                    ctx.cpu.regs.eax = 0; // ExceptionContinueExecution
                }))
            });
            push_call(&mut ctx, &[0xE000_0001, 0xffff_fffe, count, pargs]);
            ctx.memory
                .write::<u32>(ctx.cpu.regs.esp, runtime::RETURN_FROM_X86_ADDR32);
            ctx.cpu.regs.eip_context = 0x4321;
            RaiseException_stdcall(&mut ctx);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            assert!(*seen.borrow(), "the head frame's handler ran");
            assert_eq!(ctx.redirect, 0, "ContinueExecution resumes without unwind");
            assert_eq!(ctx.cpu.regs.esp, esp, "caller stack restored");
            assert_eq!(
                ctx.memory.read::<u32>(FS),
                FRAME2,
                "dispatcher frame unlinked after handler returned"
            );
        }
    }

    #[cfg(feature = "x64")]
    #[test]
    fn seh64_trap_delivers_codes_context_and_continues() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::seh64_trap_delivers_codes_context_and_continues"
            ),
            || {
                let mut ctx = context();
                crate::kernel32::init_state(0x40_0000, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
                ctx.cpu.long_mode = true;
                // No handlers registered: returns None.
                assert_eq!(seh64_trap(&mut ctx, 0x8000_0003, 0x40_1234), None);

                const HANDLER1: u32 = 0x40_2000;
                const HANDLER2: u32 = 0x40_2100;
                const RESUME_IP: u32 = 0x40_1235;
                fn handler1_block(_: &mut Context) -> Cont {
                    Cont(handler1_block, 0)
                }
                fn handler2_block(_: &mut Context) -> Cont {
                    Cont(handler2_block, 0)
                }
                fn resume_block(_: &mut Context) -> Cont {
                    Cont(resume_block, 0)
                }
                ctx.blocks = runtime::CodeMap::made(&[
                    (HANDLER1, handler1_block as runtime::ContFn),
                    (HANDLER2, handler2_block as runtime::ContFn),
                    (RESUME_IP, resume_block as runtime::ContFn),
                ]);

                let h1 = AddVectoredExceptionHandler(&mut ctx, 0, HANDLER1);
                let h2 = AddVectoredExceptionHandler(&mut ctx, 0, HANDLER2);
                assert!(h1 != 0 && h2 != 0);

                for (code, ip) in [
                    (0x8000_0003u32, 0x40_1234u32), // int3
                    (0x8000_0004u32, 0x40_1240u32), // int1
                    (0xc000_001du32, 0x40_1250u32), // ud2
                ] {
                    ctx.cpu64.regs.rsp = STACK as u64;
                    ctx.cpu64.regs.rax = 0x1111_2222_3333_4444;
                    ctx.cpu64.regs.r15 = 0xaaaa_bbbb_cccc_dddd;
                    ctx.cpu.flags = runtime::Flags::CF | runtime::Flags::ZF;
                    ctx.cpu64.xmm[0] = 0x0123_4567_89ab_cdef_fedc_ba98_7654_3210;

                    let first = seh64_trap(&mut ctx, code, ip);
                    assert_eq!(first, Some(HANDLER1));
                    // Win64 ABI: rsp % 16 == 8 at handler entry, return address is VEH64_AFTER_HANDLER.
                    let entry_rsp = ctx.cpu64.regs.rsp as u32;
                    assert_eq!(entry_rsp & 0xf, 8);
                    assert_eq!(
                        ctx.memory.read::<u64>(entry_rsp),
                        VEH64_AFTER_HANDLER as u64
                    );

                    let ptrs = ctx.cpu64.regs.rcx as u32;
                    let rec = ctx.memory.read::<u64>(ptrs) as u32;
                    let cx = ctx.memory.read::<u64>(ptrs + 8) as u32;
                    assert_eq!(cx & 0xf, 0, "CONTEXT64 must be 16-byte aligned");
                    assert_eq!(ctx.memory.read::<u32>(rec), code);
                    assert_eq!(ctx.memory.read::<u64>(rec + 0x10), ip as u64);
                    assert_eq!(ctx.memory.read::<u64>(cx + 0x78), 0x1111_2222_3333_4444);
                    assert_eq!(ctx.memory.read::<u64>(cx + 0xf0), 0xaaaa_bbbb_cccc_dddd);
                    assert_eq!(ctx.memory.read::<u64>(cx + 0xf8), ip as u64);
                    assert_eq!(
                        ctx.memory.read::<u32>(cx + 0x44),
                        (runtime::Flags::CF | runtime::Flags::ZF).bits()
                    );
                    assert_eq!(
                        ctx.memory.read::<u128>(cx + 0x1a0),
                        0x0123_4567_89ab_cdef_fedc_ba98_7654_3210
                    );

                    // Handler 1 returns EXCEPTION_CONTINUE_SEARCH (0) -> dispatches to Handler 2.
                    let ret_addr = ctx.pop64() as u32;
                    assert_eq!(ret_addr, VEH64_AFTER_HANDLER);
                    ctx.cpu64.regs.rax = 0;
                    let next = veh64_after_handler(&mut ctx);
                    assert!(std::ptr::fn_addr_eq(
                        next.0,
                        handler2_block as runtime::ContFn
                    ));

                    // Handler 2 edits Rax and Rip and returns EXCEPTION_CONTINUE_EXECUTION (-1).
                    ctx.memory.write::<u64>(cx + 0x78, 0x9999_8888_7777_6666);
                    ctx.memory.write::<u64>(cx + 0xf8, RESUME_IP as u64);
                    let _ = ctx.pop64();
                    ctx.cpu64.regs.rax = EXCEPTION_CONTINUE_EXECUTION as u64;
                    let resumed = veh64_after_handler(&mut ctx);
                    assert!(std::ptr::fn_addr_eq(
                        resumed.0,
                        resume_block as runtime::ContFn
                    ));
                    assert_eq!(ctx.cpu64.regs.rax, 0x9999_8888_7777_6666);
                    assert_eq!(ctx.cpu64.regs.r15, 0xaaaa_bbbb_cccc_dddd);
                    assert_eq!(ctx.cpu64.regs.rsp, STACK as u64);
                    assert_eq!(ctx.cpu.flags, runtime::Flags::CF | runtime::Flags::ZF);
                }

                assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, h1), 1);
                assert_eq!(RemoveVectoredExceptionHandler(&mut ctx, h2), 1);
            },
        );
    }
}
