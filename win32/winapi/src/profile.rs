//! THESEUS_PROFILE=<start>:<end>:<file> (Linux native runs): a sampling profiler for when
//! perf isn't available. Between <start> and <end> seconds into the run, a CPU-time timer
//! interrupts the process every 250 us and records the interrupted instruction pointer; at
//! <end> the samples go to <file> as hex addresses relative to the executable's load base,
//! for tools/prof_report.py to attribute to functions.

use std::sync::atomic::{AtomicUsize, Ordering};

const MAX: usize = 1 << 22;
static SAMPLES: [AtomicUsize; MAX] = [const { AtomicUsize::new(0) }; MAX];
static COUNT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn on_sigprof(_: i32, _: *mut libc::siginfo_t, uc: *mut libc::c_void) {
    let uc = unsafe { &*(uc as *const libc::ucontext_t) };
    let ip = uc.uc_mcontext.gregs[libc::REG_RIP as usize] as usize;
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    if n < MAX {
        SAMPLES[n].store(ip, Ordering::Relaxed);
    }
}

fn set_timer(us: i64) {
    let t = libc::timeval { tv_sec: 0, tv_usec: us };
    let it = libc::itimerval { it_interval: t, it_value: t };
    unsafe { libc::setitimer(libc::ITIMER_PROF, &it, std::ptr::null_mut()) };
}

/// The executable's load base, from /proc/self/maps (its first mapping).
fn exe_base() -> usize {
    let exe = std::fs::read_link("/proc/self/exe").unwrap_or_default();
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    maps.lines()
        .find(|l| l.ends_with(&*exe.to_string_lossy()))
        .and_then(|l| usize::from_str_radix(l.split('-').next()?, 16).ok())
        .unwrap_or(0)
}

pub fn start() {
    let Ok(spec) = std::env::var("THESEUS_PROFILE") else { return };
    let mut parts = spec.splitn(3, ':');
    let (Some(Ok(start)), Some(Ok(end)), Some(path)) =
        (parts.next().map(str::parse::<u64>), parts.next().map(str::parse::<u64>), parts.next())
    else {
        log::warn!("THESEUS_PROFILE: expected <start>:<end>:<file>");
        return;
    };
    let path = path.to_string();
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_sigprof as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigaction(libc::SIGPROF, &sa, std::ptr::null_mut());
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(start));
        set_timer(250);
        std::thread::sleep(std::time::Duration::from_secs(end.saturating_sub(start)));
        set_timer(0);
        let n = COUNT.load(Ordering::Relaxed).min(MAX);
        let base = exe_base();
        let mut out = String::new();
        for s in &SAMPLES[..n] {
            out += &format!("{:x}\n", s.load(Ordering::Relaxed).wrapping_sub(base));
        }
        let _ = std::fs::write(&path, out);
        log::info!("THESEUS_PROFILE: {n} samples written to {path}");
    });
}
