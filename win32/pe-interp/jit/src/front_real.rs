//! Real-mode 16-bit DOS programs (MZ / COM images) in tc's IR mode (deusex-web issue 2852):
//! 16-bit segmented addressing (`(seg << 4) + off`), 16-bit `SS:SP` stack, 16/32-bit operand
//! (`66h`) and address (`67h`) overrides, far control flow (`callf`, `retf`, `jmpf`, `iret`),
//! software interrupts (`int`, `int3`, `into`), `loope` (#3074), `aam`/`aad` (#2982), divide
//! faults via `INT 0` (#3157), port/string I/O, and loop-head interrupt polling.
//!
//! `Formed::real` turns it on; without it nothing here runs.
//!
//! - Every memory access uses `(seg << 4) + offset`, wrapping `offset` modulo 64 KiB unless the
//!   instruction carries a `67h` 32-bit address-size override.
//! - Stack operations (`push`/`pop`, `pusha`/`popa`, `pushad`/`popad`, `pushf`/`popf`,
//!   `enter`/`leave`, `call`/`callf`, `ret`/`retf`, `iret`/`iretd`) use `SS:SP` with 16-bit
//!   wrapping, preserving the upper 16 bits of `ESP`.
//! - Inter-function transfers (`call`, `callf`, `ret`, `retf`, `iret`, `jmpf`, `int n`, and
//!   external jumps) update `CS`/`SS:SP` in the state struct and exit to `tcir_real::enter`,
//!   preserving all flags including `DF`.
//! - Intra-function control flow (`jcc`, `jmp`, `jcxz`/`jecxz`, `loop`/`loope`/`loopne`, jump
//!   tables, `rep` string loops) stays inside the LLVM function.

use super::*;
use runtime::tcir_dos::*;

/// `Op::Dos` operation id for real-mode `hlt` (handled by `llvm_real.rs` -> `tcir_real_hlt`).
pub(crate) const REAL_HLT: u32 = 20;

/// `Formed::real`.
#[derive(Default)]
pub struct RealForm {
    /// Code segment selector of this real-mode function.
    pub seg: u16,
    /// Loop heads (linear addresses) that serve a pending interrupt before running.
    due: HashSet<u32>,
}

impl RealForm {
    pub(super) fn new(seg: u16) -> Self {
        Self {
            seg,
            due: HashSet::new(),
        }
    }

    #[inline]
    pub(super) fn lin(&self, off: u16) -> u32 {
        ((self.seg as u32) << 4) + (off as u32)
    }

    pub(super) fn is_due(&self, pc: u32) -> bool {
        self.due.contains(&pc)
    }
}

impl Formed {
    /// A real-mode DOS function's loop heads: a requested interrupt is served before each.
    pub fn with_real_due(mut self, heads: HashSet<u32>) -> Self {
        if let Some(r) = &mut self.real {
            r.due = heads;
        }
        self
    }
}

/// Whether `i` is a 16-bit or 32-bit loop instruction in real mode (`loop`, `loope`, `loopne`,
/// `jcxz`, `jecxz`).
pub(super) fn is_real_loop(i: &Instruction) -> bool {
    matches!(
        i.code(),
        Code::Loop_rel8_16_CX
            | Code::Loop_rel8_16_ECX
            | Code::Loop_rel8_32_CX
            | Code::Loop_rel8_32_ECX
            | Code::Loope_rel8_16_CX
            | Code::Loope_rel8_16_ECX
            | Code::Loope_rel8_32_CX
            | Code::Loope_rel8_32_ECX
            | Code::Loopne_rel8_16_CX
            | Code::Loopne_rel8_16_ECX
            | Code::Loopne_rel8_32_CX
            | Code::Loopne_rel8_32_ECX
            | Code::Jcxz_rel8_16
            | Code::Jcxz_rel8_32
            | Code::Jecxz_rel8_16
            | Code::Jecxz_rel8_32
    ) && matches!(i.op0_kind(), OpKind::NearBranch16 | OpKind::NearBranch32)
}

/// The counter register for a real-mode `loop`/`loope`/`loopne`/`jcxz`/`jecxz`.
fn real_counter(i: &Instruction) -> Register {
    match i.code() {
        Code::Loop_rel8_16_ECX
        | Code::Loop_rel8_32_ECX
        | Code::Loope_rel8_16_ECX
        | Code::Loope_rel8_32_ECX
        | Code::Loopne_rel8_16_ECX
        | Code::Loopne_rel8_32_ECX
        | Code::Jecxz_rel8_16
        | Code::Jecxz_rel8_32 => Register::ECX,
        _ => Register::CX,
    }
}

/// Whether a real-mode instruction uses 32-bit addressing (`67h` override).
fn is_addr32(i: &Instruction) -> bool {
    let (b, x) = (i.memory_base(), i.memory_index());
    b.size() == 4
        || x.size() == 4
        || (b == Register::None && x == Register::None && i.memory_displ_size() == 4)
}

/// Whether a real-mode string instruction uses 32-bit addressing (`ESI`/`EDI`, `67h` override).
fn is_string_addr32(i: &Instruction) -> bool {
    (0..i.op_count()).any(|n| {
        matches!(
            i.op_kind(n),
            OpKind::MemorySegESI | OpKind::MemoryESEDI | OpKind::MemorySegEDI
        )
    })
}

/// `i` with its segment prefix cleared and any memory operand replaced by `[ebx]`, so `supported`
/// can check the core operation once `real_ea` computes the segmented address.
pub(super) fn bare(i: &Instruction) -> Instruction {
    let mut i = *i;
    i.set_segment_prefix(Register::None);
    if (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory) {
        i.set_memory_base(Register::EBX);
        i.set_memory_index(Register::None);
        i.set_memory_index_scale(1);
        i.set_memory_displacement64(0);
        i.set_memory_displ_size(0);
    }
    i
}

/// Whether `i` is a real-mode string instruction (`movs`/`stos`/`lods`/`cmps`/`scas`, 16- or
/// 32-bit addressing, with or without `rep`).
pub(super) fn is_real_string(i: &Instruction) -> bool {
    use Mnemonic::*;
    matches!(
        i.mnemonic(),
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
    ) && (0..i.op_count()).any(|n| {
        matches!(
            i.op_kind(n),
            OpKind::MemorySegSI
                | OpKind::MemoryESDI
                | OpKind::MemorySegDI
                | OpKind::MemorySegESI
                | OpKind::MemoryESEDI
                | OpKind::MemorySegEDI
        )
    })
}

/// `rep`/`repe`/`repne` with a real-mode string instruction.
pub(super) fn is_real_rep_string(i: &Instruction) -> bool {
    (i.has_rep_prefix() || i.has_repne_prefix()) && !i.has_lock_prefix() && is_real_string(i)
}

/// Whether a real-mode instruction is a memory/register operand acceptable for indirect branch/call.
fn real_ind_ok(i: &Instruction) -> bool {
    match i.op0_kind() {
        OpKind::Register => matches!(i.op0_register().size(), 2 | 4),
        OpKind::Memory => !i.has_lock_prefix(),
        _ => false,
    }
}

/// How `i` ends a real-mode block (`None`: stays inside the block; `Some(Err(()))`: unsupported
/// control flow).
pub(super) fn end_of(i: &Instruction) -> Option<Result<End, ()>> {
    use Mnemonic::*;
    match i.mnemonic() {
        Int if i.code() == Code::Int_imm8 => return Some(Ok(End::JmpInd)),
        Int3 if i.code() == Code::Int3 => return Some(Ok(End::JmpInd)),
        Into if i.code() == Code::Into => return Some(Ok(End::JmpInd)),
        _ => {}
    }
    match i.flow_control() {
        FlowControl::Next => None,
        FlowControl::ConditionalBranch if is_real_loop(i) => Some(Ok(End::Jcc)),
        FlowControl::ConditionalBranch
            if matches!(i.op0_kind(), OpKind::NearBranch16 | OpKind::NearBranch32)
                && is_jcc_or_jmp(i.mnemonic()) =>
        {
            Some(Ok(End::Jcc))
        }
        FlowControl::UnconditionalBranch
            if i.mnemonic() == Jmp
                && matches!(
                    i.op0_kind(),
                    OpKind::NearBranch16
                        | OpKind::NearBranch32
                        | OpKind::FarBranch16
                        | OpKind::FarBranch32
                ) =>
        {
            Some(Ok(End::Jmp))
        }
        FlowControl::IndirectBranch
            if i.mnemonic() == Jmp
                && (real_ind_ok(i)
                    || (matches!(i.code(), Code::Jmp_m1616 | Code::Jmp_m1632)
                        && !i.has_lock_prefix())) =>
        {
            Some(Ok(End::JmpInd))
        }
        FlowControl::Call
            if i.mnemonic() == Call
                && matches!(
                    i.op0_kind(),
                    OpKind::NearBranch16
                        | OpKind::NearBranch32
                        | OpKind::FarBranch16
                        | OpKind::FarBranch32
                ) =>
        {
            Some(Ok(End::Call))
        }
        FlowControl::IndirectCall
            if i.mnemonic() == Call
                && (real_ind_ok(i)
                    || (matches!(i.code(), Code::Call_m1616 | Code::Call_m1632)
                        && !i.has_lock_prefix())) =>
        {
            Some(Ok(End::CallInd))
        }
        FlowControl::Return
            if matches!(
                i.code(),
                Code::Retnw
                    | Code::Retnw_imm16
                    | Code::Retnd
                    | Code::Retnd_imm16
                    | Code::Retfw
                    | Code::Retfw_imm16
                    | Code::Retfd
                    | Code::Retfd_imm16
                    | Code::Iretw
                    | Code::Iretd
            ) =>
        {
            Some(Ok(End::Ret))
        }
        _ => Some(Err(())),
    }
}

/// Real-mode traps that leave via `EXIT_TRAP` (only exceptions/unlowered traps; `int`, `int3`,
/// `into`, `hlt`, `ins*`, `outs*` are lowered directly).
pub(super) fn is_trap(i: &Instruction) -> bool {
    use Mnemonic::*;
    matches!(i.mnemonic(), Ud2 | Bound | Int1)
}

/// Why an instruction inside a real-mode block can't be lowered (`None`: lowered).
pub(super) fn refused(i: &Instruction) -> Option<&'static str> {
    use Mnemonic::*;
    if i.has_lock_prefix() && !supported(&bare(i)) {
        return Some("unsupported lock");
    }
    if is_real_string(i) {
        return None;
    }
    match i.mnemonic() {
        In | Out | Insb | Insw | Insd | Outsb | Outsw | Outsd | Cli | Sti | Hlt | Pushf
        | Pushfd | Popf | Popfd | Pusha | Popa | Pushad | Popad | Lds | Les | Lfs | Lgs | Lss
        | Lea | Smsw | Aam | Aad | Salc => return None,
        Xlatb if !(i.has_rep_prefix() || i.has_repne_prefix()) => return None,
        Enter if matches!(i.code(), Code::Enterw_imm16_imm8 | Code::Enterd_imm16_imm8) => {
            return None;
        }
        Leave if matches!(i.code(), Code::Leavew | Code::Leaved) => return None,
        Push | Pop
            if matches!(i.stack_pointer_increment().abs(), 2 | 4)
                && i.op_count() == 1
                && !i.has_lock_prefix() =>
        {
            return None;
        }
        Maskmovq | Maskmovdqu => return Some("maskmov through a segment"),
        _ => {}
    }
    if supported(&bare(i)) {
        return None;
    }
    Some(tcfn::unsupported(i))
}

/// Whether `front_real` lowers `i` (used by `tc`'s allowlist and refusal reporting).
pub fn real_lowers(i: &Instruction) -> bool {
    if is_real_rep_string(i) {
        return true;
    }
    match end_of(i) {
        Some(end) => end.is_ok(),
        None => refused(i).is_none(),
    }
}

/// Flags read/written by real-mode instructions where iced's tables differ from our lowering.
pub(super) fn flag_use(i: &Instruction) -> Option<(u32, u32)> {
    use Mnemonic::*;
    match i.mnemonic() {
        Int | Int3 | Into => Some((TRACKED, TRACKED)),
        Iret | Iretd => Some((TRACKED, 0)),
        Hlt => Some((TRACKED, TRACKED)),
        Salc => Some((RflagsBits::CF, 0)),
        _ => None,
    }
}

impl Fe<'_> {
    /// Real-mode linear address for a memory operand: `(seg << 4) + offset`.
    pub(super) fn real_ea(&mut self, i: &Instruction) -> V {
        let off = self.real_offset(i);
        let seg = self.get_sreg(i.memory_segment());
        let base = self.binc(Bin::Shl, seg, 4);
        self.bin(Bin::Add, base, off)
    }

    /// Real-mode offset within the operand's segment (16-bit wrapping by default, or 32-bit
    /// under a `67h` address-size override).
    pub(super) fn real_offset(&mut self, i: &Instruction) -> V {
        if is_addr32(i) {
            let mut a = match self.patched.get(&self.f.ip_of(i)).map(|p| p.disp) {
                Some((o, n @ (1 | 4))) => {
                    let at = self.c(self.f.real_code_at(i, o));
                    self.load(n, n == 1, at)
                }
                _ => self.c(i.memory_displacement32()),
            };
            if i.memory_base() != Register::None {
                let b = self.reg32(i.memory_base());
                a = if self.const_of(a) == Some(0) {
                    b
                } else {
                    self.bin(Bin::Add, b, a)
                };
            }
            if i.memory_index() != Register::None {
                let x = self.reg32(i.memory_index());
                let s = match i.memory_index_scale() {
                    1 => x,
                    n => self.binc(Bin::Shl, x, n.trailing_zeros()),
                };
                a = self.bin(Bin::Add, a, s);
            }
            return a;
        }
        let mut a = match self.patched.get(&self.f.ip_of(i)).map(|p| p.disp) {
            Some((o, n @ (1 | 2))) => {
                let at = self.c(self.f.real_code_at(i, o));
                self.load(n, n == 1, at)
            }
            _ => self.c(i.memory_displacement32() & 0xffff),
        };
        for r in [i.memory_base(), i.memory_index()] {
            if r != Register::None {
                let x = self.get_reg(r);
                a = self.bin(Bin::Add, a, x);
            }
        }
        self.binc(Bin::And, a, 0xffff)
    }

    /// Push `size` bytes (2 or 4) onto the real-mode 16-bit `SS:SP` stack.
    fn real_push(&mut self, size: u8, v: V) {
        let sp = self.get_reg(Register::SP);
        let new_sp = self.binc(Bin::Sub, sp, size as u32);
        let new_sp = self.binc(Bin::And, new_sp, 0xffff);
        let ss = self.get_sreg(Register::SS);
        let base = self.binc(Bin::Shl, ss, 4);
        let a = self.bin(Bin::Add, base, new_sp);
        self.store(size, a, v);
        self.set_reg(Register::SP, new_sp);
    }

    /// Pop `size` bytes (2 or 4) from the real-mode 16-bit `SS:SP` stack.
    fn real_pop(&mut self, size: u8) -> V {
        let sp = self.get_reg(Register::SP);
        let ss = self.get_sreg(Register::SS);
        let base = self.binc(Bin::Shl, ss, 4);
        let a = self.bin(Bin::Add, base, sp);
        let v = self.load(size, false, a);
        let new_sp = self.binc(Bin::Add, sp, size as u32);
        let new_sp = self.binc(Bin::And, new_sp, 0xffff);
        self.set_reg(Register::SP, new_sp);
        v
    }

    /// One iteration of a real-mode string instruction (`movs`/`stos`/`lods`/`cmps`/`scas`).
    fn real_string_step(&mut self, i: &Instruction) {
        use Mnemonic::*;
        let m = i.mnemonic();
        let size = string_size(i);
        let addr32 = is_string_addr32(i);
        let f = self.old_flags();
        let df = self.binc(Bin::And, f, DF);
        let down = self.c(0u32.wrapping_sub(size as u32));
        let up = self.c(size as u32);
        let d = self.emit(Op::Select(df, down, up));
        let acc = match size {
            1 => Register::AL,
            2 => Register::AX,
            _ => Register::EAX,
        };
        let (src_reg, dst_reg) = if addr32 {
            (Register::ESI, Register::EDI)
        } else {
            (Register::SI, Register::DI)
        };
        let (src, dst) = (
            matches!(
                m,
                Movsb | Movsw | Movsd | Lodsb | Lodsw | Lodsd | Cmpsb | Cmpsw | Cmpsd
            ),
            matches!(
                m,
                Movsb
                    | Movsw
                    | Movsd
                    | Stosb
                    | Stosw
                    | Stosd
                    | Cmpsb
                    | Cmpsw
                    | Cmpsd
                    | Scasb
                    | Scasw
                    | Scasd
            ),
        );
        let src_off = if src { self.get_reg(src_reg) } else { 0 };
        let dst_off = if dst { self.get_reg(dst_reg) } else { 0 };
        let from = if src {
            let seg = self.get_sreg(i.memory_segment());
            let base = self.binc(Bin::Shl, seg, 4);
            self.bin(Bin::Add, base, src_off)
        } else {
            0
        };
        let to = if dst {
            let seg = self.get_sreg(Register::ES);
            let base = self.binc(Bin::Shl, seg, 4);
            self.bin(Bin::Add, base, dst_off)
        } else {
            0
        };
        match m {
            Movsb | Movsw | Movsd => {
                let v = self.load(size, false, from);
                self.store(size, to, v);
            }
            Stosb | Stosw | Stosd => {
                let v = self.get_reg(acc);
                self.store(size, to, v);
            }
            Lodsb | Lodsw | Lodsd => {
                let v = self.load(size, false, from);
                self.set_reg(acc, v);
            }
            _ => {
                let a = if src {
                    self.load(size, false, from)
                } else {
                    self.get_reg(acc)
                };
                let b = self.load(size, false, to);
                let r = self.bin(Bin::Sub, a, b);
                let r = if size == 4 {
                    r
                } else {
                    self.binc(Bin::And, r, mask_of(size))
                };
                self.set_pending(Pending {
                    kind: Fk::Sub,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
        }
        if src {
            let v = self.bin(Bin::Add, src_off, d);
            self.set_reg(src_reg, v);
        }
        if dst {
            let v = self.bin(Bin::Add, dst_off, d);
            self.set_reg(dst_reg, v);
        }
    }

    /// Lower a real-mode body instruction if its semantics differ from flat 32-bit mode.
    pub(super) fn real(&mut self, i: &Instruction) -> bool {
        use Mnemonic::*;
        if is_real_string(i) {
            self.real_string_step(i);
            return true;
        }
        match i.mnemonic() {
            In => {
                let port = if i.op1_kind() == OpKind::Immediate8 {
                    self.read(i, 1, 1, None)
                } else {
                    self.get_reg(Register::DX)
                };
                let size = i.op0_register().size() as u8;
                let bits = self.c(8 * size as u32);
                let v = self.call_dos(IN, port, bits);
                let v = self.mask(v, size);
                self.set_reg(i.op0_register(), v);
            }
            Out => {
                let port = if i.op0_kind() == OpKind::Immediate8 {
                    self.read(i, 0, 1, None)
                } else {
                    self.get_reg(Register::DX)
                };
                let v = self.get_reg(i.op1_register());
                let id = match i.op1_register().size() {
                    1 => OUT8,
                    2 => OUT16,
                    _ => OUT32,
                };
                self.call_dos(id, port, v);
            }
            Insb | Insw | Insd | Outsb | Outsw | Outsd => {
                let how = self.string_port(i);
                let (how, zero) = (self.c(how), self.c(0));
                self.call_dos(STR_IO, how, zero);
            }
            Cli => {
                let (ip, zero) = (self.c(self.f.ip_of(i)), self.c(0));
                self.ask_dos(CLI, ip, zero);
            }
            Sti => {
                let zero = self.c(0);
                self.ask_dos(STI, zero, zero);
            }
            Hlt => {
                let (next, zero) = (self.c(self.f.next_of(i)), self.c(0));
                self.call_dos(REAL_HLT, next, zero);
            }
            Push => {
                let n = i.stack_pointer_increment().unsigned_abs() as u8;
                let v =
                    if i.op0_kind() == OpKind::Register && i.op0_register().is_segment_register() {
                        self.get_sreg(i.op0_register())
                    } else {
                        let addr = (i.op0_kind() == OpKind::Memory).then(|| self.ea(i));
                        self.read(i, 0, n, addr)
                    };
                self.real_push(n, v);
            }
            Pop => {
                let n = i.stack_pointer_increment().unsigned_abs() as u8;
                let v = self.real_pop(n);
                if i.op0_kind() == OpKind::Register {
                    let r = i.op0_register();
                    if r.is_segment_register() {
                        self.set_sreg(r, v);
                    } else {
                        self.set_reg(r, v);
                    }
                } else {
                    // Pop to memory computes EA after incrementing SP.
                    let a = self.ea(i);
                    self.store(n, a, v);
                }
            }
            Pusha => {
                let sp = self.get_reg(Register::SP);
                for r in PUSHAW {
                    let v = if r == Register::SP {
                        sp
                    } else {
                        self.get_reg(r)
                    };
                    self.real_push(2, v);
                }
            }
            Popa => {
                for r in PUSHAW.into_iter().rev() {
                    let v = self.real_pop(2);
                    if r != Register::SP {
                        self.set_reg(r, v);
                    }
                }
            }
            Pushad => {
                let esp = self.reg32(Register::ESP);
                for r in PUSHAD {
                    let v = if r == Register::ESP {
                        esp
                    } else {
                        self.reg32(r)
                    };
                    self.real_push(4, v);
                }
            }
            Popad => {
                for r in PUSHAD.into_iter().rev() {
                    let v = self.real_pop(4);
                    if r != Register::ESP {
                        self.set_reg32(r, v);
                    }
                }
            }
            Pushf | Pushfd => {
                let f = self.cur_flags();
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
                let zero = self.c(0);
                let on = self.ask_dos(IF_BIT, zero, zero);
                let rest = self.binc(Bin::And, f, !0x200);
                let v = self.bin(Bin::Or, rest, on);
                let v = self.binc(Bin::Or, v, 2);
                self.real_push(if i.mnemonic() == Pushf { 2 } else { 4 }, v);
            }
            Popf | Popfd => {
                let short = i.mnemonic() == Popf;
                let v = self.real_pop(if short { 2 } else { 4 });
                let ip = self.c(self.f.ip_of(i));
                self.ask_dos(SET_IF, v, ip);
                let v = if short {
                    let old = self.cur_flags();
                    let high = self.binc(Bin::And, old, 0xffff_0000);
                    self.bin(Bin::Or, high, v)
                } else {
                    v
                };
                self.flags = Some(v);
                self.pending = None;
                self.applied = false;
            }
            Enter => {
                let op_sz = if i.code() == Code::Enterd_imm16_imm8 {
                    4u8
                } else {
                    2u8
                };
                let alloc = self.read(i, 0, 2, None);
                let level = i.immediate8_2nd() as u32 % 32;
                let old_bp = if op_sz == 4 {
                    self.reg32(Register::EBP)
                } else {
                    self.get_reg(Register::BP)
                };
                self.real_push(op_sz, old_bp);
                let frame = self.get_reg(Register::SP);
                if level > 0 {
                    let ss = self.get_sreg(Register::SS);
                    let base = self.binc(Bin::Shl, ss, 4);
                    let mut bp_cur = old_bp;
                    for _ in 1..level {
                        bp_cur = self.binc(Bin::Sub, bp_cur, op_sz as u32);
                        bp_cur = self.binc(Bin::And, bp_cur, 0xffff);
                        let from = self.bin(Bin::Add, base, bp_cur);
                        let v = self.load(op_sz, false, from);
                        self.real_push(op_sz, v);
                    }
                    self.real_push(op_sz, frame);
                }
                if op_sz == 4 {
                    self.set_reg32(Register::EBP, frame);
                } else {
                    self.set_reg(Register::BP, frame);
                }
                let sp = self.get_reg(Register::SP);
                let sp = self.bin(Bin::Sub, sp, alloc);
                let sp = self.binc(Bin::And, sp, 0xffff);
                self.set_reg(Register::SP, sp);
            }
            Leave => {
                let op_sz = if i.code() == Code::Leaved { 4u8 } else { 2u8 };
                let bp = self.get_reg(Register::BP);
                self.set_reg(Register::SP, bp);
                let old_bp = self.real_pop(op_sz);
                if op_sz == 4 {
                    self.set_reg32(Register::EBP, old_bp);
                } else {
                    self.set_reg(Register::BP, old_bp);
                }
            }
            Lds | Les | Lfs | Lgs | Lss => {
                let a = self.ea(i);
                let sz = i.op0_register().size() as u8;
                let off = self.load(sz, false, a);
                let sel_a = self.binc(Bin::Add, a, sz as u32);
                let sel = self.load(2, false, sel_a);
                let seg = match i.mnemonic() {
                    Lds => Register::DS,
                    Les => Register::ES,
                    Lfs => Register::FS,
                    Lgs => Register::GS,
                    Lss => Register::SS,
                    _ => unreachable!(),
                };
                self.set_sreg(seg, sel);
                self.set_reg(i.op0_register(), off);
            }
            Lea => {
                let v = self.real_offset(i);
                self.set_reg(i.op0_register(), v);
            }
            Xlatb => {
                let al = self.get_reg(Register::AL);
                let short = i.memory_base() == Register::BX;
                let b = self.get_reg(if short { Register::BX } else { Register::EBX });
                let off = self.bin(Bin::Add, b, al);
                let off = if short {
                    self.binc(Bin::And, off, 0xffff)
                } else {
                    off
                };
                let seg = self.get_sreg(i.memory_segment());
                let base = self.binc(Bin::Shl, seg, 4);
                let a = self.bin(Bin::Add, base, off);
                let v = self.load(1, false, a);
                self.set_reg(Register::AL, v);
            }
            Smsw => {
                // Real mode: PE bit (bit 0) clear -> 0x0032 (MP, ET, NE set).
                let v = self.c(0x0032);
                if i.op0_kind() == OpKind::Memory {
                    let a = self.ea(i);
                    self.store(2, a, v);
                } else {
                    self.set_reg(i.op0_register(), v);
                }
            }
            Aam => {
                const AF: u32 = 1 << 4;
                let d = self.read(i, 0, 1, None);
                if self.const_of(d) == Some(0) {
                    let (bad, y) = (self.c(1), self.c(0));
                    let state = self.state(TRACKED, false);
                    self.emit(Op::DivError {
                        bad,
                        y,
                        op: 1,
                        at: i.ip16() as u32,
                        next: i.next_ip16() as u32,
                        state,
                    });
                    self.after_divide_error(bad);
                    return true;
                }
                let eax = self.reg32(Register::EAX);
                let al = self.binc(Bin::And, eax, 0xff);
                if let Some(k) = self.const_of(d) {
                    let magic = 65536u32.checked_div(k).unwrap_or(0).wrapping_add(1);
                    let p = self.binc(Bin::Mul, al, magic);
                    let q = self.binc(Bin::ShrU, p, 16);
                    let qd = self.binc(Bin::Mul, q, k);
                    let r = self.bin(Bin::Sub, al, qd);
                    let hi = self.binc(Bin::Shl, q, 8);
                    let ax = self.bin(Bin::Or, hi, r);
                    self.set_reg(Register::AX, ax);
                    let old = self.old_flags();
                    let f = self.binc(Bin::And, old, !AF);
                    self.flags = Some(f);
                    self.set_pending(Pending {
                        kind: Fk::Logic,
                        size: 1,
                        a: r,
                        b: r,
                        r,
                        keep_cf: false,
                        c: 0,
                        n: 0,
                    });
                } else {
                    // Patched AAM base (#2982): check for 0 -> INT 0 (#3157), else divide.
                    let bad = self.emit(Op::Eqz(d));
                    let state = self.state(TRACKED, false);
                    self.emit(Op::DivError {
                        bad,
                        y: d,
                        op: 1,
                        at: i.ip16() as u32,
                        next: i.next_ip16() as u32,
                        state,
                    });
                    let zero = self.c(0);
                    let q = self.emit(Op::Div {
                        signed: false,
                        part: DivPart::Quot,
                        hi: zero,
                        lo: al,
                        d,
                    });
                    let r = self.emit(Op::Div {
                        signed: false,
                        part: DivPart::Rem,
                        hi: zero,
                        lo: al,
                        d,
                    });
                    let hi = self.binc(Bin::Shl, q, 8);
                    let ax = self.bin(Bin::Or, hi, r);
                    self.set_reg(Register::AX, ax);
                    let old = self.old_flags();
                    let f = self.binc(Bin::And, old, !AF);
                    self.flags = Some(f);
                    self.set_pending(Pending {
                        kind: Fk::Logic,
                        size: 1,
                        a: r,
                        b: r,
                        r,
                        keep_cf: false,
                        c: 0,
                        n: 0,
                    });
                    self.after_divide_error(bad);
                }
            }
            Aad => {
                const AF: u32 = 1 << 4;
                let d = self.read(i, 0, 1, None);
                let eax = self.reg32(Register::EAX);
                let al = self.binc(Bin::And, eax, 0xff);
                let s = self.binc(Bin::ShrU, eax, 8);
                let ah = self.binc(Bin::And, s, 0xff);
                let p = self.bin(Bin::Mul, ah, d);
                let v = self.bin(Bin::Add, al, p);
                let v = self.binc(Bin::And, v, 0xff);
                self.set_reg(Register::AX, v);
                let old = self.old_flags();
                let f = self.binc(Bin::And, old, !AF);
                self.flags = Some(f);
                self.set_pending(Pending {
                    kind: Fk::Logic,
                    size: 1,
                    a: v,
                    b: v,
                    r: v,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
            Salc => {
                let cf = self.cond(ConditionCode::b);
                let zero = self.c(0);
                let ff = self.c(0xff);
                let v = self.emit(Op::Select(cf, ff, zero));
                self.set_reg(Register::AL, v);
            }
            _ => return false,
        }
        true
    }

    /// Block termination in real mode: intra-function branches stay in LLVM IR; calls, returns,
    /// far transfers, and software interrupts update `CS`/`SS:SP` and exit to `tcir_real::enter`
    /// with full flags (including `DF`).
    pub(super) fn terminate_real(&mut self, end: End, last: Option<&Instruction>, n: u32) {
        let frame = self.frame;
        if let End::Gap(pc, next) = end {
            let t = self.c(pc);
            let x = self.exit(EXIT_TRAP, pc, n, t, frame, next);
            self.emit(Op::Br(Target::Out(x)));
            return;
        }
        let Some(i) = last.filter(|_| !matches!(end, End::Stop(_))) else {
            let (pc, at) = match (end, last) {
                (End::Stop(pc), Some(l)) => (pc, self.f.ip_of(l)),
                (End::Stop(pc), None) => (pc, pc),
                _ => (0, 0),
            };
            if self.f.block_of(pc, frame).is_some_and(|b| b != self.bi) {
                let t = self.target(pc, frame, EXIT_NEXT, at, n);
                self.emit(Op::Br(t));
                return;
            }
            let t = self.c(pc);
            let x = self.exit_reading(TRACKED, false, EXIT_NEXT, at, n, t, frame, 0);
            self.emit(Op::Br(Target::Out(x)));
            return;
        };
        let at = self.f.ip_of(i);
        let next_lin = self.f.next_of(i);
        match end {
            End::Jcc => {
                let c = if matches!(i.mnemonic(), Mnemonic::Jecxz | Mnemonic::Jcxz) {
                    let r = real_counter(i);
                    let cnt = self.get_reg(r);
                    self.emit(Op::Eqz(cnt))
                } else if is_real_loop(i) {
                    let count = real_counter(i);
                    let cnt = self.get_reg(count);
                    let cnt = self.binc(Bin::Sub, cnt, 1);
                    let cnt = self.mask(cnt, count.size() as u8);
                    self.set_reg(count, cnt);
                    let zero = self.c(0);
                    let go = self.bin(Bin::Ne, cnt, zero);
                    match i.mnemonic() {
                        Mnemonic::Loope | Mnemonic::Loopne => {
                            let zf = self.cond(if i.mnemonic() == Mnemonic::Loope {
                                ConditionCode::e
                            } else {
                                ConditionCode::ne
                            });
                            self.bin(Bin::And, go, zf)
                        }
                        _ => go,
                    }
                } else {
                    self.cond(i.condition_code())
                };
                let taken_pc = self.f.near_of(i);
                let taken = self.target(taken_pc, frame, EXIT_JUMP, at, n);
                self.emit(Op::BrIf(c, taken));
                let fall = self.target(next_lin, frame, EXIT_NEXT, at, n);
                self.emit(Op::Br(fall));
            }
            End::Jmp => match i.op0_kind() {
                OpKind::FarBranch16 | OpKind::FarBranch32 => {
                    let sel = i.far_branch_selector() as u32;
                    let off = if i.op0_kind() == OpKind::FarBranch16 {
                        i.far_branch16() as u32
                    } else {
                        i.far_branch32() & 0xffff
                    };
                    let sel_v = self.c(sel);
                    self.set_sreg(Register::CS, sel_v);
                    let target = self.c((sel << 4) + off);
                    let x = self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                    self.emit(Op::Br(Target::Out(x)));
                }
                _ => {
                    let t = self.f.near_of(i);
                    let tg = self.target(t, frame, EXIT_JUMP, at, n);
                    self.emit(Op::Br(tg));
                }
            },
            End::JmpInd => {
                match i.mnemonic() {
                    Mnemonic::Int => {
                        let vec = self.read(i, 0, 1, None);
                        let next16 = self.c(i.next_ip16() as u32);
                        let dst = self.call_dos(INT, vec, next16);
                        let x = self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, dst, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    Mnemonic::Int3 => {
                        let vec = self.c(3);
                        let next16 = self.c(i.next_ip16() as u32);
                        let dst = self.call_dos(INT, vec, next16);
                        let x = self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, dst, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    Mnemonic::Into => {
                        let of = self.cond(ConditionCode::o);
                        let no_of = self.emit(Op::Eqz(of));
                        let fall = self.target(next_lin, frame, EXIT_NEXT, at, n);
                        self.emit(Op::BrIf(no_of, fall));
                        let vec = self.c(4);
                        let next16 = self.c(i.next_ip16() as u32);
                        let dst = self.call_dos(INT, vec, next16);
                        let x = self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, dst, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    _ if matches!(i.code(), Code::Jmp_m1616 | Code::Jmp_m1632) => {
                        let a = self.ea(i);
                        let sz = if i.code() == Code::Jmp_m1632 { 4 } else { 2 };
                        let off = self.load(sz, false, a);
                        let off16 = self.binc(Bin::And, off, 0xffff);
                        let sel_a = self.binc(Bin::Add, a, sz as u32);
                        let sel = self.load(2, false, sel_a);
                        self.set_sreg(Register::CS, sel);
                        let base = self.binc(Bin::Shl, sel, 4);
                        let target = self.bin(Bin::Add, base, off16);
                        let x =
                            self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    _ => {
                        // Near indirect jump (`jmp r/m16` or `jmp r/m32`).
                        let off = if i.op0_kind() == OpKind::Register {
                            self.get_reg(i.op0_register())
                        } else {
                            let a = self.ea(i);
                            let sz = if i.code() == Code::Jmp_rm32 { 4 } else { 2 };
                            self.load(sz, false, a)
                        };
                        let off16 = self.binc(Bin::And, off, 0xffff);
                        let cs = self.get_sreg(Register::CS);
                        let base = self.binc(Bin::Shl, cs, 4);
                        let target = self.bin(Bin::Add, base, off16);
                        let known = self.f.jumps.get(&at).cloned().unwrap_or_default();
                        for pc in known {
                            let want = self.c(pc);
                            let same = self.bin(Bin::Eq, target, want);
                            let tg = self.target(pc, frame, EXIT_JUMP, at, n);
                            self.emit(Op::BrIf(same, tg));
                        }
                        let x =
                            self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                }
            }
            End::Call | End::CallInd => {
                match i.op0_kind() {
                    OpKind::FarBranch16 | OpKind::FarBranch32 => {
                        let sz = if i.op0_kind() == OpKind::FarBranch32 {
                            4
                        } else {
                            2
                        };
                        let cs = self.get_sreg(Register::CS);
                        self.real_push(sz, cs);
                        let ret_ip = self.c(i.next_ip16() as u32);
                        self.real_push(sz, ret_ip);
                        let sel = i.far_branch_selector() as u32;
                        let off = if i.op0_kind() == OpKind::FarBranch16 {
                            i.far_branch16() as u32
                        } else {
                            i.far_branch32() & 0xffff
                        };
                        let sel_v = self.c(sel);
                        self.set_sreg(Register::CS, sel_v);
                        let target = self.c((sel << 4) + off);
                        let x =
                            self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    OpKind::NearBranch16 | OpKind::NearBranch32 => {
                        let sz = if i.op0_kind() == OpKind::NearBranch32 {
                            4
                        } else {
                            2
                        };
                        let ret_ip = self.c(i.next_ip16() as u32);
                        self.real_push(sz, ret_ip);
                        let target = self.c(self.f.near_of(i));
                        let x =
                            self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    _ if matches!(i.code(), Code::Call_m1616 | Code::Call_m1632) => {
                        let a = self.ea(i);
                        let sz = if i.code() == Code::Call_m1632 { 4 } else { 2 };
                        let off = self.load(sz, false, a);
                        let off16 = self.binc(Bin::And, off, 0xffff);
                        let sel_a = self.binc(Bin::Add, a, sz as u32);
                        let sel = self.load(2, false, sel_a);
                        let cs = self.get_sreg(Register::CS);
                        self.real_push(sz, cs);
                        let ret_ip = self.c(i.next_ip16() as u32);
                        self.real_push(sz, ret_ip);
                        self.set_sreg(Register::CS, sel);
                        let base = self.binc(Bin::Shl, sel, 4);
                        let target = self.bin(Bin::Add, base, off16);
                        let x =
                            self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                    _ => {
                        // Near indirect call (`call r/m16` or `call r/m32`).
                        let sz = if i.code() == Code::Call_rm32 { 4 } else { 2 };
                        let off = if i.op0_kind() == OpKind::Register {
                            self.get_reg(i.op0_register())
                        } else {
                            let a = self.ea(i);
                            self.load(sz, false, a)
                        };
                        let off16 = self.binc(Bin::And, off, 0xffff);
                        let ret_ip = self.c(i.next_ip16() as u32);
                        self.real_push(sz, ret_ip);
                        let cs = self.get_sreg(Register::CS);
                        let base = self.binc(Bin::Shl, cs, 4);
                        let target = self.bin(Bin::Add, base, off16);
                        let x =
                            self.exit_reading(TRACKED, false, EXIT_JUMP, at, n, target, frame, 0);
                        self.emit(Op::Br(Target::Out(x)));
                    }
                }
            }
            End::Ret => {
                use Code::*;
                let target = match i.code() {
                    Retnw | Retnw_imm16 | Retnd | Retnd_imm16 => {
                        let sz = if matches!(i.code(), Retnd | Retnd_imm16) {
                            4
                        } else {
                            2
                        };
                        let ip = self.real_pop(sz);
                        if i.op_count() == 1 {
                            let imm = self.read(i, 0, 2, None);
                            let sp = self.get_reg(Register::SP);
                            let sp = self.bin(Bin::Add, sp, imm);
                            let sp = self.binc(Bin::And, sp, 0xffff);
                            self.set_reg(Register::SP, sp);
                        }
                        let ip16 = self.binc(Bin::And, ip, 0xffff);
                        let cs = self.get_sreg(Register::CS);
                        let base = self.binc(Bin::Shl, cs, 4);
                        self.bin(Bin::Add, base, ip16)
                    }
                    Retfw | Retfw_imm16 | Retfd | Retfd_imm16 => {
                        let sz = if matches!(i.code(), Retfd | Retfd_imm16) {
                            4
                        } else {
                            2
                        };
                        let ip = self.real_pop(sz);
                        let cs = self.real_pop(sz);
                        let cs16 = self.binc(Bin::And, cs, 0xffff);
                        if i.op_count() == 1 {
                            let imm = self.read(i, 0, 2, None);
                            let sp = self.get_reg(Register::SP);
                            let sp = self.bin(Bin::Add, sp, imm);
                            let sp = self.binc(Bin::And, sp, 0xffff);
                            self.set_reg(Register::SP, sp);
                        }
                        self.set_sreg(Register::CS, cs16);
                        let ip16 = self.binc(Bin::And, ip, 0xffff);
                        let base = self.binc(Bin::Shl, cs16, 4);
                        self.bin(Bin::Add, base, ip16)
                    }
                    Iretw | Iretd => {
                        let sz = if i.code() == Iretd { 4 } else { 2 };
                        let ip = self.real_pop(sz);
                        let cs = self.real_pop(sz);
                        let fl = self.real_pop(sz);
                        let cs16 = self.binc(Bin::And, cs, 0xffff);
                        self.set_sreg(Register::CS, cs16);
                        let at_v = self.c(at);
                        self.ask_dos(SET_IF, fl, at_v);
                        let fl = if sz == 2 {
                            let old = self.cur_flags();
                            let high = self.binc(Bin::And, old, 0xffff_0000);
                            self.bin(Bin::Or, high, fl)
                        } else {
                            fl
                        };
                        self.flags = Some(fl);
                        self.pending = None;
                        self.applied = false;
                        let ip16 = self.binc(Bin::And, ip, 0xffff);
                        let base = self.binc(Bin::Shl, cs16, 4);
                        self.bin(Bin::Add, base, ip16)
                    }
                    _ => unreachable!("real End::Ret code {:?}", i.code()),
                };
                let x = self.exit_reading(TRACKED, false, EXIT_RET, at, n, target, frame, 0);
                self.emit(Op::Br(Target::Out(x)));
            }
            End::Rep => {
                let count_reg = if is_string_addr32(i) {
                    Register::ECX
                } else {
                    Register::CX
                };
                let cnt = self.get_reg(count_reg);
                let z = self.emit(Op::Eqz(cnt));
                let done = self.target(next_lin, frame, EXIT_NEXT, at, n);
                self.emit(Op::BrIf(z, done));
                self.real_string_step(i);
                let c = self.binc(Bin::Sub, cnt, 1);
                let c = self.mask(c, count_reg.size() as u8);
                self.set_reg(count_reg, c);
                if is_cmps_scas(i.mnemonic()) && !self.f.count {
                    let p = self.pending.take().expect("cmps and scas set flags");
                    let zero = self.c(0);
                    let same = self.bin(Bin::Eq, p.r, zero);
                    let on = if i.has_repe_prefix() {
                        same
                    } else {
                        self.emit(Op::Eqz(same))
                    };
                    let more = self.bin(Bin::Ne, c, zero);
                    let go = self.bin(Bin::And, on, more);
                    let again = self.target(at, frame, EXIT_JUMP, at, n);
                    self.emit(Op::BrIf(go, again));
                    self.set_pending(p);
                    let done = self.target(next_lin, frame, EXIT_NEXT, at, n);
                    self.emit(Op::Br(done));
                } else {
                    if is_cmps_scas(i.mnemonic()) {
                        let f = self.cur_flags();
                        let zf = self.binc(Bin::And, f, ZF);
                        let stop = if i.has_repe_prefix() {
                            self.emit(Op::Eqz(zf))
                        } else {
                            zf
                        };
                        let done = self.target(next_lin, frame, EXIT_NEXT, at, n);
                        self.emit(Op::BrIf(stop, done));
                    }
                    let again = self.target(at, frame, EXIT_JUMP, at, n);
                    self.emit(Op::Br(again));
                }
            }
            End::Stop(_) | End::Gap(_, _) | End::RepBulk(_) | End::RepLoop => {}
        }
    }
}

/// Serve a requested interrupt at each real-mode loop head, matching `front_dos::poll_loop_heads`.
pub(super) fn poll_loop_heads(f: &Formed, rf: &RealForm, r: &mut Region) {
    for bi in 0..f.blocks.len() {
        let pc = f.blocks[bi].pc;
        if !rf.is_due(pc) || f.blocks[bi].end == End::RepLoop {
            continue;
        }
        let edge = |to: usize, args: [V; NP]| {
            Target::Block(Edge {
                to: to as B,
                args,
                count: 0,
                poll: None,
            })
        };
        let params: [V; NP] = std::array::from_fn(|k| k as V);
        let param_ops = || (0..NP as u32).map(Op::Param);
        let body = r.blocks.len();
        let ops = std::mem::take(&mut r.blocks[bi].ops);
        r.blocks.push(Block { pc, ops });
        let mut ops: Vec<Op> = param_ops().collect();
        let zero = ops.len() as V;
        ops.push(Op::Const(0));
        ops.push(Op::Dos {
            id: SERVE,
            a: zero,
            b: zero,
            state: Some(Box::new(params)),
        });
        let first = ops.len();
        ops.extend((0..NP as u32).map(|k| Op::LoadState(param_off(k))));
        ops.push(Op::Br(edge(
            body,
            std::array::from_fn(|k| (first + k) as V),
        )));
        r.blocks.push(Block { pc, ops });
        let mut ops: Vec<Op> = param_ops().collect();
        let due = ops.len() as V;
        ops.push(Op::DosDue);
        ops.push(Op::BrIf(due, edge(body + 1, params)));
        ops.push(Op::Br(edge(body, params)));
        r.blocks[bi].ops = ops;
    }
}
