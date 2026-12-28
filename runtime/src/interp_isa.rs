//! The interpreter's instruction semantics (interp.rs runs them): one decoded instruction
//! against ctx and guest memory.
//!
//! Each arm mirrors the code tc's code generators emit for the mnemonic (tc/src/codegen:
//! control_flow, sse, math, string, misc, fpu, mmx, tried in that order as there), through the
//! same runtime functions (ops, fpu.rs, sse.rs, mmx ops, the string ops), so an interpreted
//! instruction computes what its translation computes, bit for bit: the f64 x87, the flag model
//! without AF, the same rdtsc and cpuid. Where tc has no translation, neither does the
//! interpreter (the instruction fails, naming itself), with a few additions marked as such.
//!
//! Only 32-bit protected-mode code (flat: only fs, and a flat DOS program's selectors, have a
//! base). SSE needs the runtime's x64 feature, which holds the XMM registers (`Context::cpu64`),
//! as tc --sse does.

use iced_x86::{ConditionCode, Instruction, MemorySize, Mnemonic, OpKind, Register};

use super::steppable::{has_xmm, sse_without_xmm};
use crate::fault::{divide_truncated, set_quotient};
use crate::fpu::FPU;
#[cfg(feature = "x64")]
use crate::fpu::ldmxcsr;
use crate::ops::*;
#[allow(unused_imports)]
use crate::sse::*;
use crate::{Context, Flags};

/// What an instruction does to control flow.
pub enum Flow {
    Next,
    Jump(u32),
    /// A fault delivered to a platform handler (e.g. `#GP(0)`): transfers control to the
    /// handler and unwinds out of `step_one` (`TrapGo::Unwind`).
    Fault(u32),
    Call(u32),
    /// 16-bit near/far call in 32-bit code (`66 E8`, `66 FF /2`, `66 9A`, `66 FF /3`):
    /// pushes 2-byte return IP (`next as u16`) instead of 4-byte EIP.
    Call16(u32),
    Ret(u32),
}

#[cfg(test)]
thread_local! {
    /// The orderings of the host fences guest fence instructions have run on this thread, in
    /// order (issues 2439, 2646): tests_mfence checks the Mfence arm's without needing the host to
    /// show a reordering, which a loaded machine may not do. Per thread, so other tests can't move
    /// it. Noted only while a test has set it to Some (issue 2669): the litmus leaves it None, so
    /// its mfence half runs no Vec push (and no regrowth copy) between the guest store and load
    /// that its lfence half doesn't, only this check.
    pub(crate) static HOST_FENCES: std::cell::RefCell<Option<Vec<std::sync::atomic::Ordering>>> =
        const { std::cell::RefCell::new(None) };
}

/// A guest fence's host fence, noted under cfg(test) in HOST_FENCES while a test asks
/// (issues 2646, 2675) with the ordering it runs with. Noting and fencing in one place means a
/// fence the arm drops or weakens is never noted. What a recorder still can't see, and only
/// tests_mfence's release litmus checks, is this function noting a fence it doesn't then run
/// with that ordering: a deleted fence call, a compiler-only fence, a weaker ordering, or a
/// delay in place of the fence (compiler fence plus PAUSE), which the litmus catches in most
/// runs but not all (1 of 5 passed in review a9476ff3: the delay lets the store drain).
#[inline(always)]
fn host_fence(order: std::sync::atomic::Ordering) {
    #[cfg(test)]
    HOST_FENCES.with(|f| {
        if let Some(noted) = f.borrow_mut().as_mut() {
            noted.push(order);
        }
    });
    std::sync::atomic::fence(order);
}

/// An instruction the interpreter doesn't implement: report it (THESEUS_FAIL kind
/// `interp-unimplemented`) and stop, naming it.
#[cold]
#[inline(never)]
pub fn unimplemented(ctx: &Context, i: &Instruction, why: &str) -> ! {
    ctx.dump();
    let ip = i.ip32();
    let bytes: Vec<String> = (0..i.len() as u32)
        .map(|k| format!("{:02x}", ctx.memory.read::<u8>(ip.wrapping_add(k))))
        .collect();
    crate::note_failure("interp-unimplemented", ip);
    panic!(
        "interp: {:?} at {ip:#x} ({}) not implemented{}{why}",
        i.mnemonic(),
        bytes.join(" "),
        if why.is_empty() { "" } else { ": " }
    );
}

/// An invalid opcode (#UD) at `i`: bytes that are no instruction, ud2, or an SSE instruction in
/// a build without XMM registers, whose cpuid reports no SSE (`why` says so). It goes to the
/// program's handler (Context::illegal_instruction; Windows: kernel32 seh.rs
/// seh_illegal_instruction), whose address is returned: the instruction ran nothing, so the
/// state is the one it was reached in. With no delivery (a DOS program, a test), the report and
/// panic from before the hook: kind `interp-invalid` for bytes that are no instruction,
/// `unimplemented`'s for the others (deusex-web issue 2821).
#[cold]
#[inline(never)]
pub(super) fn illegal(ctx: &mut Context, i: &Instruction, why: &str) -> u32 {
    let ip = i.ip32();
    if !why.is_empty() {
        note_absent(ctx, i, why);
    }
    if let Some(to) = ctx.illegal_instruction(ip) {
        return to;
    }
    if i.is_invalid() {
        ctx.dump();
        let bytes = ctx.memory.read::<[u8; 15]>(ip);
        crate::note_failure("interp-invalid", ip);
        panic!("interp: invalid instruction at {ip:#x} ({bytes:02x?})");
    }
    unimplemented(ctx, i, why)
}

/// A general protection fault `#GP(code)` at `i` (e.g. unaligned 16-byte SSE/FXSAVE access or
/// reserved MXCSR bits). Delivers via `Context::general_protection` when a hook is installed;
/// otherwise logs a warning once per address (like `default_divide_error` for overflow) and
/// returns `None` so execution continues as at 64f95f635.
#[cold]
#[inline(never)]
pub(super) fn gp_fault(ctx: &mut Context, i: &Instruction, code: u32, why: &str) -> Option<u32> {
    let ip = i.ip32();
    if let Some(to) = ctx.general_protection(ip, code) {
        return Some(to);
    }
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<u32>>> =
        std::sync::Mutex::new(None);
    let first = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(std::collections::HashSet::new)
        .insert(ip);
    if first {
        log::warn!(
            "#GP({code}) at {ip:#x} ({:?}): {why} with no handler; continuing",
            i.mnemonic()
        );
    }
    None
}

/// One-time warning when SSE executes in the interpreter on an `x64` build whose executable was
/// translated without `tc --sse` (`!crate::exe::has_sse()`). Execution continues as at 64f95f635.
#[cfg(feature = "x64")]
#[cold]
#[inline(never)]
fn note_sse_no_flag(i: &Instruction) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<u32>>> =
        std::sync::Mutex::new(None);
    let ip = i.ip32();
    let first = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(std::collections::HashSet::new)
        .insert(ip);
    if first {
        log::warn!(
            "SSE {:?} at {ip:#x} in a program translated without tc --sse; running anyway",
            i.mnemonic()
        );
    }
}

/// `#GP(0)` for a misaligned 16-byte SSE/SSE2/SSE3 or `FXSAVE`/`FXRSTOR` memory access.
#[cold]
#[inline(never)]
fn gp_unaligned(ctx: &mut Context, i: &Instruction, addr: u32) -> Option<u32> {
    gp_fault(
        ctx,
        i,
        0,
        &format!("unaligned 16-byte memory access at {addr:#x}"),
    )
}

/// Whether `i` has a memory operand requiring 16-byte alignment (Intel SDM Vol. 2A/2B: `#GP(0)`
/// on misaligned 128-bit SSE/SSE2/SSE3 memory operands and `FXSAVE`/`FXRSTOR`; excludes
/// unaligned `MOVUPS`, `MOVUPD`, `MOVDQU`, `LDDQU`, and `MASKMOVDQU`).
fn needs_align16(i: &Instruction) -> bool {
    use Mnemonic::*;
    match i.mnemonic() {
        Fxsave | Fxsave64 | Fxrstor | Fxrstor64 => true,
        Movups | Movupd | Movdqu | Lddqu | Maskmovdqu => false,
        _ => {
            i.memory_size().size() == 16
                && (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory)
        }
    }
}

#[cfg(test)]
thread_local! {
    /// `note_absent`'s reports on this thread, for tests_ud.rs.
    pub(crate) static ABSENT_NOTED: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The program ran an instruction that is an invalid opcode only because our cpuid doesn't
/// report its extension. It asked cpuid and got a wrong answer, or never asked: a warning, once
/// per address, whatever its handler then does (deusex-web issue 2958).
fn note_absent(ctx: &Context, i: &Instruction, why: &str) {
    static NOTED: std::sync::Mutex<std::collections::BTreeSet<u32>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let ip = i.ip32();
    if !NOTED.lock().unwrap().insert(ip) {
        return;
    }
    let bytes: Vec<String> = (0..i.len() as u32)
        .map(|k| format!("{:02x}", ctx.memory.read::<u8>(ip.wrapping_add(k))))
        .collect();
    let what = format!(
        "invalid opcode at {ip:#x}: {:?} ({}): {why}",
        i.mnemonic(),
        bytes.join(" ")
    );
    log::warn!("{what}");
    #[cfg(test)]
    ABSENT_NOTED.with(|n| n.borrow_mut().push(what));
}

/// Whether `i` has an illegal LOCK prefix (Intel SDM vol. 2A LOCK): LOCK is valid only on
/// the listed read-modify-write instructions with a memory destination (operand 0, or either
/// operand for XCHG). Any other LOCK prefix raises #UD.
pub(super) fn invalid_lock(i: &Instruction) -> bool {
    use Mnemonic::*;
    if !i.has_lock_prefix() {
        return false;
    }
    match i.mnemonic() {
        Add | Adc | And | Btc | Btr | Bts | Cmpxchg | Cmpxchg8b | Dec | Inc | Neg | Not | Or
        | Sbb | Sub | Xadd | Xor => i.op0_kind() != OpKind::Memory,
        Xchg => i.op0_kind() != OpKind::Memory && i.op1_kind() != OpKind::Memory,
        _ => true,
    }
}

/// Whether `i` is an invalid opcode whatever the build: bytes that are no instruction, ud2,
/// an illegal LOCK prefix, and the instructions of extensions cpuid doesn't report
/// (steppable.rs `absent`: SSSE3 and up, and xgetbv). What `illegal` says of it where nothing
/// delivers the fault.
pub(super) fn raises_ud(i: &Instruction) -> Option<&'static str> {
    match i.mnemonic() {
        Mnemonic::INVALID | Mnemonic::Ud2 => Some(""),
        _ if invalid_lock(i) => Some("invalid LOCK prefix"),
        _ if super::absent(i) => {
            Some("cpuid doesn't report its extension, so it is an invalid opcode")
        }
        _ => None,
    }
}

/// verr's answer for `sel` in a 32-bit Windows program: whether it names a segment the program
/// may read (Intel SDM vol. 2C VERR/VERW: not null, within the descriptor table, a data or
/// readable code segment its privilege level reaches). Windows gives such a program three: the
/// flat code (18h) and data (20h) segments and the thread's (38h), which its programs hold
/// with RPL 3, as the CONTEXT of a new thread has them (win32 child_context.rs); it has no
/// local descriptor table (bit 2).
fn readable_selector(sel: u16) -> bool {
    matches!(sel & !3, 0x18 | 0x20 | 0x38)
}

/// verw's answer for `sel` in a 32-bit Windows program: flat data (20h) and the thread's
/// segment (38h) are writable; code (18h) is never writable (Intel SDM vol. 2C VERW).
fn writable_selector(sel: u16) -> bool {
    matches!(sel & !3, 0x20 | 0x38)
}

/// Why an SSE instruction is an invalid opcode without the `x64` feature.
#[cfg(not(feature = "x64"))]
const NO_SSE: &str = "SSE needs the runtime's x64 feature (its XMM registers), as tc --sse does";

// ---- Registers.

/// The 32-bit register with x86 number `n` (EAX, ECX, EDX, EBX, ESP, EBP, ESI, EDI).
#[inline(always)]
fn gpr(g: &crate::Regs, n: u32) -> u32 {
    match n & 7 {
        0 => g.eax,
        1 => g.ecx,
        2 => g.edx,
        3 => g.ebx,
        4 => g.esp,
        5 => g.ebp,
        6 => g.esi,
        _ => g.edi,
    }
}

#[inline(always)]
fn gpr_mut(g: &mut crate::Regs, n: u32) -> &mut u32 {
    match n & 7 {
        0 => &mut g.eax,
        1 => &mut g.ecx,
        2 => &mut g.edx,
        3 => &mut g.ebx,
        4 => &mut g.esp,
        5 => &mut g.ebp,
        6 => &mut g.esi,
        _ => &mut g.edi,
    }
}

/// Where general register `r` lives: (x86 number of its 32-bit register, shift, mask), for the
/// 32-, 16- and 8-bit registers (iced numbers each group in x86 order: AL CL DL BL AH CH DH
/// BH, AX..DI, EAX..EDI).
#[inline(always)]
fn gpr_part(r: Register) -> Option<(u32, u32, u32)> {
    let n = r as u32;
    let at = |lo: Register| n.wrapping_sub(lo as u32);
    if at(Register::EAX) < 8 {
        Some((at(Register::EAX), 0, u32::MAX))
    } else if at(Register::AX) < 8 {
        Some((at(Register::AX), 0, 0xffff))
    } else if at(Register::AL) < 4 {
        Some((at(Register::AL), 0, 0xff))
    } else if at(Register::AH) < 4 {
        Some((at(Register::AH), 8, 0xff))
    } else {
        None
    }
}

#[inline]
pub fn reg_get(ctx: &Context, r: Register) -> u32 {
    use Register::*;
    let g = &ctx.cpu.regs;
    if let Some((n, shift, mask)) = gpr_part(r) {
        return (gpr(g, n) >> shift) & mask;
    }
    match r {
        ES => g.es as u32,
        CS => g.cs as u32,
        SS => g.ss as u32,
        DS => g.ds as u32,
        FS => g.fs as u32,
        GS => g.gs as u32,
        _ => panic!("interp: register {r:?} not supported"),
    }
}

#[inline]
pub fn reg_set(ctx: &mut Context, r: Register, v: u32) {
    use Register::*;
    let g = &mut ctx.cpu.regs;
    if let Some((n, shift, mask)) = gpr_part(r) {
        let reg = gpr_mut(g, n);
        *reg = *reg & !(mask << shift) | (v & mask) << shift;
        return;
    }
    match r {
        ES => g.es = v as u16,
        CS => g.cs = v as u16,
        SS => g.ss = v as u16,
        DS => g.ds = v as u16,
        FS => g.fs = v as u16,
        GS => g.gs = v as u16,
        _ => panic!("interp: register {r:?} not supported"),
    }
}

// ---- Operands.

/// The linear address of the memory operand (the generic path; `ea` is the predecoded one): fs has the thread block's base; a flat DOS
/// program's ds, es, fs and gs selectors may have bases (runtime::dos, 0 without the seg-bases
/// feature); ss and cs are flat. ds counts because interpreted code is what loads other
/// selectors into it: AIL/32's A32*.DLL drivers wait for retrace with ds = 0040h and read the
/// CRTC port from [63h] (BIOS data area 0040:0063, RBIL MEM 0040h:0063h); tc adds ds's base in
/// functions that move into ds (gen_addr_offset).
pub fn ea_any(ctx: &Context, i: &Instruction) -> u32 {
    if ctx.cpu.real_mode {
        // Real mode (interp/real.rs): the segment register times 16 plus the offset, which
        // wraps at 64K with 16-bit addressing (Intel SDM vol. 1 3.3.6, 3.7.5).
        let seg = reg_get(ctx, i.memory_segment()) as u16;
        return crate::segofs::segofs(seg, 0).wrapping_add(ea_offset_any(ctx, i));
    }
    ea_offset_any(ctx, i).wrapping_add(segment_base(ctx, i.memory_segment()))
}

/// The base a protected-mode address in segment `r` adds (see `ea_any`).
fn segment_base(ctx: &Context, r: Register) -> u32 {
    let g = &ctx.cpu.regs;
    match r {
        Register::FS if g.fs_base != 0 => g.fs_base,
        Register::FS => crate::dos::seg_base_of(g.fs),
        Register::ES => crate::dos::seg_base_of(g.es),
        Register::GS => crate::dos::seg_base_of(g.gs),
        Register::DS => crate::dos::seg_base_of(g.ds),
        _ => 0,
    }
}

/// Operand `n`'s size in bytes.
pub fn size_of_any(i: &Instruction, n: u32) -> u32 {
    match i.op_kind(n) {
        OpKind::Register => i.op_register(n).size() as u32,
        OpKind::Memory => i.memory_size().size() as u32,
        OpKind::Immediate8 => 1,
        OpKind::Immediate16 | OpKind::Immediate8to16 => 2,
        _ => 4,
    }
}

thread_local! {
    /// A locked instruction being run (locked_step): its memory operand reads as the value loaded
    /// atomically (.0), and what it writes there is kept (.1) for the CAS.
    static LOCKED: std::cell::Cell<Option<(u32, Option<u32>)>> = const { std::cell::Cell::new(None) };
}

/// Read `size` bytes (1, 2, or 4) from real-mode `seg:off`, wrapping at 64 KB (E8.4).
pub(super) fn read_real_seg(ctx: &Context, seg: u16, off: u16, size: u32) -> u32 {
    if off <= 0xffffu16.saturating_sub(size as u16 - 1) {
        let a = crate::segofs::segofs(seg, off);
        match size {
            1 => ctx.memory.read::<u8>(a) as u32,
            2 => ctx.memory.read::<u16>(a) as u32,
            _ => ctx.memory.read::<u32>(a),
        }
    } else {
        let mut buf = [0u8; 4];
        for k in 0..size {
            buf[k as usize] = ctx
                .memory
                .read::<u8>(crate::segofs::segofs(seg, off.wrapping_add(k as u16)));
        }
        match size {
            1 => buf[0] as u32,
            2 => u16::from_le_bytes([buf[0], buf[1]]) as u32,
            _ => u32::from_le_bytes(buf),
        }
    }
}

/// Write `size` bytes (1, 2, or 4) to real-mode `seg:off`, wrapping at 64 KB (E8.4).
pub(super) fn write_real_seg(ctx: &mut Context, seg: u16, off: u16, size: u32, v: u32) {
    if off <= 0xffffu16.saturating_sub(size as u16 - 1) {
        let a = crate::segofs::segofs(seg, off);
        match size {
            1 => ctx.memory.write::<u8>(a, v as u8),
            2 => ctx.memory.write::<u16>(a, v as u16),
            _ => ctx.memory.write::<u32>(a, v),
        }
    } else {
        let buf = v.to_le_bytes();
        for k in 0..size {
            ctx.memory.write::<u8>(
                crate::segofs::segofs(seg, off.wrapping_add(k as u16)),
                buf[k as usize],
            );
        }
    }
}

/// Operand `n` as an integer of up to 32 bits (zero-extended).
pub fn get_any(ctx: &Context, i: &Instruction, n: u32) -> u32 {
    match i.op_kind(n) {
        OpKind::Register => reg_get(ctx, i.op_register(n)),
        OpKind::Memory => {
            if let Some((old, _)) = LOCKED.get() {
                return old;
            }
            let size = size_of_any(i, n);
            if !matches!(size, 1 | 2 | 4) {
                unimplemented(ctx, i, "operand size");
            }
            if ctx.cpu.real_mode && addr16(i) {
                let seg = reg_get(ctx, i.memory_segment()) as u16;
                let off = ea_offset_any(ctx, i) as u16;
                return read_real_seg(ctx, seg, off, size);
            }
            let a = ea_any(ctx, i);
            match size {
                1 => ctx.memory.read::<u8>(a) as u32,
                2 => ctx.memory.read::<u16>(a) as u32,
                _ => ctx.memory.read::<u32>(a),
            }
        }
        OpKind::Immediate8 => i.immediate8() as u32,
        OpKind::Immediate16 => i.immediate16() as u32,
        OpKind::Immediate32 => i.immediate32(),
        OpKind::Immediate8to16 => i.immediate8to16() as u16 as u32,
        OpKind::Immediate8to32 => i.immediate8to32() as u32,
        _ => unimplemented(ctx, i, "operand kind"),
    }
}

pub fn set_any(ctx: &mut Context, i: &Instruction, n: u32, v: u32) {
    match i.op_kind(n) {
        OpKind::Register => reg_set(ctx, i.op_register(n), v),
        OpKind::Memory => {
            if let Some((old, _)) = LOCKED.get() {
                LOCKED.set(Some((old, Some(v))));
                return;
            }
            let size = size_of_any(i, n);
            if !matches!(size, 1 | 2 | 4) {
                unimplemented(ctx, i, "operand size");
            }
            if ctx.cpu.real_mode && addr16(i) {
                let seg = reg_get(ctx, i.memory_segment()) as u16;
                let off = ea_offset_any(ctx, i) as u16;
                write_real_seg(ctx, seg, off, size, v);
                return;
            }
            let a = ea_any(ctx, i);
            match size {
                1 => ctx.memory.write::<u8>(a, v as u8),
                2 => ctx.memory.write::<u16>(a, v as u16),
                _ => ctx.memory.write::<u32>(a, v),
            }
        }
        _ => unimplemented(ctx, i, "destination kind"),
    }
}

// ---- Predecoded operands (deusex-web issue 2134).
//
// `get_any`, `set_any`, `ea_any` and `size_of_any` look the operand's kind, register and
// immediate up in the `Instruction` each time it runs. A block's instructions (interp.rs
// `Block`) run many times, so `Pre` decides that once: each operand's register slot, immediate
// value or memory size, and the memory operand's address recipe. Whatever it doesn't cover
// (segment and other registers, 64-bit and wider memory, real mode, operands past the third)
// takes the generic path, which fails as before on what it doesn't handle.

/// The general registers as `Regs` lays them out (repr(C): eax ecx edx ebx esi edi esp ebp,
/// eight u32 from offset 0), so a predecoded slot reads its register with one indexed load.
const _: () = {
    use std::mem::offset_of;
    type R = crate::Regs;
    assert!(offset_of!(R, eax) == 0 && offset_of!(R, ecx) == 4);
    assert!(offset_of!(R, edx) == 8 && offset_of!(R, ebx) == 12);
    assert!(offset_of!(R, esi) == 16 && offset_of!(R, edi) == 20);
    assert!(offset_of!(R, esp) == 24 && offset_of!(R, ebp) == 28);
};

#[inline(always)]
fn slots(g: &crate::Regs) -> &[u32; 8] {
    // SAFETY: Regs is repr(C) and starts with eight u32 fields (checked above).
    unsafe { &*(g as *const crate::Regs).cast::<[u32; 8]>() }
}

#[inline(always)]
fn slots_mut(g: &mut crate::Regs) -> &mut [u32; 8] {
    // SAFETY: as `slots`.
    unsafe { &mut *(g as *mut crate::Regs).cast::<[u32; 8]>() }
}

/// A general register: its 32-bit register's slot in `slots`, the shift and the mask of its
/// part (AH: 8, 0xff). `NO_GPR` (mask 0) reads as 0: an absent base or index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Gpr {
    slot: u8,
    shift: u8,
    mask: u32,
}

const NO_GPR: Gpr = Gpr {
    slot: 0,
    shift: 0,
    mask: 0,
};

impl Gpr {
    /// `r` as a general register (8-, 16- or 32-bit), or None.
    fn of(r: Register) -> Option<Gpr> {
        let (n, shift, mask) = gpr_part(r)?;
        // x86 number (EAX ECX EDX EBX ESP EBP ESI EDI) to the slot in `Regs`.
        const SLOT: [u8; 8] = [0, 1, 2, 3, 6, 7, 4, 5];
        Some(Gpr {
            slot: *SLOT.get(n as usize)?,
            shift: shift as u8,
            mask,
        })
    }

    #[inline(always)]
    fn get(self, g: &crate::Regs) -> u32 {
        let v = slots(g).get((self.slot & 7) as usize).copied().unwrap_or(0);
        (v >> (self.shift & 31)) & self.mask
    }

    #[inline(always)]
    fn set(self, g: &mut crate::Regs, v: u32) {
        let shift = self.shift & 31;
        if let Some(r) = slots_mut(g).get_mut((self.slot & 7) as usize) {
            *r = *r & !(self.mask << shift) | (v & self.mask) << shift;
        }
    }
}

/// An operand, predecoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opnd {
    Gpr(Gpr),
    /// An immediate, extended as `get_any` extends it.
    Imm(u32),
    /// The memory operand, of 1, 2 or 4 bytes.
    Mem(u8),
    /// The generic path (`get_any`, `set_any`).
    Any,
}

/// The segment whose base `ea_any` adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seg {
    Flat,
    Fs,
    Es,
    Gs,
    Ds,
}

/// The memory operand's address: disp + base + index * scale, plus the segment's base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MemRecipe {
    disp: u32,
    base: Gpr,
    index: Gpr,
    scale: u32,
    seg: Seg,
}

/// How many operands are predecoded.
const PRE_OPS: usize = 3;

/// An instruction's operands, decided once (see above). Built by `Pre::new`.
#[derive(Clone, Copy, Debug)]
pub struct Pre {
    ops: [Opnd; PRE_OPS],
    /// Operand sizes in bytes (`size_of_any`), 0 past `op_count`.
    sizes: [u8; PRE_OPS],
    /// None: the generic path (`ea_any`, `ea_offset_any`). Also for 16-bit addressing, whose
    /// offset wraps at 64K: the predecoded path has no test for it.
    mem: Option<MemRecipe>,
    mnemonic: Mnemonic,
    /// A lock prefix or xchg: `locked_step` may run it, with LOCKED set.
    lockish: bool,
    /// Memory operand requires 16-byte alignment (`#GP(0)` when `ea & 15 != 0`, E7.2).
    align16: bool,
}

impl Pre {
    pub fn new(i: &Instruction) -> Pre {
        let count = (i.op_count() as usize).min(PRE_OPS);
        let mut ops = [Opnd::Any; PRE_OPS];
        let mut sizes = [0u8; PRE_OPS];
        for (n, (op, size)) in ops.iter_mut().zip(sizes.iter_mut()).enumerate().take(count) {
            let n = n as u32;
            *size = size_of_any(i, n).min(255) as u8;
            *op = match i.op_kind(n) {
                OpKind::Register => Gpr::of(i.op_register(n)).map_or(Opnd::Any, Opnd::Gpr),
                OpKind::Memory if matches!(*size, 1 | 2 | 4) => Opnd::Mem(*size),
                OpKind::Immediate8 => Opnd::Imm(i.immediate8() as u32),
                OpKind::Immediate16 => Opnd::Imm(i.immediate16() as u32),
                OpKind::Immediate32 => Opnd::Imm(i.immediate32()),
                OpKind::Immediate8to16 => Opnd::Imm(i.immediate8to16() as u16 as u32),
                OpKind::Immediate8to32 => Opnd::Imm(i.immediate8to32() as u32),
                _ => Opnd::Any,
            };
        }
        let reg = |r: Register| {
            if r == Register::None {
                Some(NO_GPR)
            } else {
                Gpr::of(r)
            }
        };
        let mem = match (reg(i.memory_base()), reg(i.memory_index())) {
            (Some(base), Some(index)) if !addr16(i) => Some(MemRecipe {
                disp: i.memory_displacement32(),
                base,
                index,
                scale: i.memory_index_scale(),
                seg: match i.memory_segment() {
                    Register::FS => Seg::Fs,
                    Register::ES => Seg::Es,
                    Register::GS => Seg::Gs,
                    Register::DS => Seg::Ds,
                    _ => Seg::Flat,
                },
            }),
            _ => None,
        };
        Pre {
            ops,
            sizes,
            mem,
            mnemonic: i.mnemonic(),
            lockish: i.has_lock_prefix() || i.mnemonic() == Mnemonic::Xchg,
            align16: needs_align16(i),
        }
    }
}

#[cfg(test)]
impl Pre {
    /// Operand `n`'s predecoded form: "gpr", "imm", "mem" or "any" (tests_operands).
    pub fn form(&self, n: usize) -> &'static str {
        match self.ops.get(n) {
            Some(Opnd::Gpr(_)) => "gpr",
            Some(Opnd::Imm(_)) => "imm",
            Some(Opnd::Mem(_)) => "mem",
            _ => "any",
        }
    }

    /// Whether the memory operand's address is predecoded.
    pub fn has_mem_recipe(&self) -> bool {
        self.mem.is_some()
    }

    /// The segment whose base the predecoded address adds: "fs", "es", "gs", "ds" or "flat"
    /// ("none" without a recipe).
    pub fn seg(&self) -> &'static str {
        match self.mem.map(|m| m.seg) {
            Some(Seg::Fs) => "fs",
            Some(Seg::Es) => "es",
            Some(Seg::Gs) => "gs",
            Some(Seg::Ds) => "ds",
            Some(Seg::Flat) => "flat",
            None => "none",
        }
    }
}

/// An instruction and its `Pre`: what the handlers take. Derefs to the `Instruction`, so
/// everything else reads it as before.
pub struct Dec<'a> {
    pub instr: &'a Instruction,
    pub pre: &'a Pre,
}

impl std::ops::Deref for Dec<'_> {
    type Target = Instruction;
    #[inline(always)]
    fn deref(&self) -> &Instruction {
        self.instr
    }
}

impl Dec<'_> {
    #[inline(always)]
    pub fn mnemonic(&self) -> Mnemonic {
        self.pre.mnemonic
    }
}

/// The linear address of the memory operand (`ea_any`, predecoded).
#[inline]
pub fn ea(ctx: &Context, i: &Dec) -> u32 {
    let Some(m) = i.pre.mem.filter(|_| !ctx.cpu.real_mode) else {
        return ea_any(ctx, i.instr);
    };
    let g = &ctx.cpu.regs;
    let a = m
        .disp
        .wrapping_add(m.base.get(g))
        .wrapping_add(m.index.get(g).wrapping_mul(m.scale));
    match m.seg {
        Seg::Flat => a,
        Seg::Fs if g.fs_base != 0 => a.wrapping_add(g.fs_base),
        Seg::Fs => a.wrapping_add(crate::dos::seg_base_of(g.fs)),
        Seg::Es => a.wrapping_add(crate::dos::seg_base_of(g.es)),
        Seg::Gs => a.wrapping_add(crate::dos::seg_base_of(g.gs)),
        Seg::Ds => a.wrapping_add(crate::dos::seg_base_of(g.ds)),
    }
}

/// lea's address (`ea_offset_any`, predecoded).
#[inline]
fn ea_offset(ctx: &Context, i: &Dec) -> u32 {
    let Some(m) = i.pre.mem else {
        return ea_offset_any(ctx, i.instr);
    };
    let g = &ctx.cpu.regs;
    m.disp
        .wrapping_add(m.base.get(g))
        .wrapping_add(m.index.get(g).wrapping_mul(m.scale))
}

/// Operand `n`'s size in bytes (`size_of_any`, predecoded).
#[inline(always)]
pub fn size_of(i: &Dec, n: u32) -> u32 {
    match i.pre.sizes.get(n as usize) {
        Some(&s) if s != 0 => s as u32,
        _ => size_of_any(i.instr, n),
    }
}

/// Operand `n` as an integer of up to 32 bits, zero-extended (`get_any`, predecoded).
#[inline(always)]
pub fn get(ctx: &Context, i: &Dec, n: u32) -> u32 {
    match i.pre.ops.get(n as usize) {
        Some(Opnd::Gpr(r)) => r.get(&ctx.cpu.regs),
        Some(&Opnd::Imm(v)) => v,
        Some(&Opnd::Mem(size)) => {
            // LOCKED is set only while locked_step runs a lock-prefixed instruction or xchg.
            if i.pre.lockish
                && let Some((old, _)) = LOCKED.get()
            {
                return old;
            }
            if ctx.cpu.real_mode && addr16(i.instr) {
                let seg = reg_get(ctx, i.memory_segment()) as u16;
                let off = ea_offset_any(ctx, i.instr) as u16;
                return read_real_seg(ctx, seg, off, size as u32);
            }
            let a = ea(ctx, i);
            match size {
                1 => ctx.memory.read::<u8>(a) as u32,
                2 => ctx.memory.read::<u16>(a) as u32,
                _ => ctx.memory.read::<u32>(a),
            }
        }
        _ => get_any(ctx, i.instr, n),
    }
}

/// Write operand `n` (`set_any`, predecoded).
#[inline(always)]
pub fn set(ctx: &mut Context, i: &Dec, n: u32, v: u32) {
    match i.pre.ops.get(n as usize) {
        Some(Opnd::Gpr(r)) => r.set(&mut ctx.cpu.regs, v),
        Some(&Opnd::Mem(size)) => {
            if i.pre.lockish
                && let Some((old, _)) = LOCKED.get()
            {
                LOCKED.set(Some((old, Some(v))));
                return;
            }
            if ctx.cpu.real_mode && addr16(i.instr) {
                let seg = reg_get(ctx, i.memory_segment()) as u16;
                let off = ea_offset_any(ctx, i.instr) as u16;
                write_real_seg(ctx, seg, off, size as u32, v);
                return;
            }
            let a = ea(ctx, i);
            match size {
                1 => ctx.memory.write::<u8>(a, v as u8),
                2 => ctx.memory.write::<u16>(a, v as u16),
                _ => ctx.memory.write::<u32>(a, v),
            }
        }
        _ => set_any(ctx, i.instr, n, v),
    }
}

/// A 64-bit memory operand.
fn get_mem64(ctx: &Context, i: &Dec) -> u64 {
    ctx.memory.read::<u64>(ea(ctx, i))
}

/// A 64-bit integer operand: memory, or a 32-bit operand (fild/fist's word and dword forms go
/// through `get`).
fn get_int(ctx: &Context, i: &Dec, n: u32) -> i64 {
    match size_of(i, n) {
        2 => get(ctx, i, n) as u16 as i16 as i64,
        4 => get(ctx, i, n) as i32 as i64,
        8 => get_mem64(ctx, i) as i64,
        _ => unimplemented(ctx, i, "integer size"),
    }
}

// ---- Conditions.

/// The flags pushf(d) pushes: bit 1 always 1, reserved bits and VM/RF cleared (Intel SDM
/// vol. 2B PUSHF/PUSHFD), with a flat DOS program's IF (runtime::dos) as bit 9 (issue 1743).
fn pushed_flags(ctx: &Context) -> u32 {
    let mut bits = ctx.cpu.flags.bits();
    if crate::dos::installed() {
        bits = (bits & !Flags::IF_BIT) | crate::dos::if_bit();
    }
    Flags::pushed_image(bits)
}

/// popf(d) of `v` in a flat DOS program: its bit 9 sets runtime::dos's IF.
fn popped_if(v: u32, i: &Instruction) {
    if crate::dos::installed() {
        crate::dos::set_if_at(v & 0x200 != 0, i.ip32());
    }
}

pub(super) fn cond(ctx: &Context, cc: ConditionCode) -> bool {
    let f = &ctx.cpu.flags;
    let c = |x: Flags| f.contains(x);
    use ConditionCode::*;
    match cc {
        o => c(Flags::OF),
        no => !c(Flags::OF),
        b => c(Flags::CF),
        ae => !c(Flags::CF),
        e => c(Flags::ZF),
        ne => !c(Flags::ZF),
        be => c(Flags::CF) || c(Flags::ZF),
        a => !c(Flags::CF) && !c(Flags::ZF),
        s => c(Flags::SF),
        ns => !c(Flags::SF),
        p => c(Flags::PF),
        np => !c(Flags::PF),
        l => c(Flags::SF) != c(Flags::OF),
        ge => c(Flags::SF) == c(Flags::OF),
        le => c(Flags::ZF) || c(Flags::SF) != c(Flags::OF),
        g => !c(Flags::ZF) && c(Flags::SF) == c(Flags::OF),
        None => unreachable!(),
    }
}

// ---- Width-generic ALU through the runtime's ops.

macro_rules! by_size {
    ($size:expr, $ctx:ident, $i:ident, |$t:ident| $e:expr) => {
        match $size {
            1 => {
                type $t = u8;
                ($e) as u32
            }
            2 => {
                type $t = u16;
                ($e) as u32
            }
            4 => {
                type $t = u32;
                ($e) as u32
            }
            _ => unimplemented($ctx, $i, "operand size"),
        }
    };
}

/// `dst = op(dst, src)` at the operand size (tc math.rs's binary operations), updating a
/// caller-owned `Flags` copy so memory-destination stores can commit flags only after the
/// store succeeds (E8.1).
fn binop(ctx: &Context, i: &Dec, m: Mnemonic, f: &mut Flags) -> u32 {
    let (x, y) = (get(ctx, i, 0), get(ctx, i, 1));
    // Shift and rotate counts are a byte (cl or an immediate).
    let n = y as u8;
    use Mnemonic::*;
    by_size!(size_of(i, 0), ctx, i, |T| match m {
        And => and(x as T, y as T, f),
        Or => or(x as T, y as T, f),
        Add => add(x as T, y as T, f),
        Sub => sub(x as T, y as T, f),
        Sbb => sbb(x as T, y as T, f),
        Xor => xor(x as T, y as T, f),
        Shl | Sal => shl(x as T, n, f),
        Shr => shr(x as T, n, f),
        Sar => sar(x as T, n, f),
        Rol => rol(x as T, n, f),
        Ror => ror(x as T, n, f),
        Rcl => rcl(x as T, n, f),
        Rcr => rcr(x as T, n, f),
        _ => unreachable!(),
    })
}

/// One instruction, decoded but not predecoded (real.rs, tests): its `Pre` is made here.
pub fn step(ctx: &mut Context, i: &Instruction) -> Flow {
    let pre = Pre::new(i);
    step_class(
        ctx,
        &Dec {
            instr: i,
            pre: &pre,
        },
    )
    .0
}

/// Which of step's handlers ran an instruction (`step_hinted`).
pub mod class {
    pub const UNKNOWN: u8 = 0;
    pub const CONTROL: u8 = 1;
    pub const DIVIDE: u8 = 2;
    pub const SSE: u8 = 3;
    pub const MATH: u8 = 4;
    pub const STRING: u8 = 5;
    pub const MISC: u8 = 6;
    pub const FPU: u8 = 7;
    pub const MMX: u8 = 8;
}

/// `step`, and which handler ran the instruction (`class`; UNKNOWN for a locked step).
fn step_class(ctx: &mut Context, i: &Dec) -> (Flow, u8) {
    use class::*;
    if invalid_lock(i) {
        return (Flow::Jump(illegal(ctx, i, "invalid LOCK prefix")), UNKNOWN);
    }
    if i.pre.lockish && crate::interrupt::atomic_locked() && locked_step(ctx, i) {
        return (Flow::Next, UNKNOWN);
    }
    if let Some(flow) = control_flow(ctx, i) {
        return (flow, CONTROL);
    }
    if let Some(flow) = divide(ctx, i) {
        return (flow, DIVIDE);
    }
    let any_xmm = has_xmm(i);
    if any_xmm || sse_without_xmm(i) {
        // No XMM registers: the processor this build shows has no SSE (cpuid), where these
        // are invalid opcodes (Intel SDM vol. 2A 2.5, table 2-21: #UD if CPUID.SSE is 0).
        // Of an extension cpuid reports in no build, say that, as a step does.
        #[cfg(not(feature = "x64"))]
        return (
            Flow::Jump(illegal(ctx, i, raises_ud(i).unwrap_or(NO_SSE))),
            UNKNOWN,
        );
        #[cfg(feature = "x64")]
        if let Some(why) = raises_ud(i) {
            return (Flow::Jump(illegal(ctx, i, why)), UNKNOWN);
        }
        #[cfg(feature = "x64")]
        if !crate::exe::has_sse() {
            note_sse_no_flag(i);
        }
        #[cfg(feature = "x64")]
        if i.pre.align16 {
            let a = ea(ctx, i);
            if a & 15 != 0
                && let Some(to) = gp_unaligned(ctx, i, a)
            {
                return (Flow::Fault(to), UNKNOWN);
            }
        }
        #[cfg(feature = "x64")]
        if let Some(flow) = sse(ctx, i) {
            return (flow, SSE);
        }
    }
    if math(ctx, i) {
        return (Flow::Next, MATH);
    }
    if !any_xmm && string(ctx, i) {
        return (Flow::Next, STRING);
    }
    if misc(ctx, i) {
        return (Flow::Next, MISC);
    }
    if i.pre.align16 {
        if let Some(why) = raises_ud(i) {
            return (Flow::Jump(illegal(ctx, i, why)), UNKNOWN);
        }
        let a = ea(ctx, i);
        if a & 15 != 0
            && let Some(to) = gp_unaligned(ctx, i, a)
        {
            return (Flow::Fault(to), UNKNOWN);
        }
    }
    if let Some(flow) = fpu(ctx, i) {
        return (flow, FPU);
    }
    if mmx(ctx, i) {
        return (Flow::Next, MMX);
    }
    if let Some(why) = raises_ud(i) {
        return (Flow::Jump(illegal(ctx, i, why)), UNKNOWN);
    }
    unimplemented(ctx, i, "")
}

/// `step` for a predecoded instruction (interp.rs `Block`): `hint` is the handler that ran it
/// before (`class`), called directly instead of trying step's handlers in turn. A handler that
/// doesn't take an instruction changes nothing, and which one takes it depends only on the
/// instruction, so this is step's result; should the hinted one decline, step's whole order
/// runs and the hint is learned again.
pub fn step_hinted(ctx: &mut Context, i: &Dec, hint: &std::cell::Cell<u8>) -> Flow {
    crate::ircount::step(Some(i.ip32()));
    use class::*;
    let h = hint.get();
    // With parallel threads (atomic_locked), a lock-prefixed instruction or xchg always goes
    // through step_class, so locked_step tries the atomic path first every time: where it
    // declined once (an operand in the VGA window, a shape it doesn't take) a MATH or MISC hint
    // was learned, and taking that hint at an ordinary address would skip the atomic path.
    if h != UNKNOWN && !(i.pre.lockish && crate::interrupt::atomic_locked()) {
        if i.pre.align16 {
            let a = ea(ctx, i);
            if a & 15 != 0
                && let Some(to) = gp_unaligned(ctx, i, a)
            {
                return Flow::Fault(to);
            }
        }
        let done = match h {
            CONTROL => control_flow(ctx, i),
            DIVIDE => divide(ctx, i),
            SSE => sse(ctx, i),
            MATH => math(ctx, i).then_some(Flow::Next),
            STRING => string(ctx, i).then_some(Flow::Next),
            MISC => misc(ctx, i).then_some(Flow::Next),
            FPU => fpu(ctx, i),
            MMX => mmx(ctx, i).then_some(Flow::Next),
            _ => None,
        };
        if let Some(flow) = done {
            return flow;
        }
    }
    let (flow, c) = step_class(ctx, i);
    if c != UNKNOWN {
        hint.set(c);
    }
    flow
}

/// LOOP/LOOPE/LOOPNE with a 16-bit address size, which count in CX.
fn loop_counts_cx(i: &Instruction) -> bool {
    use iced_x86::Code::*;
    matches!(
        i.code(),
        Loop_rel8_16_CX
            | Loop_rel8_32_CX
            | Loope_rel8_16_CX
            | Loope_rel8_32_CX
            | Loopne_rel8_16_CX
            | Loopne_rel8_32_CX
    )
}

/// Whether a near call/jmp in 32-bit mode uses a 16-bit operand size (`66` prefix).
fn is_branch16(i: &Dec) -> bool {
    i.op0_kind() == OpKind::NearBranch16
        || (i.op0_kind() != OpKind::NearBranch32 && size_of(i, 0) == 2)
}

/// Target `(selector, offset)` of a far `JMP` or `CALL` (`m16:32`, `m16:16`, `ptr16:32`, `ptr16:16`).
fn far_target(ctx: &Context, i: &Dec) -> (u16, u32) {
    use iced_x86::Code;
    match i.code() {
        Code::Jmp_ptr1632 | Code::Call_ptr1632 => (i.far_branch_selector(), i.far_branch32()),
        Code::Jmp_ptr1616 | Code::Call_ptr1616 => {
            (i.far_branch_selector(), i.far_branch16() as u32)
        }
        Code::Jmp_m1632 | Code::Call_m1632 => {
            let a = ea(ctx, i);
            let ofs = ctx.memory.read::<u32>(a);
            let sel = ctx.memory.read::<u16>(a.wrapping_add(4));
            (sel, ofs)
        }
        _ => {
            let a = ea(ctx, i);
            let ofs = ctx.memory.read::<u16>(a) as u32;
            let sel = ctx.memory.read::<u16>(a.wrapping_add(2));
            (sel, ofs)
        }
    }
}

/// jmp/call/ret, conditional jumps and loops (tc control_flow.rs and func.rs).
fn control_flow(ctx: &mut Context, i: &Dec) -> Option<Flow> {
    use Mnemonic::*;
    use iced_x86::Code;
    let target = |ctx: &Context| match i.op0_kind() {
        OpKind::NearBranch32 => i.near_branch32(),
        OpKind::NearBranch16 => i.near_branch16() as u32,
        _ => get(ctx, i, 0),
    };
    let near_branch = |i: &Instruction| match i.op0_kind() {
        OpKind::NearBranch16 => i.near_branch16() as u32,
        _ => i.near_branch32(),
    };
    Some(match i.mnemonic() {
        // Far jump (m16:32, m16:16, ptr16:32, ptr16:16): in Windows mode ignore the selector as
        // at 64f95f635 (Windows code is flat and regs.cs is 0); in flat DOS mode add the
        // selector's base.
        Jmp if matches!(
            i.code(),
            Code::Jmp_m1632 | Code::Jmp_m1616 | Code::Jmp_ptr1632 | Code::Jmp_ptr1616
        ) =>
        {
            if !crate::dos::installed() {
                let ofs = match i.code() {
                    Code::Jmp_m1632 => ctx.memory.read::<u32>(ea(ctx, i)),
                    Code::Jmp_m1616 => ctx.memory.read::<u16>(ea(ctx, i)) as u32,
                    Code::Jmp_ptr1632 => i.far_branch32(),
                    _ => i.far_branch16() as u32,
                };
                Flow::Jump(ofs)
            } else {
                let (sel, ofs) = far_target(ctx, i);
                Flow::Jump(ofs.wrapping_add(crate::dos::seg_base_of(sel)))
            }
        }
        Jmp => {
            let t = target(ctx);
            Flow::Jump(if is_branch16(i) { t & 0xffff } else { t })
        }
        // Far call (m16:32, m16:16, ptr16:32, ptr16:16): ignore the selector in Windows mode,
        // apply selector base in flat DOS mode; push CS slot (4 bytes for 32-bit, 2 bytes for
        // 16-bit), then caller pushes return EIP/IP.
        Call if matches!(
            i.code(),
            Code::Call_m1632 | Code::Call_m1616 | Code::Call_ptr1632 | Code::Call_ptr1616
        ) =>
        {
            let wide = matches!(i.code(), Code::Call_m1632 | Code::Call_ptr1632);
            let ofs = if !crate::dos::installed() {
                match i.code() {
                    Code::Call_m1632 => ctx.memory.read::<u32>(ea(ctx, i)),
                    Code::Call_m1616 => ctx.memory.read::<u16>(ea(ctx, i)) as u32,
                    Code::Call_ptr1632 => i.far_branch32(),
                    _ => i.far_branch16() as u32,
                }
            } else {
                let (sel, ofs) = far_target(ctx, i);
                ofs.wrapping_add(crate::dos::seg_base_of(sel))
            };
            if wide {
                ctx.push32(ctx.cpu.regs.cs as u32);
                Flow::Call(ofs)
            } else {
                ctx.push16_flat(ctx.cpu.regs.cs);
                Flow::Call16(ofs & 0xffff)
            }
        }
        Call => {
            let t = target(ctx);
            if is_branch16(i) {
                Flow::Call16(t & 0xffff)
            } else {
                Flow::Call(t)
            }
        }
        Ret => {
            let o16 = matches!(i.code(), Code::Retnw | Code::Retnw_imm16);
            let t = if o16 {
                ctx.pop16_flat() as u32
            } else {
                ctx.pop32()
            };
            if i.op_count() == 1 {
                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(i.immediate16() as u32);
            }
            Flow::Ret(t)
        }
        // Protected-mode interrupt return (Intel SDM vol. 2A IRET/IRETD, same privilege level):
        // pops EIP, CS (ignored in flat Windows/DOS code), and EFLAGS (12 bytes for IRETD; 6 bytes
        // for 16-bit IRETW), and restores EFLAGS (plus DOS IF when installed).
        Iretd => {
            let esp = ctx.cpu.regs.esp;
            let t = ctx.memory.read::<u32>(esp);
            let eflags = ctx.memory.read::<u32>(esp.wrapping_add(8));
            ctx.cpu.regs.esp = esp.wrapping_add(12);
            popped_if(eflags, i);
            ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_32(
                ctx.cpu.flags.bits(),
                eflags,
                crate::dos::installed(),
            ));
            Flow::Ret(t)
        }
        Iret => {
            let esp = ctx.cpu.regs.esp;
            let t = ctx.memory.read::<u16>(esp) as u32;
            let flags16 = ctx.memory.read::<u16>(esp.wrapping_add(4)) as u32;
            ctx.cpu.regs.esp = esp.wrapping_add(6);
            popped_if(flags16, i);
            ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_16(
                ctx.cpu.flags.bits(),
                flags16 as u16,
                crate::dos::installed(),
            ));
            Flow::Ret(t)
        }
        // irops: a far return (Intel SDM vol. 2B RET, same privilege level): eip, then the
        // selector's dword. Flat code segments only: in a flat DOS program every selector is
        // flat and the popped one is ignored (tc func.rs); elsewhere a selector other than cs
        // is a failure (`retf_far`).
        //
        // 2875: with a 66 prefix (66 CB / 66 CA iw, iced Retfw/Retfw_imm16) the operand size
        // is 16. Intel SDM vol. 2B RET, far return, OperandSize = 16: EIP <- Pop() AND
        // 0000FFFFH; CS <- Pop() (16-bit); then ESP <- ESP + SRC (imm16). So eip is the
        // zero-extended IP, the selector is the word after it, and the pops take 4 bytes.
        Retf => {
            let o16 = matches!(i.code(), Code::Retfw | Code::Retfw_imm16);
            let esp = ctx.cpu.regs.esp;
            let sel = if o16 {
                ctx.memory.read::<u16>(esp.wrapping_add(2))
            } else {
                ctx.memory.read::<u32>(esp.wrapping_add(4)) as u16
            };
            if !crate::dos::installed() && sel != ctx.cpu.regs.cs {
                retf_far(ctx, i, sel);
            }
            let t = if o16 {
                ctx.memory.read::<u16>(esp) as u32
            } else {
                ctx.memory.read::<u32>(esp)
            };
            let n = if i.op_count() == 1 {
                i.immediate16() as u32
            } else {
                0
            };
            let pops = if o16 { 4u32 } else { 8u32 };
            ctx.cpu.regs.esp = esp.wrapping_add(pops).wrapping_add(n);
            Flow::Ret(t)
        }
        Jo | Jno | Jb | Jae | Je | Jne | Jbe | Ja | Js | Jns | Jp | Jnp | Jl | Jge | Jle | Jg => {
            if cond(ctx, i.condition_code()) {
                Flow::Jump(near_branch(i))
            } else {
                Flow::Next
            }
        }
        Jecxz | Jcxz => {
            let c = ctx.cpu.regs.ecx;
            let zero = if i.mnemonic() == Jecxz {
                c == 0
            } else {
                c & 0xffff == 0
            };
            if zero {
                Flow::Jump(near_branch(i))
            } else {
                Flow::Next
            }
        }
        Loop | Loope | Loopne => {
            // The count register is the address size's (Intel SDM vol. 2A, LOOP/LOOPcc: "count
            // register is CX, ECX, or RCX ... the address-size attribute"): with a 0x67 prefix
            // in 32-bit code, CX alone, ECX's high word untouched (RollerCoaster Tycoon 2's
            // `mov cx, 7; addr16 loop`, deusex-web issue 1915).
            let r = &mut ctx.cpu.regs;
            let count = if loop_counts_cx(i) {
                let cx = r.get_cx().wrapping_sub(1);
                r.set_cx(cx);
                cx as u32
            } else {
                r.ecx = r.ecx.wrapping_sub(1);
                r.ecx
            };
            let zf = ctx.cpu.flags.contains(Flags::ZF);
            let go = count != 0
                && match i.mnemonic() {
                    Loope => zf,
                    Loopne => !zf,
                    _ => true,
                };
            if go {
                Flow::Jump(near_branch(i))
            } else {
                Flow::Next
            }
        }
        _ => return None,
    })
}

// irops: retf, aam/aad and aaa/aas/daa/das (runtime ops/bcd.rs).

/// Far transfer (`retf`, `iretd`, `jmp far`, `call far`) to selector `sel`, not cs, in a Win32
/// program: other code segments aren't modelled, so it is reported (THESEUS_FAIL kind
/// `retf-far`) and stops, as `unimplemented` does.
#[cold]
#[inline(never)]
fn far_transfer_err(ctx: &Context, i: &Instruction, kind: &str, sel: u16) -> ! {
    ctx.dump();
    let ip = i.ip32();
    crate::note_failure("retf-far", ip);
    panic!(
        "interp: {kind} at {ip:#x} to selector {sel:#x}, cs is {:#x}: other code segments are \
         not modelled",
        ctx.cpu.regs.cs
    );
}

#[cold]
#[inline(never)]
fn retf_far(ctx: &Context, i: &Instruction, sel: u16) -> ! {
    far_transfer_err(ctx, i, "retf", sel)
}

/// The decimal adjusts (runtime ops/bcd.rs). aam with imm8 0 is a divide error, which goes to
/// the program's handler as div's does; with none, nothing changes.
fn bcd(ctx: &mut Context, i: &Dec) -> Option<Flow> {
    use Mnemonic::*;
    let eax = ctx.cpu.regs.eax;
    let flags = ctx.cpu.flags.bits();
    let (eax, flags) = match i.mnemonic() {
        Aam => match crate::aam(eax, i.immediate8(), flags) {
            Some(v) => v,
            None => {
                let (ip, next) = (i.ip32(), i.next_ip32());
                return Some(match ctx.divide_error(ip, next, true) {
                    Some(to) if to != next => Flow::Jump(to),
                    _ => Flow::Next,
                });
            }
        },
        Aad => crate::aad(eax, i.immediate8(), flags),
        Aaa => crate::bcd(crate::BCD_AAA, eax, flags, i.ip32()),
        Aas => crate::bcd(crate::BCD_AAS, eax, flags, i.ip32()),
        Daa => crate::bcd(crate::BCD_DAA, eax, flags, i.ip32()),
        Das => crate::bcd(crate::BCD_DAS, eax, flags, i.ip32()),
        _ => return None,
    };
    ctx.cpu.regs.eax = eax;
    ctx.cpu.flags = Flags::from_bits_retain(flags);
    Some(Flow::Next)
}

/// div and idiv (tc math.rs): a divide error goes to the program's handler
/// (Context::divide_error), which resumes after the instruction or somewhere else; with none,
/// an overflowing quotient is truncated as the translation has it.
fn divide(ctx: &mut Context, i: &Dec) -> Option<Flow> {
    let signed = match i.mnemonic() {
        Mnemonic::Div => false,
        Mnemonic::Idiv => true,
        _ => return bcd(ctx, i), // irops
    };
    let y = get(ctx, i, 0);
    let r = &ctx.cpu.regs;
    let (ax, dx_ax, edx_eax) = (r.get_ax(), r.get_dx_ax(), r.get_edx_eax());
    let size = size_of(i, 0);
    // (quotient, remainder) zero-extended, or None for #DE.
    let res = match (size, signed) {
        (1, false) => div8(ax, y as u8).map(|(q, m)| (q as u32, m as u32)),
        (2, false) => div16(dx_ax, y as u16).map(|(q, m)| (q as u32, m as u32)),
        (_, false) => div32(edx_eax, y),
        (1, true) => idiv8(ax as i16, y as i8).map(|(q, m)| (q as u8 as u32, m as u8 as u32)),
        (2, true) => {
            idiv16(dx_ax as i32, y as i16).map(|(q, m)| (q as u16 as u32, m as u16 as u32))
        }
        (_, true) => idiv32(edx_eax as i64, y as i32).map(|(q, m)| (q as u32, m as u32)),
    };
    let (q, m) = match res {
        Some(v) => v,
        None => {
            let (ip, next) = (i.ip32(), i.next_ip32());
            match ctx.divide_error(ip, next, y == 0) {
                Some(to) if to == next => return Some(Flow::Next),
                Some(to) => return Some(Flow::Jump(to)),
                None => divide_truncated(size, signed, (ax, dx_ax, edx_eax), y),
            }
        }
    };
    set_quotient(&mut ctx.cpu.regs, size, q, m);
    Some(Flow::Next)
}

/// tc math.rs.
fn math(ctx: &mut Context, i: &Dec) -> bool {
    use Mnemonic::*;
    let m = i.mnemonic();
    match m {
        And | Or | Add | Sub | Sbb | Xor | Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr => {
            let mut f = ctx.cpu.flags;
            let v = binop(ctx, i, m, &mut f);
            set(ctx, i, 0, v);
            ctx.cpu.flags = f;
        }
        Adc => {
            let mut f = ctx.cpu.flags;
            let carry = f.contains(Flags::CF) as u32;
            let (x, y) = (get(ctx, i, 0), get(ctx, i, 1));
            let v = by_size!(size_of(i, 0), ctx, i, |T| addc(
                x as T, y as T, carry as T, &mut f
            ));
            set(ctx, i, 0, v);
            ctx.cpu.flags = f;
        }
        Shld | Shrd => {
            let (x, y, n) = (get(ctx, i, 0), get(ctx, i, 1), get(ctx, i, 2) as u8);
            let mut f = ctx.cpu.flags;
            let v = match size_of(i, 0) {
                2 => {
                    if m == Shld {
                        shld16(x as u16, y as u16, n, &mut f) as u32
                    } else {
                        shrd16(x as u16, y as u16, n, &mut f) as u32
                    }
                }
                4 => {
                    if m == Shld {
                        shld(x, y, n, &mut f)
                    } else {
                        shrd(x, y, n, &mut f)
                    }
                }
                _ => unimplemented(ctx, i, "shld/shrd operand size"),
            };
            set(ctx, i, 0, v);
            ctx.cpu.flags = f;
        }
        Mul => {
            let y = get(ctx, i, 0);
            let r = &ctx.cpu.regs;
            let (eax, f) = (r.eax, &mut ctx.cpu.flags);
            match size_of(i, 0) {
                1 => {
                    let res = mul(eax as u8 as u16, y as u16, f);
                    ctx.cpu.regs.set_ax(res);
                }
                2 => {
                    let res = mul(eax as u16 as u32, y, f);
                    ctx.cpu.regs.set_dx_ax(res);
                }
                _ => {
                    let res = mul(eax as u64, y as u64, f);
                    ctx.cpu.regs.set_edx_eax(res);
                }
            }
        }
        Imul if i.op_count() == 1 => {
            let y = get(ctx, i, 0);
            let eax = ctx.cpu.regs.eax;
            let f = &mut ctx.cpu.flags;
            match size_of(i, 0) {
                1 => {
                    let res = imul1_8(eax as u8, y as u8, f);
                    ctx.cpu.regs.set_ax(res);
                }
                2 => {
                    let res = imul1_16(eax as u16, y as u16, f);
                    ctx.cpu.regs.set_dx_ax(res);
                }
                _ => {
                    let res = imul1_32(eax, y, f);
                    ctx.cpu.regs.set_edx_eax(res);
                }
            }
        }
        Imul => {
            let (x, y) = if i.op_count() == 3 {
                (get(ctx, i, 1), get(ctx, i, 2))
            } else {
                (get(ctx, i, 0), get(ctx, i, 1))
            };
            let f = &mut ctx.cpu.flags;
            let v = match size_of(i, 0) {
                2 => imul2_16(x as u16, y as u16, f) as u32,
                _ => imul2_32(x, y, f),
            };
            set(ctx, i, 0, v);
        }
        Neg | Dec | Inc => {
            let x = get(ctx, i, 0);
            let mut f = ctx.cpu.flags;
            let v = by_size!(size_of(i, 0), ctx, i, |T| match m {
                Neg => neg(x as T, &mut f),
                Dec => dec(x as T, &mut f),
                _ => inc(x as T, &mut f),
            });
            set(ctx, i, 0, v);
            ctx.cpu.flags = f;
        }
        _ => return false,
    }
    true
}

/// String instructions through the runtime's own (tc string.rs, 32-bit code).
fn string(ctx: &mut Context, i: &Dec) -> bool {
    use Mnemonic::*;
    let m = i.mnemonic();
    if !matches!(
        m,
        Movsb
            | Movsw
            | Movsd
            | Stosb
            | Stosw
            | Stosd
            | Lodsb
            | Lodsw
            | Lodsd
            | Cmpsb
            | Cmpsw
            | Cmpsd
            | Scasb
            | Scasw
            | Scasd
    ) {
        return false;
    }
    let size = match m {
        Movsb | Stosb | Lodsb | Cmpsb | Scasb => 1,
        Movsw | Stosw | Lodsw | Cmpsw | Scasw => 2,
        _ => 4,
    };
    let seg_base = |ctx: &Context, r: Register| {
        if ctx.cpu.real_mode {
            crate::segofs::segofs(reg_get(ctx, r) as u16, 0)
        } else {
            segment_base(ctx, r)
        }
    };
    let addr16 =
        (0..i.op_count()).any(|k| matches!(i.op_kind(k), OpKind::MemorySegSI | OpKind::MemoryESDI));
    let rep = i.has_rep_prefix() || i.has_repne_prefix();
    let cond_rep = i.has_repe_prefix() || i.has_repne_prefix();
    let rep_kind = if i.has_repe_prefix() {
        Rep::REPE
    } else {
        Rep::REPNE
    };
    if addr16 {
        let dst_base = seg_base(ctx, Register::ES);
        match m {
            Movsb | Movsw | Movsd => {
                let sb = seg_base(ctx, i.memory_segment());
                if rep {
                    ctx.rep16(Rep::REP, |ctx: &mut Context| {
                        ctx.movs16_base(size, sb, dst_base)
                    });
                } else {
                    ctx.movs16_base(size, sb, dst_base);
                }
            }
            Stosb | Stosw | Stosd => {
                if rep {
                    ctx.rep16(Rep::REP, |ctx: &mut Context| {
                        ctx.stos16_base(size, dst_base)
                    });
                } else {
                    ctx.stos16_base(size, dst_base);
                }
            }
            Lodsb | Lodsw | Lodsd => {
                let sb = seg_base(ctx, i.memory_segment());
                if rep {
                    ctx.rep16(Rep::REP, |ctx: &mut Context| ctx.lods16_base(size, sb));
                } else {
                    ctx.lods16_base(size, sb);
                }
            }
            Cmpsb | Cmpsw | Cmpsd => {
                let sb = seg_base(ctx, i.memory_segment());
                if cond_rep {
                    ctx.rep16(rep_kind, |ctx: &mut Context| {
                        ctx.cmps16_base(size, sb, dst_base)
                    });
                } else {
                    ctx.cmps16_base(size, sb, dst_base);
                }
            }
            Scasb | Scasw | Scasd => {
                if cond_rep {
                    ctx.rep16(rep_kind, |ctx: &mut Context| {
                        ctx.scas16_base(size, dst_base)
                    });
                } else {
                    ctx.scas16_base(size, dst_base);
                }
            }
            _ => unreachable!(),
        }
        return true;
    }
    match m {
        Movsb | Movsw | Movsd => {
            let sb = seg_base(ctx, i.memory_segment());
            if rep {
                ctx.rep_movs32_base_interp(size, sb);
            } else {
                ctx.movs32_base(size, sb);
            }
        }
        Stosb | Stosw | Stosd => {
            if rep {
                ctx.rep_stos32_interp(size);
            } else {
                match m {
                    Stosb => ctx.stosb(),
                    Stosw => ctx.stosw(),
                    _ => ctx.stosd(),
                }
            }
        }
        Lodsb | Lodsw | Lodsd => {
            let sb = seg_base(ctx, i.memory_segment());
            if rep {
                ctx.rep32(Rep::REP, |ctx: &mut Context| ctx.lods32_base(size, sb));
            } else {
                ctx.lods32_base(size, sb);
            }
        }
        Cmpsb | Cmpsw | Cmpsd => {
            let sb = seg_base(ctx, i.memory_segment());
            if cond_rep {
                ctx.rep32(rep_kind, |ctx: &mut Context| ctx.cmps32_base(size, sb));
            } else {
                ctx.cmps32_base(size, sb);
            }
        }
        Scasb | Scasw | Scasd => {
            let f = match m {
                Scasb => Context::scasb,
                Scasw => Context::scasw,
                _ => Context::scasd,
            };
            if cond_rep {
                ctx.rep32(rep_kind, f);
            } else {
                f(ctx);
            }
        }
        _ => unreachable!(),
    }
    true
}

/// The bit offset of bt* with a memory operand and a register index: the register
/// sign-extended (tc misc.rs bit_offset).
fn bit_offset(ctx: &Context, i: &Dec) -> i32 {
    let r = i.op1_register();
    let v = reg_get(ctx, r);
    if r.size() == 2 {
        v as u16 as i16 as i32
    } else {
        v as i32
    }
}

/// The word of the bit string bt* addresses with a register index, and the bit in it: a word of
/// the operand's size, the signed offset / the operand's bits away (Intel SDM vol. 2A BT: 2
/// bytes at the effective address + 2 * (BitOffset DIV 16), or 4 at + 4 * (BitOffset DIV 32)).
/// Under 16-bit addressing (`addr16`), the signed byte delta wraps within the 64 KB segment
/// offset before adding the segment base (Intel SDM vol. 1 3.3.6, 3.7.5).
fn bit_word(ctx: &Context, i: &Dec) -> (u32, u32) {
    let off = bit_offset(ctx, i);
    let (words, bit) = if size_of(i, 0) == 2 {
        ((off >> 4) * 2, off & 15)
    } else {
        ((off >> 5) * 4, off & 31)
    };
    let offset = ea_offset(ctx, i).wrapping_add(words as u32);
    let offset = if addr16(i.instr) {
        offset & 0xffff
    } else {
        offset
    };
    let at = if ctx.cpu.real_mode {
        let seg = reg_get(ctx, i.memory_segment()) as u16;
        crate::segofs::segofs(seg, 0).wrapping_add(offset)
    } else {
        offset.wrapping_add(segment_base(ctx, i.memory_segment()))
    };
    (at, bit as u32)
}

/// A locked instruction (or xchg with memory, locked by definition) on its memory operand, done
/// atomically as tc's TC_ATOMICS code does it (codegen gen_locked), so guest threads running in
/// parallel (winapi gil.rs) that meet in the interpreter and in translated code don't lose each
/// other's updates: the operand loaded atomically, the instruction run on that value
/// (`LOCKED`), the result stored with a CAS, again from the new value if another thread got
/// there first. cmpxchg8b is a 64-bit CAS, and a bit string's register offset (bts/btr/btc)
/// addresses another word than the operand's. False: not one of these (run as usual), or an
/// operand in the VGA window while its planes are on (vga_planar: the ordinary path reaches the
/// planes). The null-page check is Memory::atomic_*'s. Only in parallel mode (step).
pub(crate) fn locked_step(ctx: &mut Context, i: &Dec) -> bool {
    use Mnemonic::*;
    if invalid_lock(i) {
        return false;
    }
    let Some(m) = (0..i.op_count()).find(|&n| i.op_kind(n) == OpKind::Memory) else {
        return false;
    };
    match i.mnemonic() {
        Cmpxchg8b => {
            let a = ea(ctx, i);
            if crate::vga_planar::overlaps(a, 8) {
                return false;
            }
            let r = &ctx.cpu.regs;
            let (e, n) = (r.get_edx_eax(), (r.ecx as u64) << 32 | r.ebx as u64);
            let v = ctx.memory.atomic_cmpxchg::<u64>(a, e, n);
            if v != e {
                ctx.cpu.regs.set_edx_eax(v);
            }
            ctx.cpu.flags.set(Flags::ZF, v == e);
            true
        }
        Bts | Btr | Btc if m == 0 && i.op1_kind() == OpKind::Register => {
            let (at, bit) = bit_word(ctx, i);
            let word = size_of(i, 0) == 2;
            if crate::vga_planar::overlaps(at, if word { 2 } else { 4 }) {
                return false;
            }
            let mut old = if word {
                ctx.memory.atomic_load::<u16>(at) as u32
            } else {
                ctx.memory.atomic_load::<u32>(at)
            };
            loop {
                let new = match i.mnemonic() {
                    Bts => old | 1 << bit,
                    Btr => old & !(1 << bit),
                    _ => old ^ 1 << bit,
                };
                let r = if word {
                    let r = ctx.memory.atomic_cas::<u16>(at, old as u16, new as u16);
                    r.map(u32::from).map_err(u32::from)
                } else {
                    ctx.memory.atomic_cas::<u32>(at, old, new)
                };
                match r {
                    Ok(_) => break,
                    Err(c) => old = c,
                }
            }
            ctx.cpu.flags.set(Flags::CF, (old >> bit) & 1 != 0);
            true
        }
        _ => {
            let a = ea(ctx, i);
            let size = size_of(i, m);
            let load = |ctx: &Context| -> u32 {
                match size {
                    1 => ctx.memory.atomic_load::<u8>(a) as u32,
                    2 => ctx.memory.atomic_load::<u16>(a) as u32,
                    _ => ctx.memory.atomic_load::<u32>(a),
                }
            };
            if !matches!(size, 1 | 2 | 4) || crate::vga_planar::overlaps(a, size as u64) {
                return false;
            }
            // A failed CAS reruns the instruction, which must see the registers it started with:
            // xchg and xadd have already written their register operand.
            let (flags, regs) = (ctx.cpu.flags, ctx.cpu.regs);
            let mut old = load(ctx);
            loop {
                ctx.cpu.flags = flags;
                ctx.cpu.regs = regs;
                LOCKED.set(Some((old, None)));
                let ran = math(ctx, i) || misc(ctx, i);
                let (_, new) = LOCKED.take().unwrap_or((old, None));
                if !ran {
                    return false;
                }
                let new = new.unwrap_or(old);
                let r = match size {
                    1 => ctx
                        .memory
                        .atomic_cas::<u8>(a, old as u8, new as u8)
                        .map(|v| v as u32)
                        .map_err(|v| v as u32),
                    2 => ctx
                        .memory
                        .atomic_cas::<u16>(a, old as u16, new as u16)
                        .map(|v| v as u32)
                        .map_err(|v| v as u32),
                    _ => ctx.memory.atomic_cas::<u32>(a, old, new),
                };
                match r {
                    Ok(_) => return true,
                    Err(c) => old = c,
                }
            }
        }
    }
}

/// Run `f` as locked_step runs an instruction: LOCKED holding `old` (tests). Returns what `f`
/// returned and the value a `set` kept for the CAS.
#[cfg(test)]
pub(crate) fn with_locked<R>(old: u32, f: impl FnOnce() -> R) -> (R, Option<u32>) {
    LOCKED.set(Some((old, None)));
    let r = f();
    (r, LOCKED.take().and_then(|(_, v)| v))
}

/// `locked_step` on an instruction that isn't predecoded (tests).
#[cfg(test)]
pub(crate) fn locked_step_any(ctx: &mut Context, i: &Instruction) -> bool {
    let pre = Pre::new(i);
    locked_step(
        ctx,
        &Dec {
            instr: i,
            pre: &pre,
        },
    )
}

/// tc misc.rs (32-bit Windows code; flat DOS's cli/sti/pushfd/popfd and port I/O forms aren't
/// handled).
fn misc(ctx: &mut Context, i: &Dec) -> bool {
    use Mnemonic::*;
    let m = i.mnemonic();
    let flag = |ctx: &Context, f: Flags| ctx.cpu.flags.contains(f);
    match m {
        // A segment register moves 4 bytes, or 2 under a 66 prefix (issue 882).
        Push if i.op_kind(0) == OpKind::Register
            && i.op_register(0).is_segment_register()
            && i.stack_pointer_increment() == -4 =>
        {
            let v = get(ctx, i, 0);
            ctx.push32(v);
        }
        Pop if i.op_kind(0) == OpKind::Register
            && i.op_register(0).is_segment_register()
            && i.stack_pointer_increment() == 4 =>
        {
            let v = ctx.pop32();
            set(ctx, i, 0, v as u16 as u32);
        }
        // Word pushes and pops address esp flat (issue 903).
        Push => {
            let v = get(ctx, i, 0);
            match size_of(i, 0) {
                2 => ctx.push16_flat(v as u16),
                _ => ctx.push32(v),
            }
        }
        Pop => {
            // pop [esp+n] addresses with esp already incremented (Intel SDM POP), but ESP is
            // committed only after a memory destination write succeeds (E8.1).
            let size = size_of(i, 0);
            let old_esp = ctx.cpu.regs.esp;
            let (v, new_esp) = match size {
                2 => (
                    ctx.memory.read::<u16>(old_esp) as u32,
                    old_esp.wrapping_add(2),
                ),
                _ => (ctx.memory.read::<u32>(old_esp), old_esp.wrapping_add(4)),
            };
            if i.op_kind(0) == OpKind::Memory {
                let a = ea_with_esp(ctx, i, new_esp);
                match size {
                    2 => ctx.memory.write::<u16>(a, v as u16),
                    _ => ctx.memory.write::<u32>(a, v),
                }
                ctx.cpu.regs.esp = new_esp;
            } else {
                ctx.cpu.regs.esp = new_esp;
                set(ctx, i, 0, v);
            }
        }
        Pushad => ctx.pushad(),
        Popad => ctx.popad(),
        // pushaw/popaw (an operand-size prefix): 16-bit registers, on esp.
        Pusha => ctx.pushaw(),
        Popa => ctx.popaw(),
        // les/lds/lfs/lgs/lss r, m16:32 (m16:16 under 66): the offset, then the selector (Intel
        // SDM vol. 2 LDS/LES/LFS/LGS/LSS). AIL/32's A32SBDG.DLL takes far pointers with les.
        Les | Lds | Lfs | Lgs | Lss => {
            let wide = size_of(i, 0) == 4;
            let sz = if wide { 4u32 } else { 2u32 };
            let (off, sel) = if ctx.cpu.real_mode && addr16(i.instr) {
                let seg = reg_get(ctx, i.memory_segment()) as u16;
                let base_off = ea_offset_any(ctx, i.instr) as u16;
                (
                    read_real_seg(ctx, seg, base_off, sz),
                    read_real_seg(ctx, seg, base_off.wrapping_add(sz as u16), 2) as u16,
                )
            } else if addr16(i) {
                let base = segment_base(ctx, i.memory_segment());
                let base_off = ea_offset_any(ctx, i.instr) as u16;
                let read16 = |o: u16| -> u16 {
                    if o == 0xffff {
                        let lo = ctx.memory.read::<u8>(base.wrapping_add(0xffff));
                        let hi = ctx.memory.read::<u8>(base);
                        u16::from_le_bytes([lo, hi])
                    } else {
                        ctx.memory.read::<u16>(base.wrapping_add(o as u32))
                    }
                };
                let off = if wide {
                    read16(base_off) as u32 | (read16(base_off.wrapping_add(2)) as u32) << 16
                } else {
                    read16(base_off) as u32
                };
                let sel = read16(base_off.wrapping_add(sz as u16));
                (off, sel)
            } else {
                let a = ea(ctx, i);
                let off = if wide {
                    ctx.memory.read::<u32>(a)
                } else {
                    ctx.memory.read::<u16>(a) as u32
                };
                let sel = ctx.memory.read::<u16>(a.wrapping_add(sz));
                (off, sel)
            };
            let seg = match m {
                Les => Register::ES,
                Lds => Register::DS,
                Lfs => Register::FS,
                Lgs => Register::GS,
                _ => Register::SS,
            };
            set(ctx, i, 0, off);
            reg_set(ctx, seg, sel as u32);
        }
        // smsw: CR0 as Windows user mode sees it (tc misc.rs); a 16-bit destination gets 0x0033.
        Smsw => {
            let v = if size_of(i, 0) == 2 {
                0x0033
            } else {
                0x8001_0033
            };
            set(ctx, i, 0, v);
        }
        Movnti => {
            let v = get(ctx, i, 1);
            set(ctx, i, 0, v);
        }
        Mov => {
            let v = get(ctx, i, 1);
            set(ctx, i, 0, v);
        }
        Sete | Setne | Setg | Setge | Setl | Setle | Seta | Setae | Setb | Setbe | Sets | Setns
        | Seto | Setno | Setp | Setnp => {
            let v = cond(ctx, i.condition_code()) as u32;
            set(ctx, i, 0, v);
        }
        Rdtsc => {
            let tsc = crate::rdtsc();
            ctx.cpu.regs.eax = tsc as u32;
            ctx.cpu.regs.edx = (tsc >> 32) as u32;
        }
        Cmove | Cmovne | Cmovb | Cmovae | Cmova | Cmovbe | Cmovs | Cmovns | Cmovl | Cmovge
        | Cmovg | Cmovle | Cmovo | Cmovno | Cmovp | Cmovnp => {
            // Intel SDM vol. 2A CMOVcc (Operation: temp := SRC; IF condition THEN DEST := temp):
            // memory operands are always read regardless of the condition.
            let src = get(ctx, i, 1);
            let dst = get(ctx, i, 0);
            let v = if cond(ctx, i.condition_code()) {
                src
            } else {
                dst
            };
            set(ctx, i, 0, v);
        }
        Xadd => {
            let (old, other) = (get(ctx, i, 0), get(ctx, i, 1));
            let mut f = ctx.cpu.flags;
            let sum = by_size!(size_of(i, 0), ctx, i, |T| add(old as T, other as T, &mut f));
            // Memory first: the source register may be in its address, which the processor
            // forms once, and flags/registers commit only after the store succeeds (E8.1).
            // A register last: xadd eax, eax leaves the sum (SDM vol. 2D XADD).
            if i.op_kind(0) == OpKind::Memory {
                set(ctx, i, 0, sum);
                set(ctx, i, 1, old);
            } else {
                set(ctx, i, 1, old);
                set(ctx, i, 0, sum);
            }
            ctx.cpu.flags = f;
        }
        Cmpxchg => {
            let acc = match size_of(i, 0) {
                1 => Register::AL,
                2 => Register::AX,
                _ => Register::EAX,
            };
            let (d, s) = (get(ctx, i, 0), get(ctx, i, 1));
            let a = reg_get(ctx, acc);
            let mut f = ctx.cpu.flags;
            let _ = by_size!(size_of(i, 0), ctx, i, |T| sub(a as T, d as T, &mut f));
            if f.contains(Flags::ZF) {
                set(ctx, i, 0, s);
            } else {
                // Intel SDM vol. 2A CMPXCHG: writes DEST back even on mismatch ("DEST := DEST").
                if i.op_kind(0) == OpKind::Memory {
                    set(ctx, i, 0, d);
                }
                reg_set(ctx, acc, d);
            }
            ctx.cpu.flags = f;
        }
        // Not in tc (no translation has needed it): edx:eax against the qword; equal, it gets
        // ecx:ebx and ZF, else edx:eax gets it. (Not atomic, as cmpxchg isn't.)
        Cmpxchg8b => {
            let a = ea(ctx, i);
            let v = ctx.memory.read::<u64>(a);
            let r = &ctx.cpu.regs;
            let eq = v == r.get_edx_eax();
            if eq {
                let n = (r.ecx as u64) << 32 | r.ebx as u64;
                ctx.memory.write::<u64>(a, n);
            } else {
                // Intel SDM vol. 2A CMPXCHG8B: writes the read value back even on mismatch.
                ctx.memory.write::<u64>(a, v);
                ctx.cpu.regs.set_edx_eax(v);
            }
            ctx.cpu.flags.set(Flags::ZF, eq);
        }
        // ZF alone (Intel SDM vol. 2C VERR/VERW). 32-bit Windows uses its three fixed
        // descriptors; flat DOS queries the DOS host's descriptor table.
        Verr | Verw if !ctx.cpu.long_mode() && !ctx.cpu.real_mode => {
            let sel = get(ctx, i, 0) as u16;
            let write = i.mnemonic() == Verw;
            let ok = if crate::dos::installed() {
                crate::dos::verify_selector(sel, write)
            } else if write {
                writable_selector(sel)
            } else {
                readable_selector(sel)
            };
            ctx.cpu.flags.set(Flags::ZF, ok);
        }
        // A spin-wait loop's pause: the turn to a thread waiting for it, as tc emits
        // runtime::spin_wait() for it.
        Pause => crate::interrupt::spin_wait(),
        // mfence orders the stores before it with the loads after it, which x86's TSO alone
        // doesn't (Intel SDM vol. 3A 9.2.3.4: Dekker's flags, each thread stores its own,
        // fences, reads the other's). Guest stores are plain host stores here, so with threads
        // in parallel it is a SeqCst fence, as tc emits it (codegen misc.rs); with turns nothing
        // runs between them.
        Mfence if crate::interrupt::atomic_locked() => {
            host_fence(std::sync::atomic::Ordering::SeqCst)
        }
        Lfence | Mfence | Sfence | Prefetchnta | Prefetcht0 | Prefetcht1 | Prefetcht2
        | Prefetch | Prefetchw | Endbr32 | Nop | Wait => {}
        Cmp => {
            binop_flags(ctx, i, true);
        }
        Test => {
            binop_flags(ctx, i, false);
        }
        Lea => {
            let a = ea_offset(ctx, i);
            set(ctx, i, 0, a);
        }
        Movzx => {
            let v = get(ctx, i, 1);
            set(ctx, i, 0, v);
        }
        Movsx => {
            let v = match size_of(i, 1) {
                1 => get(ctx, i, 1) as u8 as i8 as i32 as u32,
                _ => get(ctx, i, 1) as u16 as i16 as i32 as u32,
            };
            set(ctx, i, 0, v);
        }
        Leave if i.code() == iced_x86::Code::Leavew => ctx.leave16_flat(),
        Leave => ctx.leave(),
        // irops: any nesting level (runtime ops/misc.rs enter).
        Enter if i.code() == iced_x86::Code::Enterw_imm16_imm8 => {
            ctx.enter16_flat(i.immediate16(), i.immediate8_2nd())
        }
        Enter => ctx.enter(i.immediate16(), i.immediate8_2nd()),
        Xchg => {
            let (a, b) = (get(ctx, i, 0), get(ctx, i, 1));
            if i.op_kind(1) == OpKind::Memory {
                set(ctx, i, 1, a);
                set(ctx, i, 0, b);
            } else {
                set(ctx, i, 0, b);
                set(ctx, i, 1, a);
            }
        }
        Not => {
            let v = !get(ctx, i, 0);
            set(ctx, i, 0, v);
        }
        // As the compiled code's (exe.rs `no_sse`).
        Cpuid if crate::exe::has_sse() => ctx.cpuid_sse2(),
        Cpuid => ctx.cpuid(),
        Bts | Btr | Btc | Bt => {
            let apply = |v: u32, bit: u32| match m {
                Bts => v | 1 << bit,
                Btr => v & !(1 << bit),
                Btc => v ^ 1 << bit,
                _ => v,
            };
            if i.op0_kind() == OpKind::Memory && i.op1_kind() == OpKind::Register {
                let (at, bit) = bit_word(ctx, i);
                let word = size_of(i, 0) == 2;
                let v = if word {
                    ctx.memory.read::<u16>(at) as u32
                } else {
                    ctx.memory.read::<u32>(at)
                };
                if m != Bt && word {
                    ctx.memory.write::<u16>(at, apply(v, bit) as u16);
                } else if m != Bt {
                    ctx.memory.write::<u32>(at, apply(v, bit));
                }
                ctx.cpu.flags.set(Flags::CF, (v >> bit) & 1 != 0);
            } else {
                let size = size_of(i, 0) * 8;
                let bit = get(ctx, i, 1) % size;
                let v = get(ctx, i, 0);
                if m != Bt {
                    set(ctx, i, 0, apply(v, bit));
                }
                ctx.cpu.flags.set(Flags::CF, (v >> bit) & 1 != 0);
            }
        }
        Bsf | Bsr => {
            let size = size_of(i, 0) * 8;
            let v = get(ctx, i, 1);
            ctx.cpu.flags.set(Flags::ZF, v == 0);
            if v != 0 {
                let index = if m == Bsf {
                    v.trailing_zeros()
                } else {
                    31 - v.leading_zeros()
                };
                let _ = size;
                set(ctx, i, 0, index);
            }
        }
        // tzcnt (BMI1, F3 0F BC): trailing zeros, the operand's width for 0; CF for a 0 source,
        // ZF for a 0 result (as tc's codegen/misc.rs and jit front.rs). Deliberately kept as
        // BMI1 TZCNT even though cpuid leaf 0 max leaf is 1 (BMI1 = 0): Wine's d3d9 tests emit
        // tzcnt without a BMI1 CPUID check (commit 0f5c42ed9; tests::tzcnt, tc_bit_scans).
        Tzcnt => {
            let size = size_of(i, 0) * 8;
            let v = get(ctx, i, 1);
            let n = if v == 0 {
                size
            } else {
                v.trailing_zeros().min(size)
            };
            ctx.cpu.flags.set(Flags::CF, v == 0);
            ctx.cpu.flags.set(Flags::ZF, n == 0);
            set(ctx, i, 0, n);
        }
        Lahf => {
            let ah = (flag(ctx, Flags::SF) as u32) << 7
                | (flag(ctx, Flags::ZF) as u32) << 6
                | (flag(ctx, Flags::AF) as u32) << 4
                | (flag(ctx, Flags::PF) as u32) << 2
                | 2
                | flag(ctx, Flags::CF) as u32;
            ctx.cpu.regs.set_ah(ah as u8);
        }
        Sahf => {
            let ah = ctx.cpu.regs.get_ah() as u32;
            let f = &mut ctx.cpu.flags;
            f.set(Flags::SF, ah & 0x80 != 0);
            f.set(Flags::ZF, ah & 0x40 != 0);
            f.set(Flags::AF, ah & 0x10 != 0);
            f.set(Flags::PF, ah & 0x04 != 0);
            f.set(Flags::CF, ah & 0x01 != 0);
        }
        // A flat DOS program's IF is runtime::dos's (as tc emits it, codegen/misc.rs, issue
        // 497): pushf(d) pushes it as bit 9, popf(d) restores it from there (issue 1743).
        Pushf => ctx.push16_flat(pushed_flags(ctx) as u16),
        Pushfd => {
            let v = pushed_flags(ctx);
            ctx.push32(v)
        }
        Popf => {
            let v = ctx.pop16_flat();
            popped_if(v as u32, i);
            ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_16(
                ctx.cpu.flags.bits(),
                v,
                crate::dos::installed(),
            ));
        }
        Popfd => {
            let v = ctx.pop32();
            popped_if(v, i);
            ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_32(
                ctx.cpu.flags.bits(),
                v,
                crate::dos::installed(),
            ));
        }
        Cbw => {
            let v = ctx.cpu.regs.get_al() as i8 as i16 as u16;
            ctx.cpu.regs.set_ax(v);
        }
        Cwde => ctx.cpu.regs.eax = ctx.cpu.regs.get_ax() as i16 as i32 as u32,
        Cwd => {
            let v = ctx.cpu.regs.get_ax() as i16 as i32 as u32;
            ctx.cpu.regs.set_dx_ax(v);
        }
        Cdq => {
            let v = ctx.cpu.regs.eax as i32 as i64 as u64;
            ctx.cpu.regs.set_edx_eax(v);
        }
        Bswap => {
            // Intel SDM vol. 2A BSWAP: 16-bit register operand is undefined; real Intel/AMD
            // processors zero the low 16 bits while preserving the upper 16 bits.
            let v = match size_of(i, 0) {
                2 => 0,
                _ => get(ctx, i, 0).swap_bytes(),
            };
            set(ctx, i, 0, v);
        }
        Stc => ctx.cpu.flags.set(Flags::CF, true),
        Clc => ctx.cpu.flags.set(Flags::CF, false),
        Cmc => {
            let cf = flag(ctx, Flags::CF);
            ctx.cpu.flags.set(Flags::CF, !cf);
        }
        Std => ctx.cpu.flags.set(Flags::DF, true),
        Cld => ctx.cpu.flags.set(Flags::DF, false),
        Cli if crate::dos::installed() => crate::dos::set_if_at(false, i.ip32()),
        Sti if crate::dos::installed() => crate::dos::set_if(true),
        Cli => ctx.cli(),
        Sti => ctx.sti(),
        // A flat DOS program (runtime::dos hooks installed): the dos crate's ports and
        // interrupts, as translated code reaches them. Otherwise Windows 95's virtualized ports
        // (runtime::port_in), writes ignored.
        In => {
            let port = get(ctx, i, 1) as u16;
            let v = if crate::dos::installed() {
                crate::dos::port_in(ctx, port, size_of(i, 0) as usize * 8)
            } else {
                crate::port_in(port)
            };
            set(ctx, i, 0, v);
        }
        Out => {
            if crate::dos::installed() {
                let port = get(ctx, i, 0) as u16;
                let v = get(ctx, i, 1);
                crate::dos::port_out(ctx, port, size_of(i, 1) as usize * 8, v);
            }
        }
        Int if crate::dos::installed() => {
            crate::dos::int(ctx, i.immediate8(), i.next_ip32());
        }
        Xlatb => {
            let base = if ctx.cpu.real_mode {
                crate::segofs::segofs(reg_get(ctx, i.memory_segment()) as u16, 0)
            } else {
                segment_base(ctx, i.memory_segment())
            };
            ctx.xlat_base(base, i.memory_base() == Register::BX);
        }
        _ => return false,
    }
    true
}

/// Effective offset evaluated with `ESP` substituted by `new_esp`, without mutating `ctx`.
pub(super) fn ea_offset_with_esp_any(ctx: &Context, i: &Instruction, new_esp: u32) -> u32 {
    if i.memory_base() != Register::ESP
        && i.memory_index() != Register::ESP
        && i.memory_base() != Register::SP
        && i.memory_index() != Register::SP
    {
        return ea_offset_any(ctx, i);
    }
    let mut regs = ctx.cpu.regs;
    regs.esp = new_esp;
    let get_r = |r: Register| -> u32 {
        if let Some((n, shift, mask)) = gpr_part(r) {
            (gpr(&regs, n) >> shift) & mask
        } else {
            reg_get(ctx, r)
        }
    };
    let mut a = i.memory_displacement32();
    if i.memory_base() != Register::None {
        a = a.wrapping_add(get_r(i.memory_base()));
    }
    if i.memory_index() != Register::None {
        a = a.wrapping_add(get_r(i.memory_index()).wrapping_mul(i.memory_index_scale()));
    }
    if addr16(i) { a & 0xffff } else { a }
}

/// `ea` evaluated with `ESP` substituted by `new_esp`, without mutating `ctx.cpu.regs.esp`
/// (used by `POP [mem]` so `POP [ESP+n]` uses post-increment ESP while remaining fault-atomic).
pub(super) fn ea_with_esp_any(ctx: &Context, i: &Instruction, new_esp: u32) -> u32 {
    let a = ea_offset_with_esp_any(ctx, i, new_esp);
    if ctx.cpu.real_mode {
        let seg = reg_get(ctx, i.memory_segment()) as u16;
        crate::segofs::segofs(seg, 0).wrapping_add(a)
    } else {
        a.wrapping_add(segment_base(ctx, i.memory_segment()))
    }
}

fn ea_with_esp(ctx: &Context, i: &Dec, new_esp: u32) -> u32 {
    if i.memory_base() != Register::ESP
        && i.memory_index() != Register::ESP
        && i.memory_base() != Register::SP
        && i.memory_index() != Register::SP
    {
        return ea(ctx, i);
    }
    ea_with_esp_any(ctx, i.instr, new_esp)
}

/// lea's address: the offset without a segment base (tc gen_addr_offset applies fs's base to
/// lea too, but compilers never emit lea with an fs override).
pub(super) fn ea_offset_any(ctx: &Context, i: &Instruction) -> u32 {
    let mut a = i.memory_displacement32();
    if i.memory_base() != Register::None {
        a = a.wrapping_add(reg_get(ctx, i.memory_base()));
    }
    if i.memory_index() != Register::None {
        a = a.wrapping_add(reg_get(ctx, i.memory_index()).wrapping_mul(i.memory_index_scale()));
    }
    if addr16(i) { a & 0xffff } else { a }
}

/// Whether the memory operand uses 16-bit addressing (real-mode code without an address-size
/// prefix, 32-bit code with one: [bx+si+disp16] and the like), whose offset wraps at 64K before
/// the segment's base is added (Intel SDM vol. 1 3.3.6, 3.7.5; tests_addr16.rs, the processor).
pub(super) fn addr16(i: &Instruction) -> bool {
    let wide = |r: Register| r != Register::None && r.size() == 4;
    !wide(i.memory_base()) && !wide(i.memory_index()) && i.memory_displ_size() <= 2
}

/// cmp (`sub`) or test (`and`) for their flags.
fn binop_flags(ctx: &mut Context, i: &Dec, is_sub: bool) {
    let (x, y) = (get(ctx, i, 0), get(ctx, i, 1));
    let f = &mut ctx.cpu.flags;
    let _ = by_size!(size_of(i, 0), ctx, i, |T| if is_sub {
        sub(x as T, y as T, f)
    } else {
        and(x as T, y as T, f)
    });
}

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
