//! The frame clock: how long the thread that shows frames worked on each one (the time since the
//! last frame less the waits counted by `note_wait`), which the web page's telemetry reports as the
//! worker's time per frame (?telemetry). On a device that caps the frame rate this, not fps, is
//! what optimisations save (battery). It runs natively too, so tests can check which blocks count
//! as waits (issue 2641: a threaded program's waits for the winapi lock and for other threads).

/// One frame's time on the thread that shows it, in ms.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTimes {
    /// Its own work: the time since the last frame, less every counted wait.
    pub work: f64,
    /// Its waits inside the guest program (`waiting_in_guest`: blocked in winapi's wait_until or on
    /// the winapi lock, whatever ended it: another thread, a timeout, a host thread's signal),
    /// which `work` leaves out. `work + guest_wait` is what the worker's time per frame meant
    /// before issue 2641. The page's automatic render scale (web/renderscale.ts) judges by that
    /// sum: a frame the program held up itself, waiting for its own thread or pacing itself with a
    /// timed wait, isn't late because of the GPU, and fewer pixels wouldn't speed it up (issue
    /// 2739). Waits for the page or the GPU (wait_gl, wait_refresh) and sleeps aren't in it.
    pub guest_wait: f64,
}

struct Clock {
    /// When the last frame ended (0: none yet).
    end: f64,
    /// How long this thread has been blocked since, whatever for.
    waited: f64,
    /// The part of `waited` that was inside the guest program.
    guest_wait: f64,
}

thread_local! {
    static FRAME_CLOCK: std::cell::RefCell<Clock> =
        const { std::cell::RefCell::new(Clock { end: 0.0, waited: 0.0, guest_wait: 0.0 }) };
}

/// Milliseconds on a monotonic clock: performance.now() on the web, natively since first use.
pub(crate) fn now_ms() -> f64 {
    #[cfg(target_family = "wasm")]
    {
        crate::wasm::now_ms()
    }
    #[cfg(not(target_family = "wasm"))]
    {
        static ORIGIN: std::sync::LazyLock<std::time::Instant> =
            std::sync::LazyLock::new(std::time::Instant::now);
        ORIGIN.elapsed().as_secs_f64() * 1e3
    }
}

/// Count `ms` of blocking against the current frame.
pub(crate) fn note_wait(ms: f64) {
    FRAME_CLOCK.with_borrow_mut(|c| c.waited += ms);
}

/// Count `ms` of blocking inside the guest program against the current frame.
pub(crate) fn note_guest_wait(ms: f64) {
    FRAME_CLOCK.with_borrow_mut(|c| {
        c.waited += ms;
        c.guest_wait += ms;
    });
}

/// A frame ends: its times (the waits counted since the last one); zeros for the first.
pub fn frame_times() -> FrameTimes {
    let now = now_ms();
    FRAME_CLOCK.with_borrow_mut(|c| {
        let next = Clock {
            end: now,
            waited: 0.0,
            guest_wait: 0.0,
        };
        let last = std::mem::replace(c, next);
        if last.end == 0.0 {
            return FrameTimes::default();
        }
        FrameTimes {
            work: (now - last.end - last.waited).max(0.0),
            guest_wait: last.guest_wait,
        }
    })
}

/// A frame ends: the ms this thread worked on it (`frame_times`' `work`).
pub fn frame_busy_ms() -> f64 {
    frame_times().work
}
