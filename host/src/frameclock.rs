//! The frame clock: how long the thread that shows frames worked on each one (the time since the
//! last frame less the waits counted by `note_wait`), which the web page's telemetry reports as the
//! worker's time per frame (?telemetry). On a device that caps the frame rate this, not fps, is
//! what optimisations save (battery). It runs natively too, so tests can check which blocks count
//! as waits (issue 2641: a threaded program's waits for the winapi lock and for other threads).

thread_local! {
    /// When the last frame ended, and how long this thread has been blocked since (waiting for
    /// the page, for other threads, or sleeping): what's left of the interval is its own work.
    static FRAME_CLOCK: std::cell::Cell<(f64, f64)> = const { std::cell::Cell::new((0.0, 0.0)) };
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
    FRAME_CLOCK.with(|c| {
        let (end, waited) = c.get();
        c.set((end, waited + ms));
    });
}

/// A frame ends: the ms this thread worked on it (time since the last frame, less the waits
/// counted meanwhile); 0 for the first.
pub fn frame_busy_ms() -> f64 {
    let now = now_ms();
    FRAME_CLOCK.with(|c| {
        let (end, waited) = c.get();
        c.set((now, 0.0));
        if end == 0.0 {
            0.0
        } else {
            (now - end - waited).max(0.0)
        }
    })
}
