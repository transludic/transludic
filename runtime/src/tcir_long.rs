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
//! - the `tcir_long_*` entries' signatures, which llvm_long.rs declares from the IR's calls:
//!   a 128-bit argument comes by address and a 128-bit result goes through a first out
//!   pointer.

/// The version of the convention between long-mode compiled code and this file. Change it
/// with any change to the offsets or to an entry's signature or meaning.
pub const ABI: u32 = 1;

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

    // The SSE operations the compiled code doesn't do inline: the runtime's own functions,
    // which Rust mode's translation calls by the same names (tc codegen/sse.rs, mmx.rs).

    /// `tcir_long_<name>(out, x, y)`.
    macro_rules! binary {
        ($($name:ident)*) => {$(
            /// # Safety
            /// The pointers are to 16 readable (`out`: writable) bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(out: *mut u128, x: *const u128, y: *const u128) {
                unsafe { out.write_unaligned(crate::$name(x.read_unaligned(), y.read_unaligned())) }
            }
        )*};
    }
    binary! {
        minps minpd maxps maxpd
        paddb paddw paddd paddq psubb psubw psubd psubq
        paddsb paddsw psubsb psubsw paddusb paddusw psubusb psubusw
        pmullw pmulhw pmulhuw pmaddwd pmuludq
        pminub pmaxub pminsw pmaxsw pavgb pavgw psadbw
        pcmpeqb pcmpeqw pcmpeqd pcmpgtb pcmpgtw pcmpgtd
        packsswb packssdw packuswb
        punpcklbw punpcklwd punpckldq punpcklqdq punpckhbw punpckhwd punpckhdq punpckhqdq
    }

    /// The packed float arithmetic, with the processor's NaNs (Intel SDM vol. 1 table 4-7)
    /// whatever the host's operation gives: `tcir_long_<name>(out, x, y)`.
    macro_rules! arith {
        ($($name:ident $fix:ident)*) => {$(
            /// # Safety
            /// The pointers are to 16 readable (`out`: writable) bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(out: *mut u128, x: *const u128, y: *const u128) {
                let (x, y) = unsafe { (x.read_unaligned(), y.read_unaligned()) };
                unsafe { out.write_unaligned(crate::$fix(x, y, crate::$name(x, y))) }
            }
        )*};
    }
    arith! {
        addps x86_nan_ps subps x86_nan_ps mulps x86_nan_ps divps x86_nan_ps
        addpd x86_nan_pd subpd x86_nan_pd mulpd x86_nan_pd divpd x86_nan_pd
        haddps x86_nan_hps hsubps x86_nan_hps haddpd x86_nan_hpd hsubpd x86_nan_hpd
    }

    /// `tcir_long_<name>(out, x)`.
    macro_rules! unary {
        ($($name:ident)*) => {$(
            /// # Safety
            /// The pointers are to 16 readable (`out`: writable) bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(out: *mut u128, x: *const u128) {
                unsafe { out.write_unaligned(crate::$name(x.read_unaligned())) }
            }
        )*};
    }
    unary! {
        sqrtps sqrtpd rcpps rsqrtps movsldup movshdup
        cvtps2pd cvtpd2ps cvtdq2ps cvtdq2pd cvttps2dq cvtps2dq cvttpd2dq cvtpd2dq
    }

    /// `tcir_long_<name>(out, x, imm)`.
    macro_rules! unary_imm {
        ($($name:ident)*) => {$(
            /// # Safety
            /// The pointers are to 16 readable (`out`: writable) bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(out: *mut u128, x: *const u128, imm: u32) {
                unsafe { out.write_unaligned(crate::$name(x.read_unaligned(), imm as u8)) }
            }
        )*};
    }
    unary_imm! { pshufd pshuflw pshufhw psrldq pslldq }

    /// `tcir_long_<name>(out, x, y, imm)`.
    macro_rules! binary_imm {
        ($($name:ident)*) => {$(
            /// # Safety
            /// The pointers are to 16 readable (`out`: writable) bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(
                out: *mut u128,
                x: *const u128,
                y: *const u128,
                imm: u32,
            ) {
                let (x, y) = unsafe { (x.read_unaligned(), y.read_unaligned()) };
                unsafe { out.write_unaligned(crate::$name(x, y, imm as u8)) }
            }
        )*};
    }
    binary_imm! { shufps shufpd cmpps cmppd }

    /// The shifts by a count (an immediate, or the low 64 bits of the count operand):
    /// `tcir_long_<name>(out, x, n)`.
    macro_rules! shift {
        ($($name:ident)*) => {$(
            /// # Safety
            /// The pointers are to 16 readable (`out`: writable) bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(out: *mut u128, x: *const u128, n: u64) {
                unsafe { out.write_unaligned(crate::$name(x.read_unaligned(), n)) }
            }
        )*};
    }
    shift! { psllw pslld psllq psrlw psrld psrlq psraw psrad }

    /// addsubps, addsubpd: `tcir_long_<name>(out, x, y)`. Lane by lane a subtraction or an
    /// addition of x and y, so the NaN rule is theirs.
    ///
    /// # Safety
    /// The pointers are to 16 readable (`out`: writable) bytes.
    #[unsafe(export_name = "tcir_long_addsubps")]
    pub unsafe extern "C" fn addsubps(out: *mut u128, x: *const u128, y: *const u128) {
        let (x, y) = unsafe { (x.read_unaligned(), y.read_unaligned()) };
        unsafe { out.write_unaligned(crate::x86_nan_ps(x, y, crate::addsubps(x, y))) }
    }
    /// # Safety
    /// The pointers are to 16 readable (`out`: writable) bytes.
    #[unsafe(export_name = "tcir_long_addsubpd")]
    pub unsafe extern "C" fn addsubpd(out: *mut u128, x: *const u128, y: *const u128) {
        let (x, y) = unsafe { (x.read_unaligned(), y.read_unaligned()) };
        unsafe { out.write_unaligned(crate::x86_nan_pd(x, y, crate::addsubpd(x, y))) }
    }

    /// pinsrw: word `imm & 7` of x replaced by v's low 16 bits.
    ///
    /// # Safety
    /// The pointers are to 16 readable (`out`: writable) bytes.
    #[unsafe(export_name = "tcir_long_pinsrw")]
    pub unsafe extern "C" fn pinsrw(out: *mut u128, x: *const u128, v: u32, imm: u32) {
        unsafe { out.write_unaligned(crate::pinsrw(x.read_unaligned(), v, imm as u8 & 7)) }
    }

    /// pextrw: word `imm & 7` of x.
    ///
    /// # Safety
    /// `x` points to 16 readable bytes.
    #[unsafe(export_name = "tcir_long_pextrw")]
    pub unsafe extern "C" fn pextrw(x: *const u128, imm: u32) -> u32 {
        crate::pextrw(unsafe { x.read_unaligned() }, imm as u8 & 7)
    }

    /// The sign-bit masks: `tcir_long_<name>(x)`.
    macro_rules! mask {
        ($($name:ident)*) => {$(
            /// # Safety
            /// `x` points to 16 readable bytes.
            #[unsafe(export_name = concat!("tcir_long_", stringify!($name)))]
            pub unsafe extern "C" fn $name(x: *const u128) -> u32 {
                crate::$name(unsafe { x.read_unaligned() })
            }
        )*};
    }
    mask! { movmskps movmskpd pmovmskb }

    /// A double to an i32 (cvttsd2si, cvtsd2si and the single forms, widened): truncating, or
    /// with `round` to nearest even; the indefinite integer for a NaN or out of range.
    #[unsafe(export_name = "tcir_long_cvt_i32")]
    pub extern "C" fn cvt_i32(v: f64, round: u32) -> u32 {
        crate::cvt_i32(v, round != 0)
    }
    /// `cvt_i32` to an i64.
    #[unsafe(export_name = "tcir_long_cvt_i64")]
    pub extern "C" fn cvt_i64(v: f64, round: u32) -> u64 {
        crate::cvt_i64(v, round != 0)
    }
    #[unsafe(export_name = "tcir_long_rcpss")]
    pub extern "C" fn rcpss(x: u32) -> u32 {
        crate::rcpss(x)
    }
    #[unsafe(export_name = "tcir_long_rsqrtss")]
    pub extern "C" fn rsqrtss(x: u32) -> u32 {
        crate::rsqrtss(x)
    }
    /// ldmxcsr: MXCSR isn't modelled; a mode it asks for is reported (fpu.rs).
    #[unsafe(export_name = "tcir_long_ldmxcsr")]
    pub extern "C" fn ldmxcsr(v: u32) {
        crate::ldmxcsr(v);
    }
}
