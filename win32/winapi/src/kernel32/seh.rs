//! Structured exception handling: RaiseException and RtlUnwind over the fs:[0] handler chain,
//! enough for Visual C++ exceptions (_CxxThrowException) and __try/__except
//! (_except_handler3) in translated code.
//!
//! RaiseException doesn't call handlers from Rust (a nested run loop would never be left when
//! a C++ catch transfers control to its continuation instead of returning). It sets up each
//! handler call on the guest stack, with a return address at SEH_AFTER_HANDLER, and redirects
//! execution to the handler. seh_after_handler, a hand-written continuation at that address,
//! looks at the handler's verdict and calls the next handler or resumes. A catch never comes
//! back: its continuation simply carries on in the main loop.
//!
//! RtlUnwind calls handlers in unwind mode, which always return, so it runs them nested.

use runtime::{Cont, Context};

const EXCEPTION_NONCONTINUABLE: u32 = 1;
const EH_UNWINDING: u32 = 2;
const EH_EXIT_UNWIND: u32 = 4;
const STATUS_UNWIND: u32 = 0xc000_0027;
const CXX_EXCEPTION: u32 = 0xe06d_7363;

/// Where handlers called by RaiseException return to (see program::run).
pub const SEH_AFTER_HANDLER: u32 = 0xfafa_0001;
/// The handler of the dispatcher's own registration frame (see call_handler).
pub const SEH_NESTED_HANDLER: u32 = 0xfafa_0002;

const RECORD_SIZE: u32 = 80; // EXCEPTION_RECORD: code flags record address nparams info[15]
const CONTEXT_SIZE: u32 = 0x2cc;
// Dispatch state after the record and context: current frame, dispatcher context, and the
// dispatcher's registration frame (next, handler).
const STATE_SIZE: u32 = 16;
const STATE_DISPATCHER_FRAME: u32 = 8;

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
    let mut s = format!("exception {code:#010x} at {address:#x}");
    if code == CXX_EXCEPTION && ctx.memory.read::<u32>(record + 16) >= 3 {
        let object = ctx.memory.read::<u32>(record + 24);
        let throw_info = ctx.memory.read::<u32>(record + 28);
        // ThrowInfo: attributes, pmfnUnwind, pForwardCompat, pCatchableTypeArray.
        let types = if throw_info != 0 {
            ctx.memory.read::<u32>(throw_info + 12)
        } else {
            0
        };
        if types != 0 && ctx.memory.read::<u32>(types) > 0 {
            let ct = ctx.memory.read::<u32>(types + 4);
            let td = ctx.memory.read::<u32>(ct + 4);
            if td != 0 {
                s += &format!(" (C++ {})", ctx.memory.read_str(td + 8));
            }
        }
        // `throw L"..."`: the object holds a pointer to the string.
        if object != 0 {
            let p = ctx.memory.read::<u32>(object);
            if p > 0x1000 && (p as usize) < ctx.memory.bytes.len() {
                let msg = ctx.memory.read_wstr(p).to_string_lossy();
                if !msg.is_empty() && msg.chars().take(80).all(|c| !c.is_control()) {
                    s += &format!(": {:?}", msg.chars().take(200).collect::<String>());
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
    let below = ctx.cpu.regs.esp.min(esp_after);
    let base = (below - 0x40 - RECORD_SIZE - CONTEXT_SIZE - STATE_SIZE) & !0xf;
    ctx.memory.write::<u32>(base, code);
    ctx.memory
        .write::<u32>(base + 4, flags & EXCEPTION_NONCONTINUABLE);
    ctx.memory.write::<u32>(base + 8, 0);
    ctx.memory.write::<u32>(base + 12, ret);
    let n = args.len().min(15);
    ctx.memory.write::<u32>(base + 16, n as u32);
    for i in 0..15 {
        ctx.memory
            .write::<u32>(base + 20 + 4 * i as u32, args.get(i).copied().unwrap_or(0));
    }
    write_context(ctx, base + RECORD_SIZE, ret, esp_after);
    ctx.memory
        .write::<u32>(base + RECORD_SIZE + CONTEXT_SIZE + 4, 0);
    log::info!("RaiseException: {}", describe(ctx, base));
    if crate::bot::on() {
        crate::bot::event(format!(
            "{{\"kind\":\"exception\",\"code\":\"{code:#x}\",\"at\":\"{ret:#x}\"}}"
        ));
    }
    let head = chain_head(ctx);
    call_handler(ctx, base, head)
}

/// RaiseException (a raw builtin: it changes control flow through ctx.redirect). Called like
/// any builtin, with a marker return address at [esp] and the real one in eip_context.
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
    let handler = raise(ctx, code, flags, &args, ret, esp + 4 + 16);
    ctx.redirect = handler;
    Cont(Context::return_from_x86, 0) // ignored: the caller follows ctx.redirect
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
            let c = base + RECORD_SIZE;
            let r = &mut ctx.cpu.regs;
            let m = &ctx.memory;
            r.edi = m.read::<u32>(c + CTX_EDI);
            r.esi = m.read::<u32>(c + CTX_ESI);
            r.ebx = m.read::<u32>(c + CTX_EBX);
            r.edx = m.read::<u32>(c + CTX_EDX);
            r.ecx = m.read::<u32>(c + CTX_ECX);
            r.eax = m.read::<u32>(c + CTX_EAX);
            r.ebp = m.read::<u32>(c + CTX_EBP);
            r.esp = m.read::<u32>(c + CTX_ESP);
            let eip = m.read::<u32>(c + CTX_EIP);
            ctx.indirect32(eip)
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
    let record = if ExceptionRecord != 0 {
        ExceptionRecord
    } else {
        let base = (ctx.cpu.regs.esp - 0x40 - RECORD_SIZE) & !0xf;
        for o in (0..RECORD_SIZE).step_by(4) {
            ctx.memory.write::<u32>(base + o, 0);
        }
        ctx.memory.write::<u32>(base, STATUS_UNWIND);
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
    write_context(ctx, ctx_addr, 0, saved.esp);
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
    // Wine's RtlUnwind resumes the caller with the registers it was called with, except
    // eax = ReturnValue (`context->Eax = retval`, then NtContinue).
    let mut regs = saved;
    regs.eax = ReturnValue;
    ctx.cpu.regs = regs;
}
