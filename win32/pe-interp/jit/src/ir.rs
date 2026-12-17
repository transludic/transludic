//! The block IR and the x86 front end (JIT spike).
//!
//! One guest basic block becomes one straight-line list of `Op`s in SSA form: every op defines
//! at most one value (its own index), once, and there are no phis because a block has no joins.
//! Guest registers and flags are read from the CPU state struct (`LoadState`) on first use and
//! written back (`StoreState`) at every exit and before every fallback, so the state is fully
//! materialised at each edge (faults, the interpreter, translated code and other threads see an
//! ordinary `Context`). Inside the block the front end forwards stores to later loads of the same
//! address and computes flags lazily: an op records how its flags would be computed, a later
//! flag writer simply replaces the record (the dead flags are never computed), and a reader or
//! an exit materialises it. A `jcc` after `cmp`/`sub`/`test` uses the operands directly.
//!
//! Instructions the front end doesn't lower become `Fallback(k)`: a call to the interpreter's
//! own single-instruction step for the block's instruction `k`, so every block is coverable.

use iced_x86::{ConditionCode, FlowControl, Instruction, Mnemonic, OpKind, Register};

/// An SSA value: the index of the op that defines it.
pub type V = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Shl,
    ShrU,
    ShrS,
    Eq,
    Ne,
    LtU,
    LtS,
    LeU,
    LeS,
    GtU,
    GtS,
    GeU,
    GeS,
}

/// How a block exit leaves: `kind` (EXIT_NEXT: interpret on at `pc`; EXIT_JUMP: the jump at
/// `at` goes to `pc`), the instructions run (`count`), and the next guest pc as a value.
#[derive(Clone, Copy, Debug)]
pub struct Exit {
    pub kind: u32,
    pub at: u32,
    pub count: u32,
    pub pc: V,
}

pub const EXIT_NEXT: u32 = 0;
pub const EXIT_JUMP: u32 = 1;
/// A fallback instruction changed control flow (the host keeps its Flow).
pub const EXIT_FLOW: u32 = 2;

#[derive(Clone, Debug)]
pub enum Op {
    Const(u32),
    /// The 32-bit word of the state struct at this offset.
    LoadState(u32),
    StoreState(u32, V),
    Bin(Bin, V, V),
    Eqz(V),
    Popcnt(V),
    /// c ? a : b
    Select(V, V, V),
    /// Guest memory at a guest address, 1, 2 or 4 bytes.
    Load {
        size: u8,
        signed: bool,
        addr: V,
    },
    Store {
        size: u8,
        addr: V,
        val: V,
    },
    /// The interpreter steps instruction k (state is in the struct before and after); if it
    /// changed control flow, the host has written the exit and the block returns.
    Fallback(u32),
    ExitIf(V, Exit),
    Exit(Exit),
}

// ---- The state struct: Regs' first eight words (eax ecx edx ebx esi edi esp ebp, as
// runtime::Regs lays them out, so on the web it can be the Context's own), then flags and the
// exit's fields.
pub const S_FLAGS: u32 = 52;
pub const S_KIND: u32 = 56;
pub const S_AT: u32 = 60;
pub const S_COUNT: u32 = 64;
pub const STATE_SIZE: u32 = 128;

/// iced's 32-bit register (EAX..EDI, encoding order) -> its word in the state struct.
fn state_off(r32: Register) -> Option<u32> {
    Some(match r32 {
        Register::EAX => 0,
        Register::ECX => 4,
        Register::EDX => 8,
        Register::EBX => 12,
        Register::ESI => 16,
        Register::EDI => 20,
        Register::ESP => 24,
        Register::EBP => 28,
        _ => return None,
    })
}

fn gpr_index(r32: Register) -> usize {
    (state_off(r32).unwrap() / 4) as usize
}

const CF: u32 = 1;
const PF: u32 = 1 << 2;
const ZF: u32 = 1 << 6;
const SF: u32 = 1 << 7;
const OF: u32 = 1 << 11;

/// A basic block as decoded for the JIT: its instructions (the last may be a jcc/jmp, which
/// the IR lowers as its exits), and its code bytes' length.
pub struct Decoded {
    pub pc: u32,
    pub instrs: Vec<Instruction>,
    pub len: u32,
}

pub const MAX_INSTRS: usize = 64;

/// Straight-line code from `pc`: instructions that fall through, plus a final direct jcc or
/// jmp. Stops before anything else (call, ret, indirect jumps, loop/jecxz: the interpreter runs
/// those), before an invalid instruction, and before a translated block's start.
pub fn decode_block(
    pc: u32,
    read: impl Fn(u32) -> [u8; 15],
    stop: impl Fn(u32) -> bool,
) -> Decoded {
    let mut instrs = Vec::new();
    let mut at = pc;
    while instrs.len() < MAX_INSTRS {
        if at != pc && stop(at) {
            break;
        }
        let bytes = read(at);
        let mut d =
            iced_x86::Decoder::with_ip(32, &bytes, at as u64, iced_x86::DecoderOptions::NONE);
        let i = d.decode();
        if i.is_invalid() {
            break;
        }
        match i.flow_control() {
            FlowControl::Next => {
                at = i.next_ip32();
                instrs.push(i);
            }
            FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch
                if i.op0_kind() == OpKind::NearBranch32 && is_jcc_or_jmp(i.mnemonic()) =>
            {
                at = i.next_ip32();
                instrs.push(i);
                break;
            }
            _ => break,
        }
    }
    Decoded {
        pc,
        len: at.wrapping_sub(pc),
        instrs,
    }
}

fn is_jcc_or_jmp(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Jmp | Jo | Jno | Jb | Jae | Je | Jne | Jbe | Ja | Js | Jns | Jp | Jnp | Jl | Jge | Jle | Jg
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fk {
    Add,
    Sub,
    Logic,
}

/// A flag computation not yet done: the op, its operand size, operands and (masked) result.
#[derive(Clone, Copy)]
struct Pending {
    kind: Fk,
    size: u8,
    a: V,
    b: V,
    r: V,
    /// inc/dec: CF keeps its old value.
    keep_cf: bool,
}

/// An address as an affine form: a root value plus a constant (alias analysis for forwarding).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Aff {
    root: V,
    off: u32,
}

pub struct Lowered {
    pub ops: Vec<Op>,
    pub lowered: u32,
    pub fallbacks: u32,
}

struct Fe {
    ops: Vec<Op>,
    regs: [Option<V>; 8],
    dirty: [bool; 8],
    flags: Option<V>,
    flags_dirty: bool,
    pending: Option<Pending>,
    /// Affine form of values that are root + constant.
    aff: std::collections::HashMap<V, Aff>,
    /// Stores still valid for forwarding: address, size, value stored.
    mem: Vec<(Aff, u8, V)>,
}

impl Fe {
    fn emit(&mut self, op: Op) -> V {
        self.ops.push(op);
        (self.ops.len() - 1) as V
    }
    fn c(&mut self, v: u32) -> V {
        self.emit(Op::Const(v))
    }
    fn const_of(&self, v: V) -> Option<u32> {
        match self.ops[v as usize] {
            Op::Const(c) => Some(c),
            _ => None,
        }
    }
    fn aff(&self, v: V) -> Aff {
        self.aff.get(&v).copied().unwrap_or(Aff { root: v, off: 0 })
    }
    fn bin(&mut self, op: Bin, a: V, b: V) -> V {
        // Fold constants and keep affine forms (addresses, esp).
        match (op, self.const_of(a), self.const_of(b)) {
            (Bin::Add, Some(x), Some(y)) => return self.c(x.wrapping_add(y)),
            (Bin::Add, _, Some(0)) | (Bin::Sub, _, Some(0)) => return a,
            _ => {}
        }
        let r = self.emit(Op::Bin(op, a, b));
        let k = match (op, self.const_of(b)) {
            (Bin::Add, Some(y)) => Some(y),
            (Bin::Sub, Some(y)) => Some(y.wrapping_neg()),
            _ => None,
        };
        if let Some(k) = k {
            let f = self.aff(a);
            self.aff.insert(
                r,
                Aff {
                    root: f.root,
                    off: f.off.wrapping_add(k),
                },
            );
        }
        r
    }
    fn binc(&mut self, op: Bin, a: V, k: u32) -> V {
        let k = self.c(k);
        self.bin(op, a, k)
    }

    fn reg32(&mut self, r32: Register) -> V {
        let i = gpr_index(r32);
        if let Some(v) = self.regs[i] {
            return v;
        }
        let v = self.emit(Op::LoadState(state_off(r32).unwrap()));
        self.regs[i] = Some(v);
        v
    }
    fn set_reg32(&mut self, r32: Register, v: V) {
        let i = gpr_index(r32);
        self.regs[i] = Some(v);
        self.dirty[i] = true;
    }
    fn get_reg(&mut self, r: Register) -> V {
        let full = self.reg32(r.full_register32());
        match r.size() {
            4 => full,
            2 => self.binc(Bin::And, full, 0xffff),
            _ if is_high_byte(r) => {
                let s = self.binc(Bin::ShrU, full, 8);
                self.binc(Bin::And, s, 0xff)
            }
            _ => self.binc(Bin::And, full, 0xff),
        }
    }
    fn set_reg(&mut self, r: Register, v: V) {
        let r32 = r.full_register32();
        let v = match r.size() {
            4 => v,
            2 => {
                let full = self.reg32(r32);
                let hi = self.binc(Bin::And, full, 0xffff_0000);
                let lo = self.binc(Bin::And, v, 0xffff);
                self.bin(Bin::Or, hi, lo)
            }
            _ if is_high_byte(r) => {
                let full = self.reg32(r32);
                let keep = self.binc(Bin::And, full, !0xff00);
                let lo = self.binc(Bin::And, v, 0xff);
                let sh = self.binc(Bin::Shl, lo, 8);
                self.bin(Bin::Or, keep, sh)
            }
            _ => {
                let full = self.reg32(r32);
                let keep = self.binc(Bin::And, full, !0xff);
                let lo = self.binc(Bin::And, v, 0xff);
                self.bin(Bin::Or, keep, lo)
            }
        };
        self.set_reg32(r32, v);
    }

    fn flags(&mut self) -> V {
        if let Some(f) = self.flags {
            return f;
        }
        let f = self.emit(Op::LoadState(S_FLAGS));
        self.flags = Some(f);
        f
    }

    /// The pending flag computation, done (CF PF ZF SF OF; the model has no AF).
    fn materialise(&mut self) {
        let Some(p) = self.pending.take() else {
            return;
        };
        let sb = 1u32 << (p.size * 8 - 1);
        let zero = self.c(0);
        let zf = self.bin(Bin::Eq, p.r, zero);
        let sbv = self.c(sb);
        let s = self.bin(Bin::And, p.r, sbv);
        let sf = self.bin(Bin::Ne, s, zero);
        let lo = self.binc(Bin::And, p.r, 0xff);
        let pc = self.emit(Op::Popcnt(lo));
        let podd = self.binc(Bin::And, pc, 1);
        let pf = self.emit(Op::Eqz(podd));
        let (cf, of) = match p.kind {
            Fk::Logic => (None, None),
            Fk::Add => {
                let cf = self.bin(Bin::LtU, p.r, p.a);
                let nb = self.binc(Bin::Xor, p.b, u32::MAX);
                let x1 = self.bin(Bin::Xor, p.a, nb);
                let x2 = self.bin(Bin::Xor, p.a, p.r);
                let x = self.bin(Bin::And, x1, x2);
                let o = self.bin(Bin::And, x, sbv);
                (Some(cf), Some(self.bin(Bin::Ne, o, zero)))
            }
            Fk::Sub => {
                let cf = self.bin(Bin::LtU, p.a, p.b);
                let x1 = self.bin(Bin::Xor, p.a, p.b);
                let x2 = self.bin(Bin::Xor, p.a, p.r);
                let x = self.bin(Bin::And, x1, x2);
                let o = self.bin(Bin::And, x, sbv);
                (Some(cf), Some(self.bin(Bin::Ne, o, zero)))
            }
        };
        let mut bits = zf;
        bits = self.binc(Bin::Shl, bits, 6);
        let s7 = self.binc(Bin::Shl, sf, 7);
        bits = self.bin(Bin::Or, bits, s7);
        let p2 = self.binc(Bin::Shl, pf, 2);
        bits = self.bin(Bin::Or, bits, p2);
        if let Some(of) = of {
            let o = self.binc(Bin::Shl, of, 11);
            bits = self.bin(Bin::Or, bits, o);
        }
        let mut mask = PF | ZF | SF | OF;
        if !p.keep_cf {
            mask |= CF;
            if let Some(cf) = cf {
                bits = self.bin(Bin::Or, bits, cf);
            }
        }
        let old = self.flags();
        let kept = self.binc(Bin::And, old, !mask);
        let f = self.bin(Bin::Or, kept, bits);
        self.flags = Some(f);
        self.flags_dirty = true;
    }

    /// Write everything back to the state struct (an exit, or before a fallback).
    fn flush(&mut self) {
        self.materialise();
        for i in 0..8 {
            if self.dirty[i] {
                let v = self.regs[i].unwrap();
                self.emit(Op::StoreState(i as u32 * 4, v));
                self.dirty[i] = false;
            }
        }
        if self.flags_dirty {
            let f = self.flags.unwrap();
            self.emit(Op::StoreState(S_FLAGS, f));
            self.flags_dirty = false;
        }
    }

    // ---- Memory operands.

    fn ea(&mut self, i: &Instruction) -> V {
        let mut a = self.c(i.memory_displacement32());
        if i.memory_base() != Register::None {
            let b = self.reg32(i.memory_base());
            a = if self.const_of(a) == Some(0) {
                b
            } else {
                let d = a;
                self.bin(Bin::Add, b, d)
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
        a
    }

    fn load(&mut self, size: u8, signed: bool, addr: V) -> V {
        let f = self.aff(addr);
        if !signed && let Some(&(_, _, v)) = self.mem.iter().find(|(a, s, _)| *a == f && *s == size)
        {
            return if size == 4 {
                v
            } else {
                self.binc(Bin::And, v, if size == 1 { 0xff } else { 0xffff })
            };
        }
        self.emit(Op::Load { size, signed, addr })
    }

    fn store(&mut self, size: u8, addr: V, val: V) {
        let f = self.aff(addr);
        // Drop what this store may overlap: other roots (unknown), overlapping ranges.
        self.mem.retain(|(a, s, _)| {
            a.root == f.root && {
                let (x0, x1) = (a.off as i32 as i64, a.off as i32 as i64 + *s as i64);
                let (y0, y1) = (f.off as i32 as i64, f.off as i32 as i64 + size as i64);
                x1 <= y0 || y1 <= x0
            }
        });
        self.mem.push((f, size, val));
        self.emit(Op::Store { size, addr, val });
    }

    // ---- Operands.

    fn read(&mut self, i: &Instruction, n: u32, size: u8, addr: Option<V>) -> V {
        match i.op_kind(n) {
            OpKind::Register => self.get_reg(i.op_register(n)),
            OpKind::Memory => self.load(size, false, addr.unwrap()),
            OpKind::Immediate8 => self.c(i.immediate8() as u32),
            OpKind::Immediate16 => self.c(i.immediate16() as u32),
            OpKind::Immediate32 => self.c(i.immediate32()),
            OpKind::Immediate8to16 => self.c(i.immediate8to16() as u16 as u32),
            OpKind::Immediate8to32 => {
                let v = i.immediate8to32() as u32;
                self.c(v & mask_of(size))
            }
            k => unreachable!("operand kind {k:?} (supported() admits it)"),
        }
    }

    fn write(&mut self, i: &Instruction, n: u32, size: u8, addr: Option<V>, v: V) {
        match i.op_kind(n) {
            OpKind::Register => self.set_reg(i.op_register(n), v),
            OpKind::Memory => self.store(size, addr.unwrap(), v),
            k => unreachable!("destination kind {k:?}"),
        }
    }

    // ---- Conditions.

    fn cond(&mut self, cc: ConditionCode) -> V {
        use ConditionCode as C;
        if let Some(p) = self.pending {
            let sh = 32 - p.size as u32 * 8;
            let sext = |fe: &mut Fe, v: V| {
                if sh == 0 {
                    v
                } else {
                    let l = fe.binc(Bin::Shl, v, sh);
                    fe.binc(Bin::ShrS, l, sh)
                }
            };
            let zero = self.c(0);
            match (p.kind, cc) {
                (Fk::Sub, C::e) if !p.keep_cf => return self.bin(Bin::Eq, p.a, p.b),
                (Fk::Sub, C::ne) if !p.keep_cf => return self.bin(Bin::Ne, p.a, p.b),
                (Fk::Sub, C::b) if !p.keep_cf => return self.bin(Bin::LtU, p.a, p.b),
                (Fk::Sub, C::ae) if !p.keep_cf => return self.bin(Bin::GeU, p.a, p.b),
                (Fk::Sub, C::be) if !p.keep_cf => return self.bin(Bin::LeU, p.a, p.b),
                (Fk::Sub, C::a) if !p.keep_cf => return self.bin(Bin::GtU, p.a, p.b),
                (Fk::Sub, C::l | C::ge | C::le | C::g) if !p.keep_cf => {
                    let (a, b) = (sext(self, p.a), sext(self, p.b));
                    let op = match cc {
                        C::l => Bin::LtS,
                        C::ge => Bin::GeS,
                        C::le => Bin::LeS,
                        _ => Bin::GtS,
                    };
                    return self.bin(op, a, b);
                }
                (_, C::e) => return self.bin(Bin::Eq, p.r, zero),
                (_, C::ne) => return self.bin(Bin::Ne, p.r, zero),
                (_, C::s | C::ns) => {
                    let r = sext(self, p.r);
                    return self.bin(if cc == C::s { Bin::LtS } else { Bin::GeS }, r, zero);
                }
                (Fk::Logic, C::l | C::ge | C::le | C::g) => {
                    // OF = 0: l is SF, le is ZF or SF.
                    let r = sext(self, p.r);
                    let op = match cc {
                        C::l => Bin::LtS,
                        C::ge => Bin::GeS,
                        C::le => Bin::LeS,
                        _ => Bin::GtS,
                    };
                    return self.bin(op, r, zero);
                }
                _ => {}
            }
        }
        self.materialise();
        let f = self.flags();
        let bit = |fe: &mut Fe, sh: u32| {
            let s = fe.binc(Bin::ShrU, f, sh);
            fe.binc(Bin::And, s, 1)
        };
        let (base, neg) = match cc {
            C::o | C::no => (bit(self, 11), cc == C::no),
            C::b | C::ae => (bit(self, 0), cc == C::ae),
            C::e | C::ne => (bit(self, 6), cc == C::ne),
            C::be | C::a => {
                let c = bit(self, 0);
                let z = bit(self, 6);
                (self.bin(Bin::Or, c, z), cc == C::a)
            }
            C::s | C::ns => (bit(self, 7), cc == C::ns),
            C::p | C::np => (bit(self, 2), cc == C::np),
            C::l | C::ge => {
                let s = bit(self, 7);
                let o = bit(self, 11);
                (self.bin(Bin::Ne, s, o), cc == C::ge)
            }
            C::le | C::g => {
                let s = bit(self, 7);
                let o = bit(self, 11);
                let lt = self.bin(Bin::Ne, s, o);
                let z = bit(self, 6);
                (self.bin(Bin::Or, lt, z), cc == C::g)
            }
            C::None => unreachable!(),
        };
        if neg { self.emit(Op::Eqz(base)) } else { base }
    }

    fn exit(&mut self, e: Exit) {
        self.emit(Op::Exit(e));
    }

    // ---- Instructions.

    /// Lower instruction `k` (supported() said yes).
    fn lower(&mut self, i: &Instruction, k: u32) {
        use Mnemonic::*;
        let m = i.mnemonic();
        let size = if i.op_count() > 0 { op_size(i, 0) } else { 4 };
        let addr = (0..i.op_count())
            .any(|n| i.op_kind(n) == OpKind::Memory)
            .then(|| if m == Lea { 0 } else { 1 })
            .map(|_| self.ea(i));
        match m {
            Mov => {
                let v = self.read(i, 1, size, addr);
                self.write(i, 0, size, addr, v);
            }
            Movzx | Movsx => {
                let ss = op_size(i, 1);
                let v = self.read(i, 1, ss, addr);
                let v = if m == Movsx {
                    let sh = 32 - ss as u32 * 8;
                    let l = self.binc(Bin::Shl, v, sh);
                    let s = self.binc(Bin::ShrS, l, sh);
                    if size == 4 {
                        s
                    } else {
                        self.binc(Bin::And, s, mask_of(size))
                    }
                } else {
                    v
                };
                self.write(i, 0, size, addr, v);
            }
            Add | Sub | And | Or | Xor | Cmp | Test => {
                let a = self.read(i, 0, size, addr);
                let b = self.read(i, 1, size, addr);
                let (op, kind) = match m {
                    Add => (Bin::Add, Fk::Add),
                    Sub | Cmp => (Bin::Sub, Fk::Sub),
                    And | Test => (Bin::And, Fk::Logic),
                    Or => (Bin::Or, Fk::Logic),
                    _ => (Bin::Xor, Fk::Logic),
                };
                let r = self.bin(op, a, b);
                let r = if size == 4 {
                    r
                } else {
                    self.binc(Bin::And, r, mask_of(size))
                };
                if !matches!(m, Cmp | Test) {
                    self.write(i, 0, size, addr, r);
                }
                self.pending = Some(Pending {
                    kind,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                });
            }
            Inc | Dec => {
                // CF is kept: whatever computes it now must be done first.
                self.materialise();
                let a = self.read(i, 0, size, addr);
                let b = self.c(1);
                let r = self.bin(if m == Inc { Bin::Add } else { Bin::Sub }, a, b);
                let r = if size == 4 {
                    r
                } else {
                    self.binc(Bin::And, r, mask_of(size))
                };
                self.write(i, 0, size, addr, r);
                let kind = if m == Inc { Fk::Add } else { Fk::Sub };
                self.pending = Some(Pending {
                    kind,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: true,
                });
            }
            Lea => {
                let a = addr.unwrap();
                self.set_reg(i.op0_register(), a);
            }
            Push => {
                let v = self.read(i, 0, 4, addr);
                let esp = self.reg32(Register::ESP);
                let sp = self.binc(Bin::Sub, esp, 4);
                self.store(4, sp, v);
                self.set_reg32(Register::ESP, sp);
            }
            Pop => {
                let esp = self.reg32(Register::ESP);
                let v = self.load(4, false, esp);
                let sp = self.binc(Bin::Add, esp, 4);
                self.set_reg32(Register::ESP, sp);
                self.set_reg(i.op0_register(), v);
            }
            Jmp => {
                self.flush();
                let t = self.c(i.near_branch32());
                self.exit(Exit {
                    kind: EXIT_JUMP,
                    at: i.ip32(),
                    count: k + 1,
                    pc: t,
                });
            }
            _ => {
                // jcc: the condition first (it may materialise flags), then both exits.
                let c = self.cond(i.condition_code());
                self.flush();
                let t = self.c(i.near_branch32());
                self.emit(Op::ExitIf(
                    c,
                    Exit {
                        kind: EXIT_JUMP,
                        at: i.ip32(),
                        count: k + 1,
                        pc: t,
                    },
                ));
                let n = self.c(i.next_ip32());
                self.exit(Exit {
                    kind: EXIT_NEXT,
                    at: i.ip32(),
                    count: k + 1,
                    pc: n,
                });
            }
        }
    }

    fn fallback(&mut self, k: u32) {
        self.flush();
        self.emit(Op::Fallback(k));
        self.regs = [None; 8];
        self.flags = None;
        self.mem.clear();
    }
}

fn is_high_byte(r: Register) -> bool {
    matches!(r, Register::AH | Register::CH | Register::DH | Register::BH)
}

fn mask_of(size: u8) -> u32 {
    match size {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    }
}

fn op_size(i: &Instruction, n: u32) -> u8 {
    match i.op_kind(n) {
        OpKind::Register => i.op_register(n).size() as u8,
        OpKind::Memory => i.memory_size().size() as u8,
        OpKind::Immediate8 => 1,
        OpKind::Immediate16 | OpKind::Immediate8to16 => 2,
        _ => 4,
    }
}

/// Whether the front end lowers `i` (else it is a fallback).
pub fn supported(i: &Instruction) -> bool {
    use Mnemonic::*;
    if i.has_lock_prefix() || i.has_rep_prefix() || i.has_repne_prefix() {
        return false;
    }
    let m = i.mnemonic();
    if !matches!(
        m,
        Mov | Movzx
            | Movsx
            | Add
            | Sub
            | And
            | Or
            | Xor
            | Cmp
            | Test
            | Inc
            | Dec
            | Lea
            | Push
            | Pop
    ) && !is_jcc_or_jmp(m)
    {
        return false;
    }
    for n in 0..i.op_count() {
        match i.op_kind(n) {
            OpKind::Register => {
                let r = i.op_register(n);
                if !(r.is_gpr32() || r.is_gpr16() || r.is_gpr8()) {
                    return false;
                }
            }
            OpKind::Memory => {
                // Flat: only ds/ss (bases 0 in Win32 code), 32-bit addressing.
                if !matches!(i.memory_segment(), Register::DS | Register::SS)
                    || i.segment_prefix() != Register::None
                        && !matches!(i.segment_prefix(), Register::DS | Register::SS)
                {
                    return false;
                }
                let ok = |r: Register| r == Register::None || r.is_gpr32();
                if !ok(i.memory_base()) || !ok(i.memory_index()) {
                    return false;
                }
                if !matches!(i.memory_size().size(), 1 | 2 | 4) && m != Lea {
                    return false;
                }
            }
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::NearBranch32 => {}
            _ => return false,
        }
    }
    match m {
        // 32-bit pushes/pops of registers, immediates and memory (pop to memory: fallback).
        Push => {
            i.stack_pointer_increment() == -4
                && !(i.op0_kind() == OpKind::Register && !i.op0_register().is_gpr32())
        }
        Pop => i.op0_kind() == OpKind::Register && i.op0_register().is_gpr32(),
        Lea => i.op0_register().is_gpr32(),
        _ => true,
    }
}

/// Lower a decoded block to IR.
pub fn lower(b: &Decoded) -> Lowered {
    let mut fe = Fe {
        ops: Vec::new(),
        regs: [None; 8],
        dirty: [false; 8],
        flags: None,
        flags_dirty: false,
        pending: None,
        aff: Default::default(),
        mem: Vec::new(),
    };
    let (mut lowered, mut fallbacks) = (0, 0);
    let mut ended = false;
    for (k, i) in b.instrs.iter().enumerate() {
        if supported(i) {
            lowered += 1;
            fe.lower(i, k as u32);
            ended = is_jcc_or_jmp(i.mnemonic());
        } else {
            fallbacks += 1;
            fe.fallback(k as u32);
        }
    }
    if !ended {
        // Fell off the end (before a call, ret, ...): the interpreter carries on there.
        fe.flush();
        let last = b.instrs.last().unwrap();
        let n = fe.c(last.next_ip32());
        fe.exit(Exit {
            kind: EXIT_NEXT,
            at: last.ip32(),
            count: b.instrs.len() as u32,
            pc: n,
        });
    }
    Lowered {
        ops: fe.ops,
        lowered,
        fallbacks,
    }
}
