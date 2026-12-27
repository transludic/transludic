//! The wasm back end: regions -> one module, each region a function `(state: i32) -> i32` (the
//! next guest pc) exported as "r<i>", importing the guest memory ("env" "mem"), the fallback
//! ("env" "fallback", `(k: i32) -> i32`), the host's run of a tail jump ("env" "ext",
//! `(target: i32) -> i32`, `Op::Ext`; at targets `X87_EXT + op`, the host's x87 arithmetic under
//! a control word that sets precision or rounding control) and, for the difftest, a store log
//! ("env" "log", `(addr: i32, size: i32)`, called before each store).
//!
//! With `Options::chain` the module also imports chain.rs's helpers, which a region's exits
//! tail-call instead of returning.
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
    ImportSection, Instruction as I, MemArg, MemoryType, Module, NameMap, NameSection, TypeSection,
    ValType,
};

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::chain;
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
    /// A name section: each region's function is `r_<head pc>` (for the perf map).
    pub names: bool,
    /// The guest address of the code-page map (a byte per 4 KiB page, nonzero for a page of
    /// compiled code or the one before it): a store into such a page sets S_CW. Its low 20 bits
    /// must be 0 (a store's page number is ORed into it).
    pub code_map: Option<u32>,
    /// Chain the regions' exits (chain.rs), whose indices in lib.rs `Jit::regions` these are.
    /// Not with `log_stores`.
    pub chain: Option<Vec<u32>>,
}

/// Code-page map checks compiled (issue 2590 (c)): one per store not in a group, one per group,
/// and the stores the groups cover (`store_groups`). Reported by lib.rs `report`.
pub static STORE_CHECKS: AtomicU64 = AtomicU64::new(0);
pub static GROUP_CHECKS: AtomicU64 = AtomicU64::new(0);
pub static GROUPED_STORES: AtomicU64 = AtomicU64::new(0);

/// A group's stores span at most this many bytes (first byte to last), so they touch at most two
/// pages, the first byte's and the last byte's, and a check of those two pages covers them all.
pub(crate) const GROUP_SPAN: i64 = 4096;

/// A block's code-page map checks made once for several stores (issue 2590 (c)).
///
/// A store's address is an affine form, root + constant (a chain of `Bin(Add|Sub, x, Const)`;
/// root None: a constant address). Stores with the same root value in one segment of the block
/// (segments are cut at each op that calls the host, `Fallback` and `Ext`: it may publish regions
/// and mark the map) form a group if there are at least two of them and they span fewer than
/// GROUP_SPAN bytes. The group's check comes once, before op `at`: after the root's definition and
/// the segment's start, so before the group's first store (none of its stores has run when it is
/// made). It reads the map at root + lo (the lowest first byte) and root + hi (the highest last
/// byte), each address mod 2^32 as the stores' own are, so a group across 2^32 checks both its
/// pages. A hit sets S_CW as a store's own check would; that flag only moves the code epoch when
/// the region returns (lib.rs `exec`), so making it before the store, or for a store a side exit
/// then skips, changes nothing but a needless epoch move. The region's own code (`code_hit`,
/// EXIT_SMC) is checked per store by the front end, as before.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct StoreGroups {
    /// Per op: a store whose check its group makes.
    pub grouped: Vec<bool>,
    /// The checks: (before op `at`, root, lo, hi).
    pub checks: Vec<(usize, Option<V>, i32, i32)>,
}

pub(crate) fn store_groups(ops: &[Op]) -> StoreGroups {
    let konst = |v: V| match ops.get(v as usize) {
        Some(Op::Const(c)) => Some(*c),
        _ => None,
    };
    let mut aff: Vec<(Option<V>, u32)> = Vec::with_capacity(ops.len());
    for (v, op) in ops.iter().enumerate() {
        let own = (Some(v as V), 0);
        aff.push(match *op {
            Op::Const(c) => (None, c),
            Op::Bin(Bin::Add, x, y) => match (konst(x), konst(y)) {
                (_, Some(k)) => (aff[x as usize].0, aff[x as usize].1.wrapping_add(k)),
                (Some(k), None) => (aff[y as usize].0, aff[y as usize].1.wrapping_add(k)),
                _ => own,
            },
            Op::Bin(Bin::Sub, x, y) => match konst(y) {
                Some(k) => (aff[x as usize].0, aff[x as usize].1.wrapping_sub(k)),
                None => own,
            },
            _ => own,
        });
    }
    struct Group {
        at: usize,
        root: Option<V>,
        lo: i64,
        hi: i64,
        members: Vec<usize>,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut seg = 0;
    for (v, op) in ops.iter().enumerate() {
        match *op {
            Op::Fallback { .. } | Op::Ext { .. } => seg = v + 1,
            Op::Store { size, addr, .. } => {
                let (root, off) = aff[addr as usize];
                let at = seg.max(root.map_or(0, |r| r as usize + 1));
                let lo = off as i32 as i64;
                let hi = lo + size.max(1) as i64 - 1;
                match groups.iter_mut().find(|g| g.at == at && g.root == root) {
                    Some(g) if g.hi.max(hi) - g.lo.min(lo) < GROUP_SPAN => {
                        (g.lo, g.hi) = (g.lo.min(lo), g.hi.max(hi));
                        g.members.push(v);
                    }
                    Some(_) => {}
                    None => groups.push(Group {
                        at,
                        root,
                        lo,
                        hi,
                        members: vec![v],
                    }),
                }
            }
            _ => {}
        }
    }
    let mut out = StoreGroups {
        grouped: vec![false; ops.len()],
        checks: Vec::new(),
    };
    for g in groups {
        if g.members.len() < 2 {
            continue;
        }
        for m in g.members {
            out.grouped[m] = true;
        }
        out.checks.push((g.at, g.root, g.lo as i32, g.hi as i32));
    }
    out.checks.sort_by_key(|c| c.0);
    out
}

/// The regions as one module (exports r0, r1, ...), and each one's function body size.
pub fn emit_module(regions: &[&Region], o: &Options) -> (Vec<u8>, Vec<u32>) {
    // Several entries are tc's whole functions, which go through llvm.rs.
    debug_assert!(
        regions.iter().all(|r| r.entries.is_empty()),
        "wasm: regions with entries"
    );
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([ValType::I32], [ValType::I32]); // regions, fallback
    types.ty().function([ValType::I32, ValType::I32], []); // log
    if o.chain.is_some() {
        for k in 0..chain::HELPERS.len() as u32 {
            types
                .ty()
                .function(vec![ValType::I32; chain::helper_params(k)], [ValType::I32]);
        }
    }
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
        debug_assert!(o.chain.is_none(), "wasm: the difftest doesn't chain");
        imports.import("env", "log", EntityType::Function(1));
        3
    } else if o.chain.is_some() {
        for (k, name) in chain::HELPERS.iter().enumerate() {
            imports.import("env", name, EntityType::Function(2 + k as u32));
        }
        F_CHAIN + chain::HELPERS.len() as u32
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
    let mut sizes = Vec::new();
    for (i, r) in regions.iter().enumerate() {
        let id = o.chain.as_ref().map(|ids| ids[i]);
        let f = function(r, o, id);
        sizes.push(f.byte_len() as u32);
        code.function(&f);
    }
    m.section(&code);
    if o.names {
        let mut map = NameMap::new();
        for (i, r) in regions.iter().enumerate() {
            map.append(i as u32 + nimp, &format!("r_{:x}", r.pc));
        }
        let mut names = NameSection::new();
        names.functions(&map);
        m.section(&names);
    }
    (m.finish(), sizes)
}

struct Fx<'a> {
    f: Function,
    o: &'a Options,
    /// Local of value 0 of the block being emitted.
    vb: u32,
    /// Region::frames.
    frames: &'a [Vec<u32>],
    slots: u32,
    nblocks: u32,
    /// Scratch locals for the x87 ops: two i32 (`t`, `t + 1`), then one i64 (`t + 2`), one f64
    /// (`t + 3`) and two i64 (`t + 4`, `t + 5`).
    t: u32,
    /// The control words the region's x87 ops are emitted for (ir::Region::x87).
    mode: X87Mode,
}

// Imported functions: the fallback, the host's run of a tail jump (`Op::Ext`), the store log.
const F_FALLBACK: u32 = 0;
const F_EXT: u32 = 1;
const F_LOG: u32 = 2;
/// chain.rs's helpers (HELPERS, in order; never with the store log).
const F_CHAIN: u32 = 2;

/// "env" "ext" at `X87_EXT + op` runs x87 operation `op` on the doubles' bits in the state struct
/// (ir::S_X87A, S_X87B) under its control word (S_FCW), the result to S_X87A (lib.rs `ext`). Not
/// an import of its own: one more host function made wasmtime's catch_traps an out-of-line call
/// on every region's entry (deusex-web tools/x87pc/symshape.py, issue 2620). No guest code is
/// there (the top 64K of the address space is never mapped).
pub const X87_EXT: u32 = 0xffff_fff0;
/// X87_EXT's operations (`op`): a + b, a - b, a * b, a / b, the square root of a.
pub const X87_ADD: i32 = 0;
pub const X87_SUB: i32 = 1;
pub const X87_MUL: i32 = 2;
pub const X87_DIV: i32 = 3;
pub const X87_SQRT: i32 = 4;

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

    /// The address of st(k) in the state struct (less S_ST), on the stack: st[top + k], st[7]
    /// past the end (runtime fpu.rs st_offset). Uses scratch `t`.
    fn st_addr(&mut self, k: u32) {
        let t = self.t;
        self.i(I::LocalGet(0));
        self.i(I::LocalGet(0));
        self.i(I::I32Load(ma(S_FTOP as u64, 2)));
        self.i(I::I32Const(k as i32));
        self.i(I::I32Add);
        self.i(I::LocalSet(t));
        self.i(I::I32Const(7));
        self.i(I::LocalGet(t));
        self.i(I::LocalGet(t));
        self.i(I::I32Const(8));
        self.i(I::I32GeU);
        self.i(I::Select);
        self.i(I::I32Const(3));
        self.i(I::I32Shl);
        self.i(I::I32Add);
    }

    /// st(0) rounded to an integer by the control word's RC field (S_FCW bits 10-11: nearest
    /// even, floor, ceil, trunc; runtime fpu.rs round), into f64 local `t + 3`. Uses `t`.
    fn st0_round(&mut self) {
        let (t, d) = (self.t, self.t + 3);
        self.st_addr(0);
        self.i(I::F64Load(ma(S_ST as u64, 3)));
        self.i(I::LocalSet(d));
        self.i(I::LocalGet(0));
        self.i(I::I32Load(ma(S_FCW as u64, 2)));
        self.i(I::I32Const(10));
        self.i(I::I32ShrU);
        self.i(I::I32Const(3));
        self.i(I::I32And);
        self.i(I::LocalSet(t));
        for r in [I::F64Nearest, I::F64Floor, I::F64Ceil, I::F64Trunc] {
            self.i(I::LocalGet(d));
            self.i(r);
        }
        // rc == 2 ? ceil : trunc, rc == 1 ? floor : that, rc == 0 ? nearest : that.
        for k in [2, 1, 0] {
            self.i(I::LocalGet(t));
            self.i(I::I32Const(k));
            self.i(I::I32Eq);
            self.i(I::Select);
        }
        self.i(I::LocalSet(d));
    }

    /// X87::Arith's and fsqrt's precision and rounding control (deusex-web issues 2463, 2620):
    /// i64 local `r` (the f64 result of `op` on the i64 locals `a` and `b`, round to nearest)
    /// made the interpreter's (runtime fpu_pc.rs x87_add .. x87_sqrt) under the region's mode
    /// (ir::X87Mode, which the region checks at its entry and wherever the control word may
    /// change: front.rs mode_guard). A NaN result is fixed to x86's bits after this.
    /// - Plain: `r` as it is.
    /// - Pc24: `r` rounded to 24 bits (`pc24`).
    /// - Generic: the host's (`x87_host`) when the control word isn't plain (runtime
    ///   x87_cw_plain: RC nearest and PC 53 or 64 bits, (cw & 0xf00) - 0x100 < 0x300 unsigned).
    fn x87_pc(&mut self, op: i32, a: u32, b: u32, r: u32) {
        match self.mode {
            X87Mode::Plain => {}
            X87Mode::Pc24 => self.pc24(op, a, b, r),
            _ => {
                self.load_fcw_pc();
                self.i(I::I32Const(0xf00));
                self.i(I::I32And);
                self.i(I::I32Const(0x100));
                self.i(I::I32Sub);
                self.i(I::I32Const(0x300));
                self.i(I::I32GeU);
                self.i(I::If(BlockType::Empty));
                self.x87_host(op, a, b, r);
                self.i(I::End);
            }
        }
    }

    /// The control word from the state struct, read for its precision control: PC = 24 read as
    /// 53 while it is ignored (the default; runtime x87_pc_force, baked in at compile time).
    fn load_fcw_pc(&mut self) {
        self.i(I::LocalGet(0));
        self.i(I::I32Load(ma(S_FCW as u64, 2)));
        let force = runtime::x87_pc_force();
        if force != 0 {
            self.i(I::I32Const(force as i32));
            self.i(I::I32Or);
        }
    }

    /// A region of a mode other than Generic leaves at its entry (front::EXIT_MODE, at its head
    /// `pc`, nothing run; the state struct holds the state) when the control word in the state
    /// struct isn't of its mode (ir::X87Mode::fits): the host compiles it again. In the region,
    /// not the host, so that no other region's entry pays for it.
    fn mode_entry(&mut self, pc: u32) {
        let (mask, plain) = match self.mode {
            X87Mode::Generic => return,
            X87Mode::Plain => (0xf00, true),
            X87Mode::Pc24 => (0xf00, false),
            X87Mode::Near => (0xc00, false),
        };
        self.load_fcw_pc();
        self.i(I::I32Const(mask));
        self.i(I::I32And);
        if plain {
            self.i(I::I32Const(0x100));
            self.i(I::I32Sub);
            self.i(I::I32Const(0x300));
            self.i(I::I32GeU);
        }
        self.i(I::If(BlockType::Empty));
        // The instructions the chain's regions before this one ran (0 unchained).
        self.store_state(S_COUNT, |s| s.i(I::LocalGet(L_CNT)));
        self.store_state(S_POLL, |s| s.i(I::LocalGet(L_POLL)));
        for (off, val) in [
            (S_KIND, crate::front::EXIT_MODE),
            (S_AT, pc),
            (S_FRAME, 0),
            (S_NEXT, 0),
        ] {
            self.store_state(off, |s| s.i(I::I32Const(val as i32)));
        }
        self.i(I::I32Const(pc as i32));
        self.i(I::Return);
        self.i(I::End);
    }

    /// `r` = the host's `op` on `a` and `b` under the control word in the state struct
    /// (`X87_EXT`).
    fn x87_host(&mut self, op: i32, a: u32, b: u32, r: u32) {
        for (off, v) in [(S_X87A, a), (S_X87B, b)] {
            self.i(I::LocalGet(0));
            self.i(I::LocalGet(v));
            self.i(I::I64Store(ma(off as u64, 3)));
        }
        self.i(I::I32Const(X87_EXT.wrapping_add(op as u32) as i32));
        self.i(I::Call(F_EXT));
        self.i(I::Drop);
        self.i(I::LocalGet(0));
        self.i(I::I64Load(ma(S_X87A as u64, 3)));
        self.i(I::LocalSet(r));
    }

    /// PC 24 bits, RC nearest (X87Mode::Pc24): `r` (the double nearest the exact result of `op`)
    /// rounded to 24 bits, nearest even, by its bits: + half the 29 dropped bits' weight, then
    /// cleared. That is the exact result's 24-bit rounding (runtime x87_add .. x87_sqrt under
    /// PC 24), as rounding to 53 bits keeps the order and leaves every 24-bit value and every
    /// midpoint between two as it is: unless `r` is itself such a midpoint (the 29 bits are
    /// 1 << 28: the exact result may lie on either side, or on it), the exact result lies
    /// strictly between the same two midpoints. Those, and a zero, subnormal, infinite or NaN
    /// `r` or one whose rounding may carry into the infinities (biased exponent 0, 0x7fe,
    /// 0x7ff), take the host's.
    fn pc24(&mut self, op: i32, a: u32, b: u32, r: u32) {
        let half: i64 = 1 << 28;
        let low: i64 = (1 << 29) - 1;
        // ((biased exponent - 1) & 0x7ff) >= 0x7fd: 0, 0x7fe or 0x7ff.
        self.i(I::LocalGet(r));
        self.i(I::I64Const(52));
        self.i(I::I64ShrU);
        self.i(I::I32WrapI64);
        self.i(I::I32Const(0x7ff));
        self.i(I::I32And);
        self.i(I::I32Const(1));
        self.i(I::I32Sub);
        self.i(I::I32Const(0x7fd));
        self.i(I::I32GeU);
        self.i(I::LocalGet(r));
        self.i(I::I64Const(low));
        self.i(I::I64And);
        self.i(I::I64Const(half));
        self.i(I::I64Eq);
        self.i(I::I32Or);
        self.i(I::If(BlockType::Empty));
        self.x87_host(op, a, b, r);
        self.i(I::Else);
        self.i(I::LocalGet(r));
        self.i(I::I64Const(half));
        self.i(I::I64Add);
        self.i(I::I64Const(!low));
        self.i(I::I64And);
        self.i(I::LocalSet(r));
        self.i(I::End);
    }

    /// fst m32's single (st(0)'s bits in i64 local `w`) rounded by the control word's RC (runtime
    /// fpu_pc.rs x87_to_f32, deusex-web issue 2463), into i32 local `b`: the nearest single, one
    /// toward zero when it lies beyond st(0) under chop (floor of a positive, ceil of a
    /// negative), one away from zero when it lies short under floor of a negative or ceil of a
    /// positive. Under RC nearest (the common control words) that is the demotion, a test and an
    /// untaken branch (deusex-web issue 2550), as x87_to_f32's. Uses `rc` and the f64 local
    /// `t + 3`.
    fn st0_f32_rc(&mut self, rc: u32, b: u32, w: u32) {
        let d = self.t + 3;
        self.i(I::LocalGet(w));
        self.i(I::F64ReinterpretI64);
        self.i(I::LocalTee(d));
        self.i(I::F32DemoteF64);
        self.i(I::I32ReinterpretF32);
        self.i(I::LocalSet(b));
        self.i(I::LocalGet(0));
        self.i(I::I32Load(ma(S_FCW as u64, 2)));
        self.i(I::I32Const(10));
        self.i(I::I32ShrU);
        self.i(I::I32Const(3));
        self.i(I::I32And);
        self.i(I::LocalTee(rc));
        self.i(I::If(wasm_encoder::BlockType::Empty));
        // (rc == k) & (d `cmp` 0), on the stack.
        let mode = |s: &mut Self, k: i32, cmp: I<'static>| {
            s.i(I::LocalGet(rc));
            s.i(I::I32Const(k));
            s.i(I::I32Eq);
            s.i(I::LocalGet(d));
            s.i(I::F64Const(0f64.into()));
            s.i(cmp);
            s.i(I::I32And);
        };
        // |single| `cmp` |d|, on the stack.
        let mag = |s: &mut Self, cmp: I<'static>| {
            s.i(I::LocalGet(b));
            s.i(I::F32ReinterpretI32);
            s.i(I::F64PromoteF32);
            s.i(I::F64Abs);
            s.i(I::LocalGet(d));
            s.i(I::F64Abs);
            s.i(cmp);
        };
        self.i(I::LocalGet(b));
        mode(self, 1, I::F64Lt);
        mode(self, 2, I::F64Gt);
        self.i(I::I32Or);
        mag(self, I::F64Lt);
        self.i(I::I32And);
        self.i(I::I32Add);
        mode(self, 1, I::F64Gt);
        mode(self, 2, I::F64Lt);
        self.i(I::I32Or);
        self.i(I::LocalGet(rc));
        self.i(I::I32Const(3));
        self.i(I::I32Eq);
        self.i(I::I32Or);
        mag(self, I::F64Gt);
        self.i(I::I32And);
        self.i(I::I32Sub);
        self.i(I::LocalSet(b));
        self.i(I::End);
    }

    /// Whether the f64 local `d` is in [lo, hi) (false for NaN), on the stack.
    fn in_range(&mut self, d: u32, lo: f64, hi: f64) {
        self.i(I::LocalGet(d));
        self.i(I::F64Const(lo.into()));
        self.i(I::F64Ge);
        self.i(I::LocalGet(d));
        self.i(I::F64Const(hi.into()));
        self.i(I::F64Lt);
        self.i(I::I32And);
    }

    /// The double (bits) a single in local `lx` widens to, on the stack: promote(x), or for a NaN
    /// quiet(x) widened (sign, 0x7ff8.., the payload << 29; wasm leaves a NaN's bits to the host).
    fn widen32(&mut self, lx: u32) {
        self.i(I::LocalGet(lx));
        self.i(I::I64ExtendI32U);
        self.i(I::I64Const(0x8000_0000));
        self.i(I::I64And);
        self.i(I::I64Const(32));
        self.i(I::I64Shl);
        self.i(I::I64Const(0x7ff8_0000_0000_0000));
        self.i(I::I64Or);
        self.i(I::LocalGet(lx));
        self.i(I::I32Const(0x7f_ffff));
        self.i(I::I32And);
        self.i(I::I64ExtendI32U);
        self.i(I::I64Const(29));
        self.i(I::I64Shl);
        self.i(I::I64Or);
        self.i(I::LocalGet(lx));
        self.i(I::F32ReinterpretI32);
        self.i(I::F64PromoteF32);
        self.i(I::I64ReinterpretF64);
        self.i(I::LocalGet(lx));
        self.i(I::I32Const(0x7fff_ffff));
        self.i(I::I32And);
        self.i(I::I32Const(0x7f80_0000));
        self.i(I::I32GtU);
        self.i(I::Select);
    }

    /// The double (bits) a single in local `lx` widens to with a NaN kept signalling or quiet, on
    /// the stack (runtime sse.rs widen_raw32): sign, 0x7ff0.., the payload << 29 for a NaN,
    /// else promote(x).
    fn widen_raw32(&mut self, lx: u32) {
        self.i(I::LocalGet(lx));
        self.i(I::I64ExtendI32U);
        self.i(I::I64Const(0x8000_0000));
        self.i(I::I64And);
        self.i(I::I64Const(32));
        self.i(I::I64Shl);
        self.i(I::I64Const(0x7ff0_0000_0000_0000));
        self.i(I::I64Or);
        self.i(I::LocalGet(lx));
        self.i(I::I32Const(0x7f_ffff));
        self.i(I::I32And);
        self.i(I::I64ExtendI32U);
        self.i(I::I64Const(29));
        self.i(I::I64Shl);
        self.i(I::I64Or);
        self.i(I::LocalGet(lx));
        self.i(I::F32ReinterpretI32);
        self.i(I::F64PromoteF32);
        self.i(I::I64ReinterpretF64);
        self.i(I::LocalGet(lx));
        self.i(I::I32Const(0x7fff_ffff));
        self.i(I::I32And);
        self.i(I::I32Const(0x7f80_0000));
        self.i(I::I32GtU);
        self.i(I::Select);
    }

    /// The x87's NaN of an arithmetic op on the doubles (bits) in i64 locals `a` and `b`, on the
    /// stack (runtime sse.rs x87_nan64): two NaNs: a QNaN over an SNaN, else the larger
    /// significand, quieted (equal: quiet(a & b)); one NaN quieted; none: the default NaN.
    fn x87_nan(&mut self, a: u32, b: u32) {
        const Q: i64 = 1 << 51;
        const M: i64 = (1 << 52) - 1;
        let quiet = |s: &mut Self, x: u32| {
            s.i(I::LocalGet(x));
            s.i(I::I64Const(Q));
            s.i(I::I64Or);
        };
        let frac = |s: &mut Self, x: u32| {
            s.i(I::LocalGet(x));
            s.i(I::I64Const(M));
            s.i(I::I64And);
        };
        let snan = |s: &mut Self, x: u32| {
            s.i(I::LocalGet(x));
            s.i(I::I64Const(Q));
            s.i(I::I64And);
            s.i(I::I64Eqz);
        };
        // both ? (sa != sb ? (sa ? B : A) : fa > fb ? A : fb > fa ? B : quiet(a & b)) : single
        quiet(self, b);
        quiet(self, a);
        snan(self, a);
        self.i(I::Select);
        quiet(self, a);
        quiet(self, b);
        self.i(I::LocalGet(a));
        self.i(I::LocalGet(b));
        self.i(I::I64And);
        self.i(I::I64Const(Q));
        self.i(I::I64Or);
        frac(self, b);
        frac(self, a);
        self.i(I::I64GtU);
        self.i(I::Select);
        frac(self, a);
        frac(self, b);
        self.i(I::I64GtU);
        self.i(I::Select);
        snan(self, a);
        snan(self, b);
        self.i(I::I32Ne);
        self.i(I::Select);
        // single: nan(a) ? A : nan(b) ? B : the default NaN
        quiet(self, a);
        quiet(self, b);
        self.i(I::I64Const(0xfff8_0000_0000_0000u64 as i64));
        self.i(I::LocalGet(b));
        self.nan64();
        self.i(I::Select);
        self.i(I::LocalGet(a));
        self.nan64();
        self.i(I::Select);
        self.i(I::LocalGet(a));
        self.nan64();
        self.i(I::LocalGet(b));
        self.nan64();
        self.i(I::I32And);
        self.i(I::Select);
    }

    /// The double (bits) X87::Arith's or X87::Com's source operand holds, on the stack: st(k),
    /// a single widened keeping a NaN signalling (`widen_raw32`), or a double's halves joined.
    /// Uses scratch `t`.
    fn x87_src(&mut self, src: FSrc) {
        match src {
            FSrc::St(k) => {
                self.st_addr(k);
                self.i(I::I64Load(ma(S_ST as u64, 3)));
            }
            FSrc::F32(v) => {
                let lx = self.l(v);
                self.widen_raw32(lx);
            }
            FSrc::Mem64(_) => unreachable!("tc-only m64 operand"),
            FSrc::F64(lo, hi) => {
                let (ll, lh) = (self.l(lo), self.l(hi));
                self.i(I::LocalGet(lh));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Const(32));
                self.i(I::I64Shl);
                self.i(I::LocalGet(ll));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Or);
            }
            FSrc::I32(v) => {
                let lx = self.l(v);
                self.i(I::LocalGet(lx));
                self.i(I::F64ConvertI32S);
                self.i(I::I64ReinterpretF64);
            }
        }
    }

    /// An Sd op's source double (bits), on the stack.
    fn sd_src(&mut self, src: SdSrc) {
        match src {
            SdSrc::Xmm(k) => {
                self.i(I::LocalGet(0));
                self.i(I::I64Load(ma(xmm_off(k, 0) as u64, 3)));
            }
            SdSrc::Mem(lo, hi) => self.x87_src(FSrc::F64(lo, hi)),
            // irsimd:
            SdSrc::F32(_) => unreachable!("wasm: cvtss2sd, cvtps2pd are tc only"),
            SdSrc::I32(v) => {
                let lx = self.l(v);
                self.i(I::LocalGet(lx));
                self.i(I::F64ConvertI32S);
                self.i(I::I64ReinterpretF64);
            }
        }
    }

    /// The scalar double ops (ir::Sd) on the state struct's XMM registers, branch-free but for
    /// the rare NaN fix-up. Scratch: w = xmm(d)'s double, y = the source's, r = the result.
    fn sd(&mut self, x: &Sd, lv: u32) {
        let (w, f, y, r) = (self.t + 2, self.t + 3, self.t + 4, self.t + 5);
        match *x {
            Sd::Arith(op, d, src) => {
                let at = xmm_off(d, 0) as u64;
                self.i(I::LocalGet(0));
                self.i(I::I64Load(ma(at, 3)));
                self.i(I::LocalSet(w));
                self.sd_src(src);
                self.i(I::LocalSet(y));
                match op {
                    SdOp::Add | SdOp::Sub | SdOp::Mul | SdOp::Div => {
                        self.i(I::LocalGet(w));
                        self.i(I::F64ReinterpretI64);
                        self.i(I::LocalGet(y));
                        self.i(I::F64ReinterpretI64);
                        self.i(match op {
                            SdOp::Add => I::F64Add,
                            SdOp::Sub => I::F64Sub,
                            SdOp::Mul => I::F64Mul,
                            _ => I::F64Div,
                        });
                        self.i(I::I64ReinterpretF64);
                        self.i(I::LocalSet(r));
                        // nan(w) ? quiet(w) : nan(y) ? quiet(y) : the default NaN (X87::Arith).
                        self.i(I::LocalGet(r));
                        self.nan64();
                        self.i(I::If(wasm_encoder::BlockType::Empty));
                        self.i(I::LocalGet(w));
                        self.i(I::I64Const(1 << 51));
                        self.i(I::I64Or);
                        self.i(I::LocalGet(y));
                        self.i(I::I64Const(1 << 51));
                        self.i(I::I64Or);
                        self.i(I::I64Const(0xfff8_0000_0000_0000u64 as i64));
                        self.i(I::LocalGet(y));
                        self.nan64();
                        self.i(I::Select);
                        self.i(I::LocalGet(w));
                        self.nan64();
                        self.i(I::Select);
                        self.i(I::LocalSet(r));
                        self.i(I::End);
                    }
                    SdOp::Min | SdOp::Max => {
                        self.i(I::LocalGet(w));
                        self.i(I::LocalGet(y));
                        self.i(I::LocalGet(w));
                        self.i(I::F64ReinterpretI64);
                        self.i(I::LocalGet(y));
                        self.i(I::F64ReinterpretI64);
                        self.i(if op == SdOp::Min { I::F64Lt } else { I::F64Gt });
                        self.i(I::Select);
                        self.i(I::LocalSet(r));
                    }
                    SdOp::Sqrt => {
                        self.i(I::LocalGet(y));
                        self.i(I::F64ReinterpretI64);
                        self.i(I::F64Sqrt);
                        self.i(I::I64ReinterpretF64);
                        self.i(I::LocalSet(r));
                        self.i(I::LocalGet(r));
                        self.nan64();
                        self.i(I::If(wasm_encoder::BlockType::Empty));
                        self.i(I::LocalGet(y));
                        self.i(I::I64Const(1 << 51));
                        self.i(I::I64Or);
                        self.i(I::I64Const(0xfff8_0000_0000_0000u64 as i64));
                        self.i(I::LocalGet(y));
                        self.nan64();
                        self.i(I::Select);
                        self.i(I::LocalSet(r));
                        self.i(I::End);
                    }
                    SdOp::Mov => {
                        self.i(I::LocalGet(y));
                        self.i(I::LocalSet(r));
                    }
                }
                self.i(I::LocalGet(0));
                self.i(I::LocalGet(r));
                self.i(I::I64Store(ma(at, 3)));
            }
            // irsimd: + ToF32.
            Sd::ArithHi(..) | Sd::ToF32(_) => {
                unreachable!("wasm: packed doubles, cvtsd2ss are tc only")
            }
            Sd::Cmp(d, src) => {
                self.i(I::LocalGet(0));
                self.i(I::I64Load(ma(xmm_off(d, 0) as u64, 3)));
                self.i(I::LocalSet(w));
                self.sd_src(src);
                self.i(I::LocalSet(y));
                let fw = |s: &mut Self| {
                    s.i(I::LocalGet(w));
                    s.i(I::F64ReinterpretI64);
                };
                let fy = |s: &mut Self| {
                    s.i(I::LocalGet(y));
                    s.i(I::F64ReinterpretI64);
                };
                // unordered ? 0x45 : w < y ? 1 : w == y ? 0x40 : 0
                self.i(I::I32Const(0x45));
                self.i(I::I32Const(1));
                self.i(I::I32Const(0x40));
                self.i(I::I32Const(0));
                fw(self);
                fy(self);
                self.i(I::F64Eq);
                self.i(I::Select);
                fw(self);
                fy(self);
                self.i(I::F64Lt);
                self.i(I::Select);
                fw(self);
                fw(self);
                self.i(I::F64Ne);
                fy(self);
                fy(self);
                self.i(I::F64Ne);
                self.i(I::I32Or);
                self.i(I::Select);
                self.i(I::LocalSet(lv));
            }
            Sd::ToI32(src, round) => {
                self.sd_src(src);
                self.i(I::F64ReinterpretI64);
                self.i(if round { I::F64Nearest } else { I::F64Trunc });
                self.i(I::LocalSet(f));
                // in range ? the integer : 0x8000_0000 (NaN fails the range test).
                self.i(I::LocalGet(f));
                self.i(I::I32TruncSatF64S);
                self.i(I::I32Const(i32::MIN));
                self.in_range(f, -2147483648.0, 2147483648.0);
                self.i(I::Select);
                self.i(I::LocalSet(lv));
            }
        }
    }

    /// x86's NaN test of the i64 (a double's bits) on the stack.
    fn nan64(&mut self) {
        self.i(I::I64Const(0x7fff_ffff_ffff_ffff));
        self.i(I::I64And);
        self.i(I::I64Const(0x7ff0_0000_0000_0000));
        self.i(I::I64GtU);
    }

    /// The x87 ops (ir::X87), on the stack in the state struct, branch-free. Doubles move as i64
    /// bits; a NaN from a conversion takes x86's bits (wasm leaves them to the host).
    fn x87(&mut self, x: &X87, lv: u32) {
        let (t, t2, w) = (self.t, self.t + 1, self.t + 2);
        let st = ma(S_ST as u64, 3);
        match *x {
            X87::PushF32(v) => {
                let lx = self.l(v);
                self.widen32(lx);
                self.i(I::LocalSet(w));
                self.push(t, t2, w);
            }
            X87::PushF64(lo, hi) => {
                let (ll, lh) = (self.l(lo), self.l(hi));
                self.i(I::LocalGet(lh));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Const(32));
                self.i(I::I64Shl);
                self.i(I::LocalGet(ll));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Or);
                self.i(I::LocalSet(w));
                self.push(t, t2, w);
            }
            X87::PushSt(k) => {
                self.st_addr(k);
                self.i(I::I64Load(st));
                self.i(I::LocalSet(w));
                self.push(t, t2, w);
            }
            X87::SetSt(k) => {
                self.st_addr(k);
                self.st_addr(0);
                self.i(I::I64Load(st));
                self.i(I::I64Store(st));
            }
            X87::Pop => {
                // top == 8 ? 8 : top + 1
                self.i(I::LocalGet(0));
                self.i(I::LocalGet(0));
                self.i(I::I32Load(ma(S_FTOP as u64, 2)));
                self.i(I::LocalTee(t));
                self.i(I::I32Const(1));
                self.i(I::I32Add);
                self.i(I::I32Const(8));
                self.i(I::LocalGet(t));
                self.i(I::I32Const(8));
                self.i(I::I32Ne);
                self.i(I::Select);
                self.i(I::I32Store(ma(S_FTOP as u64, 2)));
            }
            X87::St0F32 => {
                self.st_addr(0);
                self.i(I::I64Load(st));
                self.i(I::LocalSet(w));
                if self.mode == X87Mode::Generic {
                    self.st0_f32_rc(t, t2, w);
                } else {
                    // RC nearest (the region's mode): the demotion.
                    self.i(I::LocalGet(w));
                    self.i(I::F64ReinterpretI64);
                    self.i(I::F32DemoteF64);
                    self.i(I::I32ReinterpretF32);
                    self.i(I::LocalSet(t2));
                }
                // quiet: sign, 0x7fc00000, the payload's top 22 bits.
                self.i(I::LocalGet(w));
                self.i(I::I64Const(32));
                self.i(I::I64ShrU);
                self.i(I::I32WrapI64);
                self.i(I::I32Const(0x8000_0000u32 as i32));
                self.i(I::I32And);
                self.i(I::I32Const(0x7fc0_0000));
                self.i(I::I32Or);
                self.i(I::LocalGet(w));
                self.i(I::I64Const(29));
                self.i(I::I64ShrU);
                self.i(I::I32WrapI64);
                self.i(I::I32Const(0x7f_ffff));
                self.i(I::I32And);
                self.i(I::I32Or);
                self.i(I::LocalGet(t2));
                self.i(I::LocalGet(w));
                self.nan64();
                self.i(I::Select);
                self.i(I::LocalSet(lv));
            }
            X87::St0Lo | X87::St0Hi => {
                self.st_addr(0);
                self.i(I::I64Load(st));
                if *x == X87::St0Hi {
                    self.i(I::I64Const(32));
                    self.i(I::I64ShrU);
                }
                self.i(I::I32WrapI64);
                self.i(I::LocalSet(lv));
            }
            X87::PushI32(v) => {
                let lx = self.l(v);
                self.i(I::LocalGet(lx));
                self.i(I::F64ConvertI32S);
                self.i(I::I64ReinterpretF64);
                self.i(I::LocalSet(w));
                self.push(t, t2, w);
            }
            // irsimd: + fxam, fprem, fprem1.
            X87::LoadF64(_) | X87::StoreF64(_) => unreachable!("tc-only m64 operand"),
            X87::PushF80(..)
            | X87::Patan
            | X87::Rt(_)
            | X87::Xam
            | X87::Prem(_)
            | X87::Comi(_)
            | X87::Cmov(..) => {
                unreachable!(
                    "wasm: fld m80, fpatan, f2xm1, fscale, fyl2x(p1), fxam, fprem, fcomi, fcmov are tc only"
                )
            }
            X87::PushI64(lo, hi) => {
                let (ll, lh) = (self.l(lo), self.l(hi));
                self.i(I::LocalGet(lh));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Const(32));
                self.i(I::I64Shl);
                self.i(I::LocalGet(ll));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Or);
                // Round to nearest, ties to even (wasm's conversion, as Rust's `as`).
                self.i(I::F64ConvertI64S);
                self.i(I::I64ReinterpretF64);
                self.i(I::LocalSet(w));
                self.push(t, t2, w);
            }
            X87::Xch(k) => {
                // t2 = &st(0), t = &st(k), w = st(k); st(k) = st(0); st(0) = w.
                self.st_addr(0);
                self.i(I::LocalSet(t2));
                self.st_addr(k);
                self.i(I::LocalSet(t));
                self.i(I::LocalGet(t));
                self.i(I::I64Load(st));
                self.i(I::LocalSet(w));
                self.i(I::LocalGet(t));
                self.i(I::LocalGet(t2));
                self.i(I::I64Load(st));
                self.i(I::I64Store(st));
                self.i(I::LocalGet(t2));
                self.i(I::LocalGet(w));
                self.i(I::I64Store(st));
            }
            X87::St0I16 | X87::St0I32 => {
                let d = self.t + 3;
                self.st0_round();
                let (lo, hi, min) = if *x == X87::St0I16 {
                    (-32768.0, 32768.0, i16::MIN as i32)
                } else {
                    (-2147483648.0, 2147483648.0, i32::MIN)
                };
                self.i(I::LocalGet(d));
                self.i(I::I32TruncSatF64S);
                self.i(I::I32Const(min));
                self.in_range(d, lo, hi);
                self.i(I::Select);
                self.i(I::LocalSet(lv));
            }
            X87::Arith(op, d, src) => {
                // t2 = &st(d); x = st(d); y = the source; (a, b) = the interpreter's operands
                // (reversed for fsubr/fdivr); r = a op b, a NaN fixed to x86's; st(d) = r.
                let (y, r) = (self.t + 4, self.t + 5);
                self.st_addr(d);
                self.i(I::LocalSet(t2));
                self.i(I::LocalGet(t2));
                self.i(I::I64Load(st));
                self.i(I::LocalSet(w));
                self.x87_src(src);
                self.i(I::LocalSet(y));
                let (a, b) = if matches!(op, FOp::SubR | FOp::DivR) {
                    (y, w)
                } else {
                    (w, y)
                };
                self.i(I::LocalGet(a));
                self.i(I::F64ReinterpretI64);
                self.i(I::LocalGet(b));
                self.i(I::F64ReinterpretI64);
                self.i(match op {
                    FOp::Add => I::F64Add,
                    FOp::Sub | FOp::SubR => I::F64Sub,
                    FOp::Mul => I::F64Mul,
                    FOp::Div | FOp::DivR => I::F64Div,
                });
                self.i(I::I64ReinterpretF64);
                self.i(I::LocalSet(r));
                let xop = match op {
                    FOp::Add => X87_ADD,
                    FOp::Sub | FOp::SubR => X87_SUB,
                    FOp::Mul => X87_MUL,
                    FOp::Div | FOp::DivR => X87_DIV,
                };
                self.x87_pc(xop, a, b, r);
                // A NaN result: wasm leaves its bits to the host, so pick the x87's (x87_nan;
                // not SSE's rule). Rare: off the common path.
                self.i(I::LocalGet(r));
                self.nan64();
                self.i(I::If(wasm_encoder::BlockType::Empty));
                self.x87_nan(a, b);
                self.i(I::LocalSet(r));
                self.i(I::End);
                self.i(I::LocalGet(t2));
                self.i(I::LocalGet(r));
                self.i(I::I64Store(st));
            }
            X87::Un(op) => {
                // t2 = &st(0); w = st(0); st(0) = op w (ir::X87::Un).
                let r = self.t + 5;
                self.st_addr(0);
                self.i(I::LocalSet(t2));
                self.i(I::LocalGet(t2));
                self.i(I::I64Load(st));
                self.i(I::LocalSet(w));
                match op {
                    FUn::Chs | FUn::Abs => {
                        self.i(I::LocalGet(w));
                        if op == FUn::Chs {
                            self.i(I::I64Const(i64::MIN));
                            self.i(I::I64Xor);
                        } else {
                            self.i(I::I64Const(i64::MAX));
                            self.i(I::I64And);
                        }
                        self.i(I::LocalSet(r));
                    }
                    FUn::Sqrt => {
                        self.i(I::LocalGet(w));
                        self.i(I::F64ReinterpretI64);
                        self.i(I::F64Sqrt);
                        self.i(I::I64ReinterpretF64);
                        self.i(I::LocalSet(r));
                        self.x87_pc(X87_SQRT, w, w, r);
                        // A NaN result takes x86's bits: nan(w) ? quiet(w) : the default NaN.
                        self.i(I::LocalGet(r));
                        self.nan64();
                        self.i(I::If(wasm_encoder::BlockType::Empty));
                        self.i(I::LocalGet(w));
                        self.i(I::I64Const(1 << 51));
                        self.i(I::I64Or);
                        self.i(I::I64Const(0xfff8_0000_0000_0000u64 as i64));
                        self.i(I::LocalGet(w));
                        self.nan64();
                        self.i(I::Select);
                        self.i(I::LocalSet(r));
                        self.i(I::End);
                    }
                    FUn::Round => {
                        // r = st(0) rounded by RC (st0_round: t, t + 3), a NaN quieted.
                        self.st0_round();
                        self.i(I::LocalGet(self.t + 3));
                        self.i(I::I64ReinterpretF64);
                        self.i(I::LocalSet(r));
                        self.i(I::LocalGet(w));
                        self.i(I::I64Const(1 << 51));
                        self.i(I::I64Or);
                        self.i(I::LocalGet(r));
                        self.i(I::LocalGet(w));
                        self.nan64();
                        self.i(I::Select);
                        self.i(I::LocalSet(r));
                    }
                    FUn::Sin | FUn::Cos | FUn::Tan => {
                        unreachable!("wasm: fsin, fcos, fptan are tc only")
                    }
                }
                self.i(I::LocalGet(t2));
                self.i(I::LocalGet(r));
                self.i(I::I64Store(st));
            }
            X87::Com(src) => {
                // w = st(0), y = the source; st(0) < y ? C0 : == ? C3 : > ? 0 : C3|C2|C0
                // (unordered; runtime fpu.rs FPU::compared).
                let y = self.t + 4;
                self.st_addr(0);
                self.i(I::I64Load(st));
                self.i(I::LocalSet(w));
                self.x87_src(src);
                self.i(I::LocalSet(y));
                self.i(I::I32Const(0x100));
                self.i(I::I32Const(0x4000));
                self.i(I::I32Const(0));
                self.i(I::I32Const(0x4500));
                for c in [I::F64Gt, I::F64Eq, I::F64Lt] {
                    self.i(I::LocalGet(w));
                    self.i(I::F64ReinterpretI64);
                    self.i(I::LocalGet(y));
                    self.i(I::F64ReinterpretI64);
                    self.i(c);
                    self.i(I::Select);
                }
                self.i(I::LocalSet(lv));
            }
            X87::St0I64Lo | X87::St0I64Hi => {
                let d = self.t + 3;
                self.st0_round();
                self.i(I::LocalGet(d));
                self.i(I::I64TruncSatF64S);
                self.i(I::I64Const(i64::MIN));
                self.in_range(d, -9.223372036854775808e18, 9.223372036854775808e18);
                self.i(I::Select);
                if *x == X87::St0I64Hi {
                    self.i(I::I64Const(32));
                    self.i(I::I64ShrU);
                }
                self.i(I::I32WrapI64);
                self.i(I::LocalSet(lv));
            }
        }
    }

    /// Push the double (bits) in local `w`: top == 0 ? nothing (st[0] keeps its value) : st[top
    /// - 1] = w, top - 1. Uses scratch `t`, `t2`.
    fn push(&mut self, t: u32, t2: u32, w: u32) {
        let st = ma(S_ST as u64, 3);
        self.i(I::LocalGet(0));
        self.i(I::I32Load(ma(S_FTOP as u64, 2)));
        self.i(I::LocalTee(t));
        self.i(I::I32Const(1));
        self.i(I::I32Sub);
        self.i(I::I32Const(0));
        self.i(I::LocalGet(t));
        self.i(I::Select);
        self.i(I::LocalSet(t2));
        // The address of st[t2], then t != 0 ? w : st[t2].
        self.i(I::LocalGet(0));
        self.i(I::LocalGet(t2));
        self.i(I::I32Const(3));
        self.i(I::I32Shl);
        self.i(I::I32Add);
        self.i(I::LocalGet(w));
        self.i(I::LocalGet(0));
        self.i(I::LocalGet(t2));
        self.i(I::I32Const(3));
        self.i(I::I32Shl);
        self.i(I::I32Add);
        self.i(I::I64Load(st));
        self.i(I::LocalGet(t));
        self.i(I::Select);
        self.i(I::I64Store(st));
        self.store_state(S_FTOP, |s| s.i(I::LocalGet(t2)));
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
        if self.o.chain.is_some() && self.chain(x) {
            return;
        }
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

    /// The rest of an exit whose target may be a region: a tail call of chain.rs's helper for
    /// it. False if the exit is the host's (or may be: an exit from inline calls, when they
    /// don't fit in the chain's), which the caller then emits.
    fn chain(&mut self, x: &Exit) -> bool {
        let helper = match x.kind {
            EXIT_NEXT => chain::NEXT,
            EXIT_JUMP => chain::JUMP,
            EXIT_CALL => chain::CALL,
            // From an inline call it returned to another address than its call pushed.
            EXIT_RET if x.frame == 0 => chain::RET,
            _ => return false,
        };
        let frame = match self.frames.get(x.frame as usize) {
            Some(f) if f.len() <= chain::PUSH_MAX => f.clone(),
            _ => return false,
        };
        if !frame.is_empty() {
            self.i(I::LocalGet(0));
            self.i(I::I32Const(frame.len() as i32));
            for k in 0..chain::PUSH_MAX {
                self.i(I::I32Const(frame.get(k).copied().unwrap_or(0) as i32));
            }
            self.i(I::Call(F_CHAIN + chain::PUSH));
            self.i(I::If(BlockType::Empty));
        }
        let l = self.l(x.pc);
        self.i(I::LocalGet(0));
        self.i(I::LocalGet(l));
        self.i(I::I32Const(x.at as i32));
        if helper == chain::CALL {
            self.i(I::I32Const(x.next as i32));
        }
        self.i(I::ReturnCall(F_CHAIN + helper));
        if !frame.is_empty() {
            self.i(I::End);
        }
        frame.is_empty()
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

    /// A group's code-page map check (`store_groups`): the pages of root + lo and root + hi.
    fn group_check(&mut self, cm: u32, root: Option<V>, lo: i32, hi: i32) {
        let go = self.o.guest_off;
        for (k, off) in [lo, hi].into_iter().enumerate() {
            match root {
                Some(r) => {
                    let lr = self.l(r);
                    self.i(I::LocalGet(lr));
                    self.i(I::I32Const(off));
                    self.i(I::I32Add);
                    self.i(I::I32Const(12));
                    self.i(I::I32ShrU);
                    self.i(I::I32Const(cm as i32));
                    self.i(I::I32Or);
                }
                None => self.i(I::I32Const((off as u32 >> 12 | cm) as i32)),
            }
            self.i(I::I32Load8U(ma(go, 0)));
            if k == 1 {
                self.i(I::I32Or);
            }
        }
        self.i(I::If(BlockType::Empty));
        self.i(I::LocalGet(0));
        self.i(I::I32Const(1));
        self.i(I::I32Store(ma(S_CW as u64, 2)));
        self.i(I::End);
    }

    fn range_test(&mut self, local: u32, lo: u32, span: u32) {
        self.i(I::LocalGet(local));
        self.i(I::I32Const(lo as i32));
        self.i(I::I32Sub);
        self.i(I::I32Const(span as i32));
        self.i(I::I32LtU);
    }

    /// Most guest writes land outside the entire region. Put the exact tests
    /// inside the if: computing them eagerly would still scan every range.
    fn in_ranges(&mut self, local: u32, ranges: &[(u32, u32)]) {
        let bounds = span(ranges);
        if let Some((lo, hi)) = bounds {
            self.range_test(local, lo, hi - lo);
            self.i(I::If(BlockType::Result(ValType::I32)));
        }
        for (i, &(a, n)) in ranges.iter().enumerate() {
            self.range_test(local, a, n);
            if i != 0 {
                self.i(I::I32Or);
            }
        }
        if bounds.is_some() {
            self.i(I::Else);
            self.i(I::I32Const(0));
            self.i(I::End);
        }
    }

    fn block(&mut self, b: &Block, depth: u32) {
        // The difftest logs each store through the host: no groups there.
        let groups = match self.o.code_map {
            Some(_) if !self.o.log_stores => store_groups(&b.ops),
            _ => StoreGroups::default(),
        };
        let mut next_check = 0;
        for (v, op) in b.ops.iter().enumerate() {
            while let Some(&(at, root, lo, hi)) = groups.checks.get(next_check)
                && at == v
            {
                let cm = self.o.code_map.expect("groups only with a code map");
                self.group_check(cm, root, lo, hi);
                GROUP_CHECKS.fetch_add(1, Relaxed);
                next_check += 1;
            }
            let grouped = groups.grouped.get(v).copied().unwrap_or(false);
            self.op(v as u32, op, depth, grouped);
        }
    }

    /// `grouped`: a store whose code-page map check its group made (`store_groups`).
    fn op(&mut self, v: u32, op: &Op, depth: u32, grouped: bool) {
        let go = self.o.guest_off;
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
            Op::InRanges(x, ranges) => {
                self.in_ranges(self.l(*x), ranges);
                self.i(I::LocalSet(lv));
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
            Op::Bin(Bin::MulHU, x, y) => {
                let (lx, ly) = (self.l(*x), self.l(*y));
                self.i(I::LocalGet(lx));
                self.i(I::I64ExtendI32U);
                self.i(I::LocalGet(ly));
                self.i(I::I64ExtendI32U);
                self.i(I::I64Mul);
                self.i(I::I64Const(32));
                self.i(I::I64ShrU);
                self.i(I::I32WrapI64);
                self.i(I::LocalSet(lv));
            }
            Op::Bin(bo @ (Bin::FEq | Bin::FLt | Bin::FLe | Bin::FUno), x, y) => {
                let (lx, ly) = (self.l(*x), self.l(*y));
                if matches!(bo, Bin::FUno) {
                    // x != x or y != y.
                    for l in [lx, ly] {
                        self.i(I::LocalGet(l));
                        self.i(I::F32ReinterpretI32);
                        self.i(I::LocalGet(l));
                        self.i(I::F32ReinterpretI32);
                        self.i(I::F32Ne);
                    }
                    self.i(I::I32Or);
                } else {
                    self.i(I::LocalGet(lx));
                    self.i(I::F32ReinterpretI32);
                    self.i(I::LocalGet(ly));
                    self.i(I::F32ReinterpretI32);
                    self.i(match bo {
                        Bin::FEq => I::F32Eq,
                        Bin::FLt => I::F32Lt,
                        _ => I::F32Le,
                    });
                }
                self.i(I::LocalSet(lv));
            }
            Op::Bin(bo @ (Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv), x, y) => {
                let (lx, ly) = (self.l(*x), self.l(*y));
                self.i(I::LocalGet(lx));
                self.i(I::F32ReinterpretI32);
                self.i(I::LocalGet(ly));
                self.i(I::F32ReinterpretI32);
                self.i(match bo {
                    Bin::FAdd => I::F32Add,
                    Bin::FSub => I::F32Sub,
                    // irsimd: divss, divps (jit_supported keeps them out of JIT regions).
                    Bin::FDiv => I::F32Div,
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
                    Bin::MulHS
                    | Bin::MulHU
                    | Bin::FAdd
                    | Bin::FSub
                    | Bin::FMul
                    | Bin::FDiv
                    | Bin::FEq
                    | Bin::FLt
                    | Bin::FLe
                    | Bin::FUno => I::Unreachable,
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
            Op::I32ToF32(x) => {
                let lx = self.l(*x);
                self.i(I::LocalGet(lx));
                self.i(I::F32ConvertI32S);
                self.i(I::I32ReinterpretF32);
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
            Op::X87(x) => self.x87(x, lv),
            Op::Sd(x) => self.sd(x, lv),
            Op::Select(c, a, bb) => {
                let (la, lb, lc) = (self.l(*a), self.l(*bb), self.l(*c));
                self.i(I::LocalGet(la));
                self.i(I::LocalGet(lb));
                self.i(I::LocalGet(lc));
                self.i(I::Select);
                self.i(I::LocalSet(lv));
            }
            // tc only: the JIT falls back on div and idiv (front.rs `lower`), whose divide
            // error would leave a region before its first instruction.
            Op::Div { .. } => unreachable!("wasm: ir::Op::Div is tc-only"),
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
                // Into a page of compiled code (or the page before one, for a store that
                // runs into it): flag it for the host (S_CW).
                // The map's address goes into the index (`cm | page`), not the load's
                // offset: an offset past the memory's guard costs Cranelift a bounds check
                // at every store; a 32-bit index at the store's own offset needs none.
                if grouped {
                    GROUPED_STORES.fetch_add(1, Relaxed);
                } else if let Some(cm) = self.o.code_map {
                    debug_assert_eq!(cm & 0xF_FFFF, 0, "code map not 1 MiB aligned");
                    STORE_CHECKS.fetch_add(1, Relaxed);
                    self.i(I::LocalGet(la));
                    self.i(I::I32Const(12));
                    self.i(I::I32ShrU);
                    self.i(I::I32Const(cm as i32));
                    self.i(I::I32Or);
                    self.i(I::I32Load8U(ma(go, 0)));
                    self.i(I::If(BlockType::Empty));
                    self.i(I::LocalGet(0));
                    self.i(I::I32Const(1));
                    self.i(I::I32Store(ma(S_CW as u64, 2)));
                    self.i(I::End);
                }
            }
            Op::Spin(_) => unreachable!("wasm: spin checks are tc only"),
            Op::Barrier => unreachable!("wasm: loop barriers are tc only"),
            Op::Stmxcsr => {
                self.i(I::LocalGet(0));
                self.i(I::I32Load(ma(S_MXCSR as u64, 2)));
                self.i(I::LocalSet(lv));
            }
            Op::Rdtsc
            | Op::RdtscHi(_)
            | Op::Bcd { .. }
            | Op::BcdHi(_)
            | Op::RtF32(..)
            | Op::FCmp64(..)
            | Op::FpuImage(..)
            | Op::F32ToI32Near(_)
            // irsimd: sqrtss, sqrtps.
            | Op::F32Sqrt(_)
            | Op::Load128(_)
            | Op::Load64(_)
            | Op::Store64(..)
            | Op::Store128(..)
            | Op::Packed { .. }
            | Op::PackedLane { .. }
            | Op::Ldmxcsr(_)
            | Op::Fence
            | Op::Count(_)
            | Op::Cov { .. }
            | Op::Swap { .. }
            | Op::Locked { .. }
            | Op::CmpXchg { .. }
            | Op::CmpXchg8 { .. }
            | Op::CmpXchg8Hi(_)
            | Op::PortIn(_)
            | Op::MaskMov { .. }
            | Op::RepStr { .. }
            | Op::Dos { .. }
            | Op::DosDue
            | Op::SegBase(_)
            | Op::DivError { .. } => {
                unreachable!(
                    "wasm: rdtsc, the decimal adjusts, rcp/rsqrt, cmppd, the x87 images, cvtps2dq, sqrtss/ps, ldmxcsr, the packed byte and word forms, maskmov, fences, atomic xchg and locked ops, port reads, rep movs and stos, divide errors, flat DOS programs' ops, counts are tc only"
                )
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

fn function(r: &Region, o: &Options, id: Option<u32>) -> Function {
    let nvals = r.blocks.iter().map(|b| b.ops.len()).max().unwrap_or(0) as u32;
    let vb = L_SLOTS + r.slots;
    let locals = vec![
        (vb - 1 + nvals + 2, ValType::I32),
        (1, ValType::I64),
        (1, ValType::F64),
        (2, ValType::I64),
    ];
    let f = Function::new(locals);
    let mut fx = Fx {
        f,
        o,
        vb,
        frames: &r.frames,
        slots: r.slots,
        nblocks: r.blocks.len() as u32,
        t: vb + nvals,
        mode: r.x87,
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
    if let Some(id) = id {
        // Which region runs, for the host's calls and a fault, and the instructions the chain's
        // regions before it ran.
        fx.store_state(S_CUR, |s| s.i(I::I32Const(id as i32)));
        fx.i(I::LocalGet(0));
        fx.i(I::I32Load(ma(S_COUNT as u64, 2)));
        fx.i(I::LocalSet(L_CNT));
    }
    // After S_CUR: a mode exit at a chained region's entry is that region's (lib.rs cw_exit).
    fx.mode_entry(r.pc);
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

/// The one interval [lo, hi) that holds every (start, length) range, for `in_ranges`. The front
/// end has already included the store width, so a range can cross zero (a dword overlapping code
/// at 0) or end at 2^32: None then, and only the exact wrapping tests are emitted.
pub(crate) fn span(ranges: &[(u32, u32)]) -> Option<(u32, u32)> {
    ranges.iter().try_fold((u32::MAX, 0), |(lo, hi), &(a, n)| {
        Some((lo.min(a), hi.max(a.checked_add(n)?)))
    })
}
