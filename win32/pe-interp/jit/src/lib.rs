//! JIT spike (deusex-web traces/jit-spike-2026-12-17.md): the interpreter's block hook runs hot
//! basic blocks as wasm compiled by wasmtime (Cranelift).
//!
//! THESEUS_JIT=1 runs them; =2 is the difftest: each JIT'd block execution is first run by the
//! interpreter (memory writes undone), then by the JIT, and registers, flags, the exit and the
//! bytes the interpreter wrote are compared. THESEUS_JIT_HOT (default 50) is the compile
//! threshold; THESEUS_JIT_PERFMAP=1 writes /tmp/perf-<pid>.map; THESEUS_JIT_DUMP=<file> writes
//! the compiled blocks (pc, executions, code bytes) at exit, hottest first, for the AOT bench.
//!
//! Natively the wasm memory *is* the guest memory: wasmtime takes the runtime's 4 GiB
//! allocation (plus its 64 KiB tail as the guard) through a MemoryCreator, so guest accesses
//! compile to a plain load/store off the base with no bounds check. Each thread's CPU state
//! struct is a 128-byte slot in the guest's top 64 KiB (0xFFFF0000-, never user memory on
//! Windows), copied from and back to the Context around each block.

pub mod ir;
pub mod llvm;
pub mod rust;
pub mod wasm;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use iced_x86::{Instruction, InstructionInfoFactory, OpAccess, Register};
use runtime::Context;
use runtime::interp_api::{BlockExit, Flow, set_block_hook, step_instr, translated_at};
use wasmtime::{
    Caller, Config, Engine, Extern, Func, Instance, LinearMemory, Memory, MemoryCreator,
    MemoryType, Module, Store, TypedFunc,
};

static MODE: AtomicU32 = AtomicU32::new(0);
static HOT: AtomicU32 = AtomicU32::new(50);
static BASE: AtomicUsize = AtomicUsize::new(0);
static SLOTS: AtomicU32 = AtomicU32::new(0);
const SLOT_BASE: u32 = 0xFFFF_0000;

/// One compiled block, for the report and the dump.
struct Rec {
    pc: u32,
    bytes: Box<[u8]>,
    n: u32,
    lowered: u32,
    fallbacks: u32,
    ops: u32,
    execs: &'static AtomicU64,
    instrs: &'static AtomicU64,
}

static RECS: Mutex<Vec<Rec>> = Mutex::new(Vec::new());
static COMPILES: AtomicU64 = AtomicU64::new(0);
static NS_LOWER: AtomicU64 = AtomicU64::new(0);
static NS_MODULE: AtomicU64 = AtomicU64::new(0);
static NS_INST: AtomicU64 = AtomicU64::new(0);
static WASM_BYTES: AtomicU64 = AtomicU64::new(0);
static STALE: AtomicU64 = AtomicU64::new(0);
static FALLBACK_CALLS: AtomicU64 = AtomicU64::new(0);
static DIFF_RUNS: AtomicU64 = AtomicU64::new(0);
static DIFF_BAD: AtomicU64 = AtomicU64::new(0);
static DIFF_SKIP: AtomicU64 = AtomicU64::new(0);

pub fn install() {
    let mode = envvar::var("THESEUS_JIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if mode == 0 {
        return;
    }
    if let Some(h) = envvar::var("THESEUS_JIT_HOT")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        HOT.store(h, Relaxed);
    }
    MODE.store(mode, Relaxed);
    set_block_hook(hook);
    unsafe extern "C" {
        fn atexit(cb: extern "C" fn()) -> i32;
    }
    unsafe { atexit(report) };
}

// ---- wasmtime: the guest memory as a wasm memory.

struct GuestMem(usize);
unsafe impl LinearMemory for GuestMem {
    fn byte_size(&self) -> usize {
        1 << 32
    }
    fn byte_capacity(&self) -> usize {
        1 << 32
    }
    fn grow_to(&mut self, new_size: usize) -> wasmtime::Result<()> {
        if new_size <= 1 << 32 {
            Ok(())
        } else {
            Err(wasmtime::format_err!("the guest memory doesn't grow"))
        }
    }
    fn as_ptr(&self) -> *mut u8 {
        self.0 as *mut u8
    }
}

pub struct Creator;
unsafe impl MemoryCreator for Creator {
    fn new_memory(
        &self,
        _ty: MemoryType,
        _minimum: usize,
        _maximum: Option<usize>,
        reserved: Option<usize>,
        guard: usize,
    ) -> Result<Box<dyn LinearMemory>, String> {
        // The runtime's allocation: 4 GiB plus runtime::memory NATIVE_TAIL (64 KiB).
        if reserved.unwrap_or(1 << 32) > 1 << 32 || guard > 64 << 10 {
            return Err(format!(
                "guest memory: reservation {reserved:?} guard {guard}"
            ));
        }
        Ok(Box::new(GuestMem(BASE.load(Relaxed))))
    }
}

/// The guest memory's base, for the engine's memory (the bench's own allocation).
pub fn set_guest_base(base: usize) {
    BASE.store(base, Relaxed);
}

pub fn engine() -> &'static Engine {
    static E: OnceLock<Engine> = OnceLock::new();
    E.get_or_init(|| {
        let mut c = Config::new();
        c.memory_reservation(1 << 32)
            .memory_guard_size(64 << 10)
            .memory_reservation_for_growth(0)
            .memory_may_move(false)
            .with_host_memory(Arc::new(Creator))
            .cranelift_opt_level(wasmtime::OptLevel::Speed);
        if envvar::var_os("THESEUS_JIT_PERFMAP").is_some() {
            c.profiler(wasmtime::ProfilingStrategy::PerfMap);
        }
        Engine::new(&c).expect("wasmtime engine")
    })
}

/// The guest memory as a wasm memory of `store`. Not `Memory::new`: wasmtime 47 creates host
/// memories with its default creator, whatever `with_host_memory` says (trampoline/memory.rs
/// create_memory); a memory a module defines goes through the configured creator.
pub fn guest_memory<T>(store: &mut Store<T>) -> Memory {
    use wasm_encoder::{ExportKind, ExportSection, MemorySection, Module as M};
    let mut m = M::new();
    let mut mems = MemorySection::new();
    mems.memory(wasm_encoder::MemoryType {
        minimum: 65536,
        maximum: Some(65536),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&mems);
    let mut ex = ExportSection::new();
    ex.export("mem", ExportKind::Memory, 0);
    m.section(&ex);
    let module = Module::new(store.engine(), m.finish()).expect("memory module");
    let inst = Instance::new(&mut *store, &module, &[]).expect("memory instance");
    let mem = inst.get_memory(&mut *store, "mem").expect("mem");
    assert_eq!(
        mem.data_ptr(&*store) as usize,
        BASE.load(Relaxed),
        "the wasm memory must be the guest memory"
    );
    mem
}

// ---- Per thread.

struct HostData {
    ctx: *mut Context,
    slot: *mut u8,
    instrs: Vec<Arc<[Instruction]>>,
    cur: usize,
    stop: Option<(u32, u32, Flow)>,
    limits: wasmtime::StoreLimits,
}

struct Compiled {
    pc: u32,
    bytes: Box<[u8]>,
    func: TypedFunc<i32, i32>,
    execs: &'static AtomicU64,
    instrs: &'static AtomicU64,
}

enum Ent {
    Count(u32),
    Never,
    Done(usize),
}

struct Jit {
    store: Store<HostData>,
    mem: Memory,
    fallback: Func,
    slot_addr: u32,
    map: HashMap<u32, Ent>,
    /// Direct-mapped pc -> compiled index + 1, in front of `map`.
    fast: Vec<(u32, u32)>,
    blocks: Vec<Compiled>,
}

thread_local! {
    static JIT: RefCell<Option<Jit>> = const { RefCell::new(None) };
}

const FAST: usize = 4096;
fn fast_slot(pc: u32) -> usize {
    (pc.wrapping_mul(0x9E37_79B1) >> 20) as usize
}

impl Jit {
    fn new(ctx: &Context) -> Jit {
        let base = ctx.memory.as_ptr() as usize;
        BASE.store(base, Relaxed);
        // The guest's top 64 KiB is past GUEST_SIZE, which winapi's guard (crash.rs guard_guest)
        // maps PROT_NONE: open it again for the state slots.
        static OPEN: std::sync::Once = std::sync::Once::new();
        OPEN.call_once(|| {
            unsafe extern "C" {
                fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
            }
            // The allocation isn't page aligned: whole pages around the slots.
            let from = (base + SLOT_BASE as usize) & !0xfff;
            let r = unsafe { mprotect(from as *mut u8, (1 << 16) + 0x1000, 3) };
            assert!(r == 0, "JIT spike: mprotect of the state slots failed");
        });
        let k = SLOTS.fetch_add(1, Relaxed);
        assert!(k < (1 << 16) / 128, "JIT spike: out of state slots");
        let slot_addr = SLOT_BASE + k * 128;
        let mut store = Store::new(
            engine(),
            HostData {
                ctx: std::ptr::null_mut(),
                slot: (base + slot_addr as usize) as *mut u8,
                instrs: Vec::new(),
                cur: 0,
                stop: None,
                limits: wasmtime::StoreLimitsBuilder::new()
                    .instances(1 << 20)
                    .memories(1 << 20)
                    .tables(1 << 20)
                    .build(),
            },
        );
        // One instance per block: past wasmtime's default limit (10,000 per store).
        store.limiter(|d| &mut d.limits);
        let mem = guest_memory(&mut store);
        let fallback = Func::wrap(&mut store, fallback);
        Jit {
            store,
            mem,
            fallback,
            slot_addr,
            map: HashMap::new(),
            fast: vec![(0, 0); FAST],
            blocks: Vec::new(),
        }
    }

    fn compile(&mut self, ctx: &Context, pc: u32) -> Option<usize> {
        let t0 = Instant::now();
        let d = ir::decode_block(
            pc,
            |a| ctx.memory.read::<[u8; 15]>(a),
            |a| translated_at(ctx, a),
        );
        if d.instrs.is_empty() {
            return None;
        }
        let low = ir::lower(&d);
        let bytes = wasm::emit(&low.ops, 0, false);
        let t1 = Instant::now();
        let module = Module::new(engine(), &bytes).expect("wasm module");
        let t2 = Instant::now();
        let inst = Instance::new(
            &mut self.store,
            &module,
            &[Extern::Memory(self.mem), Extern::Func(self.fallback)],
        )
        .expect("instance");
        let func = inst
            .get_typed_func::<i32, i32>(&mut self.store, "b")
            .expect("b");
        let t3 = Instant::now();
        NS_LOWER.fetch_add((t1 - t0).as_nanos() as u64, Relaxed);
        NS_MODULE.fetch_add((t2 - t1).as_nanos() as u64, Relaxed);
        NS_INST.fetch_add((t3 - t2).as_nanos() as u64, Relaxed);
        WASM_BYTES.fetch_add(bytes.len() as u64, Relaxed);
        COMPILES.fetch_add(1, Relaxed);
        let code: Box<[u8]> = (0..d.len)
            .map(|i| ctx.memory.read::<u8>(pc.wrapping_add(i)))
            .collect();
        let execs: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        let instrs: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        RECS.lock().unwrap().push(Rec {
            pc,
            bytes: code.clone(),
            n: d.instrs.len() as u32,
            lowered: low.lowered,
            fallbacks: low.fallbacks,
            ops: low.ops.len() as u32,
            execs,
            instrs,
        });
        self.store.data_mut().instrs.push(d.instrs.into());
        self.blocks.push(Compiled {
            pc,
            bytes: code,
            func,
            execs,
            instrs,
        });
        Some(self.blocks.len() - 1)
    }

    fn lookup(&mut self, ctx: &Context, pc: u32) -> Option<usize> {
        let s = fast_slot(pc);
        if self.fast[s].0 == pc && self.fast[s].1 != 0 {
            if self.fast[s].1 == u32::MAX {
                return None;
            }
            return Some(self.fast[s].1 as usize - 1);
        }
        let hot = HOT.load(Relaxed);
        let e = self.map.entry(pc).or_insert(Ent::Count(0));
        match e {
            Ent::Never => {
                self.fast[s] = (pc, u32::MAX);
                None
            }
            Ent::Done(i) => {
                let i = *i;
                self.fast[s] = (pc, i as u32 + 1);
                Some(i)
            }
            Ent::Count(n) => {
                *n += 1;
                if *n < hot {
                    return None;
                }
                match self.compile(ctx, pc) {
                    Some(i) => {
                        self.map.insert(pc, Ent::Done(i));
                        self.fast[s] = (pc, i as u32 + 1);
                        Some(i)
                    }
                    None => {
                        self.map.insert(pc, Ent::Never);
                        self.fast[s] = (pc, u32::MAX);
                        None
                    }
                }
            }
        }
    }

    /// Run block `i` (its bytes checked) on ctx.
    fn exec(&mut self, ctx: &mut Context, i: usize) -> BlockExit {
        let slot = self.store.data().slot;
        unsafe {
            std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
            (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
        }
        let d = self.store.data_mut();
        d.ctx = ctx;
        d.cur = i;
        d.stop = None;
        let b = &self.blocks[i];
        let r = match b.func.call(&mut self.store, self.slot_addr as i32) {
            Ok(r) => r as u32,
            Err(e) => panic!("JIT block {:#x}: {e:?}", b.pc),
        };
        unsafe {
            std::ptr::copy_nonoverlapping(slot, &mut ctx.cpu.regs as *mut _ as *mut u8, 32);
            ctx.cpu.flags = runtime::Flags::from_bits_retain(
                (slot.add(ir::S_FLAGS as usize) as *const u32).read(),
            );
        }
        let rd = |o: u32| unsafe { (slot.add(o as usize) as *const u32).read() };
        let (kind, at, count) = (rd(ir::S_KIND), rd(ir::S_AT), rd(ir::S_COUNT));
        b.execs.store(b.execs.load(Relaxed) + 1, Relaxed);
        b.instrs
            .store(b.instrs.load(Relaxed) + count as u64, Relaxed);
        let (at, next, flow) = match kind {
            ir::EXIT_NEXT => (at, r, Flow::Next),
            ir::EXIT_JUMP => (at, 0, Flow::Jump(r)),
            _ => self.store.data_mut().stop.take().expect("fallback stop"),
        };
        BlockExit {
            at,
            next,
            flow,
            instrs: count,
        }
    }
}

/// The fallback import: the interpreter steps instruction k of the running block.
fn fallback(mut caller: Caller<'_, HostData>, k: i32) -> i32 {
    FALLBACK_CALLS.fetch_add(1, Relaxed);
    let d = caller.data_mut();
    let ctx = unsafe { &mut *d.ctx };
    let slot = d.slot;
    unsafe {
        std::ptr::copy_nonoverlapping(slot, &mut ctx.cpu.regs as *mut _ as *mut u8, 32);
        ctx.cpu.flags =
            runtime::Flags::from_bits_retain((slot.add(ir::S_FLAGS as usize) as *const u32).read());
    }
    let ins = d.instrs[d.cur][k as usize];
    let flow = step_instr(ctx, &ins);
    unsafe {
        std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
        (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
    }
    match flow {
        Flow::Next => 0,
        f => {
            unsafe {
                (slot.add(ir::S_KIND as usize) as *mut u32).write(ir::EXIT_FLOW);
                (slot.add(ir::S_COUNT as usize) as *mut u32).write(k as u32 + 1);
            }
            caller.data_mut().stop = Some((ins.ip32(), ins.next_ip32(), f));
            1
        }
    }
}

fn hook(ctx: &mut Context, pc: u32) -> Option<BlockExit> {
    JIT.with(|j| {
        // Busy (a fallback re-entered the interpreter): interpret.
        let mut j = j.try_borrow_mut().ok()?;
        let j = j.get_or_insert_with(|| Jit::new(ctx));
        let i = j.lookup(ctx, pc)?;
        // Self-modifying code: the block's bytes are compared at each entry (issue 2134's
        // rule); changed, it is compiled again after HOT more entries.
        let b = &j.blocks[i];
        let at = runtime::fold(pc) as usize;
        if ctx.memory.bytes.get(at..at + b.bytes.len()) != Some(&b.bytes[..]) {
            STALE.fetch_add(1, Relaxed);
            j.map.insert(pc, Ent::Count(0));
            j.fast[fast_slot(pc)] = (0, 0);
            return None;
        }
        if MODE.load(Relaxed) == 2 {
            return Some(difftest(j, ctx, i));
        }
        Some(j.exec(ctx, i))
    })
}

// ---- Difftest.

fn reg_value(ctx: &Context, r: Register) -> Option<u64> {
    let g = &ctx.cpu.regs;
    Some(match r.full_register32() {
        Register::EAX => g.eax,
        Register::ECX => g.ecx,
        Register::EDX => g.edx,
        Register::EBX => g.ebx,
        Register::ESP => g.esp,
        Register::EBP => g.ebp,
        Register::ESI => g.esi,
        Register::EDI => g.edi,
        _ => match r {
            Register::FS => g.fs_base,
            Register::ES | Register::CS | Register::SS | Register::DS | Register::GS => 0,
            _ => return None,
        },
    } as u64)
}

/// An instruction the difftest may run twice: GPR/flag/memory effects only.
fn replayable(i: &Instruction) -> bool {
    use iced_x86::{Mnemonic::*, OpKind};
    let gpr_only = (0..i.op_count()).all(|n| match i.op_kind(n) {
        OpKind::Register => {
            let r = i.op_register(n);
            r.is_gpr32() || r.is_gpr16() || r.is_gpr8()
        }
        _ => true,
    });
    gpr_only
        && !i.has_rep_prefix()
        && !i.has_repne_prefix()
        && !i.has_lock_prefix()
        && matches!(
            i.mnemonic(),
            Imul | Shl
                | Shr
                | Sar
                | Sal
                | Rol
                | Ror
                | Neg
                | Not
                | Adc
                | Sbb
                | Movzx
                | Movsx
                | Setb
                | Setae
                | Sete
                | Setne
                | Setbe
                | Seta
                | Sets
                | Setns
                | Setl
                | Setge
                | Setle
                | Setg
                | Cdq
                | Cwde
                | Xchg
                | Bswap
                | Mul
                | Bt
                | Cmove
                | Cmovne
                | Cmovl
                | Cmovge
                | Cmovle
                | Cmovg
                | Cmovb
                | Cmovae
                | Cmovbe
                | Cmova
                | Cmovs
                | Cmovns
                | Nop
                | Shld
                | Shrd
                | Pop
                | Push
                | Mov
                | Test
                | Cmp
                | Lea
        )
}

fn difftest(j: &mut Jit, ctx: &mut Context, i: usize) -> BlockExit {
    let instrs = j.store.data().instrs[i].clone();
    // Only blocks whose fallbacks are plain integer instructions are run twice: the snapshot
    // below covers the GPRs, flags and the bytes written, not x87/MMX/SSE state, and rdtsc or
    // string ops would be applied twice.
    if !instrs.iter().all(|i| ir::supported(i) || replayable(i)) {
        DIFF_SKIP.fetch_add(1, Relaxed);
        return j.exec(ctx, i);
    }
    let (regs0, flags0) = (ctx.cpu.regs, ctx.cpu.flags);
    let mut info = InstructionInfoFactory::new();
    let mut undo: Vec<(u32, [u8; 16])> = Vec::new();
    let mut exit: Option<(u32, u32)> = None; // (kind, pc)
    let mut skip = false;
    for ins in instrs.iter() {
        for m in info.info(ins).used_memory() {
            if matches!(
                m.access(),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            ) && let Some(a) = m.virtual_address(0, |r, _, _| reg_value(ctx, r))
            {
                let a = a as u32;
                if !undo.iter().any(|(x, _)| *x == a) {
                    undo.push((a, ctx.memory.read::<[u8; 16]>(a)));
                }
            }
        }
        match step_instr(ctx, ins) {
            Flow::Next => exit = Some((ir::EXIT_NEXT, ins.next_ip32())),
            Flow::Jump(t) => {
                exit = Some((ir::EXIT_JUMP, t));
                break;
            }
            _ => {
                skip = true;
                break;
            }
        }
    }
    let (regs1, flags1) = (ctx.cpu.regs, ctx.cpu.flags);
    let mem1: Vec<[u8; 16]> = undo
        .iter()
        .map(|(a, _)| ctx.memory.read::<[u8; 16]>(*a))
        .collect();
    for (a, old) in undo.iter().rev() {
        ctx.memory.write::<[u8; 16]>(*a, *old);
    }
    ctx.cpu.regs = regs0;
    ctx.cpu.flags = flags0;
    let x = j.exec(ctx, i);
    if skip {
        DIFF_SKIP.fetch_add(1, Relaxed);
        return x;
    }
    DIFF_RUNS.fetch_add(1, Relaxed);
    let got_exit = match x.flow {
        Flow::Next => (ir::EXIT_NEXT, x.next),
        Flow::Jump(t) => (ir::EXIT_JUMP, t),
        _ => (99, 0),
    };
    let r = |g: &runtime::Regs| [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp];
    let mut bad = Vec::new();
    if r(&ctx.cpu.regs) != r(&regs1) {
        bad.push(format!(
            "regs jit {:x?} interp {:x?}",
            r(&ctx.cpu.regs),
            r(&regs1)
        ));
    }
    if ctx.cpu.flags.bits() != flags1.bits() {
        bad.push(format!(
            "flags jit {:#x} interp {:#x}",
            ctx.cpu.flags.bits(),
            flags1.bits()
        ));
    }
    if Some(got_exit) != exit {
        bad.push(format!("exit jit {got_exit:x?} interp {exit:x?}"));
    }
    for ((a, _), want) in undo.iter().zip(&mem1) {
        let got = ctx.memory.read::<[u8; 16]>(*a);
        if got != *want {
            bad.push(format!("mem {a:#x} jit {got:02x?} interp {want:02x?}"));
        }
    }
    if !bad.is_empty() {
        let n = DIFF_BAD.fetch_add(1, Relaxed);
        if n < 20 {
            let list: Vec<String> = instrs
                .iter()
                .map(|i| format!("{:#x} {:?}", i.ip32(), i.code()))
                .collect();
            eprintln!(
                "jit difftest MISMATCH block {:#x}: {}\n  block: {}",
                j.blocks[i].pc,
                bad.join("; "),
                list.join(", ")
            );
        }
    }
    x
}

// ---- Report.

extern "C" fn report() {
    let recs = RECS.lock().unwrap();
    let (mut execs, mut instrs) = (0u64, 0u64);
    for r in recs.iter() {
        execs += r.execs.load(Relaxed);
        instrs += r.instrs.load(Relaxed);
    }
    let n = COMPILES.load(Relaxed).max(1);
    let (lo, mo, ins) = (
        NS_LOWER.load(Relaxed),
        NS_MODULE.load(Relaxed),
        NS_INST.load(Relaxed),
    );
    let total_instrs: u64 = recs.iter().map(|r| r.n as u64).sum();
    let low: u64 = recs.iter().map(|r| r.lowered as u64).sum();
    eprintln!(
        "jit: {} blocks compiled ({} instrs, {} lowered, {} fallback), {:.1} us/block (decode+lower+emit {:.1}, Module::new {:.1}, instantiate {:.1}), {:.0} wasm bytes/block",
        COMPILES.load(Relaxed),
        total_instrs,
        low,
        total_instrs - low,
        (lo + mo + ins) as f64 / n as f64 / 1e3,
        lo as f64 / n as f64 / 1e3,
        mo as f64 / n as f64 / 1e3,
        ins as f64 / n as f64 / 1e3,
        WASM_BYTES.load(Relaxed) as f64 / n as f64
    );
    eprintln!(
        "jit: {execs} block executions, {instrs} guest instructions in JIT blocks ({:.2}/exec), {} fallback calls, {} stale re-entries; difftest {} compared, {} mismatched, {} skipped",
        instrs as f64 / execs.max(1) as f64,
        FALLBACK_CALLS.load(Relaxed),
        STALE.load(Relaxed),
        DIFF_RUNS.load(Relaxed),
        DIFF_BAD.load(Relaxed),
        DIFF_SKIP.load(Relaxed)
    );
    if let Some(path) = envvar::var_os("THESEUS_JIT_DUMP") {
        let mut v: Vec<&Rec> = recs.iter().collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.instrs.load(Relaxed)));
        let mut s = String::new();
        for r in v {
            let hex: String = r.bytes.iter().map(|b| format!("{b:02x}")).collect();
            s += &format!(
                "{:#x} execs={} instrs={} n={} lowered={} fallbacks={} ops={} {}\n",
                r.pc,
                r.execs.load(Relaxed),
                r.instrs.load(Relaxed),
                r.n,
                r.lowered,
                r.fallbacks,
                r.ops,
                hex
            );
        }
        let _ = std::fs::write(path, s);
    }
}
