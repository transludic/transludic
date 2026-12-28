// The x87, MMX and SSE bodies, compiled once per instruction width: `include!`d by interp_isa.rs
// and interp_isa64.rs, which supply `Dec`, `ea`, `get`, `set`, `get_int`, `get_mem64`, `size_of`,
// `cond`, `gp_fault`, `unimplemented` and maskmov's address at their own width.

// ---- x87 (tc fpu.rs without a static stack plan: ctx.cpu.fpu).

fn st_index(r: Register) -> usize {
    r as usize - Register::ST0 as usize
}

fn fpu_get(ctx: &Context, i: &Dec, n: u32) -> f64 {
    match i.op_kind(n) {
        OpKind::Register => ctx.cpu.fpu.get(st_index(i.op_register(n))),
        OpKind::Memory => {
            let a = ea(ctx, i);
            match i.memory_size() {
                MemorySize::Float32 => ctx.memory.read::<f32>(a) as f64,
                MemorySize::Float64 => quiet_f64(ctx.memory.read::<f64>(a)),
                MemorySize::Float80 => crate::f80_to_f64(ctx.memory.read::<[u8; 10]>(a)),
                _ => unimplemented(ctx, i, "x87 memory operand"),
            }
        }
        _ => unimplemented(ctx, i, "x87 operand"),
    }
}

/// An x87 arithmetic instruction's operand n (fadd..fdivr): as fpu_get, but an m32/m64 NaN as
/// it is in memory, signalling or quiet, for x87_nan64 (an SNaN loses to a QNaN there; fld
/// quiets it, the arithmetic doesn't first: Intel SDM vol. 1 table 4-7).
fn fpu_arith_src(ctx: &Context, i: &Dec, n: u32) -> f64 {
    if i.op_kind(n) == OpKind::Memory {
        let a = ea(ctx, i);
        match i.memory_size() {
            MemorySize::Float32 => return f64::from_bits(widen_raw32(ctx.memory.read::<u32>(a))),
            MemorySize::Float64 => return f64::from_bits(ctx.memory.read::<u64>(a)),
            _ => {}
        }
    }
    fpu_get(ctx, i, n)
}

/// A double's signalling NaN made quiet (the top fraction bit set; sign and payload kept), as the
/// x87 does when it loads or stores one with the invalid-operation exception masked (Intel SDM
/// vol. 1 4.8.3.4; deusex-web issue 2190). The stack keeps f64s, so a raw copy kept it
/// signalling. Singles go through the host's widening and narrowing (cvtss2sd and cvtsd2ss on
/// x86), which quieten.
fn quiet_f64(v: f64) -> f64 {
    if v.is_nan() {
        f64::from_bits(v.to_bits() | 1 << 51)
    } else {
        v
    }
}

fn fpu_set(ctx: &mut Context, i: &Dec, n: u32, v: f64) {
    match i.op_kind(n) {
        OpKind::Register => ctx.cpu.fpu.set(st_index(i.op_register(n)), v),
        OpKind::Memory => {
            let a = ea(ctx, i);
            match i.memory_size() {
                MemorySize::Float32 => {
                    let f = crate::x87_to_f32(ctx.cpu.fpu.control, v);
                    ctx.memory.write::<f32>(a, f)
                }
                MemorySize::Float64 => ctx.memory.write::<f64>(a, quiet_f64(v)),
                MemorySize::Float80 => ctx.memory.write::<[u8; 10]>(a, crate::f64_to_f80(v)),
                _ => unimplemented(ctx, i, "x87 memory operand"),
            }
        }
        _ => unimplemented(ctx, i, "x87 operand"),
    }
}

/// fist/fistp/fisttp's store of an integer of the operand's size.
fn fpu_store_int(ctx: &mut Context, i: &Dec, v: i64) {
    match size_of(i, 0) {
        8 => {
            let a = ea(ctx, i);
            ctx.memory.write::<u64>(a, v as u64);
        }
        _ => set(ctx, i, 0, v as u32),
    }
}

fn fpu(ctx: &mut Context, i: &Dec) -> Option<Flow> {
    use Mnemonic::*;
    let m = i.mnemonic();
    let st0 = |ctx: &Context| ctx.cpu.fpu.get(0);
    match m {
        Fld => {
            let v = fpu_get(ctx, i, 0);
            ctx.cpu.fpu.push(v);
        }
        Fild => {
            let v = get_int(ctx, i, 0) as f64;
            ctx.cpu.fpu.push(v);
        }
        Fldz => ctx.cpu.fpu.push(0.0),
        Fld1 => ctx.cpu.fpu.push(1.0),
        Fldpi => ctx.cpu.fpu.push(std::f64::consts::PI),
        Fldl2e => ctx.cpu.fpu.push(std::f64::consts::LOG2_E),
        Fldln2 => ctx.cpu.fpu.push(std::f64::consts::LN_2),
        Fldl2t => ctx.cpu.fpu.push(std::f64::consts::LOG2_10),
        Fldlg2 => ctx.cpu.fpu.push(std::f64::consts::LOG10_2),
        // fstpnce: fstp st(i)'s alias at d9 d8+i (iced decodes df d0+i, df d8+i as Fstp).
        Fst | Fstp | Fstpnce => {
            let v = st0(ctx);
            fpu_set(ctx, i, 0, v);
            if m != Fst {
                ctx.cpu.fpu.pop();
            }
        }
        Fist | Fistp => {
            let v = st0(ctx);
            let fpu = &ctx.cpu.fpu;
            let n = match size_of(i, 0) {
                2 => fpu.to_i16(v) as i64,
                4 => fpu.to_i32(v) as i64,
                _ => fpu.to_i64(v),
            };
            fpu_store_int(ctx, i, n);
            if m == Fistp {
                ctx.cpu.fpu.pop();
            }
        }
        Fisttp => {
            let bits = size_of(i, 0) * 8;
            let lim = 2f64.powi(bits as i32 - 1);
            let t = st0(ctx).trunc();
            let n = if t >= -lim && t < lim {
                t as i64
            } else {
                i64::MIN >> (64 - bits)
            };
            fpu_store_int(ctx, i, n);
            ctx.cpu.fpu.pop();
        }
        Fadd | Faddp | Fsub | Fsubp | Fsubr | Fsubrp | Fmul | Fmulp | Fdivp | Fdivrp | Fdivr
        | Fdiv => {
            // The operands as the x87 sees them: a memory NaN not yet quieted (fpu_arith_src).
            let (a, b) = if i.op_count() == 1 {
                (st0(ctx), fpu_arith_src(ctx, i, 0))
            } else {
                (fpu_get(ctx, i, 0), fpu_get(ctx, i, 1))
            };
            let (a, b) = if matches!(m, Fsubr | Fsubrp | Fdivr | Fdivrp) {
                (b, a)
            } else {
                (a, b)
            };
            // PC and RC (fpu_pc.rs, issue 2463).
            let cw = ctx.cpu.fpu.control;
            let v = match m {
                Fadd | Faddp => crate::x87_add(cw, a, b),
                Fsub | Fsubp | Fsubr | Fsubrp => crate::x87_sub(cw, a, b),
                Fmul | Fmulp => crate::x87_mul(cw, a, b),
                _ => crate::x87_div(cw, a, b),
            };
            // A NaN result is the x87's, not the host's or the build's (sse.rs x87_nan64).
            let v = if v.is_nan() {
                f64::from_bits(x87_nan64(a.to_bits(), b.to_bits()))
            } else {
                v
            };
            if i.op_count() == 1 {
                ctx.cpu.fpu.set(0, v);
            } else {
                fpu_set(ctx, i, 0, v);
            }
            if matches!(m, Faddp | Fsubp | Fsubrp | Fmulp | Fdivp | Fdivrp) {
                ctx.cpu.fpu.pop();
            }
        }
        Fimul | Fiadd | Fisub | Fisubr | Fidiv | Fidivr => {
            let n = get_int(ctx, i, 0) as f64;
            let s = st0(ctx);
            let cw = ctx.cpu.fpu.control;
            let v = match m {
                Fimul => crate::x87_mul(cw, s, n),
                Fiadd => crate::x87_add(cw, s, n),
                Fisub => crate::x87_sub(cw, s, n),
                Fisubr => crate::x87_sub(cw, n, s),
                Fidiv => crate::x87_div(cw, s, n),
                _ => crate::x87_div(cw, n, s),
            };
            let v = if v.is_nan() {
                f64::from_bits(x87_nan64(s.to_bits(), n.to_bits()))
            } else {
                v
            };
            ctx.cpu.fpu.set(0, v);
        }
        Fprem | Fprem1 => {
            let (r, cc) = FPU::remainder(st0(ctx), ctx.cpu.fpu.get(1), m == Fprem1);
            ctx.cpu.fpu.cc = cc;
            ctx.cpu.fpu.set(0, r);
        }
        Fabs => ctx.cpu.fpu.set(0, st0(ctx).abs()),
        Frndint => {
            let v = ctx.cpu.fpu.round(st0(ctx));
            ctx.cpu.fpu.set(0, v);
        }
        // x87_fns.rs: the steps tc IR calls too (tcir.rs tcir_fscale ..).
        Fscale => {
            let v = crate::x87_fns::fscale(st0(ctx), ctx.cpu.fpu.get(1));
            ctx.cpu.fpu.set(0, v);
        }
        F2xm1 => ctx.cpu.fpu.set(0, crate::x87_fns::f2xm1(st0(ctx))),
        Fyl2x | Fyl2xp1 => {
            let (x, y) = (st0(ctx), ctx.cpu.fpu.get(1));
            let v = if m == Fyl2x {
                crate::x87_fns::fyl2x(x, y)
            } else {
                crate::x87_fns::fyl2xp1(x, y)
            };
            ctx.cpu.fpu.set(1, v);
            ctx.cpu.fpu.pop();
        }
        Fptan => {
            let x = st0(ctx);
            if FPU::trig_out_of_range(x) {
                ctx.cpu.fpu.cc |= crate::fpu::Status::C2.bits();
            } else {
                ctx.cpu.fpu.cc &= !crate::fpu::Status::C2.bits();
                ctx.cpu.fpu.set(0, x.tan());
                ctx.cpu.fpu.push(1.0);
            }
        }
        Fchs => ctx.cpu.fpu.set(0, -st0(ctx)),
        Fsin => {
            let x = st0(ctx);
            if FPU::trig_out_of_range(x) {
                ctx.cpu.fpu.cc |= crate::fpu::Status::C2.bits();
            } else {
                ctx.cpu.fpu.cc &= !crate::fpu::Status::C2.bits();
                ctx.cpu.fpu.set(0, x.sin());
            }
        }
        Fcos => {
            let x = st0(ctx);
            if FPU::trig_out_of_range(x) {
                ctx.cpu.fpu.cc |= crate::fpu::Status::C2.bits();
            } else {
                ctx.cpu.fpu.cc &= !crate::fpu::Status::C2.bits();
                ctx.cpu.fpu.set(0, x.cos());
            }
        }
        Fsincos => {
            let x = st0(ctx);
            if FPU::trig_out_of_range(x) {
                ctx.cpu.fpu.cc |= crate::fpu::Status::C2.bits();
            } else {
                ctx.cpu.fpu.cc &= !crate::fpu::Status::C2.bits();
                ctx.cpu.fpu.set(0, x.sin());
                ctx.cpu.fpu.push(x.cos());
            }
        }
        // PC and RC (fpu_pc.rs, issue 2463). A NaN result is x86's, not the host's or the build's:
        // quiet(x) for a NaN, else the default NaN (fsqrt of a negative); probed with the host's
        // fsqrt (theseus-jit tests_lowered3 x87_sqrt_hardware).
        Fsqrt => {
            let x = st0(ctx);
            let r = crate::x87_sqrt(ctx.cpu.fpu.control, x);
            let r = if r.is_nan() {
                f64::from_bits(x86_nan64(x.to_bits(), x.to_bits()))
            } else {
                r
            };
            ctx.cpu.fpu.set(0, r)
        }
        Fxch => {
            let t = fpu_get(ctx, i, 0);
            let o = fpu_get(ctx, i, 1);
            fpu_set(ctx, i, 0, o);
            fpu_set(ctx, i, 1, t);
        }
        Fcom | Fcomp | Fucom | Fucomp => {
            let (a, b) = if i.op_count() == 1 {
                (st0(ctx), fpu_get(ctx, i, 0))
            } else {
                (fpu_get(ctx, i, 0), fpu_get(ctx, i, 1))
            };
            ctx.cpu.fpu.cc = FPU::compared(a.partial_cmp(&b));
            if matches!(m, Fcomp | Fucomp) {
                ctx.cpu.fpu.pop();
            }
        }
        // P6 FCMOVcc: ST(0) = ST(i) if the condition on the integer flags holds; no stack effect.
        Fcmovb | Fcmovnb | Fcmove | Fcmovne | Fcmovbe | Fcmovnbe | Fcmovu | Fcmovnu => {
            use ConditionCode::*;
            let cc = match m {
                Fcmovb => b,
                Fcmovnb => ae,
                Fcmove => e,
                Fcmovne => ne,
                Fcmovbe => be,
                Fcmovnbe => a,
                Fcmovu => p,
                _ => np,
            };
            if cond(ctx, cc) {
                let v = fpu_get(ctx, i, 1);
                fpu_set(ctx, i, 0, v);
            }
        }
        Fcomi | Fcomip | Fucomi | Fucomip => {
            let (a, b) = (fpu_get(ctx, i, 0), fpu_get(ctx, i, 1));
            crate::ucomi(a, b, &mut ctx.cpu.flags);
            ctx.cpu.fpu.cc &= !crate::fpu::Status::C1.bits();
            if matches!(m, Fcomip | Fucomip) {
                ctx.cpu.fpu.pop();
            }
        }
        Ficom | Ficomp => {
            let n = get_int(ctx, i, 0) as f64;
            ctx.cpu.fpu.cc = FPU::compared(st0(ctx).partial_cmp(&n));
            if m == Ficomp {
                ctx.cpu.fpu.pop();
            }
        }
        Ftst => ctx.cpu.fpu.cc = FPU::compared(st0(ctx).partial_cmp(&0.0)),
        // st(0) as an 80-bit register holds it, or empty (runtime fpu.rs examine_st0).
        Fxam => ctx.cpu.fpu.cc = ctx.cpu.fpu.examine_st0(),
        Fcompp | Fucompp => {
            ctx.cpu.fpu.cc = FPU::compared(st0(ctx).partial_cmp(&ctx.cpu.fpu.get(1)));
            ctx.cpu.fpu.pop();
            ctx.cpu.fpu.pop();
        }
        Fnstsw => {
            let v = ctx.cpu.fpu.status() as u32;
            set(ctx, i, 0, v);
        }
        Fnclex | Fnop => {}
        Ffree => ctx.cpu.fpu.free(st_index(i.op0_register())),
        Ffreep => ctx.cpu.fpu.freep(st_index(i.op0_register())),
        Fincstp => ctx.cpu.fpu.incstp(),
        // fneni, fndisi: the 8087's interrupt mask; no-ops from the 80287 on.
        Fneni | Fndisi => {}
        Fdecstp => ctx.cpu.fpu.decstp(),
        Fxtract => ctx.cpu.fpu.fxtract(),
        Fbld => {
            let a = ea(ctx, i);
            ctx.fbld(a);
        }
        Fbstp => {
            let a = ea(ctx, i);
            ctx.fbstp(a);
        }
        // Intel SDM FNINIT: the status word is cleared, condition codes included (issue 908).
        Fninit => ctx.cpu.fpu.init(),
        // The environment and state images, through the runtime's (as tc). The 16-bit operand
        // size forms store the 14/94-byte formats.
        Fnstenv | Fstenv | Fldenv | Fnsave | Fsave | Frstor => {
            let a = ea(ctx, i);
            let wide = matches!(i.memory_size().size(), 28 | 108);
            match m {
                Fnstenv | Fstenv => ctx.fnstenv(a, wide),
                Fldenv => ctx.fldenv(a, wide),
                Fnsave | Fsave => ctx.fnsave(a, wide),
                _ => ctx.frstor(a, wide),
            }
        }
        Fxsave | Fxsave64 => {
            let a = ea(ctx, i);
            ctx.fxsave(a);
        }
        Fxrstor | Fxrstor64 => {
            let a = ea(ctx, i);
            let mxcsr = ctx.memory.read::<u32>(a.wrapping_add(24));
            if mxcsr & !crate::fpu::MXCSR_MASK != 0
                && let Some(to) = gp_fault(ctx, i, 0, &format!("unsupported MXCSR bits {mxcsr:#x}"))
            {
                return Some(Flow::Fault(to));
            }
            ctx.fxrstor(a);
        }
        Fnstcw => {
            let v = ctx.cpu.fpu.control as u32;
            set(ctx, i, 0, v);
        }
        Fldcw => {
            let cw = get(ctx, i, 0) as u16;
            ctx.cpu.fpu.set_control(cw);
        }
        Fpatan => {
            let t = st0(ctx);
            ctx.cpu.fpu.pop();
            let v = st0(ctx).atan2(t);
            ctx.cpu.fpu.set(0, v);
        }
        _ => return None,
    }
    Some(Flow::Next)
}

// ---- MMX, and the SSE2 integer forms on XMM registers (tc mmx.rs).

fn mm_index(r: Register) -> Option<usize> {
    let k = (r as usize).wrapping_sub(Register::MM0 as usize);
    (k < 8).then_some(k)
}

fn mm_get(ctx: &Context, k: usize) -> M64 {
    let m = &ctx.cpu.mmx;
    [m.mm0, m.mm1, m.mm2, m.mm3, m.mm4, m.mm5, m.mm6, m.mm7][k]
}

fn mm_set(ctx: &mut Context, k: usize, v: M64) {
    let m = &mut ctx.cpu.mmx;
    *[
        &mut m.mm0, &mut m.mm1, &mut m.mm2, &mut m.mm3, &mut m.mm4, &mut m.mm5, &mut m.mm6,
        &mut m.mm7,
    ][k] = v;
}

/// An SSE2 form (an XMM operand) rather than MMX.
fn is_wide(i: &Dec) -> bool {
    (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Register && i.op_register(n).is_xmm())
}

/// Operand n of an MMX form: an MMX register or 64 bits of memory.
fn mget(ctx: &Context, i: &Dec, n: u32) -> M64 {
    match i.op_kind(n) {
        OpKind::Register => match mm_index(i.op_register(n)) {
            Some(k) => mm_get(ctx, k),
            None => unimplemented(ctx, i, "MMX operand"),
        },
        OpKind::Memory => m64(get_mem64(ctx, i)),
        _ => unimplemented(ctx, i, "MMX operand"),
    }
}

fn mset(ctx: &mut Context, i: &Dec, n: u32, v: M64) {
    match i.op_kind(n) {
        OpKind::Register => match mm_index(i.op_register(n)) {
            Some(k) => mm_set(ctx, k, v),
            None => unimplemented(ctx, i, "MMX operand"),
        },
        OpKind::Memory => {
            let a = ea(ctx, i);
            ctx.memory.write::<u64>(a, m64_to_u64(v));
        }
        _ => unimplemented(ctx, i, "MMX operand"),
    }
}

/// punpckl*'s source, whose MMX memory form reads only 32 bits.
fn mget_low(ctx: &Context, i: &Dec, n: u32) -> M64 {
    if i.op_kind(n) == OpKind::Memory {
        return m64_from_u32(get(ctx, i, n));
    }
    mget(ctx, i, n)
}

/// A shift count: an immediate, or an MMX register or memory as a u64.
fn mcount(ctx: &Context, i: &Dec, n: u32) -> u64 {
    match i.op_kind(n) {
        OpKind::Immediate8 => i.immediate8() as u64,
        _ => m64_to_u64(mget(ctx, i, n)),
    }
}

/// The binary MMX/SSE2 integer ops named after their mnemonic, as `$m => $f` pairs, applied by
/// `$apply!(f)` (an expression of the op).
macro_rules! vector_binops {
    ($m:expr, $apply:ident) => {{
        use Mnemonic::*;
        match $m {
            Pxor => $apply!(pxor),
            Pand => $apply!(pand),
            Por => $apply!(por),
            Pandn => $apply!(pandn),
            Paddsb => $apply!(paddsb),
            Paddsw => $apply!(paddsw),
            Paddusb => $apply!(paddusb),
            Pmullw => $apply!(pmullw),
            Pmulhw => $apply!(pmulhw),
            Packuswb => $apply!(packuswb),
            Psubusb => $apply!(psubusb),
            Psubw => $apply!(psubw),
            Paddb => $apply!(paddb),
            Paddw => $apply!(paddw),
            Paddd => $apply!(paddd),
            Paddusw => $apply!(paddusw),
            Psubb => $apply!(psubb),
            Psubd => $apply!(psubd),
            Psubsb => $apply!(psubsb),
            Psubsw => $apply!(psubsw),
            Psubusw => $apply!(psubusw),
            Pmaddwd => $apply!(pmaddwd),
            Packsswb => $apply!(packsswb),
            Packssdw => $apply!(packssdw),
            Punpckhbw => $apply!(punpckhbw),
            Punpckhwd => $apply!(punpckhwd),
            Punpckhdq => $apply!(punpckhdq),
            Pcmpeqb => $apply!(pcmpeqb),
            Pcmpeqw => $apply!(pcmpeqw),
            Pcmpeqd => $apply!(pcmpeqd),
            Pcmpgtb => $apply!(pcmpgtb),
            Pcmpgtw => $apply!(pcmpgtw),
            Pcmpgtd => $apply!(pcmpgtd),
            Paddq => $apply!(paddq),
            Psubq => $apply!(psubq),
            Pmuludq => $apply!(pmuludq),
            Pmulhuw => $apply!(pmulhuw),
            Pminub => $apply!(pminub),
            Pmaxub => $apply!(pmaxub),
            Pminsw => $apply!(pminsw),
            Pmaxsw => $apply!(pmaxsw),
            Pavgb => $apply!(pavgb),
            Pavgw => $apply!(pavgw),
            Psadbw => $apply!(psadbw),
            _ => return None,
        }
    }};
}

macro_rules! vector_shifts {
    ($m:expr, $apply:ident) => {{
        use Mnemonic::*;
        match $m {
            Psllw => $apply!(psllw),
            Pslld => $apply!(pslld),
            Psllq => $apply!(psllq),
            Psrlw => $apply!(psrlw),
            Psrld => $apply!(psrld),
            Psrlq => $apply!(psrlq),
            Psraw => $apply!(psraw),
            Psrad => $apply!(psrad),
            _ => return None,
        }
    }};
}

macro_rules! vector_unpackl {
    ($m:expr, $apply:ident) => {{
        use Mnemonic::*;
        match $m {
            Punpcklbw => $apply!(punpcklbw),
            Punpcklwd => $apply!(punpcklwd),
            Punpckldq => $apply!(punpckldq),
            _ => return None,
        }
    }};
}

/// maskmovq and maskmovdqu's destination: edi, or di under a 16-bit address size, in ds or the
/// prefix's segment (Intel SDM vol. 2B MASKMOVQ); its linear address, as `ea_any`'s.
fn maskmov_at(ctx: &Context, i: &Dec) -> u32 {
    let edi = ctx.cpu.regs.edi;
    let at = match i.op0_kind() {
        OpKind::MemorySegDI => edi & 0xffff,
        _ => edi,
    };
    let seg = i.memory_segment();
    if ctx.cpu.real_mode {
        return crate::segofs::segofs(reg_get(ctx, seg) as u16, 0).wrapping_add(at);
    }
    at.wrapping_add(segment_base(ctx, seg))
}

/// Execute `maskmovq` / `maskmovdqu`, wrapping `DI` at 16 bits (`0xFFFF -> 0x0000`) when using
/// 16-bit addressing (`OpKind::MemorySegDI`, E8.4).
fn do_maskmov(ctx: &mut Context, i: &Dec, v: u128, mask: u128, n: u32) {
    if i.op0_kind() == OpKind::MemorySegDI {
        let di = ctx.cpu.regs.edi as u16;
        let seg = i.memory_segment();
        let base = if ctx.cpu.real_mode {
            crate::segofs::segofs(reg_get(ctx, seg) as u16, 0)
        } else {
            segment_base(ctx, seg)
        };
        for k in 0..n {
            if mask >> (8 * k + 7) & 1 != 0 {
                let off = di.wrapping_add(k as u16) as u32;
                ctx.memory
                    .write::<u8>(base.wrapping_add(off), (v >> (8 * k)) as u8);
            }
        }
    } else {
        let at = maskmov_at(ctx, i);
        ctx.maskmov(at, v, mask, n);
    }
}
/// The MMX forms; the XMM forms are `xmm_int`'s.
fn mmx(ctx: &mut Context, i: &Dec) -> bool {
    use Mnemonic::*;
    let m = i.mnemonic();
    // The SSE1 conversions between singles and an MMX register have an XMM operand too.
    if is_wide(i)
        && !matches!(
            m,
            Cvttps2pi
                | Cvtps2pi
                | Cvtpi2ps
                | Cvtpi2pd
                | Cvtpd2pi
                | Cvttpd2pi
                | Movdq2q
                | Movq2dq
                | Maskmovdqu
        )
    {
        return xmm_int(ctx, i);
    }
    match m {
        Movd => {
            if let Some(k) = (i.op0_kind() == OpKind::Register)
                .then(|| mm_index(i.op0_register()))
                .flatten()
            {
                let v = get(ctx, i, 1);
                mm_set(ctx, k, m64_from_u32(v));
            } else {
                let v = m64_to_u32(mget(ctx, i, 1));
                set(ctx, i, 0, v);
            }
        }
        Movq | Movntq => {
            let v = mget(ctx, i, 1);
            mset(ctx, i, 0, v);
        }
        // femms (0f 0e, AMD 3DNow!): emms, but for leaving the registers' contents undefined.
        Emms | Femms => {
            ctx.cpu.fpu.emms();
            return true;
        }
        Pshufw => {
            let v = pshufw(mget(ctx, i, 1), i.immediate8());
            mset(ctx, i, 0, v);
        }
        Pinsrw => {
            let v = pinsrw(mget(ctx, i, 0), get(ctx, i, 1), i.immediate8());
            mset(ctx, i, 0, v);
        }
        Pextrw => {
            let v = pextrw(mget(ctx, i, 1), i.immediate8());
            set(ctx, i, 0, v);
        }
        Pmovmskb => {
            let v = pmovmskb(mget(ctx, i, 1));
            set(ctx, i, 0, v);
        }
        Maskmovq => {
            let (v, mask) = (m64_to_u64(mget(ctx, i, 1)), m64_to_u64(mget(ctx, i, 2)));
            do_maskmov(ctx, i, v as u128, mask as u128, 8);
        }
        #[cfg(feature = "x64")]
        Maskmovdqu => {
            let (v, mask) = (
                xmm_reg(ctx, i.op1_register()),
                xmm_reg(ctx, i.op_register(2)),
            );
            do_maskmov(ctx, i, v, mask, 16);
            return true;
        }
        #[cfg(feature = "x64")]
        Movdq2q => {
            let v = m64(xmm_reg(ctx, i.op1_register()) as u64);
            mset(ctx, i, 0, v);
        }
        #[cfg(feature = "x64")]
        Movq2dq => {
            let v = m64_to_u64(mget(ctx, i, 1)) as u128;
            xmm_set_reg(ctx, i.op0_register(), v);
        }
        #[cfg(feature = "x64")]
        Cvttps2pi | Cvtps2pi => {
            // The XMM side is the low 64 bits; memory is always 64 bits.
            let src = match i.op1_kind() {
                OpKind::Register => xmm_reg(ctx, i.op1_register()) as u64,
                _ => get_mem64(ctx, i),
            };
            let v = m64(if m == Cvtps2pi {
                cvtps2pi_mxcsr(src, ctx.cpu.mxcsr)
            } else {
                cvtps2pi(src, false)
            });
            mset(ctx, i, 0, v);
        }
        // The SSE2 forms between doubles and an MMX register (66 0f 2a, 66 0f 2d, 66 0f 2c):
        // cvtpi2pd writes the whole XMM register; cvt(t)pd2pi reads all 128 bits.
        #[cfg(feature = "x64")]
        Cvtpi2pd => {
            let src = match i.op1_kind() {
                OpKind::Register => m64_to_u64(mget(ctx, i, 1)),
                _ => get_mem64(ctx, i),
            };
            xmm_set_reg(ctx, i.op0_register(), cvtdq2pd(src as u128));
        }
        #[cfg(feature = "x64")]
        Cvtpd2pi | Cvttpd2pi => {
            let src = xget(ctx, i, 1);
            let v = if m == Cvtpd2pi {
                cvtpd2dq_mxcsr(src, ctx.cpu.mxcsr)
            } else {
                cvttpd2dq(src)
            };
            mset(ctx, i, 0, m64(v as u64));
        }
        #[cfg(feature = "x64")]
        Cvtpi2ps => {
            let src = match i.op1_kind() {
                OpKind::Register => m64_to_u64(mget(ctx, i, 1)),
                _ => get_mem64(ctx, i),
            };
            let d = xmm_reg(ctx, i.op0_register());
            xmm_set_reg(ctx, i.op0_register(), cvtpi2ps(d, src));
        }
        _ => {
            macro_rules! known {
                ($f:ident) => {
                    Some(())
                };
            }
            let known = (|| vector_binops!(m, known))()
                .or_else(|| (|| vector_shifts!(m, known))())
                .or_else(|| (|| vector_unpackl!(m, known))());
            if known.is_none() {
                return false;
            }
            let r = (|| {
                let x = mget(ctx, i, 0);
                macro_rules! bin {
                    ($f:ident) => {
                        Some($f(x, mget(ctx, i, 1)))
                    };
                }
                macro_rules! sh {
                    ($f:ident) => {
                        Some($f(x, mcount(ctx, i, 1)))
                    };
                }
                macro_rules! lo {
                    ($f:ident) => {
                        Some($f(x, mget_low(ctx, i, 1)))
                    };
                }
                if let Some(v) = (|| vector_binops!(m, bin))() {
                    return Some(v);
                }
                if let Some(v) = (|| vector_shifts!(m, sh))() {
                    return Some(v);
                }
                (|| vector_unpackl!(m, lo))()
            })();
            let Some(v) = r else {
                return false;
            };
            mset(ctx, i, 0, v);
        }
    }
    // Intel SDM Vol. 1 §9.6: any MMX instruction referencing an MMX register transitions x87 to
    // MMX state (TOP = 0, all 8 tags valid; written MMX slot gets 0xffff exponent in images).
    let uses_mmx = (0..i.op_count())
        .any(|n| i.op_kind(n) == OpKind::Register && mm_index(i.op_register(n)).is_some());
    if uses_mmx {
        let written = (i.op0_kind() == OpKind::Register)
            .then(|| mm_index(i.op0_register()))
            .flatten();
        ctx.cpu.fpu.enter_mmx(written);
    }
    true
}

// ---- SSE (tc sse.rs), and the SSE2 integer forms: only with the x64 feature.

#[cfg(feature = "x64")]
fn xmm_reg(ctx: &Context, r: Register) -> u128 {
    ctx.cpu64.xmm[r as usize - Register::XMM0 as usize]
}

#[cfg(feature = "x64")]
fn xmm_set_reg(ctx: &mut Context, r: Register, v: u128) {
    ctx.cpu64.xmm[r as usize - Register::XMM0 as usize] = v;
}

/// Operand n as a u128: an XMM register, or memory of the instruction's size, zero-extended.
#[cfg(feature = "x64")]
fn xget(ctx: &Context, i: &Dec, n: u32) -> u128 {
    match i.op_kind(n) {
        OpKind::Register if i.op_register(n).is_xmm() => xmm_reg(ctx, i.op_register(n)),
        OpKind::Memory => {
            let a = ea(ctx, i);
            match i.memory_size().size() {
                16 => ctx.memory.read::<u128>(a),
                8 => ctx.memory.read::<u64>(a) as u128,
                4 => ctx.memory.read::<u32>(a) as u128,
                2 => ctx.memory.read::<u16>(a) as u128,
                _ => unimplemented(ctx, i, "SSE memory operand size"),
            }
        }
        _ => unimplemented(ctx, i, "SSE operand"),
    }
}

#[cfg(feature = "x64")]
fn xset(ctx: &mut Context, i: &Dec, n: u32, v: u128) {
    match i.op_kind(n) {
        OpKind::Register if i.op_register(n).is_xmm() => xmm_set_reg(ctx, i.op_register(n), v),
        OpKind::Memory => {
            let a = ea(ctx, i);
            ctx.memory.write::<u128>(a, v);
        }
        _ => unimplemented(ctx, i, "SSE operand"),
    }
}

/// Operand n as a scalar float: an XMM register's low lane, or memory.
#[cfg(feature = "x64")]
fn xscalar(ctx: &Context, i: &Dec, n: u32, double: bool) -> f64 {
    let is_reg = i.op_kind(n) == OpKind::Register && i.op_register(n).is_xmm();
    if double {
        f64::from_bits(if is_reg {
            xmm_reg(ctx, i.op_register(n)) as u64
        } else {
            ctx.memory.read::<u64>(ea(ctx, i))
        })
    } else {
        f32::from_bits(if is_reg {
            xmm_reg(ctx, i.op_register(n)) as u32
        } else {
            ctx.memory.read::<u32>(ea(ctx, i))
        }) as f64
    }
}

/// Store a scalar into operand 0's low lane (f32 rounding for single precision).
#[cfg(feature = "x64")]
fn xset_scalar(ctx: &mut Context, i: &Dec, double: bool, v: f64) {
    let r = i.op0_register();
    let x = xmm_reg(ctx, r);
    let x = if double {
        crate::set_lo64(x, v.to_bits())
    } else {
        crate::set_lo32(x, (v as f32).to_bits())
    };
    xmm_set_reg(ctx, r, x);
}

#[cfg(not(feature = "x64"))]
fn sse(ctx: &mut Context, i: &Dec) -> Option<Flow> {
    unimplemented(ctx, i, NO_SSE)
}

#[cfg(not(feature = "x64"))]
fn xmm_int(ctx: &mut Context, i: &Dec) -> bool {
    unimplemented(ctx, i, NO_SSE)
}

#[cfg(feature = "x64")]
fn sse(ctx: &mut Context, i: &Dec) -> Option<Flow> {
    use Mnemonic::*;
    let m = i.mnemonic();
    let is_xmm = |n: u32| i.op_kind(n) == OpKind::Register && i.op_register(n).is_xmm();
    let double = matches!(
        m,
        Movsd
            | Addsd
            | Subsd
            | Mulsd
            | Divsd
            | Sqrtsd
            | Minsd
            | Maxsd
            | Cvtsi2sd
            | Cvttsd2si
            | Cvtsd2si
            | Cvtsd2ss
            | Ucomisd
            | Comisd
            | Cmpsd
    );
    // Single-precision scalar arithmetic is computed in f32, as the translation's f32 locals.
    let f32op = |a: f64, b: f64, op: fn(f32, f32) -> f32| op(a as f32, b as f32) as f64;
    match m {
        Movss | Movsd => {
            if !is_xmm(0) {
                let v = xmm_reg(ctx, i.op1_register());
                let a = ea(ctx, i);
                if double {
                    ctx.memory.write::<u64>(a, v as u64);
                } else {
                    ctx.memory.write::<u32>(a, v as u32);
                }
            } else if is_xmm(1) {
                let (d, s) = (
                    xmm_reg(ctx, i.op0_register()),
                    xmm_reg(ctx, i.op1_register()),
                );
                let v = if double {
                    crate::set_lo64(d, s as u64)
                } else {
                    crate::set_lo32(d, s as u32)
                };
                xmm_set_reg(ctx, i.op0_register(), v);
            } else {
                let a = ea(ctx, i);
                let v = if double {
                    ctx.memory.read::<u64>(a) as u128
                } else {
                    ctx.memory.read::<u32>(a) as u128
                };
                xmm_set_reg(ctx, i.op0_register(), v);
            }
        }
        Movaps | Movups | Movapd | Movupd | Movdqa | Movdqu | Lddqu | Movntps | Movntpd
        | Movntdq => {
            let v = xget(ctx, i, 1);
            xset(ctx, i, 0, v);
        }
        Movd | Movq => {
            let bits = if m == Movd { 32 } else { 64 };
            let mask = if bits == 32 {
                0xffff_ffffu128
            } else {
                u64::MAX as u128
            };
            if is_xmm(0) {
                let v = if is_xmm(1) {
                    xmm_reg(ctx, i.op1_register()) & mask
                } else if i.op1_kind() == OpKind::Memory {
                    xget(ctx, i, 1) & mask
                } else {
                    get(ctx, i, 1) as u128
                };
                xmm_set_reg(ctx, i.op0_register(), v);
            } else {
                let v = xmm_reg(ctx, i.op1_register());
                if bits == 64 {
                    let a = ea(ctx, i);
                    ctx.memory.write::<u64>(a, v as u64);
                } else {
                    set(ctx, i, 0, v as u32);
                }
            }
        }
        // minss/maxss: the source as it is when unordered or both zero, a signalling NaN too
        // (Intel SDM vol. 2B MINSS: "the second operand (source operand), either a NaN or a
        // valid floating-point value, is written to the result"); through f64 it came back
        // quiet. As Rust mode's codegen/sse.rs and sse.rs minps lane by lane.
        Minss | Maxss => {
            let x = xmm_reg(ctx, i.op0_register());
            let b = if is_xmm(1) {
                xmm_reg(ctx, i.op1_register()) as u32
            } else {
                ctx.memory.read::<u32>(ea(ctx, i))
            };
            let (fa, fb) = (f32::from_bits(x as u32), f32::from_bits(b));
            let first = if m == Minss { fa < fb } else { fa > fb };
            let v = if first { x as u32 } else { b };
            xmm_set_reg(ctx, i.op0_register(), crate::set_lo32(x, v));
        }
        Addss | Addsd | Subss | Subsd | Mulss | Mulsd | Divss | Divsd | Minsd | Maxsd | Sqrtss
        | Sqrtsd => {
            let (a, b) = (xscalar(ctx, i, 0, double), xscalar(ctx, i, 1, double));
            let v = if double {
                match m {
                    Addsd => a + b,
                    Subsd => a - b,
                    Mulsd => a * b,
                    Divsd => a / b,
                    Minsd => {
                        if a < b {
                            a
                        } else {
                            b
                        }
                    }
                    Maxsd => {
                        if a > b {
                            a
                        } else {
                            b
                        }
                    }
                    _ => b.sqrt(),
                }
            } else {
                match m {
                    Addss => f32op(a, b, |x, y| x + y),
                    Subss => f32op(a, b, |x, y| x - y),
                    Mulss => f32op(a, b, |x, y| x * y),
                    Divss => f32op(a, b, |x, y| x / y),
                    _ => (b as f32).sqrt() as f64,
                }
            };
            // A NaN from add/sub/mul/div/sqrt is x86's, not the host's or the build's (issue
            // 2278). sqrt's one operand is the source (b): quiet(b), else the default NaN.
            let a = if matches!(m, Sqrtss | Sqrtsd) { b } else { a };
            let v = if v.is_nan() && !matches!(m, Minsd | Maxsd) {
                if double {
                    f64::from_bits(x86_nan64(a.to_bits(), b.to_bits()))
                } else {
                    f32::from_bits(x86_nan32((a as f32).to_bits(), (b as f32).to_bits())) as f64
                }
            } else {
                v
            };
            xset_scalar(ctx, i, double, v);
        }
        // The approximations, bit for bit as Intel's (runtime sse.rs).
        Rcpss | Rsqrtss => {
            let src = if is_xmm(1) {
                xmm_reg(ctx, i.op1_register()) as u32
            } else {
                ctx.memory.read::<u32>(ea(ctx, i))
            };
            let v = if m == Rcpss { rcpss(src) } else { rsqrtss(src) };
            let x = xmm_reg(ctx, i.op0_register());
            xmm_set_reg(ctx, i.op0_register(), crate::set_lo32(x, v));
        }
        Xorps | Xorpd | Pxor | Andps | Andpd | Pand | Orps | Orpd | Por | Andnps | Andnpd
        | Pandn => {
            let (a, b) = (xget(ctx, i, 0), xget(ctx, i, 1));
            let v = match m {
                Xorps | Xorpd | Pxor => a ^ b,
                Andps | Andpd | Pand => a & b,
                Orps | Orpd | Por => a | b,
                _ => !a & b,
            };
            xmm_set_reg(ctx, i.op0_register(), v);
        }
        Cvtsi2ss | Cvtsi2sd => {
            let v = get(ctx, i, 1) as i32;
            let v = if double { v as f64 } else { v as f32 as f64 };
            xset_scalar(ctx, i, double, v);
        }
        Cvttss2si | Cvttsd2si | Cvtss2si | Cvtsd2si => {
            let v = xscalar(ctx, i, 1, double);
            let res = if matches!(m, Cvtss2si | Cvtsd2si) {
                cvt_i32_mxcsr(v, ctx.cpu.mxcsr)
            } else {
                cvt_i32(v, false)
            };
            set(ctx, i, 0, res);
        }
        Cvtss2sd => {
            let v = xscalar(ctx, i, 1, false);
            xset_scalar(ctx, i, true, v);
        }
        Cvtsd2ss => {
            let v = xscalar(ctx, i, 1, true);
            xset_scalar(ctx, i, false, v as f32 as f64);
        }
        Ucomiss | Ucomisd | Comiss | Comisd => {
            let (a, b) = (xscalar(ctx, i, 0, double), xscalar(ctx, i, 1, double));
            ucomi(a, b, &mut ctx.cpu.flags);
        }
        Cmpss | Cmpsd => {
            let (a, b) = (xscalar(ctx, i, 0, double), xscalar(ctx, i, 1, double));
            let t = cmp_pred(a, b, i.immediate8());
            let x = xmm_reg(ctx, i.op0_register());
            let v = if double {
                crate::set_lo64(x, if t { u64::MAX } else { 0 })
            } else {
                crate::set_lo32(x, if t { u32::MAX } else { 0 })
            };
            xmm_set_reg(ctx, i.op0_register(), v);
        }
        Addps | Addpd | Subps | Subpd | Mulps | Mulpd | Divps | Divpd | Minps | Minpd | Maxps
        | Maxpd | Haddps | Haddpd | Hsubps | Hsubpd | Addsubps | Addsubpd => {
            let (a, b) = (xget(ctx, i, 0), xget(ctx, i, 1));
            let f: fn(u128, u128) -> u128 = match m {
                Addps => addps,
                Addpd => addpd,
                Subps => subps,
                Subpd => subpd,
                Mulps => mulps,
                Mulpd => mulpd,
                Divps => divps,
                Divpd => divpd,
                Minps => minps,
                Minpd => minpd,
                Maxps => maxps,
                Maxpd => maxpd,
                Haddps => haddps,
                Haddpd => haddpd,
                Hsubps => hsubps,
                Hsubpd => hsubpd,
                Addsubps => addsubps,
                _ => addsubpd,
            };
            // NaN lanes from add/sub/mul/div are x86's (issue 2278), the horizontal and
            // addsub ones too (issue 2528).
            let r = match m {
                Addps | Subps | Mulps | Divps | Addsubps => x86_nan_ps(a, b, f(a, b)),
                Addpd | Subpd | Mulpd | Divpd | Addsubpd => x86_nan_pd(a, b, f(a, b)),
                Haddps | Hsubps => x86_nan_hps(a, b, f(a, b)),
                Haddpd | Hsubpd => x86_nan_hpd(a, b, f(a, b)),
                _ => f(a, b),
            };
            xmm_set_reg(ctx, i.op0_register(), r);
        }
        Sqrtps | Sqrtpd | Rcpps | Rsqrtps | Cvtps2pd | Cvtpd2ps | Cvtdq2ps | Cvttps2dq
        | Cvtps2dq | Cvtdq2pd | Cvttpd2dq | Cvtpd2dq | Movsldup | Movshdup => {
            let v = xget(ctx, i, 1);
            let r = match m {
                Sqrtps => sqrtps(v),
                Sqrtpd => sqrtpd(v),
                Rcpps => rcpps(v),
                Rsqrtps => rsqrtps(v),
                Cvtps2pd => cvtps2pd(v),
                Cvtpd2ps => cvtpd2ps(v),
                Cvtdq2ps => cvtdq2ps(v),
                Cvttps2dq => cvttps2dq(v),
                Cvtps2dq => cvtps2dq_mxcsr(v, ctx.cpu.mxcsr),
                Cvtdq2pd => cvtdq2pd(v),
                Cvttpd2dq => cvttpd2dq(v),
                Cvtpd2dq => cvtpd2dq_mxcsr(v, ctx.cpu.mxcsr),
                Movsldup => movsldup(v),
                _ => movshdup(v),
            };
            xmm_set_reg(ctx, i.op0_register(), r);
        }
        Shufps | Shufpd | Cmpps | Cmppd => {
            let (a, b) = (xget(ctx, i, 0), xget(ctx, i, 1));
            let f: fn(u128, u128, u8) -> u128 = match m {
                Shufps => shufps,
                Shufpd => shufpd,
                Cmpps => cmpps,
                _ => cmppd,
            };
            xmm_set_reg(ctx, i.op0_register(), f(a, b, i.immediate8()));
        }
        Unpcklps | Unpckhps | Unpcklpd | Unpckhpd => {
            let (a, b) = (xget(ctx, i, 0), xget(ctx, i, 1));
            let v = match m {
                Unpcklps => punpckldq(a, b),
                Unpckhps => punpckhdq(a, b),
                Unpcklpd => punpcklqdq(a, b),
                _ => punpckhqdq(a, b),
            };
            xmm_set_reg(ctx, i.op0_register(), v);
        }
        Movmskps | Movmskpd => {
            let v = xget(ctx, i, 1);
            let r = if m == Movmskps {
                movmskps(v)
            } else {
                movmskpd(v)
            };
            set(ctx, i, 0, r);
        }
        Movhps | Movhpd | Movlps | Movlpd | Movhlps | Movlhps | Movddup => {
            const LO: u128 = 0xffff_ffff_ffff_ffff;
            let high = matches!(m, Movhps | Movhpd);
            if !is_xmm(0) {
                let x = xmm_reg(ctx, i.op1_register());
                let v = if high { (x >> 64) as u64 } else { x as u64 };
                let a = ea(ctx, i);
                ctx.memory.write::<u64>(a, v);
                return Some(Flow::Next);
            }
            let d = xmm_reg(ctx, i.op0_register());
            let s = xget(ctx, i, 1);
            let v = match m {
                Movhps | Movhpd => d & LO | (s as u64 as u128) << 64,
                Movlps | Movlpd => d & !LO | s as u64 as u128,
                Movhlps => d & !LO | s >> 64,
                Movlhps => d & LO | s << 64,
                _ => {
                    let v = s as u64 as u128;
                    v | v << 64
                }
            };
            xmm_set_reg(ctx, i.op0_register(), v);
        }
        Stmxcsr => {
            let a = ea(ctx, i);
            ctx.memory.write::<u32>(a, ctx.cpu.mxcsr);
        }
        Ldmxcsr => {
            let v = get(ctx, i, 0);
            if v & !crate::fpu::MXCSR_MASK != 0
                && let Some(to) = gp_fault(ctx, i, 0, &format!("unsupported MXCSR bits {v:#x}"))
            {
                return Some(Flow::Fault(to));
            }
            ctx.cpu.mxcsr = v & crate::fpu::MXCSR_MASK;
            ldmxcsr(v);
        }
        _ => return None,
    }
    Some(Flow::Next)
}

/// The SSE2 integer forms of the MMX instructions, on XMM registers (tc mmx.rs, wide).
#[cfg(feature = "x64")]
fn xmm_int(ctx: &mut Context, i: &Dec) -> bool {
    use Mnemonic::*;
    let m = i.mnemonic();
    // A shift count: an immediate, or an XMM register or memory's low 64 bits.
    let count = |ctx: &Context| match i.op_kind(1) {
        OpKind::Immediate8 => i.immediate8() as u64,
        _ => xget(ctx, i, 1) as u64,
    };
    let v = match m {
        Pshufd | Pshuflw | Pshufhw => {
            let s = xget(ctx, i, 1);
            let imm = i.immediate8();
            match m {
                Pshufd => pshufd(s, imm),
                Pshuflw => pshuflw(s, imm),
                _ => pshufhw(s, imm),
            }
        }
        Psrldq => psrldq(xget(ctx, i, 0), i.immediate8()),
        Pslldq => pslldq(xget(ctx, i, 0), i.immediate8()),
        Pinsrw => pinsrw(xget(ctx, i, 0), get(ctx, i, 1), i.immediate8()),
        Pextrw => {
            let v = pextrw(xget(ctx, i, 1), i.immediate8());
            set(ctx, i, 0, v);
            return true;
        }
        Pmovmskb => {
            let v = pmovmskb(xget(ctx, i, 1));
            set(ctx, i, 0, v);
            return true;
        }
        Punpcklqdq => punpcklqdq(xget(ctx, i, 0), xget(ctx, i, 1)),
        Punpckhqdq => punpckhqdq(xget(ctx, i, 0), xget(ctx, i, 1)),
        _ => {
            let x = xget(ctx, i, 0);
            macro_rules! bin {
                ($f:ident) => {
                    Some($f(x, xget(ctx, i, 1)))
                };
            }
            macro_rules! sh {
                ($f:ident) => {
                    Some($f(x, count(ctx)))
                };
            }
            let r = (|| vector_binops!(m, bin))()
                .or_else(|| (|| vector_shifts!(m, sh))())
                .or_else(|| (|| vector_unpackl!(m, bin))());
            match r {
                Some(v) => v,
                None => return false,
            }
        }
    };
    xset(ctx, i, 0, v);
    true
}
