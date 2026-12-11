//! Audio rings the program closed, kept for its next stream once the page says its player has
//! let go of them (issue 963). A ring is too big to make per stream and leak: a program that
//! opens and closes waveOut per sound or cutscene leaked 256 KB of wasm memory a time. The page
//! may touch a closed ring's counters until its player has stopped, so a ring is reused only
//! after the page's word that it has (a page that never says so: leaked, as before).

use std::sync::Mutex;

pub struct RingPool<T: 'static> {
    closed: Mutex<Vec<&'static T>>,
}

impl<T: 'static> RingPool<T> {
    pub const fn new() -> Self {
        RingPool {
            closed: Mutex::new(Vec::new()),
        }
    }

    /// A ring whose stream was closed: reusable once `released` says so.
    pub fn retire(&self, ring: &'static T) {
        self.closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(ring);
    }

    /// A closed ring the page has let go of (`released`), taken out of the pool.
    pub fn take(&self, released: impl Fn(&T) -> bool) -> Option<&'static T> {
        let mut closed = self.closed.lock().unwrap_or_else(|e| e.into_inner());
        let i = closed.iter().position(|r| released(r))?;
        Some(closed.swap_remove(i))
    }
}

#[cfg(test)]
mod tests {
    use super::RingPool;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn ring() -> &'static AtomicU32 {
        Box::leak(Box::new(AtomicU32::new(0)))
    }

    #[test]
    fn a_ring_is_reused_only_once_released() {
        let pool = RingPool::new();
        let released = |r: &AtomicU32| r.load(Ordering::Acquire) != 0;
        assert!(pool.take(released).is_none(), "nothing closed yet");
        let a = ring();
        pool.retire(a);
        assert!(pool.take(released).is_none(), "closed, still the page's");
        a.store(1, Ordering::Release);
        assert!(
            std::ptr::eq(pool.take(released).unwrap(), a),
            "released: reused"
        );
        assert!(pool.take(released).is_none(), "taken once");
    }

    #[test]
    fn a_released_ring_is_found_behind_unreleased_ones() {
        let pool = RingPool::new();
        let released = |r: &AtomicU32| r.load(Ordering::Acquire) != 0;
        let (a, b) = (ring(), ring());
        pool.retire(a);
        pool.retire(b);
        b.store(1, Ordering::Release);
        assert!(std::ptr::eq(pool.take(released).unwrap(), b));
        assert!(pool.take(released).is_none(), "a is still the page's");
    }
}
