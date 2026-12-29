//! The 64-bit interpreter's instructions (interp64.rs runs them): one decoded x86-64
//! instruction against `ctx.cpu64` and guest memory. The counterpart of interp_isa.rs, whose
//! integer half is u32 throughout and mostly segments, 16-bit code and BCD; nothing of either is
//! in the other (deusex-web plans/INTERP64.md).
//!
//! What a fault leaves: every address is checked in 64 bits before anything of the instruction
//! is written, so `Trap` finds the registers and memory as they were before it (a string
//! instruction: before the element that faulted).
//!
//! The processor it shows is `cpuid64`'s: SSE2 and nothing newer.

use iced_x86::{Code, CpuidFeature, Instruction, Mnemonic, OpKind, Register};

use super::isa::cond;
use crate::memory::{AtomicWord, ZERO_BASE_MIN};
use crate::ops::*;
use crate::registers::Regs64;
use crate::{Context, Flags, Memory};

#[path = "interp_vec64.rs"]
mod vec64;

/// What an instruction does to control flow. Targets are 64-bit: the loop checks them.
pub enum Flow {
    Next,
    Jump(u64),
    /// The return address is pushed.
    Call(u64),
    /// The return address is popped, and `ret n`'s n added to rsp.
    Ret(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Execute,
}

/// Windows' codes for what an instruction can raise.
pub mod status {
    pub const BREAKPOINT: u32 = 0x8000_0003;
    pub const SINGLE_STEP: u32 = 0x8000_0004;
    pub const ACCESS_VIOLATION: u32 = 0xc000_0005;
    pub const ILLEGAL_INSTRUCTION: u32 = 0xc000_001d;
    pub const DIVIDE_BY_ZERO: u32 = 0xc000_0094;
    pub const INTEGER_OVERFLOW: u32 = 0xc000_0095;
    pub const PRIVILEGED_INSTRUCTION: u32 = 0xc000_0096;
    pub const ASSERTION_FAILURE: u32 = 0xc000_0420;
}

/// An exception an instruction raises, with ctx as before the instruction.
#[derive(Debug)]
pub struct Trap {
    pub code: u32,
    /// An access violation's address and access.
    pub access: Option<(u64, Access)>,
    /// Said where the run ends.
    pub why: &'static str,
}

impl Trap {
    #[cold]
    pub fn new(code: u32, why: &'static str) -> Box<Trap> {
        Box::new(Trap {
            code,
            access: None,
            why,
        })
    }

    #[cold]
    pub fn access(at: u64, access: Access) -> Box<Trap> {
        Box::new(Trap {
            code: status::ACCESS_VIOLATION,
            access: Some((at, access)),
            why: match access {
                Access::Read => "read of",
                Access::Write => "write to",
                Access::Execute => "no code at",
            },
        })
    }

    /// `#GP(0)`: a 16-byte operand at `at`. (Windows tells a handler of a read of -1.)
    #[cold]
    fn unaligned(at: u64) -> Box<Trap> {
        Box::new(Trap {
            code: status::ACCESS_VIOLATION,
            access: Some((at, Access::Read)),
            why: "an unaligned 16-byte operand at",
        })
    }

    fn text(&self) -> String {
        match self.access {
            Some((at, _)) => format!("access violation: {} {at:#x}", self.why),
            None => format!("exception {:#x}: {}", self.code, self.why),
        }
    }
}

type Res<T> = Result<T, Box<Trap>>;

/// End the run at `i`, naming it: an instruction or form that isn't implemented.
#[cold]
#[inline(never)]
pub fn unimplemented(ctx: &Context, i: &Instruction, why: &str) -> ! {
    end(
        ctx,
        i,
        "interp64-unimplemented",
        &format!("not implemented: {why}"),
    )
}

/// End the run at `i`, with the registers, its bytes and `what`.
#[cold]
#[inline(never)]
pub fn end(ctx: &Context, i: &Instruction, kind: &'static str, what: &str) -> ! {
    let r = &ctx.cpu64.regs;
    let regs: Vec<String> = ["rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi"]
        .iter()
        .map(|n| n.to_string())
        .chain((8..16).map(|n| format!("r{n}")))
        .enumerate()
        .map(|(n, name)| format!("{name}={:#x}", gpr(r, n as u8)))
        .collect();
    let at = i.ip() as usize;
    let bytes = ctx.memory.bytes.get(at..at + i.len()).unwrap_or(&[]);
    eprintln!("interp64: {}", regs.join(" "));
    crate::note_failure(kind, i.ip32());
    panic!(
        "interp64: {:?} at {:#x} ({bytes:02x?}): {what}",
        i.mnemonic(),
        i.ip()
    );
}

/// Deliver `t`, raised by `i`: the address of the handler the platform runs, or the end of the
/// run. An access violation isn't offered to `trap64`, which has no way to pass its address and
/// access: a handler would be told of one without them.
#[cold]
#[inline(never)]
pub fn raise(ctx: &mut Context, i: &Instruction, t: &Trap) -> u32 {
    // Where Windows says it was: a breakpoint is told of by the byte before the next instruction,
    // `int 4` and `int 2d` as they are past, the latter with the byte the kernel skips after it.
    let next = i.next_ip32();
    let at = match (t.code, i.mnemonic()) {
        (_, Mnemonic::Int) if i.immediate8() == 0x2d => next.wrapping_add(1),
        (status::INTEGER_OVERFLOW, Mnemonic::Int) => next,
        (status::BREAKPOINT, _) => next - 1,
        _ => i.ip32(),
    };
    if t.access.is_none()
        && let Some(to) = ctx.trap64(t.code, at)
    {
        return to;
    }
    end(ctx, i, "interp64-exception", &t.text())
}

/// Control went to `to`, which isn't code, from the instruction at `from`: the run ends there.
/// (`from` is `to` where a function of ours called it, and below 64 KiB can't be read.)
#[cold]
#[inline(never)]
pub fn no_code(ctx: &Context, to: u64, from: u32) -> ! {
    end_at(ctx, from, Trap::access(to, Access::Execute))
}

/// The instruction at `from` went to a function of ours with rsp where there is no stack.
#[cold]
#[inline(never)]
pub fn no_stack(ctx: &Context, from: u32) -> ! {
    end_at(ctx, from, Trap::access(ctx.cpu64.regs.rsp, Access::Read))
}

fn end_at(ctx: &Context, from: u32, t: Box<Trap>) -> ! {
    let i = if from as usize >= crate::ZERO_BASE_MIN {
        super::decode_as::<64>(ctx, from).0
    } else {
        let mut i = Instruction::default();
        i.set_ip(from as u64);
        i
    };
    end(ctx, &i, "interp64-exception", &t.text())
}

// ---- Registers.

/// General register `n`, in encoding order; `NONE` (an absent base or index) reads as 0.
#[inline(always)]
fn gpr(r: &Regs64, n: u8) -> u64 {
    match n {
        0 => r.rax,
        1 => r.rcx,
        2 => r.rdx,
        3 => r.rbx,
        4 => r.rsp,
        5 => r.rbp,
        6 => r.rsi,
        7 => r.rdi,
        8 => r.r8,
        9 => r.r9,
        10 => r.r10,
        11 => r.r11,
        12 => r.r12,
        13 => r.r13,
        14 => r.r14,
        15 => r.r15,
        _ => 0,
    }
}

#[inline(always)]
fn gpr_mut(r: &mut Regs64, n: u8) -> &mut u64 {
    match n & 15 {
        0 => &mut r.rax,
        1 => &mut r.rcx,
        2 => &mut r.rdx,
        3 => &mut r.rbx,
        4 => &mut r.rsp,
        5 => &mut r.rbp,
        6 => &mut r.rsi,
        7 => &mut r.rdi,
        8 => &mut r.r8,
        9 => &mut r.r9,
        10 => &mut r.r10,
        11 => &mut r.r11,
        12 => &mut r.r12,
        13 => &mut r.r13,
        14 => &mut r.r14,
        _ => &mut r.r15,
    }
}

const NONE: u8 = 16;
const RAX: u8 = 0;
const RCX: u8 = 1;
const RDX: u8 = 2;
const RSI: u8 = 6;
const RDI: u8 = 7;

/// The low `size` bytes of `v`.
#[inline(always)]
fn low(v: u64, size: u8) -> u64 {
    match size {
        1 => v as u8 as u64,
        2 => v as u16 as u64,
        4 => v as u32 as u64,
        _ => v,
    }
}

/// `v`'s low `size` bytes, sign-extended.
#[inline(always)]
fn signed(v: u64, size: u8) -> i64 {
    match size {
        1 => v as i8 as i64,
        2 => v as i16 as i64,
        4 => v as i32 as i64,
        _ => v as i64,
    }
}

/// Write the low `size` bytes of register `n`: 4 clear its upper half, 1 and 2 keep the rest.
#[inline(always)]
fn set_gpr(r: &mut Regs64, n: u8, size: u8, v: u64) {
    let reg = gpr_mut(r, n);
    *reg = match size {
        1 => *reg & !0xff | v & 0xff,
        2 => *reg & !0xffff | v & 0xffff,
        4 => v as u32 as u64,
        _ => v,
    };
}

/// `mul`'s and `div`'s pair of a `size`-byte operand: ax, dx:ax, edx:eax or rdx:rax.
fn pair(r: &Regs64, size: u8) -> u128 {
    let (a, d) = (low(r.rax, size) as u128, low(r.rdx, size) as u128);
    match size {
        1 => r.rax as u16 as u128,
        _ => d << (8 * size) | a,
    }
}

fn set_pair(r: &mut Regs64, size: u8, v: u128) {
    if size == 1 {
        return set_gpr(r, RAX, 2, v as u64);
    }
    set_gpr(r, RAX, size, v as u64);
    set_gpr(r, RDX, size, (v >> (8 * size)) as u64);
}

// ---- Decoded instructions.

/// An operand, decided once per instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opnd {
    /// A general register's low bytes, or its second byte (ah, ch, dh, bh).
    Gpr {
        n: u8,
        high: bool,
    },
    /// An immediate, extended to 64 bits as the form extends it.
    Imm(u64),
    Mem,
    /// What no integer form has: segment, control and vector registers.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seg {
    Flat,
    Fs,
    Gs,
}

/// The memory operand's address: disp + base + index * scale, cut to 32 bits by a 67 prefix,
/// plus the segment's base. A RIP-relative one is `disp` alone, which iced has added up.
#[derive(Clone, Copy, Debug)]
struct Addr {
    disp: u64,
    base: u8,
    index: u8,
    scale: u8,
    seg: Seg,
}

/// How an instruction is run, decided once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Plain,
    /// An atomic read and write of memory: a lock prefix, or xchg with memory.
    Locked,
    /// xmm registers, or mxcsr.
    Sse,
    /// mm registers, without xmm ones.
    Mmx,
    X87,
    /// An invalid opcode, and why.
    Ud(&'static str),
    /// Of an extension that cpuid64 doesn't report: the run ends with its name, rather than
    /// with an exception a program could swallow.
    Newer,
}

const OPS: usize = 3;

/// A decoded instruction. Derefs to iced's.
pub struct Dec {
    instr: Instruction,
    mnemonic: Mnemonic,
    ops: [Opnd; OPS],
    sizes: [u8; OPS],
    addr: Addr,
    /// A 67 prefix: addresses, and the registers of strings, loop and jecxz, are 32-bit.
    a32: bool,
    class: Class,
    // Of the vector and x87 classes:
    has_mem: bool,
    align16: bool,
    /// vec64.rs's `wide` sees it before the shared bodies do.
    wide: bool,
}

impl std::ops::Deref for Dec {
    type Target = Instruction;
    #[inline(always)]
    fn deref(&self) -> &Instruction {
        &self.instr
    }
}

/// `r` as (number, size, whether it is ah, ch, dh or bh).
fn gpr_of(r: Register) -> Option<(u8, u8, bool)> {
    if !r.is_gpr() {
        return None;
    }
    let n = r.full_register() as u32 - Register::RAX as u32;
    let high = matches!(r, Register::AH | Register::CH | Register::DH | Register::BH);
    Some((n as u8, r.size() as u8, high))
}

impl Dec {
    pub fn new(i: Instruction) -> Dec {
        let mut ops = [Opnd::Other; OPS];
        let mut sizes = [0u8; OPS];
        for n in 0..i.op_count().min(OPS as u32) {
            let (op, size) = match i.op_kind(n) {
                OpKind::Register => match gpr_of(i.op_register(n)) {
                    Some((n, size, high)) => (Opnd::Gpr { n, high }, size),
                    None => (Opnd::Other, i.op_register(n).size().min(255) as u8),
                },
                OpKind::Memory => (Opnd::Mem, i.memory_size().size().min(255) as u8),
                OpKind::Immediate8
                | OpKind::Immediate16
                | OpKind::Immediate32
                | OpKind::Immediate64
                | OpKind::Immediate8to16
                | OpKind::Immediate8to32
                | OpKind::Immediate8to64
                | OpKind::Immediate32to64 => (Opnd::Imm(i.immediate(n)), 0),
                _ => (Opnd::Other, 0),
            };
            ops[n as usize] = op;
            sizes[n as usize] = size;
        }
        let reg = |r: Register| gpr_of(r).map_or(NONE, |(n, ..)| n);
        let narrow = |r: Register| r == Register::EIP || r.is_gpr32();
        let a32 = matches!(
            i.code(),
            Code::Jecxz_rel8_64
                | Code::Loop_rel8_64_ECX
                | Code::Loope_rel8_64_ECX
                | Code::Loopne_rel8_64_ECX
        ) || (0..i.op_count()).any(|n| match i.op_kind(n) {
            OpKind::MemorySegESI | OpKind::MemorySegEDI | OpKind::MemoryESEDI => true,
            OpKind::Memory => {
                narrow(i.memory_base())
                    || narrow(i.memory_index())
                    || i.memory_base() == Register::None
                        && i.memory_index() == Register::None
                        && i.memory_displ_size() == 4
            }
            _ => false,
        });
        let class = class(&i);
        Dec {
            has_mem: ops.contains(&Opnd::Mem),
            align16: super::isa::needs_align16(&i),
            wide: vec64::is_wide_form(i.mnemonic(), &ops, &sizes),
            mnemonic: i.mnemonic(),
            ops,
            sizes,
            addr: Addr {
                disp: i.memory_displacement64(),
                base: reg(i.memory_base()),
                // (xlat's index is al, which its arm adds.)
                index: match i.memory_index() {
                    Register::AL => NONE,
                    r => reg(r),
                },
                scale: i.memory_index_scale() as u8,
                seg: match i.memory_segment() {
                    Register::FS => Seg::Fs,
                    Register::GS => Seg::Gs,
                    _ => Seg::Flat,
                },
            },
            a32,
            class,
            instr: i,
        }
    }

    #[inline(always)]
    fn size(&self, n: usize) -> u8 {
        self.sizes[n]
    }

    fn is_mem(&self, n: usize) -> bool {
        self.ops[n] == Opnd::Mem
    }

    /// What a `ret` adds to rsp besides the return address.
    pub fn popped(&self) -> u64 {
        match self.ops[0] {
            Opnd::Imm(n) => n,
            _ => 0,
        }
    }
}

fn class(i: &Instruction) -> Class {
    use Mnemonic::*;
    if super::isa::invalid_lock(i) && i.mnemonic() != Cmpxchg16b {
        return Class::Ud("an invalid lock prefix");
    }
    match i.mnemonic() {
        INVALID => return Class::Ud("no instruction"),
        Ud0 | Ud1 | Ud2 => return Class::Ud("ud"),
        // Encodings that processors without these take as another instruction: bsf and bsr with
        // a prefix they ignore, and no-ops.
        Tzcnt | Lzcnt | Endbr32 | Endbr64 | Rdsspd | Rdsspq | Cldemote | Prefetchit0
        | Prefetchit1 => return Class::Plain,
        _ => {}
    }
    if !i.cpuid_features().iter().all(|&f| reported(f)) {
        return Class::Newer;
    }
    if i.has_lock_prefix() || i.mnemonic() == Xchg && (0..2).any(|n| i.op_kind(n) == OpKind::Memory)
    {
        return Class::Locked;
    }
    if super::steppable::has_xmm(i) || super::steppable::sse_without_xmm(i) {
        return Class::Sse;
    }
    let mm = |n| i.op_kind(n) == OpKind::Register && i.op_register(n).is_mm();
    if i.mnemonic() == Emms || (0..i.op_count()).any(mm) {
        return Class::Mmx;
    }
    if i.cpuid_features().iter().any(|&f| is_x87(f)) {
        return Class::X87;
    }
    Class::Plain
}

fn is_x87(f: CpuidFeature) -> bool {
    use CpuidFeature::*;
    matches!(f, FPU | FPU287 | FPU387 | FXSR)
}

/// The extensions `cpuid64` reports, those from before cpuid, and those that `integer` stops the
/// run for by name rather than raising an invalid opcode.
fn reported(f: CpuidFeature) -> bool {
    use CpuidFeature::*;
    matches!(
        f,
        INTEL8086
            | INTEL8086_ONLY
            | INTEL186
            | INTEL286
            | INTEL286_ONLY
            | INTEL386
            | INTEL386_ONLY
            | INTEL486
            | X64
            | CMOV
            | CPUID
            | CX8
            | FPU
            | FPU287
            | FPU387
            | FXSR
            | MMX
            | MULTIBYTENOP
            | PAUSE
            | PREFETCHW
            | PREFETCHWT1
            | SSE
            | SSE2
            | TSC
            | CMPXCHG16B
            | MSR
            | SEP
            | SYSCALL
    )
}

// ---- Memory and operands.

/// `n` bytes at `a` as an address of guest memory, or the access violation.
#[inline(always)]
fn check(ctx: &Context, a: u64, n: u64, access: Access) -> Res<u32> {
    let end = ctx.memory.bytes.len() as u64;
    if a >= ZERO_BASE_MIN as u64 && a < end && n <= end - a {
        Ok(a as u32)
    } else {
        Err(Trap::access(a, access))
    }
}

/// Whether the 8 bytes at `a` are the guest's: `load` wouldn't fault.
pub fn readable(ctx: &Context, a: u64) -> bool {
    a >= ZERO_BASE_MIN as u64 && a.saturating_add(8) <= ctx.memory.bytes.len() as u64
}

#[inline(always)]
fn load(ctx: &Context, a: u64, size: u8) -> Res<u64> {
    let a = check(ctx, a, size as u64, Access::Read)?;
    Ok(match size {
        1 => ctx.memory.read::<u8>(a) as u64,
        2 => ctx.memory.read::<u16>(a) as u64,
        4 => ctx.memory.read::<u32>(a) as u64,
        _ => ctx.memory.read::<u64>(a),
    })
}

#[inline(always)]
fn store(ctx: &mut Context, a: u64, size: u8, v: u64) -> Res<()> {
    let a = check(ctx, a, size as u64, Access::Write)?;
    match size {
        1 => ctx.memory.write::<u8>(a, v as u8),
        2 => ctx.memory.write::<u16>(a, v as u16),
        4 => ctx.memory.write::<u32>(a, v as u32),
        _ => ctx.memory.write::<u64>(a, v),
    }
    Ok(())
}

/// The memory operand's offset in its segment, `plus` bytes on, in the address size.
#[inline(always)]
fn offset(ctx: &Context, d: &Dec, plus: u64) -> u64 {
    let (r, a) = (&ctx.cpu64.regs, &d.addr);
    let at = a
        .disp
        .wrapping_add(gpr(r, a.base))
        .wrapping_add(gpr(r, a.index).wrapping_mul(a.scale as u64))
        .wrapping_add(plus);
    if d.a32 { at as u32 as u64 } else { at }
}

#[inline(always)]
fn seg_base(ctx: &Context, d: &Dec) -> u64 {
    match d.addr.seg {
        Seg::Flat => 0,
        Seg::Gs => ctx.cpu64.regs.gs_base,
        // Windows gives a 64-bit program nothing there.
        Seg::Fs => unimplemented(ctx, d, "an access through fs"),
    }
}

/// The memory operand's address.
#[inline(always)]
fn ea(ctx: &Context, d: &Dec) -> u64 {
    offset(ctx, d, 0).wrapping_add(seg_base(ctx, d))
}

/// Operand `n`, zero-extended (an immediate: as `Opnd::Imm`).
#[inline(always)]
fn get(ctx: &Context, d: &Dec, n: usize) -> Res<u64> {
    Ok(match d.ops[n] {
        Opnd::Gpr { n: r, high: false } => low(gpr(&ctx.cpu64.regs, r), d.size(n)),
        Opnd::Gpr { n: r, high: true } => low(gpr(&ctx.cpu64.regs, r) >> 8, 1),
        Opnd::Imm(v) => v,
        Opnd::Mem => {
            if !matches!(d.size(n), 1 | 2 | 4 | 8) {
                unimplemented(ctx, d, "its operand size");
            }
            return load(ctx, ea(ctx, d), d.size(n));
        }
        Opnd::Other => selector(ctx, d, n),
    })
}

#[inline(always)]
fn set(ctx: &mut Context, d: &Dec, n: usize, v: u64) -> Res<()> {
    match d.ops[n] {
        Opnd::Gpr { n: r, high: false } => set_gpr(&mut ctx.cpu64.regs, r, d.size(n), v),
        Opnd::Gpr { n: r, high: true } => {
            let reg = gpr_mut(&mut ctx.cpu64.regs, r);
            *reg = *reg & !0xff00 | (v & 0xff) << 8;
        }
        Opnd::Mem => {
            if !matches!(d.size(n), 1 | 2 | 4 | 8) {
                unimplemented(ctx, d, "its operand size");
            }
            let a = ea(ctx, d);
            return store(ctx, a, d.size(n), v);
        }
        // Loading the selector a segment register has changes nothing.
        Opnd::Other if v & 0xffff == selector(ctx, d, n) => {}
        _ => unimplemented(ctx, d, "its destination"),
    }
    Ok(())
}

/// The selectors 64-bit Windows gives a program (winnt.h's CONTEXT of a new thread).
#[cold]
fn selector(ctx: &Context, d: &Dec, n: usize) -> u64 {
    match d.op_register(n as u32) {
        Register::CS => 0x33,
        Register::DS | Register::ES | Register::SS | Register::GS => 0x2b,
        Register::FS => 0x53,
        _ => unimplemented(ctx, d, "its operand"),
    }
}

#[inline(always)]
fn push(ctx: &mut Context, size: u8, v: u64) -> Res<()> {
    let rsp = ctx.cpu64.regs.rsp.wrapping_sub(size as u64);
    store(ctx, rsp, size, v)?;
    ctx.cpu64.regs.rsp = rsp;
    Ok(())
}

#[inline(always)]
fn pop(ctx: &mut Context, size: u8) -> Res<u64> {
    let v = load(ctx, ctx.cpu64.regs.rsp, size)?;
    ctx.cpu64.regs.rsp = ctx.cpu64.regs.rsp.wrapping_add(size as u64);
    Ok(v)
}

// ---- Arithmetic.

/// `$e` with `$t` the unsigned type of `$size` bytes, as a u64.
macro_rules! by_size {
    ($size:expr, |$t:ident| $e:expr) => {
        match $size {
            1 => {
                type $t = u8;
                ($e) as u64
            }
            2 => {
                type $t = u16;
                ($e) as u64
            }
            4 => {
                type $t = u32;
                ($e) as u64
            }
            _ => {
                type $t = u64;
                ($e) as u64
            }
        }
    };
}

/// The two-operand instructions of one result and `size`. Shift and rotate counts are a byte.
#[inline(always)]
fn alu(m: Mnemonic, size: u8, x: u64, y: u64, f: &mut Flags) -> u64 {
    use Mnemonic::*;
    let n = y as u8;
    let carry = f.contains(Flags::CF) as u8;
    by_size!(size, |T| match m {
        Add => add(x as T, y as T, f),
        Adc => addc(x as T, y as T, carry as T, f),
        Sub | Cmp => sub(x as T, y as T, f),
        Sbb => sbb(x as T, y as T, f),
        And | Test => and(x as T, y as T, f),
        Or => or(x as T, y as T, f),
        Xor => xor(x as T, y as T, f),
        Shl | Sal => shl(x as T, n, f),
        Shr => shr(x as T, n, f),
        Sar => sar(x as T, n, f),
        Rol => rol(x as T, n, f),
        Ror => ror(x as T, n, f),
        Rcl if size == 8 => return rcl64(x, n, f),
        Rcr if size == 8 => return rcr64(x, n, f),
        Rcl => rcl(x as T, n, f),
        Rcr => rcr(x as T, n, f),
        _ => unreachable!(),
    })
}

#[inline(always)]
fn unary(m: Mnemonic, size: u8, x: u64, f: &mut Flags) -> u64 {
    by_size!(size, |T| match m {
        Mnemonic::Inc => inc(x as T, f),
        Mnemonic::Dec => dec(x as T, f),
        Mnemonic::Neg => neg(x as T, f),
        _ => !(x as T),
    })
}

/// `x` with the carry flag as its bit 64, rotated left within those 65 bits.
fn rcl64(x: u64, count: u8, f: &mut Flags) -> u64 {
    let n = count & 63;
    if n == 0 {
        return x;
    }
    const MASK: u128 = (1 << 65) - 1;
    let v = (f.contains(Flags::CF) as u128) << 64 | x as u128;
    let v = (v << n | v >> (65 - n)) & MASK;
    let carry = v >> 64 != 0;
    f.set(Flags::CF, carry);
    // (Defined for a count of 1 only, as rcr's.)
    f.set(Flags::OF, carry != ((v as u64) >> 63 != 0));
    v as u64
}

fn rcr64(x: u64, count: u8, f: &mut Flags) -> u64 {
    let n = count & 63;
    if n == 0 {
        return x;
    }
    const MASK: u128 = (1 << 65) - 1;
    let v = (f.contains(Flags::CF) as u128) << 64 | x as u128;
    let v = (v >> n | v << (65 - n)) & MASK;
    let r = v as u64;
    f.set(Flags::CF, v >> 64 != 0);
    f.set(Flags::OF, (r ^ r << 1) >> 63 != 0);
    r
}

/// shld (`left`) and shrd of 8 bytes.
fn double_shift64(x: u64, y: u64, count: u8, left: bool, f: &mut Flags) -> u64 {
    let n = count & 63;
    if n == 0 {
        return x;
    }
    let (r, out) = if left {
        (x << n | y >> (64 - n), x >> (64 - n))
    } else {
        (x >> n | y << (64 - n), x >> (n - 1))
    };
    f.set(Flags::CF, out & 1 != 0);
    if n == 1 {
        f.set(Flags::OF, (x ^ r) >> 63 != 0);
    }
    f.set(Flags::PF, (r as u8).count_ones() % 2 == 0);
    f.set(Flags::SF, r >> 63 != 0);
    f.set(Flags::ZF, r == 0);
    r
}

/// The bit a bt, bts, btr or btc with a register offset and a memory operand names: its word's
/// address (the offset is signed and reaches past the operand) and its number there.
fn bit_word(ctx: &Context, d: &Dec, offset_bits: u64) -> (u64, u32) {
    let size = d.size(0);
    let (n, bits) = (signed(offset_bits, size), 8 * size as i64);
    let plus = n.div_euclid(bits) * size as i64;
    let at = offset(ctx, d, plus as u64).wrapping_add(seg_base(ctx, d));
    (at, n.rem_euclid(bits) as u32)
}

fn with_bit(m: Mnemonic, v: u64, bit: u32) -> u64 {
    match m {
        Mnemonic::Bts => v | 1 << bit,
        Mnemonic::Btr => v & !(1 << bit),
        Mnemonic::Btc => v ^ 1 << bit,
        _ => v,
    }
}

fn divide(ctx: &mut Context, d: &Dec, is_signed: bool) -> Res<()> {
    let size = d.size(0);
    let y = get(ctx, d, 0)?;
    if y == 0 {
        return Err(Trap::new(status::DIVIDE_BY_ZERO, "a division by zero"));
    }
    let bits = 8 * size as u32;
    let n = pair(&ctx.cpu64.regs, size);
    // The quotient and remainder, if the quotient fits.
    let qr = if is_signed {
        let n = (n << (128 - 2 * bits)) as i128 >> (128 - 2 * bits);
        let y = signed(y, size) as i128;
        n.checked_div(y)
            .filter(|&q| q == signed(q as u64, size) as i128)
            .map(|q| (q as u64, (n - q * y) as u64))
    } else {
        Some((n / y as u128, n % y as u128))
            .filter(|&(q, _)| q >> bits == 0)
            .map(|(q, r)| (q as u64, r as u64))
    };
    let Some((q, r)) = qr else {
        return Err(Trap::new(
            status::INTEGER_OVERFLOW,
            "a quotient that doesn't fit",
        ));
    };
    let regs = &mut ctx.cpu64.regs;
    if size == 1 {
        set_gpr(regs, RAX, 2, r << 8 & 0xff00 | q & 0xff);
    } else {
        set_gpr(regs, RAX, size, q);
        set_gpr(regs, RDX, size, r);
    }
    Ok(())
}

// ---- Locked instructions.

/// Replace the `size` bytes at `a` with `f` of them, atomically; the old value. `f` runs again
/// when another thread was faster.
fn atomically(m: &Memory, a: u32, size: u8, mut f: impl FnMut(u64) -> u64) -> u64 {
    fn go<T: AtomicWord>(
        m: &Memory,
        a: u32,
        mut f: impl FnMut(u64) -> u64,
        (wide, cut): (fn(T) -> u64, fn(u64) -> T),
    ) -> u64 {
        let mut old = m.atomic_load::<T>(a);
        loop {
            match m.atomic_cas(a, old, cut(f(wide(old)))) {
                Ok(_) => return wide(old),
                Err(now) => old = now,
            }
        }
    }
    match size {
        1 => go::<u8>(m, a, f, (|v| v as u64, |v| v as u8)),
        2 => go::<u16>(m, a, f, (|v| v as u64, |v| v as u16)),
        4 => go::<u32>(m, a, f, (|v| v as u64, |v| v as u32)),
        _ => go::<u64>(m, a, &mut f, (|v| v, |v| v)),
    }
}

/// A lock prefix, or xchg with memory: one atomic operation, whether or not threads run in
/// parallel now. Memory is operand 0 in all of them.
fn locked(ctx: &mut Context, d: &Dec) -> Res<()> {
    use Mnemonic::*;
    let (m, size) = (d.mnemonic, d.size(0));
    if m == Cmpxchg16b {
        unimplemented(ctx, d, "a 16-byte atomic operation");
    }
    if !d.is_mem(0) || !matches!(size, 1 | 2 | 4 | 8) {
        unimplemented(ctx, d, "this form with a lock");
    }
    let before = ctx.cpu.flags;
    let mut f = before;
    if matches!(m, Bts | Btr | Btc) {
        let y = get(ctx, d, 1)?;
        let (at, bit) = match d.ops[1] {
            Opnd::Imm(_) => (ea(ctx, d), y as u32 & (8 * size as u32 - 1)),
            _ => bit_word(ctx, d, y),
        };
        let at = check(ctx, at, size as u64, Access::Write)?;
        let old = atomically(&ctx.memory, at, size, |x| with_bit(m, x, bit));
        ctx.cpu.flags.set(Flags::CF, old >> bit & 1 != 0);
        return Ok(());
    }
    let at = check(ctx, ea(ctx, d), size as u64, Access::Write)?;
    let mem = &ctx.memory;
    match m {
        Add | Adc | Sub | Sbb | And | Or | Xor => {
            let y = get(ctx, d, 1)?;
            atomically(mem, at, size, |x| {
                f = before;
                alu(m, size, x, y, &mut f)
            });
        }
        Inc | Dec | Neg | Not => {
            atomically(mem, at, size, |x| {
                f = before;
                unary(m, size, x, &mut f)
            });
        }
        Xadd => {
            let y = get(ctx, d, 1)?;
            let old = atomically(mem, at, size, |x| alu(Add, size, x, y, &mut f));
            set(ctx, d, 1, old)?;
        }
        Xchg => {
            let y = get(ctx, d, 1)?;
            let old = match size {
                1 => mem.atomic_swap(at, y as u8) as u64,
                2 => mem.atomic_swap(at, y as u16) as u64,
                4 => mem.atomic_swap(at, y as u32) as u64,
                _ => mem.atomic_swap(at, y),
            };
            set(ctx, d, 1, old)?;
        }
        Cmpxchg => {
            let (want, new) = (low(ctx.cpu64.regs.rax, size), get(ctx, d, 1)?);
            let old = match size {
                1 => mem.atomic_cmpxchg(at, want as u8, new as u8) as u64,
                2 => mem.atomic_cmpxchg(at, want as u16, new as u16) as u64,
                4 => mem.atomic_cmpxchg(at, want as u32, new as u32) as u64,
                _ => mem.atomic_cmpxchg(at, want, new),
            };
            alu(Sub, size, want, old, &mut f);
            if old != want {
                set_gpr(&mut ctx.cpu64.regs, RAX, size, old);
            }
        }
        Cmpxchg8b => {
            let (want, new) = cmpxchg8b_operands(ctx);
            let old = mem.atomic_cmpxchg(at, want, new);
            f.set(Flags::ZF, old == want);
            if old != want {
                set_pair(&mut ctx.cpu64.regs, 4, old as u128);
            }
        }
        _ => unimplemented(ctx, d, "with a lock"),
    }
    ctx.cpu.flags = f;
    Ok(())
}

/// cmpxchg8b's edx:eax and ecx:ebx.
fn cmpxchg8b_operands(ctx: &Context) -> (u64, u64) {
    let r = &ctx.cpu64.regs;
    (pair(r, 4) as u64, r.rcx << 32 | low(r.rbx, 4))
}

// ---- Strings.

/// movs, stos, lods, scas and cmps, with or without a repeat prefix.
fn string(ctx: &mut Context, d: &Dec, op: Mnemonic, size: u8) -> Res<()> {
    use Mnemonic::*;
    let repe = d.has_repe_prefix();
    let rep = repe || d.has_repne_prefix();
    // Only the source's segment can be overridden (es is flat).
    let base = match op {
        Movsb | Lodsb | Cmpsb => seg_base(ctx, d),
        _ => 0,
    };
    if rep && !d.a32 && base == 0 && matches!(op, Movsb | Stosb) && all_mapped(ctx, op, size) {
        match op {
            Movsb => ctx.rep_movs64(size as u32),
            _ => ctx.rep_stos64(size as u32),
        }
        return Ok(());
    }
    let cut = |v: u64| if d.a32 { v as u32 as u64 } else { v };
    // A compare that faults leaves the flags from before the first one (Intel SDM vol. 2B REP).
    let flags = ctx.cpu.flags;
    let faulted = |ctx: &mut Context, t| {
        ctx.cpu.flags = flags;
        t
    };
    let step = match flags.contains(Flags::DF) {
        true => (size as u64).wrapping_neg(),
        false => size as u64,
    };
    let source = |ctx: &Context| cut(ctx.cpu64.regs.rsi).wrapping_add(base);
    let dest = |ctx: &Context| cut(ctx.cpu64.regs.rdi);
    let advance = |ctx: &mut Context, n: u8| {
        let r = gpr_mut(&mut ctx.cpu64.regs, n);
        *r = cut(r.wrapping_add(step));
    };
    loop {
        if rep && cut(ctx.cpu64.regs.rcx) == 0 {
            // A 67 prefix cuts registers even if there was no element, as processors do
            // (measured on both kinds of Raptor Lake's cores, of which one spares lods): rcx,
            // and the addresses of movs and stos.
            let r = &mut ctx.cpu64.regs;
            r.rcx = 0;
            if matches!(op, Movsb | Stosb) {
                r.rdi = cut(r.rdi);
            }
            if op == Movsb {
                r.rsi = cut(r.rsi);
            }
            return Ok(());
        }
        match op {
            Movsb => {
                let v = load(ctx, source(ctx), size)?;
                store(ctx, dest(ctx), size, v)?;
                advance(ctx, RSI);
                advance(ctx, RDI);
            }
            Stosb => {
                store(ctx, dest(ctx), size, ctx.cpu64.regs.rax)?;
                advance(ctx, RDI);
            }
            Lodsb => {
                let v = load(ctx, source(ctx), size)?;
                set_gpr(&mut ctx.cpu64.regs, RAX, size, v);
                advance(ctx, RSI);
            }
            Scasb => {
                let v = load(ctx, dest(ctx), size).map_err(|t| faulted(ctx, t))?;
                alu(Sub, size, ctx.cpu64.regs.rax, v, &mut ctx.cpu.flags);
                advance(ctx, RDI);
            }
            _ => {
                let x = load(ctx, source(ctx), size).map_err(|t| faulted(ctx, t))?;
                let y = load(ctx, dest(ctx), size).map_err(|t| faulted(ctx, t))?;
                alu(Sub, size, x, y, &mut ctx.cpu.flags);
                advance(ctx, RSI);
                advance(ctx, RDI);
            }
        }
        if !rep {
            return Ok(());
        }
        let rcx = &mut ctx.cpu64.regs.rcx;
        *rcx = cut(rcx.wrapping_sub(1));
        if matches!(op, Scasb | Cmpsb) && ctx.cpu.flags.contains(Flags::ZF) != repe {
            return Ok(());
        }
    }
}

/// Whether every element of a `rep movs` or `rep stos` lies in guest memory, so that the
/// runtime's versions, which cut addresses to 32 bits, may run it.
fn all_mapped(ctx: &Context, op: Mnemonic, size: u8) -> bool {
    let r = &ctx.cpu64.regs;
    let Some(n) = r.rcx.checked_mul(size as u64) else {
        return false;
    };
    let back = match ctx.cpu.flags.contains(Flags::DF) {
        true => n.saturating_sub(size as u64),
        false => 0,
    };
    let mapped = |a: u64| n == 0 || check(ctx, a.wrapping_sub(back), n, Access::Read).is_ok();
    mapped(r.rdi) && (op == Mnemonic::Stosb || mapped(r.rsi))
}

// ---- One instruction.

#[inline(always)]
pub fn step(ctx: &mut Context, d: &Dec) -> Res<Flow> {
    crate::ircount::step(Some(d.ip32()));
    match d.class {
        Class::Plain => integer(ctx, d),
        Class::Locked => locked(ctx, d).map(|()| Flow::Next),
        Class::Sse | Class::Mmx | Class::X87 => vec64::vector(ctx, d).map(|()| Flow::Next),
        Class::Newer => unimplemented(ctx, d, "cpuid doesn't report its extension"),
        Class::Ud(_) if d.is_invalid() && is_avx(ctx, d) => unimplemented(ctx, d, "AVX"),
        Class::Ud(why) => Err(Trap::new(status::ILLEGAL_INSTRUCTION, why)),
    }
}

/// Whether bytes the decoder, which is built without AVX, takes for no instruction begin with a
/// vex or evex prefix: also behind the segment and address size prefixes, the ones allowed
/// before it (Intel SDM vol. 2A 2.3.2 to 2.3.5).
fn is_avx(ctx: &Context, d: &Dec) -> bool {
    let bytes = ctx.memory.read::<[u8; 15]>(d.ip32());
    let prefix = |b: &&u8| matches!(b, 0x26 | 0x2e | 0x36 | 0x3e | 0x64 | 0x65 | 0x67);
    let first = bytes.iter().find(|b| !prefix(b));
    matches!(first, Some(0xc4 | 0xc5 | 0x62))
}

/// Everything that isn't vector or x87 code.
fn integer(ctx: &mut Context, d: &Dec) -> Res<Flow> {
    use Mnemonic::*;
    let m = d.mnemonic;
    match m {
        // ---- Moves.
        Mov | Movnti | Movzx => {
            let v = get(ctx, d, 1)?;
            set(ctx, d, 0, v)?;
        }
        Movsx | Movsxd => {
            let v = signed(get(ctx, d, 1)?, d.size(1));
            set(ctx, d, 0, v as u64)?;
        }
        Lea => {
            let a = offset(ctx, d, 0);
            set(ctx, d, 0, a)?;
        }
        // The source is read, and a 32-bit destination's upper half cleared, either way (Intel
        // SDM vol. 2A CMOVcc).
        Cmove | Cmovne | Cmovb | Cmovae | Cmova | Cmovbe | Cmovs | Cmovns | Cmovl | Cmovge
        | Cmovg | Cmovle | Cmovo | Cmovno | Cmovp | Cmovnp => {
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            let v = if cond(ctx, d.condition_code()) { y } else { x };
            set(ctx, d, 0, v)?;
        }
        Sete | Setne | Setg | Setge | Setl | Setle | Seta | Setae | Setb | Setbe | Sets | Setns
        | Seto | Setno | Setp | Setnp => {
            let v = cond(ctx, d.condition_code()) as u64;
            set(ctx, d, 0, v)?;
        }
        // Registers only: with memory it is `locked`'s.
        Xchg => {
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            set(ctx, d, 0, y)?;
            set(ctx, d, 1, x)?;
        }
        Bswap => {
            // The manual leaves 2 bytes undefined; processors give 0.
            let v = match d.size(0) {
                2 => 0,
                4 => (get(ctx, d, 0)? as u32).swap_bytes() as u64,
                _ => get(ctx, d, 0)?.swap_bytes(),
            };
            set(ctx, d, 0, v)?;
        }
        Cbw | Cwde | Cdqe => {
            let size = match m {
                Cbw => 1,
                Cwde => 2,
                _ => 4,
            };
            let r = &mut ctx.cpu64.regs;
            set_gpr(r, RAX, 2 * size, signed(r.rax, size) as u64);
        }
        Cwd | Cdq | Cqo => {
            let size = match m {
                Cwd => 2,
                Cdq => 4,
                _ => 8,
            };
            let r = &mut ctx.cpu64.regs;
            set_gpr(r, RDX, size, (signed(r.rax, size) >> 63) as u64);
        }
        Xlatb => {
            let al = low(ctx.cpu64.regs.rax, 1);
            let at = offset(ctx, d, al).wrapping_add(seg_base(ctx, d));
            let v = load(ctx, at, 1)?;
            set_gpr(&mut ctx.cpu64.regs, RAX, 1, v);
        }

        // ---- Arithmetic. Flags change only once the result is stored.
        Add | Adc | Sub | Sbb | And | Or | Xor | Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr => {
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            let mut f = ctx.cpu.flags;
            let v = alu(m, d.size(0), x, y, &mut f);
            set(ctx, d, 0, v)?;
            ctx.cpu.flags = f;
        }
        Cmp | Test => {
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            alu(m, d.size(0), x, y, &mut ctx.cpu.flags);
        }
        Inc | Dec | Neg | Not => {
            let x = get(ctx, d, 0)?;
            let mut f = ctx.cpu.flags;
            let v = unary(m, d.size(0), x, &mut f);
            set(ctx, d, 0, v)?;
            ctx.cpu.flags = f;
        }
        Shld | Shrd => {
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            let n = get(ctx, d, 2)? as u8;
            let mut f = ctx.cpu.flags;
            let v = match (d.size(0), m) {
                (2, Shld) => shld16(x as u16, y as u16, n, &mut f) as u64,
                (2, _) => shrd16(x as u16, y as u16, n, &mut f) as u64,
                (4, Shld) => shld(x as u32, y as u32, n, &mut f) as u64,
                (4, _) => shrd(x as u32, y as u32, n, &mut f) as u64,
                _ => double_shift64(x, y, n, m == Shld, &mut f),
            };
            set(ctx, d, 0, v)?;
            ctx.cpu.flags = f;
        }
        Mul => {
            let (x, y) = (ctx.cpu64.regs.rax, get(ctx, d, 0)?);
            let f = &mut ctx.cpu.flags;
            let v = match d.size(0) {
                1 => mul(x as u8 as u16, y as u16, f) as u128,
                2 => mul(x as u16 as u32, y as u32, f) as u128,
                4 => mul(x as u32 as u64, y, f) as u128,
                _ => mul(x as u128, y as u128, f),
            };
            set_pair(&mut ctx.cpu64.regs, d.size(0), v);
        }
        Imul if d.op_count() == 1 => {
            let (x, y) = (ctx.cpu64.regs.rax, get(ctx, d, 0)?);
            let f = &mut ctx.cpu.flags;
            let v = match d.size(0) {
                1 => imul1_8(x as u8, y as u8, f) as u128,
                2 => imul1_16(x as u16, y as u16, f) as u128,
                4 => imul1_32(x as u32, y as u32, f) as u128,
                _ => imul1_64(x, y, f),
            };
            set_pair(&mut ctx.cpu64.regs, d.size(0), v);
        }
        Imul => {
            let first = (d.op_count() == 3) as usize;
            let (x, y) = (get(ctx, d, first)?, get(ctx, d, first + 1)?);
            let f = &mut ctx.cpu.flags;
            let v = match d.size(0) {
                2 => imul2_16(x as u16, y as u16, f) as u64,
                4 => imul2_32(x as u32, y as u32, f) as u64,
                _ => imul2_64(x, y, f),
            };
            set(ctx, d, 0, v)?;
        }
        Div => divide(ctx, d, false)?,
        Idiv => divide(ctx, d, true)?,
        Xadd => {
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            let mut f = ctx.cpu.flags;
            let v = alu(Add, d.size(0), x, y, &mut f);
            // Memory first: the source may be in its address. A register last: `xadd eax, eax`
            // leaves the sum (Intel SDM vol. 2D XADD).
            if d.is_mem(0) {
                set(ctx, d, 0, v)?;
                set(ctx, d, 1, x)?;
            } else {
                set(ctx, d, 1, x)?;
                set(ctx, d, 0, v)?;
            }
            ctx.cpu.flags = f;
        }
        // Unequal, a 32-bit destination register keeps its upper half (measured on both kinds of
        // Raptor Lake's cores), though the manual has it written back with itself (Intel SDM
        // vol. 2A CMPXCHG).
        Cmpxchg => {
            let size = d.size(0);
            let (x, y) = (get(ctx, d, 0)?, get(ctx, d, 1)?);
            let mut f = ctx.cpu.flags;
            alu(Sub, size, ctx.cpu64.regs.rax, x, &mut f);
            let equal = f.contains(Flags::ZF);
            if equal {
                set(ctx, d, 0, y)?;
            } else {
                set_gpr(&mut ctx.cpu64.regs, RAX, size, x);
            }
            ctx.cpu.flags = f;
        }
        Cmpxchg8b => {
            let (want, new) = cmpxchg8b_operands(ctx);
            let x = get(ctx, d, 0)?;
            set(ctx, d, 0, if x == want { new } else { x })?;
            if x != want {
                set_pair(&mut ctx.cpu64.regs, 4, x as u128);
            }
            ctx.cpu.flags.set(Flags::ZF, x == want);
        }

        // ---- Bits.
        Bt | Bts | Btr | Btc => {
            let size = d.size(0);
            let y = get(ctx, d, 1)?;
            let (at, bit) = match (d.ops[0], d.ops[1]) {
                (Opnd::Mem, Opnd::Gpr { .. }) => bit_word(ctx, d, y),
                (Opnd::Mem, _) => (ea(ctx, d), y as u32 & (8 * size as u32 - 1)),
                _ => (0, y as u32 & (8 * size as u32 - 1)),
            };
            let v = match d.is_mem(0) {
                true => load(ctx, at, size)?,
                false => get(ctx, d, 0)?,
            };
            if m != Bt {
                match d.is_mem(0) {
                    true => store(ctx, at, size, with_bit(m, v, bit))?,
                    false => set(ctx, d, 0, with_bit(m, v, bit))?,
                }
            }
            ctx.cpu.flags.set(Flags::CF, v >> bit & 1 != 0);
        }
        // tzcnt and lzcnt are bsf and bsr with a prefix that a processor without them ignores,
        // and cpuid64 reports neither.
        Bsf | Tzcnt | Bsr | Lzcnt => {
            let v = get(ctx, d, 1)?;
            // 0 leaves the destination as it was, the upper half too.
            if v != 0 {
                let n = match m {
                    Bsf | Tzcnt => v.trailing_zeros(),
                    _ => 63 - v.leading_zeros(),
                };
                set(ctx, d, 0, n as u64)?;
            }
            ctx.cpu.flags.set(Flags::ZF, v == 0);
        }

        // ---- The stack.
        Push => {
            let v = get(ctx, d, 0)?;
            push(ctx, d.stack_pointer_increment().unsigned_abs() as u8, v)?;
        }
        Pop => {
            let size = d.stack_pointer_increment() as u8;
            let rsp = ctx.cpu64.regs.rsp;
            let v = pop(ctx, size)?;
            // An address with rsp is formed after the pop (Intel SDM vol. 2B POP).
            if let Err(t) = set(ctx, d, 0, v) {
                ctx.cpu64.regs.rsp = rsp;
                return Err(t);
            }
        }
        Pushfq | Pushf => {
            // (A program sees interrupts enabled.)
            let v = Flags::pushed_image(ctx.cpu.flags.bits()) | Flags::IF_BIT;
            push(ctx, if m == Pushf { 2 } else { 8 }, v as u64)?;
        }
        Popfq | Popf => {
            let v = pop(ctx, if m == Popf { 2 } else { 8 })?;
            let old = ctx.cpu.flags.bits();
            if v & 0x100 != 0 {
                unimplemented(ctx, d, "the trap flag");
            }
            ctx.cpu.flags = Flags::from_bits_retain(match m {
                Popf => Flags::popped_16(old, v as u16, false),
                _ => Flags::popped_32(old, v as u32, false),
            });
        }
        Enter => enter(ctx, d)?,
        Leave => {
            let size = if d.code() == Code::Leavew { 2 } else { 8 };
            let v = load(ctx, ctx.cpu64.regs.rbp, size)?;
            let r = &mut ctx.cpu64.regs;
            r.rsp = r.rbp.wrapping_add(size as u64);
            set_gpr(r, RBP, size, v);
        }

        // ---- Control flow.
        Jmp | Call if d.is_jmp_far_indirect() || d.is_call_far_indirect() => {
            unimplemented(ctx, d, "a far jump or call")
        }
        Jmp => return Ok(Flow::Jump(target(ctx, d)?)),
        Call => {
            let to = target(ctx, d)?;
            push(ctx, 8, d.next_ip())?;
            return Ok(Flow::Call(to));
        }
        Ret => {
            let to = pop(ctx, 8)?;
            ctx.cpu64.regs.rsp = ctx.cpu64.regs.rsp.wrapping_add(d.popped());
            return Ok(Flow::Ret(to));
        }
        // To the same code segment, which is all a 64-bit program has, it is a jump.
        Retf => {
            let size = match d.code() {
                Code::Retfq | Code::Retfq_imm16 => 8,
                Code::Retfd | Code::Retfd_imm16 => 4,
                _ => 2,
            };
            let rsp = ctx.cpu64.regs.rsp;
            let to = load(ctx, rsp, size)?;
            let cs = load(ctx, rsp.wrapping_add(size as u64), size)?;
            if cs as u16 != 0x33 {
                unimplemented(ctx, d, "a far return to another code segment");
            }
            ctx.cpu64.regs.rsp = rsp.wrapping_add(2 * size as u64 + d.popped());
            return Ok(Flow::Jump(to));
        }
        Jo | Jno | Jb | Jae | Je | Jne | Jbe | Ja | Js | Jns | Jp | Jnp | Jl | Jge | Jle | Jg => {
            if cond(ctx, d.condition_code()) {
                return Ok(Flow::Jump(d.near_branch64()));
            }
        }
        Jrcxz | Jecxz => {
            if low(ctx.cpu64.regs.rcx, if d.a32 { 4 } else { 8 }) == 0 {
                return Ok(Flow::Jump(d.near_branch64()));
            }
        }
        Loop | Loope | Loopne => {
            let size = if d.a32 { 4 } else { 8 };
            let rcx = low(ctx.cpu64.regs.rcx.wrapping_sub(1), size);
            set_gpr(&mut ctx.cpu64.regs, RCX, size, rcx);
            let zf = ctx.cpu.flags.contains(Flags::ZF);
            if rcx != 0 && (m == Loop || zf == (m == Loope)) {
                return Ok(Flow::Jump(d.near_branch64()));
            }
        }

        // ---- Strings, named by their 1-byte form. (movsd and cmpsd with xmm registers are SSE's.)
        Movsb | Stosb | Lodsb | Scasb | Cmpsb => string(ctx, d, m, 1)?,
        Movsw => string(ctx, d, Movsb, 2)?,
        Movsd => string(ctx, d, Movsb, 4)?,
        Movsq => string(ctx, d, Movsb, 8)?,
        Stosw => string(ctx, d, Stosb, 2)?,
        Stosd => string(ctx, d, Stosb, 4)?,
        Stosq => string(ctx, d, Stosb, 8)?,
        Lodsw => string(ctx, d, Lodsb, 2)?,
        Lodsd => string(ctx, d, Lodsb, 4)?,
        Lodsq => string(ctx, d, Lodsb, 8)?,
        Scasw => string(ctx, d, Scasb, 2)?,
        Scasd => string(ctx, d, Scasb, 4)?,
        Scasq => string(ctx, d, Scasb, 8)?,
        Cmpsw => string(ctx, d, Cmpsb, 2)?,
        Cmpsd => string(ctx, d, Cmpsb, 4)?,
        Cmpsq => string(ctx, d, Cmpsb, 8)?,

        // ---- Flags.
        Stc => ctx.cpu.flags.insert(Flags::CF),
        Clc => ctx.cpu.flags.remove(Flags::CF),
        Cmc => ctx.cpu.flags.toggle(Flags::CF),
        Std => ctx.cpu.flags.insert(Flags::DF),
        Cld => ctx.cpu.flags.remove(Flags::DF),
        // ah: SF ZF 0 AF 0 PF 1 CF, the flags' own places.
        Lahf => {
            let ah = ctx.cpu.flags.bits() as u64 & AH_FLAGS | 2;
            let r = &mut ctx.cpu64.regs;
            r.rax = r.rax & !0xff00 | ah << 8;
        }
        Sahf => {
            let ah = ctx.cpu64.regs.rax >> 8 & AH_FLAGS;
            let bits = ctx.cpu.flags.bits() & !(AH_FLAGS as u32) | ah as u32;
            ctx.cpu.flags = Flags::from_bits_retain(bits);
        }

        // ---- The processor.
        Nop | Reservednop | Endbr32 | Endbr64 | Rdsspd | Rdsspq | Cldemote | Prefetchnta
        | Prefetcht0 | Prefetcht1 | Prefetcht2 | Prefetch | Prefetchw | Prefetchwt1
        | Prefetchit0 | Prefetchit1 | Wait => {}
        // On x86-64 loads and stores of guest memory are the processor's, in its order: all but
        // a store before a later load, which is mfence's (Intel SDM vol. 3A 9.2.3.4). Elsewhere
        // that takes the runtime's tso-atomic feature.
        Lfence | Sfence => {}
        Mfence => std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst),
        Pause => crate::interrupt::spin_wait(),
        Cpuid => ctx.cpuid64(),
        Rdtsc => {
            let t = crate::rdtsc();
            set_pair(&mut ctx.cpu64.regs, 4, t as u128);
        }
        // CR0 as Windows sets it; 32-bit memory doesn't exist for it.
        Smsw => set(ctx, d, 0, 0x8005_0033)?,

        // ---- Exceptions.
        Int3 => return Err(Trap::new(status::BREAKPOINT, "int3")),
        Int1 => return Err(Trap::new(status::SINGLE_STEP, "int1")),
        // __fastfail: no handler is asked (winnt.h).
        Int if d.immediate8() == 0x29 => {
            let what = format!("__fastfail({})", ctx.cpu64.regs.rcx as u32);
            end(ctx, d, "interp64-fastfail", &what)
        }
        Int if d.immediate8() == 3 => return Err(Trap::new(status::BREAKPOINT, "int 3")),
        Int if d.immediate8() == 4 => return Err(Trap::new(status::INTEGER_OVERFLOW, "int 4")),
        // The kernel's debug service.
        Int if d.immediate8() == 0x2d => return Err(Trap::new(status::BREAKPOINT, "int 2d")),
        // __int2c, a failed NT_ASSERT.
        Int if d.immediate8() == 0x2c => {
            return Err(Trap::new(status::ASSERTION_FAILURE, "int 2c"));
        }
        // What the processor makes of a gate the program may not use.
        Int => return Err(Trap::access(u64::MAX, Access::Read)),
        Cli | Sti | Hlt | In | Out | Insb | Insw | Insd | Outsb | Outsw | Outsd => {
            return Err(Trap::new(
                status::PRIVILEGED_INSTRUCTION,
                "a privileged instruction",
            ));
        }
        _ => unimplemented(ctx, d, "this instruction"),
    }
    Ok(Flow::Next)
}

const RBP: u8 = 5;

/// The flags lahf and sahf move, at their places in both.
const AH_FLAGS: u64 = 0xd5;

/// A near jump's or call's target.
#[inline(always)]
fn target(ctx: &Context, d: &Dec) -> Res<u64> {
    match d.op0_kind() {
        OpKind::NearBranch64 => Ok(d.near_branch64()),
        _ => get(ctx, d, 0),
    }
}

/// Intel SDM vol. 2A ENTER, with a 64-bit stack; under a 66 prefix the frame pointers are 2 bytes.
fn enter(ctx: &mut Context, d: &Dec) -> Res<()> {
    let size = if d.code() == Code::Enterw_imm16_imm8 {
        2
    } else {
        8
    };
    let (locals, level) = (d.immediate16() as u64, d.immediate8_2nd() & 31);
    let old = ctx.cpu64.regs.clone();
    let frame = |ctx: &mut Context| {
        push(ctx, size, old.rbp)?;
        let new = ctx.cpu64.regs.rsp;
        if level > 0 {
            for n in 1..level as u64 {
                let v = load(ctx, old.rbp.wrapping_sub(n * size as u64), size)?;
                push(ctx, size, v)?;
            }
            push(ctx, size, new)?;
        }
        let r = &mut ctx.cpu64.regs;
        set_gpr(r, RBP, size, new);
        r.rsp = r.rsp.wrapping_sub(locals);
        Ok(())
    };
    frame(ctx).inspect_err(|_| ctx.cpu64.regs = old.clone())
}
