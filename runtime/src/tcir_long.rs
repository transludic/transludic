//! The host side of tc IR mode for 64-bit (long mode) code (ticket 2853; theseus-jit
//! ir_long.rs, front_long.rs, llvm_long.rs). A compiled function has the 32-bit pipeline's
//! shape (tcir.rs `TFn`) and its generated wrapper calls `tcir::enter`, so the exit kinds are
//! decoded there and nowhere here. This file is the rest of what the compiled code needs.
//!
//! THE CONVENTION on this side, all of it here:
//! - `ABI`, which a generated crate asserts, so that one made for another convention fails to
//!   build instead of running;
//! - where the registers are from `st` (`tcir_long_regs_off`, and the order of `Regs64`'s
//!   fields, asserted below); the XMM registers are at tcir.rs's `tcir_xmm_off`;
//! - the `tcir_long_*` entries' signatures, which llvm_long.rs declares from the IR's calls.
//!   Where an instruction means the same in 32-bit code, both pipelines call tcir.rs's entry.

/// The version of the convention between long-mode compiled code and this file. Change it
/// with any change to the offsets or to an entry's signature or meaning.
pub const ABI: u32 = 2;

#[cfg(feature = "x64")]
pub use imp::*;

#[cfg(feature = "x64")]
mod imp {
    use crate::machine::Cpu64;
    use crate::{ContFn, Context, Regs64, Rep};
    use std::mem::offset_of;

    /// The offset of `Context::cpu64.regs` from `Context::cpu` (`st`): rax..r15 as 16 u64 in
    /// encoding order, then gs_base.
    #[unsafe(no_mangle)]
    #[allow(non_upper_case_globals)]
    pub static tcir_long_regs_off: u64 =
        (offset_of!(Context, cpu64) + offset_of!(Cpu64, regs) - offset_of!(Context, cpu)) as u64;

    const _: () = {
        assert!(offset_of!(Regs64, rax) == 0 && offset_of!(Regs64, rcx) == 8);
        assert!(offset_of!(Regs64, rdx) == 16 && offset_of!(Regs64, rbx) == 24);
        assert!(offset_of!(Regs64, rsp) == 32 && offset_of!(Regs64, rbp) == 40);
        assert!(offset_of!(Regs64, rsi) == 48 && offset_of!(Regs64, rdi) == 56);
        assert!(offset_of!(Regs64, r8) == 64 && offset_of!(Regs64, r9) == 72);
        assert!(offset_of!(Regs64, r10) == 80 && offset_of!(Regs64, r11) == 88);
        assert!(offset_of!(Regs64, r12) == 96 && offset_of!(Regs64, r13) == 104);
        assert!(offset_of!(Regs64, r14) == 112 && offset_of!(Regs64, r15) == 120);
        assert!(offset_of!(Regs64, gs_base) == 128);
        assert!(std::mem::size_of::<[u128; 16]>() == 256);
        assert!(cfg!(target_endian = "little"));
    };

    /// The Context whose `cpu` is at `st` (tcir.rs `ctx_of`).
    ///
    /// # Safety
    /// `st` is the pointer the compiled function was entered with, and the Context is not
    /// otherwise in use meanwhile.
    #[inline(always)]
    unsafe fn ctx_of<'a>(st: *mut u8) -> &'a mut Context {
        unsafe { &mut *(st.sub(offset_of!(Context, cpu)) as *mut Context) }
    }

    /// A string instruction, through the same Context methods Rust mode's translation calls
    /// (tc codegen/string.rs codegen_string64). `op`: 0 movs, 1 stos, 2 lods, 3 scas, 4 cmps;
    /// `size` in bytes; `rep`: 0 none, 1 rep/repe, 2 repne.
    ///
    /// # Safety
    /// As for `ctx_of`; the compiled code wrote its registers and flags back before the call.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_string(st: *mut u8, op: u32, size: u32, rep: u32) {
        let ctx = unsafe { ctx_of(st) };
        let one: fn(&mut Context, u32) = match op {
            0 => Context::movs64,
            1 => Context::stos64,
            2 => Context::lods64,
            3 => Context::scas64,
            4 => Context::cmps64,
            _ => unreachable!("tcir_long_string: op {op}"),
        };
        match (op, rep) {
            (_, 0) => one(ctx, size),
            (0, _) => ctx.rep_movs64(size),
            (1, _) => ctx.rep_stos64(size),
            (2, _) => ctx.rep64(Rep::REP, |ctx| one(ctx, size)),
            (_, 1) => ctx.rep64(Rep::REPE, |ctx| one(ctx, size)),
            _ => ctx.rep64(Rep::REPNE, |ctx| one(ctx, size)),
        }
    }

    /// cpuid, as Rust mode's (`Context::cpuid64`).
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_cpuid(st: *mut u8) {
        unsafe { ctx_of(st) }.cpuid64();
    }

    /// A divide error (#DE) at `at`: a zero divisor, or a quotient that doesn't fit. Nothing
    /// delivers exceptions to 64-bit code yet, so it is a failure that names the place.
    /// (Rust mode: a zero divisor is a Rust panic at the division, a quotient that doesn't
    /// fit is truncated and the code goes on.)
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_divide_error(_st: *mut u8, at: u32) -> ! {
        crate::note_failure("divide-error", at);
        panic!("divide error (#DE) at {at:#x} in 64-bit code: no handler is delivered to");
    }

    /// A 64-bit trap instruction (`int3` -> `0x80000003`, `int1` -> `0x80000004`, `ud2` ->
    /// `0xc000001d`) reached at `at` (deusex-web issue 3123): delivers the native Windows
    /// exception through `Context::trap64`, returning the handler address to unwind to, or
    /// panics naming the exception code and address when no handler takes it.
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_trap(st: *mut u8, code: u32, at: u32) -> u32 {
        let ctx = unsafe { ctx_of(st) };
        if let Some(to) = ctx.trap64(code, at) {
            return to;
        }
        crate::note_failure("trap64", at);
        panic!("exception {code:#010x} at {at:#x} in 64-bit code: no handler is delivered to");
    }

    /// The builtin `func`, called in place from the call instruction before `next` (Rust
    /// mode's `ctx.call_builtin64(next, func)` and the lines after it): 0, or the address the
    /// builtin redirected to (an exception's handler, a longjmp), which the compiled code
    /// leaves to.
    pub fn builtin(ctx: &mut Context, next: u32, func: ContFn) -> u32 {
        ctx.call_builtin64(next, func);
        std::mem::take(&mut ctx.redirect)
    }

    /// `builtin` from a C entry tc writes for a module without a layout.
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    pub unsafe fn builtin_shim(st: *mut u8, next: u32, func: ContFn) -> u32 {
        builtin(unsafe { ctx_of(st) }, next, func)
    }

    /// `builtin` for the builtin whose block is at `addr` (Rust mode's
    /// `ctx.call_builtin_at64(next, addr)`).
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_builtin_at(st: *mut u8, next: u32, addr: u32) -> u32 {
        let ctx = unsafe { ctx_of(st) };
        ctx.call_builtin_at64(next, addr);
        std::mem::take(&mut ctx.redirect)
    }

    /// xchg of 8 bytes with memory at `addr`, atomically: the old value (the smaller sizes
    /// are tcir.rs's `tcir_xchg`).
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_xchg(st: *mut u8, addr: u32, val: u64) -> u64 {
        unsafe { ctx_of(st) }.memory.atomic_swap::<u64>(addr, val)
    }

    /// A lock-prefixed read-modify-write of 8 bytes at `addr`, atomically (`op` is
    /// `crate::tcir::LOCKED_*`): the old value back (the smaller sizes are tcir.rs's
    /// `tcir_locked`).
    ///
    /// # Safety
    /// As for `tcir_long_string`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_long_locked(
        st: *mut u8,
        op: u32,
        addr: u32,
        val: u64,
    ) -> u64 {
        use crate::tcir::{
            LOCKED_ADD, LOCKED_AND, LOCKED_NEG, LOCKED_OR, LOCKED_SUB, LOCKED_XOR, locked_rmw,
        };
        let m = &unsafe { ctx_of(st) }.memory;
        locked_rmw::<u64>(m, addr, |a| match op {
            LOCKED_ADD => a.wrapping_add(val),
            LOCKED_SUB => a.wrapping_sub(val),
            LOCKED_AND => a & val,
            LOCKED_OR => a | val,
            LOCKED_XOR => a ^ val,
            LOCKED_NEG => 0u64.wrapping_sub(a),
            _ => unreachable!("tcir_long_locked: op {op}"),
        })
    }

    /// fld of an 80-bit float: its significand (`low`), and its sign and exponent.
    #[unsafe(no_mangle)]
    pub extern "C" fn tcir_long_fld80(low: u64, high: u32) -> f64 {
        let mut b = [0; 10];
        b[..8].copy_from_slice(&low.to_le_bytes());
        b[8..].copy_from_slice(&(high as u16).to_le_bytes());
        crate::fpu::f80_to_f64(b)
    }

    /// fstp to an 80-bit float: its significand.
    #[unsafe(no_mangle)]
    pub extern "C" fn tcir_long_fst80_low(v: f64) -> u64 {
        let [b @ .., _, _] = crate::fpu::f64_to_f80(v);
        u64::from_le_bytes(b)
    }

    /// fstp to an 80-bit float: its sign and exponent.
    #[unsafe(no_mangle)]
    pub extern "C" fn tcir_long_fst80_high(v: f64) -> u32 {
        let [.., a, b] = crate::fpu::f64_to_f80(v);
        u16::from_le_bytes([a, b]) as u32
    }
}
