//! setjmp/longjmp over the guest's jmp_buf. _setjmp saves the callee-saved registers, the
//! stack pointer after the call and the return address; longjmp restores them and makes
//! that return address the continuation through `ctx.redirect`. Translated frames between
//! them see an unexpected return address and hand it upward, and the trampoline resumes
//! the function that called _setjmp right after the call: tc ends a block after every call
//! to a returns-twice builtin (see tc's gather), so that address can be entered.
//!
//! Function-mode code (`tc --functions`; all 64-bit code is) and the interpreter (pe-interp)
//! follow redirects; block-mode code doesn't, and longjmp there is refused (faked!). No unwinding happens: the frame argument (x64) is kept but no handlers run,
//! and the 32-bit SEH chain is just reset to its state at setjmp.

use runtime::Context;

/// x64 _JUMP_BUFFER offsets.
#[cfg(feature = "x64")]
mod x64 {
    pub const FRAME: u32 = 0x00;
    pub const RBX: u32 = 0x08;
    pub const RSP: u32 = 0x10;
    pub const RBP: u32 = 0x18;
    pub const RSI: u32 = 0x20;
    pub const RDI: u32 = 0x28;
    pub const R12: u32 = 0x30;
    pub const RIP: u32 = 0x50;
    pub const MXCSR: u32 = 0x58;
    pub const FPCSR: u32 = 0x5c;
    pub const XMM6: u32 = 0x60;
}

/// x86 _JUMP_BUFFER offsets.
mod x86 {
    pub const EBP: u32 = 0;
    pub const EBX: u32 = 4;
    pub const EDI: u32 = 8;
    pub const ESI: u32 = 12;
    pub const ESP: u32 = 16;
    pub const EIP: u32 = 20;
    pub const REGISTRATION: u32 = 24;
    pub const TRYLEVEL: u32 = 28;
}

fn save(ctx: &mut Context, buf: u32, frame: u32) -> i32 {
    if ctx.cpu.long_mode() {
        save64(ctx, buf, frame);
    } else {
        let m = &mut ctx.memory;
        let r = &ctx.cpu.regs;
        let seh = m.read::<u32>(r.fs_base);
        m.write::<u32>(buf + x86::EBP, r.ebp);
        m.write::<u32>(buf + x86::EBX, r.ebx);
        m.write::<u32>(buf + x86::EDI, r.edi);
        m.write::<u32>(buf + x86::ESI, r.esi);
        // As msvcrt: esp at entry, pointing at the return address.
        m.write::<u32>(buf + x86::ESP, r.esp);
        m.write::<u32>(buf + x86::EIP, r.eip_context);
        m.write::<u32>(buf + x86::REGISTRATION, seh);
        m.write::<u32>(buf + x86::TRYLEVEL, 0xffff_ffff);
    }
    0
}

/// `save` for 64-bit code.
#[cfg(feature = "x64")]
fn save64(ctx: &mut Context, buf: u32, frame: u32) {
    let m = &mut ctx.memory;
    let r = &ctx.cpu.regs;
    let r64 = &ctx.cpu64.regs;
    m.write::<u64>(buf + x64::FRAME, frame as u64);
    m.write::<u64>(buf + x64::RBX, r64.rbx);
    // [rsp] is the builtin's return address: the caller's rsp is above it.
    m.write::<u64>(buf + x64::RSP, r64.rsp + 8);
    m.write::<u64>(buf + x64::RBP, r64.rbp);
    m.write::<u64>(buf + x64::RSI, r64.rsi);
    m.write::<u64>(buf + x64::RDI, r64.rdi);
    for (i, v) in [r64.r12, r64.r13, r64.r14, r64.r15].into_iter().enumerate() {
        m.write::<u64>(buf + x64::R12 + 8 * i as u32, v);
    }
    m.write::<u64>(buf + x64::RIP, r.eip_context as u64);
    m.write::<u32>(buf + x64::MXCSR, 0x1f80);
    m.write::<u16>(buf + x64::FPCSR, 0x27f);
    for i in 0..10 {
        let x = ctx.cpu64.xmm[6 + i];
        m.write::<u128>(buf + x64::XMM6 + 16 * i as u32, x);
    }
}

#[cfg(not(feature = "x64"))]
fn save64(_ctx: &mut Context, _buf: u32, _frame: u32) {
    unreachable!()
}

#[win32_derive::dllexport(cdecl)]
pub fn _setjmp(ctx: &mut Context, buf: u32, frame: u32) -> i32 {
    // 32-bit _setjmp has no frame argument: `frame` is whatever follows on the stack.
    let frame = if ctx.cpu.long_mode() { frame } else { 0 };
    save(ctx, buf, frame)
}

#[win32_derive::dllexport(cdecl)]
pub fn _setjmpex(ctx: &mut Context, buf: u32, frame: u32) -> i32 {
    _setjmp(ctx, buf, frame)
}

#[win32_derive::dllexport(cdecl)]
pub fn _setjmp3(ctx: &mut Context, buf: u32) -> i32 {
    save(ctx, buf, 0)
}

/// Return to the _setjmp that filled `buf`, which then returns `val` (1 if 0).
#[win32_derive::dllexport(cdecl)]
pub fn longjmp(ctx: &mut Context, buf: u32, val: i32) -> i32 {
    let val = if val == 0 { 1 } else { val };
    // Function-mode code and the interpreter (pe-interp, code tc didn't translate) follow
    // ctx.redirect after a builtin call; block-mode code calls builtins inline and never looks
    // at it, so there the jump can't be made. Block mode is told by the target being one of
    // its blocks (tc ends a block after every call to _setjmp); interpreted code has none.
    if !ctx.cpu.long_mode()
        && ctx.funcs.is_empty()
        && ctx
            .find_block(ctx.memory.read::<u32>(buf.wrapping_add(x86::EIP)))
            .is_some()
    {
        // longjmp never returns: returning `val` to its caller would run code past a noreturn
        // call. Stop with a clear message instead.
        crate::faked::faked!(
            "msvcrt",
            "longjmp from block-mode code (tc without --functions): the jump can't be made; stopped"
        );
        panic!("longjmp from block-mode code: translate with tc --functions");
    }
    let target = if ctx.cpu.long_mode() {
        ctx.jump_frame = 0;
        longjmp64(ctx, buf)
    } else {
        let m = &ctx.memory;
        let r = &mut ctx.cpu.regs;
        r.ebp = m.read::<u32>(buf + x86::EBP);
        r.ebx = m.read::<u32>(buf + x86::EBX);
        r.edi = m.read::<u32>(buf + x86::EDI);
        r.esi = m.read::<u32>(buf + x86::ESI);
        // Esp points at the return address, which the wrapper pops.
        r.esp = m.read::<u32>(buf + x86::ESP);
        let seh = m.read::<u32>(buf + x86::REGISTRATION);
        let fs = r.fs_base;
        let target = m.read::<u32>(buf + x86::EIP);
        ctx.memory.write::<u32>(fs, seh);
        // H20: set jump_frame to the target's post-return esp so a longjmp after a
        // compiled-code-caught C++ exception (`resume_in_self`) is judged by its own target
        // frame rather than a stale `cxx_eh` jump_frame.
        ctx.jump_frame = ctx.cpu.regs.esp.wrapping_add(4);
        target
    };
    log::trace!("longjmp to {target:#x} ({val})");
    ctx.redirect = target;
    // The result register: _setjmp's second return value.
    val
}

/// `longjmp`'s register restore for 64-bit code: returns the target.
#[cfg(feature = "x64")]
fn longjmp64(ctx: &mut Context, buf: u32) -> u32 {
    let m = &ctx.memory;
    let r = &mut ctx.cpu64.regs;
    r.rbx = m.read::<u64>(buf + x64::RBX);
    r.rbp = m.read::<u64>(buf + x64::RBP);
    r.rsi = m.read::<u64>(buf + x64::RSI);
    r.rdi = m.read::<u64>(buf + x64::RDI);
    r.r12 = m.read::<u64>(buf + x64::R12);
    r.r13 = m.read::<u64>(buf + x64::R12 + 8);
    r.r14 = m.read::<u64>(buf + x64::R12 + 16);
    r.r15 = m.read::<u64>(buf + x64::R12 + 24);
    // The wrapper pops the 8-byte return address after this.
    r.rsp = m.read::<u64>(buf + x64::RSP) - 8;
    for i in 0..10 {
        ctx.cpu64.xmm[6 + i] = m.read::<u128>(buf + x64::XMM6 + 16 * i as u32);
    }
    m.read::<u64>(buf + x64::RIP) as u32
}

#[cfg(not(feature = "x64"))]
fn longjmp64(_ctx: &mut Context, _buf: u32) -> u32 {
    unreachable!()
}
