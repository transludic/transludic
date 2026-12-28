//! SSE, MMX and x87 in 64-bit code: interp_isa_vec.rs's bodies, the 32-bit interpreter's, over
//! interp_isa64.rs's operands. They address memory with 32 bits and stop at nothing, so what
//! can fault is checked here first, at 64 bits and over the whole operand: a body that runs
//! has every byte it touches.
//!
//! As translated code, and unlike the processor: MXCSR's rounding reaches the conversions to
//! integers only, FTZ and DAZ nothing, its sticky flags stay clear, and x87 registers are f64s.

use iced_x86::MemorySize;

use super::*;
use crate::fpu::{FPU, MXCSR_MASK_LONG as MXCSR_MASK, ldmxcsr, ldmxcsr_at};
use crate::sse::*;

/// What the shared bodies answer; `Fault` as `gp_fault` made it.
enum Flow {
    Next,
    Fault(Box<Trap>),
}

/// Run `d`, which `class` made `Sse`, `Mmx` or `X87`.
pub fn vector(ctx: &mut Context, d: &Dec) -> Res<()> {
    if d.has_mem {
        reach(ctx, d)?;
    }
    if d.wide && wide(ctx, d)? {
        return Ok(());
    }
    let flow = match d.class {
        // An 80287's; nothing since.
        Class::X87 if d.mnemonic == Mnemonic::Fnsetpm => Some(Flow::Next),
        Class::X87 => fpu(ctx, d),
        Class::Mmx => mmx(ctx, d).then_some(Flow::Next),
        _ => match sse(ctx, d) {
            None => mmx(ctx, d).then_some(Flow::Next),
            flow => flow,
        },
    };
    match flow {
        Some(Flow::Next) => Ok(()),
        Some(Flow::Fault(t)) => Err(t),
        None => unimplemented(ctx, d, "this instruction"),
    }
}

/// The memory operand: aligned if it must be, and all of it the guest's.
#[inline(always)]
fn reach(ctx: &Context, d: &Dec) -> Res<()> {
    let a = super::ea(ctx, d);
    if d.align16 && a & 15 != 0 {
        return Err(Trap::unaligned(a));
    }
    // (fxsave's 512 bytes are more than `sizes` holds.)
    let n = d.memory_size().size() as u64;
    match check(ctx, a, n, Access::Read) {
        Ok(_) => Ok(()),
        Err(_) => Err(Trap::access(a, access(d))),
    }
}

/// How `d` uses its memory operand.
#[cold]
fn access(d: &Dec) -> Access {
    use iced_x86::{InstructionInfoFactory, OpAccess};
    let mut f = InstructionInfoFactory::new();
    let used = f.info(d).used_memory();
    match used.iter().all(|m| m.access() == OpAccess::Read) {
        true => Access::Read,
        false => Access::Write,
    }
}

/// maskmovq's and maskmovdqu's address: rdi, or edi with a 67 prefix, in the prefix's segment.
fn maskmov_at(ctx: &Context, d: &Dec) -> u64 {
    let r = &ctx.cpu64.regs;
    let rdi = if d.a32 { r.rdi as u32 as u64 } else { r.rdi };
    rdi.wrapping_add(seg_base(ctx, d))
}

/// Of maskmov's bytes, those the mask picks must be the guest's; the others aren't touched.
fn picked(ctx: &Context, d: &Dec) -> Res<()> {
    let r = d.op_register(2);
    let mask = match mm_index(r) {
        Some(k) => m64_to_u64(mm_get(ctx, k)) as u128,
        None => xmm_reg(ctx, r),
    };
    let at = maskmov_at(ctx, d);
    for k in 0..16 {
        if mask >> (8 * k + 7) & 1 != 0 {
            check(ctx, at.wrapping_add(k), 1, Access::Write)?;
        }
    }
    Ok(())
}

/// Whether `wide` is to see an instruction first.
pub fn is_wide_form(m: Mnemonic, ops: &[Opnd], sizes: &[u8]) -> bool {
    use Mnemonic::*;
    let wide = |n: usize| sizes[n] == 8;
    matches!(m, Maskmovq | Maskmovdqu | Ldmxcsr | Fxrstor | Fxrstor64)
        || matches!(m, Cvtsi2ss | Cvtsi2sd) && wide(1)
        || (0..ops.len()).any(|n| wide(n) && matches!(ops[n], Opnd::Gpr { .. }))
}

/// The forms with a 64-bit general register, or a 64-bit integer to convert; maskmov's check;
/// and the report of what the arithmetic won't follow in an mxcsr that is loaded. False if the
/// shared bodies are to run `d`.
fn wide(ctx: &mut Context, d: &Dec) -> Res<bool> {
    use Mnemonic::*;
    let m = d.mnemonic;
    let double = matches!(m, Cvtsi2sd | Cvttsd2si | Cvtsd2si);
    match m {
        Movq => match (d.ops[0], d.ops[1]) {
            (_, Opnd::Gpr { n, .. }) => {
                let v = gpr(&ctx.cpu64.regs, n);
                match mm_index(d.op0_register()) {
                    Some(k) => {
                        mm_set(ctx, k, m64(v));
                        ctx.cpu.fpu.enter_mmx(Some(k));
                    }
                    None => xmm_set_reg(ctx, d.op0_register(), v as u128),
                }
            }
            (Opnd::Gpr { n, .. }, _) => {
                let v = match mm_index(d.op1_register()) {
                    Some(k) => {
                        ctx.cpu.fpu.enter_mmx(None);
                        m64_to_u64(mm_get(ctx, k))
                    }
                    None => xmm_reg(ctx, d.op1_register()) as u64,
                };
                set_gpr(&mut ctx.cpu64.regs, n, 8, v);
            }
            _ => return Ok(false),
        },
        Cvtsi2ss | Cvtsi2sd if d.size(1) == 8 => {
            let v = super::get(ctx, d, 1)? as i64;
            // (Rounded once: a single's way through `f64` afterwards is exact.)
            let v = if double { v as f64 } else { v as f32 as f64 };
            xset_scalar(ctx, d, double, v);
        }
        Cvttss2si | Cvttsd2si | Cvtss2si | Cvtsd2si if d.size(0) == 8 => {
            let v = xscalar(ctx, d, 1, double);
            let v = match m {
                Cvtss2si | Cvtsd2si => round_mxcsr(v, ctx.cpu.mxcsr),
                _ => v,
            };
            super::set(ctx, d, 0, cvt_i64(v, false))?;
        }
        Maskmovq | Maskmovdqu => {
            picked(ctx, d)?;
            return Ok(false);
        }
        Ldmxcsr | Fxrstor | Fxrstor64 => {
            let at = if m == Ldmxcsr { 0 } else { 24 };
            let v = ctx.memory.read::<u32>(ea(ctx, d).wrapping_add(at));
            // (With reserved bits it isn't loaded.)
            if v & !MXCSR_MASK == 0 {
                ldmxcsr_at(v, d.ip32());
            }
            return Ok(false);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// ---- What interp_isa_vec.rs asks of its module, under the 32-bit interpreter's names.

/// The memory operand's address, which `reach` has let through.
#[inline(always)]
fn ea(ctx: &Context, d: &Dec) -> u32 {
    super::ea(ctx, d) as u32
}

/// Operand `n`'s size in bytes.
fn size_of(d: &Dec, n: u32) -> u32 {
    d.size(n as usize) as u32
}

/// Operand `n`, an integer of up to 4 bytes. One of 8 the bodies would cut: it stops the run,
/// but for pinsrw's register, of which they take the low 2.
fn get(ctx: &Context, d: &Dec, n: u32) -> u32 {
    let n = n as usize;
    if d.size(n) == 8 && d.mnemonic != Mnemonic::Pinsrw {
        unimplemented(ctx, d, "its 64-bit operand");
    }
    match super::get(ctx, d, n) {
        Ok(v) => v as u32,
        Err(_) => unimplemented(ctx, d, "its operand"),
    }
}

/// `get`'s counterpart. The results of these, zero-extended, are all there is to 8 bytes.
fn set(ctx: &mut Context, d: &Dec, n: u32, v: u32) {
    use Mnemonic::*;
    let n = n as usize;
    if d.size(n) == 8 && !matches!(d.mnemonic, Movmskps | Movmskpd | Pmovmskb | Pextrw) {
        unimplemented(ctx, d, "its 64-bit destination");
    }
    if super::set(ctx, d, n, v as u64).is_err() {
        unimplemented(ctx, d, "its destination");
    }
}

fn get_mem64(ctx: &Context, d: &Dec) -> u64 {
    ctx.memory.read::<u64>(ea(ctx, d))
}

/// fild's and the integer x87 forms' operand.
fn get_int(ctx: &Context, d: &Dec, n: u32) -> i64 {
    match d.size(n as usize) {
        8 => get_mem64(ctx, d) as i64,
        size => signed(get(ctx, d, n) as u64, size),
    }
}

/// Store the bytes of `v` that `mask` picks: `picked` has let them through.
fn do_maskmov(ctx: &mut Context, d: &Dec, v: u128, mask: u128, n: u32) {
    let at = maskmov_at(ctx, d) as u32;
    ctx.maskmov(at, v, mask, n);
}

/// `#GP(0)` as Windows tells of it: a read of the last address.
fn gp_fault(_: &Context, _: &Dec, _: u32, _: &str) -> Option<Box<Trap>> {
    Some(Box::new(Trap {
        code: status::ACCESS_VIOLATION,
        access: Some((u64::MAX, Access::Read)),
        why: "reserved mxcsr bits, told as a read of",
    }))
}

include!("interp_isa_vec.rs");
