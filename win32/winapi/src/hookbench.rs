//! Benchmark one translated function in the running program (native only).
//!
//! tc TC_HOOK=<hex address> makes the function at that address call runtime::entry_hook on
//! entry; with THESEUS_HOOKBENCH set, `install` points that hook here. THESEUS_HOOKBENCH=
//! <n>,<k>: the n-th call (t<s>,<k>: the first call s seconds after the first hooked call)
//! forks k children one after another; each runs the function twice from that exact state
//! (all of guest memory and the host's own state come along with the fork) and counts its
//! user-space cycles and instructions on the performance cores. The program then prints the
//! medians and exits. Same work every time: no frame loop, GL driver or scheduler noise, and
//! the counters don't depend on clock speed. The function shouldn't need other threads (only
//! the forking thread exists in a child). Living here rather than in runtime, changing it
//! rebuilds only winapi and the program, not the translated crates.

use runtime::Context;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static CALLS: AtomicU32 = AtomicU32::new(0);
static INSIDE: AtomicBool = AtomicBool::new(false);

/// Install the hook if THESEUS_HOOKBENCH is set.
pub fn install() {
    if config().is_some() {
        runtime::set_entry_hook(hook);
    }
}
/// When to run: at the n-th call, or at the first call after some time.
enum When {
    Call(u32),
    After(std::time::Duration),
}

fn config() -> Option<(When, u32)> {
    let v = std::env::var("THESEUS_HOOKBENCH").ok()?;
    let (n, k) = v.split_once(',')?;
    let when = match n.strip_prefix('t') {
        Some(s) => When::After(std::time::Duration::from_secs_f64(s.parse().ok()?)),
        None => When::Call(n.parse().ok()?),
    };
    Some((when, k.parse().ok()?))
}

fn hook(ctx: &mut Context, addr: u32) {
    static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let Some((when, children)) = config() else {
        return;
    };
    if INSIDE.load(Ordering::Relaxed) {
        return;
    }
    let first = *FIRST.get_or_init(std::time::Instant::now);
    let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
    let now = match when {
        When::Call(nth) => n == nth,
        When::After(d) => first.elapsed() >= d,
    };
    if now {
        bench(ctx, addr, children);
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

fn bench(ctx: &mut Context, addr: u32, children: u32) -> ! {
    let saved = ctx.cpu.clone();
    // The function must run to its own ret: from depth 0, so no nested call hands its work to
    // the trampoline (which isn't there) by the depth bound.
    let ret_addr = ctx.memory.read::<u32>(saved.regs.esp);
    ctx.depth = 0;
    let mut incomplete = 0;
    let mut results: Vec<[u64; 4]> = Vec::new();
    for _ in 0..children {
        let mut fds = [0i32; 2];
        unsafe { libc::pipe(fds.as_mut_ptr()) };
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            INSIDE.store(true, Ordering::Relaxed);
            let (cycles, instrs) = (Counter::new(0), Counter::new(1));
            let mut r = [0u64; 4];
            if let (Some(c), Some(i)) = (cycles, instrs) {
                for run in 0..2 {
                    ctx.cpu = saved.clone();
                    c.start();
                    i.start();
                    // As the trampoline does: an address handed back that isn't the return
                    // address (the next chunk of a function split into chunks, a call the depth
                    // bound deferred) is where to continue.
                    let mut ret = ctx.dispatch(addr);
                    for _ in 0..1_000_000 {
                        if ret == ret_addr {
                            break;
                        }
                        ret = ctx.dispatch(ret);
                    }
                    r[run * 2] = c.stop();
                    r[run * 2 + 1] = i.stop();
                    if ret != ret_addr {
                        // Not a measurement: report where it went instead.
                        r = [0, ret as u64, ret_addr as u64, ctx.depth as u64];
                        break;
                    }
                }
            }
            unsafe {
                libc::write(fds[1], r.as_ptr().cast(), 32);
                libc::_exit(0);
            }
        }
        let mut r = [0u64; 4];
        unsafe {
            libc::close(fds[1]);
            libc::read(fds[0], r.as_mut_ptr().cast(), 32);
            libc::close(fds[0]);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
        if r[0] == 0 {
            if incomplete == 0 {
                eprintln!(
                    "hookbench {addr:#x}: returned to {:#x}, not {:#x} (depth {})",
                    r[1], r[2], r[3]
                );
            }
            incomplete += 1;
            r = [0; 4];
        }
        results.push(r);
    }
    // Median, and the spread between the 10th and 90th percentiles.
    let median = |k: usize| {
        let mut v: Vec<u64> = results.iter().map(|r| r[k]).filter(|&x| x != 0).collect();
        v.sort();
        let at = |q: usize| v.get((v.len().max(1) - 1) * q / 100).copied().unwrap_or(0);
        format!("{} [{}..{}]", at(50), at(10), at(90))
    };
    eprintln!(
        "hookbench {addr:#x}: {} runs ({incomplete} didn't return normally); first run {} cycles {} instructions; second run {} cycles {} instructions (medians)",
        results.len(),
        median(0),
        median(1),
        median(2),
        median(3)
    );
    std::process::exit(0);
}
