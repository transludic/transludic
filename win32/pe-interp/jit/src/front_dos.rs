//! Flat DOS programs (LE images under a DOS extender) in tc's IR mode: what a 32-bit Windows
//! function doesn't have, lowered as tc's Rust mode translates it (tc codegen mod.rs, func.rs,
//! misc.rs and string.rs where they ask `is_flat_dos`). `Formed::dos` turns it on; without it
//! nothing here runs.
//!
//! - es, fs and gs operands add the base of the selector in the register (`Op::SegBase`,
//!   runtime::dos), and so do all string operands. ds operands do where the function loads ds
//!   (`DosForm::ds_moves`): its base is 0 at every function's entry. cs and ss are flat: a
//!   stack whose selector has a base is addressed by a linear esp (`stack_switch`).
//! - int, in, out, ins, outs, cli, sti and the interrupt flag in pushf(d) and popf(d) are the
//!   runtime's (`Op::Dos`).
//! - A loop's head serves a requested interrupt (`poll_loop_heads`): a program that waits for
//!   its timer tick in a loop with no call would otherwise wait for ever.
//! - The flags pass through calls and returns both ways: callees return their result in the
//!   carry flag, and iretd leaves the flags of the handler's code (the runtime restores the
//!   interrupted ones).
//! - Far returns and far calls pop and push a selector, which is otherwise ignored.

use super::*;
use runtime::tcir_dos::*;

/// `Formed::dos`.
#[derive(Default)]
pub struct DosForm {
    /// The function loads ds, so its ds operands add ds's base (tc func.rs loads_ds).
    ds_moves: bool,
    /// The blocks that serve a requested interrupt before they run: tc's loop heads.
    due: HashSet<u32>,
}

impl DosForm {
    pub(super) fn new(ds_moves: bool) -> Self {
        DosForm {
            ds_moves,
            due: HashSet::new(),
        }
    }

    pub(super) fn is_due(&self, pc: u32) -> bool {
        self.due.contains(&pc)
    }
}

impl Formed {
    /// A flat DOS function's loop heads: a requested interrupt is served before each.
    pub fn with_due(mut self, heads: HashSet<u32>) -> Self {
        if let Some(d) = &mut self.dos {
            d.due = heads;
        }
        self
    }
}

/// Whether `i` loads ds (tc func.rs loads_ds).
pub fn loads_ds(i: &Instruction) -> bool {
    i.mnemonic() == Mnemonic::Lds
        || matches!(i.mnemonic(), Mnemonic::Mov | Mnemonic::Pop)
            && i.op_count() >= 1
            && i.op0_kind() == OpKind::Register
            && i.op0_register() == Register::DS
}

/// Whether tc asks for a test of `i`'s mnemonic before a flat DOS module's function with it is
/// lowered (tc tcir.rs tc_supported_dos): what `supported` says of the instruction a Windows
/// module has too, a block's end included (its jumps, calls and near returns are never asked
/// about, there or here); otherwise whether it is lowered here, inside a block or as one of
/// the ends only a flat DOS module has (a far return, iretd, `call m16:32`).
pub fn dos_lowers(i: &Instruction) -> bool {
    match end_of(i, |_| None) {
        Some(end) => end.is_ok(),
        None if i.code() != Code::Int_imm8 && tcfn::end_of(&bare(i)).is_some() => {
            supported(&bare(i))
        }
        None => refused(i).is_none(),
    }
}

/// `i` with its memory operand made a plain `[ebx]`: what is left to ask `supported` once the
/// address is `ea`'s here.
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

/// The traps of a flat DOS module: the exceptions and privileged stops of `tcfn::is_trap`,
/// without int n, ins and outs, which are lowered.
pub(super) fn is_trap(i: &Instruction) -> bool {
    use Mnemonic::*;
    tcfn::is_trap(i)
        && !matches!(
            i.mnemonic(),
            Int | Insb | Insw | Insd | Outsb | Outsw | Outsd
        )
}

/// How `i` ends a block, as `tcfn::end_of` (`other`) says for a Windows module.
pub(super) fn end_of(
    i: &Instruction,
    other: impl Fn(&Instruction) -> Option<Result<End, ()>>,
) -> Option<Result<End, ()>> {
    use Code::*;
    match i.code() {
        Int_imm8 => None,
        Retfd | Retfd_imm16 | Retfw | Retfw_imm16 | Iretd => Some(Ok(End::Ret)),
        Call_m1632 => Some(Ok(End::CallInd)),
        // `ret` with a 66h prefix pops a word.
        Retnw | Retnw_imm16 => Some(Err(())),
        _ => other(&bare(i)),
    }
}

/// The system instruction `i` is, as an index of runtime's `STOPS`: the compiled code stops
/// there with a report.
fn stop_of(i: &Instruction) -> Option<u32> {
    use Mnemonic::*;
    let system = |n| {
        let r = i.op_register(n);
        i.op_kind(n) == OpKind::Register && (r.is_cr() || r.is_dr() || r.is_tr())
    };
    let name = match i.mnemonic() {
        Mov if system(0) || system(1) => return Some(0),
        Clts => "clts",
        Invd => "invd",
        Wbinvd => "wbinvd",
        Invlpg => "invlpg",
        Lgdt => "lgdt",
        Lidt => "lidt",
        Lldt => "lldt",
        Lmsw => "lmsw",
        Ltr => "ltr",
        Sgdt => "sgdt",
        Sidt => "sidt",
        Sldt => "sldt",
        Str => "str",
        _ => return None,
    };
    STOPS.iter().position(|s| s.0 == name).map(|n| n as u32)
}

/// Why an instruction inside a block can't be lowered.
pub(super) fn refused(i: &Instruction) -> Option<&'static str> {
    use Code::*;
    use Mnemonic::*;
    let string = |n| {
        matches!(
            i.op_kind(n),
            OpKind::MemorySegSI | OpKind::MemoryESDI | OpKind::MemorySegDI
        )
    };
    match i.mnemonic() {
        Insb | Insw | Insd | Outsb | Outsw | Outsd | Lar | Lsl => return None,
        Smsw if i.op0_kind() == OpKind::Memory => return None,
        _ if stop_of(i).is_some() => return None,
        Maskmovq | Maskmovdqu => return Some("maskmov through a segment"),
        _ if (0..i.op_count()).any(string) => return Some("16-bit string addressing"),
        Push if i.stack_pointer_increment() == -2 => return None,
        Pop if i.stack_pointer_increment() == 2 => return None,
        Pusha | Popa => return None,
        Xlatb if !(i.has_rep_prefix() || i.has_repne_prefix()) => return None,
        _ => {}
    }
    if matches!(i.code(), Int_imm8 | Pushfw | Popfw | Lea_r16_m)
        || tcfn::is_rep_bulk(&bare(i))
        || supported(&bare(i))
    {
        return None;
    }
    Some(tcfn::unsupported(i))
}

/// The flags an instruction reads and writes, where iced's answer isn't the lowering's: int's
/// handler sees and may change them all; iretd is an exit with the flags as they are.
pub(super) fn flag_use(i: &Instruction) -> Option<(u32, u32)> {
    match i.code() {
        Code::Int_imm8 => Some((TRACKED, TRACKED)),
        Code::Iretd => Some((TRACKED, 0)),
        _ => None,
    }
}

/// pushaw's order, first pushed first.
const PUSHAW: [Register; 8] = [
    Register::AX,
    Register::CX,
    Register::DX,
    Register::BX,
    Register::SP,
    Register::BP,
    Register::SI,
    Register::DI,
];

/// The addressing size of a memory operand is 16 bits.
fn short_address(i: &Instruction) -> bool {
    let (b, x) = (i.memory_base(), i.memory_index());
    b.size() == 2
        || x.size() == 2
        || b == Register::None && x == Register::None && i.memory_displ_size() == 2
}

impl Fe<'_> {
    /// Lower `i` if a flat DOS module's differs from a Windows one's (whose lowering, `lower`,
    /// takes its operands' addresses from `dos_ea` here).
    pub(super) fn dos(&mut self, i: &Instruction) -> bool {
        use Mnemonic::*;
        let plain = bare(i);
        if let Some(n) = stop_of(i) {
            let (at, func) = (self.c(i.ip32()), self.c(self.f.pc));
            self.call_dos(STOP + n, at, func);
            return true;
        }
        if tcfn::is_rep_bulk(&plain) {
            self.rep_bulk(i);
            return true;
        }
        if is_string(&plain) {
            self.string_step(i);
            return true;
        }
        match i.mnemonic() {
            Int => {
                // Its handler returns here whatever eip it was given: it is a call in Rust
                // mode too (runtime::dos::int).
                let n = self.read(i, 0, 1, None);
                let next = self.c(i.next_ip32());
                self.call_dos(INT, n, next);
            }
            In => {
                let port = self.port(i, 1);
                let size = i.op0_register().size() as u8;
                let bits = self.c(8 * size as u32);
                let v = self.call_dos(IN, port, bits);
                let v = self.mask(v, size);
                self.set_reg(i.op0_register(), v);
            }
            Out => {
                let port = self.port(i, 0);
                let v = self.get_reg(i.op1_register());
                let id = match i.op1_register().size() {
                    1 => OUT8,
                    2 => OUT16,
                    _ => OUT32,
                };
                self.call_dos(id, port, v);
            }
            Lar | Lsl => self.descriptor(i),
            // smsw to memory: CR0's low word, 16 bits whatever the operand size (Intel SDM
            // vol. 2B SMSW). The program runs in protected mode under its extender: PE, MP, ET
            // and NE set, EM and TS clear, as tc's Rust mode has it (tc codegen misc.rs).
            Smsw if i.op0_kind() == OpKind::Memory => {
                let a = self.ea(i);
                let v = self.c(0x0033);
                self.store(2, a, v);
            }
            Insb | Insw | Insd | Outsb | Outsw | Outsd => {
                let how = self.string_port(i);
                let (how, zero) = (self.c(how), self.c(0));
                self.call_dos(STR_IO, how, zero);
            }
            Cli => {
                let (ip, zero) = (self.c(i.ip32()), self.c(0));
                self.ask_dos(CLI, ip, zero);
            }
            Sti => {
                let zero = self.c(0);
                self.ask_dos(STI, zero, zero);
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
                self.push(if i.mnemonic() == Pushf { 2 } else { 4 }, v);
            }
            Popf | Popfd => {
                let short = i.mnemonic() == Popf;
                let v = self.pop(if short { 2 } else { 4 });
                let ip = self.c(i.ip32());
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
            Push if i.stack_pointer_increment() == -2 => {
                let v = match i.op0_kind() {
                    OpKind::Register if i.op0_register().is_segment_register() => {
                        self.get_sreg(i.op0_register())
                    }
                    OpKind::Memory => {
                        let a = self.ea(i);
                        self.load(2, false, a)
                    }
                    _ => self.read(i, 0, 2, None),
                };
                self.push(2, v);
            }
            Pop if i.stack_pointer_increment() == 2 => {
                let v = self.pop(2);
                match i.op0_kind() {
                    OpKind::Memory => {
                        // Addressed with esp already incremented (Intel SDM vol. 2B POP).
                        let a = self.ea(i);
                        self.store(2, a, v);
                    }
                    _ if i.op0_register().is_segment_register() => {
                        self.set_sreg(i.op0_register(), v)
                    }
                    _ => self.set_reg(i.op0_register(), v),
                }
            }
            // pushaw: ax, cx, dx, bx, the sp it started with, bp, si, di (Intel SDM vol. 2B
            // PUSHA/PUSHAD), on esp.
            Pusha => {
                let sp = self.get_reg(Register::SP);
                for r in PUSHAW {
                    let v = if r == Register::SP {
                        sp
                    } else {
                        self.get_reg(r)
                    };
                    self.push(2, v);
                }
            }
            // The reverse; sp's word is skipped, the registers' upper halves stay.
            Popa => {
                for r in PUSHAW.into_iter().rev() {
                    let v = self.pop(2);
                    if r != Register::SP {
                        self.set_reg(r, v);
                    }
                }
            }
            Lea if short_address(i) || i.op0_register().size() == 2 => {
                let v = self.dos_offset(i);
                self.set_reg(i.op0_register(), v);
            }
            Xlatb => {
                // seg:[ebx + al], or seg:[bx + al] with 16-bit addressing (Intel SDM vol. 2B
                // XLAT).
                let al = self.get_reg(Register::AL);
                let short = i.memory_base() == Register::BX;
                let b = self.get_reg(if short { Register::BX } else { Register::EBX });
                let a = self.bin(Bin::Add, b, al);
                let a = if short {
                    self.binc(Bin::And, a, 0xffff)
                } else {
                    a
                };
                let a = self.based(a, i.memory_segment());
                let v = self.load(1, false, a);
                self.set_reg(Register::AL, v);
            }
            Mov if self.stack_switch(i) => {
                let sp = self.reg32(i.op1_register());
                let base = self.selector_base(Register::SS);
                let sp = self.bin(Bin::Add, sp, base);
                self.set_reg32(Register::ESP, sp);
            }
            Lss if i.op0_register() == Register::ESP => {
                let a = self.ea(i);
                let off = self.load(4, false, a);
                let at = self.binc(Bin::Add, a, 4);
                let sel = self.load(2, false, at);
                self.set_sreg(Register::SS, sel);
                let base = self.emit(Op::SegBase(sel));
                let sp = self.bin(Bin::Add, off, base);
                self.set_reg32(Register::ESP, sp);
            }
            _ => return false,
        }
        true
    }

    /// `mov esp, reg` right after `mov ss, x`: esp becomes linear, the offset plus the new
    /// ss's base, since the stack is addressed flat (tc mod.rs, AudioLib's SetStack).
    fn stack_switch(&self, i: &Instruction) -> bool {
        let from = self.f.blocks[self.bi].from;
        i.op0_kind() == OpKind::Register
            && i.op0_register() == Register::ESP
            && i.op1_kind() == OpKind::Register
            && self
                .f
                .instrs
                .get(from..from + self.n as usize)
                .and_then(|before| before.last())
                .is_some_and(|p| {
                    p.mnemonic() == Mnemonic::Mov
                        && p.op0_kind() == OpKind::Register
                        && p.op0_register() == Register::SS
                        && p.next_ip32() == i.ip32()
                })
    }

    /// A runtime operation that may read and change the whole CPU: the state goes there and is
    /// read back.
    fn call_dos(&mut self, id: u32, a: V, b: V) -> V {
        let state = Some(Box::new(self.state(TRACKED)));
        let v = self.emit(Op::Dos { id, a, b, state });
        self.reload();
        v
    }

    /// One that only reads or writes the interrupt flag.
    fn ask_dos(&mut self, id: u32, a: V, b: V) -> V {
        self.emit(Op::Dos {
            id,
            a,
            b,
            state: None,
        })
    }

    /// in's and out's port, operand `n`: an immediate byte or dx.
    fn port(&mut self, i: &Instruction, n: u32) -> V {
        if i.op_kind(n) == OpKind::Immediate8 {
            self.read(i, n, 1, None)
        } else {
            self.get_reg(Register::DX)
        }
    }

    /// STR_IO's operand for `i`.
    fn string_port(&self, i: &Instruction) -> u32 {
        let short = (0..i.op_count())
            .any(|n| matches!(i.op_kind(n), OpKind::MemorySegSI | OpKind::MemoryESDI));
        let seg = match i.memory_segment() {
            Register::ES => 0,
            Register::CS => 1,
            Register::SS => 2,
            Register::FS => 4,
            Register::GS => 5,
            _ => 3,
        };
        let on = |c: bool, bit: u32| if c { bit } else { 0 };
        on(
            matches!(
                i.mnemonic(),
                Mnemonic::Outsb | Mnemonic::Outsw | Mnemonic::Outsd
            ),
            STR_OUT,
        ) | on(
            matches!(i.mnemonic(), Mnemonic::Insd | Mnemonic::Outsd),
            STR_DWORD,
        ) | on(
            matches!(i.mnemonic(), Mnemonic::Insw | Mnemonic::Outsw),
            STR_WORD,
        ) | on(i.has_rep_prefix() || i.has_repne_prefix(), STR_REP)
            | on(short, STR_ADDR16)
            | seg << STR_SEG
    }

    /// lar and lsl (Intel SDM vol. 2A): the selector is the source's low word; ZF set and the
    /// destination loaded where it has a descriptor, else ZF clear and the destination kept.
    /// The other flags stay.
    fn descriptor(&mut self, i: &Instruction) {
        let sel = match i.op1_kind() {
            OpKind::Memory => {
                let a = self.ea(i);
                self.load(2, false, a)
            }
            _ => {
                let v = self.reg32(i.op1_register().full_register32());
                self.binc(Bin::And, v, 0xffff)
            }
        };
        let zero = self.c(0);
        let rights = self.ask_dos(LAR, sel, zero);
        let v = if i.mnemonic() == Mnemonic::Lar {
            rights
        } else {
            self.ask_dos(LSL, sel, zero)
        };
        let none = self.emit(Op::Eqz(rights));
        let (to, size) = (i.op0_register(), i.op0_register().size() as u8);
        let v = self.mask(v, size);
        let old = self.get_reg(to);
        let v = self.emit(Op::Select(none, old, v));
        self.set_reg(to, v);
        let f = self.cur_flags();
        let f = self.binc(Bin::And, f, !ZF);
        let some = self.emit(Op::Eqz(none));
        let z = self.binc(Bin::Shl, some, 6);
        self.flags = Some(self.bin(Bin::Or, f, z));
        self.pending = None;
        self.applied = false;
    }

    fn push(&mut self, size: u8, v: V) {
        let esp = self.reg32(Register::ESP);
        let sp = self.binc(Bin::Sub, esp, size as u32);
        self.store(size, sp, v);
        self.set_reg32(Register::ESP, sp);
    }

    fn pop(&mut self, size: u8) -> V {
        let esp = self.reg32(Register::ESP);
        let v = self.load(size, false, esp);
        let sp = self.binc(Bin::Add, esp, size as u32);
        self.set_reg32(Register::ESP, sp);
        v
    }

    fn selector_base(&mut self, seg: Register) -> V {
        let sel = self.get_sreg(seg);
        self.emit(Op::SegBase(sel))
    }

    /// Offset `a` in segment `seg` as a linear address.
    fn based(&mut self, a: V, seg: Register) -> V {
        let moves = match seg {
            Register::ES | Register::FS | Register::GS => true,
            Register::DS => self.f.dos.as_ref().is_some_and(|d| d.ds_moves),
            _ => false,
        };
        if !moves {
            return a;
        }
        let base = self.selector_base(seg);
        self.bin(Bin::Add, a, base)
    }

    /// `ea` in a flat DOS module.
    pub(super) fn dos_ea(&mut self, i: &Instruction) -> V {
        let a = self.dos_offset(i);
        self.based(a, i.memory_segment())
    }

    /// An operand's offset in its segment: `ea_offset`, or with 16-bit addressing the sum
    /// modulo 64K (Intel SDM vol. 1, 3.7.5; vol. 2A, table 2-1).
    fn dos_offset(&mut self, i: &Instruction) -> V {
        if !short_address(i) {
            return self.ea_offset(i);
        }
        let mut a = match self.patched.get(&i.ip32()).map(|p| p.disp) {
            Some((o, n @ (1 | 2))) => {
                let at = self.c(i.ip32().wrapping_add(o as u32));
                self.load(n, n == 1, at)
            }
            _ => self.c(i.memory_displacement32()),
        };
        for r in [i.memory_base(), i.memory_index()] {
            if r != Register::None {
                let x = self.get_reg(r);
                a = self.bin(Bin::Add, a, x);
            }
        }
        self.binc(Bin::And, a, 0xffff)
    }

    /// A string instruction's linear source and destination for offsets esi and edi: the
    /// segment's base (ds or an override) and es's, whatever the function loads, as Rust mode
    /// (runtime Context::addr).
    pub(super) fn string_at(
        &mut self,
        i: &Instruction,
        esi: V,
        edi: V,
        src: bool,
        dst: bool,
    ) -> (V, V) {
        if self.f.dos.is_none() {
            return (esi, edi);
        }
        let mut at = |on: bool, a: V, seg: Register| {
            if !on {
                return a;
            }
            let base = self.selector_base(seg);
            self.bin(Bin::Add, a, base)
        };
        (at(src, esi, i.memory_segment()), at(dst, edi, Register::ES))
    }

    /// `call m16:32`: the target's offset, read before cs is pushed (as a dword, Intel SDM vol.
    /// 2A CALL); the call itself pushes the return offset. The selector is ignored.
    pub(super) fn far_call(&mut self, i: &Instruction) -> V {
        let a = self.ea(i);
        let t = self.load(4, false, a);
        let cs = self.get_sreg(Register::CS);
        self.push(4, cs);
        t
    }

    /// A far return or iretd at a block's end: its offset, the stack popped of it, the selector
    /// (ignored) and iretd's flags (the runtime, which called the handler, restores those). None
    /// for a near return.
    pub(super) fn far_ret(&mut self, i: &Instruction) -> Option<V> {
        use Code::*;
        let (size, pops) = match i.code() {
            Retfd => (4, 8),
            Retfd_imm16 => (4, 8 + i.immediate16() as u32),
            Retfw => (2, 4),
            Retfw_imm16 => (2, 4 + i.immediate16() as u32),
            Iretd => (4, 12),
            _ => return None,
        };
        let esp = self.reg32(Register::ESP);
        let t = self.load(size, false, esp);
        let sp = self.binc(Bin::Add, esp, pops);
        self.set_reg32(Register::ESP, sp);
        Some(t)
    }
}

/// Make each loop head of `f` serve a requested interrupt before its code, as Rust mode does
/// there (tc func.rs, runtime::interrupt::serve). The head keeps its number and becomes the
/// test alone; its code moves to a new block, which the block that serves goes on to with the
/// state read back.
pub(super) fn poll_loop_heads(f: &Formed, d: &DosForm, r: &mut Region) {
    for bi in 0..f.blocks.len() {
        let pc = f.blocks[bi].pc;
        if !d.is_due(pc) {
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
