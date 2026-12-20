//! Benchmark and differential test of hooked translated functions in the running program
//! (native Linux only).
//!
//! tc TC_HOOK=<hex address>,... makes the functions at those addresses call runtime::entry_hook
//! on entry, which runs a lifted replacement when one is registered (runtime hooks.rs).
//! THESEUS_LIFT=0 turns the replacements off (program.rs). With either variable below set,
//! `install` points the hook here; the forked children see the whole program state (guest memory
//! and the host's own) and must not need other threads (only the forking thread exists in a
//! child).
//!
//! THESEUS_HOOKBENCH=<n>,<k>[,ab]: the n-th hooked call (t<s>,<k>: the first call s seconds
//! after the first hooked call) forks k children one after another; each runs the function
//! twice from that exact state and counts its user-space cycles and instructions on the
//! performance cores. The program then prints the medians and exits. Same work every time: no
//! frame loop, GL driver or scheduler noise, and the counters don't depend on clock speed. The
//! guest memory a run writes (found by a trial run in another child) is restored before each
//! run, so the second run repeats the first (state outside guest memory isn't restored), and
//! rdtsc is frozen. `ab`: alternate children run the translation (A) and the lifted function
//! (B), with medians for each.
//!
//! THESEUS_DIFFTEST=<samples>[,<every>[,t<s>]]: every `every`-th hooked call (from s seconds
//! after the first one), run the function twice in forked children, translated (A) and lifted
//! (B; the translation again if it has none), from the same state with rdtsc frozen, and
//! compare where they return, eax ebx esi edi ebp esp, the x87 stack, and all of guest memory
//! except the dead stack below the entry esp. A mismatch is replayed to print the differing bytes.
//! Exits after `samples` samples with a summary. THESEUS_DIFFTEST_SELF=1 runs the translation
//! in both children (checks the harness itself: the comparison must find nothing).
//!
//! THESEUS_INTERP_DIFF=<samples>[,<every>[,t<s>]]: the same comparison for functions dropped
//! from the code map (THESEUS_INTERP_FORCE, winapi interp.rs), at their entry into the runtime's
//! interpreter instead of a hook: A runs the translation, B the interpreter (with the functions
//! it calls translated). No TC_HOOK needed; only functions reached through dispatch (indirect
//! calls, callbacks) are sampled.
//!
//! THESEUS_HOOKFN=<hex address>: only calls of that hooked function count, are benchmarked or
//! sampled (the others just run their replacements); otherwise calls of all hooked functions.
//! THESEUS_HOOKCOUNT=<s>: every s seconds, print how often each hooked function was called in
//! that time (divide by the frames in the same time for calls per frame).

use runtime::Context;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static CALLS: AtomicU32 = AtomicU32::new(0);
static INSIDE: AtomicBool = AtomicBool::new(false);

/// Install the hook if THESEUS_HOOKBENCH, THESEUS_DIFFTEST or THESEUS_HOOKCOUNT is set.
pub fn install() {
    let c = config();
    if c.diff.as_ref().is_some_and(|d| d.interp) {
        runtime::interp_api::set_entry_hook(interp_hook);
    } else if c.bench.is_some() || c.diff.is_some() || c.count.is_some() {
        runtime::set_entry_hook(hook);
    }
}

/// The environment, read once.
struct Config {
    bench: Option<(When, u32, bool)>,
    diff: Option<DiffConfig>,
    only: Option<u32>,
    count: Option<std::time::Duration>,
}

fn config() -> &'static Config {
    static C: std::sync::OnceLock<Config> = std::sync::OnceLock::new();
    C.get_or_init(|| Config {
        bench: bench_config(),
        diff: difftest_config(),
        only: envvar::var("THESEUS_HOOKFN")
            .ok()
            .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()),
        count: envvar::var("THESEUS_HOOKCOUNT")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(std::time::Duration::from_secs_f64),
    })
}

/// When to run: at the n-th call, or at the first call after some time.
enum When {
    Call(u32),
    After(std::time::Duration),
}

fn bench_config() -> Option<(When, u32, bool)> {
    let v = envvar::var("THESEUS_HOOKBENCH").ok()?;
    let mut it = v.split(',');
    let n = it.next()?;
    let when = match n.strip_prefix('t') {
        Some(s) => When::After(std::time::Duration::from_secs_f64(s.parse().ok()?)),
        None => When::Call(n.parse().ok()?),
    };
    let k = it.next()?.parse().ok()?;
    Some((when, k, it.next() == Some("ab")))
}

struct DiffConfig {
    samples: u32,
    every: u32,
    after: std::time::Duration,
    both_translated: bool,
    /// THESEUS_INTERP_DIFF: B is the interpreter.
    interp: bool,
}

fn difftest_config() -> Option<DiffConfig> {
    let interp = envvar::var("THESEUS_INTERP_DIFF").ok();
    let v = interp
        .clone()
        .or_else(|| envvar::var("THESEUS_DIFFTEST").ok())?;
    let mut it = v.split(',');
    let samples = it.next()?.parse().ok()?;
    let every = it.next().map_or(Some(1), |s| s.parse().ok())?;
    let after = it
        .next()
        .and_then(|s| s.strip_prefix('t'))
        .map_or(Some(0.0), |s| s.parse().ok())?;
    Some(DiffConfig {
        samples,
        every: every.max(1),
        after: std::time::Duration::from_secs_f64(after),
        both_translated: envvar::var("THESEUS_DIFFTEST_SELF").is_ok_and(|v| v == "1"),
        interp: interp.is_some(),
    })
}

/// THESEUS_INTERP_DIFF: the interpreter is about to run `addr`. Sample it if it is the entry of a
/// translated function (dropped from the code map) entered by a call.
fn interp_hook(ctx: &mut Context, addr: u32) -> Option<u32> {
    static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let cfg = config();
    if INSIDE.load(Ordering::Relaxed) || cfg.only.is_some_and(|a| a != addr) {
        return None;
    }
    let ret = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    if ctx.find_func_raw(addr).is_none() || !crate::crash::after_call(&ctx.memory, ret) {
        return None;
    }
    let first = *FIRST.get_or_init(std::time::Instant::now);
    CALLS.fetch_add(1, Ordering::Relaxed);
    let diff = cfg.diff.as_ref().unwrap();
    static SEEN: AtomicU32 = AtomicU32::new(0);
    if first.elapsed() >= diff.after && SEEN.fetch_add(1, Ordering::Relaxed) % diff.every == 0 {
        difftest(ctx, addr, diff);
    }
    None
}

fn hook(ctx: &mut Context, addr: u32) -> Option<u32> {
    static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let cfg = config();
    if INSIDE.load(Ordering::Relaxed) || cfg.only.is_some_and(|a| a != addr) {
        return runtime::run_lifted(ctx, addr);
    }
    let first = *FIRST.get_or_init(std::time::Instant::now);
    let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
    if let Some(period) = cfg.count {
        count(addr, first, period);
    }
    if let Some((when, children, ab)) = &cfg.bench {
        let now = match when {
            When::Call(nth) => n == *nth,
            When::After(d) => first.elapsed() >= *d,
        };
        if now {
            bench(ctx, addr, *children, *ab);
        }
    } else if let Some(diff) = &cfg.diff {
        static SEEN: AtomicU32 = AtomicU32::new(0);
        if first.elapsed() >= diff.after && SEEN.fetch_add(1, Ordering::Relaxed) % diff.every == 0 {
            difftest(ctx, addr, diff);
        }
    }
    runtime::run_lifted(ctx, addr)
}

/// THESEUS_HOOKCOUNT: calls per hooked function, printed and reset every `period` (at the
/// first hooked call after it ends; the line gives the actual time since the last one).
fn count(addr: u32, first: std::time::Instant, period: std::time::Duration) {
    static COUNTS: std::sync::Mutex<(Vec<(u32, u32)>, Option<std::time::Instant>)> =
        std::sync::Mutex::new((Vec::new(), None));
    let mut c = COUNTS.lock().unwrap();
    let (counts, since) = &mut *c;
    match counts.iter_mut().find(|e| e.0 == addr) {
        Some(e) => e.1 += 1,
        None => counts.push((addr, 1)),
    }
    let since = since.get_or_insert(first);
    if since.elapsed() >= period {
        counts.sort();
        let s: Vec<String> = counts.iter().map(|(a, n)| format!("{a:#x}={n}")).collect();
        eprintln!(
            "hookcount {:.2}s: {}",
            since.elapsed().as_secs_f64(),
            s.join(" ")
        );
        counts.clear();
        *since = std::time::Instant::now();
    }
}

/// A user-space hardware counter of this process (perf_event_open), on the P-core PMU of a
/// hybrid CPU when there is one (run pinned to those cores).
struct Counter(i32);

impl Counter {
    fn new(event: u64) -> Option<Counter> {
        let pmu: u64 = std::fs::read_to_string("/sys/bus/event_source/devices/cpu_core/type")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        // struct perf_event_attr: type, size, config, ..., flags at byte 40.
        let mut attr = [0u64; 16];
        attr[0] = 0 /* PERF_TYPE_HARDWARE */ | (128 << 32);
        attr[1] = event | (pmu << 32);
        attr[5] = 1 /* disabled */ | 1 << 5 /* exclude_kernel */ | 1 << 6 /* exclude_hv */;
        let fd = unsafe { libc::syscall(libc::SYS_perf_event_open, attr.as_ptr(), 0, -1, -1, 0) };
        (fd >= 0).then(|| Counter(fd as i32))
    }
    fn start(&self) {
        unsafe {
            libc::ioctl(self.0, 0x2403 /* RESET */, 0);
            libc::ioctl(self.0, 0x2400 /* ENABLE */, 0);
        }
    }
    fn stop(&self) -> u64 {
        let mut v = 0u64;
        unsafe {
            libc::ioctl(self.0, 0x2401 /* DISABLE */, 0);
            libc::read(self.0, (&raw mut v).cast(), 8);
        }
        v
    }
}

/// Run the hooked function at `addr` to its own ret, as the trampoline would: an address
/// handed back that isn't the return address (the next chunk of a function split into chunks,
/// a call the depth bound deferred) is where to continue. From depth 0, so no nested call hands
/// its work to the trampoline (which isn't there) by the depth bound.
fn run_to_return(ctx: &mut Context, addr: u32, ret_addr: u32) -> u32 {
    ctx.depth = 0;
    let mut ret = ctx.dispatch(addr);
    for _ in 0..1_000_000 {
        if ret == ret_addr {
            break;
        }
        ret = ctx.dispatch(ret);
    }
    ret
}

/// Fork, run `child` in the child (which writes its result to the given pipe fd and exits),
/// and return everything it wrote.
/// Empty if the pipe or the fork fails (logged).
pub(crate) fn in_child(child: impl FnOnce(i32)) -> Vec<u8> {
    let Some((pid, fds)) = fork_with_pipe("hookbench") else {
        return Vec::new();
    };
    if pid == 0 {
        INSIDE.store(true, Ordering::Relaxed);
        // A run that waits for another thread (only the forking one exists here) would never
        // finish: give up on it (the parent sees a short report).
        unsafe { libc::alarm(30) };
        unsafe { libc::close(fds[0]) };
        child(fds[1]);
        unsafe { libc::_exit(0) };
    }
    unsafe { libc::close(fds[1]) };
    let mut out = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = unsafe { libc::read(fds[0], buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    unsafe { libc::close(fds[0]) };
    reap(pid);
    out
}

/// A pipe and a fork, for a child that reports through the pipe's write end: (pid, [read, write]),
/// pid 0 in the child. None, logged, if either fails: a failed fork has no child to wait for
/// (issue 2363: in_child went on to waitpid(-1), which reaps whichever child of the process
/// ends next, and a test thread's Command::output() then failed with ECHILD).
pub(crate) fn fork_with_pipe(what: &str) -> Option<(libc::pid_t, [i32; 2])> {
    let mut fds = [0i32; 2];
    // SAFETY: fds has room for the two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        log::warn!("{what}: pipe: {}", std::io::Error::last_os_error());
        return None;
    }
    // SAFETY: the child only runs its caller's single-threaded code and exits.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        let e = std::io::Error::last_os_error();
        // SAFETY: both ends are ours and nothing else holds them.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        log::warn!("{what}: fork: {e}");
        return None;
    }
    Some((pid, fds))
}

/// Wait for `pid`, a child fork_with_pipe made, once. Only a real pid: waitpid with -1 or 0 takes
/// any child of the process (or of its group), someone else's.
pub(crate) fn reap(pid: libc::pid_t) {
    if pid <= 0 {
        return;
    }
    loop {
        // SAFETY: a plain wait on our own child.
        let r = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        break;
    }
}

fn write_all(fd: i32, mut b: &[u8]) {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n <= 0 {
            return;
        }
        b = &b[n as usize..];
    }
}

/// The 64 KiB chunks of guest memory that running the function from `saved` writes (a trial
/// run in a child, rdtsc frozen, lifting as `lift` says): by their hashes before and after.
fn written_chunks(
    ctx: &mut Context,
    saved: &runtime::CPU,
    addr: u32,
    ret_addr: u32,
    lift: Option<bool>,
) -> Vec<usize> {
    let out = in_child(|fd| {
        runtime::set_tsc_frozen(true);
        if let Some(on) = lift {
            runtime::set_lift_enabled(on);
        }
        let before: Vec<u64> = ctx.memory.bytes.chunks(CHUNK).map(chunk_hash).collect();
        ctx.cpu = saved.clone();
        run_to_return(ctx, addr, ret_addr);
        let changed: Vec<u64> = (ctx.memory.bytes.chunks(CHUNK).map(chunk_hash))
            .zip(before)
            .enumerate()
            .filter(|(_, (x, y))| x != y)
            .map(|(k, _)| k as u64)
            .collect();
        write_all(fd, changed.as_bytes());
    });
    words(&out).into_iter().map(|k| k as usize).collect()
}

fn bench(ctx: &mut Context, addr: u32, children: u32, ab: bool) -> ! {
    let saved = ctx.cpu.clone();
    let ret_addr = ctx.memory.read::<u32>(saved.regs.esp);
    // Both variants' writes in A/B mode (a lifted function may write less, or elsewhere).
    let mut chunks = written_chunks(ctx, &saved, addr, ret_addr, ab.then_some(false));
    if ab {
        chunks.extend(written_chunks(ctx, &saved, addr, ret_addr, Some(true)));
        chunks.sort();
        chunks.dedup();
    }
    let mut incomplete = 0;
    // [cycles, instructions] of the first and second run, per variant (A, B).
    let mut results: [Vec<[u64; 4]>; 2] = [Vec::new(), Vec::new()];
    for child in 0..children {
        let lifted = ab && child % 2 == 1;
        let out = in_child(|fd| {
            runtime::set_tsc_frozen(true);
            if ab {
                runtime::set_lift_enabled(lifted);
            }
            let snapshot: Vec<u8> = chunks
                .iter()
                .flat_map(|&k| ctx.memory.bytes.chunks(CHUNK).nth(k).unwrap().to_vec())
                .collect();
            let (cycles, instrs) = (Counter::new(0), Counter::new(1));
            let mut r = [0u64; 4];
            if let (Some(c), Some(i)) = (cycles, instrs) {
                for run in 0..2 {
                    // Restoring also takes the copy-on-write faults before the timed region.
                    for (n, &k) in chunks.iter().enumerate() {
                        let mem = &mut ctx.memory.bytes;
                        let end = ((k + 1) * CHUNK).min(mem.len());
                        mem[k * CHUNK..end]
                            .copy_from_slice(&snapshot[n * CHUNK..][..end - k * CHUNK]);
                    }
                    ctx.cpu = saved.clone();
                    c.start();
                    i.start();
                    let ret = run_to_return(ctx, addr, ret_addr);
                    r[run * 2] = c.stop();
                    r[run * 2 + 1] = i.stop();
                    if ret != ret_addr {
                        // Not a measurement: report where it went instead.
                        r = [0, ret as u64, ret_addr as u64, ctx.depth as u64];
                        break;
                    }
                }
            }
            write_all(fd, r.as_bytes());
        });
        let mut r = [0u64; 4];
        if out.len() == 32 {
            r.as_mut_bytes().copy_from_slice(&out);
        }
        if r[0] == 0 {
            if incomplete == 0 {
                eprintln!(
                    "hookbench {addr:#x}: returned to {:#x}, not {:#x} (depth {}){}",
                    r[1],
                    r[2],
                    r[3],
                    if out.len() == 32 {
                        ""
                    } else {
                        "; the child crashed"
                    }
                );
            }
            incomplete += 1;
            continue;
        }
        results[lifted as usize].push(r);
    }
    eprintln!(
        "hookbench {addr:#x}: {children} runs ({incomplete} didn't return normally), {} KiB of guest memory restored before each",
        chunks.len() * CHUNK / 1024
    );
    for (k, res) in results.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
        // Median, and the spread between the 10th and 90th percentiles.
        let median = |j: usize| {
            let mut v: Vec<u64> = res.iter().map(|r| r[j]).collect();
            v.sort();
            let at = |q: usize| v[(v.len() - 1) * q / 100];
            format!("{} [{}..{}]", at(50), at(10), at(90))
        };
        let label = if !ab {
            ""
        } else if k == 0 {
            " A (translation)"
        } else {
            " B (lifted)"
        };
        eprintln!(
            "hookbench {addr:#x}{label}: first run {} cycles {} instructions; second run {} cycles {} instructions (medians of {})",
            median(0),
            median(1),
            median(2),
            median(3),
            res.len()
        );
    }
    std::process::exit(0);
}

use zerocopy::IntoBytes;

/// Guest memory is compared in chunks of this size (hashes, then bytes on a mismatch).
const CHUNK: usize = 1 << 16;
/// Below the entry esp: the function's own frame and its callees', dead once it returns, where
/// a lifted function legitimately leaves different bytes (locals it kept in registers).
const DEAD_STACK: u32 = 1 << 16;

/// What a child reports: [ret, eax, ebx, esi, edi, ebp, esp, x87 top, x87 control, st(0..8)
/// as bits (live ones only, else 0), cycles, instructions], then a hash per memory chunk.
const HEADER: usize = 19;

fn chunk_hash(b: &[u8]) -> u64 {
    // FNV-style over 8-byte words: fast, and good enough to find a changed byte.
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for w in b.chunks_exact(8) {
        h = (h ^ u64::from_le_bytes(w.try_into().unwrap())).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The byte range of guest memory left out of the comparison.
fn dead_range(esp: u32) -> std::ops::Range<usize> {
    esp.saturating_sub(DEAD_STACK) as usize..esp as usize
}

/// Run the function in a child, translated or not, and report its result (and, if `dump` is
/// non-empty, the bytes of those chunks instead of the hashes).
fn diff_child(
    ctx: &mut Context,
    saved: &runtime::CPU,
    addr: u32,
    lifted: bool,
    dump: &[usize],
) -> Vec<u8> {
    in_child(|fd| {
        runtime::set_tsc_frozen(true);
        if config().diff.as_ref().is_some_and(|d| d.interp) {
            // A (`lifted` false): the dropped functions translated again; B: interpreted.
            runtime::interp_api::set_force_suspended(!lifted);
            ctx.func_cache = Context::new_func_cache();
            *ctx.cache.borrow_mut() = Default::default();
        } else {
            runtime::set_lift_enabled(lifted);
        }
        ctx.cpu = saved.clone();
        let esp0 = saved.regs.esp;
        let ret_addr = ctx.memory.read::<u32>(esp0);
        let (c, i) = (Counter::new(0), Counter::new(1));
        c.iter().for_each(Counter::start);
        i.iter().for_each(Counter::start);
        let ret = run_to_return(ctx, addr, ret_addr);
        let cycles = c.map_or(0, |c| c.stop());
        let instrs = i.map_or(0, |i| i.stop());
        let r = &ctx.cpu.regs;
        let f = &ctx.cpu.fpu;
        let mut h = vec![
            ret as u64,
            r.eax as u64,
            r.ebx as u64,
            r.esi as u64,
            r.edi as u64,
            r.ebp as u64,
        ];
        h.extend([r.esp as u64, f.st_top as u64, f.control as u64]);
        h.extend((0..8).map(|k| if k >= f.st_top { f.st[k].to_bits() } else { 0 }));
        h.extend([cycles, instrs]);
        assert_eq!(h.len(), HEADER);
        let mem = &mut ctx.memory.bytes;
        mem[dead_range(esp0)].fill(0);
        if dump.is_empty() {
            h.extend(mem.chunks(CHUNK).map(chunk_hash));
            write_all(fd, h.as_bytes());
        } else {
            write_all(fd, h.as_bytes());
            for &k in dump {
                write_all(fd, &mem[k * CHUNK..((k + 1) * CHUNK).min(mem.len())]);
            }
        }
    })
}

fn words(b: &[u8]) -> Vec<u64> {
    b.chunks_exact(8)
        .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
        .collect()
}

static SAMPLES: AtomicU32 = AtomicU32::new(0);
static FAILED: AtomicU32 = AtomicU32::new(0);

fn difftest(ctx: &mut Context, addr: u32, cfg: &DiffConfig) {
    let saved = ctx.cpu.clone();
    let depth = ctx.depth;
    let lifted = !cfg.both_translated;
    let a = words(&diff_child(ctx, &saved, addr, false, &[]));
    let b = words(&diff_child(ctx, &saved, addr, lifted, &[]));
    let k = SAMPLES.fetch_add(1, Ordering::Relaxed) + 1;
    let calls = CALLS.load(Ordering::Relaxed);
    let stats = |w: &[u64]| format!("{} cycles {} instructions", w[17], w[18]);
    let mut bad = Vec::new();
    if a.len() < HEADER && b.len() < HEADER {
        // Neither child finished (they wait for another thread): no sample.
        SAMPLES.fetch_sub(1, Ordering::Relaxed);
        eprintln!("difftest {addr:#x}: skipped, neither run finished alone (another thread?)");
        return;
    }
    if a.len() != b.len() || a.len() < HEADER {
        bad.push(format!(
            "child failed (reported {} and {} words)",
            a.len(),
            b.len()
        ));
    } else {
        const NAMES: [&str; 9] = [
            "ret",
            "eax",
            "ebx",
            "esi",
            "edi",
            "ebp",
            "esp",
            "x87 top",
            "x87 control",
        ];
        for (j, name) in NAMES.iter().enumerate() {
            if a[j] != b[j] {
                bad.push(format!("{name} {:#x} vs {:#x}", a[j], b[j]));
            }
        }
        for j in 0..8 {
            if a[9 + j] != b[9 + j] {
                let (x, y) = (f64::from_bits(a[9 + j]), f64::from_bits(b[9 + j]));
                bad.push(format!(
                    "x87 st[{j}] {x:e} ({:#x}) vs {y:e} ({:#x})",
                    a[9 + j],
                    b[9 + j]
                ));
            }
        }
        let chunks: Vec<usize> = (HEADER..a.len())
            .filter(|&j| a[j] != b[j])
            .map(|j| j - HEADER)
            .collect();
        if !chunks.is_empty() {
            bad.push(format!("{} memory chunks differ", chunks.len()));
            let dump = &chunks[..chunks.len().min(4)];
            let da = diff_child(ctx, &saved, addr, false, dump);
            let db = diff_child(ctx, &saved, addr, lifted, dump);
            let (ma, mb) = (&da[HEADER * 8..], &db[HEADER * 8..]);
            let mut shown = 0;
            for (n, &c) in dump.iter().enumerate() {
                let base = c * CHUNK;
                let (ca, cb) = (
                    &ma[n * CHUNK..][..CHUNK.min(ma.len() - n * CHUNK)],
                    &mb[n * CHUNK..][..CHUNK.min(mb.len() - n * CHUNK)],
                );
                for off in (0..ca.len().min(cb.len())).step_by(4) {
                    let (x, y) = (&ca[off..off + 4], &cb[off..off + 4]);
                    if x != y && shown < 24 {
                        let (x, y) = (
                            u32::from_le_bytes(x.try_into().unwrap()),
                            u32::from_le_bytes(y.try_into().unwrap()),
                        );
                        bad.push(format!(
                            "  [{:#x}] (esp0{:+#x}) {x:#010x} vs {y:#010x} ({:e} vs {:e} as f32)",
                            base + off,
                            (base + off) as i64 - saved.regs.esp as i64,
                            f32::from_bits(x),
                            f32::from_bits(y)
                        ));
                        shown += 1;
                    }
                }
            }
        }
    }
    let (ra, rb) = (
        a.get(..HEADER).map_or(String::new(), stats),
        b.get(..HEADER).map_or(String::new(), stats),
    );
    if bad.is_empty() {
        eprintln!(
            "difftest {addr:#x} sample {k} (call {calls}, depth {depth}): same; A {ra}, B {rb}"
        );
    } else {
        FAILED.fetch_add(1, Ordering::Relaxed);
        eprintln!(
            "difftest {addr:#x} sample {k} (call {calls}, depth {depth}): MISMATCH; A {ra}, B {rb}"
        );
        for l in &bad {
            eprintln!("  {l}");
        }
    }
    if k >= cfg.samples {
        eprintln!(
            "difftest: {k} samples, {} mismatched",
            FAILED.load(Ordering::Relaxed)
        );
        std::process::exit(0);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::in_own_process;

    /// Issue 2363: a fork that fails leaves the process's other children to whoever waits for
    /// them. in_child used to waitpid(-1) then, reaping a sibling test thread's own-process
    /// child, whose Command::output() then failed with ECHILD. RLIMIT_NPROC makes the fork
    /// fail (EAGAIN: this user runs more than one process); in a process of its own, as the
    /// limit holds for all its threads.
    #[test]
    fn failed_fork_leaves_other_children_alone() {
        in_own_process(
            concat!(module_path!(), "::failed_fork_leaves_other_children_alone"),
            || {
                let mut sibling = std::process::Command::new("sleep")
                    .arg("0.5")
                    .spawn()
                    .unwrap();
                let mut old = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                // SAFETY: plain rlimit calls on this process.
                assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut old) }, 0);
                let low = libc::rlimit {
                    rlim_cur: 1,
                    rlim_max: old.rlim_max,
                };
                assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &low) }, 0);
                let out = super::in_child(|fd| super::write_all(fd, b"ran"));
                assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &old) }, 0);
                // Root (CAP_SYS_RESOURCE) isn't held to the limit: then the fork worked and there
                // is nothing to test.
                if out == b"ran" {
                    eprintln!("fork not limited by RLIMIT_NPROC here (root?): not tested");
                } else {
                    assert!(out.is_empty(), "{out:?}");
                }
                let status = sibling.wait();
                assert!(
                    status.as_ref().is_ok_and(|s| s.success()),
                    "the sibling's wait: {status:?}"
                );
            },
        );
    }
}
