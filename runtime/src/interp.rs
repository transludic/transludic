//! Interpreter fallback (feature `interp`; deusex-web plans/interpreter-fallback.md).
//!
//! Code the translation doesn't cover (an indirect target tc never discovered, a callback
//! reached only through a pointer in data, code generated at run time) runs here instead of
//! panicking in dispatch. `Context::dispatch_slow` hands such an address to `run` (and caches it
//! there like a translated function), and `Context::indirect` to `enter_func`, whose dispatch
//! does the same.
//!
//! `run` has a translated function's contract (`FuncFn`): it runs the guest from `pc` until a
//! `ret` and returns the address that `ret` popped. All of its state is in `ctx` (registers,
//! flags, x87, MMX, XMM) and guest memory (the stack), none in host locals, so it can stop at any
//! instruction and be resumed by dispatching that address again; that is what makes the
//! boundary simple:
//! - a `call` pushes the return address and dispatches the target (translated, builtin, or
//!   interpreted again); a result other than a return to the pushed address (an exception
//!   unwinding, a builtin's redirect, a call refused at the depth bound; `came_back`) is handed
//!   upward unchanged, as translated code does, and the trampoline resumes it;
//! - a jump or fall-through onto a block the translation knows is a tail call: `dispatch`
//!   enters the translated function containing that block, mid-function if need be (wherever
//!   tc kept an entry: `dropped` has the others), and its eventual `ret` is ours. Only where the
//!   flags are dead
//!   (`exit_ok`): a translated mid-function entry may start from zeroed flags;
//! - the depth bound and interrupt requests are honoured like a translated function's.
//!
//! Which addresses: the executable sections of the program's modules and executable
//! allocations (`add_code_range`, from winapi), or anywhere with `set_heap_code`. Anything else
//! (a null or junk pointer) still fails as `unknown-addr`.
//!
//! The semantics (interp_isa.rs) are the runtime's own ops, so results and flags match
//! translated code exactly. Each address entered is reported once (`set_report`: telemetry,
//! THESEUS_MISSING_ADDRS for tc's --entry-points-file).

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, OpKind, RflagsBits};

use crate::{Context, FuncFn};

#[path = "interp_isa.rs"]
mod isa;
#[cfg(feature = "x64")]
#[path = "interp_isa64.rs"]
mod isa64;
#[cfg(feature = "x64")]
#[path = "interp64.rs"]
mod loop64;
mod origin;
mod real;
mod steppable;
pub use isa::Flow;
#[cfg(feature = "x64")]
pub use loop64::{install_interp64, run64};
pub use origin::{keep_code_range, keep_image};
pub use real::{RealHost, run_real, run_real_miss};
use steppable::absent;
pub use steppable::can_step;
#[cfg(test)]
pub use steppable::{FLAGS_WORD, StepWords, step_words};
// tc IR's step helper: only in builds tc IR runs in (lib.rs: `tcir` isn't built under null_page_check).
#[cfg(not(feature = "null_page_check"))]
mod step;
#[cfg(not(feature = "null_page_check"))]
pub(crate) use step::step_at;

// ---- Configuration (winapi sets it from the environment, which on the web the page provides).

static ENABLED: AtomicBool = AtomicBool::new(true);
static LOG: AtomicBool = AtomicBool::new(false);
static HEAP_CODE: AtomicBool = AtomicBool::new(false);

/// THESEUS_INTERP=0 turns the fallback off (dispatch panics on unknown code as before).
pub fn interp_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// THESEUS_INTERP_LOG=1: print each entry into and exit from the interpreter.
pub fn set_log(on: bool) {
    LOG.store(on, Ordering::Relaxed);
}

fn log_on() -> bool {
    LOG.load(Ordering::Relaxed)
}

/// Let the interpreter run code anywhere in the guest, not only in the modules' executable
/// sections and executable allocations: for programs that generate code at run time into
/// ordinary heap memory (StarCraft's storm.dll compiles its blitters, SCode). winapi sets it
/// from THESEUS_INTERP_HEAP=1.
pub fn set_heap_code(on: bool) {
    HEAP_CODE.store(on, Ordering::Relaxed);
}

/// THESEUS_INTERP_STATS=1 (native): every 5 s of the thread's CPU time, how much the interpreter
/// ran in it (instructions, entries, CPU time in outermost interpreted calls, which includes
/// translated code they call; the share is of the thread's CPU time, so it doesn't depend on
/// the machine's load) and the distinct entry addresses so far, on stderr.
#[cfg(not(target_arch = "wasm32"))]
mod stats {
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::time::Duration;

    /// This thread's CPU time (Linux CLOCK_THREAD_CPUTIME_ID): shares that don't depend on how
    /// loaded the machine is. Elsewhere, wall time.
    #[derive(Clone, Copy)]
    pub struct Instant(Duration);
    impl Instant {
        #[cfg(target_os = "linux")]
        pub fn now() -> Self {
            #[repr(C)]
            struct Timespec {
                sec: i64,
                nsec: i64,
            }
            unsafe extern "C" {
                fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
            }
            let mut ts = Timespec { sec: 0, nsec: 0 };
            unsafe { clock_gettime(3, &mut ts) }; // CLOCK_THREAD_CPUTIME_ID
            Instant(Duration::new(ts.sec as u64, ts.nsec as u32))
        }
        #[cfg(not(target_os = "linux"))]
        pub fn now() -> Self {
            static T0: OnceLock<std::time::Instant> = OnceLock::new();
            Instant(T0.get_or_init(std::time::Instant::now).elapsed())
        }
    }
    impl std::ops::Sub for Instant {
        type Output = Duration;
        fn sub(self, o: Self) -> Duration {
            self.0.saturating_sub(o.0)
        }
    }

    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| envvar::var_os("THESEUS_INTERP_STATS").is_some())
    }

    thread_local! {
        static INSTRS: Cell<u64> = const { Cell::new(0) };
        static CALLS: Cell<u64> = const { Cell::new(0) };
        static BUSY: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static OUTER: Cell<Option<Instant>> = const { Cell::new(None) };
        static WINDOW: Cell<Option<Instant>> = const { Cell::new(None) };
        /// Per outermost entry address: calls, instructions, time (this window).
        static BY_ENTRY: std::cell::RefCell<std::collections::HashMap<(u32, u32, u32), (u64, u64, Duration)>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
        static ENTRY: Cell<((u32, u32, u32), u64)> = const { Cell::new(((0, 0, 0), 0)) };
    }

    pub fn instr() {
        INSTRS.set(INSTRS.get() + 1);
    }

    pub fn instrs(n: u32) {
        INSTRS.set(INSTRS.get() + n as u64);
    }

    /// Entering the interpreter: the start of an outermost call, if it is one.
    /// `at`: the entry, [esp] (a call's return address) and [ebp+4] (the frame's caller's).
    pub fn enter(at: (u32, u32, u32)) -> bool {
        if OUTER.get().is_some() {
            return false;
        }
        ENTRY.set((at, INSTRS.get()));
        CALLS.set(CALLS.get() + 1);
        OUTER.set(Some(Instant::now()));
        true
    }

    pub fn leave(outer: bool, entries: usize) {
        if !outer {
            return;
        }
        let now = Instant::now();
        let took = now - OUTER.take().unwrap();
        BUSY.set(BUSY.get() + took);
        let (pc, before) = ENTRY.get();
        BY_ENTRY.with(|m| {
            let e = m.borrow_mut().entry(pc).or_default().clone();
            m.borrow_mut()
                .insert(pc, (e.0 + 1, e.1 + INSTRS.get() - before, e.2 + took));
        });
        let start = *WINDOW.get().get_or_insert(now);
        WINDOW.set(Some(start));
        let window = now - start;
        if window >= Duration::from_secs(5) {
            eprintln!(
                "interp stats: {:.1} s CPU: {} calls, {} instructions, {:.1} ms busy ({:.2}%), {} distinct entries",
                window.as_secs_f64(),
                CALLS.get(),
                INSTRS.get(),
                BUSY.get().as_secs_f64() * 1e3,
                BUSY.get().as_secs_f64() * 100.0 / window.as_secs_f64(),
                entries
            );
            BY_ENTRY.with(|m| {
                let mut v: Vec<_> = m.borrow_mut().drain().collect();
                v.sort_by(|a, b| b.1.2.cmp(&a.1.2));
                let top: Vec<String> = v
                    .iter()
                    .take(8)
                    .map(|((pc, ret, up), (c, i, t))| {
                        format!(
                            "{pc:#x} [esp] {ret:#x} [ebp+4] {up:#x}: {c} calls {i} instrs {:.1} ms",
                            t.as_secs_f64() * 1e3
                        )
                    })
                    .collect();
                eprintln!("interp stats: top entries: {}", top.join(", "));
            });
            INSTRS.set(0);
            CALLS.set(0);
            BUSY.set(Duration::ZERO);
            WINDOW.set(Some(now));
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod stats {
    pub fn on() -> bool {
        false
    }
    pub fn instr() {}
    pub fn instrs(_n: u32) {}
    pub fn enter(_at: (u32, u32, u32)) -> bool {
        false
    }
    pub fn leave(_outer: bool, _entries: usize) {}
}

// ---- Where code may be interpreted.

/// The 4 KiB pages registered as code (`add_code_range`), a bit each over the 32-bit space.
static CODE_PAGES: [AtomicU64; 1 << 14] = [const { AtomicU64::new(0) }; 1 << 14];
/// Pages whose code was freed, shrunk away or moved (`remove_code_range`) and not registered again:
/// the old bytes are still there, and `try_accept_unregistered` doesn't run them.
static REMOVED_PAGES: [AtomicU64; 1 << 14] = [const { AtomicU64::new(0) }; 1 << 14];
/// Whether any range was registered (without, the spike's rule: pages next to translated code).
static ANY_RANGE: AtomicBool = AtomicBool::new(false);
/// Incremented whenever pages are removed from `CODE_PAGES`, so cached `Ins::stay` targets cannot
/// skip re-checking `stays` after a range is freed or shrunk.
static RANGE_GEN: AtomicU64 = AtomicU64::new(0);
/// The modules' executable sections, for reports (the rest of CODE_PAGES is executable
/// allocations: code made at run time, which tc can't take).
static IMAGE_RANGES: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

/// [lo, hi) holds code the interpreter may run: a module's executable section (`image`) or an
/// executable allocation (VirtualAlloc/VirtualProtect with PAGE_EXECUTE*, DPMI 0501h).
pub fn add_code_range(lo: u32, hi: u32, image: bool) {
    if hi <= lo {
        return;
    }
    for page in (lo >> 12)..=((hi - 1) >> 12) {
        CODE_PAGES[(page / 64) as usize].fetch_or(1 << (page % 64), Ordering::Relaxed);
        REMOVED_PAGES[(page / 64) as usize].fetch_and(!(1 << (page % 64)), Ordering::Relaxed);
    }
    ANY_RANGE.store(true, Ordering::Relaxed);
    if let Some(engine) = ENGINE64.get() {
        (engine.code)(lo, hi);
    }
    if image {
        IMAGE_RANGES.lock().unwrap().push((lo, hi));
    }
}

/// Remove a non-image executable allocation [lo, hi) (e.g. DPMI 0502h free / 0503h shrink or move)
/// from `CODE_PAGES`, leaving any page overlapping a registered image range intact.
pub fn remove_code_range(lo: u32, hi: u32) {
    if hi <= lo {
        return;
    }
    let images = IMAGE_RANGES.lock().unwrap();
    for page in (lo >> 12)..=((hi - 1) >> 12) {
        let p_lo = u64::from(page) << 12;
        let p_hi = p_lo + 0x1000;
        if images
            .iter()
            .any(|&(ilo, ihi)| u64::from(ilo) < p_hi && u64::from(ihi) > p_lo)
        {
            continue;
        }
        CODE_PAGES[(page / 64) as usize].fetch_and(!(1 << (page % 64)), Ordering::Relaxed);
        REMOVED_PAGES[(page / 64) as usize].fetch_or(1 << (page % 64), Ordering::Relaxed);
    }
    drop(images);
    RANGE_GEN.fetch_add(1, Ordering::Relaxed);
    clear_blocks();
}

/// Whether `pc` is code made at run time (outside every module's executable sections), which tc
/// can't translate. False while no module has registered its sections.
pub(crate) fn run_time_code(pc: u32) -> bool {
    let images = IMAGE_RANGES.lock().unwrap();
    !images.is_empty() && !images.iter().any(|&(lo, hi)| (lo..hi).contains(&pc))
}

fn in_code_page(pc: u32) -> bool {
    let page = pc >> 12;
    CODE_PAGES[(page / 64) as usize].load(Ordering::Relaxed) & (1 << (page % 64)) != 0
}

fn plausible(ctx: &Context, pc: u32) -> bool {
    if HEAP_CODE.load(Ordering::Relaxed) {
        return pc >= 0x1000 && (crate::fold(pc) as usize) + 16 <= ctx.memory.bytes.len();
    }
    if ANY_RANGE.load(Ordering::Relaxed) {
        return in_code_page(pc);
    }
    let page = pc >> 12;
    [page.wrapping_sub(1), page, page.wrapping_add(1)]
        .iter()
        .any(|&p| ctx.funcs.on_page(p << 12))
}

/// What runs 64-bit code that isn't translated (pe-interp installs one: the processor itself,
/// src/direct.rs, or interp64.rs). Without one, `accepts` refuses 64-bit code.
pub struct Engine64 {
    /// `run`'s contract: run from an address, with the registers in `ctx.cpu64`, and return the
    /// address the program goes on at. The program's null pages must fault, not read as zeros:
    /// PEB.Ldr points into them (winapi's peb64.rs).
    pub run: FuncFn,
    /// [lo, hi) became code (`add_code_range`).
    pub code: fn(u32, u32),
}

static ENGINE64: OnceLock<Engine64> = OnceLock::new();

/// Install the engine for 64-bit code, before the program's modules are registered. False if
/// there is one already.
pub fn set_engine64(engine: Engine64) -> bool {
    ENGINE64.set(engine).is_ok()
}

/// Whether the interpreter takes `pc`: on, 32-bit code (64-bit code goes to `Engine64`), and
/// plausibly code. Never in a program running in real mode: `run` decodes 32-bit code at a linear
/// address, and the 16-bit code there would run as other instructions (deusex-web issue 3073). Real-mode code under a flat DOS
/// program has its own interpreter (interp/real.rs `run_real`), which doesn't ask here.
pub fn accepts(ctx: &Context, pc: u32) -> bool {
    if ctx.cpu.long_mode() {
        return ENGINE64.get().is_some() && plausible(ctx, pc);
    }
    interp_enabled() && !ctx.cpu.real_mode && plausible(ctx, pc)
}

/// The interpreter as a dispatch target for `pc` (dispatch caches it like a translated function),
/// or None if it won't take it.
pub fn entry(ctx: &Context, pc: u32) -> Option<FuncFn> {
    if ctx.cpu.long_mode() {
        let engine = ENGINE64.get()?;
        return accepts(ctx, pc).then_some(engine.run);
    }
    let f: FuncFn = if crate::ircount::on() {
        run_counted
    } else {
        run
    };
    accepts(ctx, pc).then_some(f)
}

/// Cold-path fallback before panicking with "jmp to unknown addr" (T4 / P13): when `pc` points
/// into readable guest memory (e.g. a modified heap stub too short for `code_copy` to match a
/// translated function) and the bytes decode cleanly as 32-bit x86 code (not zeroed memory or
/// trap padding), register its 4 KiB page and interpret it.
#[cold]
#[inline(never)]
pub fn try_accept_unregistered(ctx: &Context, pc: u32) -> Option<FuncFn> {
    if !interp_enabled() || ctx.cpu.long_mode() || ctx.cpu.real_mode || pc < 0x1000 {
        return None;
    }
    let page = pc >> 12;
    if REMOVED_PAGES[(page / 64) as usize].load(Ordering::Relaxed) & (1 << (page % 64)) != 0 {
        return None;
    }
    let start = crate::fold(pc) as usize;
    let avail = ctx.memory.bytes.len().checked_sub(start)?;
    if avail == 0 {
        return None;
    }
    let slice = &ctx.memory.bytes[start..start + avail.min(64)];
    if slice.len() >= 2 && slice[0] == 0 && slice[1] == 0 {
        return None;
    }
    let mut dec = iced_x86::Decoder::with_ip(32, slice, pc as u64, iced_x86::DecoderOptions::NONE);
    let mut count = 0u32;
    let mut zero_run = 0u32;
    let mut saw_flow = false;
    while dec.can_decode() && count < 8 {
        let ins = dec.decode();
        if ins.is_invalid()
            || matches!(
                ins.mnemonic(),
                iced_x86::Mnemonic::Int3
                    | iced_x86::Mnemonic::Ud2
                    | iced_x86::Mnemonic::Hlt
                    | iced_x86::Mnemonic::Into
            )
        {
            return None;
        }
        let off = ins.ip32().wrapping_sub(pc) as usize;
        if off + 1 < slice.len() && slice[off] == 0 && slice[off + 1] == 0 {
            zero_run += 1;
            if zero_run >= 2 {
                return None;
            }
        } else {
            zero_run = 0;
        }
        count += 1;
        if ins.flow_control() != iced_x86::FlowControl::Next {
            saw_flow = true;
            break;
        }
    }
    if count == 0 || (!saw_flow && count < 2) {
        return None;
    }
    let page = pc & !0xfff;
    add_code_range(page, page.saturating_add(0x1000), false);
    entry(ctx, pc)
}

/// `run` for an address the translation doesn't have, while THESEUS_IRCOUNT is set: its entries
/// and the instructions interpreted from it are counted (smc_miss.rs).
fn run_counted(ctx: &mut Context, pc: u32) -> u32 {
    // Refused as `run` refuses it: not an entry.
    if ctx.depth >= crate::interrupt::max_depth() {
        return pc;
    }
    let _outer = crate::smc_miss::enter(pc, crate::smc_miss::Why::Untranslated);
    run(ctx, pc)
}

// ---- Blocks tc kept no entry for (tc codegen/kept.rs).

/// The code map's row for a translated block that isn't an entry of its function: tc proved
/// that ordinary control flow never dispatches its address. One that arrives anyway (a frame
/// unwound to it, an address the proof missed) runs here, from the x86 bytes, until it reaches
/// an entry the translation kept or returns. `accepts` isn't asked: the block is code, tc
/// translated it, and there is nothing else to run it.
///
/// Generated code names this function, so a runtime without the interpreter doesn't compile
/// with a translation that needs it. There is one of it, and `is_dropped` knows it by address.
#[cold]
#[inline(never)]
pub fn dropped(ctx: &mut Context, pc: u32) -> u32 {
    // Not only a call of `run`: a function with a body of its own keeps an address of its own.
    DROPPED_ENTRIES.fetch_add(1, Ordering::Relaxed);
    thread_local! {
        static LAST_DROPPED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        static SEEN_LOCAL: std::cell::RefCell<std::collections::HashSet<u32>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    if LAST_DROPPED.get() != pc {
        LAST_DROPPED.set(pc);
        if SEEN_LOCAL.with(|s| s.borrow_mut().insert(pc)) {
            static SEEN_DROPPED: std::sync::Mutex<Option<std::collections::HashSet<u32>>> =
                std::sync::Mutex::new(None);
            let first = SEEN_DROPPED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(std::collections::HashSet::new)
                .insert(pc);
            if first {
                log::warn!("dropped entry: unforeseen pc {pc:#x} entered in interpreter");
            }
        }
    }
    let _outer = crate::smc_miss::enter(pc, crate::smc_miss::Why::Dropped);
    run(ctx, pc)
}

/// Entry for a function tc IR refused to lower (F1 / R4): runs from `pc` in the interpreter
/// without asking `accepts()` (the bytes are discovered guest code) and stays in the interpreter
/// across intra-function branches (`is_dropped_row` recognizes `refused`) while still calling
/// compiled callees through `ctx.dispatch`.
#[cold]
#[inline(never)]
pub fn refused(ctx: &mut Context, pc: u32) -> u32 {
    let _outer = crate::smc_miss::enter(pc, crate::smc_miss::Why::Refused);
    run(ctx, pc)
}

/// How often a block without an entry was dispatched (`dropped`), in this process.
static DROPPED_ENTRIES: AtomicU64 = AtomicU64::new(0);

pub fn dropped_entries() -> u64 {
    DROPPED_ENTRIES.load(Ordering::Relaxed)
}

/// Whether `pc` is a translated block without an entry.
fn is_dropped(ctx: &Context, pc: u32) -> bool {
    ctx.find_func_raw(pc).is_some_and(is_dropped_row)
}

/// Whether a code map row is specifically a dropped intra-function block (`dropped`), excluding
/// whole IR-refused functions (`refused`). Used by `code_copy::runs_of` so refused functions still
/// bound the preceding function's run and keep a run of their own (H186).
pub(crate) fn is_only_dropped_row(f: crate::codemap::FuncEntry) -> bool {
    matches!(
        f,
        crate::codemap::FuncEntry::Rust(g) if g as usize == dropped as FuncFn as usize
    )
}

/// The same of a code map row's function (both dropped entries and IR-refused functions stay in
/// the interpreter across internal branches instead of re-entering themselves via `FUNCS`).
pub(crate) fn is_dropped_row(f: crate::codemap::FuncEntry) -> bool {
    matches!(
        f,
        crate::codemap::FuncEntry::Rust(g)
            if g as usize == dropped as FuncFn as usize
                || g as usize == refused as FuncFn as usize
    )
}

/// Whether the interpreter goes on at a jump's target `t` itself. The rest is dispatch's: a
/// builtin, copied code, junk that should fail as unknown-addr.
fn stays(ctx: &Context, t: u32) -> bool {
    ctx.find_block(t).is_none() && (accepts(ctx, t) || is_dropped(ctx, t))
}

// ---- Functions dropped from the code map (THESEUS_INTERP_FORCE), to run real code here.

struct Force {
    /// Function entries: all blocks of the function translated there are dropped.
    entries: Vec<u32>,
    /// Address ranges: blocks in them are dropped.
    ranges: Vec<(u32, u32)>,
    /// (seed, per mille): that share of the translated functions, picked by a hash.
    auto: Option<(u64, u32)>,
    /// The functions of `entries`, resolved at first use.
    fns: OnceLock<Vec<usize>>,
}

static FORCE: OnceLock<Force> = OnceLock::new();
static FORCE_ON: AtomicBool = AtomicBool::new(false);

/// Drop functions from the code map, so dispatch reaching them interprets them (testing the
/// interpreter on real code: compare with the translation, or a run without). Direct calls
/// between translated functions don't look the map up and still run the translation. `auto`:
/// (seed, per mille) of all translated functions. Set once, before the program runs.
pub fn set_force(entries: Vec<u32>, ranges: Vec<(u32, u32)>, auto: Option<(u64, u32)>) {
    if entries.is_empty() && ranges.is_empty() && auto.is_none() {
        return;
    }
    let _ = FORCE.set(Force {
        entries,
        ranges,
        auto,
        fns: OnceLock::new(),
    });
    FORCE_ON.store(true, Ordering::Relaxed);
}

/// Suspend the dropping (the translated side of a differential test). Clear the context's
/// dispatch caches afterwards.
pub fn set_force_suspended(off: bool) {
    FORCE_ON.store(!off && FORCE.get().is_some(), Ordering::Relaxed);
}

#[inline(always)]
pub(crate) fn force_active() -> bool {
    FORCE_ON.load(Ordering::Relaxed)
}

/// Whether block `addr`, of translated function `f`, is dropped (`set_force`).
#[cold]
pub(crate) fn forced(
    funcs: crate::CodeMap<FuncFn>,
    addr: u32,
    f: crate::codemap::FuncEntry,
) -> bool {
    let Some(force) = FORCE.get() else {
        return false;
    };
    if force
        .ranges
        .iter()
        .any(|&(lo, hi)| (lo..hi).contains(&addr))
    {
        return true;
    }
    let fns = force.fns.get_or_init(|| {
        force
            .entries
            .iter()
            .filter_map(|&e| Some(funcs.find_entry(e)?.id()))
            .collect()
    });
    if fns.contains(&f.id()) {
        return true;
    }
    if let Some((seed, per_mille)) = force.auto {
        // The function's offset in the binary: the same pick in every run of one build.
        let off = f.id().wrapping_sub(run as FuncFn as usize) as u64;
        let mut h = (off ^ seed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
        return (h % 1000) < per_mille as u64;
    }
    false
}

// ---- Reports.

/// Called once per address the interpreter is entered at: the address and its region
/// ("image": a module's code tc missed; "heap": code made at run time; "forced": dropped by
/// THESEUS_INTERP_FORCE; "dropped": a translated block without an entry). winapi reports it (THESEUS_INTERP lines, the page's telemetry).
pub type ReportFn = fn(u32, &'static str);
static REPORT: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_report(f: ReportFn) {
    REPORT.store(f as *mut (), Ordering::Relaxed);
}

/// Called at each entry into the interpreter (before it runs anything): `Some(address to
/// continue at)` if the hook ran the code itself. winapi hookbench.rs's differential test.
pub type EntryHookFn = fn(&mut Context, u32) -> Option<u32>;
static ENTRY_HOOK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_entry_hook(f: EntryHookFn) {
    ENTRY_HOOK.store(f as *mut (), Ordering::Relaxed);
}

/// Whether an entry hook is set.
pub fn entry_hooked() -> bool {
    !ENTRY_HOOK.load(Ordering::Relaxed).is_null()
}

/// Every address entered so far (process-wide), and how many.
static ENTERED: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

const SEEN_FAST_SIZE: usize = 1024;

thread_local! {
    /// Recently entered addresses already in SEEN, direct-mapped (0: empty slot; pc 0 falls
    /// through to SEEN). Zero-initialized so the 4 KiB table stays in `.bss` rather than `.data`.
    static SEEN_FAST: [std::cell::Cell<u32>; SEEN_FAST_SIZE] =
        const { [const { std::cell::Cell::new(0) }; SEEN_FAST_SIZE] };
    /// Addresses entered on this thread (a filter in front of ENTERED's lock).
    static SEEN: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    /// Return addresses of interpreted calls that came back somewhere else (refused at the
    /// depth bound, an unwind): entering one later resumes the interpreted caller, which is not
    /// a new entry point.
    static RESUMES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

fn entered_count() -> usize {
    ENTERED.lock().unwrap().as_ref().map_or(0, |s| s.len())
}

/// The first entry at `pc` on this thread: report it if it's the first in the process.
#[cold]
#[inline(never)]
fn note_entry(ctx: &Context, pc: u32) {
    if RESUMES.with(|r| {
        let mut r = r.borrow_mut();
        let k = r.iter().position(|&a| a == pc);
        k.map(|k| r.swap_remove(k)).is_some()
    }) {
        return;
    }
    if !SEEN.with(|s| s.borrow_mut().insert(pc)) {
        return;
    }
    if !ENTERED
        .lock()
        .unwrap()
        .get_or_insert_with(HashSet::new)
        .insert(pc)
    {
        return;
    }
    let translated = ctx.find_func_raw(pc);
    let mut region = if is_dropped(ctx, pc) {
        "dropped"
    } else if let Some(f) = translated {
        if crate::cold::active() && crate::cold::is_cold(ctx.funcs, f) {
            "cold"
        } else {
            "forced"
        }
    } else if IMAGE_RANGES
        .lock()
        .unwrap()
        .iter()
        .any(|&(lo, hi)| (lo..hi).contains(&pc))
    {
        "image"
    } else if ANY_RANGE.load(Ordering::Relaxed) {
        "heap"
    } else {
        "image"
    };
    // With the image kept (DOS programs), its bytes tell a tc gap from the program's own writes.
    let origin = match translated {
        Some(_) => None,
        None => origin::of(ctx, pc),
    };
    if let Some(o) = origin {
        o.log(pc, &code_bytes(ctx, pc));
        region = match o {
            origin::Origin::Image { .. } => "image",
            origin::Origin::Written | origin::Origin::Outside => "heap",
        };
    }
    if region == "image" {
        crate::log_missing_addr(pc);
    }
    let p = REPORT.load(Ordering::Relaxed);
    if p.is_null() {
        if origin.is_some() {
            return;
        }
        log::warn!("interp: entered untranslated code at {pc:#x} ({region})");
    } else {
        let f: ReportFn = unsafe { std::mem::transmute(p) };
        f(pc, region);
    }
}

// ---- Translation gaps.

/// The 16 bytes at `pc`, as hex, for a report.
fn code_bytes(ctx: &Context, pc: u32) -> String {
    let at = crate::memory::fold(pc) as usize;
    let end = ctx.memory.bytes.len().min(at.saturating_add(16));
    let bytes = ctx.memory.bytes.get(at..end).unwrap_or_default();
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    hex.join(" ")
}

/// Where tc met an instruction it couldn't translate (an operand form or instruction the code
/// generators don't handle, typically in data decoded as code), its translation calls this
/// with the instruction's address and tc's description instead of panicking: the interpreter
/// runs from `pc` with a translated function's contract (`run`), so the caller returns what
/// this returns. Reported once per address: a warning, and the `interp` report with region
/// "gap" (telemetry, the bots). Where the interpreter can't take `pc` (THESEUS_INTERP=0,
/// 64-bit or DOS code), it is a failure: `note_failure("translation-gap")` and a panic naming
/// the instruction, which crash.rs reports.
#[cold]
#[inline(never)]
pub fn translation_gap(ctx: &mut Context, pc: u32, what: &'static str) -> u32 {
    let first = ENTERED
        .lock()
        .unwrap()
        .get_or_insert_with(HashSet::new)
        .insert(pc);
    // run's own entry report would call it "image": this one is the gap's.
    SEEN.with(|s| s.borrow_mut().insert(pc));
    if first {
        log::warn!(
            "translation gap at {pc:#x} ({what}; bytes {}): interpreting",
            code_bytes(ctx, pc)
        );
        let p = REPORT.load(Ordering::Relaxed);
        if !p.is_null() {
            let f: ReportFn = unsafe { std::mem::transmute(p) };
            f(pc, "gap");
        }
    }
    if accepts(ctx, pc) {
        return run(ctx, pc);
    }
    crate::note_failure("translation-gap", pc);
    let why = if ctx.cpu.real_mode {
        "the interpreter fallback runs 32-bit code only, and this is real-mode (16-bit) code"
    } else {
        "the interpreter fallback can't run it here"
    };
    panic!(
        "translation gap at {pc:#x}: {what}; bytes {} (tc couldn't translate it, and {why})",
        code_bytes(ctx, pc)
    );
}

// ---- Decoding: predecoded basic blocks (deusex-web issue 2134).

/// No translated block starts here.
const EXIT_NONE: u8 = 0;
/// A translated block starts here and the flags are dead: hand over to the translation.
const EXIT_OK: u8 = 1;
/// A translated block starts here, but it may read flags set before it: keep interpreting.
const EXIT_FLAGS: u8 = 2;

/// A decoded instruction of a block, and whether it may write guest memory (then the rest of
/// the block is checked against memory after it runs: x86 sees a store into the instruction
/// stream at the next instruction, Intel SDM vol. 3A 8.1.3 "Handling Self- and Cross-Modifying
/// Code").
struct Ins {
    instr: Instruction,
    /// Its operands, predecoded (isa::Pre).
    pre: isa::Pre,
    writes: bool,
    /// A jump target this instruction went to that the interpreter keeps (no translated block
    /// there: the block map doesn't change; and `accepts`, tagged with `RANGE_GEN` so removing a
    /// code range invalidates cached targets), so it isn't looked up again.
    stay: std::cell::Cell<Option<(u32, u64)>>,
    /// The handler that ran it (isa::step_hinted).
    class: std::cell::Cell<u8>,
}

/// Straight-line code decoded once: from `pc` up to and including the first instruction that
/// isn't `FlowControl::Next`, stopping before an invalid instruction (which fails only when it
/// is reached), before an address where a translated block starts (the hand-off is decided at
/// block heads), and at MAX_BLOCK instructions. `bytes` are the code bytes it was decoded from:
/// nothing tells the interpreter when guest code is overwritten (guest stores, host writes into
/// guest memory, another thread), so each entry compares them with memory, once per block
/// instead of once per instruction.
///
/// A store by this thread into the running block is seen at the next instruction (`Ins::writes`).
/// A store by another thread into it is seen at the next block entry or the next store of this
/// thread, so up to MAX_BLOCK instructions later: x86 lets the executing processor run stale
/// code until it serializes (Intel SDM vol. 3A 8.1.3, cross-modifying code: the modifying
/// processor's write is guaranteed visible only after a serializing instruction on the
/// executing one).
struct Block {
    pc: u32,
    /// What the translation has at `pc` (`EXIT_*`). It can go stale when cold code becomes
    /// callable (cold.rs: find_func then finds more): cold_entry clears this thread's cache,
    /// but a block held by a suspended `body` frame keeps its old EXIT_NONE, which is safe:
    /// that frame keeps interpreting, as it would have.
    exit: u8,
    bytes: Box<[u8]>,
    ins: Box<[Ins]>,
    /// The blocks run after this one last time, (address, block), at its fall-through [0] and
    /// elsewhere [1] (a jump's target): found again without the cache. Weak, so loops don't
    /// keep each other alive; still byte-checked at each entry.
    succ: [std::cell::Cell<Option<(u32, Weak<Block>)>>; 2],
}

const MAX_BLOCK: usize = 64;

impl Block {
    /// Whether guest memory from block offset `off` on still holds the bytes decoded there.
    #[inline(always)]
    fn same_from(&self, ctx: &Context, off: usize) -> bool {
        let (Some(want), Some(at)) = (
            self.bytes.get(off..),
            (crate::fold(self.pc) as usize).checked_add(off),
        ) else {
            return false;
        };
        let Some(end) = at.checked_add(want.len()) else {
            return false;
        };
        ctx.memory
            .bytes
            .get(at..end)
            .is_some_and(|have| same_bytes(have, want))
    }
}

/// `a == b`, inline in 8-byte words (blocks are a few dozen bytes: a call to memcmp cost more).
#[inline(always)]
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let word = |s: &[u8], k: usize| {
        s.get(k..k + 8)
            .and_then(|w| <[u8; 8]>::try_from(w).ok())
            .map(u64::from_ne_bytes)
    };
    let mut k = 0;
    while k + 8 <= a.len() {
        if word(a, k) != word(b, k) {
            return false;
        }
        k += 8;
    }
    while k < a.len() {
        if a.get(k) != b.get(k) {
            return false;
        }
        k += 1;
    }
    true
}

/// Entries in the direct-mapped block cache (per thread): a table of 64 KB.
const CACHE_SIZE: usize = 8192;

/// The most bytes the cached blocks of one thread may hold (`Block::cost`); past it the cache
/// is emptied and refills. Without it, 8192 full blocks (64 instructions of about 56 bytes, and
/// their code bytes) would be about 37 MB per thread, against 256 KB for the per-instruction
/// cache before blocks; typical blocks of 5 to 8 instructions fill the table at about 4 MB.
/// Each guest thread has its own cache, which on wasm with parallel threads (Crysis) all comes
/// out of the one linear memory.
const CACHE_BUDGET: usize = 4 << 20;

fn slot(pc: u32) -> usize {
    (pc.wrapping_mul(0x9E37_79B1) >> (32 - CACHE_SIZE.trailing_zeros())) as usize
}

thread_local! {
    /// Per thread, so guest threads running in parallel (THESEUS_THREADS=parallel) share
    /// nothing here; a block another thread overwrites fails its byte check at the next entry.
    /// The running block is held by its Rc, never by a borrow: a nested `run` (a call) may
    /// replace or clear the entry.
    static BLOCKS: RefCell<Vec<Option<Rc<Block>>>> = const { RefCell::new(Vec::new()) };
    /// What the blocks in BLOCKS cost (`Block::cost`), and the budget (CACHE_BUDGET; tests
    /// lower it).
    static CACHE_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(CACHE_BUDGET) };
    /// How often the budget emptied the cache (tests).
    static FLUSHES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn clear_blocks() {
    #[cfg(feature = "x64")]
    loop64::clear();
    BLOCKS.with(|c| c.borrow_mut().clear());
    CACHE_BYTES.set(0);
}

impl Block {
    /// The heap bytes the block holds (its Rc, instructions and code bytes).
    fn cost(&self) -> usize {
        std::mem::size_of::<Block>()
            + 2 * std::mem::size_of::<usize>()
            + self.ins.len() * std::mem::size_of::<Ins>()
            + self.bytes.len()
    }
}

/// Put `b` in the cache at `pc`'s slot, within the budget.
fn store_block(pc: u32, b: &Rc<Block>) {
    BLOCKS.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_empty() {
            c.resize(CACHE_SIZE, None);
        }
        let Some(s) = c.get_mut(slot(pc)) else {
            return;
        };
        let old = s.replace(b.clone()).map_or(0, |o| o.cost());
        let bytes = CACHE_BYTES.get().saturating_sub(old) + b.cost();
        if bytes <= BUDGET.get() {
            CACHE_BYTES.set(bytes);
            return;
        }
        // Over budget: empty the cache (blocks being run are held by their Rc) and keep `b`.
        c.iter_mut().for_each(|s| *s = None);
        if let Some(s) = c.get_mut(slot(pc)) {
            *s = Some(b.clone());
        }
        CACHE_BYTES.set(b.cost());
        FLUSHES.set(FLUSHES.get().wrapping_add(1));
    });
}

/// The cache's bytes and flushes on this thread (tests), after setting its budget.
#[cfg(test)]
fn cache_budget_stats(budget: usize) -> (usize, u64) {
    BUDGET.set(budget);
    (CACHE_BYTES.get(), FLUSHES.get())
}

fn decode_at(ctx: &Context, pc: u32) -> (Instruction, [u8; 15]) {
    decode_as::<32>(ctx, pc)
}

fn decode_as<const BITS: u32>(ctx: &Context, pc: u32) -> (Instruction, [u8; 15]) {
    let bytes = ctx.memory.read::<[u8; 15]>(pc);
    let mut d = Decoder::with_ip(BITS, &bytes, pc as u64, DecoderOptions::NONE);
    (d.decode(), bytes)
}

/// The flags tc's code reads and writes (no AF).
const FLAGS: u32 =
    RflagsBits::OF | RflagsBits::SF | RflagsBits::ZF | RflagsBits::CF | RflagsBits::PF;

/// Whether the translated code at `pc` can be entered without flags: a mid-function entry into
/// a function in dispatcher form starts from zeroed flags (tc gen_prologue), so the interpreter
/// only hands over where nothing reads a flag before writing it. A call or ret ends a path
/// (flags are dead across both by the ABI), a direct jump goes on at its targets, any other
/// counts as reading them, and so does code past the end of memory. Following jumps matters at
/// the head of a short loop, whose `dec`/`inc` leaves CF to be seen at the branch, and which
/// may be the loop's one entry.
fn exit_ok(ctx: &Context, pc: u32) -> bool {
    flags_dead::<32>(ctx, pc)
}

/// `exit_ok` for code of either width.
fn flags_dead<const BITS: u32>(ctx: &Context, mut pc: u32) -> bool {
    // Jump targets to go on at, with the flags written on the way, and those done.
    let (mut paths, mut done): (Vec<(u32, u32)>, Vec<(u32, u32)>) = Default::default();
    let mut written = 0;
    let near = match BITS {
        64 => OpKind::NearBranch64,
        _ => OpKind::NearBranch32,
    };
    for _ in 0..64 {
        // A jump goes anywhere, and on wasm a read past the end traps.
        if crate::fold(pc) as u64 + 16 > ctx.memory.bytes.len() as u64 {
            return false;
        }
        let (i, _) = decode_as::<BITS>(ctx, pc);
        if i.is_invalid() || i.rflags_read() & FLAGS & !written != 0 {
            return false;
        }
        if !count_may_be_zero(&i) {
            written |= i.rflags_modified();
        }
        if written & FLAGS != FLAGS {
            match i.flow_control() {
                FlowControl::Next => {
                    pc = i.next_ip32();
                    continue;
                }
                FlowControl::Call | FlowControl::IndirectCall | FlowControl::Return => {}
                FlowControl::ConditionalBranch if i.op0_kind() == near => {
                    paths.push((i.near_branch_target() as u32, written));
                    paths.push((i.next_ip32(), written));
                }
                FlowControl::UnconditionalBranch if i.op0_kind() == near => {
                    paths.push((i.near_branch_target() as u32, written));
                }
                _ => return false,
            }
        }
        // A target is done with if it was seen with no more flags written than now.
        let more = |done: &[(u32, u32)], (pc, w): (u32, u32)| {
            !done.iter().any(|&(p, had)| p == pc && had & !w == 0)
        };
        loop {
            match paths.pop() {
                None => return true,
                Some(t) if more(&done, t) => {
                    done.push(t);
                    (pc, written) = t;
                    break;
                }
                Some(_) => {}
            }
        }
    }
    false
}

/// A shift or rotate whose count may be 0: by CL, or by an immediate that masks to 0. A zero
/// count leaves every flag as it was (Intel SDM vol. 2B SAL/SAR/SHL/SHR, RCL/RCR/ROL/ROR,
/// SHLD/SHRD: "If the count is 0, the flags are not affected"), so it writes none for exit_ok
/// (issue 1744). (rcl/rcr by a nonzero count under 9 or 17 bits rotate through CF; their
/// iced rflags_modified stands.)
fn count_may_be_zero(i: &Instruction) -> bool {
    use iced_x86::{Mnemonic, Register};
    // A rep cmps/scas with ECX = 0 compares nothing and leaves the flags (Intel SDM vol. 2B
    // REP/REPE/REPNE; issue 1790).
    if (i.has_repe_prefix() || i.has_repne_prefix())
        && matches!(
            i.mnemonic(),
            Mnemonic::Cmpsb
                | Mnemonic::Cmpsw
                | Mnemonic::Cmpsd
                | Mnemonic::Cmpsq
                | Mnemonic::Scasb
                | Mnemonic::Scasw
                | Mnemonic::Scasd
                | Mnemonic::Scasq
        )
    {
        return true;
    }
    if !matches!(
        i.mnemonic(),
        Mnemonic::Shl
            | Mnemonic::Sal
            | Mnemonic::Shr
            | Mnemonic::Sar
            | Mnemonic::Rol
            | Mnemonic::Ror
            | Mnemonic::Rcl
            | Mnemonic::Rcr
            | Mnemonic::Shld
            | Mnemonic::Shrd
    ) {
        return false;
    }
    let Some(last) = i.op_count().checked_sub(1) else {
        return false;
    };
    match i.op_kind(last) {
        OpKind::Register => i.op_register(last) == Register::CL,
        OpKind::Immediate8 => i.immediate8() & 0x1f == 0,
        _ => false,
    }
}

/// What the translation has at `pc` (`EXIT_*`).
fn exit_at(ctx: &Context, pc: u32) -> u8 {
    exit_of::<32>(ctx, pc)
}

/// `exit_at` for code of either width.
fn exit_of<const BITS: u32>(ctx: &Context, pc: u32) -> u8 {
    // Not lookup_func: its cache also holds the interpreter's own entries (dispatch_slow).
    if !translated_at(ctx, pc) {
        EXIT_NONE
    } else if flags_dead::<BITS>(ctx, pc) {
        EXIT_OK
    } else {
        EXIT_FLAGS
    }
}

/// Whether `i` may write guest memory: an operand, the stack, or a string destination.
///
/// Uses only `iced-x86` decoder fields (no `instr_info` tables) and errs on the side of
/// returning `true` for any uncommon memory instruction: a false negative could skip an in-block
/// self-modifying-code recheck, while a false positive only runs that check.
/// `tests_may_write::may_write_covers_iced_info` sweeps 16- and 32-bit x86 opcodes against
/// `InstructionInfoFactory` to verify zero false negatives.
fn may_write(i: &Instruction) -> bool {
    use iced_x86::Mnemonic;
    if i.stack_pointer_increment() < 0
        || matches!(
            i.mnemonic(),
            Mnemonic::Push
                | Mnemonic::Pusha
                | Mnemonic::Pushad
                | Mnemonic::Pushf
                | Mnemonic::Pushfd
                | Mnemonic::Pushfq
                | Mnemonic::Call
                | Mnemonic::Enter
                | Mnemonic::Int
                | Mnemonic::Int3
                | Mnemonic::Int1
                | Mnemonic::Into
                | Mnemonic::Enqcmd
                | Mnemonic::Enqcmds
                | Mnemonic::Movdir64b
                | Mnemonic::Montmul
                | Mnemonic::Xstore
                | Mnemonic::Xstore_alt
                | Mnemonic::Xcryptecb
                | Mnemonic::Xcryptcbc
                | Mnemonic::Xcryptctr
                | Mnemonic::Xcryptcfb
                | Mnemonic::Xcryptofb
                | Mnemonic::Xsha1
                | Mnemonic::Xsha256
                | Mnemonic::Xsha512
                | Mnemonic::Xsha512_alt
                | Mnemonic::Ccs_hash
                | Mnemonic::Ccs_encrypt
                | Mnemonic::Saveprevssp
        )
    {
        return true;
    }
    let mut has_mem = false;
    for n in 0..i.op_count() {
        match i.op_kind(n) {
            OpKind::Memory => has_mem = true,
            OpKind::MemoryESDI | OpKind::MemoryESEDI | OpKind::MemoryESRDI => {
                if !matches!(
                    i.mnemonic(),
                    Mnemonic::Cmpsb
                        | Mnemonic::Cmpsw
                        | Mnemonic::Cmpsd
                        | Mnemonic::Cmpsq
                        | Mnemonic::Scasb
                        | Mnemonic::Scasw
                        | Mnemonic::Scasd
                        | Mnemonic::Scasq
                ) {
                    return true;
                }
            }
            OpKind::MemorySegDI | OpKind::MemorySegEDI | OpKind::MemorySegRDI => {
                return true;
            }
            _ => {}
        }
    }
    if !has_mem {
        return false;
    }
    let m = i.mnemonic();
    if matches!(
        m,
        Mnemonic::Lea
            | Mnemonic::Nop
            | Mnemonic::Cmp
            | Mnemonic::Test
            | Mnemonic::Bt
            | Mnemonic::Jmp
            | Mnemonic::Bound
            | Mnemonic::Lar
            | Mnemonic::Lsl
            | Mnemonic::Verr
            | Mnemonic::Verw
            | Mnemonic::Prefetch
            | Mnemonic::Prefetcht0
            | Mnemonic::Prefetcht1
            | Mnemonic::Prefetcht2
            | Mnemonic::Prefetchnta
            | Mnemonic::Prefetchw
            | Mnemonic::Prefetchwt1
            | Mnemonic::Clflush
            | Mnemonic::Clflushopt
            | Mnemonic::Clwb
            | Mnemonic::Mul
            | Mnemonic::Imul
            | Mnemonic::Div
            | Mnemonic::Idiv
            | Mnemonic::Fld
            | Mnemonic::Fild
            | Mnemonic::Fbld
            | Mnemonic::Fldcw
            | Mnemonic::Fldenv
            | Mnemonic::Frstor
            | Mnemonic::Fxrstor
            | Mnemonic::Fxrstor64
            | Mnemonic::Ldmxcsr
            | Mnemonic::Fadd
            | Mnemonic::Fiadd
            | Mnemonic::Fsub
            | Mnemonic::Fisub
            | Mnemonic::Fsubr
            | Mnemonic::Fisubr
            | Mnemonic::Fmul
            | Mnemonic::Fimul
            | Mnemonic::Fdiv
            | Mnemonic::Fidiv
            | Mnemonic::Fdivr
            | Mnemonic::Fidivr
            | Mnemonic::Fcom
            | Mnemonic::Fcomp
            | Mnemonic::Ficom
            | Mnemonic::Ficomp
            | Mnemonic::Lgdt
            | Mnemonic::Lidt
            | Mnemonic::Lldt
            | Mnemonic::Ltr
            | Mnemonic::Lmsw
            | Mnemonic::Invlpg
    ) {
        return false;
    }
    if i.op0_kind() != OpKind::Memory {
        return matches!(m, Mnemonic::Xchg);
    }
    true
}

/// Decode the block at `pc` (see `Block`).
fn decode_block(ctx: &Context, pc: u32) -> Block {
    let (first, bytes) = decode_at(ctx, pc);
    if first.is_invalid() {
        // Bytes that are no instruction: a block of its own, which fails only when it is run
        // (#UD, isa::illegal: the program's handler, or the report and panic). All fifteen
        // bytes are kept, since any of them may be what makes it invalid.
        return Block {
            pc,
            exit: exit_at(ctx, pc),
            bytes: Box::new(bytes),
            ins: Box::new([Ins {
                instr: first,
                pre: isa::Pre::new(&first),
                writes: false,
                stay: std::cell::Cell::new(None),
                class: std::cell::Cell::new(isa::class::UNKNOWN),
            }]),
            succ: Default::default(),
        };
    }
    let mut code = Vec::with_capacity(32);
    let mut ins = Vec::with_capacity(8);
    let (mut instr, mut bytes) = (first, bytes);
    loop {
        let len = instr.len();
        code.extend_from_slice(bytes.get(..len).unwrap_or(&[]));
        let writes = may_write(&instr);
        let flow = instr.flow_control();
        let next = instr.next_ip32();
        ins.push(Ins {
            instr,
            pre: isa::Pre::new(&instr),
            writes,
            stay: std::cell::Cell::new(None),
            class: std::cell::Cell::new(isa::class::UNKNOWN),
        });
        if flow != FlowControl::Next || ins.len() >= MAX_BLOCK {
            break;
        }
        (instr, bytes) = decode_at(ctx, next);
        let total = (code.len() + instr.len()) as u32;
        if instr.is_invalid()
            || next.wrapping_sub(pc) != code.len() as u32
            || !crate::memory::folds_contiguous(pc, total)
            || exit_at(ctx, next) != EXIT_NONE
        {
            break;
        }
    }
    Block {
        pc,
        exit: exit_at(ctx, pc),
        bytes: code.into_boxed_slice(),
        ins: ins.into_boxed_slice(),
        succ: Default::default(),
    }
}

/// The block run after `prev`, at `pc`: its link if that is still alive, at `pc` and unchanged;
/// else `block`, then linked.
#[inline(always)]
fn successor(ctx: &Context, prev: &Block, pc: u32) -> Rc<Block> {
    let fall = pc.wrapping_sub(prev.pc) as usize == prev.bytes.len();
    let Some(link) = prev.succ.get(!fall as usize) else {
        return block(ctx, pc);
    };
    let linked = link.take();
    let hit = linked
        .as_ref()
        .filter(|(at, _)| *at == pc)
        .and_then(|(_, w)| w.upgrade())
        .filter(|b| b.same_from(ctx, 0));
    if let Some(b) = hit {
        link.set(linked);
        return b;
    }
    let b = block_after(ctx, Some(prev), pc);
    link.set(Some((pc, Rc::downgrade(&b))));
    b
}

/// The block at `pc`: cached if its bytes are unchanged, else decoded (again).
fn block(ctx: &Context, pc: u32) -> Rc<Block> {
    block_after(ctx, None, pc)
}

/// `block`, run after `prev`: only when it is decoded, code tc missed is reported if code the
/// program wrote jumps there (origin.rs; other ways into it go through `run`).
fn block_after(ctx: &Context, prev: Option<&Block>, pc: u32) -> Rc<Block> {
    let hit = BLOCKS.with(|c| {
        let c = c.borrow();
        let b = c.get(slot(pc))?.as_ref()?;
        (b.pc == pc && b.same_from(ctx, 0)).then(|| b.clone())
    });
    if let Some(b) = hit {
        return b;
    }
    let b = Rc::new(decode_block(ctx, pc));
    if b.exit == EXIT_NONE && prev.is_some_and(|p| origin::written_jumps_to_gap(ctx, p, pc)) {
        note_entry(ctx, pc);
    }
    store_block(pc, &b);
    b
}

// ---- Block hook (JIT spike, deusex-web traces/jit-spike-2026-12-17.md).

/// What a block hook ran: instructions from the block head up to `at`, the last one run, whose
/// result is `flow` (as `isa::step` returns it) and whose successor is `next`; `instrs` counted.
/// `Flow::Next` with `next` = `at`'s successor continues interpreting there.
pub struct BlockExit {
    pub at: u32,
    pub next: u32,
    pub flow: Flow,
    pub instrs: u32,
}

/// Called when a guest thread ends without unwinding (kernel32's ExitThread and TerminateThread
/// park the host thread for good, so its thread-locals are never dropped): a hook releases
/// what it keeps per thread (the JIT: its state slot).
static THREAD_EXIT_HOOK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_thread_exit_hook(f: fn()) {
    THREAD_EXIT_HOOK.store(f as *mut (), Ordering::Relaxed);
}

/// The calling thread is ending without unwinding (see THREAD_EXIT_HOOK).
pub fn thread_exiting() {
    let p = THREAD_EXIT_HOOK.load(Ordering::Relaxed);
    if !p.is_null() {
        let f: fn() = unsafe { std::mem::transmute(p) };
        f();
    }
}

/// Called at each block head the interpreter reaches (an entry, a jump target, a call's return
/// address): `Some` if it ran the code there itself (a JIT), `None` to interpret.
pub type BlockHookFn = fn(&mut Context, u32) -> Option<BlockExit>;
static BLOCK_HOOK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_block_hook(f: BlockHookFn) {
    BLOCK_HOOK.store(f as *mut (), Ordering::Relaxed);
}

/// One instruction's semantics, as the interpreter runs it (the JIT's fallback).
pub fn step_instr(ctx: &mut Context, i: &Instruction) -> Flow {
    crate::ircount::step(Some(i.ip32()));
    isa::step(ctx, i)
}

/// An instruction predecoded once for `step_instr`'s many runs (the JIT's fallbacks): its `Pre`
/// and the handler that took it last (`isa::step_hinted`), as the interpreter's blocks keep them.
/// `step_instr` makes the `Pre` and tries the handlers in turn at every call. Both depend only
/// on the instruction, so the result is step_instr's; the owner drops it with the instruction
/// (a JIT region's, when its code changes).
pub struct Predecoded {
    pre: isa::Pre,
    hint: std::cell::Cell<u8>,
}

impl Predecoded {
    pub fn new(i: &Instruction) -> Predecoded {
        Predecoded {
            pre: isa::Pre::new(i),
            hint: std::cell::Cell::new(isa::class::UNKNOWN),
        }
    }

    /// `step_instr(ctx, i)`, with `i` the instruction this was made from.
    #[inline]
    pub fn step(&self, ctx: &mut Context, i: &Instruction) -> Flow {
        isa::step_hinted(
            ctx,
            &isa::Dec {
                instr: i,
                pre: &self.pre,
            },
            &self.hint,
        )
    }

    /// The handler class learned so far (isa::class; 0 none yet), for tests.
    pub fn hint(&self) -> u8 {
        self.hint.get()
    }
}

/// Whether a translated block or function starts at `pc` (the interpreter hands over there).
/// A block without an entry has a row in the code map, but no translation to enter.
pub fn translated_at(ctx: &Context, pc: u32) -> bool {
    ctx.find_func(pc).is_some_and(|f| !is_dropped_row(f)) || ctx.find_block(pc).is_some()
}

// ---- Running.

/// Run the guest from `pc` (see the module comment). Checked against the depth bound like a
/// translated function (tc's gen_wrapper): refused, it returns `pc` to the trampoline.
pub fn run(ctx: &mut Context, pc: u32) -> u32 {
    if ctx.depth >= crate::interrupt::max_depth() {
        return pc;
    }
    if crate::cold::active()
        && let Some(r) = cold_entry(ctx, pc)
    {
        return r;
    }
    // SEEN_FAST filters SEEN's hash lookups (once an address is in SEEN, it stays).
    let k = (pc.wrapping_mul(0x9E37_79B1) >> (32 - SEEN_FAST_SIZE.trailing_zeros())) as usize;
    if pc == 0 || !SEEN_FAST.with(|f| f.get(k).is_some_and(|c| c.get() == pc)) {
        if !SEEN.with(|s| s.borrow().contains(&pc)) {
            note_entry(ctx, pc);
        }
        if pc != 0 && SEEN.with(|s| s.borrow().contains(&pc)) {
            SEEN_FAST.with(|f| f.get(k).map(|c| c.set(pc)));
        }
    }
    let hook = ENTRY_HOOK.load(Ordering::Relaxed);
    if !hook.is_null() {
        ctx.cpu.fpu.to_plain();
        let f: EntryHookFn = unsafe { std::mem::transmute(hook) };
        if let Some(r) = f(ctx, pc) {
            return r;
        }
    }
    if log_on() {
        eprintln!("interp: enter {pc:#x} depth {}", ctx.depth);
    }
    let outer = stats::on() && {
        let regs = &ctx.cpu.regs;
        // ebp needn't be a frame pointer: read only inside guest memory (0 otherwise).
        let read = |a: u32| {
            let inside = (crate::memory::fold(a) as usize + 4) <= ctx.memory.bytes.len();
            if inside { ctx.memory.read::<u32>(a) } else { 0 }
        };
        stats::enter((pc, read(regs.esp), read(regs.ebp.wrapping_add(4))))
    };
    ctx.depth += 1;
    let r = body(ctx, pc);
    ctx.depth -= 1;
    if outer {
        stats::leave(true, entered_count());
    }
    if log_on() {
        eprintln!("interp: leave to {r:#x}");
    }
    r
}

/// An entry at `pc` with cold code in the program (cold.rs): if `pc` is in a cold function whose
/// translation is callable in this thread now, drop this thread's cached interpreter entries
/// (dispatch's caches, the decode cache's "no translation here") and enter the translation
/// instead: at the function's entry, or where the flags are dead (`exit_ok`; a translated
/// mid-function entry may start from zeroed flags). Otherwise count the hit (cold::hits).
#[cold]
#[inline(never)]
fn cold_entry(ctx: &mut Context, pc: u32) -> Option<u32> {
    let f = ctx.find_func_raw(pc)?;
    if !crate::cold::is_cold(ctx.funcs, f) {
        return None;
    }
    if crate::cold::ready() && !df_set(ctx) && (crate::cold::is_entry(pc) || exit_ok(ctx, pc)) {
        ctx.func_cache = Context::new_func_cache();
        *ctx.cache.borrow_mut() = Default::default();
        clear_blocks();
        ctx.cpu.fpu.to_plain();
        return Some(ctx.dispatch(pc));
    }
    crate::cold::hit(pc);
    None
}

/// `pc` is handed to the trampoline to resume the interpreted code there later (after a call
/// that came back elsewhere, an interrupt yield): not an entry point to report.
fn note_resume(pc: u32) {
    RESUMES.with(|v| {
        let mut v = v.borrow_mut();
        if v.len() >= 64 {
            v.remove(0);
        }
        v.push(pc);
    });
}

/// DF is set (std): translated code entered mid-function assumes the ABI's DF = 0 (tc
/// gen_prologue clears it), so the interpreter keeps going until the program clears it.
fn df_set(ctx: &Context) -> bool {
    ctx.cpu.flags.contains(crate::Flags::DF)
}

/// Whether `t` may be handed to the trampoline, which dispatches it: to the interpreter (no
/// translation there), or to a translation that doesn't read flags set before it.
fn resumable(ctx: &mut Context, t: u32) -> bool {
    !df_set(ctx) && block(ctx, t).exit != EXIT_FLAGS
}

/// How often an interpreted loop gives another thread the turn: every SPIN_EVERY backward jumps
/// (a power of two), as tc's spin checks count a call-free loop's iterations (tc
/// codegen/func.rs spin_heads). A loop that waits for another thread without calling winapi
/// would otherwise keep the turn for good (turn mode): Halo under pe-interp after its first
/// frame (deusex-web issue 367). `spin_wait` hands over only when a thread waits for the turn
/// (gil::yield_now), an atomic load otherwise.
const SPIN_EVERY: u32 = 4096;

thread_local! {
    static BACK_EDGES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// A backward jump: every SPIN_EVERY-th one, a spin wait. And each one a safepoint, as a
/// translated loop's head is (interrupt::loop_barrier): a thread that stops the others while
/// they run in parallel waits for each of them to pass one.
#[inline]
fn back_edge() {
    crate::interrupt::loop_barrier();
    BACK_EDGES.with(|c| {
        let n = c.get().wrapping_add(1);
        c.set(n);
        if n & (SPIN_EVERY - 1) == 0 {
            crate::interrupt::spin_wait();
        }
    });
}

/// Continue a guest function at a new interpreter level, from a JIT exit that happened inside a
/// call the JIT ran inline (its region holds the callee): `x` is handled as `body` handles a
/// block's exit, then interpreting carries on until the function returns. Returns what `run`
/// returns: the return address, or an address to resume at (see `note_resume`).
pub fn resume(ctx: &mut Context, x: BlockExit) -> u32 {
    ctx.depth += 1;
    let r = body_from(ctx, x.next, Some(x), None);
    ctx.depth -= 1;
    r
}

/// `n` backward jumps a JIT region took without coming back to `body` (it polls every so
/// often): counted as `back_edge` counts them, with a spin wait for each SPIN_EVERY crossed.
pub fn back_edges(n: u32) {
    crate::interrupt::loop_barrier();
    BACK_EDGES.with(|c| {
        let old = c.get();
        let new = old.wrapping_add(n);
        c.set(new);
        let crossed = (new / SPIN_EVERY).wrapping_sub(old / SPIN_EVERY);
        for _ in 0..crossed.min(4) {
            crate::interrupt::spin_wait();
        }
    });
}

/// The back edges up to and including the next one that runs a spin wait (1..=SPIN_EVERY). A
/// JIT region starts its poll countdown at most here, so that its poll exit lands on that edge
/// and `body` counts it with `back_edge`: the hand-over comes where the interpreter's does, not
/// at the region's exit (deusex-web issue 2209).
pub fn edges_to_spin() -> u32 {
    BACK_EDGES.with(|c| SPIN_EVERY - (c.get() & (SPIN_EVERY - 1)))
}

/// A call returned somewhere else (`note_resume`), for a call the JIT ran inline.
pub fn resumed(pc: u32) {
    note_resume(pc);
}

/// Maximum frame depth below `entry_esp` treated as an intra-frame `push target; ...; ret`
/// rather than a return to a caller or an unwind above `entry_esp`. Normal returns (`ret [imm16]`)
/// leave `esp = entry_esp + 4 + imm16`, whose wrapping difference `entry_esp.wrapping_sub(esp)` is
/// `>= 0xfffe_fffc`, completely disjoint from `0..=INTRA_FRAME_LIMIT`.
const INTRA_FRAME_LIMIT: u32 = 0x10_0000;

/// Dispatch `t` unless the native host stack pointer has dropped below `host_stack_floor`
/// (or `depth >= max_depth()` on wasm32, H387). Builtins always run in place at any stack depth
/// (H297, H349, `machine.rs:795`); non-builtins set `ctx.unwinding = true` and return `Err(t)`
/// so the trampoline resumes on a fresh host stack.
#[inline]
fn dispatch_bounded(ctx: &mut Context, t: u32) -> Result<u32, u32> {
    // Either way the x87 state leaves the interpreter: to `t`'s code, or to the trampoline.
    ctx.cpu.fpu.to_plain();
    if ctx.host_stack_low() {
        if let Some(b) = ctx.lookup_builtin(t) {
            return Ok(ctx.run_builtin(b, t));
        }
        ctx.unwinding = true;
        return Err(t);
    }
    Ok(ctx.dispatch(t))
}

/// Entry stack snapshot `(entry_esp, entry_ret)` for distinguishing normal returns whose `esp`
/// moved below `entry_esp` (e.g. `_chkstk`, `alloca`, `__SEH_prolog`) from intra-frame
/// `push target; ...; ret`.
#[derive(Clone, Copy)]
struct EntryFrame {
    esp: u32,
    ret: Option<u32>,
}

impl EntryFrame {
    fn is_intra_ret(self, esp: u32, target: u32) -> bool {
        self.esp.wrapping_sub(esp) <= INTRA_FRAME_LIMIT && Some(target) != self.ret && target != 0
    }
}

/// Whether `t` is a translated entry or real builtin (not the host-callback stop marker
/// `RETURN_FROM_X86_ADDR32` / `Context::return_from_x86` and not a `dropped` or `refused`
/// interpreter row, H282) that intra-frame `Flow::Ret(t)` may dispatch directly.
fn can_dispatch_intra_ret(ctx: &Context, t: u32) -> bool {
    if ctx.is_return_from_x86(t) || df_set(ctx) {
        return false;
    }
    if ctx.find_func(t).is_some_and(|e| !is_dropped_row(e)) {
        return true;
    }
    ctx.find_block(t).is_some()
}

fn dispatch_intra_ret(ctx: &mut Context, t: u32) -> Option<u32> {
    if !can_dispatch_intra_ret(ctx, t) {
        return None;
    }
    dispatch_bounded(ctx, t).ok()
}

fn body(ctx: &mut Context, pc: u32) -> u32 {
    let esp = ctx.cpu.regs.esp;
    let ret = (esp as usize)
        .checked_add(4)
        .filter(|&end| end <= ctx.memory.bytes.len())
        .map(|_| ctx.memory.read::<u32>(esp));
    body_from(ctx, pc, None, Some(EntryFrame { esp, ret }))
}

/// Whether a call dispatched from here, which ended at `r`, returned to `next`, the address
/// after it. The address alone doesn't say: a longjmp, or a handler that resumes the program,
/// can lead to the same one with another frame's state, and is a jump, marked by
/// `ctx.unwinding`, that the trampoline takes. A mark left standing by mistake costs only the
/// way through the trampoline, which goes on at `next` with the same state; the result is the
/// same.
fn came_back(ctx: &Context, r: u32, next: u32) -> bool {
    r == next && !ctx.unwinding
}

/// Where a block hook's exit goes, handled as the interpreter handles the same flow from a
/// step (the block loop below; without its per-instruction `stay` cache): Ok(the next block
/// head), or Err(what `body` returns).
fn hook_exit(ctx: &mut Context, x: &BlockExit, entry: Option<EntryFrame>) -> Result<u32, u32> {
    match x.flow {
        Flow::Next => Ok(x.next),
        Flow::Jump(t) | Flow::Fault(t) => {
            if ctx.is_return_from_x86(t) {
                ctx.cpu.fpu.to_plain();
                return Err(t);
            }
            if !stays(ctx, t) {
                return Err(dispatch_bounded(ctx, t).unwrap_or_else(|target| target));
            }
            if t <= x.at {
                back_edge();
            }
            if t <= x.at && crate::interrupt::max_depth() == 0 && resumable(ctx, t) {
                note_resume(t);
                ctx.cpu.fpu.to_plain();
                return Err(t);
            }
            Ok(t)
        }
        Flow::Call(t) => {
            ctx.push32(x.next);
            let r = match dispatch_bounded(ctx, t) {
                Ok(r) => r,
                Err(target) => {
                    note_resume(x.next);
                    return Err(target);
                }
            };
            if !came_back(ctx, r, x.next) {
                note_resume(x.next);
                ctx.cpu.fpu.to_plain();
                return Err(r);
            }
            Ok(x.next)
        }
        Flow::Call16(t) => {
            ctx.push16_flat(x.next as u16);
            let r = match dispatch_bounded(ctx, t) {
                Ok(r) => r,
                Err(target) => {
                    note_resume(x.next);
                    return Err(target);
                }
            };
            if !came_back(ctx, r, x.next) {
                note_resume(x.next);
                ctx.cpu.fpu.to_plain();
                return Err(r);
            }
            Ok(x.next)
        }
        Flow::Ret(t) => {
            ctx.cpu.fpu.to_plain();
            // Intra-frame `push label; jmp helper; ...; ret` pops a target pushed inside this
            // activation while the caller's return address is still on the stack (`esp <= entry_esp`
            // and `t != entry_ret`). Keep executing in this activation instead of returning
            // prematurely and unwinding callers.
            if entry.is_some_and(|e| e.is_intra_ret(ctx.cpu.regs.esp, t)) {
                if can_dispatch_intra_ret(ctx, t) {
                    return Err(dispatch_intra_ret(ctx, t).unwrap_or(t));
                }
                if stays(ctx, t) {
                    if t <= x.at {
                        back_edge();
                    }
                    if t <= x.at && crate::interrupt::max_depth() == 0 && resumable(ctx, t) {
                        note_resume(t);
                        return Err(t);
                    }
                    return Ok(t);
                }
            }
            Err(t)
        }
    }
}

fn body_from(
    ctx: &mut Context,
    mut pc: u32,
    pending: Option<BlockExit>,
    entry: Option<EntryFrame>,
) -> u32 {
    let mut first = pending.is_none();
    let count = stats::on();
    let hook = BLOCK_HOOK.load(Ordering::Relaxed);
    let mut pending = pending;
    // The block just run: its successor at `pc` may be linked (Block::succ).
    let mut last: Option<Rc<Block>> = None;
    // Whether `pc` is a block head the hook is asked at: an entry, a jump target, a call's
    // return address, or where a hook's exit left off. Not a block that follows the last one
    // by falling through (a jcc not taken, a block cut at MAX_BLOCK or by a store into it),
    // as the instruction-at-a-time loop before interpblk asked: every extra ask is a lookup,
    // and an entry the JIT counts towards HOT (deusex-web issue 2139).
    let mut head = true;
    loop {
        // At a block head: a JIT exit to finish, or the hook (if any) is asked first.
        let jit = if let Some(x) = pending.take() {
            Some(x)
        } else if head && !hook.is_null() {
            let f: BlockHookFn = unsafe { std::mem::transmute(hook) };
            f(ctx, pc)
        } else {
            None
        };
        if let Some(x) = jit {
            first = false;
            last = None;
            if count {
                stats::instrs(x.instrs);
            }
            match hook_exit(ctx, &x, entry) {
                Ok(next) => pc = next,
                Err(r) => return r,
            }
            continue;
        }
        // An interpreted block may write anything (code_epoch); none of its stores can reach
        // a JIT region entered before it ends, so moving the epoch first is as good.
        crate::code_epoch::bump(crate::code_epoch::Site::Interp);
        let blk = match last.take() {
            Some(b) => successor(ctx, &b, pc),
            None => block(ctx, pc),
        };
        if blk.exit == EXIT_OK && !first && !df_set(ctx) {
            // Back on translated code: a tail call into it.
            if log_on() {
                eprintln!("interp: exit to translated {pc:#x}");
            }
            return dispatch_bounded(ctx, pc).unwrap_or_else(|target| target);
        }
        first = false;
        head = false;
        for d in blk.ins.iter() {
            if count {
                stats::instr();
            }
            let at = pc;
            let next = d.instr.next_ip32();
            match isa::step_hinted(
                ctx,
                &isa::Dec {
                    instr: &d.instr,
                    pre: &d.pre,
                },
                &d.class,
            ) {
                Flow::Next => {
                    pc = next;
                    // A store into the rest of this block: decode from here again.
                    if d.writes && !blk.same_from(ctx, next.wrapping_sub(blk.pc) as usize) {
                        break;
                    }
                }
                Flow::Jump(t) | Flow::Fault(t) => {
                    // A tail jump to a builtin (a COM method through its vtable, an import
                    // through a thunk), or out of the code the interpreter may run (copied
                    // code, or junk that should fail as unknown-addr): dispatch takes it from
                    // here.
                    let epoch = RANGE_GEN.load(Ordering::Relaxed);
                    if d.stay.get() != Some((t, epoch)) {
                        // H294 + H302: check callback marker only on `d.stay` miss.
                        if ctx.is_return_from_x86(t) {
                            ctx.cpu.fpu.to_plain();
                            return t;
                        }
                        if !stays(ctx, t) {
                            return dispatch_bounded(ctx, t).unwrap_or_else(|target| target);
                        }
                        // Kept only once a code range is registered: before that, `plausible`
                        // uses the spike's page_has_code rule, and the first add_code_range
                        // switches it to CODE_PAGES, which may refuse `t` (then dispatch must
                        // fail it as unknown-addr, as before). Tagged with `RANGE_GEN` so
                        // `remove_code_range` invalidates cached targets.
                        if ANY_RANGE.load(Ordering::Relaxed) {
                            d.stay.set(Some((t, epoch)));
                        }
                    }
                    // A backward jump is a loop: let a pending interrupt in (the trampoline
                    // serves it and dispatches `t` again). Only where that dispatch may enter
                    // translated code (or the interpreter again): not onto a translation that
                    // reads flags set before it, or with DF set (see df_set). The interrupt
                    // waits for a later jump.
                    if t <= at {
                        back_edge();
                    }
                    if t <= at && crate::interrupt::max_depth() == 0 && resumable(ctx, t) {
                        note_resume(t);
                        ctx.cpu.fpu.to_plain();
                        return t;
                    }
                    pc = t;
                    head = true;
                    break;
                }
                Flow::Call(t) => {
                    ctx.push32(next);
                    let r = match dispatch_bounded(ctx, t) {
                        Ok(r) => r,
                        Err(target) => {
                            note_resume(next);
                            return target;
                        }
                    };
                    if !came_back(ctx, r, next) {
                        note_resume(next);
                        ctx.cpu.fpu.to_plain();
                        return r;
                    }
                    pc = next;
                    head = true;
                    break;
                }
                Flow::Call16(t) => {
                    ctx.push16_flat(next as u16);
                    let r = match dispatch_bounded(ctx, t) {
                        Ok(r) => r,
                        Err(target) => {
                            note_resume(next);
                            return target;
                        }
                    };
                    if !came_back(ctx, r, next) {
                        note_resume(next);
                        ctx.cpu.fpu.to_plain();
                        return r;
                    }
                    pc = next;
                    head = true;
                    break;
                }
                Flow::Ret(t) => {
                    ctx.cpu.fpu.to_plain();
                    // Intra-frame `push label; jmp helper; ...; ret` pops a target pushed inside
                    // this activation while the caller's return address is still on the stack
                    // (`esp <= entry_esp` and `t != entry_ret`). Stay in this activation (or
                    // dispatch to a translated continuation) instead of returning prematurely and
                    // unwinding all callers.
                    if entry.is_some_and(|e| e.is_intra_ret(ctx.cpu.regs.esp, t)) {
                        if can_dispatch_intra_ret(ctx, t) {
                            return dispatch_intra_ret(ctx, t).unwrap_or(t);
                        }
                        if stays(ctx, t) {
                            if t <= at {
                                back_edge();
                            }
                            if t <= at && crate::interrupt::max_depth() == 0 && resumable(ctx, t) {
                                note_resume(t);
                                return t;
                            }
                            pc = t;
                            head = true;
                            break;
                        }
                    }
                    return t;
                }
            }
        }
        last = Some(blk);
    }
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "linux",
    not(feature = "null_page_check")
))]
mod tests_addr16;
#[cfg(test)]
mod tests_af_flags;
#[cfg(all(test, target_arch = "x86_64", target_os = "linux"))]
mod tests_bit_strings;
#[cfg(test)]
mod tests_cache;
#[cfg(test)]
#[path = "../../win32/pe-interp/jit/src/tests_child.rs"]
mod tests_child;
#[cfg(test)]
mod tests_code_copy;
#[cfg(test)]
mod tests_cpuid_sse3;
#[cfg(test)]
mod tests_ctrl_audit;
#[cfg(test)]
mod tests_divide;
#[cfg(test)]
mod tests_divide_sizes;
#[cfg(test)]
mod tests_dos_vif;
#[cfg(test)]
mod tests_dropped;
#[cfg(test)]
mod tests_epoch;
#[cfg(test)]
mod tests_exit_flags;
#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "linux",
    not(any(feature = "guest-fold", feature = "null_page_check"))
))]
mod tests_fault_state;
#[cfg(test)]
mod tests_gp_fallback;
#[cfg(test)]
mod tests_hook_heads;
#[cfg(test)]
mod tests_ircount;
#[cfg(test)]
mod tests_iretd_flags;
#[cfg(test)]
mod tests_locked;
#[cfg(all(test, target_arch = "x86_64"))]
mod tests_maskmov;
#[cfg(test)]
mod tests_mfence;
#[cfg(test)]
mod tests_mxcsr_daz;
#[cfg(test)]
mod tests_operands;
#[cfg(test)]
mod tests_origin;
#[cfg(test)]
mod tests_real;
#[cfg(test)]
mod tests_real_de;
#[cfg(test)]
mod tests_real_g8;
#[cfg(test)]
mod tests_real_hlt;
#[cfg(test)]
mod tests_real_refuse;
#[cfg(test)]
mod tests_regs;
#[cfg(test)]
mod tests_retfw;
#[cfg(test)]
mod tests_retfw_tc;
#[cfg(test)]
mod tests_retro;
#[cfg(test)]
mod tests_smc;
#[cfg(all(test, feature = "x64"))]
mod tests_sse_no_flag;
#[cfg(all(test, not(any(feature = "guest-fold", feature = "null_page_check"))))]
mod tests_step;
#[cfg(all(test, not(any(feature = "guest-fold", feature = "null_page_check"))))]
mod tests_step_fixes;
#[cfg(all(test, target_arch = "x86_64", target_os = "linux"))]
mod tests_step_native32;
#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "linux",
    not(feature = "null_page_check")
))]
mod tests_step_rows;
#[cfg(test)]
mod tests_string16_wrap;
#[cfg(test)]
mod tests_ud;
#[cfg(test)]
mod tests_unreal_mode;
#[cfg(test)]
mod tests_win_far;
#[cfg(test)]
mod tests_x87_handover;
#[cfg(test)]
mod tests_x87pc;
#[cfg(test)]
mod tests_x87pc_vectors;
#[cfg(all(test, target_arch = "x86_64"))]
mod tests_xadd;

#[cfg(test)]
mod tests_may_write {
    use super::may_write;
    use iced_x86::{Decoder, DecoderOptions, InstructionInfoFactory, OpAccess};

    /// Every instruction for which `iced-x86`'s `InstructionInfoFactory` reports any memory
    /// write (or negative stack increment) must return `true` from our decoder-only `may_write`.
    #[test]
    fn may_write_covers_iced_info() {
        let mut info = InstructionInfoFactory::new();
        let mut checked = 0usize;
        let mut missed = std::collections::BTreeSet::new();
        let mut check_bytes = |bits: u32, buf: &[u8]| {
            let mut d = Decoder::with_ip(bits, buf, 0x1000, DecoderOptions::NONE);
            let i = d.decode();
            if i.is_invalid() {
                return;
            }
            checked += 1;
            let iced_writes = i.stack_pointer_increment() < 0
                || info.info(&i).used_memory().iter().any(|m| {
                    matches!(
                        m.access(),
                        OpAccess::Write
                            | OpAccess::CondWrite
                            | OpAccess::ReadWrite
                            | OpAccess::ReadCondWrite
                    )
                });
            if iced_writes && !may_write(&i) {
                missed.insert((bits, i.mnemonic(), i.code()));
            }
        };

        for bits in [16u32, 32u32] {
            // 1-byte opcodes with all 8 ModRM /reg values in both memory (mod=0, rm=0) and
            // register (mod=3, rm=0) forms.
            for op in 0u8..=0xff {
                for modrm_base in [0x00u8, 0xc0u8] {
                    for reg in 0u8..8 {
                        let buf = [
                            op,
                            modrm_base | (reg << 3),
                            0x01,
                            0x02,
                            0x03,
                            0x04,
                            0x05,
                            0x06,
                        ];
                        check_bytes(bits, &buf);
                    }
                }
            }
            // 2-byte `0F xx` opcodes (plain and 66/F2/F3 prefixed).
            for prefix in [None, Some(0x66u8), Some(0xf2u8), Some(0xf3u8)] {
                for op in 0u8..=0xff {
                    for modrm_base in [0x00u8, 0xc0u8] {
                        for reg in 0u8..8 {
                            let mut buf = [0u8; 10];
                            let mut k = 0;
                            if let Some(p) = prefix {
                                buf[k] = p;
                                k += 1;
                            }
                            buf[k] = 0x0f;
                            buf[k + 1] = op;
                            buf[k + 2] = modrm_base | (reg << 3);
                            buf[k + 3] = 0x01;
                            check_bytes(bits, &buf);
                        }
                    }
                }
            }
            // 3-byte `0F 38 xx` and `0F 3A xx` opcodes (plain and 66/F2/F3 prefixed).
            for map in [0x38u8, 0x3au8] {
                for prefix in [None, Some(0x66u8), Some(0xf2u8), Some(0xf3u8)] {
                    for op in 0u8..=0xff {
                        for modrm in [0x00u8, 0xc0u8] {
                            let mut buf = [0u8; 10];
                            let mut k = 0;
                            if let Some(p) = prefix {
                                buf[k] = p;
                                k += 1;
                            }
                            buf[k] = 0x0f;
                            buf[k + 1] = map;
                            buf[k + 2] = op;
                            buf[k + 3] = modrm;
                            buf[k + 4] = 0x01;
                            check_bytes(bits, &buf);
                        }
                    }
                }
            }
            // All mod=3 modrm values for 0F 01 / 0F AE / 0F A6 / 0F A7 (system/padlock/CET).
            for prefix in [None, Some(0x66u8), Some(0xf2u8), Some(0xf3u8)] {
                for op in [0x01u8, 0xa6u8, 0xa7u8, 0xaeu8] {
                    for modrm in 0xc0u8..=0xff {
                        let mut buf = [0u8; 8];
                        let mut k = 0;
                        if let Some(p) = prefix {
                            buf[k] = p;
                            k += 1;
                        }
                        buf[k] = 0x0f;
                        buf[k + 1] = op;
                        buf[k + 2] = modrm;
                        check_bytes(bits, &buf);
                    }
                }
            }
        }
        assert!(
            missed.is_empty(),
            "missed writes ({}): {missed:?}",
            missed.len()
        );
        assert!(
            checked > 20_000,
            "sweep decoded too few instructions: {checked}"
        );
    }

    #[test]
    fn may_write_false_for_read_only_loads() {
        for (name, bytes) in [
            ("mov eax, [ecx]", &[0x8bu8, 0x01][..]),
            ("add eax, [ecx]", &[0x03, 0x01]),
            ("cmp [ecx], eax", &[0x39, 0x01]),
            ("test [ecx], eax", &[0x85, 0x01]),
            ("lea eax, [ecx+4]", &[0x8d, 0x41, 0x04]),
            ("fld dword [ecx]", &[0xd9, 0x01]),
            ("movss xmm0, [ecx]", &[0xf3, 0x0f, 0x10, 0x01]),
            ("nop", &[0x90]),
            ("cmpsd", &[0xa7]),
            ("scasb", &[0xae]),
        ] {
            let mut d = Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE);
            let i = d.decode();
            assert!(!may_write(&i), "{name} should not count as a write");
        }
        for (name, bytes) in [
            ("mov [ecx], eax", &[0x89u8, 0x01][..]),
            ("xchg eax, [ecx]", &[0x87, 0x01]),
            ("push eax", &[0x50]),
            ("call rel32", &[0xe8, 0, 0, 0, 0]),
            ("stosd", &[0xab]),
            ("movsb", &[0xa4]),
            ("fstp dword [ecx]", &[0xd9, 0x19]),
        ] {
            let mut d = Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE);
            let i = d.decode();
            assert!(may_write(&i), "{name} must count as a write");
        }
    }
}
