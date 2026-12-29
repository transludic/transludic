//! The wasm JIT (deusex-web traces/jit-NOTES.md): the interpreter's block hook runs hot code as
//! regions compiled to wasm and run by wasmtime (Cranelift) natively.
//!
//! THESEUS_JIT=1 runs them; =2 is the difftest: each region execution runs in the JIT with its
//! stores logged, is undone, and runs again in the interpreter for the same number of guest
//! instructions; registers, flags, the exit and every byte either side wrote are compared.
//! THESEUS_JIT_HOT (default HOT_DEFAULT, 1000) is the compile threshold, THESEUS_JIT_BATCH (default 8) the
//! regions per module, THESEUS_JIT_POLL (default 64) the back edges a region takes before it
//! lets the host poll. THESEUS_JIT_PERFMAP=1 writes /tmp/perf-<pid>.map (feature `perfmap`).
//! Its symbols end in `r_<head pc>`.
//! THESEUS_JIT_CHAIN=1 (the default) lets a region go on in the next one without coming back to
//! the host (chain.rs); 0 compiles none of that, 2 compiles it but never takes it (to measure
//! what it costs a region).
//! THESEUS_JIT_DUMP=<file> writes the compiled regions at exit, hottest first, the retired ones
//! (stale, or their thread gone: the guest's main thread is by then) too, marked `retired`.
//! THESEUS_JIT_COMPLOG=<file> logs each region as it is published (`complog_line`).
//!
//! Compiles run in the background: a batch is formed, lowered and emitted on the guest thread
//! (with its code bytes captured), and `Module::new` runs on THESEUS_JIT_THREADS (default 1)
//! low-priority compile threads, from a queue of THESEUS_JIT_QUEUE (default 16) requests. The
//! guest thread keeps interpreting the heads meanwhile and instantiates a finished module at
//! its next region lookup. Nothing waits on a compile: while the queue is full, no batch is
//! formed (the heads stay pending, interpreted) and the first BATCH pending heads go once there
//! is room. THESEUS_JIT_SYNC=1 compiles in place instead, as before.
//! THESEUS_JIT_STATS=1 classifies region exits for the report (a map lookup per exit: not for
//! timed runs).
//!
//! Natively the wasm memory *is* the guest memory: wasmtime takes the runtime's 4 GiB
//! allocation (plus its 64 KiB tail as the guard) through a MemoryCreator, so guest accesses
//! compile to a plain load/store off the base with no bounds check. Each thread's CPU state
//! struct is a slot (ir::STATE_SIZE) in the guest's top 64 KiB (0xFFFF0000-, never user memory on
//! Windows), copied from and back to the Context around each region.

pub mod calls;
mod chain;
pub mod facts;
pub mod front;
pub mod front_long;
pub mod helpers;
pub mod ir;
pub mod ir_long;
pub mod llvm;
pub mod llvm_long;
pub mod wasm;

mod diffwin;
#[cfg(test)]
mod tests_af_liveness;
#[cfg(test)]
mod tests_calls;
#[cfg(test)]
mod tests_chain;
#[cfg(test)]
mod tests_chain_x87exit;
#[cfg(test)]
mod tests_child;
#[cfg(test)]
mod tests_codewrite;
#[cfg(test)]
mod tests_defaults;
#[cfg(test)]
mod tests_diffwin;
#[cfg(test)]
mod tests_dirflag;
#[cfg(test)]
mod tests_dos_iretd_flags;
#[cfg(test)]
mod tests_epoch_unread;
#[cfg(test)]
mod tests_exec;
#[cfg(test)]
mod tests_exit_kind_lint;
#[cfg(test)]
mod tests_ext;
#[cfg(test)]
mod tests_facts;
#[cfg(test)]
mod tests_facts_lanes;
#[cfg(test)]
mod tests_facts_pops;
#[cfg(test)]
mod tests_facts_words;
#[cfg(test)]
mod tests_ffree_pop;
#[cfg(test)]
mod tests_first_module;
#[cfg(test)]
mod tests_flags;
#[cfg(test)]
mod tests_helpers;
#[cfg(test)]
mod tests_hostrun;
#[cfg(test)]
mod tests_hwrev;
#[cfg(test)]
mod tests_interp64;
#[cfg(test)]
mod tests_interp64_vec;
#[cfg(test)]
mod tests_ir;
#[cfg(test)]
mod tests_jit_x87_g1;
#[cfg(test)]
mod tests_lea16;
#[cfg(test)]
mod tests_long_edge;
#[cfg(test)]
mod tests_long_flow;
#[cfg(test)]
mod tests_long_gen;
#[cfg(test)]
mod tests_long_hw;
#[cfg(test)]
mod tests_long_lock;
#[cfg(test)]
mod tests_long_x87;
#[cfg(test)]
mod tests_lowered2;
#[cfg(test)]
mod tests_lowered3;
#[cfg(test)]
mod tests_merge_af_flags;
#[cfg(test)]
mod tests_merge_new_forms;
#[cfg(test)]
mod tests_merge_x87_handover;
#[cfg(test)]
mod tests_mxcsr_compiled;
#[cfg(test)]
mod tests_pc_scope;
#[cfg(test)]
mod tests_perf_fix1_p1;
#[cfg(test)]
mod tests_perf_fix1_p12;
#[cfg(test)]
mod tests_perf_fix1_p2;
#[cfg(test)]
mod tests_perf_fix1_p24;
#[cfg(test)]
mod tests_perf_fix1_p3;
#[cfg(test)]
mod tests_perf_fix1_p36;
#[cfg(test)]
mod tests_perf_fix1_p38;
#[cfg(test)]
mod tests_perf_fix1_p4;
#[cfg(test)]
mod tests_perf_fix1_p40;
#[cfg(test)]
mod tests_perf_fix1_p5;
#[cfg(test)]
mod tests_perf_fix1_p8;
#[cfg(test)]
mod tests_perf_fix1_t1;
#[cfg(test)]
mod tests_perf_fix1_t2;
#[cfg(test)]
mod tests_perf_fix1_t3;
#[cfg(test)]
mod tests_perf_fix1_u1;
#[cfg(test)]
mod tests_shld16;
#[cfg(test)]
mod tests_spin;
#[cfg(test)]
mod tests_spin_edges;
#[cfg(test)]
mod tests_state_layout;
#[cfg(test)]
mod tests_storegroups;
#[cfg(test)]
mod tests_tcexec;
#[cfg(test)]
mod tests_tcexec_aam;
#[cfg(test)]
mod tests_tcexec_accumulators;
#[cfg(test)]
mod tests_tcexec_alloca;
#[cfg(test)]
mod tests_tcexec_asm;
#[cfg(test)]
mod tests_tcexec_attention;
#[cfg(test)]
mod tests_tcexec_barrier;
#[cfg(test)]
mod tests_tcexec_body;
#[cfg(test)]
mod tests_tcexec_bytepair;
#[cfg(test)]
mod tests_tcexec_callargs;
#[cfg(test)]
mod tests_tcexec_chop;
#[cfg(test)]
mod tests_tcexec_chunks;
#[cfg(test)]
mod tests_tcexec_countdown;
#[cfg(test)]
mod tests_tcexec_coverage;
#[cfg(test)]
mod tests_tcexec_decided;
#[cfg(test)]
mod tests_tcexec_dirty;
#[cfg(test)]
mod tests_tcexec_divflags;
#[cfg(test)]
mod tests_tcexec_divleaf;
#[cfg(test)]
mod tests_tcexec_dos;
#[cfg(test)]
mod tests_tcexec_entries;
#[cfg(test)]
mod tests_tcexec_exitflags;
#[cfg(test)]
mod tests_tcexec_fastint;
#[cfg(test)]
mod tests_tcexec_fns;
#[cfg(test)]
mod tests_tcexec_fnsave_mmx;
#[cfg(test)]
mod tests_tcexec_frame;
#[cfg(test)]
mod tests_tcexec_fscale;
#[cfg(test)]
mod tests_tcexec_gate;
#[cfg(test)]
mod tests_tcexec_guardedregs;
#[cfg(test)]
mod tests_tcexec_handflags;
#[cfg(test)]
mod tests_tcexec_hook;
#[cfg(test)]
mod tests_tcexec_kept;
#[cfg(test)]
mod tests_tcexec_kinds;
#[cfg(test)]
mod tests_tcexec_ldmxcsr;
#[cfg(test)]
mod tests_tcexec_linkargs;
#[cfg(test)]
mod tests_tcexec_longjmp;
#[cfg(test)]
mod tests_tcexec_loopcall;
#[cfg(test)]
mod tests_tcexec_loopplans;
#[cfg(test)]
mod tests_tcexec_mmxvalues;
#[cfg(test)]
mod tests_tcexec_movmsk;
#[cfg(test)]
mod tests_tcexec_native;
#[cfg(test)]
mod tests_tcexec_ops;
#[cfg(test)]
mod tests_tcexec_ops2;
#[cfg(test)]
mod tests_tcexec_ops2_forget;
#[cfg(test)]
mod tests_tcexec_opt;
#[cfg(test)]
mod tests_tcexec_parallel;
#[cfg(test)]
mod tests_tcexec_patch;
#[cfg(test)]
mod tests_tcexec_patch_flags;
#[cfg(test)]
mod tests_tcexec_plainfp;
#[cfg(test)]
mod tests_tcexec_predicted;
#[cfg(test)]
mod tests_tcexec_predicted_exits;
#[cfg(test)]
mod tests_tcexec_products;
#[cfg(test)]
mod tests_tcexec_ranges;
#[cfg(test)]
mod tests_tcexec_real;
#[cfg(test)]
mod tests_tcexec_rebind;
#[cfg(test)]
mod tests_tcexec_refused;
#[cfg(test)]
mod tests_tcexec_refused_cases;
#[cfg(test)]
mod tests_tcexec_refused_cpu;
#[cfg(test)]
mod tests_tcexec_rep;
#[cfg(test)]
mod tests_tcexec_repflags;
#[cfg(test)]
mod tests_tcexec_returnflags;
#[cfg(test)]
mod tests_tcexec_simd;
#[cfg(test)]
mod tests_tcexec_sincos;
#[cfg(test)]
mod tests_tcexec_site;
#[cfg(test)]
mod tests_tcexec_spintrips;
#[cfg(test)]
mod tests_tcexec_stepkinds;
// The runtime's own test harness (its tests_step_rows.rs runs with it too).
#[cfg(all(test, target_arch = "x86_64", target_os = "linux"))]
#[allow(dead_code)]
#[path = "../../../../runtime/src/interp/tests_step_native32.rs"]
mod tests_native32;
#[cfg(test)]
mod tests_tcexec_steps;
#[cfg(test)]
mod tests_tcexec_stepvec;
#[cfg(test)]
mod tests_tcexec_storefault;
#[cfg(test)]
mod tests_tcexec_tablebase;
#[cfg(test)]
mod tests_tcexec_trapcount;
#[cfg(test)]
mod tests_tcexec_versions;
#[cfg(test)]
mod tests_tcexec_whole;
#[cfg(test)]
mod tests_tcexec_wrapper;
#[cfg(test)]
mod tests_tcexec_x87deferred;
#[cfg(test)]
mod tests_tcexec_x87directed;
#[cfg(test)]
mod tests_tcexec_x87pc;
#[cfg(test)]
mod tests_tcexec_x87pcfixed;
#[cfg(test)]
mod tests_tcexec_x87pcvec;
#[cfg(test)]
mod tests_tcexec_x87values;
#[cfg(test)]
mod tests_tcexec_x87win;
#[cfg(test)]
mod tests_tcexec_x87win3;
#[cfg(test)]
mod tests_tcexec_x87wrap;
#[cfg(test)]
mod tests_tcfn_bswap;
#[cfg(test)]
mod tests_tcfn_farjmp;
#[cfg(test)]
mod tests_tcfn_femms;
#[cfg(test)]
mod tests_tcfn_iretd;
#[cfg(test)]
mod tests_tcfn_overlap;
#[cfg(test)]
mod tests_tcfn_push16;
#[cfg(test)]
mod tests_tcfn_pushfw;
#[cfg(test)]
mod tests_tcfn_smsw;
#[cfg(test)]
mod tests_tcfn_tables;
#[cfg(test)]
mod tests_tcgeneric;
#[cfg(test)]
mod tests_tcwasm;
#[cfg(test)]
mod tests_tso;
#[cfg(test)]
mod tests_tso_fence;
#[cfg(test)]
mod tests_tso_litmus;
#[cfg(test)]
mod tests_vecpointer;
#[cfg(test)]
mod tests_x87;
#[cfg(test)]
mod tests_x87_handover;
#[cfg(test)]
mod tests_x87blockend;
#[cfg(test)]
mod tests_x87default;
#[cfg(test)]
mod tests_x87mode;
#[cfg(test)]
mod tests_x87nan;
#[cfg(test)]
mod tests_x87p;
#[cfg(test)]
mod tests_x87pc;
#[cfg(test)]
mod tests_xchg_lock;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Instant;

use iced_x86::{Instruction, InstructionInfoFactory, OpAccess, Register};
use runtime::Context;
use runtime::interp_api::{
    BlockExit, Flow, Predecoded, accepts, back_edges, edges_to_spin, entry_hooked, resume, resumed,
    set_block_hook, set_thread_exit_hook, step_instr, translated_at,
};
use wasmtime::{
    Caller, Config, Engine, Extern, Func, Instance, LinearMemory, Memory, MemoryCreator,
    MemoryType, Module, Store, TypedFunc,
};

static MODE: AtomicU32 = AtomicU32::new(0);
/// The compile threshold's default: entries before a head is compiled. Measured on Abe at
/// f90c446f, async compile with covered heads, 3 interleaved runs each (traces/jit-NOTES.md):
/// HOT 50 9.83-9.86 s wall / ~18.1 s user, 200 8.95-9.01 / ~14.3, 1000 8.53-8.68 / ~11.7
/// (interpreter 16.13 s). Below it the one compile thread can't keep up (Crysis at 50: 98.7 M
/// flushes deferred, 398 ms from request to publish).
const HOT_DEFAULT: u32 = 1000;
static HOT: AtomicU32 = AtomicU32::new(HOT_DEFAULT);
static BATCH: AtomicU32 = AtomicU32::new(8);
static POLL: AtomicU32 = AtomicU32::new(64);
static SYNC: AtomicU32 = AtomicU32::new(0);
static THREADS: AtomicU32 = AtomicU32::new(1);
static QUEUE: AtomicU32 = AtomicU32::new(16);
static BASE: AtomicUsize = AtomicUsize::new(0);
const SLOT_BASE: u32 = 0xFFFF_0000;
/// State slots in the guest's top 64 KiB: one per thread with a Jit.
const MAX_SLOTS: u32 = (1 << 16) / ir::STATE_SIZE;

/// The state slots in use: a Jit takes one and gives it back when it drops (its thread ends:
/// `thread_gone`). With none free, the thread interprets.
struct Slots {
    next: u32,
    free: Vec<u32>,
}

// ir::S_FS is Regs::fs_base's own offset (tc's state struct is the CPU itself).
const _: () = assert!(std::mem::offset_of!(runtime::Regs, fs_base) == ir::S_FS as usize);
// Block parameter P_ESP is Regs' esp (chain.rs pushes a call's return address).
const _: () = assert!(std::mem::offset_of!(runtime::Regs, esp) == 4 * ir::P_ESP as usize);

impl Slots {
    const fn new() -> Slots {
        Slots {
            next: 0,
            free: Vec::new(),
        }
    }
    fn alloc(&mut self, max: u32) -> Option<u32> {
        if let Some(k) = self.free.pop() {
            return Some(k);
        }
        let k = self.next;
        (k < max).then(|| {
            self.next = k + 1;
            k
        })
    }
    fn release(&mut self, k: u32) {
        self.free.push(k);
    }
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots::new());
static NO_SLOT: AtomicU64 = AtomicU64::new(0);
/// Threads that ended inside a region (`thread_gone` gave their slot back from there).
static GONE_IN_REGION: AtomicU64 = AtomicU64::new(0);

/// A stale head is compiled again at most this often; then it is interpreted for good.
const MAX_STALE: u32 = 3;
/// Instances no live region needs that make `flush` rebuild the store (wasmtime frees an
/// instance only with its store).
const FLUSH_DEAD: u32 = 64;

/// One compiled region, for the report and the dump.
struct Rec {
    /// Its number in publish order, over all threads (the compile log's and the dump's `id`).
    id: u64,
    pc: u32,
    blocks: u32,
    instrs_static: u32,
    stats: front::Stats,
    counts: Arc<Counts>,
}

/// A region's executions and the guest instructions they ran, shared by its `Compiled` (which
/// counts) and its `Rec` (the report). One allocation: `exec` bumps both at each entry, and as
/// two Arcs they were two cache misses there.
#[derive(Default)]
struct Counts {
    /// Entries from the host (those from chains are in CHAINED only: THESEUS_JIT_DUMP, which
    /// lists the regions, doesn't chain).
    execs: AtomicU64,
    instrs: AtomicU64,
}

static RECS: Mutex<Vec<Rec>> = Mutex::new(Vec::new());
/// The regions retired (stale, or their thread gone), summed: (regions, blocks, stats, execs,
/// instrs), so the report's totals keep them.
static RETIRED: Mutex<(u64, u64, front::Stats, u64, u64)> = Mutex::new((
    0,
    0,
    front::Stats {
        instrs: 0,
        lowered: 0,
        fallbacks: 0,
        ops: 0,
        xmm: 0,
    },
    0,
    0,
));
static SMC_EXITS: AtomicU64 = AtomicU64::new(0);
/// Exits for a control word not of the region's mode (front::EXIT_MODE), heads compiled for any
/// control word after FLIPS of them, and exits for a fldcw's notice (front::EXIT_NOTE).
static MODE_EXITS: AtomicU64 = AtomicU64::new(0);
static MODE_GENERIC: AtomicU64 = AtomicU64::new(0);
static NOTE_EXITS: AtomicU64 = AtomicU64::new(0);
/// A head whose regions left this often for the control word's mode (front::EXIT_MODE) is
/// compiled for any control word (ir::X87Mode::Generic): code entered under both modes in turn.
const FLIPS: u8 = 2;
static NEVER_STALE: AtomicU64 = AtomicU64::new(0);
static FLUSHES: AtomicU64 = AtomicU64::new(0);
static COMPILE_FAILS: AtomicU64 = AtomicU64::new(0);
static INTERRUPT_DECLINES: AtomicU64 = AtomicU64::new(0);

/// With THESEUS_JIT_DUMP, the retired regions' records, for the dump (issue 2633).
static RETIRED_RECS: Mutex<Vec<Rec>> = Mutex::new(Vec::new());
static KEEP_RETIRED: AtomicBool = AtomicBool::new(false);

/// Take the record whose counts are `counts` out of RECS, its numbers into RETIRED.
fn retire_rec(counts: &Arc<Counts>) {
    let mut recs = RECS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(k) = recs.iter().position(|r| Arc::ptr_eq(&r.counts, counts)) else {
        return;
    };
    let r = recs.swap_remove(k);
    drop(recs);
    let mut t = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    t.0 += 1;
    t.1 += r.blocks as u64;
    t.2.instrs += r.stats.instrs;
    t.2.lowered += r.stats.lowered;
    t.2.fallbacks += r.stats.fallbacks;
    t.2.ops += r.stats.ops;
    t.2.xmm |= r.stats.xmm;
    t.3 += r.counts.execs.load(Relaxed);
    t.4 += r.counts.instrs.load(Relaxed);
    drop(t);
    if KEEP_RETIRED.load(Relaxed) {
        RETIRED_RECS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(r);
    }
}

/// THESEUS_JIT_COMPLOG's file, and the time its times count from.
struct CompLog {
    file: Mutex<std::fs::File>,
    start: Instant,
}

impl CompLog {
    fn create(path: &std::ffi::OsStr) -> std::io::Result<CompLog> {
        use std::io::Write;
        let mut file = std::fs::File::create(path)?;
        let start = Instant::now();
        let unix = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        writeln!(
            file,
            "# start_unix={:.6}\n#id\tasked_ms\tstarted_ms\tpublished_ms\tthread\tslot\tbatch\tin_batch\tmodule_ns\thead\twas_covered\twasm_bytes\tinstrs\tblocks(pc:instrs:frame)\tdropped",
            unix.as_secs_f64()
        )?;
        Ok(CompLog {
            file: Mutex::new(file),
            start,
        })
    }

    fn write(&self, s: &str) {
        use std::io::Write;
        let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = f.write_all(s.as_bytes()) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| eprintln!("jit: THESEUS_JIT_COMPLOG: {e}"));
        }
    }

    fn ms(&self, t: Instant) -> f64 {
        t.saturating_duration_since(self.start).as_secs_f64() * 1e3
    }
}

/// None unless THESEUS_JIT_COMPLOG names a file that can be written.
fn complog() -> Option<&'static CompLog> {
    static LOG: OnceLock<Option<CompLog>> = OnceLock::new();
    LOG.get_or_init(|| {
        let path = envvar::var_os("THESEUS_JIT_COMPLOG")?;
        CompLog::create(&path)
            .inspect_err(|e| eprintln!("jit: THESEUS_JIT_COMPLOG: {e}"))
            .ok()
    })
    .as_ref()
}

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
/// Builtins the `ext` import ran from regions, of which the region's code had changed after.
static EXT_RUNS: AtomicU64 = AtomicU64::new(0);
static EXT_STALE: AtomicU64 = AtomicU64::new(0);
/// `ext`'s builtin lookups (its per-store cache missed: `find_block`, `calls_back`, NO_WRITE).
static EXT_LOOKUPS: AtomicU64 = AtomicU64::new(0);
/// `ext` runs of a NO_WRITE builtin that skipped the region code check.
static EXT_SKIPS: AtomicU64 = AtomicU64::new(0);
/// THESEUS_JIT_EXT_VERIFY: check the code after a NO_WRITE builtin anyway; a change counts
/// here (the builtin is wrongly listed) and the region leaves as for any changed code.
static EXT_VERIFY: AtomicU32 = AtomicU32::new(0);
static EXT_NOWRITE_BAD: AtomicU64 = AtomicU64::new(0);
/// THESEUS_JIT_CODE_EPOCH: 1 (the default) skips a region's code check at an entry when
/// runtime::code_epoch hasn't moved since its last check (issue 2419); 2 checks anyway and
/// reports a change the epoch missed (EPOCH_MISSES); 0 checks at every entry.
static EPOCH_MODE: AtomicU32 = AtomicU32::new(1);
/// THESEUS_JIT_CHAIN: 1 (the default) chains regions (chain.rs), 0 doesn't, 2 compiles them as
/// for a chain but starts none.
static CHAIN: AtomicU32 = AtomicU32::new(1);
/// A chain's transfers before it comes back to the host, which bounds how long an interrupt
/// another thread requests waits (runtime interrupt.rs): the poll countdown only bounds loops.
const CHAIN_MAX: u32 = 256;
/// Region entries from chains, and regions without a link (both of its places were taken).
static CHAINED: AtomicU64 = AtomicU64::new(0);
/// `prepare` calls: chained entries whose code was to be checked or registers loaded.
static PREPARES: AtomicU64 = AtomicU64::new(0);
static UNLINKED: AtomicU64 = AtomicU64::new(0);
/// Region entries whose code check was skipped (the epoch hadn't moved; counted only under
/// THESEUS_JIT_STATS or THESEUS_JIT_CODE_EPOCH=2, `epoch_skipped`) and made.
static EPOCH_SKIPS: AtomicU64 = AtomicU64::new(0);
static EPOCH_CHECKS: AtomicU64 = AtomicU64::new(0);
/// Entry code checks (`entry_code_ok`, `epoch_skipped`) that found the region's code changed:
/// the changes a skip could have missed. 0 makes a THESEUS_JIT_CODE_EPOCH=2 run's "0 missed"
/// say nothing (issue 2721).
static ENTRY_CHANGES: AtomicU64 = AtomicU64::new(0);
/// THESEUS_JIT_CODE_EPOCH=2: skipped checks whose code had changed (a write path that doesn't
/// move the epoch).
static EPOCH_MISSES: AtomicU64 = AtomicU64::new(0);
/// The code-page map's guest address (Options::code_map): a byte per 4 KiB page, 1 for each
/// page holding a published region's code and the page before it (a store of up to 4 bytes
/// starting there may run into it). Past GUEST_SIZE (at most 3 GB) and below the state slots,
/// opened with them; marks are never cleared (a retired region's page only costs a bump).
/// Its low 20 bits are 0: wasm.rs ORs a store's page number (20 bits) into it.
const CODE_MAP: u32 = 0xFFE0_0000;
const _: () = assert!(CODE_MAP & 0xF_FFFF == 0 && CODE_MAP + (1 << 20) <= SLOT_BASE);
/// Builtins (addresses) that write no guest memory but their return slot and run no guest code
/// (winapi::NO_GUEST_WRITE, resolved by the host): `set_no_write`.
static NO_WRITE: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The builtins at `addrs` write no guest memory but the return slot their call pushes and run
/// no guest code: `ext` skips the region code check after them (winapi::NO_GUEST_WRITE).
pub fn set_no_write(mut addrs: Vec<u32>) {
    addrs.sort_unstable();
    *NO_WRITE.lock().unwrap_or_else(|e| e.into_inner()) = addrs;
}

/// A statistics counter's `+= 1` without a locked add: only the guest thread running JIT code
/// bumps the hot ones, and a count lost to a race between guest threads is only a statistic.
#[inline]
fn bump(c: &AtomicU64) {
    c.store(c.load(Relaxed).wrapping_add(1), Relaxed);
}
/// Hook asks refused because the thread's JIT was busy (guest code run under a fallback or an
/// `ext` builtin): that code was interpreted.
static BUSY: AtomicU64 = AtomicU64::new(0);
static POLLS: AtomicU64 = AtomicU64::new(0);
static DIFF_RUNS: AtomicU64 = AtomicU64::new(0);
static DIFF_BAD: AtomicU64 = AtomicU64::new(0);
static DIFF_SKIP: AtomicU64 = AtomicU64::new(0);
/// The regions with a mismatch (the first MAX_DIFF_PCS), each printed once: the first 20
/// mismatches alone can all be one region's (issue 2185) and hide the others.
static DIFF_PCS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
const MAX_DIFF_PCS: usize = 256;
/// A progress line every this many compared executions: a run that ends by timeout prints no
/// report.
const DIFF_EVERY: u64 = 1 << 24;
/// Background compiles: batches queued, dropped (queue full) and published; the time from
/// request to publish; region lookups that found their head still compiling.
static Q_SENT: AtomicU64 = AtomicU64::new(0);
static Q_FULL: AtomicU64 = AtomicU64::new(0);
/// Requests on the queue not yet taken by a compile thread.
static Q_LEN: AtomicU32 = AtomicU32::new(0);
static Q_DONE: AtomicU64 = AtomicU64::new(0);
static NS_WAIT: AtomicU64 = AtomicU64::new(0);
static Q_ENTRIES: AtomicU64 = AtomicU64::new(0);
/// Heads made `Ent::Covered`, and their entries while covered (not counted toward HOT).
static COVERED: AtomicU64 = AtomicU64::new(0);
static COVERED_ENTRIES: AtomicU64 = AtomicU64::new(0);
static STATS: AtomicU32 = AtomicU32::new(0);
/// Name the regions' functions by their head pc (THESEUS_JIT_PERFMAP: the map's symbols).
static NAMES: AtomicBool = AtomicBool::new(false);
/// Heads not compiled because a region of the batch being formed holds them (`contained`): the
/// batch's own heads, and those still waiting (issue 2742).
static DROPPED_SIBLINGS: AtomicU64 = AtomicU64::new(0);
static DROPPED_WAITING: AtomicU64 = AtomicU64::new(0);
/// THESEUS_JIT_STATS=1: exits at the region's own level by flow (next, jump, call, ret), and
/// those whose target is itself a compiled region (what linking regions would keep in wasm).
static EXITS_BY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static LINKABLE_BY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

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
        ("THESEUS_JIT_THREADS", &THREADS),
        ("THESEUS_JIT_QUEUE", &QUEUE),
    ] {
        if let Some(v) = env_u32(name) {
            var.store(v.max(1), Relaxed);
        }
    }
    SYNC.store(
        u32::from(env_u32("THESEUS_JIT_SYNC").unwrap_or(0) != 0),
        Relaxed,
    );
    STATS.store(
        u32::from(env_u32("THESEUS_JIT_STATS").unwrap_or(0) != 0),
        Relaxed,
    );
    EXT_VERIFY.store(
        u32::from(env_u32("THESEUS_JIT_EXT_VERIFY").unwrap_or(0) != 0),
        Relaxed,
    );
    KEEP_RETIRED.store(envvar::var_os("THESEUS_JIT_DUMP").is_some(), Relaxed);
    // Set, and not empty or 0 (as THESEUS_JIT_PERFMAP's own reader in pe-interp takes it).
    let perfmap = envvar::var_os("THESEUS_JIT_PERFMAP");
    NAMES.store(perfmap.is_some_and(|v| !v.is_empty() && v != "0"), Relaxed);
    complog();
    if let Some(v) = env_u32("THESEUS_JIT_CODE_EPOCH") {
        EPOCH_MODE.store(v.min(2), Relaxed);
    }
    if let Some(v) = env_u32("THESEUS_JIT_CHAIN") {
        CHAIN.store(v.min(2), Relaxed);
    }
    if STATS.load(Relaxed) != 0 {
        runtime::code_epoch::count(true);
    }
    MODE.store(mode, Relaxed);
    if mode == 2 {
        diffwin::configure();
    }
    set_block_hook(hook);
    set_thread_exit_hook(thread_gone);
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
        minimum: usize,
        _maximum: Option<usize>,
        reserved: Option<usize>,
        guard: usize,
    ) -> Result<Box<dyn LinearMemory>, String> {
        // The runtime's allocation: 4 GiB, then runtime::NATIVE_GUARD (64 KiB).
        if reserved.unwrap_or(1 << 32) > 1 << 32 || guard > 64 << 10 {
            return Err(format!(
                "guest memory: reservation {reserved:?} guard {guard}"
            ));
        }
        // chain.rs's link table; every other memory is the guest's, all 4 GiB of it.
        if minimum == chain::LINK_BYTES {
            let m = chain::OwnMem::new(minimum, reserved.unwrap_or(1 << 32), guard)?;
            return Ok(Box::new(m));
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
    E.get_or_init(|| Engine::new(&config()).expect("wasmtime engine"))
}

/// The engine's configuration.
fn config() -> Config {
    {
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
        c
    }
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
    /// Jit::regions, of which the running one is at S_CUR (`running`: fallbacks step its
    /// instructions and check its code). Set by `exec` for the call: valid while regions run, as
    /// the Jit is borrowed then and nothing publishes or retires one (empty before the first).
    regions: *const [Option<Compiled>],
    /// The poll countdown (S_POLL) the thread's back-edge count is up to date with: `exec`'s
    /// start value, less the edges counted since (`count_chained`).
    polled: u32,
    /// S_LEFT at the last time the transfers were counted (`exec`, `stop_chain`), and the
    /// transfers counted by then.
    left: u32,
    hops: u32,
    /// Builtins that ran guest code while an `ext` ran them (the JIT was busy, so that code
    /// was interpreted): `ext` declines them from then on, leaving the jump to the host.
    calls_back: std::collections::HashSet<u32>,
    /// `ext`'s targets, direct-mapped by address: what `ext_kind` found (EXT_*).
    ext_cache: [(u32, u8); EXT_CACHE],
    stop: Option<(u32, u32, Flow)>,
    /// The vector registers (XMM and MMX) of the region `exec` entered (front::Stats::xmm), and
    /// those `prepare` added for others of the chain (ir::S_HAVE is the same), which live in the
    /// state struct while it runs: `fallback` and `ext` copy them out to ctx and back around the
    /// host's step.
    /// The x87 stack too (front::X87_USED).
    xmm: u32,
    /// The difftest's log of what the JIT wrote: address, bytes before.
    log: Option<Vec<(u32, Window)>>,
    info: InstructionInfoFactory,
    limits: wasmtime::StoreLimits,
    /// Jit::elide: a fallback that may have written a code page moves the code epoch.
    elide: bool,
    /// Jit::links exist: the chain helpers read S_EPOCH, so `exec_chain` and `stop_chain` keep
    /// it. Without them nothing reads it, and the code epoch is left unread (runtime
    /// code_epoch: it then doesn't move, and a builtin's return pays no locked add).
    chained: bool,
}

/// For each instruction `k` of a JIT region's `f.instrs`, whether any compiled x87 op in `r`
/// can execute after `Op::Fallback { k, .. }` before the next `Op::Fallback`, `Op::Ext`, or
/// region exit (G1). When false, `fallback` leaves x87 in `ctx.cpu.fpu` without calling
/// `to_plain()`, preserving x87 ring/tag state across consecutive fallbacks (e.g. `fincstp`
/// followed by `fdecstp`).
fn compute_x87_follows(r: &ir::Region, n_instrs: usize) -> Vec<bool> {
    let uses_x87 = |op: &ir::Op| match op {
        ir::Op::X87(_) | ir::Op::FpuImage(..) => true,
        ir::Op::LoadState(o) | ir::Op::StoreState(o, _) => {
            matches!(*o, ir::S_FTOP | ir::S_FCW | ir::S_FCC)
                || (ir::S_ST..ir::S_ST + 64).contains(o)
        }
        _ => false,
    };
    let mut in_x87 = vec![false; r.blocks.len()];
    loop {
        let mut changed = false;
        for bi in (0..r.blocks.len()).rev() {
            let mut live = false;
            for op in r.blocks[bi].ops.iter().rev() {
                match op {
                    ir::Op::Br(ir::Target::Block(e)) | ir::Op::BrIf(_, ir::Target::Block(e)) => {
                        live |= in_x87[e.to as usize];
                    }
                    ir::Op::Call(c) => {
                        if let Some(b) = c.cont {
                            live |= in_x87[b as usize];
                        }
                    }
                    ir::Op::Fallback { .. } | ir::Op::Ext { .. } => live = false,
                    _ if uses_x87(op) => live = true,
                    _ => {}
                }
            }
            if live && !in_x87[bi] {
                in_x87[bi] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut follows = vec![false; n_instrs];
    for blk in &r.blocks {
        let mut live = false;
        for op in blk.ops.iter().rev() {
            match op {
                ir::Op::Br(ir::Target::Block(e)) | ir::Op::BrIf(_, ir::Target::Block(e)) => {
                    live |= in_x87[e.to as usize];
                }
                ir::Op::Call(c) => {
                    if let Some(b) = c.cont {
                        live |= in_x87[b as usize];
                    }
                }
                ir::Op::Ext { .. } => live = false,
                ir::Op::Fallback { k, .. } => {
                    if let Some(slot) = follows.get_mut(*k as usize) {
                        *slot |= live;
                    }
                    live = false;
                }
                _ if uses_x87(op) => live = true,
                _ => {}
            }
        }
    }
    follows
}

/// What a running region's host calls need.
struct Run {
    instrs: Vec<Instruction>,
    /// The code it was compiled from: address, bytes.
    code: Vec<(u32, Box<[u8]>)>,
    /// Per instruction: it may write memory (a fallback that does checks the code after it).
    writes: Vec<bool>,
    /// Per instruction: a compiled x87 op in this region can run after this fallback before the
    /// next fallback or region exit (G1: when false, keep x87 in `ctx.cpu.fpu` without calling
    /// `to_plain()` so consecutive x87 fallbacks like `fincstp; fdecstp` preserve ring/tags).
    x87_follows: Vec<bool>,
    /// Per instruction, made at its first fallback: its predecode and handler hint, so a
    /// fallback doesn't redo `Pre::new` and the handler search each time (they were 9% of
    /// HBM's guest thread). They go with the region: changed code is a new region.
    pre: Box<[OnceCell<Box<Predecoded>>]>,
}

impl Run {
    fn new(
        instrs: Vec<Instruction>,
        code: Vec<(u32, Box<[u8]>)>,
        writes: Vec<bool>,
        x87_follows: Vec<bool>,
    ) -> Run {
        let pre = instrs.iter().map(|_| OnceCell::new()).collect();
        Run {
            instrs,
            code,
            writes,
            x87_follows,
            pre,
        }
    }

    /// Step instruction `k` as `step_instr` would.
    fn step(&self, ctx: &mut Context, k: usize, ins: &Instruction) -> Flow {
        match self.pre.get(k) {
            Some(p) => p
                .get_or_init(|| Box::new(Predecoded::new(ins)))
                .step(ctx, ins),
            None => step_instr(ctx, ins),
        }
    }
}

struct Compiled {
    pc: u32,
    /// Its place in the link table (chain.rs); None if it has none.
    link: Option<u32>,
    func: TypedFunc<i32, i32>,
    run: Arc<Run>,
    /// `run.code` in one allocation (`flat_code`) for `same_code` at each entry: there the
    /// hops to the Run, its code vector and each range's bytes were cache misses (a third of
    /// same_code on HBM, 125 cycles per entry).
    check: Box<[u8]>,
    /// The code epoch at its last code check that matched (0: none yet).
    valid_at: Cell<u64>,
    /// Per frame (ir::Region::frames), shared with the exits that leave from it (`hook`).
    frames: Vec<Rc<[u32]>>,
    replayable: bool,
    /// front::Stats::xmm.
    xmm: u32,
    counts: Arc<Counts>,
    /// Its module (`Jit::mods`) and export index there.
    module: u64,
    export: u32,
}

enum Ent {
    Count(u32),
    /// Waiting for its batch, entered this often since.
    Pending(u32),
    /// Its batch's module is being compiled (`Jit::inflight`), entered this often since.
    InFlight(u32),
    /// A block of a region whose batch is in flight starts here: entries don't count toward
    /// HOT until it is published (else the head would be compiled again meanwhile, as a
    /// region of its own: async over-compiling). Entered this often since.
    Covered(u32),
    Never,
    Done(usize),
}

/// A formed region, waiting for its module.
struct Ready {
    pc: u32,
    blocks: u32,
    stats: front::Stats,
    instrs: Vec<Instruction>,
    x87_follows: Vec<bool>,
    frames: Vec<Vec<u32>>,
    /// The code bytes it was formed from, captured at formation (`same_code` checks them).
    code: Vec<(u32, Box<[u8]>)>,
    /// Its blocks' addresses but its own: heads it covers (`Ent::Covered`).
    covers: Vec<u32>,
    /// Its index in `Jit::regions`, reserved for it when it was formed (it is compiled into its
    /// code, ir::S_CUR).
    index: usize,
    /// For the compile log (empty without it): its blocks, and whether its head was ever
    /// `Ent::Covered` on this thread.
    block_list: Vec<(u32, u32, u32)>,
    was_covered: bool,
    /// Whether its head was dropped from a batch before (`ever_dropped`; 0: no).
    dropped: u32,
    /// Its function's wasm bytes.
    wasm_bytes: u32,
}

/// Which of a batch's formed heads need no region of their own: `blocks[i]` are the blocks (in
/// inline copies too) the region of `heads[i]` runs, and a head is contained if a region that is
/// kept runs a block there. Heads that get hot together are mostly blocks of one another: on HBM
/// half the compiled bytes were regions such heads never entered (issue 2742).
///
/// The regions holding the most of the other heads are kept first, then the one asked for first
/// (`heads`' order: in a loop, the head entered first). A head is only ever contained by a region
/// already kept, so of heads that hold each other one stays, and a head whose only holder is
/// itself contained elsewhere stays too.
fn contained(heads: &[u32], blocks: &[HashSet<u32>]) -> Vec<bool> {
    let holds = |b: &HashSet<u32>, own: u32| {
        heads
            .iter()
            .filter(|&&h| h != own && b.contains(&h))
            .count()
    };
    let mut order: Vec<(usize, u32, &HashSet<u32>)> = heads
        .iter()
        .zip(blocks)
        .enumerate()
        .map(|(i, (&h, b))| (i, h, b))
        .collect();
    // Stable: ties stay in the heads' order.
    order.sort_by_key(|&(_, h, b)| std::cmp::Reverse(holds(b, h)));
    let mut kept: Vec<&HashSet<u32>> = Vec::new();
    let mut out = vec![false; heads.len()];
    for (i, h, b) in order {
        if kept.iter().any(|k| k.contains(&h)) {
            if let Some(o) = out.get_mut(i) {
                *o = true;
            }
        } else {
            kept.push(b);
        }
    }
    out
}

/// One module's regions, in export order, and when it was requested.
struct Batch {
    regions: Vec<Ready>,
    /// The heads made `Ent::Covered` until it is published: those its regions hold that would
    /// have been compiled with it or after it (`contained`), and the other blocks they start at.
    covered: Vec<u32>,
    /// How many of `covered`, from the start, `drop_contained` dropped (the rest are `covers`).
    dropped: usize,
    /// The dropped heads that were waiting for a later batch, with their count then: they wait
    /// again if the queue refuses this one.
    waiting: Vec<(u32, u32)>,
    asked: Instant,
    /// When its `Module::new` started, and how long that took.
    started: Instant,
    module_ns: u64,
}

// ---- The compile queue.

/// A request to the compile threads: one module's wasm, and where its Module goes.
struct Job {
    id: u64,
    bytes: Vec<u8>,
    reply: mpsc::Sender<Built>,
}

struct Built {
    id: u64,
    module: wasmtime::Result<Module>,
    started: Instant,
    module_ns: u64,
}

/// The queue in front of the compile threads, which are started on first use: bounded at
/// THESEUS_JIT_QUEUE requests, served by THESEUS_JIT_THREADS threads at nice 19.
fn queue() -> &'static mpsc::SyncSender<Job> {
    static Q: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
    Q.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Job>(QUEUE.load(Relaxed).max(1) as usize);
        let rx = Arc::new(Mutex::new(rx));
        for n in 0..THREADS.load(Relaxed).max(1) {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name(format!("jit-compile-{n}"))
                .spawn(move || {
                    lower_priority();
                    loop {
                        let job = match rx.lock() {
                            Ok(r) => r.recv(),
                            Err(_) => return,
                        };
                        let Ok(job) = job else { return };
                        Q_LEN.fetch_sub(1, Relaxed);
                        let t = Instant::now();
                        let module = Module::new(engine(), &job.bytes);
                        let ns = t.elapsed().as_nanos() as u64;
                        NS_MODULE.fetch_add(ns, Relaxed);
                        // The guest thread may have gone: its module is dropped.
                        let _ = job.reply.send(Built {
                            id: job.id,
                            module,
                            started: t,
                            module_ns: ns,
                        });
                    }
                })
                .expect("JIT compile thread");
        }
        tx
    })
}

/// The calling thread at nice 19 (Linux: PRIO_PROCESS with who 0 is the calling thread).
fn lower_priority() {
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn setpriority(which: i32, who: u32, prio: i32) -> i32;
        }
        unsafe { setpriority(0, 0, 19) };
    }
}

struct Jit {
    store: Store<HostData>,
    mem: Memory,
    fallback: Func,
    ext: Func,
    log: Func,
    slot_addr: u32,
    /// Its state slot (`SLOTS`), given back on drop.
    slot: u32,
    map: HashMap<u32, Ent>,
    /// Direct-mapped pc -> region index + 1 (u32::MAX: never), in front of `map`.
    fast: Vec<(u32, u32)>,
    /// Retired regions are None; their indices are reused (`free`).
    regions: Vec<Option<Compiled>>,
    free: Vec<usize>,
    /// Stale entries per head (MAX_STALE makes it Never).
    stale: HashMap<u32, u32>,
    /// Mode exits per head (front::EXIT_MODE; FLIPS makes it Generic).
    flips: HashMap<u32, u8>,
    /// The control word each pending head was entered with when it went pending: its region's
    /// x87 mode (front::X87Cfg).
    pend_cw: HashMap<u32, u16>,
    /// Regions left for the control word from an inline frame (`cw_exit`): retired once `hook`
    /// has their frames.
    doomed: Vec<usize>,
    /// The modules with live regions: module, live region count.
    mods: HashMap<u64, (Module, u32)>,
    next_mod: u64,
    /// Instances in `store` (live modules' and dead ones').
    insts: u32,
    /// Dead instances that trigger a flush (FLUSH_DEAD; the tests lower it).
    flush_at: u32,
    pending: Vec<u32>,
    /// Compile in place (THESEUS_JIT_SYNC=1; the tests set it) instead of on the queue.
    sync: bool,
    /// Another queue than `queue()` (the tests').
    tx: Option<mpsc::SyncSender<Job>>,
    /// Batches on the queue, by request id; their modules come back on `built`.
    inflight: HashMap<u64, Batch>,
    next_id: u64,
    built: (mpsc::Sender<Built>, mpsc::Receiver<Built>),
    /// Compile with the difftest's store log (THESEUS_JIT=2; the tests set it).
    log_stores: bool,
    /// The compile log (`complog`; the tests set their own), and with it the heads that were
    /// ever `Ent::Covered` here.
    log_to: Option<&'static CompLog>,
    ever_covered: HashSet<u32>,
    /// With the log, the heads `drop_contained` dropped: 1 as a sibling, 2 while waiting.
    ever_dropped: HashMap<u32, u32>,
    /// The back edges the last `exec` counted (`back_edges`), for the difftest.
    back: u32,
    /// Skip code checks the code epoch makes needless (`EPOCH_MODE`, `epoch_ok`), with JIT
    /// stores into code pages flagged (CODE_MAP).
    elide: bool,
    /// The guest memory's base (CODE_MAP's marks).
    base: usize,
    /// THESEUS_JIT_CODE_EPOCH=2: a skipped code check is made anyway (`epoch_skipped`).
    verify: bool,
    /// A skipped code check goes through `epoch_skipped`: verified, or counted
    /// (THESEUS_JIT_STATS). Otherwise a skip is only `entry_code_ok`'s compare.
    skip_slow: bool,
    /// The store's link table and chain helpers (chain.rs), if regions are compiled to chain.
    links: Option<chain::Links>,
    /// `hook` starts chains (THESEUS_JIT_CHAIN=1).
    chain: bool,
    /// The code epoch the last `exec` started at (tests_chain).
    #[cfg(test)]
    entered_at: u64,
    /// The calls the last `exec` left open, outermost first: their return addresses.
    open: Open,
}

/// A chain's open calls (ir::S_RETS), copied out of the state struct.
#[derive(Clone, Copy, Default)]
struct Open {
    n: usize,
    rets: [u32; ir::RETS as usize],
}

impl Open {
    fn rets(&self) -> &[u32] {
        self.rets.get(..self.n).unwrap_or_default()
    }
}

thread_local! {
    static JIT: RefCell<Option<Jit>> = const { RefCell::new(None) };
    /// No state slot was free for this thread: it interprets for good.
    static OFF: Cell<bool> = const { Cell::new(false) };
    /// Compile every region's x87 ops for any control word (ir::X87Mode::Generic), not for the
    /// one its head was entered with: THESEUS_JIT_X87_GENERIC=1, and the tests.
    static FORCE_GENERIC: Cell<bool> = Cell::new(std::env::var_os("THESEUS_JIT_X87_GENERIC").is_some_and(|v| v == "1"));
    /// The state slot of the Jit in JIT, readable while a region runs (the Jit is borrowed
    /// then), so `thread_gone` can give it back from inside one.
    static SLOT: Cell<Option<u32>> = const { Cell::new(None) };
    /// The slot `thread_gone` gave back while its Jit was borrowed: that Jit's drop, if it ever
    /// runs, doesn't give it back again.
    static GIVEN: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Make `n` this thread's Jit (JIT's value `j`).
fn install_jit(j: &mut Option<Jit>, n: Jit) {
    SLOT.set(Some(n.slot));
    *j = Some(n);
}

/// The thread ends without unwinding (runtime thread_exiting): drop its Jit, giving back its
/// state slot. If a region is running on this stack (the Jit is borrowed: ExitThread or
/// TerminateThread's stop reached from an `ext` builtin, or from guest code a fallback runs,
/// such as a divide error's handler), the thread never comes back to it (kernel32 parks it for
/// good), so the slot is given back now, without the Jit.
fn thread_gone() {
    let _ = JIT.try_with(|j| match j.try_borrow_mut() {
        Ok(mut j) => {
            SLOT.set(None);
            j.take();
        }
        Err(_) => {
            if let Some(k) = SLOT.take() {
                GIVEN.set(Some(k));
                GONE_IN_REGION.fetch_add(1, Relaxed);
                SLOTS.lock().unwrap_or_else(|e| e.into_inner()).release(k);
            }
        }
    });
}

/// Region `r`'s line in the compile log (columns: `CompLog::create`): `times` are when its batch
/// was asked for, started compiling and was published (ms); `of` its thread's state slot, its
/// batch's number on that thread, the regions in the batch and the batch's `Module::new` ns.
fn complog_line(id: u64, times: [f64; 3], of: (u32, u64, usize, u64), r: &Ready) -> String {
    let [asked, started, published] = times;
    let (slot, batch, in_batch, ns) = of;
    let thread = std::thread::current();
    let blocks: Vec<String> = r
        .block_list
        .iter()
        .map(|(pc, n, frame)| format!("{pc:x}:{n}:{frame}"))
        .collect();
    format!(
        "{id}\t{asked:.3}\t{started:.3}\t{published:.3}\t{}\t{slot}\t{batch}\t{in_batch}\t{ns}\t{:x}\t{}\t{}\t{}\t{}\t{}\n",
        thread.name().unwrap_or("?"),
        r.pc,
        u32::from(r.was_covered),
        r.wasm_bytes,
        r.instrs.len(),
        blocks.join(","),
        r.dropped
    )
}

impl Drop for Jit {
    fn drop(&mut self) {
        if let Some(log) = self.log_to
            && !self.inflight.is_empty()
        {
            log.write(&format!(
                "# slot {} gone with {} batches in flight\n",
                self.slot,
                self.inflight.len()
            ));
        }
        for r in self.regions.iter().flatten() {
            retire_rec(&r.counts);
        }
        let given = GIVEN
            .try_with(|g| g.get() == Some(self.slot) && g.take().is_some())
            .unwrap_or(false);
        if !given {
            SLOTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .release(self.slot);
        }
    }
}

/// A store for the slot at `slot`, with its guest memory, fallback and store-log imports.
fn new_store(engine: &Engine, slot: *mut u8) -> (Store<HostData>, Memory, Func, Func, Func) {
    let mut store = Store::new(
        engine,
        HostData {
            ctx: std::ptr::null_mut(),
            slot,
            regions: &[],
            polled: 0,
            left: 0,
            hops: 0,
            calls_back: Default::default(),
            ext_cache: [(0, EXT_EMPTY); EXT_CACHE],
            stop: None,
            xmm: 0,
            log: None,
            info: InstructionInfoFactory::new(),
            limits: wasmtime::StoreLimitsBuilder::new()
                .instances(1 << 20)
                .memories(1 << 20)
                .tables(1 << 20)
                .build(),
            elide: false,
            chained: false,
        },
    );
    // One instance per module: past wasmtime's default limit (10,000 per store).
    store.limiter(|d| &mut d.limits);
    let mem = guest_memory(&mut store);
    let fallback = Func::wrap(&mut store, fallback);
    let ext = Func::wrap(&mut store, ext);
    let log = Func::wrap(&mut store, log_store);
    (store, mem, fallback, ext, log)
}

/// "env" "ext" at wasm.rs X87_EXT + `op` (wasm.rs X87_*): an x87 add, subtract, multiply, divide
/// (a op b) or square root (of a) on the doubles' bits in state struct `slot` (ir::S_X87A,
/// S_X87B) under its control word (ir::S_FCW), by its precision and rounding control as the
/// interpreter's (runtime fpu_pc.rs, deusex-web issue 2463), the result's bits to S_X87A. The JIT
/// calls it only when the control word isn't plain (x87_cw_plain), or rounding to 24 bits by bits
/// can't tell (wasm.rs pc24); a NaN result is the caller's to fix. Not cold: a region for any
/// control word (ir::X87Mode::Generic) calls it for each such operation.
#[inline(never)]
fn x87_host(slot: *mut u8, op: i32) {
    // SAFETY: `slot` is the store's state struct (STATE_SIZE bytes), which the region running
    // this call writes the operands to.
    let (cw, a, b) = unsafe {
        (
            (slot.add(ir::S_FCW as usize) as *const u32).read_unaligned() as u16,
            f64::from_bits((slot.add(ir::S_X87A as usize) as *const u64).read_unaligned()),
            f64::from_bits((slot.add(ir::S_X87B as usize) as *const u64).read_unaligned()),
        )
    };
    let r = match op {
        wasm::X87_ADD => runtime::x87_add(cw, a, b),
        wasm::X87_SUB => runtime::x87_sub(cw, a, b),
        wasm::X87_MUL => runtime::x87_mul(cw, a, b),
        wasm::X87_DIV => runtime::x87_div(cw, a, b),
        _ => runtime::x87_sqrt(cw, a),
    };
    // SAFETY: as above.
    unsafe { (slot.add(ir::S_X87A as usize) as *mut u64).write_unaligned(r.to_bits()) }
}

/// Whether guest memory still holds `code` (address, bytes).
/// `code` as one buffer for `flat_same`: per range, its address and length (u32 LE each), then
/// its bytes.
fn flat_code(code: &[(u32, Box<[u8]>)]) -> Box<[u8]> {
    let mut f = Vec::with_capacity(code.iter().map(|(_, b)| 8 + b.len()).sum());
    for (a, b) in code {
        f.extend_from_slice(&a.to_le_bytes());
        f.extend_from_slice(&(b.len() as u32).to_le_bytes());
        f.extend_from_slice(b);
    }
    f.into_boxed_slice()
}

/// `code_same` on `flat_code(code)`.
fn flat_same(ctx: &Context, mut f: &[u8]) -> bool {
    while let Some((h, rest)) = f.split_first_chunk::<8>() {
        let a = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
        let n = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
        let Some((b, rest)) = rest.split_at_checked(n) else {
            return false;
        };
        let at = runtime::fold(a) as usize;
        let same = at
            .checked_add(n)
            .and_then(|end| ctx.memory.bytes.get(at..end))
            .is_some_and(|have| same_bytes(have, b));
        if !same {
            return false;
        }
        f = rest;
    }
    f.is_empty()
}

fn code_same(ctx: &Context, code: &[(u32, Box<[u8]>)]) -> bool {
    code.iter().all(|(a, b)| {
        let at = runtime::fold(*a) as usize;
        at.checked_add(b.len())
            .and_then(|end| ctx.memory.bytes.get(at..end))
            .is_some_and(|have| same_bytes(have, b))
    })
}

/// Whether `i`'s memory write meets `code`, from the registers before it runs: None when that
/// isn't simple (string ops, stack ops, no single explicit memory operand).
/// Mark the pages of `code` (and the page before each range) in the code-page map (CODE_MAP).
fn mark_code_pages(base: usize, code: &[(u32, Box<[u8]>)]) {
    for (a, b) in code {
        let last = a.wrapping_add((b.len() as u32).max(1) - 1) >> 12;
        let first = (a >> 12).saturating_sub(1);
        for p in first..=last.max(first) {
            // SAFETY: CODE_MAP's 1 MiB is in the guest allocation, opened by `Jit::new_in`.
            unsafe { *((base + CODE_MAP as usize + p as usize) as *mut u8) = 1 };
        }
    }
}

/// A region entry whose code check the code epoch skipped, under THESEUS_JIT_STATS (counted)
/// or THESEUS_JIT_CODE_EPOCH=2 (`verify`: checked anyway; a change found is one a write path
/// made without moving the epoch). Out of line: by default a skip costs only the compare.
#[cold]
#[inline(never)]
fn epoch_skipped(ctx: &Context, r: &Compiled, verify: bool) -> bool {
    bump(&EPOCH_SKIPS);
    if verify && !flat_same(ctx, &r.check) {
        bump(&ENTRY_CHANGES);
        if EPOCH_MISSES.fetch_add(1, Relaxed) < 8 {
            eprintln!(
                "jit: region {:#x}'s code changed with the code epoch unmoved (a write path that doesn't move it)",
                r.pc
            );
        }
        return false;
    }
    true
}

/// Whether the code-page map marks a page from `lo`'s to `hi`'s (inclusive; wrapped: all).
fn code_pages_hit(base: *const u8, lo: u32, hi: u32) -> bool {
    if hi < lo {
        return true;
    }
    // SAFETY: as in mark_code_pages.
    (lo >> 12..=hi >> 12).any(|p| unsafe { *base.add(CODE_MAP as usize + p as usize) } != 0)
}

/// What fallback `i` may write, from the registers before it runs (for `wrote_code_pages`
/// after): its memory operand's bytes (None: not known), and esp and edi before.
struct WriteSpan {
    mem: Option<(u32, u32)>,
    esp: u32,
    edi: u32,
    known: bool,
}

fn write_span(ctx: &Context, i: &Instruction) -> WriteSpan {
    let r = &ctx.cpu.regs;
    let mut s = WriteSpan {
        mem: None,
        esp: r.esp,
        edi: r.edi,
        known: true,
    };
    if i.is_string_instruction() {
        return s;
    }
    let Some(n) = (0..i.op_count()).find(|&n| i.op_kind(n) == iced_x86::OpKind::Memory) else {
        // No explicit memory operand: a write is to the stack, else not known (maskmovq).
        s.known = i.stack_pointer_increment() != 0;
        return s;
    };
    let Some(a) = i.virtual_address(n, 0, |g, _, _| reg_value(r, g)) else {
        s.known = false;
        return s;
    };
    let size = (i.memory_size().size() as u32).max(1);
    let a = write_addr(r, i, a as u32, size);
    s.mem = Some((a, a.wrapping_add(size - 1)));
    s
}

/// Whether fallback `i`, `span` taken before it ran, may have written a page of compiled code:
/// its operand's bytes, the stack between esp before and after (pushes, call, enter), the
/// bytes between edi before and after (string ops, with an element either side).
fn wrote_code_pages(ctx: &Context, i: &Instruction, span: &WriteSpan) -> bool {
    if !span.known {
        return true;
    }
    let base = ctx.memory.as_ptr();
    let r = &ctx.cpu.regs;
    if let Some((lo, hi)) = span.mem
        && code_pages_hit(base, lo, hi)
    {
        return true;
    }
    if r.esp != span.esp {
        let (lo, hi) = (r.esp.min(span.esp), r.esp.max(span.esp));
        if code_pages_hit(base, lo, hi) {
            return true;
        }
    }
    if i.is_string_instruction() {
        let (lo, hi) = (r.edi.min(span.edi), r.edi.max(span.edi));
        if code_pages_hit(base, lo.saturating_sub(16), hi.saturating_add(16)) {
            return true;
        }
    }
    false
}

fn write_hits(ctx: &Context, i: &Instruction, code: &[(u32, Box<[u8]>)]) -> Option<bool> {
    if i.is_string_instruction() || i.stack_pointer_increment() != 0 || bit_string(i) {
        return None;
    }
    let n = (0..i.op_count()).find(|&n| i.op_kind(n) == iced_x86::OpKind::Memory)?;
    let a = i.virtual_address(n, 0, |r, _, _| reg_value(&ctx.cpu.regs, r))? as u32;
    let k = (i.memory_size().size().max(1) as u32).saturating_sub(1);
    Some(
        code.iter()
            .any(|(s, b)| a.wrapping_sub(s.wrapping_sub(k)) < (b.len() as u32).wrapping_add(k)),
    )
}

/// bts/btr/btc [mem], reg: the register's bit offset (signed) reaches past the operand, so the
/// word written isn't at the operand's address (issue 2180).
fn bit_string(i: &Instruction) -> bool {
    use iced_x86::Mnemonic::*;
    matches!(i.mnemonic(), Bts | Btr | Btc)
        && i.op0_kind() == iced_x86::OpKind::Memory
        && i.op1_kind() == iced_x86::OpKind::Register
}

/// The address `i` writes at for a memory access at `a` of `size` bytes: `a`, but for a bit
/// string op (`bit_string`) the word its bit offset selects.
fn write_addr(regs: &runtime::Regs, i: &Instruction, a: u32, size: u32) -> u32 {
    if !bit_string(i) {
        return a;
    }
    let v = reg_value(regs, i.op1_register()).unwrap_or(0) as u32;
    let off = if size == 2 {
        v as u16 as i16 as i32
    } else {
        v as i32
    };
    let words = off >> if size == 2 { 4 } else { 5 };
    a.wrapping_add((words as u32).wrapping_mul(size))
}

/// Whether `i` may write memory.
fn may_write(info: &mut InstructionInfoFactory, i: &Instruction) -> bool {
    info.info(i).used_memory().iter().any(|m| {
        matches!(
            m.access(),
            OpAccess::Write | OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite
        )
    })
}

/// Guest code as formation reads it: each 64-byte chunk is fetched once, so the bytes decoded
/// and the bytes captured for `same_code` are one snapshot, even while another guest thread
/// writes code. Only chunks inside guest memory (`end`, its length) are fetched: past it is the
/// guard (crash.rs guard_guest), so those read as zeros.
struct Snap<F: Fn(u32) -> [u8; 64]> {
    fetch: F,
    end: usize,
    chunks: RefCell<HashMap<u32, [u8; 64]>>,
}

impl<F: Fn(u32) -> [u8; 64]> Snap<F> {
    fn new(fetch: F, end: usize) -> Snap<F> {
        Snap {
            fetch,
            end,
            chunks: RefCell::new(HashMap::new()),
        }
    }
    /// Whether the `len` bytes at `a` are inside guest memory.
    fn inside(&self, a: u32, len: u32) -> bool {
        (runtime::fold(a) as usize).saturating_add(len as usize) <= self.end
    }
    fn chunk(&self, base: u32) -> [u8; 64] {
        if !self.inside(base, 64) {
            return [0; 64];
        }
        *self
            .chunks
            .borrow_mut()
            .entry(base)
            .or_insert_with(|| (self.fetch)(base))
    }
    fn byte(&self, a: u32) -> u8 {
        self.chunk(a & !63)[(a & 63) as usize]
    }
    fn read15(&self, a: u32) -> [u8; 15] {
        let o = (a & 63) as usize;
        let c0 = self.chunk(a & !63);
        let mut w = [0u8; 15];
        if o + 15 <= 64 {
            w.copy_from_slice(&c0[o..o + 15]);
        } else {
            let c1 = self.chunk((a & !63).wrapping_add(64));
            let n = 64 - o;
            w[..n].copy_from_slice(&c0[o..]);
            w[n..].copy_from_slice(&c1[..15 - n]);
        }
        w
    }
}

/// A formed region and its code ranges' bytes.
type FormedCode = (front::Formed, Vec<(u32, Box<[u8]>)>);
/// `FormedCode` with its head.
type FormedHead = (u32, front::Formed, Vec<(u32, Box<[u8]>)>);

/// Form the region at `pc` from guest code read through `fetch` (64-byte chunks) in the `end`
/// bytes of guest memory: the region and its code ranges' bytes, both from one snapshot
/// (`Snap`). None (the head is interpreted) if `front::form` refuses it, or, logged, if its
/// code runs past `end` (an instruction completed by `Snap`'s zeros).
fn form_region(
    pc: u32,
    fetch: impl Fn(u32) -> [u8; 64],
    end: usize,
    plain: &dyn Fn(u32) -> bool,
) -> Option<FormedCode> {
    match form_region_or_why(pc, fetch, end, plain) {
        Ok(r) => Some(r),
        Err(why) => {
            if let Some(line) = why {
                eprintln!("{line}");
            }
            None
        }
    }
}

/// `form_region`, refusing with the line it logs: None if `front::form` refused the head
/// (`code_ranges` logs its refusals there), or the line for code that runs past the end of
/// guest memory.
fn form_region_or_why(
    pc: u32,
    fetch: impl Fn(u32) -> [u8; 64],
    end: usize,
    plain: &dyn Fn(u32) -> bool,
) -> Result<FormedCode, Option<String>> {
    let snap = Snap::new(fetch, end);
    let read = |a: u32| snap.read15(a);
    let f = front::form(pc, &read, plain).ok_or(None)?;
    if let Some(&(a, len)) = f.ranges.iter().find(|&&(a, len)| !snap.inside(a, len)) {
        return Err(Some(format!(
            "jit: code at {pc:#x} runs past the end of guest memory ({a:#x}+{len} > {end:#x}); not formed"
        )));
    }
    let code = f
        .ranges
        .iter()
        .map(|&(a, len)| {
            let b: Box<[u8]> = (0..len).map(|i| snap.byte(a.wrapping_add(i))).collect();
            (a, b)
        })
        .collect();
    Ok((f, code))
}

const FAST: usize = 4096;
fn fast_slot(pc: u32) -> usize {
    (pc.wrapping_mul(0x9E37_79B1) >> 20) as usize
}

/// `a == b` with no call to memcmp. A region's code (a few hundred bytes in a handful of ranges)
/// is compared at every region entry and after every ext builtin (43 M times in an Abe run), and
/// the 8-byte loop plus memcmp for each range's tail cost ~280 cycles per check there. Now 32
/// bytes per step (SSE2, baseline on x86-64) and the tail as overlapping loads.
#[inline(always)]
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let n = a.len();
    if n != b.len() {
        return false;
    }
    let (pa, pb) = (a.as_ptr(), b.as_ptr());
    // SAFETY: every load below reads inside 0..n of both slices.
    unsafe {
        if n >= 16 {
            return wide_same(pa, pb, n);
        }
        let rd64 = |p: *const u8, i: usize| (p.add(i) as *const u64).read_unaligned();
        let rd32 = |p: *const u8, i: usize| (p.add(i) as *const u32).read_unaligned();
        if n >= 8 {
            return rd64(pa, 0) == rd64(pb, 0) && rd64(pa, n - 8) == rd64(pb, n - 8);
        }
        if n >= 4 {
            return rd32(pa, 0) == rd32(pb, 0) && rd32(pa, n - 4) == rd32(pb, n - 4);
        }
        (0..n).all(|i| *pa.add(i) == *pb.add(i))
    }
}

/// `same_bytes` for n >= 16: 32-byte steps, then the last 16 (overlapping) bytes.
/// SAFETY: pa and pb are valid for n >= 16 bytes.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn wide_same(pa: *const u8, pb: *const u8, n: usize) -> bool {
    use std::arch::x86_64::*;
    // The xor of the 16 bytes at i.
    let x = |i: usize| unsafe {
        _mm_xor_si128(
            _mm_loadu_si128(pa.add(i) as *const __m128i),
            _mm_loadu_si128(pb.add(i) as *const __m128i),
        )
    };
    let zero =
        |v: __m128i| unsafe { _mm_movemask_epi8(_mm_cmpeq_epi8(v, _mm_setzero_si128())) == 0xffff };
    let mut i = 0;
    while i + 32 <= n {
        if !zero(unsafe { _mm_or_si128(x(i), x(i + 16)) }) {
            return false;
        }
        i += 32;
    }
    if n - i > 16 && !zero(x(i)) {
        return false;
    }
    i == n || zero(x(n - 16))
}

/// `same_bytes` for n >= 16 elsewhere: 8-byte words, the last one overlapping.
#[cfg(not(target_arch = "x86_64"))]
#[inline(always)]
unsafe fn wide_same(pa: *const u8, pb: *const u8, n: usize) -> bool {
    let rd = |p: *const u8, i: usize| unsafe { (p.add(i) as *const u64).read_unaligned() };
    let mut i = 0;
    while i + 8 <= n {
        if rd(pa, i) != rd(pb, i) {
            return false;
        }
        i += 8;
    }
    i == n || rd(pa, n - 8) == rd(pb, n - 8)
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
        let a = write_addr(regs, i, a as u32, size);
        let mut off = 0u32;
        while off < size {
            let w = (a as u32).wrapping_add(off);
            log.push((w, read_window(ctx, w)));
            off = off.saturating_add(16);
        }
    }
}

/// The link table for `store`; None, logged, if it can't be made (its regions then don't chain).
fn chain_links(store: &mut Store<HostData>, mem: Memory) -> Option<chain::Links> {
    let prepare = Func::wrap(&mut *store, prepare);
    chain::Links::new(store, mem, prepare, CODE_MAP)
        .inspect_err(|e| eprintln!("jit: no chaining on this thread: {e:?}"))
        .ok()
}

impl Jit {
    /// None if no state slot is free.
    fn new(ctx: &Context) -> Option<Jit> {
        Jit::new_in(ctx, engine())
    }

    /// A Jit on another engine (the tests' NaN-canonicalising one), compiling in place only:
    /// the compile threads build for `engine()`.
    fn new_in(ctx: &Context, engine: &Engine) -> Option<Jit> {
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
            // And the code-page map, 1 MiB below them.
            let from = (base + CODE_MAP as usize) & !0xfff;
            let r = unsafe { mprotect(from as *mut u8, (1 << 20) + 0x1000, 3) };
            assert!(r == 0, "JIT: mprotect of the code-page map failed");
        });
        let k = SLOTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .alloc(MAX_SLOTS)?;
        let slot_addr = SLOT_BASE + k * ir::STATE_SIZE;
        // A slot given back may hold its last thread's flag.
        unsafe { ((base + (slot_addr + ir::S_CW) as usize) as *mut u32).write(0) };
        let (mut store, mem, fallback, ext, log) =
            new_store(engine, (base + slot_addr as usize) as *mut u8);
        // Not under the difftest (it undoes stores behind the epoch's back), with guest
        // threads in parallel (the epoch isn't ordered between them), with translated
        // code (its stores move nothing) or folded guest memory (CODE_MAP's pages).
        let elide = EPOCH_MODE.load(Relaxed) != 0
            && MODE.load(Relaxed) != 2
            && !runtime::interrupt::atomic_locked()
            && ctx.funcs.is_empty()
            && runtime::FOLD_MASK == u32::MAX;
        let mode = CHAIN.load(Relaxed);
        // A chain relies on the code epoch. Not where every entry is to be seen by the host:
        // checked again (THESEUS_JIT_CODE_EPOCH=2) or counted by region (THESEUS_JIT_DUMP).
        let links =
            if elide && mode != 0 && EPOCH_MODE.load(Relaxed) == 1 && !KEEP_RETIRED.load(Relaxed) {
                chain_links(&mut store, mem)
            } else {
                None
            };
        Some(Jit {
            store,
            mem,
            fallback,
            ext,
            log,
            slot_addr,
            slot: k,
            map: HashMap::new(),
            fast: vec![(0, 0); FAST],
            regions: Vec::new(),
            free: Vec::new(),
            stale: HashMap::new(),
            flips: HashMap::new(),
            pend_cw: HashMap::new(),
            doomed: Vec::new(),
            mods: HashMap::new(),
            next_mod: 0,
            insts: 0,
            flush_at: FLUSH_DEAD,
            pending: Vec::new(),
            sync: SYNC.load(Relaxed) != 0,
            tx: None,
            inflight: HashMap::new(),
            next_id: 0,
            built: mpsc::channel(),
            log_stores: MODE.load(Relaxed) == 2,
            log_to: complog(),
            ever_covered: HashSet::new(),
            ever_dropped: HashMap::new(),
            back: 0,
            elide,
            base,
            verify: EPOCH_MODE.load(Relaxed) == 2,
            skip_slow: EPOCH_MODE.load(Relaxed) == 2 || STATS.load(Relaxed) != 0,
            chain: links.is_some() && mode == 1,
            links,
            #[cfg(test)]
            entered_at: 0,
            open: Open::default(),
        })
    }

    /// Compile the pending heads as one module: in place when `sync`, else as a request on the
    /// compile queue (the heads are then `InFlight` until `collect` publishes it).
    fn compile_batch(&mut self, ctx: &Context) {
        if !self.sync && Q_LEN.load(Relaxed) >= QUEUE.load(Relaxed).max(1) {
            // Full: never wait, and form nothing yet. The heads stay pending (interpreted).
            Q_FULL.fetch_add(1, Relaxed);
            return;
        }
        let Some((mut batch, bytes)) = self.form_batch(ctx) else {
            return;
        };
        if self.sync {
            let t = Instant::now();
            let module = Module::new(self.store.engine(), &bytes);
            batch.started = t;
            batch.module_ns = t.elapsed().as_nanos() as u64;
            NS_MODULE.fetch_add(batch.module_ns, Relaxed);
            self.publish(batch, module);
            return;
        }
        let id = self.next_id;
        let job = Job {
            id,
            bytes,
            reply: self.built.0.clone(),
        };
        Q_LEN.fetch_add(1, Relaxed);
        if self
            .tx
            .as_ref()
            .unwrap_or_else(|| queue())
            .try_send(job)
            .is_err()
        {
            // Full after all (another guest thread's request): never wait. The heads are
            // interpreted and ask again after HOT entries.
            Q_LEN.fetch_sub(1, Relaxed);
            Q_FULL.fetch_add(1, Relaxed);
            for r in &batch.regions {
                self.map.insert(r.pc, Ent::Count(0));
                self.free.push(r.index);
            }
            self.uncover(&batch.covered);
            for &(h, n) in &batch.waiting {
                self.map.insert(h, Ent::Pending(n));
                self.pending.push(h);
            }
            return;
        }
        Q_SENT.fetch_add(1, Relaxed);
        self.next_id = id.wrapping_add(1);
        for r in &batch.regions {
            self.map.insert(r.pc, Ent::InFlight(0));
        }
        for r in &batch.regions {
            for &h in &r.covers {
                let e = self.map.entry(h).or_insert(Ent::Count(0));
                if let Ent::Count(_) = e {
                    *e = Ent::Covered(0);
                    batch.covered.push(h);
                }
            }
        }
        // The dropped heads are DROPPED_*'s, not these.
        let covers = batch.covered.get(batch.dropped..).unwrap_or_default();
        COVERED.fetch_add(covers.len() as u64, Relaxed);
        if self.log_to.is_some() {
            self.ever_covered.extend(covers);
        }
        self.inflight.insert(id, batch);
    }

    /// Drop the formed regions whose heads the others hold (`contained`), and the heads still
    /// waiting for a later batch that the kept ones hold. They are `Covered` until the batch is
    /// published, and count again from then: returns them. The batch isn't filled up again.
    fn drop_contained(&mut self, formed: &mut Vec<FormedHead>) -> (Vec<u32>, Vec<(u32, u32)>) {
        let heads: Vec<u32> = formed.iter().map(|r| r.0).collect();
        // A block that decoded to nothing (its first instruction is no region's) runs nothing.
        let blocks: Vec<HashSet<u32>> = formed
            .iter()
            .map(|(_, f, _)| {
                let ran = f.block_list().into_iter().filter(|b| b.1 > 0);
                ran.map(|b| b.0).collect()
            })
            .collect();
        let out = contained(&heads, &blocks);
        let mut o = out.iter();
        formed.retain(|_| !o.next().is_some_and(|&o| o));
        let mut gone: Vec<u32> = Vec::new();
        let mut kept: HashSet<u32> = HashSet::new();
        for ((&h, b), &o) in heads.iter().zip(&blocks).zip(&out) {
            if o {
                gone.push(h);
            } else {
                kept.extend(b);
            }
        }
        let siblings = gone.len();
        let mut waiting = Vec::new();
        let map = &self.map;
        self.pending.retain(|h| {
            let hold = kept.contains(h);
            if hold {
                gone.push(*h);
                let n = match map.get(h) {
                    Some(&Ent::Pending(n)) => n,
                    _ => 0,
                };
                waiting.push((*h, n));
            }
            !hold
        });
        DROPPED_SIBLINGS.fetch_add(siblings as u64, Relaxed);
        DROPPED_WAITING.fetch_add((gone.len() - siblings) as u64, Relaxed);
        for (k, &h) in gone.iter().enumerate() {
            self.map.insert(h, Ent::Covered(0));
            if self.log_to.is_some() {
                self.ever_dropped
                    .insert(h, if k < siblings { 1 } else { 2 });
            }
        }
        (gone, waiting)
    }

    /// Form, lower and emit the pending heads: the batch and its wasm, or None if no head
    /// forms a region (those become `Never`).
    fn form_batch(&mut self, ctx: &Context) -> Option<(Batch, Vec<u8>)> {
        let t0 = Instant::now();
        // At most BATCH heads: the rest stay pending (the queue was full while they joined).
        let take = self.pending.len().min(BATCH.load(Relaxed).max(1) as usize);
        let heads: Vec<u32> = self.pending.drain(..take).collect();
        let fetch = |a: u32| ctx.memory.read::<[u8; 64]>(a);
        let plain = |a: u32| accepts(ctx, a) && !translated_at(ctx, a);
        let unnoted = 3 & !runtime::x87_noted();
        // The control word each head was entered with (the thread's now for a head made pending
        // without an entry: the tests'); any after FLIPS mode exits.
        let cws: HashMap<u32, u16> = heads
            .iter()
            .map(|&pc| {
                let cw = self.pend_cw.remove(&pc).unwrap_or(ctx.cpu.fpu.control);
                (pc, cw)
            })
            .collect();
        let mut formed = Vec::new();
        for &pc in &heads {
            match form_region(pc, fetch, ctx.memory.bytes.len(), &plain) {
                Some((f, code)) => formed.push((pc, f, code)),
                None => {
                    self.map.insert(pc, Ent::Never);
                    self.fast[fast_slot(pc)] = (pc, u32::MAX);
                }
            }
        }
        let (covered, waiting) = self.drop_contained(&mut formed);
        let dropped = covered.len();
        let mut irs = Vec::new();
        let mut regions = Vec::new();
        for (pc, f, code) in formed {
            let cw = cws.get(&pc).copied().unwrap_or(ctx.cpu.fpu.control);
            let generic = self.flips.get(&pc).is_some_and(|&n| n >= FLIPS) || FORCE_GENERIC.get();
            let x = front::X87Cfg {
                cw: (!generic).then_some(cw),
                unnoted,
            };
            let (r, stats) = front::lower_cfg(&f, x);
            debug_assert!(ir::verify(&r).is_ok(), "{:?}", ir::verify(&r));
            let mut covers: Vec<u32> = r
                .blocks
                .iter()
                .map(|b| b.pc)
                .filter(|&a| a != r.pc)
                .collect();
            covers.sort_unstable();
            covers.dedup();
            let logged = self.log_to.is_some();
            let index = self.free.pop().unwrap_or_else(|| {
                self.regions.push(None);
                self.regions.len() - 1
            });
            let x87_follows = compute_x87_follows(&r, f.instrs.len());
            regions.push(Ready {
                index,
                block_list: if logged { f.block_list() } else { Vec::new() },
                was_covered: logged && self.ever_covered.contains(&pc),
                dropped: self.ever_dropped.get(&pc).copied().unwrap_or(0),
                wasm_bytes: 0,
                covers,
                pc: r.pc,
                blocks: r.blocks.len() as u32,
                stats,
                instrs: f.instrs,
                x87_follows,
                frames: f.frames,
                code,
            });
            irs.push(r);
        }
        if regions.is_empty() {
            return None;
        }
        let opts = wasm::Options {
            guest_off: 0,
            shared: false,
            log_stores: self.log_stores,
            names: NAMES.load(Relaxed),
            code_map: self.elide.then_some(CODE_MAP),
            // (`elide` can be turned off after `new_in`, by the tests: then there is no map.)
            chain: (self.elide && self.links.is_some() && !self.log_stores)
                .then(|| regions.iter().map(|r| r.index as u32).collect()),
        };
        let refs: Vec<&ir::Region> = irs.iter().collect();
        let (bytes, sizes) = wasm::emit_module(&refs, &opts);
        for (r, n) in regions.iter_mut().zip(sizes) {
            r.wasm_bytes = n;
        }
        NS_LOWER.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
        WASM_BYTES.fetch_add(bytes.len() as u64, Relaxed);
        let now = Instant::now();
        let batch = Batch {
            regions,
            covered,
            dropped,
            waiting,
            asked: now,
            started: now,
            module_ns: 0,
        };
        Some((batch, bytes))
    }

    /// The heads a batch covered count again (from 0): a region of their own may still pay.
    fn uncover(&mut self, covered: &[u32]) {
        for h in covered {
            if let Some(e @ Ent::Covered(_)) = self.map.get_mut(h) {
                *e = Ent::Count(0);
            }
        }
    }

    /// Instantiate `module` (built from `batch`) in this thread's store and make its regions
    /// the heads' entries. A module that failed to build or instantiate makes its heads Never.
    fn publish(&mut self, batch: Batch, module: wasmtime::Result<Module>) {
        let t = Instant::now();
        self.uncover(&batch.covered);
        let module = match module {
            Ok(m) => m,
            Err(e) => return self.fail(&batch.regions, "Module::new", &e),
        };
        let imports = region_imports(
            &module,
            self.mem,
            [self.fallback, self.ext, self.log],
            self.links.as_ref(),
        );
        let inst = match Instance::new(&mut self.store, &module, &imports) {
            Ok(i) => i,
            Err(e) => return self.fail(&batch.regions, "instantiate", &e),
        };
        self.insts += 1;
        let id = self.next_mod;
        self.next_mod += 1;
        let mut live = 0;
        let mut lines = String::new();
        let (asked, started, module_ns) = (batch.asked, batch.started, batch.module_ns);
        let in_batch = batch.regions.len();
        let mut info = InstructionInfoFactory::new();
        for (k, r) in batch.regions.into_iter().enumerate() {
            let func = match inst.get_typed_func::<i32, i32>(&mut self.store, &format!("r{k}")) {
                Ok(f) => f,
                Err(e) => {
                    self.fail(&[r], "export", &e);
                    continue;
                }
            };
            let counts = Arc::new(Counts::default());
            let rec_id = COMPILES.fetch_add(1, Relaxed);
            if let Some(log) = self.log_to {
                let times = [asked, started, t].map(|x| log.ms(x));
                let of = (self.slot, id, in_batch, module_ns);
                lines += &complog_line(rec_id, times, of, &r);
            }
            RECS.lock().unwrap_or_else(|e| e.into_inner()).push(Rec {
                id: rec_id,
                pc: r.pc,
                blocks: r.blocks,
                instrs_static: r.instrs.len() as u32,
                stats: r.stats,
                counts: counts.clone(),
            });
            let replayable = r.instrs.iter().all(replayable);
            if self.elide {
                mark_code_pages(self.base, &r.code);
            }
            let writes = r.instrs.iter().map(|i| may_write(&mut info, i)).collect();
            let link = match &self.links {
                Some(l) => {
                    let link = l.insert(&mut self.store, r.pc, r.index, r.stats.xmm, *func.func());
                    if link.is_none() {
                        UNLINKED.fetch_add(1, Relaxed);
                    }
                    link
                }
                None => None,
            };
            let c = Compiled {
                pc: r.pc,
                link,
                func,
                check: flat_code(&r.code),
                valid_at: Cell::new(0),
                run: Arc::new(Run::new(r.instrs, r.code, writes, r.x87_follows)),
                frames: r.frames.into_iter().map(Rc::from).collect(),
                replayable,
                xmm: r.stats.xmm,
                counts,
                module: id,
                export: k as u32,
            };
            let i = r.index;
            self.regions[i] = Some(c);
            self.map.insert(r.pc, Ent::Done(i));
            self.fast[fast_slot(r.pc)] = (r.pc, i as u32 + 1);
            live += 1;
        }
        if let Some(log) = self.log_to
            && !lines.is_empty()
        {
            log.write(&lines);
        }
        if live > 0 {
            self.mods.insert(id, (module, live));
        }
        MODULES.fetch_add(1, Relaxed);
        NS_INST.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
    }

    /// Heads whose module failed (`what`): Never, interpreted for good; logged.
    fn fail(&mut self, regions: &[Ready], what: &str, e: &wasmtime::Error) {
        let heads: Vec<u32> = regions.iter().map(|r| r.pc).collect();
        self.free.extend(regions.iter().map(|r| r.index));
        for &pc in &heads {
            self.map.insert(pc, Ent::Never);
            self.fast[fast_slot(pc)] = (pc, u32::MAX);
        }
        let n = COMPILE_FAILS.fetch_add(heads.len() as u64, Relaxed);
        if n < 20 {
            eprintln!("jit: {what} failed for heads {heads:x?}, interpreted from now on: {e:?}");
        }
    }

    /// Region `i` is stale (its code changed): drop it, and its module once no region of it
    /// is live; past FLUSH_DEAD dead instances, `flush`.
    fn retire(&mut self, i: usize) {
        let Some(r) = self.regions.get_mut(i).and_then(Option::take) else {
            return;
        };
        self.free.push(i);
        if let (Some(l), Some(k)) = (&self.links, r.link) {
            l.remove(&mut self.store, k);
        }
        retire_rec(&r.counts);
        if let Some(m) = self.mods.get_mut(&r.module) {
            m.1 = m.1.saturating_sub(1);
            if m.1 == 0 {
                self.mods.remove(&r.module);
            }
        }
        if self.insts.saturating_sub(self.mods.len() as u32) >= self.flush_at {
            self.flush();
        }
    }

    /// A new store holding only the live modules' instances (wasmtime frees an instance only
    /// with its store): the live regions' functions are taken from those.
    fn flush(&mut self) {
        FLUSHES.fetch_add(1, Relaxed);
        let (mut store, mem, fallback, ext, log) =
            new_store(&self.store.engine().clone(), self.store.data().slot);
        let links = match self.links {
            Some(_) => chain_links(&mut store, mem),
            None => None,
        };
        let mut insts = HashMap::new();
        for (&id, (module, _)) in &self.mods {
            let imports = region_imports(module, mem, [fallback, ext, log], links.as_ref());
            if let Ok(inst) = Instance::new(&mut store, module, &imports) {
                insts.insert(id, inst);
            }
        }
        let mut lost = Vec::new();
        for (i, slot) in self.regions.iter_mut().enumerate() {
            let Some(r) = slot else { continue };
            let func = insts.get(&r.module).and_then(|inst| {
                inst.get_typed_func::<i32, i32>(&mut store, &format!("r{}", r.export))
                    .ok()
            });
            r.link = None;
            match func {
                Some(f) => {
                    if let Some(l) = &links {
                        r.link = l.insert(&mut store, r.pc, i, r.xmm, *f.func());
                        if let Some(k) = r.link {
                            l.set_valid(k, r.valid_at.get());
                        }
                    }
                    r.func = f;
                }
                None => lost.push(i),
            }
        }
        self.insts = insts.len() as u32;
        self.chain &= links.is_some();
        self.links = links;
        self.store = store;
        self.mem = mem;
        self.fallback = fallback;
        self.ext = ext;
        self.log = log;
        // A module that didn't instantiate again (not expected): its heads are interpreted.
        for i in lost {
            if let Some(r) = self.regions.get_mut(i).and_then(Option::take) {
                self.free.push(i);
                retire_rec(&r.counts);
                self.map.insert(r.pc, Ent::Never);
                self.fast[fast_slot(r.pc)] = (r.pc, u32::MAX);
                self.mods.remove(&r.module);
            }
        }
    }

    /// Publish the modules the compile threads have finished; with `wait`, every batch in
    /// flight (the tests and nothing else: the guest never waits on a compile).
    fn collect(&mut self, wait: bool) {
        while !self.inflight.is_empty() {
            let b = if wait {
                self.built.1.recv().ok()
            } else {
                self.built.1.try_recv().ok()
            };
            let Some(b) = b else { return };
            let Some(mut batch) = self.inflight.remove(&b.id) else {
                continue;
            };
            batch.started = b.started;
            batch.module_ns = b.module_ns;
            NS_WAIT.fetch_add(batch.asked.elapsed().as_nanos() as u64, Relaxed);
            Q_DONE.fetch_add(1, Relaxed);
            self.publish(batch, b.module);
        }
    }

    fn lookup(&mut self, ctx: &Context, pc: u32) -> Option<usize> {
        let s = fast_slot(pc);
        if let Some(&(p, i)) = self.fast.get(s)
            && p == pc
            && i != 0
        {
            return (i != u32::MAX).then(|| i as usize - 1);
        }
        if !self.inflight.is_empty() {
            self.collect(false);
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
                self.pend_cw.insert(pc, ctx.cpu.fpu.control);
                self.pending.len() >= BATCH.load(Relaxed) as usize
            }
            Ent::Pending(n) => {
                // Hot enough not to wait for a full batch any longer.
                *n += 1;
                *n >= hot
            }
            Ent::InFlight(n) => {
                *n += 1;
                Q_ENTRIES.fetch_add(1, Relaxed);
                return None;
            }
            Ent::Covered(n) => {
                *n += 1;
                COVERED_ENTRIES.fetch_add(1, Relaxed);
                return None;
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
        self.regions
            .get(i)
            .and_then(Option::as_ref)
            .is_some_and(|r| flat_same(ctx, &r.check))
    }

    /// Region `i` left for the control word (front::EXIT_MODE, EXIT_NOTE) at guest `res`, the
    /// instruction before at `at`, from inline frame `frame`: the interpreter carries on there.
    /// The region is dropped (from an inline frame once `hook` has its frames: `doomed`), and
    /// its head compiled again after HOT more entries: for the control word it is then entered
    /// with, or (after FLIPS mode exits) for any; after a notice exit, without the fldcw's
    /// check, the notice now given (runtime note_control, as FPU::set_control gives it).
    #[cold]
    #[inline(never)]
    fn cw_exit(
        &mut self,
        i: usize,
        kind: u32,
        at: u32,
        res: u32,
        frame: u32,
        cw: u16,
    ) -> (u32, u32, Flow) {
        let Some(pc) = self.regions.get(i).and_then(Option::as_ref).map(|r| r.pc) else {
            return (at, res, Flow::Next);
        };
        if kind == front::EXIT_NOTE {
            NOTE_EXITS.fetch_add(1, Relaxed);
            runtime::note_control(cw);
        } else {
            MODE_EXITS.fetch_add(1, Relaxed);
            let n = self.flips.entry(pc).or_insert(0);
            *n = n.saturating_add(1);
            if *n == FLIPS {
                MODE_GENERIC.fetch_add(1, Relaxed);
            }
        }
        // Never entered again: not through the map or the fast slots (its index may be reused).
        self.map.insert(pc, Ent::Count(0));
        if let Some(e) = self.fast.get_mut(fast_slot(pc))
            && *e == (pc, i as u32 + 1)
        {
            *e = (0, 0);
        }
        if frame == 0 {
            self.retire(i);
        } else {
            self.doomed.push(i);
        }
        (at, res, Flow::Next)
    }

    /// `same_code` at a region entry: skipped when the code epoch hasn't moved since the
    /// region's last check matched (`elide`; runtime code_epoch lists what moves it).
    #[inline]
    fn entry_code_ok(&mut self, ctx: &Context, i: usize) -> bool {
        // With threads in parallel nothing moves the epoch (runtime code_epoch): every entry is
        // checked and none recorded. On at load, before any Jit (`elide` is then off); later
        // only in tests, and turning it on or off moves the epoch.
        if !self.elide || runtime::interrupt::atomic_locked() {
            return self.same_code(ctx, i);
        }
        let Some(r) = self.regions.get_mut(i).and_then(Option::as_mut) else {
            return false;
        };
        let g = runtime::code_epoch::get();
        if r.valid_at.get() == g {
            return !self.skip_slow || epoch_skipped(ctx, r, self.verify);
        }
        bump(&EPOCH_CHECKS);
        let same = flat_same(ctx, &r.check);
        if same {
            r.valid_at.set(g);
            if let (Some(l), Some(k)) = (&self.links, r.link) {
                l.set_valid(k, g);
            }
        } else {
            bump(&ENTRY_CHANGES);
        }
        same
    }

    /// Run region `i` on ctx, and no other: the exit, and the inline frame it left from.
    fn exec(&mut self, ctx: &mut Context, i: usize) -> (BlockExit, u32) {
        let (x, _, frame) = self.exec_chain(ctx, i, 0);
        (x, frame)
    }

    /// Run region `i` on ctx, and up to `left` more that its exits lead to (chain.rs): the exit
    /// of the last one, which region that is, and the inline frame it left from. The calls the
    /// chain left open are in `open`.
    #[inline]
    fn exec_chain(&mut self, ctx: &mut Context, i: usize, left: u32) -> (BlockExit, usize, u32) {
        let slot = self.store.data().slot;
        unsafe {
            std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
            (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
            (slot.add(ir::S_FS as usize) as *mut u32).write(ctx.cpu.regs.fs_base);
        }
        // The poll countdown (wasm.rs reads it from S_POLL): POLL back edges, or fewer when the
        // thread's back-edge count reaches a spin wait's sooner, so the region's poll exit is
        // that edge and `body` hands the turn over there, as the interpreter does (issue 2209).
        let poll = POLL.load(Relaxed).max(1).min(edges_to_spin());
        let r = self.regions[i].as_ref().expect("JIT: a live region");
        // S_EPOCH is the chain helpers' (`HostData::chained`): no reader, no read.
        let chained = self.links.is_some();
        let epoch = if chained {
            runtime::code_epoch::get()
        } else {
            0
        };
        #[cfg(test)]
        {
            self.entered_at = epoch;
        }
        unsafe {
            let wr = |o: u32, v: u32| (slot.add(o as usize) as *mut u32).write(v);
            wr(ir::S_POLL, poll);
            wr(ir::S_COUNT, 0);
            wr(ir::S_CUR, i as u32);
            wr(ir::S_HAVE, r.xmm);
            wr(ir::S_LEFT, left);
            wr(ir::S_SP, 0);
            (slot.add(ir::S_EPOCH as usize) as *mut u64).write_unaligned(epoch);
        }
        if r.xmm & front::X87_USED != 0 {
            ctx.cpu.fpu.to_plain();
        }
        xmm_in(ctx, slot, r.xmm);
        let d = self.store.data_mut();
        d.ctx = ctx;
        d.xmm = r.xmm;
        d.regions = &raw const self.regions[..];
        (d.polled, d.left, d.hops) = (poll, left, 0);
        d.stop = None;
        d.elide = self.elide;
        d.chained = chained;
        // Back to the region before (0) when the call returns or unwinds.
        let region = runtime::jit_region::enter(r.pc);
        let res = match r.func.call(&mut self.store, self.slot_addr as i32) {
            Ok(x) => x as u32,
            Err(e) => {
                // The region it stopped in, and the registers that one was entered with, which
                // are in the state struct (a chain's transfers are not in ctx).
                let cur = unsafe { (slot.add(ir::S_CUR as usize) as *const u32).read() };
                let pc = self
                    .regions
                    .get(cur as usize)
                    .and_then(Option::as_ref)
                    .map_or(r.pc, |c| c.pc);
                runtime::jit_region::set(pc);
                unsafe { regs_out(slot, ctx) };
                panic!("JIT region {pc:#x}: {e:?}")
            }
        };
        drop(region);
        unsafe { regs_out(slot, ctx) };
        let d = self.store.data();
        let (xmm, polled, mut hops) = (d.xmm, d.polled, d.hops);
        let left = d.left;
        xmm_out(slot, ctx, xmm);
        let rd = |o: u32| unsafe { (slot.add(o as usize) as *const u32).read() };
        // A store into a page of compiled code (wasm.rs): another region's code, or this
        // one's, may have changed.
        if rd(ir::S_CW) != 0 {
            unsafe { (slot.add(ir::S_CW as usize) as *mut u32).write(0) };
            runtime::code_epoch::bump(runtime::code_epoch::Site::JitStore);
        }
        let (kind, at, count, frame, next) = (
            rd(ir::S_KIND),
            rd(ir::S_AT),
            rd(ir::S_COUNT),
            rd(ir::S_FRAME),
            rd(ir::S_NEXT),
        );
        // The back edges the region took (each counts the poll countdown down; front.rs
        // EXIT_POLL). A poll's own edge is left to `body`, which counts it as the interpreter
        // would, hands the turn over if it is a spin wait's (see `poll` above) and may serve an
        // interrupt there; the others cross no spin wait's edge.
        let mut taken = polled.saturating_sub(rd(ir::S_POLL));
        if kind == front::EXIT_POLL {
            taken = taken.saturating_sub(1);
        }
        if taken > 0 {
            back_edges(taken);
        }
        self.back = taken;
        self.open.n = rd(ir::S_SP).min(ir::RETS) as usize;
        for (k, r) in self.open.rets.iter_mut().take(self.open.n).enumerate() {
            *r = rd(ir::S_RETS + 4 * k as u32);
        }
        hops += left.saturating_sub(rd(ir::S_LEFT));
        if hops != 0 {
            CHAINED.fetch_add(hops as u64, Relaxed);
        }
        // The region it left: the one entered, or the last of the chain.
        let cur = rd(ir::S_CUR) as usize;
        // The chain's instructions go to its first region.
        let c = &r.counts;
        c.execs.store(c.execs.load(Relaxed) + 1, Relaxed);
        c.instrs
            .store(c.instrs.load(Relaxed) + count as u64, Relaxed);
        let (at, next, flow) = match kind {
            ir::EXIT_NEXT => (at, res, Flow::Next),
            ir::EXIT_JUMP => (at, 0, Flow::Jump(res)),
            front::EXIT_POLL => {
                // A back edge (`res <= at`): `body` counts it and may serve an interrupt there;
                // the others the region took are counted here.
                POLLS.fetch_add(1, Relaxed);
                (at, 0, Flow::Jump(res))
            }
            front::EXIT_SMC => {
                SMC_EXITS.fetch_add(1, Relaxed);
                (at, res, Flow::Next)
            }
            ir::EXIT_CALL => {
                // `body` pushes the return address (runtime interp.rs hook_exit).
                let sp = ctx.cpu.regs.esp.wrapping_sub(4);
                if self.elide && code_pages_hit(ctx.memory.as_ptr(), sp, sp.wrapping_add(3)) {
                    runtime::code_epoch::bump(runtime::code_epoch::Site::JitPush);
                }
                (at, next, Flow::Call(res))
            }
            ir::EXIT_RET => (at, 0, Flow::Ret(res)),
            front::EXIT_MODE | front::EXIT_NOTE => {
                self.cw_exit(cur, kind, at, res, frame, ctx.cpu.fpu.control)
            }
            _ => self.store.data_mut().stop.take().expect("fallback stop"),
        };
        let x = BlockExit {
            at,
            next,
            flow,
            instrs: count,
        };
        (x, cur, frame)
    }
}

/// The general registers and the flags from the state struct back to ctx.
///
/// # Safety
/// `slot` is a state slot.
#[inline(always)]
unsafe fn regs_out(slot: *const u8, ctx: &mut Context) {
    unsafe {
        std::ptr::copy_nonoverlapping(slot, &mut ctx.cpu.regs as *mut _ as *mut u8, 32);
        ctx.cpu.flags =
            runtime::Flags::from_bits_retain((slot.add(ir::S_FLAGS as usize) as *const u32).read());
    }
}

/// The running region (ir::S_CUR), for a host call it makes.
fn running(d: &HostData) -> &Compiled {
    // SAFETY: the slot is this store's; `regions` is set by `exec`, which is running one of them.
    let (cur, regions) = unsafe {
        (
            (d.slot.add(ir::S_CUR as usize) as *const u32).read(),
            &*d.regions,
        )
    };
    regions
        .get(cur as usize)
        .and_then(Option::as_ref)
        .expect("JIT: a running region")
}

/// Before the host runs something for a region: count the back edges the chain took on the way
/// to it, as each region's exit to the host does (`exec`), so that guest code or a spin wait the
/// host runs now finds the count the interpreter would have.
#[inline]
fn count_chained(d: &mut HostData) {
    let now = unsafe { (d.slot.add(ir::S_POLL as usize) as *const u32).read() };
    if now < d.polled {
        back_edges(d.polled - now);
        d.polled = now;
    }
}

/// After it (`edges`: edges_to_spin before): the chain goes on under the epoch as it is now (a
/// builtin has moved it, so `prepare` sees an interrupt that one left pending); or not at all if
/// guest code the host ran counted back edges (the countdown no longer ends at the next spin
/// wait), or with threads now in parallel.
#[inline]
fn stop_chain(d: &mut HostData, edges: u32) {
    unsafe {
        if d.chained {
            (d.slot.add(ir::S_EPOCH as usize) as *mut u64)
                .write_unaligned(runtime::code_epoch::get());
        }
        if edges_to_spin() != edges || runtime::interrupt::atomic_locked() {
            let at = d.slot.add(ir::S_LEFT as usize) as *mut u32;
            d.hops += d.left.saturating_sub(at.read());
            d.left = 0;
            at.write(0);
        }
    }
}

/// The chain helpers' import (chain.rs): a region (`index`: its link's E_INDEX) is to be entered
/// from a chain, but its code wasn't checked at the epoch the chain goes by, or it uses vector
/// registers the state struct doesn't hold. Does what `hook` does at an entry for both: 1, or 0
/// (having changed nothing the chain goes by) if the region is to be entered from the host, which
/// finds the code changed again and drops the region, or finds the interrupt.
fn prepare(mut caller: Caller<'_, HostData>, index: i32) -> i32 {
    bump(&PREPARES);
    let d = caller.data_mut();
    // SAFETY: as in `running`: `exec` is running one of them, on this ctx.
    let (ctx, regions) = unsafe { (&mut *d.ctx, &*d.regions) };
    // The region's index plus 1: a free link's 0 finds none.
    let i = (index as u32 as usize).wrapping_sub(1);
    let Some(r) = regions.get(i).and_then(Option::as_ref) else {
        return 0;
    };
    if runtime::max_depth() == 0 {
        return 0;
    }
    // The epoch first, as in `entry_code_ok`: a write after the comparison has moved it on.
    let g = runtime::code_epoch::get();
    if r.valid_at.get() != g {
        bump(&EPOCH_CHECKS);
        if !flat_same(ctx, &r.check) {
            return 0;
        }
        r.valid_at.set(g);
    }
    // ctx has the registers the state struct doesn't: no region of the chain used them.
    let more = r.xmm & !d.xmm;
    if more & front::X87_USED != 0 {
        ctx.cpu.fpu.to_plain();
    }
    xmm_in(ctx, d.slot, more);
    d.xmm |= more;
    unsafe {
        (d.slot.add(ir::S_EPOCH as usize) as *mut u64).write_unaligned(g);
        (d.slot.add(ir::S_HAVE as usize) as *mut u32).write(d.xmm);
    }
    1
}

/// What a region's module imports, in order (wasm.rs `emit_module`): the store log only for the
/// difftest's, the chain helpers only for one compiled to chain.
fn region_imports(
    module: &Module,
    mem: Memory,
    [fallback, ext, log]: [Func; 3],
    links: Option<&chain::Links>,
) -> Vec<Extern> {
    let mut v = vec![
        Extern::Memory(mem),
        Extern::Func(fallback),
        Extern::Func(ext),
    ];
    match module.imports().len() {
        3 => {}
        4 => v.push(Extern::Func(log)),
        _ => v.extend(links.iter().flat_map(|l| l.funcs).map(Extern::Func)),
    }
    v
}

/// The vector registers in `mask` (front::Stats::xmm: bit r xmm r, bit 8 + r mm r) from ctx
/// into the state struct (ir::S_XMM, ir::S_MM); with front::X87_USED, the x87 stack and control
/// word and condition codes (ir::S_FTOP, ir::S_ST, ir::S_FCW, ir::S_FCC).
fn xmm_in(ctx: &Context, slot: *mut u8, mask: u32) {
    if mask & front::MXCSR_USED != 0 {
        unsafe {
            (slot.add(ir::S_MXCSR as usize) as *mut u32).write(ctx.cpu.mxcsr);
        }
    }
    if mask & front::X87_USED != 0 {
        let fpu = &ctx.cpu.fpu;
        unsafe {
            (slot.add(ir::S_FTOP as usize) as *mut u32).write(fpu.st_top as u32);
            (slot.add(ir::S_FCW as usize) as *mut u32).write(fpu.control as u32);
            (slot.add(ir::S_FCC as usize) as *mut u32).write(fpu.cc as u32);
            for (k, v) in fpu.st.iter().enumerate() {
                (slot.add(ir::S_ST as usize + 8 * k) as *mut u64).write_unaligned(v.to_bits());
            }
        }
    }
    // Test a whole bank before scanning its lanes or building the MMX array.
    if mask & 0xff != 0 {
        #[cfg(test)]
        tests_exec::bank_scan(0);
        for r in (0..8).filter(|r| mask & 1 << r != 0) {
            let v = ctx.cpu64.xmm[r].to_le_bytes();
            unsafe {
                let at = slot.add(ir::xmm_off(r as u32, 0) as usize);
                std::ptr::copy_nonoverlapping(v.as_ptr(), at, 16);
            }
        }
    }
    if mask & 0xff00 == 0 {
        return;
    }
    #[cfg(test)]
    tests_exec::bank_scan(1);
    let mm = mm_regs(&ctx.cpu.mmx);
    for r in (0..8).filter(|r| mask & 1 << (8 + r) != 0) {
        let v = mm[r].to_le_bytes();
        unsafe {
            let at = slot.add(ir::xmm_off(8 + r as u32, 0) as usize);
            std::ptr::copy_nonoverlapping(v.as_ptr(), at, 8);
        }
    }
}

/// The vector registers in `mask` from the state struct back to ctx.
fn xmm_out(slot: *const u8, ctx: &mut Context, mask: u32) {
    if mask & front::X87_USED != 0 {
        let fpu = &mut ctx.cpu.fpu;
        unsafe {
            // The region keeps it in 0..=8 (ir::X87).
            fpu.st_top = ((slot.add(ir::S_FTOP as usize) as *const u32).read() as usize).min(8);
            fpu.control = (slot.add(ir::S_FCW as usize) as *const u32).read() as u16;
            fpu.cc = (slot.add(ir::S_FCC as usize) as *const u32).read() as u16;
            for (k, v) in fpu.st.iter_mut().enumerate() {
                *v = f64::from_bits(
                    (slot.add(ir::S_ST as usize + 8 * k) as *const u64).read_unaligned(),
                );
            }
        }
    }
    // Test a whole bank before scanning its lanes or building the MMX array.
    if mask & 0xff != 0 {
        #[cfg(test)]
        tests_exec::bank_scan(2);
        for r in (0..8).filter(|r| mask & 1 << r != 0) {
            let mut v = [0u8; 16];
            unsafe {
                let at = slot.add(ir::xmm_off(r as u32, 0) as usize);
                std::ptr::copy_nonoverlapping(at, v.as_mut_ptr(), 16);
            }
            ctx.cpu64.xmm[r] = u128::from_le_bytes(v);
        }
    }
    if mask & 0xff00 == 0 {
        return;
    }
    #[cfg(test)]
    tests_exec::bank_scan(3);
    let m = &mut ctx.cpu.mmx;
    let regs = [
        &mut m.mm0, &mut m.mm1, &mut m.mm2, &mut m.mm3, &mut m.mm4, &mut m.mm5, &mut m.mm6,
        &mut m.mm7,
    ];
    for (r, reg) in regs
        .into_iter()
        .enumerate()
        .filter(|(r, _)| mask & 1 << (8 + r) != 0)
    {
        let mut v = [0u8; 8];
        unsafe {
            let at = slot.add(ir::xmm_off(8 + r as u32, 0) as usize);
            std::ptr::copy_nonoverlapping(at, v.as_mut_ptr(), 8);
        }
        *reg = runtime::m64(u64::from_le_bytes(v));
    }
}

/// mm0-7 as u64s.
fn mm_regs(m: &runtime::MMX) -> [u64; 8] {
    [m.mm0, m.mm1, m.mm2, m.mm3, m.mm4, m.mm5, m.mm6, m.mm7].map(runtime::m64_to_u64)
}

/// The fallback import: the interpreter steps the running region's instruction k.
fn fallback(mut caller: Caller<'_, HostData>, k: i32) -> i32 {
    bump(&FALLBACK_CALLS);
    // Not the region's code: a FAIL raised here isn't tagged with its entry registers.
    let _host = runtime::jit_region::enter(0);
    let d = caller.data_mut();
    let ctx = unsafe { &mut *d.ctx };
    let slot = d.slot;
    unsafe { regs_out(slot, ctx) };
    xmm_out(slot, ctx, d.xmm);
    let run: *const Run = Arc::as_ptr(&running(d).run);
    // SAFETY: the running region's, which nothing retires meanwhile (HostData::regions).
    let run = unsafe { &*run };
    count_chained(d);
    let edges = edges_to_spin();
    let Some(ins) = run.instrs.get(k as usize).copied() else {
        panic!("JIT: fallback {k} out of range");
    };
    if let Some(c) = FALLBACK_BY.get(ins.mnemonic() as usize) {
        bump(c);
    }
    if let Some(log) = d.log.as_mut() {
        log_writes(&mut d.info, ctx, &ins, log);
    }
    // Whether it may write the region's code, from the registers before it runs: Some(false)
    // decided (its one memory operand is outside), else the code is compared after.
    let writes = run.writes.get(k as usize).copied().unwrap_or(true);
    let near = if writes {
        write_hits(ctx, &ins, &run.code)
    } else {
        Some(false)
    };
    let span = (writes && d.elide).then(|| write_span(ctx, &ins));
    let flow = run.step(ctx, k as usize, &ins);
    // Into a page of compiled code: the code epoch moves (runtime code_epoch).
    if let Some(s) = span
        && wrote_code_pages(ctx, &ins, &s)
    {
        runtime::code_epoch::bump(runtime::code_epoch::Site::JitFallback);
    }
    // A write into the region's own code: leave at the next instruction (front.rs EXIT_SMC).
    let smc = matches!(flow, Flow::Next) && near != Some(false) && !code_same(ctx, &run.code);
    let leaving = !matches!(flow, Flow::Next) || smc;
    // Keep x87 tags/ring in `ctx.cpu.fpu` across fallbacks when no compiled x87 op follows in
    // this region before the next fallback or exit (G1). Clearing X87_USED in S_HAVE ensures a
    // chained successor that uses x87 goes through `prepare` and flattens on entry.
    let need_x87 = !leaving && run.x87_follows.get(k as usize).copied().unwrap_or(true);
    if need_x87 {
        ctx.cpu.fpu.to_plain();
        d.xmm |= front::X87_USED;
    } else {
        d.xmm &= !front::X87_USED;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
        (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
        (slot.add(ir::S_FS as usize) as *mut u32).write(ctx.cpu.regs.fs_base);
        (slot.add(ir::S_HAVE as usize) as *mut u32).write(d.xmm);
    }
    xmm_in(ctx, slot, d.xmm);
    stop_chain(d, edges);
    match flow {
        Flow::Next if !smc => 0,
        Flow::Next => {
            SMC_EXITS.fetch_add(1, Relaxed);
            caller.data_mut().stop = Some((ins.ip32(), ins.next_ip32(), Flow::Next));
            1
        }
        f => {
            caller.data_mut().stop = Some((ins.ip32(), ins.next_ip32(), f));
            1
        }
    }
}

/// The ext import (`ir::Op::Ext`): a region's tail jump to `target` out of an inline call,
/// typically an import thunk's `jmp [iat]`. A builtin runs here, exactly as the interpreter's
/// jump to it would run it (runtime interp.rs `hook_exit`: a jump to a builtin is
/// `dispatch(t)`, and that level of `body` returns what it returns), at the inline call's
/// level (`depth` + 1, as `resume` would run it). Returns 0, having run nothing, for anything
/// else (guest code, translated code), under the difftest (which replays regions and can't
/// undo a builtin) and for a builtin that ran guest code before (`calls_back`); 1 once run,
/// with the state and the address returned to (S_RES) in the state struct; 2 if the region's
/// code changed while it ran (the region then leaves). At wasm.rs X87_EXT + op: x87_host, 0.
fn ext(mut caller: Caller<'_, HostData>, target: i32) -> i32 {
    let t = target as u32;
    if let Some(op) = t.checked_sub(wasm::X87_EXT) {
        x87_host(caller.data().slot, op as i32);
        return 0;
    }
    // Not the region's code: a FAIL raised in the builtin isn't tagged with its entry registers.
    let _host = runtime::jit_region::enter(0);
    if MODE.load(Relaxed) == 2 {
        return 0;
    }
    let d = caller.data_mut();
    let ctx = unsafe { &mut *d.ctx };
    let kind = ext_kind(d, ctx, t);
    if kind == EXT_DECLINE {
        return 0;
    }
    let slot = d.slot;
    unsafe { regs_out(slot, ctx) };
    xmm_out(slot, ctx, d.xmm);
    count_chained(d);
    let edges = edges_to_spin();
    // The return slot the builtin's call rewrites (runtime run_builtin pops it, call_builtin
    // pushes its marker there).
    let ret_slot = ctx.cpu.regs.esp;
    let busy = BUSY.load(Relaxed);
    let yields = runtime::yields();
    ctx.cpu.fpu.to_plain();
    ctx.depth += 1;
    let r = ctx.dispatch(t);
    ctx.depth -= 1;
    let ran_guest = BUSY.load(Relaxed) != busy;
    if ran_guest {
        d.calls_back.insert(t);
        d.ext_cache[ext_index(t)] = (t, EXT_DECLINE);
    }
    if running(d).xmm & front::X87_USED != 0 {
        ctx.cpu.fpu.to_plain();
        d.xmm |= front::X87_USED;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(&ctx.cpu.regs as *const _ as *const u8, slot, 32);
        (slot.add(ir::S_FLAGS as usize) as *mut u32).write(ctx.cpu.flags.bits());
        (slot.add(ir::S_FS as usize) as *mut u32).write(ctx.cpu.regs.fs_base);
        (slot.add(ir::S_RES as usize) as *mut u32).write(r);
        (slot.add(ir::S_HAVE as usize) as *mut u32).write(d.xmm);
    }
    xmm_in(ctx, slot, d.xmm);
    stop_chain(d, edges);
    bump(&EXT_RUNS);
    // A builtin that writes no guest memory leaves the code as it was, unless guest code ran
    // under it, another guest thread ran meanwhile, or the code holds its return slot.
    let skip = kind == EXT_NO_WRITE
        && !ran_guest
        && runtime::yields() == yields
        && !running(d).run.code.iter().any(|(a, b)| {
            ret_slot < a.wrapping_add(b.len() as u32) && *a < ret_slot.wrapping_add(4)
        });
    if skip && EXT_VERIFY.load(Relaxed) == 0 {
        bump(&EXT_SKIPS);
        return 1;
    }
    if code_same(ctx, &running(d).run.code) {
        1
    } else {
        if skip {
            if EXT_NOWRITE_BAD.fetch_add(1, Relaxed) < 4 {
                eprintln!(
                    "jit: ext: builtin {t:#x} is listed as writing no guest memory, but the region's code changed"
                );
            }
        }
        EXT_STALE.fetch_add(1, Relaxed);
        2
    }
}

/// `ext_cache`'s size and kinds: not run in place (guest or translated code, or a builtin that
/// ran guest code: `calls_back`), a builtin, a NO_WRITE builtin, nothing cached.
const EXT_CACHE: usize = 64;
const EXT_DECLINE: u8 = 0;
const EXT_BUILTIN: u8 = 1;
const EXT_NO_WRITE: u8 = 2;
const EXT_EMPTY: u8 = 3;

#[inline]
fn ext_index(t: u32) -> usize {
    (t ^ (t >> 6)) as usize % EXT_CACHE
}

/// What `ext` does with a jump to `t` (EXT_*), from the cache or found and cached. `blocks` and
/// NO_WRITE don't change while a program runs; `calls_back` only grows, and updates the cache.
#[inline]
fn ext_kind(d: &mut HostData, ctx: &Context, t: u32) -> u8 {
    let e = &mut d.ext_cache[ext_index(t)];
    if e.0 == t && e.1 != EXT_EMPTY {
        return e.1;
    }
    bump(&EXT_LOOKUPS);
    let kind = if d.calls_back.contains(&t) || ctx.find_block(t).is_none() {
        EXT_DECLINE
    } else if NO_WRITE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .binary_search(&t)
        .is_ok()
    {
        EXT_NO_WRITE
    } else {
        EXT_BUILTIN
    };
    *e = (t, kind);
    kind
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
    // The difftest before its window (THESEUS_JIT_DIFF_FROM): interpret; nothing is compiled.
    if MODE.load(Relaxed) == 2 && !diffwin::open() {
        return None;
    }
    let (x, frames, open) = JIT.with(|j| {
        // An interrupt is pending: interpret, so it is served where the interpreter serves it
        // (its next back edge or call). A region runs at most POLL back edges before it
        // leaves, so this bounds the wait across region calls too.
        if runtime::max_depth() == 0 {
            INTERRUPT_DECLINES.fetch_add(1, Relaxed);
            return None;
        }
        // Busy (a fallback or an ext builtin re-entered the interpreter): interpret.
        let Ok(mut j) = j.try_borrow_mut() else {
            BUSY.fetch_add(1, Relaxed);
            return None;
        };
        if j.is_none() {
            if OFF.get() {
                return None;
            }
            match Jit::new(ctx) {
                Some(n) => install_jit(&mut *j, n),
                None => {
                    // No state slot free: this thread interprets.
                    OFF.set(true);
                    if NO_SLOT.fetch_add(1, Relaxed) < 4 {
                        eprintln!("jit: no state slot free ({MAX_SLOTS} threads hold one): this thread interprets");
                    }
                    return None;
                }
            }
        }
        let j = j.as_mut()?;
        let i = j.lookup(ctx, pc)?;
        // Self-modifying code: the region's bytes are compared at each entry (issue 2134's
        // rule). Changed, the region is dropped, and the head is compiled again after HOT
        // more entries, at most MAX_STALE times; then it is interpreted for good.
        if !j.entry_code_ok(ctx, i) {
            STALE.fetch_add(1, Relaxed);
            j.retire(i);
            let n = j.stale.entry(pc).or_insert(0);
            *n += 1;
            if *n >= MAX_STALE {
                NEVER_STALE.fetch_add(1, Relaxed);
                j.map.insert(pc, Ent::Never);
                j.fast[fast_slot(pc)] = (pc, u32::MAX);
            } else {
                j.map.insert(pc, Ent::Count(0));
                j.fast[fast_slot(pc)] = (0, 0);
            }
            return None;
        }
        let (x, last, frame) = if MODE.load(Relaxed) == 2 {
            let (x, frame) = difftest(j, ctx, i);
            (x, i, frame)
        } else {
            // An entry hook (winapi's differential tests) is to see each call.
            //
            // The calls a chain leaves open aren't in ctx.depth, and `finish` runs them on in an
            // interpreter level of its own (one at a time) that isn't checked against the bound
            // on nested host calls, as `run` checks a call's. So no chain starts unless the most
            // calls it could leave open would have fitted, had each been a host call; one level
            // would do, but then a call could be made that the interpreter would have refused.
            let room = ctx.depth.saturating_add(ir::RETS + chain::PUSH_MAX as u32);
            let chain = j.chain
                && room < runtime::max_depth()
                && !runtime::interrupt::atomic_locked()
                && !entry_hooked();
            j.exec_chain(ctx, i, if chain { CHAIN_MAX } else { 0 })
        };
        if frame == 0 && STATS.load(Relaxed) != 0 {
            let (k, t) = match x.flow {
                Flow::Next => (0, x.next),
                Flow::Jump(t) | Flow::Fault(t) => (1, t),
                Flow::Call(t) | Flow::Call16(t) => (2, t),
                Flow::Ret(t) => (3, t),
            };
            if let Some(c) = EXITS_BY.get(k) {
                c.fetch_add(1, Relaxed);
            }
            if matches!(j.map.get(&t), Some(Ent::Done(_)))
                && let Some(c) = LINKABLE_BY.get(k)
            {
                c.fetch_add(1, Relaxed);
            }
        }
        let frames = if frame == 0 {
            None
        } else {
            FRAME_EXITS.fetch_add(1, Relaxed);
            let v = j
                .regions
                .get(last)
                .and_then(Option::as_ref)
                .and_then(|r| r.frames.get(frame as usize).cloned());
            for k in std::mem::take(&mut j.doomed) {
                j.retire(k);
            }
            v
        };
        let open = (j.open.n != 0).then_some(j.open);
        Some((x, frames, open))
    })?;
    // The calls run inline around the exit, then the chain's.
    let x = match frames {
        Some(f) if !f.is_empty() => finish(ctx, x, &f),
        _ => x,
    };
    Some(match open {
        Some(o) => finish(ctx, x, o.rets()),
        None => x,
    })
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
        Flow::Fault(t) => (6, *t),
        Flow::Call(t) => (3, *t),
        Flow::Call16(t) => (5, *t),
        Flow::Ret(t) => (4, *t),
    }
}

fn difftest(j: &mut Jit, ctx: &mut Context, i: usize) -> (BlockExit, u32) {
    let Some((pc, replay)) = j.regions[i].as_ref().map(|r| (r.pc, r.replayable)) else {
        return j.exec(ctx, i);
    };
    if !replay {
        DIFF_SKIP.fetch_add(1, Relaxed);
        return j.exec(ctx, i);
    }
    let (x, bad) = diff_run(j, ctx, i);
    if !bad.is_empty() {
        let n = DIFF_BAD.fetch_add(1, Relaxed);
        let new_pc = {
            let mut pcs = DIFF_PCS.lock().unwrap_or_else(|e| e.into_inner());
            let new = pcs.len() < MAX_DIFF_PCS && !pcs.contains(&pc);
            if new {
                pcs.push(pc);
            }
            new
        };
        if n < 20 || new_pc {
            eprintln!(
                "jit difftest MISMATCH region {:#x} ({} instrs): {}",
                pc,
                x.0.instrs,
                bad.join("; ")
            );
        }
    }
    let runs = DIFF_RUNS.load(Relaxed);
    if runs % DIFF_EVERY == 0 {
        eprintln!(
            "jit difftest: {runs} compared, {} mismatched in {} regions, {} skipped, at frame {}",
            DIFF_BAD.load(Relaxed),
            diff_regions(),
            DIFF_SKIP.load(Relaxed),
            runtime::interrupt::frames_presented()
        );
    }
    x
}

/// The regions with a mismatch so far (at most MAX_DIFF_PCS).
fn diff_regions() -> usize {
    DIFF_PCS.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// Region `i` in the JIT, undone, then the interpreter for as many instructions: the JIT's exit
/// (the interpreter's state is what carries on) and what differed.
fn diff_run(j: &mut Jit, ctx: &mut Context, i: usize) -> ((BlockExit, u32), Vec<String>) {
    // No other thread may run between the two (a `pause`, or back edges passing SPIN_EVERY,
    // would hand it the turn): its writes would read as the JIT's or the interpreter's. The one
    // spin wait held back runs after the comparison.
    let _spins = runtime::interrupt::defer_spins();
    let (cpu0, xmm0) = (ctx.cpu.clone(), ctx.cpu64.xmm);
    // The region's head (the exec may retire it: Jit::cw_exit).
    let head = j
        .regions
        .get(i)
        .and_then(Option::as_ref)
        .map_or(0, |r| r.pc);
    // 1. The JIT, its stores (and its fallbacks' writes) logged.
    j.store.data_mut().log = Some(Vec::new());
    let (x, frame) = j.exec(ctx, i);
    let jlog = j.store.data_mut().log.take().unwrap_or_default();
    let (jregs, jflags, jxmm) = (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu64.xmm);
    let jmm = mm_regs(&ctx.cpu.mmx);
    let fpu_key = |c: &Context| {
        let mut f = c.cpu.fpu;
        f.to_plain();
        let live: Vec<u64> = f.st[f.st_top.min(8)..]
            .iter()
            .map(|v| v.to_bits())
            .collect();
        (f.st_top, live, f.control, f.cc)
    };
    let jfpu = fpu_key(ctx);
    let jvals: Vec<Window> = jlog.iter().map(|(a, _)| read_window(ctx, *a)).collect();
    // 2. Undo it.
    for (a, old) in jlog.iter().rev() {
        ctx.memory.write::<Window>(*a, *old);
    }
    ctx.cpu = cpu0;
    ctx.cpu64.xmm = xmm0;
    // 3. The interpreter, for as many instructions.
    let mut info = InstructionInfoFactory::new();
    let mut ilog: Vec<(u32, Window)> = Vec::new();
    let mut pc = head;
    // Left at the entry (Jit::cw_exit), the region ran nothing: the interpreter starts there.
    let mut last: Option<(u32, Flow)> = (x.instrs == 0).then_some((head, Flow::Next));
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
            Flow::Jump(t) | Flow::Fault(t) => {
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
            Flow::Call16(t) => {
                if step + 1 < x.instrs {
                    let sp = ctx.cpu.regs.esp.wrapping_sub(2);
                    ilog.push((sp, read_window(ctx, sp)));
                    ctx.push16_flat(next as u16);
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
    // Compiled code computes AF only when an AF reader (aaa/aas/daa/das/lahf/pushf) is
    // reachable (D2); mask AF out here when comparing against the interpreter.
    let fmask = !runtime::Flags::AF.bits();
    if ctx.cpu.flags.bits() & fmask != jflags.bits() & fmask {
        bad.push(format!(
            "flags jit {:#x} interp {:#x}",
            jflags.bits(),
            ctx.cpu.flags.bits()
        ));
    }
    for (r, (a, b)) in jxmm.iter().zip(&ctx.cpu64.xmm).enumerate().take(8) {
        if a != b {
            bad.push(format!("xmm{r} jit {a:#034x} interp {b:#034x}"));
        }
    }
    for (r, (a, b)) in jmm.iter().zip(&mm_regs(&ctx.cpu.mmx)).enumerate() {
        if a != b {
            bad.push(format!("mm{r} jit {a:#018x} interp {b:#018x}"));
        }
    }
    if fpu_key(ctx) != jfpu {
        bad.push(format!("x87 jit {jfpu:x?} interp {:x?}", fpu_key(ctx)));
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
        // Each as address: before, the JIT's, the interpreter's (the first 8).
        let shown: Vec<String> = diffs
            .iter()
            .take(8)
            .map(|a| {
                let j = jit.get(a).map_or("-".to_string(), |b| format!("{b:02x}"));
                let m = m0.get(a).copied().unwrap_or(0);
                format!(
                    "{a:#x}: {m:02x} jit {j} interp {:02x}",
                    ctx.memory.read::<u8>(*a)
                )
            })
            .collect();
        bad.push(format!(
            "{} bytes differ from {:#x} ({})",
            diffs.len(),
            diffs[0],
            shown.join(", ")
        ));
    }
    ((x, frame), bad)
}

// ---- Report.

/// The region entries so far, from the host and from chains, and the guest instructions run in
/// regions: the live ones' and the retired ones'.
fn executions() -> (u64, u64) {
    let recs = RECS.lock().unwrap_or_else(|e| e.into_inner());
    let ret = *RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    let (mut execs, mut instrs) = (ret.3, ret.4);
    for r in recs.iter() {
        execs += r.counts.execs.load(Relaxed);
        instrs += r.counts.instrs.load(Relaxed);
    }
    (execs + CHAINED.load(Relaxed), instrs)
}

extern "C" fn report() {
    let (execs, instrs) = executions();
    let recs = RECS.lock().unwrap_or_else(|e| e.into_inner());
    let ret = *RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    let n = COMPILES.load(Relaxed).max(1);
    let (lo, mo, ins) = (
        NS_LOWER.load(Relaxed),
        NS_MODULE.load(Relaxed),
        NS_INST.load(Relaxed),
    );
    let st = recs.iter().fold(ret.2, |a, r| front::Stats {
        instrs: a.instrs + r.stats.instrs,
        lowered: a.lowered + r.stats.lowered,
        fallbacks: a.fallbacks + r.stats.fallbacks,
        ops: a.ops + r.stats.ops,
        xmm: a.xmm | r.stats.xmm,
    });
    let blocks: u64 = ret.1 + recs.iter().map(|r| r.blocks as u64).sum::<u64>();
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
        "jit: {execs} region executions, {instrs} guest instructions in JIT code ({:.2}/exec), {} fallback calls, {} polls, {} exits from inline frames, {} stale re-entries; difftest {} compared, {} mismatched in {} regions, {} skipped",
        instrs as f64 / execs.max(1) as f64,
        FALLBACK_CALLS.load(Relaxed),
        POLLS.load(Relaxed),
        FRAME_EXITS.load(Relaxed),
        STALE.load(Relaxed),
        DIFF_RUNS.load(Relaxed),
        DIFF_BAD.load(Relaxed),
        diff_regions(),
        DIFF_SKIP.load(Relaxed)
    );
    if let Some(w) = diffwin::summary() {
        eprintln!("{w}");
    }
    eprintln!(
        "jit: {} exits for the x87 control word's mode ({} heads then compiled for any), {} for a fldcw's notice",
        MODE_EXITS.load(Relaxed),
        MODE_GENERIC.load(Relaxed),
        NOTE_EXITS.load(Relaxed),
    );
    eprintln!(
        "jit: {} exits on a write into the region's own code, {} regions retired (stale or thread gone), {} heads interpreted after {MAX_STALE} stale, {} store flushes, {} heads failed to compile, {} hook asks declined for a pending interrupt, {} threads without a state slot, {} ended inside a region",
        SMC_EXITS.load(Relaxed),
        ret.0,
        NEVER_STALE.load(Relaxed),
        FLUSHES.load(Relaxed),
        COMPILE_FAILS.load(Relaxed),
        INTERRUPT_DECLINES.load(Relaxed),
        NO_SLOT.load(Relaxed),
        GONE_IN_REGION.load(Relaxed),
    );
    eprintln!(
        "jit: ext: {} builtins run from regions ({} with the region's code changed after; {} code checks skipped for builtins that write no guest memory, {} of those wrongly listed; {} lookups), {} hook asks while busy (interpreted)",
        EXT_RUNS.load(Relaxed),
        EXT_STALE.load(Relaxed),
        EXT_SKIPS.load(Relaxed),
        EXT_NOWRITE_BAD.load(Relaxed),
        EXT_LOOKUPS.load(Relaxed),
        BUSY.load(Relaxed)
    );
    let bumps = runtime::code_epoch::counts();
    let by_site: Vec<String> = runtime::code_epoch::SITES
        .iter()
        .zip(bumps)
        .map(|(s, n)| format!("{s} {n}"))
        .collect();
    let counted = STATS.load(Relaxed) != 0 || EPOCH_MODE.load(Relaxed) == 2;
    let changes = ENTRY_CHANGES.load(Relaxed);
    eprintln!(
        "jit: code epoch: {} entry code checks skipped{}, {} made, {} changes it missed of {} code changes seen at entry{}; moved by {}",
        EPOCH_SKIPS.load(Relaxed),
        if counted {
            ""
        } else {
            " (counted only under THESEUS_JIT_STATS=1)"
        },
        EPOCH_CHECKS.load(Relaxed),
        EPOCH_MISSES.load(Relaxed),
        changes,
        if changes == 0 {
            " (none: 0 missed proves nothing)"
        } else {
            ""
        },
        by_site.join(", ")
    );
    eprintln!(
        "jit: code-page map checks compiled: {} for one store each, {} for groups of {} stores (wasm.rs store_groups)",
        wasm::STORE_CHECKS.load(Relaxed),
        wasm::GROUP_CHECKS.load(Relaxed),
        wasm::GROUPED_STORES.load(Relaxed)
    );
    eprintln!(
        "jit: chaining ({}): {} region entries from another region without the host, {} checks or register loads for them, {} regions without a link",
        match CHAIN.load(Relaxed) {
            0 => "off",
            1 => "on",
            _ => "compiled, not taken",
        },
        CHAINED.load(Relaxed),
        PREPARES.load(Relaxed),
        UNLINKED.load(Relaxed)
    );
    let mut by: Vec<(u64, iced_x86::Mnemonic)> = iced_x86::Mnemonic::values()
        .filter_map(|m| Some((FALLBACK_BY.get(m as usize)?.load(Relaxed), m)))
        .filter(|&(n, _)| n > 0)
        .collect();
    by.sort_unstable_by(|a, b| b.cmp(a));
    let top: Vec<String> = by
        .iter()
        .take(40)
        .map(|(n, m)| format!("{m:?} {n}"))
        .collect();
    eprintln!("jit: fallbacks by mnemonic: {}", top.join(", "));
    if STATS.load(Relaxed) != 0 {
        let v: Vec<String> = ["next", "jump", "call", "ret"]
            .iter()
            .zip(EXITS_BY.iter().zip(LINKABLE_BY.iter()))
            .map(|(n, (e, l))| format!("{n} {} ({} to a region)", e.load(Relaxed), l.load(Relaxed)))
            .collect();
        eprintln!(
            "jit: exits at the region's own level: {}; {} from inline frames",
            v.join(", "),
            FRAME_EXITS.load(Relaxed)
        );
    }
    let sent = Q_SENT.load(Relaxed);
    eprintln!(
        "jit: compile queue ({}): {sent} batches queued, {} published, {} flushes deferred (queue full); {:.2} ms from request to publish per batch; {} entries interpreted while in flight",
        if SYNC.load(Relaxed) != 0 {
            "off, THESEUS_JIT_SYNC=1".to_string()
        } else {
            format!(
                "{} threads, {} deep",
                THREADS.load(Relaxed).max(1),
                QUEUE.load(Relaxed).max(1)
            )
        },
        Q_DONE.load(Relaxed),
        Q_FULL.load(Relaxed),
        NS_WAIT.load(Relaxed) as f64 / Q_DONE.load(Relaxed).max(1) as f64 / 1e6,
        Q_ENTRIES.load(Relaxed),
    );
    eprintln!(
        "jit: {} heads covered by a region in flight, entered {} times meanwhile (not counted toward HOT)",
        COVERED.load(Relaxed),
        COVERED_ENTRIES.load(Relaxed)
    );
    eprintln!(
        "jit: heads not compiled, held by a region of the batch being formed: {} of its own, {} still waiting",
        DROPPED_SIBLINGS.load(Relaxed),
        DROPPED_WAITING.load(Relaxed)
    );
    if let Some(path) = envvar::var_os("THESEUS_JIT_DUMP") {
        let retired = RETIRED_RECS.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = std::fs::write(&path, dump(&recs, &retired)) {
            eprintln!("jit: THESEUS_JIT_DUMP {path:?}: {e}");
        }
    }
}

/// THESEUS_JIT_DUMP's lines: a region each, by guest instructions run.
fn dump(live: &[Rec], retired: &[Rec]) -> String {
    let mut v: Vec<(&Rec, &str)> = live.iter().map(|r| (r, "")).collect();
    v.extend(retired.iter().map(|r| (r, " retired")));
    v.sort_by_key(|(r, _)| std::cmp::Reverse(r.counts.instrs.load(Relaxed)));
    v.iter()
        .map(|(r, note)| {
            format!(
                "{:#x} execs={} instrs={} blocks={} n={} lowered={} fallbacks={} ops={} id={}{note}\n",
                r.pc,
                r.counts.execs.load(Relaxed),
                r.counts.instrs.load(Relaxed),
                r.blocks,
                r.instrs_static,
                r.stats.lowered,
                r.stats.fallbacks,
                r.stats.ops,
                r.id,
            )
        })
        .collect()
}
