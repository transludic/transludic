//! The wasm back end: regions -> one module, each region a function `(state: i32) -> i32` (the
//! next guest pc) exported as "r<i>", importing the guest memory ("env" "mem"), the fallback
//! ("env" "fallback", `(k: i32) -> i32`), the host's run of a tail jump ("env" "ext",
//! `(target: i32) -> i32`, `Op::Ext`) and, for the difftest, a store log ("env" "log",
//! `(addr: i32, size: i32)`, called before each store).
//!
//! A region's blocks share one function: the block parameters are locals (one per guest
//! register and the flags), loaded from the state struct on entry; an edge assigns them and
//! branches to a dispatch loop (`br_table` on the target block), which the engine turns into a
//! jump table. Every SSA value is a local; register allocation is left to the engine.
//!
//! `guest_off` is the guest's offset in the imported memory: 0 natively (the memory is the
//! guest's 4 GiB), the runtime's static guest address on the web (it folds into each access's
//! memarg offset, as the runtime's own accesses do).

use wasm_encoder::{
    BlockType, CodeSection, EntityType, ExportKind, ExportSection, Function, FunctionSection,
    ImportSection, Instruction as I, MemArg, MemoryType, Module, TypeSection, ValType,
};

use crate::ir::*;

fn ma(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        memory_index: 0,
    }
}

pub struct Options {
    pub guest_off: u64,
    pub shared: bool,
    /// Call "log" before each store (the difftest undoes them).
    pub log_stores: bool,
}

pub fn emit_module(regions: &[&Region], o: &Options) -> Vec<u8> {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([ValType::I32], [ValType::I32]); // regions, fallback
    types.ty().function([ValType::I32, ValType::I32], []); // log
    m.section(&types);
    let mut imports = ImportSection::new();
    imports.import(
        "env",
        "mem",
        EntityType::Memory(MemoryType {
            minimum: 65536,
            maximum: Some(65536),
            memory64: false,
            shared: o.shared,
            page_size_log2: None,
        }),
    );
    imports.import("env", "fallback", EntityType::Function(0));
    imports.import("env", "ext", EntityType::Function(0));
    let nimp = if o.log_stores {
        imports.import("env", "log", EntityType::Function(1));
        3
    } else {
        2
    };
    m.section(&imports);
    let mut funcs = FunctionSection::new();
    for _ in regions {
        funcs.function(0);
    }
    m.section(&funcs);
    let mut exports = ExportSection::new();
    for i in 0..regions.len() {
        exports.export(&format!("r{i}"), ExportKind::Func, i as u32 + nimp);
    }
    m.section(&exports);
    let mut code = CodeSection::new();
    for r in regions {
        code.function(&function(r, o));
    }
    m.section(&code);
    m.finish()
}

struct Fx<'a> {
    f: Function,
    o: &'a Options,
    /// Local of value 0 of the block being emitted.
    vb: u32,
    slots: u32,
    nblocks: u32,
}

// Imported functions: the fallback, the host's run of a tail jump (`Op::Ext`), the store log.
const F_FALLBACK: u32 = 0;
const F_EXT: u32 = 1;
const F_LOG: u32 = 2;

// Locals: 0 the state pointer, 1..=NP the block parameters, then the instruction count, the
// poll countdown, the dispatch selector, the slots and the values.
const L_P: u32 = 1;
const L_CNT: u32 = L_P + NP as u32;
const L_POLL: u32 = L_CNT + 1;
const L_SEL: u32 = L_POLL + 1;
const L_SLOTS: u32 = L_SEL + 1;

impl Fx<'_> {
    fn i(&mut self, x: I) {
        self.f.instruction(&x);
    }
    fn l(&self, v: V) -> u32 {
        self.vb + v
    }
    fn store_state(&mut self, off: u32, val: impl FnOnce(&mut Self)) {
        self.i(I::LocalGet(0));
        val(self);
        self.i(I::I32Store(ma(off as u64, 2)));
    }

    fn exit(&mut self, x: &Exit) {
        for (k, &v) in x.state.iter().enumerate() {
            let l = self.l(v);
            self.store_state(param_off(k as u32), |s| s.i(I::LocalGet(l)));
        }
        let count = x.count as i32;
        self.store_state(S_COUNT, |s| {
            s.i(I::LocalGet(L_CNT));
            s.i(I::I32Const(count));
            s.i(I::I32Add);
        });
        self.store_state(S_POLL, |s| s.i(I::LocalGet(L_POLL)));
        for (off, val) in [
            (S_KIND, x.kind),
            (S_AT, x.at),
            (S_FRAME, x.frame),
            (S_NEXT, x.next),
        ] {
            self.store_state(off, |s| s.i(I::I32Const(val as i32)));
        }
        let l = self.l(x.pc);
        self.i(I::LocalGet(l));
        self.i(I::Return);
    }

    /// `depth`: the branch depth of the dispatch loop from here.
    fn target(&mut self, t: &Target, depth: u32) {
        match t {
            Target::Out(x) => self.exit(x),
            Target::Block(e) => {
                if let Some(p) = &e.poll {
                    self.i(I::LocalGet(L_POLL));
                    self.i(I::I32Const(1));
                    self.i(I::I32Sub);
                    self.i(I::LocalTee(L_POLL));
                    self.i(I::I32Eqz);
                    self.i(I::If(BlockType::Empty));
                    self.exit(p);
                    self.i(I::End);
                }
                for (k, &v) in e.args.iter().enumerate() {
                    let l = self.l(v);
                    self.i(I::LocalGet(l));
                    self.i(I::LocalSet(L_P + k as u32));
                }
                self.i(I::LocalGet(L_CNT));
                self.i(I::I32Const(e.count as i32));
                self.i(I::I32Add);
                self.i(I::LocalSet(L_CNT));
                self.i(I::I32Const(e.to as i32));
                self.i(I::LocalSet(L_SEL));
                self.i(I::Br(depth));
            }
        }
    }

    fn block(&mut self, b: &Block, depth: u32) {
        let go = self.o.guest_off;
        for (v, op) in b.ops.iter().enumerate() {
            let v = v as u32;
            let lv = self.l(v);
            match op {
                Op::Param(k) => {
                    self.i(I::LocalGet(L_P + k));
                    self.i(I::LocalSet(lv));
                }
                Op::Const(c) => {
                    self.i(I::I32Const(*c as i32));
                    self.i(I::LocalSet(lv));
                }
                Op::LoadState(off) => {
                    self.i(I::LocalGet(0));
                    self.i(I::I32Load(ma(*off as u64, 2)));
                    self.i(I::LocalSet(lv));
                }
                Op::StoreState(off, x) => {
                    let lx = self.l(*x);
                    self.store_state(*off, |s| s.i(I::LocalGet(lx)));
                }
                Op::Bin(Bin::MulHS, x, y) => {
                    let (lx, ly) = (self.l(*x), self.l(*y));
                    self.i(I::LocalGet(lx));
                    self.i(I::I64ExtendI32S);
                    self.i(I::LocalGet(ly));
                    self.i(I::I64ExtendI32S);
                    self.i(I::I64Mul);
                    self.i(I::I64Const(32));
                    self.i(I::I64ShrS);
                    self.i(I::I32WrapI64);
                    self.i(I::LocalSet(lv));
                }
                Op::Bin(bo @ (Bin::FAdd | Bin::FSub | Bin::FMul), x, y) => {
                    let (lx, ly) = (self.l(*x), self.l(*y));
                    self.i(I::LocalGet(lx));
                    self.i(I::F32ReinterpretI32);
                    self.i(I::LocalGet(ly));
                    self.i(I::F32ReinterpretI32);
                    self.i(match bo {
                        Bin::FAdd => I::F32Add,
                        Bin::FSub => I::F32Sub,
                        _ => I::F32Mul,
                    });
                    self.i(I::I32ReinterpretF32);
                    self.i(I::LocalSet(lv));
                    // A NaN result: wasm leaves its bits to the host (an ARM's default NaN is
                    // positive, and it prefers a signalling operand), so pick x86's. Rare: a
                    // branch, off the common path.
                    let nan = |s: &mut Self, l: u32| {
                        s.i(I::LocalGet(l));
                        s.i(I::I32Const(0x7fff_ffff));
                        s.i(I::I32And);
                        s.i(I::I32Const(0x7f80_0000));
                        s.i(I::I32GtU);
                    };
                    nan(self, lv);
                    self.i(I::If(wasm_encoder::BlockType::Empty));
                    // nan(x) ? quiet(x) : nan(y) ? quiet(y) : 0xffc00000
                    self.i(I::LocalGet(lx));
                    self.i(I::I32Const(0x40_0000));
                    self.i(I::I32Or);
                    self.i(I::LocalGet(ly));
                    self.i(I::I32Const(0x40_0000));
                    self.i(I::I32Or);
                    self.i(I::I32Const(0xffc0_0000u32 as i32));
                    nan(self, ly);
                    self.i(I::Select);
                    nan(self, lx);
                    self.i(I::Select);
                    self.i(I::LocalSet(lv));
                    self.i(I::End);
                }
                Op::Bin(bo, x, y) => {
                    let (lx, ly) = (self.l(*x), self.l(*y));
                    self.i(I::LocalGet(lx));
                    self.i(I::LocalGet(ly));
                    self.i(match bo {
                        Bin::Add => I::I32Add,
                        Bin::Sub => I::I32Sub,
                        Bin::And => I::I32And,
                        Bin::Or => I::I32Or,
                        Bin::Xor => I::I32Xor,
                        Bin::Shl => I::I32Shl,
                        Bin::ShrU => I::I32ShrU,
                        Bin::ShrS => I::I32ShrS,
                        Bin::Eq => I::I32Eq,
                        Bin::Ne => I::I32Ne,
                        Bin::LtU => I::I32LtU,
                        Bin::LtS => I::I32LtS,
                        Bin::LeU => I::I32LeU,
                        Bin::LeS => I::I32LeS,
                        Bin::GtU => I::I32GtU,
                        Bin::GtS => I::I32GtS,
                        Bin::GeU => I::I32GeU,
                        Bin::GeS => I::I32GeS,
                        Bin::Mul => I::I32Mul,
                        // Above.
                        Bin::MulHS | Bin::FAdd | Bin::FSub | Bin::FMul => I::Unreachable,
                    });
                    self.i(I::LocalSet(lv));
                }
                Op::F32ToI32(x) => {
                    let lx = self.l(*x);
                    self.i(I::LocalGet(lx));
                    self.i(I::F32ReinterpretI32);
                    self.i(I::I32TruncSatF32S);
                    self.i(I::LocalSet(lv));
                }
                Op::Eqz(x) | Op::Popcnt(x) => {
                    let lx = self.l(*x);
                    self.i(I::LocalGet(lx));
                    self.i(if matches!(op, Op::Eqz(_)) {
                        I::I32Eqz
                    } else {
                        I::I32Popcnt
                    });
                    self.i(I::LocalSet(lv));
                }
                Op::Select(c, a, bb) => {
                    let (la, lb, lc) = (self.l(*a), self.l(*bb), self.l(*c));
                    self.i(I::LocalGet(la));
                    self.i(I::LocalGet(lb));
                    self.i(I::LocalGet(lc));
                    self.i(I::Select);
                    self.i(I::LocalSet(lv));
                }
                Op::Load { size, signed, addr } => {
                    let la = self.l(*addr);
                    self.i(I::LocalGet(la));
                    let a = ma(go, 0);
                    self.i(match (size, signed) {
                        (1, false) => I::I32Load8U(a),
                        (1, true) => I::I32Load8S(a),
                        (2, false) => I::I32Load16U(a),
                        (2, true) => I::I32Load16S(a),
                        _ => I::I32Load(a),
                    });
                    self.i(I::LocalSet(lv));
                }
                Op::Store { size, addr, val } => {
                    let (la, lx) = (self.l(*addr), self.l(*val));
                    if self.o.log_stores {
                        self.i(I::LocalGet(la));
                        self.i(I::I32Const(*size as i32));
                        self.i(I::Call(F_LOG));
                    }
                    self.i(I::LocalGet(la));
                    self.i(I::LocalGet(lx));
                    let a = ma(go, 0);
                    self.i(match size {
                        1 => I::I32Store8(a),
                        2 => I::I32Store16(a),
                        _ => I::I32Store(a),
                    });
                }
                Op::LoadSlot(s) => {
                    self.i(I::LocalGet(L_SLOTS + s));
                    self.i(I::LocalSet(lv));
                }
                Op::StoreSlot(s, x) => {
                    let lx = self.l(*x);
                    self.i(I::LocalGet(lx));
                    self.i(I::LocalSet(L_SLOTS + s));
                }
                Op::Fallback {
                    k,
                    count,
                    frame,
                    state,
                } => {
                    for (j, &x) in state.iter().enumerate() {
                        let lx = self.l(x);
                        self.store_state(param_off(j as u32), |s| s.i(I::LocalGet(lx)));
                    }
                    self.i(I::I32Const(*k as i32));
                    self.i(I::Call(F_FALLBACK));
                    self.i(I::If(BlockType::Empty));
                    // The host wrote the state and keeps the Flow; the count and frame here.
                    let c = *count as i32;
                    self.store_state(S_COUNT, |s| {
                        s.i(I::LocalGet(L_CNT));
                        s.i(I::I32Const(c));
                        s.i(I::I32Add);
                    });
                    let fr = *frame as i32;
                    self.store_state(S_FRAME, |s| s.i(I::I32Const(fr)));
                    self.store_state(S_POLL, |s| s.i(I::LocalGet(L_POLL)));
                    self.store_state(S_KIND, |s| s.i(I::I32Const(EXIT_FLOW as i32)));
                    self.i(I::I32Const(0));
                    self.i(I::Return);
                    self.i(I::End);
                }
                Op::Ext { target, state } => {
                    for (j, &x) in state.iter().enumerate() {
                        let lx = self.l(x);
                        self.store_state(param_off(j as u32), |s| s.i(I::LocalGet(lx)));
                    }
                    let lt = self.l(*target);
                    self.i(I::LocalGet(lt));
                    self.i(I::Call(F_EXT));
                    self.i(I::LocalSet(lv));
                }
                Op::BrIf(c, t) => {
                    let lc = self.l(*c);
                    self.i(I::LocalGet(lc));
                    self.i(I::If(BlockType::Empty));
                    self.target(t, depth + 1);
                    self.i(I::End);
                }
                Op::Br(t) => self.target(t, depth),
                Op::Call(c) => {
                    // The JIT's calls leave the region (EXIT_CALL); a continuation is tc's.
                    debug_assert!(c.cont.is_none(), "wasm: calls with a continuation");
                    self.exit(&c.exit);
                }
            }
        }
    }
}

fn function(r: &Region, o: &Options) -> Function {
    let nvals = r.blocks.iter().map(|b| b.ops.len()).max().unwrap_or(0) as u32;
    let vb = L_SLOTS + r.slots;
    let f = Function::new([(vb - 1 + nvals, ValType::I32)]);
    let mut fx = Fx {
        f,
        o,
        vb,
        slots: r.slots,
        nblocks: r.blocks.len() as u32,
    };
    // Entry: the parameters from the state struct.
    for k in 0..NP as u32 {
        fx.i(I::LocalGet(0));
        fx.i(I::I32Load(ma(param_off(k) as u64, 2)));
        fx.i(I::LocalSet(L_P + k));
    }
    // The poll countdown: the back edges taken inside the region before it exits to let the
    // host poll (front.rs EXIT_POLL), from S_POLL, which the host sets (at least 1) before each
    // call (lib.rs exec); every exit reports the countdown left there.
    fx.i(I::LocalGet(0));
    fx.i(I::I32Load(ma(S_POLL as u64, 2)));
    fx.i(I::LocalSet(L_POLL));
    let _ = fx.slots;
    // loop { block_{n-1} { ... block_0 { br_table } code_0 } ... code_{n-1} }
    let n = fx.nblocks;
    fx.i(I::Loop(BlockType::Empty));
    for _ in 0..n {
        fx.i(I::Block(BlockType::Empty));
    }
    fx.i(I::LocalGet(L_SEL));
    let table: Vec<u32> = (0..n).collect();
    fx.i(I::BrTable(table.into(), n.saturating_sub(1)));
    for (i, b) in r.blocks.iter().enumerate() {
        fx.i(I::End);
        // Inside blocks i+1..n-1, then the loop.
        let depth = n - 1 - i as u32;
        fx.block(b, depth);
    }
    fx.i(I::End);
    fx.i(I::Unreachable);
    fx.i(I::End);
    fx.f
}
