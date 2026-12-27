//! Real-mode code under a flat DOS program (deusex-web issues 1522, 1507): code a program loads
//! into DOS memory at run time and enters through DPMI 0300h-0302h (Miles AIL 3's .DIG/.MDI
//! sound drivers, called by AIL through a simulated real-mode `int 66h`). The translation never
//! saw that code, so it is interpreted here: decoded as 16-bit code (iced), with real-mode
//! addressing (segment * 16 + offset; `ctx.cpu.real_mode` makes interp_isa's `ea` and the
//! runtime's string ops use it), a 16-bit SS:SP stack, far transfers, `int` and `iret`.
//! Arithmetic, moves and the rest are interp_isa's (the runtime's own ops).
//!
//! References: Intel SDM vol. 1 ch. 20 (8086 emulation: real-address mode), vol. 2 (the
//! instructions: PUSH/POP's stack-address size, CALL/RET far, INT n/IRET in real mode, string
//! instructions' address size, LOOP/JCXZ with a 16-bit address size), DPMI 0.9 spec 0300h-0302h.
//!
//! `run_real` runs from CS:IP until execution reaches `stop` (the return address the caller
//! pushed). An `int n` asks the host first (`RealHost::int`): the platform layer services the
//! vectors that are its own (DOS, BIOS); otherwise the handler in the IVT runs, as on the CPU.
//! Port I/O goes to runtime::dos's hooks. Anything not implemented is an error, not a guess.

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use super::isa;
use crate::{Context, Flags, segofs};

/// The platform layer's part of running real-mode code.
pub trait RealHost {
    /// `int n` (also `int3`, `into`): true if the host serviced it (registers, flags and
    /// segment registers updated in `ctx`); false runs the handler in the IVT.
    fn int(&mut self, ctx: &mut Context, n: u8) -> bool;
    /// Code reached at `cs:ip` (by a far call or jump, a chained vector) that is the host's own,
    /// not bytes to run: Some(Ok(cs:ip)) once the host has done its work there and returned
    /// (registers, flags and stack updated in `ctx`), Some(Err) for an address it can't run.
    /// None runs the bytes there.
    fn host_code(
        &mut self,
        _ctx: &mut Context,
        _cs: u16,
        _ip: u16,
    ) -> Option<Result<(u16, u16), String>> {
        None
    }
    /// Called every POLL_EVERY instructions, between instructions (CS and the registers are
    /// the code's, with IP in `ip`): the host delivers the hardware interrupts that came due,
    /// as the CPU would take them while this code runs (Intel SDM vol. 3 6.8.1: an external
    /// interrupt is taken at an instruction boundary when IF is set).
    fn poll(&mut self, _ctx: &mut Context, _ip: u16) {}
    /// HLT with IF set (IP in `ip`, past the HLT): wait for the next hardware interrupt and
    /// deliver it, as `poll` does. False: the host can't (HLT is then an error).
    fn halt(&mut self, _ctx: &mut Context, _ip: u16) -> bool {
        false
    }
}

/// How often (in instructions) run_real gives the host a chance to deliver hardware interrupts.
pub const POLL_EVERY: u64 = 0x2000;

/// How many 00 00 instructions in a row mean the code ran off into zeroed memory (deusex-web
/// issue 1717): a call to an address with no code fails at once rather than after the budget.
pub const ZEROED_RUN: u32 = 256;

/// The interrupt flag (EFLAGS bit 9; Flags has no name for it).
const IF: u32 = 1 << 9;

/// Run real-mode code from `cs:ip` until it reaches `stop`, at most `budget` instructions.
/// Registers, flags and segment registers are `ctx.cpu`'s, in real-mode terms (segment
/// registers hold paragraphs). Returns the instructions run, or what stopped it.
pub fn run_real(
    ctx: &mut Context,
    cs: u16,
    ip: u16,
    stop: (u16, u16),
    host: &mut dyn RealHost,
    budget: u64,
) -> Result<u64, String> {
    let was_real = ctx.cpu.real_mode;
    ctx.cpu.real_mode = true;
    ctx.cpu.regs.cs = cs;
    let r = run_until(ctx, ip, false, &|_, c, i| (c, i) == stop, host, budget).map(|(n, _)| n);
    ctx.cpu.real_mode = was_real;
    ctx.cpu.fpu.to_plain();
    r
}

/// Run rewritten or uncached real-mode code from `cs:ip` in the 16-bit interpreter until `head`
/// reports that `(CS, IP)` is a compiled block head where compiled code may resume (after
/// executing at least one instruction at `cs:ip`), at most `budget` instructions. Returns the
/// resumed `(CS, IP)` with `ctx.cpu.regs.cs` set to it.
pub fn run_real_miss(
    ctx: &mut Context,
    cs: u16,
    ip: u16,
    head: &dyn Fn(&Context, u16, u16) -> bool,
    host: &mut dyn RealHost,
    budget: u64,
) -> Result<(u16, u16), String> {
    let was_real = ctx.cpu.real_mode;
    ctx.cpu.real_mode = true;
    ctx.cpu.regs.cs = cs;
    let r = run_until(ctx, ip, true, head, host, budget).map(|(_, at)| at);
    ctx.cpu.real_mode = was_real;
    ctx.cpu.fpu.to_plain();
    r
}

fn run_until(
    ctx: &mut Context,
    mut ip: u16,
    step_first: bool,
    stop: &dyn Fn(&Context, u16, u16) -> bool,
    host: &mut dyn RealHost,
    budget: u64,
) -> Result<(u64, (u16, u16)), String> {
    let mut n = 0u64;
    // Consecutive `add [bx+si],al` (00 00): zeroed memory run as code, never a real loop.
    let mut zeros = 0u32;
    loop {
        if (!step_first || n > 0) && stop(ctx, ctx.cpu.regs.cs, ip) {
            return Ok((n, (ctx.cpu.regs.cs, ip)));
        }
        if n >= budget {
            return Err(format!(
                "real mode: no return after {n} instructions (at {:04x}:{ip:04x})",
                ctx.cpu.regs.cs
            ));
        }
        n += 1;
        if n.is_multiple_of(POLL_EVERY) {
            host.poll(ctx, ip);
        }
        let cs = ctx.cpu.regs.cs;
        if let Some(r) = host.host_code(ctx, cs, ip) {
            let (cs, at) = r?;
            ctx.cpu.regs.cs = cs;
            ip = at;
            continue;
        }
        let bytes = if ip <= 0xfff1 {
            ctx.memory.read::<[u8; 15]>(segofs(cs, ip))
        } else {
            std::array::from_fn(|k| ctx.memory.read::<u8>(segofs(cs, ip.wrapping_add(k as u16))))
        };
        zeros = if bytes.starts_with(&[0, 0]) {
            zeros + 1
        } else {
            0
        };
        if zeros >= ZEROED_RUN {
            return Err(format!(
                "real mode: running zeroed memory ({ZEROED_RUN} 00 00 instructions to {cs:04x}:{ip:04x})"
            ));
        }
        let mut d = Decoder::with_ip(16, &bytes, ip as u64, DecoderOptions::NONE);
        let i = d.decode();
        if i.is_invalid() {
            return Err(format!(
                "real mode: invalid instruction at {cs:04x}:{ip:04x} ({bytes:02x?})"
            ));
        }
        let next = i.next_ip() as u16;
        ip = match step(ctx, &i, next, host)? {
            Some(t) => t,
            None => next,
        };
    }
}

fn err(ctx: &Context, i: &Instruction, why: &str) -> String {
    format!(
        "real mode: {why} {:?} at {:04x}:{:04x}",
        i.mnemonic(),
        ctx.cpu.regs.cs,
        i.ip() as u16
    )
}

// ---- The stack (SS:SP; Intel SDM PUSH/POP with a 16-bit stack-address size, 64 KB wrap E8.4).

fn push(ctx: &mut Context, size: u32, v: u32) {
    let sp = ctx.cpu.regs.get_sp().wrapping_sub(size as u16);
    isa::write_real_seg(ctx, ctx.cpu.regs.ss, sp, size, v);
    ctx.cpu.regs.set_sp(sp);
}

fn pop(ctx: &mut Context, size: u32) -> u32 {
    let sp = ctx.cpu.regs.get_sp();
    let v = isa::read_real_seg(ctx, ctx.cpu.regs.ss, sp, size);
    ctx.cpu.regs.set_sp(sp.wrapping_add(size as u16));
    v
}

/// Real-mode `#DE` (`DIV`/`IDIV` zero or overflow, `AAM 0`): ask `host.int(ctx, 0)` first, as
/// `int n` does; if the host declines and IVT[0] is still uninitialized (`0000:0000`) or the
/// BIOS stub (`f000:fe00`), stop immediately naming the faulting address instead of looping on
/// the stub's `iret`. Otherwise deliver through IVT[0] with fault semantics (pushing faulting IP).
fn divide_error(
    ctx: &mut Context,
    i: &Instruction,
    host: &mut dyn RealHost,
) -> Result<Option<u16>, String> {
    ctx.cpu.fpu.to_plain();
    if host.int(ctx, 0) {
        return Ok(None);
    }
    let ivt0 = (ctx.memory.read::<u16>(2), ctx.memory.read::<u16>(0));
    if ivt0 == (0, 0) || ivt0 == (0xf000, 0xfe00) {
        crate::note_failure("divide-error", segofs(ctx.cpu.regs.cs, i.ip() as u16));
        return Err(err(ctx, i, "unhandled divide error in"));
    }
    Ok(Some(interrupt(ctx, 0, i.ip() as u16)))
}

/// The interrupt: flags, CS and IP pushed, IF and TF cleared, CS:IP from the IVT (Intel SDM
/// INT n, real-address mode).
fn interrupt(ctx: &mut Context, n: u8, next: u16) -> u16 {
    push(ctx, 2, Flags::pushed_image(ctx.cpu.flags.bits()));
    push(ctx, 2, ctx.cpu.regs.cs as u32);
    push(ctx, 2, next as u32);
    ctx.cpu.flags = Flags::from_bits_retain(ctx.cpu.flags.bits() & !(IF | 1 << 8));
    let v = n as u32 * 4;
    ctx.cpu.regs.cs = ctx.memory.read::<u16>(v + 2);
    ctx.memory.read::<u16>(v)
}

/// A far pointer in memory (offset, then segment) at the instruction's memory operand, with an
/// offset of `size` bytes; wraps within the 64 KB segment only under 16-bit addressing (E8.4/F15).
fn far_ptr(ctx: &Context, i: &Instruction, size: u32) -> (u16, u32) {
    if isa::addr16(i) {
        let seg = isa::reg_get(ctx, i.memory_segment()) as u16;
        let off = isa::ea_offset_any(ctx, i) as u16;
        let ofs = isa::read_real_seg(ctx, seg, off, size);
        let sel = isa::read_real_seg(ctx, seg, off.wrapping_add(size as u16), 2) as u16;
        (sel, ofs)
    } else {
        let a = isa::ea_any(ctx, i);
        let ofs = if size == 4 {
            ctx.memory.read::<u32>(a)
        } else {
            ctx.memory.read::<u16>(a) as u32
        };
        let sel = ctx.memory.read::<u16>(a.wrapping_add(size));
        (sel, ofs)
    }
}

/// Whether a loop counts with CX (no address-size prefix in 16-bit code) rather than ECX.
fn loop_cx(i: &Instruction) -> bool {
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

/// Whether a string instruction addresses with SI/DI (16-bit address size) rather than ESI/EDI.
fn string16(i: &Instruction) -> bool {
    (0..i.op_count()).all(|k| {
        !matches!(
            i.op_kind(k),
            OpKind::MemorySegESI | OpKind::MemorySegEDI | OpKind::MemoryESEDI
        )
    })
}

/// One instruction; Some(ip) for a transfer, None to fall through to `next`.
fn step(
    ctx: &mut Context,
    i: &Instruction,
    next: u16,
    host: &mut dyn RealHost,
) -> Result<Option<u16>, String> {
    use Mnemonic::*;
    crate::ircount::step(None);
    let opsize = |i: &Instruction| -> u32 {
        match i.op0_kind() {
            OpKind::Register => i.op0_register().size() as u32,
            OpKind::Memory => i.memory_size().size() as u32,
            _ => 2,
        }
    };
    Ok(match i.mnemonic() {
        // ---- Control flow.
        Jmp => Some(match i.op0_kind() {
            OpKind::NearBranch16 => i.near_branch16(),
            OpKind::FarBranch16 | OpKind::FarBranch32 => {
                ctx.cpu.regs.cs = i.far_branch_selector();
                i.far_branch32() as u16
            }
            OpKind::Memory if i.is_jmp_far_indirect() => {
                let (seg, ofs) = far_ptr(ctx, i, i.memory_size().size() as u32 - 2);
                ctx.cpu.regs.cs = seg;
                ofs as u16
            }
            _ => isa::get_any(ctx, i, 0) as u16,
        }),
        Call => {
            let (far, seg, ofs) = match i.op0_kind() {
                OpKind::NearBranch16 => (false, 0, i.near_branch16()),
                OpKind::FarBranch16 | OpKind::FarBranch32 => {
                    (true, i.far_branch_selector(), i.far_branch32() as u16)
                }
                OpKind::Memory if i.is_call_far_indirect() => {
                    let (seg, ofs) = far_ptr(ctx, i, i.memory_size().size() as u32 - 2);
                    (true, seg, ofs as u16)
                }
                _ => (false, 0, isa::get_any(ctx, i, 0) as u16),
            };
            if far {
                push(ctx, 2, ctx.cpu.regs.cs as u32);
                ctx.cpu.regs.cs = seg;
            }
            push(ctx, 2, next as u32);
            Some(ofs)
        }
        Ret | Retf => {
            use iced_x86::Code::*;
            let size = if matches!(i.code(), Retnd | Retnd_imm16 | Retfd | Retfd_imm16) {
                4
            } else {
                2
            };
            let ss = ctx.cpu.regs.ss;
            let sp = ctx.cpu.regs.get_sp();
            let ip = isa::read_real_seg(ctx, ss, sp, size) as u16;
            let cs = if i.mnemonic() == Retf {
                Some(isa::read_real_seg(ctx, ss, sp.wrapping_add(size as u16), size) as u16)
            } else {
                None
            };
            let pops = (size * if i.mnemonic() == Retf { 2 } else { 1 }) as u16;
            let extra = if i.op_count() == 1 {
                i.immediate16()
            } else {
                0
            };
            ctx.cpu
                .regs
                .set_sp(sp.wrapping_add(pops).wrapping_add(extra));
            if let Some(cs) = cs {
                ctx.cpu.regs.cs = cs;
            }
            Some(ip)
        }
        Iret | Iretd => {
            let size = if i.mnemonic() == Iretd { 4 } else { 2 };
            let ss = ctx.cpu.regs.ss;
            let sp = ctx.cpu.regs.get_sp();
            let ip = isa::read_real_seg(ctx, ss, sp, size) as u16;
            let cs = isa::read_real_seg(ctx, ss, sp.wrapping_add(size as u16), size) as u16;
            let f = isa::read_real_seg(ctx, ss, sp.wrapping_add((size * 2) as u16), size);
            ctx.cpu.regs.set_sp(sp.wrapping_add((size * 3) as u16));
            ctx.cpu.regs.cs = cs;
            let old = ctx.cpu.flags.bits();
            let real_priv = Flags::IF_BIT | Flags::IOPL_MASK;
            let next = if size == 4 {
                (old & (Flags::POPFD_KEEP & !real_priv))
                    | (f & (Flags::POPFD_USER | real_priv))
                    | Flags::FIXED_1
            } else {
                (old & (Flags::POPF_KEEP & !real_priv))
                    | (f & (Flags::POPF_USER | real_priv))
                    | Flags::FIXED_1
            };
            ctx.cpu.flags = Flags::from_bits_retain(next);
            Some(ip)
        }
        Int | Int3 | Into => {
            let n = match i.mnemonic() {
                Int => i.immediate8(),
                Int3 => 3,
                _ if ctx.cpu.flags.contains(Flags::OF) => 4,
                _ => return Ok(None),
            };
            ctx.cpu.fpu.to_plain();
            if host.int(ctx, n) {
                None
            } else {
                Some(interrupt(ctx, n, next))
            }
        }
        Jo | Jno | Jb | Jae | Je | Jne | Jbe | Ja | Js | Jns | Jp | Jnp | Jl | Jge | Jle | Jg => {
            isa::cond(ctx, i.condition_code()).then(|| i.near_branch16())
        }
        Jcxz | Jecxz => {
            let zero = if i.mnemonic() == Jcxz {
                ctx.cpu.regs.get_cx() == 0
            } else {
                ctx.cpu.regs.ecx == 0
            };
            zero.then(|| i.near_branch16())
        }
        Loop | Loope | Loopne => {
            let c = if loop_cx(i) {
                let c = ctx.cpu.regs.get_cx().wrapping_sub(1);
                ctx.cpu.regs.set_cx(c);
                c as u32
            } else {
                ctx.cpu.regs.ecx = ctx.cpu.regs.ecx.wrapping_sub(1);
                ctx.cpu.regs.ecx
            };
            let zf = ctx.cpu.flags.contains(Flags::ZF);
            let go = c != 0
                && match i.mnemonic() {
                    Loope => zf,
                    Loopne => !zf,
                    _ => true,
                };
            go.then(|| i.near_branch16())
        }
        // HLT with interrupts on waits for the next one (Intel SDM vol. 2 HLT: "the processor
        // ... resumes on an enabled interrupt"); the platform delivers it (issue 1718). With
        // them off nothing would wake it: an error, as before.
        // provenance: clean Intel SDM vol. 2 HLT
        Hlt if ctx.cpu.flags.bits() & IF != 0 => {
            ctx.cpu.fpu.to_plain();
            if host.halt(ctx, next) {
                None
            } else {
                return Err(err(ctx, i, "hlt"));
            }
        }
        Hlt => return Err(err(ctx, i, "hlt")),

        // ---- The stack.
        Push => {
            let size = match i.op0_kind() {
                OpKind::Register if i.op0_register().is_segment_register() => {
                    i.stack_pointer_increment().unsigned_abs()
                }
                OpKind::Register | OpKind::Memory => opsize(i),
                _ => i.stack_pointer_increment().unsigned_abs(),
            };
            let v = match i.op0_kind() {
                OpKind::Immediate8to16 => i.immediate8to16() as u16 as u32,
                OpKind::Immediate8to32 => i.immediate8to32() as u32,
                OpKind::Immediate16 => i.immediate16() as u32,
                OpKind::Immediate32 => i.immediate32(),
                _ => isa::get_any(ctx, i, 0),
            };
            push(ctx, size, v);
            None
        }
        Pop => {
            let size = if i.op0_kind() == OpKind::Register && i.op0_register().is_segment_register()
            {
                i.stack_pointer_increment().unsigned_abs()
            } else {
                opsize(i)
            };
            let ss = ctx.cpu.regs.ss;
            let old_sp = ctx.cpu.regs.get_sp();
            let v = isa::read_real_seg(ctx, ss, old_sp, size);
            let new_sp = old_sp.wrapping_add(size as u16);
            if i.op0_kind() == OpKind::Memory {
                let new_esp = (ctx.cpu.regs.esp & !0xffff) | new_sp as u32;
                if isa::addr16(i) {
                    let seg = isa::reg_get(ctx, i.memory_segment()) as u16;
                    let off = isa::ea_offset_with_esp_any(ctx, i, new_esp) as u16;
                    isa::write_real_seg(ctx, seg, off, size, v);
                } else {
                    let a = isa::ea_with_esp_any(ctx, i, new_esp);
                    match size {
                        2 => ctx.memory.write::<u16>(a, v as u16),
                        _ => ctx.memory.write::<u32>(a, v),
                    }
                }
                ctx.cpu.regs.set_sp(new_sp);
            } else {
                ctx.cpu.regs.set_sp(new_sp);
                isa::set_any(ctx, i, 0, v);
            }
            None
        }
        Pusha | Pushad => {
            let size = if i.mnemonic() == Pusha { 2u32 } else { 4u32 };
            let r = ctx.cpu.regs;
            let sp0 = if size == 2 { r.esp & 0xffff } else { r.esp };
            let vals = [r.eax, r.ecx, r.edx, r.ebx, sp0, r.ebp, r.esi, r.edi];
            let ss = r.ss;
            let new_sp = r.get_sp().wrapping_sub((8 * size) as u16);
            for (k, v) in vals.into_iter().enumerate() {
                let off = new_sp.wrapping_add(((7 - k) as u32 * size) as u16);
                isa::write_real_seg(ctx, ss, off, size, v);
            }
            ctx.cpu.regs.set_sp(new_sp);
            None
        }
        Popa | Popad => {
            let size = if i.mnemonic() == Popa { 2u32 } else { 4u32 };
            let ss = ctx.cpu.regs.ss;
            let sp = ctx.cpu.regs.get_sp();
            let mut vals = [0u32; 8];
            for (k, v) in vals.iter_mut().enumerate() {
                let off = sp.wrapping_add((k as u32 * size) as u16);
                *v = isa::read_real_seg(ctx, ss, off, size);
            }
            // edi, esi, ebp, (esp skipped), ebx, edx, ecx, eax
            let set = |old: u32, v: u32| {
                if size == 2 {
                    old & !0xffff | v & 0xffff
                } else {
                    v
                }
            };
            let r = &mut ctx.cpu.regs;
            r.edi = set(r.edi, vals[0]);
            r.esi = set(r.esi, vals[1]);
            r.ebp = set(r.ebp, vals[2]);
            r.ebx = set(r.ebx, vals[4]);
            r.edx = set(r.edx, vals[5]);
            r.ecx = set(r.ecx, vals[6]);
            r.eax = set(r.eax, vals[7]);
            r.set_sp(sp.wrapping_add((8 * size) as u16));
            None
        }
        Pushf | Pushfd => {
            let size = if i.mnemonic() == Pushf { 2 } else { 4 };
            push(ctx, size, Flags::pushed_image(ctx.cpu.flags.bits()));
            None
        }
        Popf | Popfd => {
            let size = if i.mnemonic() == Popf { 2 } else { 4 };
            let v = pop(ctx, size);
            let old = ctx.cpu.flags.bits();
            let real_priv = Flags::IF_BIT | Flags::IOPL_MASK;
            let next = if size == 2 {
                (old & (Flags::POPF_KEEP & !real_priv))
                    | (v & (Flags::POPF_USER | real_priv))
                    | Flags::FIXED_1
            } else {
                (old & (Flags::POPFD_KEEP & !real_priv))
                    | (v & (Flags::POPFD_USER | real_priv))
                    | Flags::FIXED_1
            };
            ctx.cpu.flags = Flags::from_bits_retain(next);
            None
        }
        Enter => {
            let size = opsize_stack(i);
            let alloc = i.immediate16();
            let level = i.immediate8_2nd() & 31;
            let ss = ctx.cpu.regs.ss;
            let old_bp = ctx.cpu.regs.get_bp();
            let mut sp = ctx.cpu.regs.get_sp().wrapping_sub(size as u16);
            isa::write_real_seg(ctx, ss, sp, size, ctx.cpu.regs.ebp);
            let frame = sp;
            for k in 1..level {
                let bp = old_bp.wrapping_sub(k as u16 * size as u16);
                let v = isa::read_real_seg(ctx, ss, bp, size);
                sp = sp.wrapping_sub(size as u16);
                isa::write_real_seg(ctx, ss, sp, size, v);
            }
            if level > 0 {
                sp = sp.wrapping_sub(size as u16);
                isa::write_real_seg(ctx, ss, sp, size, frame as u32);
            }
            if size == 4 {
                ctx.cpu.regs.ebp = frame as u32;
            } else {
                ctx.cpu.regs.set_bp(frame);
            }
            ctx.cpu.regs.set_sp(sp.wrapping_sub(alloc));
            None
        }
        Leave => {
            let size = opsize_stack(i);
            let ss = ctx.cpu.regs.ss;
            let bp = ctx.cpu.regs.get_bp();
            let v = isa::read_real_seg(ctx, ss, bp, size);
            ctx.cpu.regs.set_sp(bp.wrapping_add(size as u16));
            if size == 2 {
                ctx.cpu.regs.set_bp(v as u16);
            } else {
                ctx.cpu.regs.ebp = v;
            }
            None
        }

        // ---- Segments.
        Lds | Les | Lss | Lfs | Lgs => {
            let size = i.op0_register().size() as u32;
            let (seg, ofs) = far_ptr(ctx, i, size);
            isa::reg_set(ctx, i.op0_register(), ofs);
            let r = match i.mnemonic() {
                Lds => Register::DS,
                Les => Register::ES,
                Lss => Register::SS,
                Lfs => Register::FS,
                _ => Register::GS,
            };
            isa::reg_set(ctx, r, seg as u32);
            None
        }
        Lea => {
            let v = isa::ea_any(ctx, i)
                .wrapping_sub(segofs(isa::reg_get(ctx, i.memory_segment()) as u16, 0));
            isa::reg_set(ctx, i.op0_register(), v);
            None
        }

        // ---- Ports (runtime::dos's hooks: the dos crate's devices).
        In => {
            let port = isa::get_any(ctx, i, 1) as u16;
            let size = i.op0_register().size() * 8; // bits, as the hooks take them
            let v = crate::dos::port_in(ctx, port, size);
            isa::set_any(ctx, i, 0, v);
            None
        }
        Out => {
            let port = isa::get_any(ctx, i, 0) as u16;
            let size = i.op1_register().size() * 8;
            let v = isa::get_any(ctx, i, 1);
            crate::dos::port_out(ctx, port, size, v);
            None
        }
        Insb | Insw | Insd | Outsb | Outsw | Outsd => return Err(err(ctx, i, "not implemented:")),

        // ---- Flags.
        Cli | Sti => {
            let f = ctx.cpu.flags.bits();
            let f = if i.mnemonic() == Sti { f | IF } else { f & !IF };
            ctx.cpu.flags = Flags::from_bits_retain(f);
            None
        }

        // ---- Divide errors (#DE -> IVT[0], fault semantics: push faulting IP, regs unchanged).
        Div | Idiv => {
            let signed = i.mnemonic() == Idiv;
            let y = isa::get_any(ctx, i, 0);
            let r = &ctx.cpu.regs;
            let (ax, dx_ax, edx_eax) = (r.get_ax(), r.get_dx_ax(), r.get_edx_eax());
            let size = isa::size_of_any(i, 0);
            let res = match (size, signed) {
                (1, false) => crate::ops::div8(ax, y as u8).map(|(q, m)| (q as u32, m as u32)),
                (2, false) => crate::ops::div16(dx_ax, y as u16).map(|(q, m)| (q as u32, m as u32)),
                (_, false) => crate::ops::div32(edx_eax, y),
                (1, true) => crate::ops::idiv8(ax as i16, y as i8)
                    .map(|(q, m)| (q as u8 as u32, m as u8 as u32)),
                (2, true) => crate::ops::idiv16(dx_ax as i32, y as i16)
                    .map(|(q, m)| (q as u16 as u32, m as u16 as u32)),
                (_, true) => {
                    crate::ops::idiv32(edx_eax as i64, y as i32).map(|(q, m)| (q as u32, m as u32))
                }
            };
            match res {
                Some((q, m)) => {
                    crate::fault::set_quotient(&mut ctx.cpu.regs, size, q, m);
                    None
                }
                None => return divide_error(ctx, i, host),
            }
        }
        Aam => match crate::aam(ctx.cpu.regs.eax, i.immediate8(), ctx.cpu.flags.bits()) {
            Some((eax, flags)) => {
                ctx.cpu.regs.eax = eax;
                ctx.cpu.flags = Flags::from_bits_retain(flags);
                None
            }
            None => return divide_error(ctx, i, host),
        },

        // ---- Strings: CX counts and SI/DI wrap at 64K (16-bit address size); interp_isa's
        // single-step forms address through ctx.addr (segment * 16 in real mode).
        Movsb | Movsw | Movsd | Stosb | Stosw | Stosd | Lodsb | Lodsw | Lodsd | Cmpsb | Cmpsw
        | Cmpsd | Scasb | Scasw | Scasd => {
            string(ctx, i)?;
            None
        }

        _ => {
            if matches!(isa::step(ctx, i), isa::Flow::Next) {
                None
            } else {
                return Err(err(ctx, i, "unexpected control flow from"));
            }
        }
    })
}

/// The operand size of enter/leave: 16 unless a 66h prefix makes it 32.
fn opsize_stack(i: &Instruction) -> u32 {
    use iced_x86::Code::*;
    if matches!(i.code(), Enterd_imm16_imm8 | Leaved) {
        4
    } else {
        2
    }
}

/// One string instruction, repeated with CX for a rep prefix. With a 16-bit address size, SI
/// and DI change and ESI's and EDI's high halves stay (Intel SDM MOVS etc.).
fn string(ctx: &mut Context, i: &Instruction) -> Result<(), String> {
    use Mnemonic::*;
    if !string16(i) {
        return Err(err(ctx, i, "32-bit address size not implemented:"));
    }
    let sb = segofs(isa::reg_get(ctx, i.memory_segment()) as u16, 0);
    let db = segofs(ctx.cpu.regs.es, 0);
    let size = match i.mnemonic() {
        Movsb | Stosb | Lodsb | Cmpsb | Scasb => 1,
        Movsw | Stosw | Lodsw | Cmpsw | Scasw => 2,
        _ => 4,
    };
    let one = |ctx: &mut Context| match i.mnemonic() {
        Movsb | Movsw | Movsd => ctx.movs16_base(size, sb, db),
        Stosb | Stosw | Stosd => ctx.stos16_base(size, db),
        Lodsb | Lodsw | Lodsd => ctx.lods16_base(size, sb),
        Cmpsb | Cmpsw | Cmpsd => ctx.cmps16_base(size, sb, db),
        _ => ctx.scas16_base(size, db),
    };
    let compares = matches!(i.mnemonic(), Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd);
    if i.has_rep_prefix() || i.has_repe_prefix() || i.has_repne_prefix() {
        let kind = if !compares {
            crate::ops::Rep::REP
        } else if i.has_repne_prefix() {
            crate::ops::Rep::REPNE
        } else {
            crate::ops::Rep::REPE
        };
        ctx.rep16(kind, one);
    } else {
        one(ctx);
    }
    Ok(())
}
