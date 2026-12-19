//! The Direct3D 9 command stream (cs.rs; deusex-web traces/crender-NOTES.md): order, the drain
//! before a sync command, Unlock-style snapshots, the queue bound, the frame-latency gate, and the
//! flag left off. Behaviour mirrored: DXVK's CS (dxvk_cs.cpp: chunks run in order;
//! `synchronize` waits for all submitted chunks; the queue is bounded) and D3D9's Unlock contract
//! (the application may reuse the locked memory once Unlock returns).

use super::cs::{self, Stream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Commands run in the order they were posted, sync ones included.
#[test]
fn cs_keeps_order() {
    let s = Stream::new(64).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    for i in 0..2000u32 {
        let seen = seen.clone();
        if i % 97 == 0 {
            s.sync(|| seen.lock().unwrap().push(i));
        } else {
            s.post(move || seen.lock().unwrap().push(i));
        }
    }
    assert!(s.drain().is_none());
    let seen = seen.lock().unwrap();
    assert_eq!(*seen, (0..2000).collect::<Vec<_>>());
}

/// A sync command (a Lock reading back) sees every posted command's result, however slow they are.
#[test]
fn cs_sync_drains_first() {
    let s = Stream::new(16).unwrap();
    let drawn = Arc::new(AtomicU32::new(0));
    for _ in 0..10 {
        let drawn = drawn.clone();
        s.post(move || {
            std::thread::sleep(Duration::from_millis(3));
            drawn.fetch_add(1, Ordering::SeqCst);
        });
    }
    // What the "Lock" reads on the render thread, and what the caller sees once sync returns.
    let read = s.sync(|| drawn.load(Ordering::SeqCst));
    assert_eq!(read, 10);
    assert_eq!(drawn.load(Ordering::SeqCst), 10);
}

/// drain() returns only once everything posted before it has run.
#[test]
fn cs_drain_waits() {
    let s = Stream::new(16).unwrap();
    let done = Arc::new(AtomicU32::new(0));
    for _ in 0..5 {
        let done = done.clone();
        s.post(move || {
            std::thread::sleep(Duration::from_millis(5));
            done.fetch_add(1, Ordering::SeqCst);
        });
    }
    s.drain();
    assert_eq!(done.load(Ordering::SeqCst), 5);
}

/// An Unlock's bytes are copied when posted: the game overwrites its buffer right after, and the
/// render thread (the GPU) still gets the old bytes.
#[test]
fn cs_unlock_bytes_are_snapshotted() {
    let s = Stream::new(16).unwrap();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    // Hold the render thread so the job surely runs after the overwrite.
    s.post(move || {
        let _ = go_rx.recv_timeout(Duration::from_secs(10));
    });
    let mut buf = vec![0x11u8; 256];
    buf[7] = 0x77;
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    s.post_copy(&buf, move |b| g.lock().unwrap().extend_from_slice(b));
    buf.fill(0xee);
    go_tx.send(()).unwrap();
    s.drain();
    let got = got.lock().unwrap();
    let mut want = vec![0x11u8; 256];
    want[7] = 0x77;
    assert_eq!(*got, want);
}

/// The queue never holds more than its bound: a poster blocks until the render thread frees a slot.
#[test]
fn cs_queue_depth_is_bounded() {
    let s = Arc::new(Stream::new(4).unwrap());
    let (go_tx, go_rx) = mpsc::channel::<()>();
    s.post(move || {
        let _ = go_rx.recv_timeout(Duration::from_secs(10));
    });
    let posted = Arc::new(AtomicU32::new(0));
    let poster = {
        let (s, posted) = (s.clone(), posted.clone());
        std::thread::spawn(move || {
            for _ in 0..20 {
                s.post(|| {});
                posted.fetch_add(1, Ordering::SeqCst);
            }
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    // The blocker is running (out of the queue): 4 more fit, then the poster waits.
    let n = posted.load(Ordering::SeqCst);
    assert!(
        n <= 4,
        "posted {n} past a bound of 4 while the render thread was busy"
    );
    go_tx.send(()).unwrap();
    poster.join().unwrap();
    s.drain();
    assert_eq!(posted.load(Ordering::SeqCst), 20);
    assert!(s.max_depth() <= 4, "max depth {}", s.max_depth());
}

/// Present waits while more than `frames` presents are queued (maximum frame latency).
#[test]
fn cs_present_paces_frames() {
    let s = Arc::new(Stream::new(64).unwrap());
    let (go_tx, go_rx) = mpsc::channel::<()>();
    s.post(move || {
        let _ = go_rx.recv_timeout(Duration::from_secs(10));
    });
    // One frame in flight is allowed: the first Present returns at once.
    s.present(1, || {});
    let second = Arc::new(AtomicBool::new(false));
    let t = {
        let (s, second) = (s.clone(), second.clone());
        std::thread::spawn(move || {
            s.present(1, || {});
            second.store(true, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !second.load(Ordering::SeqCst),
        "a second frame went ahead while one was still queued"
    );
    go_tx.send(()).unwrap();
    t.join().unwrap();
    assert!(second.load(Ordering::SeqCst));
}

/// A panic in a sync command carries on in its caller, as it did running there; a posted one is
/// reported at the next drain and the stream keeps running.
#[test]
fn cs_panics_are_reported() {
    let s = Stream::new(8).unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        s.sync(|| -> u32 { std::panic::panic_any("sync boom") })
    }));
    assert!(r.is_err());
    s.post(|| std::panic::panic_any("posted boom"));
    assert_eq!(s.drain().as_deref(), Some("posted boom"));
    assert_eq!(s.sync(|| 5), 5);
}

/// A sync command runs on the render thread, not the caller's.
#[test]
fn cs_sync_runs_on_render_thread() {
    let s = Stream::new(8).unwrap();
    assert!(!cs::on_render_thread());
    assert!(s.sync(cs::on_render_thread));
    let here = std::thread::current().id();
    assert_ne!(s.sync(|| std::thread::current().id()), here);
}

/// Flag off (THESEUS_D3D9_CS unset in the test runs): no render thread, and the backend's calls
/// run right on the calling thread, exactly as before.
#[test]
fn cs_flag_off_runs_inline() {
    if host::env_var("THESEUS_D3D9_CS").as_deref() == Some("1") {
        return; // (the flag-on rerun of the d3d9 suites: not this test's case)
    }
    assert!(!cs::on());
    let here = std::thread::current().id();
    assert_eq!(cs::sync(|| std::thread::current().id()), here);
    assert!(!cs::sync(cs::on_render_thread));
}
