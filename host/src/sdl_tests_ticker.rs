//! The native runtime-interrupt ticker sleeps until an interrupt is due (it used to wake every
//! millisecond, due or not), and a due time moved earlier wakes it.
use super::{Host, MainThread};
use crate::SingleThreader;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// The voluntary context switches (wakeups) of this process's thread named `ticker` so far;
/// None while the thread hasn't started under its name.
fn try_ticker_wakeups() -> Option<u64> {
    for t in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let comm = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
        if comm.trim() == "ticker" {
            let status = std::fs::read_to_string(t.path().join("status")).unwrap();
            let line = status
                .lines()
                .find(|l| l.starts_with("voluntary_ctxt_switches:"))
                .unwrap();
            return Some(line.split(':').nth(1).unwrap().trim().parse().unwrap());
        }
    }
    None
}

fn ticker_wakeups() -> u64 {
    try_ticker_wakeups().expect("no ticker thread")
}

fn ticks() -> u32 {
    unsafe { sdl3_sys::timer::SDL_GetTicks() as u32 }
}

/// Wait (a real sleep) until `req` is 0, at most `secs`.
fn requested(req: &AtomicU32, secs: u64) -> bool {
    let end = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < end {
        if req.load(Ordering::Relaxed) == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

#[test]
fn ticker_sleeps_until_due() {
    static REQ: AtomicU32 = AtomicU32::new(1);
    static DUE: AtomicU32 = AtomicU32::new(0);
    let host = Host {
        main_thread: SingleThreader::new(MainThread {
            headless: true,
            buttons: Default::default(),
        }),
        headless: true,
    };
    host.start_ticker(&REQ, &DUE, 8);
    // On a loaded machine the new thread can take longer than 20 ms to run at all (issue 3399).
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while try_ticker_wakeups().is_none() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(20));
    // Nothing due: no wakeups (polling, ~300 in 300 ms).
    let w = ticker_wakeups();
    std::thread::sleep(Duration::from_millis(300));
    let idle = ticker_wakeups() - w;
    assert!(idle <= 3, "{idle} wakeups in 300 ms with nothing due");
    assert_eq!(REQ.load(Ordering::Relaxed), 1);

    // Due in 20 ms with 8 ms grace: requested, not before 27 ms (whole ms of the host clock).
    let start = ticks();
    crate::set_ticker_due(&DUE, start.wrapping_add(20 + 1));
    assert!(requested(&REQ, 5), "never requested");
    let took = ticks().wrapping_sub(start);
    assert!(took >= 27, "requested after {took} ms");
    crate::set_ticker_due(&DUE, 0);

    // Due in 60 s, then moved to 10 ms from now: the wait for the first ends for the second.
    REQ.store(1, Ordering::Relaxed);
    crate::set_ticker_due(&DUE, ticks().wrapping_add(60_000 + 1));
    std::thread::sleep(Duration::from_millis(20));
    crate::set_ticker_due(&DUE, ticks().wrapping_add(10 + 1));
    assert!(
        requested(&REQ, 30),
        "the earlier due time didn't wake the ticker"
    );
    crate::set_ticker_due(&DUE, 0);
}
