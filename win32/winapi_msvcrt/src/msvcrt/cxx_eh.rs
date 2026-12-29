// SPDX-License-Identifier: LGPL-2.1-or-later
// A port of msvcrt's i386 C++ exception handling and __try/__except from Wine 12.0-rc1. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msvcrt/except_i386.c:
//   Copyright 2000 Jon Griffiths
//   Copyright 2002 Alexandre Julliard
//   Copyright 2005 Juan Lang
// Wine 12.0-rc1 dlls/msvcrt/except.c:
//   Copyright 2000 Jon Griffiths
//   Copyright 2005 Juan Lang
// Wine 12.0-rc1 dlls/msvcrt/cppexcept.h:
//   Copyright 2002 Alexandre Julliard
// Wine 12.0-rc1 dlls/msvcrt/cpp.c:
//   Copyright 2000 Jon Griffiths
//   Copyright 2003, 2004 Alexandre Julliard
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.
// provenance-file: wine-port dlls/msvcrt/except_i386.c except.c cppexcept.h cpp.c (LGPL-2.1-or-later)
//! msvcrt's i386 exception handling: __CxxFrameHandler (Visual C++'s try/catch and unwinding
//! of objects with destructors), _except_handler3 (__try/__except/__finally), _EH_prolog,
//! _local_unwind2/_global_unwind2, and the thread's exception bookkeeping (the record being
//! handled, __uncaught_exception, terminate/unexpected handlers).
//! Wine: dlls/msvcrt/except_i386.c, except.c, cppexcept.h (cxx_frame_handler, call_catch_block,
//! catch_function_nested_handler, find_catch_handler, find_caught_type, copy_exception).
//!
//! Handlers run on kernel32's SEH dispatcher (kernel32/seh.rs), which calls them on the guest
//! stack. What always returns runs nested, as Wine calls it: RtlUnwind, unwind funclets
//! (destructors), __finally blocks, filters, copy constructors, destructors. A catch block
//! doesn't run nested: it may throw or rethrow to an outer frame, and a nested run loop would
//! never be left (seh.rs's opening comment). Wine calls it with call_handler and then jumps to
//! the address it returns (continue_after_catch); here the handler sets up that call on the
//! guest stack, below the exception record (the thrown object lives above, in the thrower's
//! frame), with CXX_AFTER_CATCH as its return address, and jumps to it. cxx_after_catch, the
//! hand-written continuation there, does what Wine does after call_handler returns. The frame
//! Wine registers around the catch block for nested exceptions (catch_func_nested_frame) is
//! on the guest stack too, with CXX_CATCH_NESTED_HANDLER as its handler.

use runtime::{Cont, Context};

use crate::guest;

pub(crate) const CXX_EXCEPTION: u32 = 0xe06d_7363;
pub(crate) const CXX_FRAME_MAGIC_VC6: u32 = 0x1993_0520;
const CXX_FRAME_MAGIC_VC8: u32 = 0x1993_0522;
const EXCEPTION_NONCONTINUABLE: u32 = 1;
const EH_UNWINDING: u32 = 2;
const EH_EXIT_UNWIND: u32 = 4;
const FUNC_DESCR_SYNCHRONOUS: u32 = 1;
const FUNC_DESCR_NOEXCEPT: u32 = 4;
const CLASS_IS_SIMPLE_TYPE: u32 = 1;
const CLASS_HAS_VIRTUAL_BASE_CLASS: u32 = 4;
const TYPE_FLAG_CONST: u32 = 1;
const TYPE_FLAG_VOLATILE: u32 = 2;
const TYPE_FLAG_REFERENCE: u32 = 8;
const EXCEPTION_CONTINUE_SEARCH: u32 = 1; // ExceptionContinueSearch (a disposition)
const EXCEPTION_CONTINUE_EXECUTION: u32 = 0; // ExceptionContinueExecution
const TRYLEVEL_END: i32 = -1;
/// sizeof(EXCEPTION_RECORD) for 32-bit code.
const RECORD_SIZE: u32 = 80;

/// Where a catch block returns to (see the module comment).
pub use crate::hooks::CXX_AFTER_CATCH;
/// The handler of the frame registered around a running catch block.
pub use crate::hooks::CXX_CATCH_NESTED_HANDLER;

// catch_func_nested_frame, as laid out on the guest stack below a running catch block:
// the registration (prev, handler), then Wine's fields, then the cxx_frame_info's record and
// context, and the frame's saved esp (call_catch_block's save_esp).
const NF_CXX_FRAME: u32 = 8;
const NF_DESCR: u32 = 12;
const NF_TRYLEVEL: u32 = 16;
const NF_FI_REC: u32 = 20;
const NF_FI_CONTEXT: u32 = 24;
const NF_SAVE_ESP: u32 = 28;
const NF_SIZE: u32 = 32;

/// msvcrt's per-thread exception state (Wine: thread_data_t's exc_record, ctx_record,
/// processing_throw, frame_info_head, terminate/unexpected handlers, se_translator). The frame
/// info list is kept here, keyed by the guest address of the structure that owns the entry (a
/// cxx_frame_info of __CxxRegisterExceptionObject, or a catch block's nested frame).
#[derive(Default)]
struct CxxThread {
    exc_record: u32,
    ctx_record: u32,
    processing_throw: i32,
    /// (key, object), most recent first as Wine's list.
    frame_infos: Vec<(u32, u32)>,
    terminate: u32,
    unexpected: u32,
    se_translator: u32,
}

static THREADS: std::sync::Mutex<Option<std::collections::HashMap<u32, CxxThread>>> =
    std::sync::Mutex::new(None);

/// Run `f` on the current thread's state. Never held while guest code runs.
fn with_thread<R>(ctx: &Context, f: impl FnOnce(&mut CxxThread) -> R) -> R {
    let mut threads = THREADS.lock().unwrap_or_else(|e| e.into_inner());
    f(threads
        .get_or_insert_with(Default::default)
        .entry(ctx.thread_id)
        .or_default())
}

// Guest memory at guest-controlled addresses (the bad-pointer policy, guest.rs): a pointer
// outside the guest memory reads as 0 and isn't written, logged through guest::bad_pointer.

fn rd(ctx: &Context, addr: u32) -> u32 {
    match guest::bytes(&ctx.memory, addr, 4) {
        Some(b) => b.try_into().map(u32::from_le_bytes).unwrap_or(0),
        None => {
            guest::bad_pointer("msvcrt exception handling", addr);
            0
        }
    }
}

fn rdi(ctx: &Context, addr: u32) -> i32 {
    rd(ctx, addr) as i32
}

fn wr(ctx: &mut Context, addr: u32, v: u32) {
    if !guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes()) {
        guest::bad_pointer("msvcrt exception handling", addr);
    }
}

/// The NUL-terminated string at `addr` (at most 4096 bytes), None if it runs off the memory.
pub(crate) fn cstr(ctx: &Context, addr: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for i in 0..4096u32 {
        let b = *guest::bytes(&ctx.memory, addr.checked_add(i)?, 1)?.first()?;
        if b == 0 {
            return Some(out);
        }
        out.push(b);
    }
    None
}

/// strcmp(a, b) == 0 of two guest strings.
pub(crate) fn str_eq(ctx: &Context, a: u32, b: u32) -> bool {
    match (cstr(ctx, a), cstr(ctx, b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// memmove within guest memory.
fn gmove(ctx: &mut Context, dst: u32, src: u32, n: u32) {
    let Some(bytes) = guest::bytes(&ctx.memory, src, n as usize).map(|b| b.to_vec()) else {
        guest::bad_pointer("msvcrt exception handling", src);
        return;
    };
    if !guest::write_bytes(&mut ctx.memory, dst, &bytes) {
        guest::bad_pointer("msvcrt exception handling", dst);
    }
}

fn chain_head(ctx: &Context) -> u32 {
    rd(ctx, ctx.cpu.regs.fs_base)
}

fn set_chain_head(ctx: &mut Context, frame: u32) {
    let fs = ctx.cpu.regs.fs_base;
    wr(ctx, fs, frame);
}

// Calls into guest code that return.

/// Call `f` with `ebp` set and cdecl arguments, as Wine's call_handler/call_filter (which save
/// and restore the callee-saved registers around it); its eax.
fn call_with_ebp(ctx: &mut Context, f: u32, ebp: u32, args: &[u32]) -> u32 {
    let saved = ctx.cpu.regs;
    for &a in args.iter().rev() {
        ctx.push32(a);
    }
    let after = ctx.cpu.regs.esp;
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    ctx.cpu.regs.ebp = ebp;
    let cont = ctx.indirect32(f);
    ctx.cpu_loop(cont, after);
    let eax = ctx.cpu.regs.eax;
    ctx.cpu.regs = saved;
    eax
}

/// Call a __thiscall function: `this` in ecx, the callee pops its arguments. Its eax.
fn call_thiscall(ctx: &mut Context, f: u32, this: u32, args: &[u32]) -> u32 {
    let saved = ctx.cpu.regs;
    for &a in args.iter().rev() {
        ctx.push32(a);
    }
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    ctx.cpu.regs.ecx = this;
    let cont = ctx.indirect32(f);
    ctx.cpu_loop(cont, saved.esp);
    let eax = ctx.cpu.regs.eax;
    ctx.cpu.regs = saved;
    eax
}

/// Call a cdecl function of the program; its eax.
fn call_cdecl(ctx: &mut Context, f: u32, args: &[u32]) -> u32 {
    let ebp = ctx.cpu.regs.ebp;
    call_with_ebp(ctx, f, ebp, args)
}

// Raw builtins (a builtin's stack: the marker return address at esp, arguments above it; the
// real return address is eip_context).

pub(crate) fn arg(ctx: &Context, i: u32) -> u32 {
    rd(
        ctx,
        ctx.cpu
            .regs
            .esp
            .wrapping_add(i.wrapping_mul(4).wrapping_add(4)),
    )
}

/// Return `v` from a raw cdecl builtin.
pub(crate) fn ret_cdecl(ctx: &mut Context, v: u32) -> Cont {
    ctx.cpu.regs.eax = v;
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4);
    Cont(Context::return_from_x86, 0) // ignored: the caller continues at its return address
}

/// Throw the C++ exception `object` of `ty` from a raw cdecl builtin whose caller continues
/// at eip_context: `_CxxThrowException(object, ty)` made by the builtin itself (Wine's
/// __RTtypeid/__RTDynamicCast throw bad_typeid/bad_cast so). `make` builds the object in
/// guest memory, on the stack below the builtin's frame, where it stays while the exception is
/// handled, as Wine's local `e` does.
pub(crate) fn throw_from_builtin(
    ctx: &mut Context,
    size: u32,
    ty: u32,
    make: impl FnOnce(&mut Context, u32),
) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.cpu.regs.eip_context;
    let object = (esp.wrapping_sub(0x40).wrapping_sub(size)) & !0xf;
    ctx.cpu.regs.esp = object;
    make(ctx, object);
    let args = [CXX_FRAME_MAGIC_VC6, object, ty];
    // cdecl: on return only the marker address is gone.
    match crate::kernel32::dispatch_exception(
        ctx,
        CXX_EXCEPTION,
        EXCEPTION_NONCONTINUABLE,
        &args,
        ret,
        esp.wrapping_add(4),
    ) {
        crate::kernel32::DispatchResult::ContinueHere => {}
        crate::kernel32::DispatchResult::Transfer(target) => ctx.redirect = target,
    }
    Cont(Context::return_from_x86, 0)
}

// The exception record.

fn rec_code(ctx: &Context, rec: u32) -> u32 {
    rd(ctx, rec)
}
fn rec_flags(ctx: &Context, rec: u32) -> u32 {
    rd(ctx, rec.wrapping_add(4))
}
fn rec_info(ctx: &Context, rec: u32, i: u32) -> u32 {
    rd(ctx, rec.wrapping_add(i.wrapping_mul(4).wrapping_add(20)))
}

// provenance: wine-port dlls/msvcrt/cppexcept.h is_cxx_exception (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h is_cxx_exception
fn is_cxx_exception(ctx: &Context, rec: u32) -> bool {
    if rec_code(ctx, rec) != CXX_EXCEPTION || rd(ctx, rec.wrapping_add(16)) != 3 {
        return false;
    }
    (CXX_FRAME_MAGIC_VC6..=CXX_FRAME_MAGIC_VC8).contains(&rec_info(ctx, rec, 0))
}

/// `*rec = *prev; rec->ExceptionFlags &= ~EXCEPTION_UNWINDING` (a rethrow takes over the
/// record of the exception being handled).
fn take_over_record(ctx: &mut Context, rec: u32, prev: u32) {
    gmove(ctx, rec, prev, RECORD_SIZE);
    let flags = rec_flags(ctx, rec) & !EH_UNWINDING;
    wr(ctx, rec.wrapping_add(4), flags);
}

// provenance: wine-port dlls/msvcrt/cppexcept.h get_this_pointer (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h get_this_pointer
fn get_this_pointer(ctx: &Context, offsets: u32, object: u32) -> u32 {
    if object == 0 {
        return 0;
    }
    let mut object = object;
    let vbase_descr = rdi(ctx, offsets.wrapping_add(4));
    if vbase_descr >= 0 {
        object = object.wrapping_add(vbase_descr as u32);
        let offset_ptr = rd(ctx, object).wrapping_add(rd(ctx, offsets.wrapping_add(8)));
        object = object.wrapping_add(rd(ctx, offset_ptr));
    }
    object.wrapping_add(rd(ctx, offsets))
}

/// The cxx_type_info of the thrown type `exc_type` that a catch block of `catch_ti` (0 for
/// catch(...)) and `catch_flags` takes, or 0.
// provenance: wine-port dlls/msvcrt/cppexcept.h find_caught_type (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h find_caught_type
fn find_caught_type(ctx: &Context, exc_type: u32, catch_ti: u32, catch_flags: u32) -> u32 {
    let table = rd(ctx, exc_type.wrapping_add(12));
    let count = rd(ctx, table);
    let exc_flags = rd(ctx, exc_type);
    for i in 0..count.min(4096) {
        let ty = rd(ctx, table.wrapping_add(i.wrapping_mul(4).wrapping_add(4)));
        let ti = rd(ctx, ty.wrapping_add(4));
        if catch_ti == 0 {
            return ty; // catch(...) matches any type
        }
        // type_info: vtable, name, mangled[].
        if catch_ti != ti && !str_eq(ctx, catch_ti.wrapping_add(8), ti.wrapping_add(8)) {
            continue;
        }
        if exc_flags & TYPE_FLAG_CONST != 0 && catch_flags & TYPE_FLAG_CONST == 0 {
            continue;
        }
        if exc_flags & TYPE_FLAG_VOLATILE != 0 && catch_flags & TYPE_FLAG_VOLATILE == 0 {
            continue;
        }
        return ty;
    }
    0
}

/// Copy the exception object where the catch block wants it.
// provenance: wine-port dlls/msvcrt/cppexcept.h copy_exception (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h copy_exception (WinRT types, CLASS_IS_WINRT, aren't modelled:
// Visual C++ 6-9 programs throw none).
fn copy_exception(ctx: &mut Context, object: u32, dest: u32, catch_flags: u32, ty: u32) {
    let ty_flags = rd(ctx, ty);
    let offsets = ty.wrapping_add(8);
    let size = rd(ctx, ty.wrapping_add(20));
    if catch_flags & TYPE_FLAG_REFERENCE != 0 {
        let p = get_this_pointer(ctx, offsets, object);
        wr(ctx, dest, p);
    } else if ty_flags & CLASS_IS_SIMPLE_TYPE != 0 {
        gmove(ctx, dest, object, size);
        // A pointer is adjusted to the caught base class.
        if size == 4 {
            let p = rd(ctx, dest);
            let p = get_this_pointer(ctx, offsets, p);
            wr(ctx, dest, p);
        }
    } else {
        let copy_ctor = rd(ctx, ty.wrapping_add(24));
        let src = get_this_pointer(ctx, offsets, object);
        if copy_ctor != 0 {
            // Wine: cppexcept.h call_copy_ctor (a class with virtual bases takes a third
            // argument, 1: construct them).
            if ty_flags & CLASS_HAS_VIRTUAL_BASE_CLASS != 0 {
                call_thiscall(ctx, copy_ctor, dest, &[src, 1]);
            } else {
                call_thiscall(ctx, copy_ctor, dest, &[src]);
            }
        } else {
            gmove(ctx, dest, src, size);
        }
    }
}

/// The handler of the first catch block of `tryblock` that takes the exception (copying the
/// object where it wants it), or 0. `frame_ebp` is the frame's ebp (&frame->ebp).
// provenance: wine-port dlls/msvcrt/except.c find_catch_handler (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c find_catch_handler
fn find_catch_handler(
    ctx: &mut Context,
    object: u32,
    frame_ebp: u32,
    tryblock: u32,
    exc_type: u32,
) -> u32 {
    let count = rd(ctx, tryblock.wrapping_add(12));
    let catchblocks = rd(ctx, tryblock.wrapping_add(16));
    for i in 0..count.min(4096) {
        // catchblock_info: flags, type_info, offset, handler.
        let cb = catchblocks.wrapping_add(i.wrapping_mul(16));
        let flags = rd(ctx, cb);
        let catch_ti = rd(ctx, cb.wrapping_add(4));
        let offset = rd(ctx, cb.wrapping_add(8));
        if exc_type != 0 {
            let ty = find_caught_type(ctx, exc_type, catch_ti, flags);
            if ty == 0 {
                continue;
            }
            log::trace!("matched type {ty:#x} in catchblock {i}");
            let named = catch_ti != 0
                && guest::bytes(&ctx.memory, catch_ti.wrapping_add(8), 1).is_some_and(|b| b != [0]);
            if named && offset != 0 {
                copy_exception(ctx, object, frame_ebp.wrapping_add(offset), flags, ty);
            }
        } else if catch_ti != 0 {
            // Not a C++ exception: only catch(...) takes it.
            continue;
        }
        return rd(ctx, cb.wrapping_add(12));
    }
    0
}

/// Run the unwind funclets of `frame` from its trylevel down to `last_level`.
// provenance: wine-port dlls/msvcrt/except_i386.c cxx_local_unwind (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c cxx_local_unwind
fn cxx_local_unwind(ctx: &mut Context, frame: u32, descr: u32, last_level: i32) {
    let unwind_count = rd(ctx, descr.wrapping_add(4));
    let table = rd(ctx, descr.wrapping_add(8));
    let mut trylevel = rdi(ctx, frame.wrapping_add(8));
    while trylevel != last_level {
        if trylevel < 0 || trylevel as u32 >= unwind_count {
            log::error!("invalid trylevel {trylevel}");
            terminate_now(ctx);
            return;
        }
        let entry = table.wrapping_add((trylevel as u32).wrapping_mul(8));
        let handler = rd(ctx, entry.wrapping_add(4));
        if handler != 0 {
            log::trace!(
                "calling unwind handler {handler:#x} trylevel {trylevel} last {last_level}"
            );
            call_with_ebp(ctx, handler, frame.wrapping_add(12), &[]);
        }
        trylevel = rdi(ctx, entry);
    }
    wr(ctx, frame.wrapping_add(8), last_level as u32);
}

// provenance: wine-port dlls/msvcrt/except_i386.c check_noexcept (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c check_noexcept
fn check_noexcept(ctx: &mut Context, rec: u32, descr: u32, nested: bool) {
    let magic = rd(ctx, descr) & 0x1fff_ffff;
    if !nested
        && rec_code(ctx, rec) == CXX_EXCEPTION
        && magic >= CXX_FRAME_MAGIC_VC8
        && rd(ctx, descr.wrapping_add(32)) & FUNC_DESCR_NOEXCEPT != 0
    {
        log::error!("noexcept function propagating exception");
        terminate_now(ctx);
    }
}

/// What a frame handler decided: a disposition to return, or a catch block to jump to (the
/// guest stack and ebp are set up for it).
enum Outcome {
    Return(u32),
    Catch(u32),
}

/// Find and set up the catch block of `frame` that takes the exception, if any: unwind the
/// frames above and the try levels inside, then push the nested frame and the catch block's
/// return address (CXX_AFTER_CATCH). Returns the catch block's address.
// provenance: wine-port dlls/msvcrt/except_i386.c call_catch_block (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c call_catch_block (its call_handler and continue_after_catch
// are cxx_after_catch's).
fn call_catch_block(
    ctx: &mut Context,
    rec: u32,
    context: u32,
    frame: u32,
    descr: u32,
    catch_frame: u32,
    exc_type: u32,
) -> Option<u32> {
    let object = rec_info(ctx, rec, 1);
    let trylevel = rdi(ctx, frame.wrapping_add(8));
    let save_esp = rd(ctx, frame.wrapping_sub(4));
    let tryblock_count = rd(ctx, descr.wrapping_add(12));
    let tryblocks = rd(ctx, descr.wrapping_add(16));
    // The nested frame's place: below everything in use. Nested calls below (RtlUnwind, unwind
    // funclets, copy constructors) leave esp where it was, so it is known now.
    let nested = (ctx.cpu.regs.esp.wrapping_sub(0x40).wrapping_sub(NF_SIZE)) & !0xf;
    with_thread(ctx, |t| {
        t.processing_throw = t.processing_throw.saturating_add(1)
    });
    for i in 0..tryblock_count.min(4096) {
        // tryblock_info: start_level, end_level, catch_level, catchblock_count, catchblock.
        let tb = tryblocks.wrapping_add(i.wrapping_mul(20));
        let start = rdi(ctx, tb);
        let end = rdi(ctx, tb.wrapping_add(4));
        // Only try blocks inside the current catch block.
        if catch_frame != 0 && rdi(ctx, catch_frame.wrapping_add(NF_TRYLEVEL)) > start {
            continue;
        }
        if trylevel < start || trylevel > end {
            continue;
        }
        let handler = find_catch_handler(ctx, object, frame.wrapping_add(12), tb, exc_type);
        if handler == 0 {
            continue;
        }
        // The frame info first, so that the object isn't destroyed inside RtlUnwind.
        with_thread(ctx, |t| t.frame_infos.insert(0, (nested, object)));
        // Unwind the stack.
        let target = if catch_frame != 0 { catch_frame } else { frame };
        crate::kernel32::RtlUnwind(ctx, target, 0, rec, 0);
        cxx_local_unwind(ctx, frame, descr, start);
        wr(ctx, frame.wrapping_add(8), end.wrapping_add(1) as u32);
        let (fi_rec, fi_context) = with_thread(ctx, |t| {
            let prev = (t.exc_record, t.ctx_record);
            t.exc_record = rec;
            t.ctx_record = context;
            t.processing_throw = t.processing_throw.saturating_sub(1);
            prev
        });
        log::trace!(
            "calling catch handler {handler:#x} ebp {:#x}",
            frame.wrapping_add(12)
        );
        // The frame for nested exceptions, then the call.
        crate::register_hooks();
        let head = chain_head(ctx);
        for (o, v) in [
            (0, head),
            (4, CXX_CATCH_NESTED_HANDLER),
            (NF_CXX_FRAME, frame),
            (NF_DESCR, descr),
            (NF_TRYLEVEL, end.wrapping_add(1) as u32),
            (NF_FI_REC, fi_rec),
            (NF_FI_CONTEXT, fi_context),
            (NF_SAVE_ESP, save_esp),
        ] {
            wr(ctx, nested.wrapping_add(o), v);
        }
        set_chain_head(ctx, nested);
        // Run the catch funclet nested on top of the live frames (as Windows' _CallCatchBlock2
        // does). On normal return eax holds the continuation address in the catching function:
        // clean up the nested frame and exception object, restore the catching frame's esp/ebp,
        // and return the single final continuation address to jump to.
        ctx.cpu.regs.esp = nested.wrapping_sub(4);
        ctx.cpu.regs.ebp = frame.wrapping_add(12);
        let f = ctx.indirect32(handler);
        match ctx.call_seh_handler(f, &[]) {
            Ok(()) => {
                let continuation = ctx.cpu.regs.eax;
                let prev = rd(ctx, nested);
                set_chain_head(ctx, prev);
                let saved = rd(ctx, nested.wrapping_add(NF_SAVE_ESP));
                wr(ctx, frame.wrapping_sub(4), saved);
                unregister_exception_object(ctx, nested, fi_rec, fi_context, false);
                log::trace!("done, continuing at {continuation:#x}");
                ctx.cpu.regs.esp = rd(ctx, frame.wrapping_sub(4));
                ctx.cpu.regs.ebp = frame.wrapping_add(12);
                ctx.jump_frame = ctx.cpu.regs.esp;
                return Some(continuation);
            }
            Err(target) => return Some(target),
        }
    }
    with_thread(ctx, |t| {
        t.processing_throw = t.processing_throw.saturating_sub(1)
    });
    None
}

/// __CxxFrameHandler's work for `frame` (a cxx_exception_frame: registration, trylevel, ebp)
/// and its function's `descr`; `nested_frame` is the frame of the catch block the exception
/// came out of, when called from that frame's handler.
// provenance: wine-port dlls/msvcrt/except_i386.c cxx_frame_handler (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c cxx_frame_handler
fn cxx_frame_handler(
    ctx: &mut Context,
    rec: u32,
    frame: u32,
    context: u32,
    dispatch: u32,
    descr: u32,
    nested_frame: u32,
) -> Outcome {
    let magic = rd(ctx, descr) & 0x1fff_ffff; // magic:29, bbt_flags:3
    if !(CXX_FRAME_MAGIC_VC6..=CXX_FRAME_MAGIC_VC8).contains(&magic) {
        log::error!("invalid frame magic {magic:#x}");
        return Outcome::Return(EXCEPTION_CONTINUE_SEARCH);
    }
    let descr_flags = if magic >= CXX_FRAME_MAGIC_VC8 {
        rd(ctx, descr.wrapping_add(32))
    } else {
        0
    };
    if magic >= CXX_FRAME_MAGIC_VC8
        && descr_flags & FUNC_DESCR_SYNCHRONOUS != 0
        && rec_code(ctx, rec) != CXX_EXCEPTION
    {
        return Outcome::Return(EXCEPTION_CONTINUE_SEARCH); // handle only C++ exceptions
    }
    if rec_flags(ctx, rec) & (EH_UNWINDING | EH_EXIT_UNWIND) != 0 {
        if rd(ctx, descr.wrapping_add(4)) != 0 && nested_frame == 0 {
            cxx_local_unwind(ctx, frame, descr, TRYLEVEL_END);
        }
        return Outcome::Return(EXCEPTION_CONTINUE_SEARCH);
    }
    if rd(ctx, descr.wrapping_add(12)) == 0 {
        check_noexcept(ctx, rec, descr, nested_frame != 0);
        return Outcome::Return(EXCEPTION_CONTINUE_SEARCH);
    }
    if rec_code(ctx, rec) == CXX_EXCEPTION
        && rec_info(ctx, rec, 1) == 0
        && rec_info(ctx, rec, 2) == 0
    {
        // A rethrow (`throw;`): the exception being handled.
        let prev = with_thread(ctx, |t| t.exc_record);
        if prev == 0 {
            // Wine dereferences the NULL record (an access violation); Visual C++'s runtime
            // calls terminate().
            log::error!("rethrow with no exception being handled");
            terminate_now(ctx);
            return Outcome::Return(EXCEPTION_CONTINUE_SEARCH);
        }
        take_over_record(ctx, rec, prev);
        log::trace!("detect rethrow: exception code: {:#x}", rec_code(ctx, rec));
    }
    let exc_type = if rec_code(ctx, rec) == CXX_EXCEPTION {
        let exc_type = rec_info(ctx, rec, 2);
        let custom = rd(ctx, exc_type.wrapping_add(8));
        if rec_info(ctx, rec, 0) > CXX_FRAME_MAGIC_VC8 && custom != 0 {
            let (level, nf) = if nested_frame != 0 {
                (
                    rd(ctx, nested_frame.wrapping_add(NF_TRYLEVEL)),
                    nested_frame,
                )
            } else {
                (0, 0)
            };
            let d = call_cdecl(
                ctx,
                custom,
                &[rec, frame, context, dispatch, descr, level, nf, 0],
            );
            return Outcome::Return(d);
        }
        exc_type
    } else {
        log::trace!("handling C exception code {:#x}", rec_code(ctx, rec));
        if with_thread(ctx, |t| t.se_translator) != 0 {
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "__CxxFrameHandler: the _set_se_translator function isn't called for a non-C++ exception"
            );
        }
        0
    };
    if let Some(handler) = call_catch_block(ctx, rec, context, frame, descr, nested_frame, exc_type)
    {
        return Outcome::Catch(handler);
    }
    check_noexcept(ctx, rec, descr, nested_frame != 0);
    Outcome::Return(EXCEPTION_CONTINUE_SEARCH)
}

/// The end of a raw cdecl frame handler builtin: return the disposition, or jump to the catch
/// block (call_catch_block set up the stack).
fn finish_handler(ctx: &mut Context, outcome: Outcome) -> Cont {
    match outcome {
        Outcome::Return(d) => ret_cdecl(ctx, d),
        Outcome::Catch(handler) => {
            ctx.redirect = handler;
            Cont(Context::return_from_x86, 0)
        }
    }
}

/// __CxxFrameHandler(rec, frame, context, dispatch), with the function's descriptor in eax:
/// Visual C++ functions' handler thunks `mov eax, descr; jmp __CxxFrameHandler`. A raw
/// builtin: it can jump to a catch block instead of returning.
// provenance: wine-port dlls/msvcrt/except_i386.c __CxxFrameHandler (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c __CxxFrameHandler (asm: pushes nested_frame = 0 and eax)
pub fn __CxxFrameHandler_stdcall(ctx: &mut Context) -> Cont {
    let descr = ctx.cpu.regs.eax;
    let (rec, frame, context, dispatch) = (arg(ctx, 0), arg(ctx, 1), arg(ctx, 2), arg(ctx, 3));
    let outcome = cxx_frame_handler(ctx, rec, frame, context, dispatch, descr, 0);
    finish_handler(ctx, outcome)
}

/// __CxxFrameHandler2: the same handler (Wine's spec maps it to __CxxFrameHandler).
// provenance: wine-port dlls/msvcrt/msvcrt.spec __CxxFrameHandler2 (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/msvcrt.spec __CxxFrameHandler2 (= __CxxFrameHandler)
pub fn __CxxFrameHandler2_stdcall(ctx: &mut Context) -> Cont {
    __CxxFrameHandler_stdcall(ctx)
}

/// __CxxFrameHandler3: the same handler (Visual C++ 2005+ and clang emit it).
// provenance: wine-port dlls/msvcrt/msvcrt.spec __CxxFrameHandler3 (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/msvcrt.spec __CxxFrameHandler3 (= __CxxFrameHandler)
pub fn __CxxFrameHandler3_stdcall(ctx: &mut Context) -> Cont {
    __CxxFrameHandler_stdcall(ctx)
}

/// The handler of the frame registered around a running catch block (CXX_CATCH_NESTED_HANDLER):
/// an exception coming out of the catch block may be a rethrow of the one it handles, and may
/// be caught by a try block inside the catch block.
// provenance: wine-port dlls/msvcrt/except_i386.c catch_function_nested_handler (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c catch_function_nested_handler
pub fn cxx_catch_nested_handler(ctx: &mut Context) -> Cont {
    // A cdecl handler: [esp] return address, then rec, frame, context, dispatcher.
    let esp = ctx.cpu.regs.esp;
    let ret = rd(ctx, esp);
    let rec = rd(ctx, esp.wrapping_add(4));
    let nested = rd(ctx, esp.wrapping_add(8));
    let context = rd(ctx, esp.wrapping_add(12));
    let outcome = if rec_flags(ctx, rec) & (EH_UNWINDING | EH_EXIT_UNWIND) != 0 {
        let (fi_rec, fi_context) = (
            rd(ctx, nested.wrapping_add(NF_FI_REC)),
            rd(ctx, nested.wrapping_add(NF_FI_CONTEXT)),
        );
        unregister_exception_object(ctx, nested, fi_rec, fi_context, false);
        Outcome::Return(EXCEPTION_CONTINUE_SEARCH)
    } else {
        log::trace!("got nested exception in catch function");
        if rec_code(ctx, rec) == CXX_EXCEPTION {
            let prev = with_thread(ctx, |t| t.exc_record);
            let rethrow = (rec_info(ctx, rec, 1) == 0 && rec_info(ctx, rec, 2) == 0)
                || (prev != 0
                    && rec_code(ctx, prev) == CXX_EXCEPTION
                    && rec_info(ctx, rec, 1) == rec_info(ctx, prev, 1)
                    && rec_info(ctx, rec, 2) == rec_info(ctx, prev, 2));
            if rethrow && prev != 0 {
                take_over_record(ctx, rec, prev);
                log::trace!("detect rethrow: exception code: {:#x}", rec_code(ctx, rec));
            }
        }
        let frame = rd(ctx, nested.wrapping_add(NF_CXX_FRAME));
        let descr = rd(ctx, nested.wrapping_add(NF_DESCR));
        cxx_frame_handler(ctx, rec, frame, context, 0, descr, nested)
    };
    match outcome {
        Outcome::Return(d) => {
            ctx.cpu.regs.eax = d;
            ctx.cpu.regs.esp = esp.wrapping_add(4); // cdecl: the caller removes the arguments
            ctx.indirect32(ret)
        }
        Outcome::Catch(handler) => {
            ctx.redirect = handler;
            ctx.unwinding = true;
            ctx.jumped = true;
            ctx.indirect32(handler)
        }
    }
}

/// Where a catch block returns to, with the address to continue at in eax: unregister the
/// frame for nested exceptions, destroy the exception object unless it is still in use
/// (rethrown), and continue in the catching function with its esp and ebp.
// provenance: wine-port dlls/msvcrt/except_i386.c call_catch_block (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c call_catch_block (after call_handler) and continue_after_catch
pub fn cxx_after_catch(ctx: &mut Context) -> Cont {
    let continuation = ctx.cpu.regs.eax;
    let nested = ctx.pop32();
    let frame = rd(ctx, nested.wrapping_add(NF_CXX_FRAME));
    let prev = rd(ctx, nested);
    set_chain_head(ctx, prev);
    let save_esp = rd(ctx, nested.wrapping_add(NF_SAVE_ESP));
    wr(ctx, frame.wrapping_sub(4), save_esp);
    let (fi_rec, fi_context) = (
        rd(ctx, nested.wrapping_add(NF_FI_REC)),
        rd(ctx, nested.wrapping_add(NF_FI_CONTEXT)),
    );
    unregister_exception_object(ctx, nested, fi_rec, fi_context, false);
    log::trace!("done, continuing at {continuation:#x}");
    ctx.cpu.regs.esp = rd(ctx, frame.wrapping_sub(4));
    ctx.cpu.regs.ebp = frame.wrapping_add(12);
    ctx.indirect32(continuation)
}

/// Destroy the C++ exception object of `rec` with its type's destructor.
// provenance: wine-port dlls/msvcrt/except.c __DestructExceptionObject (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __DestructExceptionObject
fn destruct_exception_object(ctx: &mut Context, rec: u32) {
    if rec == 0 || !is_cxx_exception(ctx, rec) {
        return;
    }
    let info = rec_info(ctx, rec, 2);
    if info == 0 {
        return;
    }
    let object = rec_info(ctx, rec, 1);
    let dtor = rd(ctx, info.wrapping_add(4));
    if dtor != 0 {
        call_thiscall(ctx, dtor, object, &[]);
    }
}

/// Unlink the frame info `key` and restore the previous exception being handled, destroying
/// the current one's object if nothing else refers to it.
// provenance: wine-port dlls/msvcrt/except.c __CxxUnregisterExceptionObject (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __CxxUnregisterExceptionObject (with _FindAndUnlinkFrame and
// _IsExceptionObjectToBeDestroyed)
fn unregister_exception_object(
    ctx: &mut Context,
    key: u32,
    fi_rec: u32,
    fi_context: u32,
    in_use: bool,
) {
    if fi_rec == 0xffff_ffff {
        return;
    }
    let exc = with_thread(ctx, |t| {
        match t.frame_infos.iter().position(|(k, _)| *k == key) {
            Some(i) => {
                t.frame_infos.remove(i);
            }
            None => log::error!("frame not found, native crashes in this case"),
        }
        t.exc_record
    });
    if exc != 0 && rec_code(ctx, exc) == CXX_EXCEPTION && !in_use {
        let object = rec_info(ctx, exc, 1);
        let referenced = with_thread(ctx, |t| t.frame_infos.iter().any(|(_, o)| *o == object));
        if !referenced {
            destruct_exception_object(ctx, exc);
        }
    }
    with_thread(ctx, |t| {
        t.exc_record = fi_rec;
        t.ctx_record = fi_context;
    });
}

/// terminate(): the terminate handler, then abort.
// provenance: wine-port dlls/msvcrt/cpp.c terminate (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c terminate
fn terminate_now(ctx: &mut Context) {
    let handler = with_thread(ctx, |t| t.terminate);
    if handler != 0 {
        call_cdecl(ctx, handler, &[]);
    }
    super::abort(ctx);
}

// _except_handler3 and the SEH helpers.

// MSVCRT_EXCEPTION_FRAME: prev, handler, scopetable, trylevel, _ebp; xpointers at frame - 4.
// SCOPETABLE entries: previousTryLevel, lpfnFilter, lpfnHandler.

/// Run the __finally blocks of `frame` from its trylevel down to `trylevel`.
// provenance: wine-port dlls/msvcrt/except_i386.c msvcrt_local_unwind2 (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c msvcrt_local_unwind2. Wine registers MSVCRT_nested_handler
// around the calls, which makes an unwind that runs into this one a collided unwind;
// kernel32's RtlUnwind (seh.rs) has no collided unwinds, so the frame isn't registered.
fn local_unwind2(ctx: &mut Context, frame: u32, trylevel: i32, ebp: u32) {
    let table = rd(ctx, frame.wrapping_add(8));
    loop {
        let level = rdi(ctx, frame.wrapping_add(12));
        if level == TRYLEVEL_END || level == trylevel {
            break;
        }
        let entry = table.wrapping_add(12u32.wrapping_mul(level as u32));
        let prev = rd(ctx, entry);
        wr(ctx, frame.wrapping_add(12), prev);
        if rd(ctx, entry.wrapping_add(4)) == 0 {
            let handler = rd(ctx, entry.wrapping_add(8));
            log::trace!("__try block cleanup level {level} handler {handler:#x} ebp {ebp:#x}");
            call_with_ebp(ctx, handler, ebp, &[]);
        }
    }
}

// provenance: wine-port dlls/msvcrt/except_i386.c _local_unwind2 (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c _local_unwind2
#[win32_derive::dllexport(cdecl)]
pub fn _local_unwind2(ctx: &mut Context, frame: u32, trylevel: i32) {
    local_unwind2(ctx, frame, trylevel, frame.wrapping_add(16));
}

// provenance: wine-port dlls/msvcrt/except_i386.c _global_unwind2 (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c _global_unwind2
#[win32_derive::dllexport(cdecl)]
pub fn _global_unwind2(ctx: &mut Context, frame: u32) {
    crate::kernel32::RtlUnwind(ctx, frame, 0, 0, 0);
}

/// _except_handler3(rec, frame, context, dispatcher): the handler of __try/__except/__finally.
/// A raw builtin: when a filter says EXCEPTION_EXECUTE_HANDLER it jumps to the __except block.
// provenance: wine-port dlls/msvcrt/except_i386.c _except_handler3 (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c _except_handler3
pub fn _except_handler3_stdcall(ctx: &mut Context) -> Cont {
    let rec = arg(ctx, 0);
    let frame = arg(ctx, 1);
    let context = arg(ctx, 2);
    let ebp = frame.wrapping_add(16);
    if rec_flags(ctx, rec) & (EH_UNWINDING | EH_EXIT_UNWIND) != 0 {
        // Unwinding the current frame.
        local_unwind2(ctx, frame, TRYLEVEL_END, ebp);
        return ret_cdecl(ctx, EXCEPTION_CONTINUE_SEARCH);
    }
    // Hunting for a handler. EXCEPTION_POINTERS lives below this call, as Wine's local; the
    // filters (nested calls) run below it.
    let esp = ctx.cpu.regs.esp;
    let pointers = esp.wrapping_sub(0x20) & !0xf;
    wr(ctx, pointers, rec);
    wr(ctx, pointers.wrapping_add(4), context);
    wr(ctx, frame.wrapping_sub(4), pointers);
    ctx.cpu.regs.esp = pointers.wrapping_sub(0x10);
    let table = rd(ctx, frame.wrapping_add(8));
    let mut trylevel = rdi(ctx, frame.wrapping_add(12));
    while trylevel != TRYLEVEL_END {
        let entry = table.wrapping_add(12u32.wrapping_mul(trylevel as u32));
        let prev = rdi(ctx, entry);
        let filter = rd(ctx, entry.wrapping_add(4));
        if filter != 0 {
            let verdict = call_with_ebp(ctx, filter, ebp, &[pointers]) as i32;
            log::trace!("level {trylevel} filter {filter:#x} returned {verdict}");
            if verdict == -1 {
                // EXCEPTION_CONTINUE_EXECUTION
                ctx.cpu.regs.esp = esp;
                return ret_cdecl(ctx, EXCEPTION_CONTINUE_EXECUTION);
            }
            if verdict == 1 {
                // EXCEPTION_EXECUTE_HANDLER: unwind all higher frames, this one handles it.
                crate::kernel32::RtlUnwind(ctx, frame, 0, 0, 0);
                local_unwind2(ctx, frame, trylevel, ebp);
                wr(ctx, frame.wrapping_add(12), prev as u32);
                let handler = rd(ctx, entry.wrapping_add(8));
                log::trace!("__except block {handler:#x}");
                // Wine's call_finally_block: ebp set, a jump (the block restores esp from
                // the frame's saved esp).
                ctx.cpu.regs.esp = esp;
                ctx.cpu.regs.ebp = ebp;
                ctx.jump_frame = ebp;
                ctx.redirect = handler;
                return Cont(Context::return_from_x86, 0);
            }
        }
        trylevel = prev;
    }
    ctx.cpu.regs.esp = esp;
    ret_cdecl(ctx, EXCEPTION_CONTINUE_SEARCH)
}

/// _EH_prolog: Visual C++'s shared prologue of functions with a C++ exception frame (eax is
/// the handler thunk): push -1, eax and fs:[0], link the frame, and leave ebp pointing at the
/// caller's ebp where the return address was. A raw builtin: it rewrites the caller's frame.
// provenance: wine-port dlls/msvcrt/except_i386.c _EH_prolog (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c _EH_prolog (asm)
pub fn _EH_prolog_stdcall(ctx: &mut Context) -> Cont {
    // [esp] is the slot of the return address (the marker; the real one is eip_context).
    let slot = ctx.cpu.regs.esp;
    let head = chain_head(ctx);
    let handler = ctx.cpu.regs.eax;
    let ebp = ctx.cpu.regs.ebp;
    wr(ctx, slot.wrapping_sub(4), 0xffff_ffff);
    wr(ctx, slot.wrapping_sub(8), handler);
    wr(ctx, slot.wrapping_sub(12), head);
    set_chain_head(ctx, slot.wrapping_sub(12));
    wr(ctx, slot, ebp);
    ctx.cpu.regs.ebp = slot;
    ctx.cpu.regs.esp = slot.wrapping_sub(12);
    Cont(Context::return_from_x86, 0)
}

/// __CxxLongjmpUnwind(jmp_buf): unwind the C++ frame of a longjmp target to its try level.
// provenance: wine-port dlls/msvcrt/except_i386.c __CxxLongjmpUnwind (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except_i386.c __CxxLongjmpUnwind (_JUMP_BUFFER: Registration at 24,
// TryLevel at 28, UnwindData[0] at 40)
#[win32_derive::dllexport]
pub fn __CxxLongjmpUnwind(ctx: &mut Context, buf: u32) {
    let frame = rd(ctx, buf.wrapping_add(24));
    let trylevel = rdi(ctx, buf.wrapping_add(28));
    let descr = rd(ctx, buf.wrapping_add(40));
    cxx_local_unwind(ctx, frame, descr, trylevel);
}

// The exception being handled.

// provenance: wine-port dlls/msvcrt/except.c __uncaught_exception (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __uncaught_exception
#[win32_derive::dllexport(cdecl)]
pub fn __uncaught_exception(ctx: &mut Context) -> i32 {
    (with_thread(ctx, |t| t.processing_throw) != 0) as i32
}

// provenance: wine-port dlls/msvcrt/except.c __DestructExceptionObject (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __DestructExceptionObject
#[win32_derive::dllexport(cdecl)]
pub fn __DestructExceptionObject(ctx: &mut Context, rec: u32) {
    destruct_exception_object(ctx, rec)
}

/// __CxxRegisterExceptionObject(EXCEPTION_POINTERS*, cxx_frame_info*): make the exception the
/// one being handled (cxx_frame_info: frame_info { object, next }, rec, context).
// provenance: wine-port dlls/msvcrt/except.c __CxxRegisterExceptionObject (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __CxxRegisterExceptionObject
#[win32_derive::dllexport(cdecl)]
pub fn __CxxRegisterExceptionObject(ctx: &mut Context, ep: u32, frame_info: u32) -> i32 {
    let rec = if ep != 0 { rd(ctx, ep) } else { 0 };
    if rec == 0 {
        wr(ctx, frame_info.wrapping_add(8), 0xffff_ffff);
        wr(ctx, frame_info.wrapping_add(12), 0xffff_ffff);
        return 1;
    }
    let context = rd(ctx, ep.wrapping_add(4));
    let object = rec_info(ctx, rec, 1);
    let (prev_rec, prev_ctx) = with_thread(ctx, |t| {
        let prev = (t.exc_record, t.ctx_record);
        t.exc_record = rec;
        t.ctx_record = context;
        t.frame_infos.insert(0, (frame_info, object));
        prev
    });
    wr(ctx, frame_info.wrapping_add(8), prev_rec);
    wr(ctx, frame_info.wrapping_add(12), prev_ctx);
    // _CreateFrameInfo: the guest structure records the object too (the list is ours).
    wr(ctx, frame_info, object);
    1
}

// provenance: wine-port dlls/msvcrt/except.c __CxxUnregisterExceptionObject (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __CxxUnregisterExceptionObject
#[win32_derive::dllexport(cdecl)]
pub fn __CxxUnregisterExceptionObject(ctx: &mut Context, frame_info: u32, in_use: i32) {
    let fi_rec = rd(ctx, frame_info.wrapping_add(8));
    let fi_context = rd(ctx, frame_info.wrapping_add(12));
    unregister_exception_object(ctx, frame_info, fi_rec, fi_context, in_use != 0);
}

/// __CxxDetectRethrow(EXCEPTION_POINTERS*): whether the exception is a rethrow of the one
/// being handled (pointing the pointers at that one's record).
// provenance: wine-port dlls/msvcrt/except.c __CxxDetectRethrow (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __CxxDetectRethrow
#[win32_derive::dllexport(cdecl)]
pub fn __CxxDetectRethrow(ctx: &mut Context, ptrs: u32) -> i32 {
    if ptrs == 0 {
        return 0;
    }
    let rec = rd(ctx, ptrs);
    let current = with_thread(ctx, |t| t.exc_record);
    if is_cxx_exception(ctx, rec) && rec_info(ctx, rec, 2) != 0 {
        wr(ctx, ptrs, current);
        return 1;
    }
    (current == rec) as i32
}

/// __CxxExceptionFilter(EXCEPTION_POINTERS*, type_info*, flags, void **copy): the filter of a
/// catch block compiled as SEH (EXCEPTION_EXECUTE_HANDLER 1 or EXCEPTION_CONTINUE_SEARCH 0).
// provenance: wine-port dlls/msvcrt/except.c __CxxExceptionFilter (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __CxxExceptionFilter
#[win32_derive::dllexport(cdecl)]
pub fn __CxxExceptionFilter(ctx: &mut Context, ptrs: u32, ti: u32, flags: u32, copy: u32) -> i32 {
    if ptrs == 0 {
        return 0;
    }
    if ti == 0 {
        return 1; // catch(...)
    }
    let mut rec = rd(ctx, ptrs);
    if !is_cxx_exception(ctx, rec) {
        return 0;
    }
    if rec_info(ctx, rec, 1) == 0 && rec_info(ctx, rec, 2) == 0 {
        rec = with_thread(ctx, |t| t.exc_record);
        if rec == 0 {
            return 0;
        }
    }
    let ty = find_caught_type(ctx, rec_info(ctx, rec, 2), ti, flags);
    if ty == 0 {
        return 0;
    }
    if copy != 0 {
        let object = rec_info(ctx, rec, 1);
        copy_exception(ctx, object, copy, flags, ty);
    }
    1
}

// provenance: wine-port dlls/msvcrt/except.c __CxxQueryExceptionSize (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/except.c __CxxQueryExceptionSize (sizeof(cxx_exception_type))
#[win32_derive::dllexport(cdecl)]
pub fn __CxxQueryExceptionSize(_ctx: &mut Context) -> u32 {
    16
}

// terminate and unexpected (their mangled exports: cxx.rs MANGLED_EXPORTS).

// provenance: wine-port dlls/msvcrt/cpp.c set_terminate (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c set_terminate (?set_terminate@@YAP6AXXZP6AXXZ@Z)
#[win32_derive::dllexport(cdecl)]
pub fn _set_terminate__YAP6AXXZP6AXXZ_Z(ctx: &mut Context, func: u32) -> u32 {
    with_thread(ctx, |t| std::mem::replace(&mut t.terminate, func))
}

// provenance: wine-port dlls/msvcrt/cpp.c _get_terminate (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c _get_terminate
#[win32_derive::dllexport(cdecl)]
pub fn _get_terminate(ctx: &mut Context) -> u32 {
    with_thread(ctx, |t| t.terminate)
}

// provenance: wine-port dlls/msvcrt/cpp.c set_unexpected (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c set_unexpected (?set_unexpected@@YAP6AXXZP6AXXZ@Z)
#[win32_derive::dllexport(cdecl)]
pub fn _set_unexpected__YAP6AXXZP6AXXZ_Z(ctx: &mut Context, func: u32) -> u32 {
    with_thread(ctx, |t| std::mem::replace(&mut t.unexpected, func))
}

// provenance: wine-port dlls/msvcrt/cpp.c _get_unexpected (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c _get_unexpected
#[win32_derive::dllexport(cdecl)]
pub fn _get_unexpected(ctx: &mut Context) -> u32 {
    with_thread(ctx, |t| t.unexpected)
}

/// _set_se_translator: stored and returned; __CxxFrameHandler doesn't call it (marked faked
/// there when an exception would reach it).
// provenance: wine-port dlls/msvcrt/cpp.c _set_se_translator (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c _set_se_translator
#[win32_derive::dllexport(cdecl)]
pub fn __set_se_translator__YAP6AXIPAU_EXCEPTION_POINTERS___ZP6AXI0_Z_Z(
    ctx: &mut Context,
    func: u32,
) -> u32 {
    with_thread(ctx, |t| std::mem::replace(&mut t.se_translator, func))
}

// provenance: wine-port dlls/msvcrt/cpp.c terminate (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c terminate (?terminate@@YAXXZ)
#[win32_derive::dllexport(cdecl)]
pub fn _terminate__YAXXZ(ctx: &mut Context) {
    terminate_now(ctx);
}

// provenance: wine-port dlls/msvcrt/cpp.c unexpected (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c unexpected (?unexpected@@YAXXZ)
#[win32_derive::dllexport(cdecl)]
pub fn _unexpected__YAXXZ(ctx: &mut Context) {
    let handler = with_thread(ctx, |t| t.unexpected);
    if handler != 0 {
        call_cdecl(ctx, handler, &[]);
    }
    terminate_now(ctx);
}
