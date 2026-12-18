//! The wasm JIT (deusex-web traces/jit-NOTES.md): the interpreter's block hook runs hot code as
//! regions compiled to wasm and run by wasmtime (Cranelift) natively.
//!
//! THESEUS_JIT=1 runs them; =2 is the difftest: each region execution runs in the JIT with its
//! stores logged, is undone, and runs again in the interpreter for the same number of guest
//! instructions; registers, flags, the exit and every byte either side wrote are compared.
//! THESEUS_JIT_HOT (default 50) is the compile threshold, THESEUS_JIT_BATCH (default 8) the
//! regions per module, THESEUS_JIT_POLL (default 64) the back edges a region takes before it
//! lets the host poll. THESEUS_JIT_PERFMAP=1 writes /tmp/perf-<pid>.map (feature `perfmap`).
//! THESEUS_JIT_DUMP=<file> writes the compiled regions at exit, hottest first.
//!
//! Natively the wasm memory *is* the guest memory: wasmtime takes the runtime's 4 GiB
//! allocation (plus its 64 KiB tail as the guard) through a MemoryCreator, so guest accesses
//! compile to a plain load/store off the base with no bounds check. Each thread's CPU state
//! struct is a 128-byte slot in the guest's top 64 KiB (0xFFFF0000-, never user memory on
//! Windows), copied from and back to the Context around each region.

pub mod front;
pub mod ir;
pub mod llvm;
pub mod wasm;

#[cfg(test)]
mod tests_exec;
#[cfg(test)]
mod tests_ir;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use iced_x86::{Instruction, InstructionInfoFactory, OpAccess, Register};
use runtime::Context;
use runtime::interp_api::{
    BlockExit, Flow, accepts, back_edges, resume, resumed, set_block_hook, step_instr,
    translated_at,
};
use wasmtime::{
    Caller, Config, Engine, Extern, Func, Instance, LinearMemory, Memory, MemoryCreator,
    MemoryType, Module, Store, TypedFunc,
};

static MODE: AtomicU32 = AtomicU32::new(0);
static HOT: AtomicU32 = AtomicU32::new(50);
static BATCH: AtomicU32 = AtomicU32::new(8);
static POLL: AtomicU32 = AtomicU32::new(64);
static BASE: AtomicUsize = AtomicUsize::new(0);
static SLOTS: AtomicU32 = AtomicU32::new(0);
const SLOT_BASE: u32 = 0xFFFF_0000;

/// One compiled region, for the report and the dump.
struct Rec {
    pc: u32,
    blocks: u32,
    instrs_static: u32,
    stats: front::Stats,
    execs: &'static AtomicU64,
    instrs: &'static AtomicU64,
}

static RECS: Mutex<Vec<Rec>> = Mutex::new(Vec::new());
static COMPILES: AtomicU64 = AtomicU64::new(0);
static MODULES: AtomicU64 = AtomicU64::new(0);
static NS_LOWER: AtomicU64 = AtomicU64::new(0);
static NS_MODULE: AtomicU64 = AtomicU64::new(0);
static NS_INST: AtomicU64 = AtomicU64::new(0);
static WASM_BYTES: AtomicU64 = AtomicU64::new(0);
static STALE: AtomicU64 = AtomicU64::new(0);
static FALLBACK_CALLS: AtomicU64 = AtomicU64::new(0);
/// Fallback calls by mnemonic (iced has 1894), for the report: what to lower next.
static FALLBACK_BY: [AtomicU64; 2048] = [const { AtomicU64::new(0) }; 2048];
static FRAME_EXITS: AtomicU64 = AtomicU64::new(0);
static POLLS: AtomicU64 = AtomicU64::new(0);
static DIFF_RUNS: AtomicU64 = AtomicU64::new(0);
static DIFF_BAD: AtomicU64 = AtomicU64::new(0);
static DIFF_SKIP: AtomicU64 = AtomicU64::new(0);

fn env_u32(name: &str) -> Option<u32> {
    envvar::var(name).ok().and_then(|v| v.parse().ok())
}

pub fn install() {
    let mode = env_u32("THESEUS_JIT").unwrap_or(0);
    if mode == 0 {
        return;
    }
    for (name, var) in [
        ("THESEUS_JIT_HOT", &HOT),
        ("THESEUS_JIT_BATCH", &BATCH),
        ("THESEUS_JIT_POLL", &POLL),
    ] {
        if let Some(v) = env_u32(name) {
            var.store(v.max(1), Relaxed);
        }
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
        #[cfg(feature = "perfmap")]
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

type Window = [u8; 16];

struct HostData {
    ctx: *mut Context,
    slot: *mut u8,
    /// The running region's instructions (fallbacks step them).
    instrs: Arc<[Instruction]>,
    stop: Option<(u32, u32, Flow)>,
    /// The difftest's log of what the JIT wrote: address, bytes before.
    log: Option<Vec<(u32, Window)>>,
    info: InstructionInfoFactory,
    limits: wasmtime::StoreLimits,
}

struct Compiled {
    pc: u32,
    func: TypedFunc<i32, i32>,
    /// The code it was compiled from: address, bytes.
    code: Vec<(u32, Box<[u8]>)>,
    instrs: Arc<[Instruction]>,
    frames: Vec<Vec<u32>>,
    replayable: bool,
    execs: &'static AtomicU64,
    count: &'static AtomicU64,
}

enum Ent {
    Count(u32),
    /// Waiting for its batch, entered this often since.
    Pending(u32),
    Never,
    Done(usize),
}

struct Jit {
    store: Store<HostData>,
    mem: Memory,
    fallback: Func,
    log: Func,
    slot_addr: u32,
    map: HashMap<u32, Ent>,
    /// Direct-mapped pc -> region index + 1 (u32::MAX: never), in front of `map`.
    fast: Vec<(u32, u32)>,
    regions: Vec<Compiled>,
    pending: Vec<u32>,
    /// Compile with the difftest's store log (THESEUS_JIT=2; the tests set it).
    log_stores: bool,
    /// The back edges the last `exec` counted (`back_edges`), for the difftest.
    back: u32,
}

thread_local! {
    static JIT: RefCell<Option<Jit>> = const { RefCell::new(None) };
}

const FAST: usize = 4096;
fn fast_slot(pc: u32) -> usize {
    (pc.wrapping_mul(0x9E37_79B1) >> 20) as usize
}

/// `a == b`, in 8-byte words (regions' code is a few hundred bytes: no call to memcmp).
#[inline(always)]
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut ca = a.chunks_exact(8);
    let mut cb = b.chunks_exact(8);
    for (x, y) in (&mut ca).zip(&mut cb) {
        if x != y {
            return false;
        }
    }
    ca.remainder() == cb.remainder()
}

fn read_window(ctx: &Context, a: u32) -> Window {
    ctx.memory.read::<Window>(a)
}

/// Log the windows `i` may write (the bytes before), for the difftest.
fn log_writes(
    info: &mut InstructionInfoFactory,
    ctx: &Context,
    i: &Instruction,
    log: &mut Vec<(u32, Window)>,
) {
    let regs = &ctx.cpu.regs;
    for m in info.info(i).used_memory() {
        if !matches!(
            m.access(),
            OpAccess::Write | OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite
        ) {
            continue;
        }
        let Some(a) = m.virtual_address(0, |r, _, _| reg_value(regs, r)) else {
            continue;
        };
        let size = m.memory_size().size().max(1) as u32;
        let mut off = 0u32;
        while off < size {
            let w = (a as u32).wrapping_add(off);
            log.push((w, read_window(ctx, w)));
            off = off.saturating_add(16);
        }
    }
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
            assert!(r == 0, "JIT: mprotect of the state slots failed");
        });
        let k = SLOTS.fetch_add(1, Relaxed);
        assert!(k < (1 << 16) / ir::STATE_SIZE, "JIT: out of state slots");
        let slot_addr = SLOT_BASE + k * ir::STATE_SIZE;
        let mut store = Store::new(
            engine(),
            HostData {
                ctx: std::ptr::null_mut(),
                slot: (base + slot_addr as usize) as *mut u8,
                instrs: Arc::from(Vec::new()),
                stop: None,
                log: None,
                info: InstructionInfoFactory::new(),
                limits: wasmtime::StoreLimitsBuilder::new()
                    .instances(1 << 20)
                    .memories(1 << 20)
                    .tables(1 << 20)
                    .build(),
            },
        );
        // One instance per module: past wasmtime's default limit (10,000 per store).
        store.limiter(|d| &mut d.limits);
        let mem = guest_memory(&mut store);
        let fallback = Func::wrap(&mut store, fallback);
        let log = Func::wrap(&mut store, log_store);
        Jit {
            store,
            mem,
            fallback,
            log,
            slot_addr,
            map: HashMap::new(),
            fast: vec![(0, 0); FAST],
            regions: Vec::new(),
            pending: Vec::new(),
            log_stores: MODE.load(Relaxed) == 2,
            back: 0,
        }
    }

    /// Compile the pending heads, as one module.
    fn compile_batch(&mut self, ctx: &Context) {
        let t0 = Instant::now();
        let heads = std::mem::take(&mut self.pending);
        let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
        let plain = |a: u32| accepts(ctx, a) && !translated_at(ctx, a);
        let mut formed = Vec::new();
        for &pc in &heads {
            match front::form(pc, &read, &plain) {
                Some(f) => {
                    let (r, st) = front::lower(&f);
                    debug_assert!(ir::verify(&r).is_ok(), "{:?}", ir::verify(&r));
                    formed.push((f, r, st));
                }
                None => {
                    self.map.insert(pc, Ent::Never);
                    self.fast[fast_slot(pc)] = (pc, u32::MAX);
                }
            }
        }
        if formed.is_empty() {
            return;
        }
        let difftest = self.log_stores;
        let opts = wasm::Options {
            guest_off: 0,
            shared: false,
            log_stores: difftest,
            poll: POLL.load(Relaxed),
        };
        let regions: Vec<&ir::Region> = formed.iter().map(|(_, r, _)| r).collect();
        let bytes = wasm::emit_module(&regions, &opts);
        let t1 = Instant::now();
        let module = Module::new(engine(), &bytes).expect("wasm module");
        let t2 = Instant::now();
        let mut imports = vec![Extern::Memory(self.mem), Extern::Func(self.fallback)];
        if difftest {
            imports.push(Extern::Func(self.log));
        }
        let inst = Instance::new(&mut self.store, &module, &imports).expect("instance");
        for (k, (f, r, st)) in formed.into_iter().enumerate() {
            let func = inst
                .get_typed_func::<i32, i32>(&mut self.store, &format!("r{k}"))
                .expect("region export");
            let code = f
                .ranges
                .iter()
                .map(|&(a, len)| {
                    let b: Box<[u8]> = (0..len)
                        .map(|i| ctx.memory.read::<u8>(a.wrapping_add(i)))
                        .collect();
                    (a, b)
                })
                .collect();
            let execs: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
            let count: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
            RECS.lock().unwrap().push(Rec {
                pc: r.pc,
                blocks: r.blocks.len() as u32,
                instrs_static: f.instrs.len() as u32,
                stats: st,
                execs,
                instrs: count,
            });
            let replayable = f.instrs.iter().all(replayable);
            self.regions.push(Compiled {
                pc: r.pc,
                func,
                code,
                instrs: f.instrs.into(),
                frames: f.frames,
                replayable,
                execs,
                count,
            });
            let i = self.regions.len() - 1;
            self.map.insert(r.pc, Ent::Done(i));
            self.fast[fast_slot(r.pc)] = (r.pc, i as u32 + 1);
            COMPILES.fetch_add(1, Relaxed);
        }
        let t3 = Instant::now();
        MODULES.fetch_add(1, Relaxed);
        NS_LOWER.fetch_add((t1 - t0).as_nanos() as u64, Relaxed);
        NS_MODULE.fetch_add((t2 - t1).as_nanos() as u64, Relaxed);
        NS_INST.fetch_add((t3 - t2).as_nanos() as u64, Relaxed);
        WASM_BYTES.fetch_add(bytes.len() as u64, Relaxed);
    }

    fn lookup(&mut self, ctx: &Context, pc: u32) -> Option<usize> {
        let s = fast_slot(pc);
        if let Some(&(p, i)) = self.fast.get(s)
            && p == pc
            && i != 0
        {
            return (i != u32::MAX).then(|| i as usize - 1);
        }
        let hot = HOT.load(Relaxed);
        let e = self.map.entry(pc).or_insert(Ent::Count(0));
        let flush = match e {
            Ent::Never => {
                self.fast[s] = (pc, u32::MAX);
                return None;
            }
            Ent::Done(i) => {
                let i = *i;
                self.fast[s] = (pc, i as u32 + 1);
                return Some(i);
            }
            Ent::Count(n) => {
                *n += 1;
                if *n < hot {
                    return None;
                }
                *e = Ent::Pending(0);
                self.pending.push(pc);
                self.pending.len() >= BATCH.load(Relaxed) as usize
            }
            Ent::Pending(n) => {
                // Hot enough not to wait for a full batch any longer.
                *n += 1;
                *n >= hot
            }
        };
        if !flush {
            return None;
        }
        self.compile_batch(ctx);
        match self.map.get(&pc) {
            Some(Ent::Done(i)) => Some(*i),
            _ => None,
        }
    }

    /// Whether region `i`'s code is still in guest memory.
    fn same_code(&self, ctx: &Context, i: usize) -> bool {
        let Some(r) = self.regions.get(i) else {
            return false;
        };
        r.code.iter().all(|(a, b)| {
            let at = runtime::fold(*a) as usize;
            at.checked_add(b.len())
                .and_then(|end| ctx.memory.bytes.get(at..end))
                .is_some_and(|have| same_bytes(have, b))
        })
    }

    /// Run region `i` on ctx: the exit, and the inline frame it left from.
    fn exec(&mut self, ctx: &mut Context, i: usize) -> (BlockExit, u32) {
        let slot = self.store.data().slot;
        unsafe {
            std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
            (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
        }
        let r = &self.regions[i];
        let d = self.store.data_mut();
        d.ctx = ctx;
        d.instrs = r.instrs.clone();
        d.stop = None;
        let res = match r.func.call(&mut self.store, self.slot_addr as i32) {
            Ok(x) => x as u32,
            Err(e) => panic!("JIT region {:#x}: {e:?}", r.pc),
        };
        unsafe {
            std::ptr::copy_nonoverlapping(slot, &mut ctx.cpu.regs as *mut _ as *mut u8, 32);
            ctx.cpu.flags = runtime::Flags::from_bits_retain(
                (slot.add(ir::S_FLAGS as usize) as *const u32).read(),
            );
        }
        let rd = |o: u32| unsafe { (slot.add(o as usize) as *const u32).read() };
        let (kind, at, count, frame, next) = (
            rd(ir::S_KIND),
            rd(ir::S_AT),
            rd(ir::S_COUNT),
            rd(ir::S_FRAME),
            rd(ir::S_NEXT),
        );
        // The back edges the region took (each counts the poll countdown down; front.rs
        // EXIT_POLL). A poll's own edge is left to `body`, which counts it as the interpreter
        // would and may serve an interrupt there.
        let mut taken = POLL.load(Relaxed).max(1).saturating_sub(rd(ir::S_POLL));
        if kind == front::EXIT_POLL {
            taken = taken.saturating_sub(1);
        }
        if taken > 0 {
            back_edges(taken);
        }
        self.back = taken;
        r.execs.store(r.execs.load(Relaxed) + 1, Relaxed);
        r.count.store(r.count.load(Relaxed) + count as u64, Relaxed);
        let (at, next, flow) = match kind {
            ir::EXIT_NEXT => (at, res, Flow::Next),
            ir::EXIT_JUMP => (at, 0, Flow::Jump(res)),
            front::EXIT_POLL => {
                // A back edge (`res <= at`): `body` counts it and may serve an interrupt there;
                // the others the region took are counted here.
                POLLS.fetch_add(1, Relaxed);
                (at, 0, Flow::Jump(res))
            }
            ir::EXIT_CALL => (at, next, Flow::Call(res)),
            ir::EXIT_RET => (at, 0, Flow::Ret(res)),
            _ => self.store.data_mut().stop.take().expect("fallback stop"),
        };
        let x = BlockExit {
            at,
            next,
            flow,
            instrs: count,
        };
        (x, frame)
    }
}

/// The fallback import: the interpreter steps the running region's instruction k.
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
    let Some(ins) = d.instrs.get(k as usize).copied() else {
        panic!("JIT: fallback {k} out of range");
    };
    if let Some(c) = FALLBACK_BY.get(ins.mnemonic() as usize) {
        c.fetch_add(1, Relaxed);
    }
    if let Some(log) = d.log.as_mut() {
        log_writes(&mut d.info, ctx, &ins, log);
    }
    let flow = step_instr(ctx, &ins);
    unsafe {
        std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
        (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
    }
    match flow {
        Flow::Next => 0,
        f => {
            caller.data_mut().stop = Some((ins.ip32(), ins.next_ip32(), f));
            1
        }
    }
}

/// The difftest's store log: the bytes before a JIT store.
fn log_store(mut caller: Caller<'_, HostData>, addr: i32, _size: i32) {
    let d = caller.data_mut();
    let ctx = unsafe { &*d.ctx };
    let w = read_window(ctx, addr as u32);
    if let Some(log) = d.log.as_mut() {
        log.push((addr as u32, w));
    }
}

/// An exit from inside calls the region ran inline (`frames`, innermost last): each of those
/// calls finishes as the interpreter would have run it, then the caller goes on.
fn finish(ctx: &mut Context, mut x: BlockExit, frames: &[u32]) -> BlockExit {
    let total = x.instrs;
    for &n in frames.iter().rev() {
        let at = x.at;
        let r = match x.flow {
            Flow::Ret(t) => t,
            _ => resume(ctx, BlockExit { instrs: 0, ..x }),
        };
        x = if r == n {
            BlockExit {
                at: n,
                next: n,
                flow: Flow::Next,
                instrs: 0,
            }
        } else {
            resumed(n);
            BlockExit {
                at,
                next: 0,
                flow: Flow::Ret(r),
                instrs: 0,
            }
        };
    }
    BlockExit { instrs: total, ..x }
}

fn hook(ctx: &mut Context, pc: u32) -> Option<BlockExit> {
    let (x, frames) = JIT.with(|j| {
        // Busy (a fallback re-entered the interpreter): interpret.
        let mut j = j.try_borrow_mut().ok()?;
        let j = j.get_or_insert_with(|| Jit::new(ctx));
        let i = j.lookup(ctx, pc)?;
        // Self-modifying code: the region's bytes are compared at each entry (issue 2134's
        // rule); changed, it is compiled again after HOT more entries.
        if !j.same_code(ctx, i) {
            STALE.fetch_add(1, Relaxed);
            j.map.insert(pc, Ent::Count(0));
            j.fast[fast_slot(pc)] = (0, 0);
            return None;
        }
        let (x, frame) = if MODE.load(Relaxed) == 2 {
            difftest(j, ctx, i)
        } else {
            j.exec(ctx, i)
        };
        let frames = if frame == 0 {
            Vec::new()
        } else {
            FRAME_EXITS.fetch_add(1, Relaxed);
            j.regions[i]
                .frames
                .get(frame as usize)
                .cloned()
                .unwrap_or_default()
        };
        Some((x, frames))
    })?;
    if frames.is_empty() {
        return Some(x);
    }
    Some(finish(ctx, x, &frames))
}

// ---- Difftest.

fn reg_value(g: &runtime::Regs, r: Register) -> Option<u64> {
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

/// An instruction the difftest may run twice: its effects are the CPU state (snapshotted
/// whole) and memory writes iced can name (logged). A rep-prefixed string op writes ecx
/// elements, which iced doesn't name, except repe/repne cmps and scas: they only read memory,
/// and the interpreter runs the whole loop in one step.
fn replayable(i: &Instruction) -> bool {
    use iced_x86::Mnemonic::*;
    let reads_only = matches!(i.mnemonic(), Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd);
    (reads_only || !i.has_rep_prefix() && !i.has_repne_prefix())
        && !matches!(
            i.mnemonic(),
            Rdtsc
                | Rdtscp
                | Cpuid
                | Int
                | Int3
                | Into
                | Hlt
                | In
                | Out
                | Insb
                | Insw
                | Insd
                | Outsb
                | Outsw
                | Outsd
                | Fxsave
                | Fxrstor
                | Fsave
                | Fnsave
                | Fstenv
                | Fnstenv
                | Xsave
                | Xrstor
                | Sysenter
                | Syscall
        )
}

/// The flow as (kind, target, next) for comparing exits.
fn flow_key(next: u32, f: &Flow) -> (u32, u32) {
    match f {
        Flow::Next => (0, next),
        Flow::Jump(t) => (1, *t),
        Flow::Call(t) => (3, *t),
        Flow::Ret(t) => (4, *t),
    }
}

fn difftest(j: &mut Jit, ctx: &mut Context, i: usize) -> (BlockExit, u32) {
    if !j.regions[i].replayable {
        DIFF_SKIP.fetch_add(1, Relaxed);
        return j.exec(ctx, i);
    }
    let (x, bad) = diff_run(j, ctx, i);
    if !bad.is_empty() {
        let n = DIFF_BAD.fetch_add(1, Relaxed);
        if n < 20 {
            eprintln!(
                "jit difftest MISMATCH region {:#x} ({} instrs): {}",
                j.regions[i].pc,
                x.0.instrs,
                bad.join("; ")
            );
        }
    }
    x
}

/// Region `i` in the JIT, undone, then the interpreter for as many instructions: the JIT's exit
/// (the interpreter's state is what carries on) and what differed.
fn diff_run(j: &mut Jit, ctx: &mut Context, i: usize) -> ((BlockExit, u32), Vec<String>) {
    let cpu0 = ctx.cpu.clone();
    // 1. The JIT, its stores (and its fallbacks' writes) logged.
    j.store.data_mut().log = Some(Vec::new());
    let (x, frame) = j.exec(ctx, i);
    let jlog = j.store.data_mut().log.take().unwrap_or_default();
    let (jregs, jflags) = (ctx.cpu.regs, ctx.cpu.flags);
    let jvals: Vec<Window> = jlog.iter().map(|(a, _)| read_window(ctx, *a)).collect();
    // 2. Undo it.
    for (a, old) in jlog.iter().rev() {
        ctx.memory.write::<Window>(*a, *old);
    }
    ctx.cpu = cpu0;
    // 3. The interpreter, for as many instructions.
    let mut info = InstructionInfoFactory::new();
    let mut ilog: Vec<(u32, Window)> = Vec::new();
    let mut pc = j.regions[i].pc;
    let mut last: Option<(u32, Flow)> = None;
    let mut diverged = None;
    // The back edges `body` would have counted before the exit (the exit's own is `body`'s).
    let mut back = 0u32;
    for step in 0..x.instrs {
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let mut d =
            iced_x86::Decoder::with_ip(32, &bytes, pc as u64, iced_x86::DecoderOptions::NONE);
        let ins = d.decode();
        if ins.is_invalid() || !replayable(&ins) {
            diverged = Some(format!("interpreter reached {pc:#x} (step {step})"));
            break;
        }
        log_writes(&mut info, ctx, &ins, &mut ilog);
        let next = ins.next_ip32();
        let flow = step_instr(ctx, &ins);
        match flow {
            Flow::Next => pc = next,
            Flow::Jump(t) => {
                if t <= ins.ip32() && step + 1 < x.instrs {
                    back += 1;
                }
                pc = t;
            }
            Flow::Ret(t) => pc = t,
            Flow::Call(t) => {
                if step + 1 < x.instrs {
                    // The region ran the call inline: the push it made.
                    let sp = ctx.cpu.regs.esp.wrapping_sub(4);
                    ilog.push((sp, read_window(ctx, sp)));
                    ctx.push32(next);
                    pc = t;
                }
            }
        }
        last = Some((next, flow));
    }
    DIFF_RUNS.fetch_add(1, Relaxed);
    // 4. Compare.
    let mut bad = Vec::new();
    if let Some(d) = diverged {
        bad.push(d);
    }
    let r = |g: &runtime::Regs| [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp];
    if r(&ctx.cpu.regs) != r(&jregs) {
        bad.push(format!(
            "regs jit {:x?} interp {:x?}",
            r(&jregs),
            r(&ctx.cpu.regs)
        ));
    }
    if ctx.cpu.flags.bits() != jflags.bits() {
        bad.push(format!(
            "flags jit {:#x} interp {:#x}",
            jflags.bits(),
            ctx.cpu.flags.bits()
        ));
    }
    if back != j.back {
        bad.push(format!("back edges jit {} interp {back}", j.back));
    }
    let got = flow_key(x.next, &x.flow);
    let want = last.as_ref().map(|(n, f)| flow_key(*n, f));
    if Some(got) != want {
        bad.push(format!("exit jit {got:x?} interp {want:x?}"));
    }
    // Bytes: the JIT's final values, M0 where it didn't write; the interpreter's are in memory.
    let mut m0: HashMap<u32, u8> = HashMap::new();
    for (a, old) in jlog.iter().chain(ilog.iter()) {
        for (k, b) in old.iter().enumerate() {
            m0.entry(a.wrapping_add(k as u32)).or_insert(*b);
        }
    }
    let mut jit: HashMap<u32, u8> = HashMap::new();
    for ((a, _), w) in jlog.iter().zip(&jvals) {
        for (k, b) in w.iter().enumerate() {
            jit.insert(a.wrapping_add(k as u32), *b);
        }
    }
    let mut diffs: Vec<u32> = m0
        .iter()
        .filter(|(a, m)| {
            let want = ctx.memory.read::<u8>(**a);
            jit.get(*a).copied().unwrap_or(**m) != want
        })
        .map(|(a, _)| *a)
        .collect();
    if !diffs.is_empty() {
        diffs.sort_unstable();
        bad.push(format!("{} bytes differ from {:#x}", diffs.len(), diffs[0]));
    }
    ((x, frame), bad)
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
    let st = recs
        .iter()
        .fold(front::Stats::default(), |a, r| front::Stats {
            instrs: a.instrs + r.stats.instrs,
            lowered: a.lowered + r.stats.lowered,
            fallbacks: a.fallbacks + r.stats.fallbacks,
            ops: a.ops + r.stats.ops,
        });
    let blocks: u64 = recs.iter().map(|r| r.blocks as u64).sum();
    eprintln!(
        "jit: {} regions in {} modules ({} blocks, {} instrs, {} lowered, {} fallback), {:.1} us/region (form+lower+emit {:.1}, Module::new {:.1}, instantiate {:.1}), {:.0} wasm bytes/region",
        COMPILES.load(Relaxed),
        MODULES.load(Relaxed),
        blocks,
        st.instrs,
        st.lowered,
        st.fallbacks,
        (lo + mo + ins) as f64 / n as f64 / 1e3,
        lo as f64 / n as f64 / 1e3,
        mo as f64 / n as f64 / 1e3,
        ins as f64 / n as f64 / 1e3,
        WASM_BYTES.load(Relaxed) as f64 / n as f64
    );
    eprintln!(
        "jit: {execs} region executions, {instrs} guest instructions in JIT code ({:.2}/exec), {} fallback calls, {} polls, {} exits from inline frames, {} stale re-entries; difftest {} compared, {} mismatched, {} skipped",
        instrs as f64 / execs.max(1) as f64,
        FALLBACK_CALLS.load(Relaxed),
        POLLS.load(Relaxed),
        FRAME_EXITS.load(Relaxed),
        STALE.load(Relaxed),
        DIFF_RUNS.load(Relaxed),
        DIFF_BAD.load(Relaxed),
        DIFF_SKIP.load(Relaxed)
    );
    let mut by: Vec<(u64, iced_x86::Mnemonic)> = iced_x86::Mnemonic::values()
        .filter_map(|m| Some((FALLBACK_BY.get(m as usize)?.load(Relaxed), m)))
        .filter(|&(n, _)| n > 0)
        .collect();
    by.sort_unstable_by(|a, b| b.cmp(a));
    let top: Vec<String> = by
        .iter()
        .take(16)
        .map(|(n, m)| format!("{m:?} {n}"))
        .collect();
    eprintln!("jit: fallbacks by mnemonic: {}", top.join(", "));
    if let Some(path) = envvar::var_os("THESEUS_JIT_DUMP") {
        let mut v: Vec<&Rec> = recs.iter().collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.instrs.load(Relaxed)));
        let mut s = String::new();
        for r in v {
            s += &format!(
                "{:#x} execs={} instrs={} blocks={} n={} lowered={} fallbacks={} ops={}\n",
                r.pc,
                r.execs.load(Relaxed),
                r.instrs.load(Relaxed),
                r.blocks,
                r.instrs_static,
                r.stats.lowered,
                r.stats.fallbacks,
                r.stats.ops,
            );
        }
        let _ = std::fs::write(path, s);
    }
}
