//! Guest threads take turns: one runs at a time, and the running one hands over only when it
//! blocks (Sleep, WaitForSingleObject, a thread's GetMessage) or ends. winapi's state (user32's
//! windows, the heaps) isn't thread-safe; this makes threads behave as on a single CPU that only
//! switches at those calls, and keeps a program like Unreal Tournament, whose launcher draws its
//! splash screen from a second thread, from racing the main thread through user32. (On the web,
//! threads don't start at all.)
//!
//! The program's first thread holds the turn from the start.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

/// Whether some thread holds the turn.
static HELD: Mutex<bool> = Mutex::new(true);
static FREED: Condvar = Condvar::new();
/// Threads started besides the first: without any, nothing needs handing over.
static OTHERS: AtomicU32 = AtomicU32::new(0);

fn acquire() {
    let mut held = HELD.lock().unwrap();
    while *held {
        held = FREED.wait(held).unwrap();
    }
    *held = true;
}

fn release() {
    *HELD.lock().unwrap() = false;
    FREED.notify_one();
}

/// Run `f`, which may block, with the turn handed to the other threads meanwhile.
pub fn blocking<R>(f: impl FnOnce() -> R) -> R {
    if OTHERS.load(Ordering::Relaxed) == 0 {
        return f();
    }
    release();
    let r = f();
    acquire();
    r
}

/// The body of a new thread: it waits for its turn, and hands it over when it ends (also by a
/// panic).
pub fn thread_body(body: impl FnOnce()) {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            OTHERS.fetch_sub(1, Ordering::Relaxed);
            release();
        }
    }
    acquire();
    let _done = Done;
    body();
}

/// Called before a thread starts (so `blocking` hands over from then on), and
/// `thread_failed` if it couldn't.
pub fn thread_created() {
    OTHERS.fetch_add(1, Ordering::Relaxed);
}

pub fn thread_failed() {
    OTHERS.fetch_sub(1, Ordering::Relaxed);
}
