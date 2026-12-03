//! Idle detection: a program that polls for something to do with nothing else going on is
//! busy-waiting, and here it waits instead.
//!
//! Games of this era spin between ticks. Red Alert runs its game at 15 frames per second and,
//! between them, loops on PeekMessage (finding nothing) until its 60 Hz timer has ticked enough
//! times; others watch the clock (timeGetTime, GetTickCount, QueryPerformanceCounter) until the
//! next frame is due. On a PC that costs one core; on a phone or tablet the whole device's
//! battery, heat and then thermal throttling, which takes the speed from the frames that do
//! work, and from audio.
//!
//! A poll (PeekMessage finding no message, a clock read) waits when the program has done
//! nothing but poll for a while: since the last frame it showed, message it got or file it read
//! (`progress`), its polls have come at most `gap` apart (its own time between two polls; a
//! longer stretch is work) for at least `spin`. The wait is short, so the program sees what it
//! waits for as soon as it would have spinning: it ends when the next timer callback is due
//! (PeekMessage runs it on its second look), when input arrives (on the web; natively within
//! the wait), or after at most `wait`, the most a program watching the clock sees it late.
//!
//! A program that renders flat out (Deus Ex, Unreal Tournament) shows a frame between any two
//! polls a frame apart, and polls only a few times in a row, far under `spin`: it never waits.
//!
//! THESEUS_IDLE=0 turns waiting off; THESEUS_IDLE=<spin>,<gap>,<wait> (microseconds) tunes it.
//! THESEUS_IDLE_STATS=1 logs, every second, what the program polled and how long it waited.

use std::cell::{Cell, RefCell};
use std::sync::LazyLock;

struct Config {
    on: bool,
    stats: bool,
    limits: Limits,
    wait_us: u64,
}

#[derive(Clone, Copy)]
struct Limits {
    spin_us: u64,
    gap_us: u64,
}

/// The host clock's step (µs), measured: a browser may reduce performance.now()'s precision,
/// and a coarse clock reads every short gap between polls as 0 or one step. So a gap of up to
/// two steps isn't taken for work.
fn clock_step_us() -> u64 {
    let mut step = u64::MAX;
    for _ in 0..3 {
        let t0 = host::host().time_ns();
        let mut t = t0;
        // At most ~10 ms: a clock coarser than that (or stopped) is taken as 10 ms.
        for _ in 0..1_000_000 {
            t = host::host().time_ns();
            if t != t0 {
                break;
            }
        }
        step = step.min((t - t0).div_ceil(1000));
    }
    step.clamp(1, 10_000)
}

static CONFIG: LazyLock<Config> = LazyLock::new(|| {
    let spec = host::env_var("THESEUS_IDLE").unwrap_or_default();
    let mut v = spec.split(',').map(|s| s.trim().parse::<u64>().ok());
    let mut next = |default| v.next().flatten().unwrap_or(default);
    let mut config = Config {
        on: spec != "0",
        stats: host::env_var("THESEUS_IDLE_STATS").is_some_and(|s| s != "0"),
        limits: Limits {
            spin_us: next(2000),
            gap_us: next(500),
        },
        wait_us: next(1000),
    };
    let step = clock_step_us();
    config.limits.gap_us = config.limits.gap_us.max(2 * step);
    if config.stats {
        log::info!(
            "idle: waiting {}, spin {} us, gap {} us (clock step {} us), wait {} us",
            if config.on { "on" } else { "off" },
            config.limits.spin_us,
            config.limits.gap_us,
            step,
            config.wait_us
        );
    }
    config
});

/// What polled.
#[derive(Clone, Copy)]
pub enum Poll {
    /// PeekMessage, which found no message.
    Peek,
    /// timeGetTime, GetTickCount, QueryPerformanceCounter.
    Clock,
}

/// What a program did that isn't polling.
#[derive(Clone, Copy)]
pub enum Progress {
    /// A frame shown (DirectDraw, GDI, OpenGL).
    Frame,
    /// A message PeekMessage or GetMessage returned.
    Message,
    /// A file read.
    Read,
}

/// A thread's run of polls (host µs).
#[derive(Clone, Copy)]
struct Streak {
    /// When the run began.
    start: u64,
    /// When the last poll returned.
    last: u64,
    /// Something not a poll happened since the last poll.
    progress: bool,
}

impl Streak {
    const NEW: Streak = Streak {
        start: 0,
        last: 0,
        progress: false,
    };

    /// A poll at `now`. Returns whether the program has been spinning (it should wait), and
    /// the length of the run this poll ended, if it ended one.
    fn poll(&mut self, now: u64, limits: Limits) -> (bool, Option<u64>) {
        let gap = now.saturating_sub(self.last);
        let ended = self.progress || gap > limits.gap_us;
        let run = ended.then(|| self.last.saturating_sub(self.start));
        if ended {
            self.start = now;
            self.progress = false;
        }
        self.last = now;
        (now.saturating_sub(self.start) >= limits.spin_us, run)
    }
}

/// THESEUS_IDLE_STATS counts, per second.
#[derive(Default)]
struct Stats {
    since: u64,
    peeks: u32,
    clocks: u32,
    frames: u32,
    messages: u32,
    reads: u32,
    waits: u32,
    waited_us: u64,
    /// Polls by the program's own time since the poll before: <10, <50, <100, <250, <500,
    /// <1000, <2000, >= 2000 µs.
    gaps: [u32; 8],
    /// The longest run of polls (µs) that ended in the second.
    longest_us: u64,
}

thread_local! {
    static STREAK: Cell<Streak> = const { Cell::new(Streak::NEW) };
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
}

fn now_us() -> u64 {
    host::host().time_ns() / 1000
}

/// The program did something besides polling (see the module comment). Not counted from a
/// timer callback, which would run beside the polling thread (Red Alert's mouse timer redraws
/// the cursor 60 times a second while the game spins).
#[inline]
pub fn progress(what: Progress) {
    if crate::winmm::in_timer() {
        return;
    }
    STREAK.with(|s| {
        let mut streak = s.get();
        streak.progress = true;
        s.set(streak);
    });
    if CONFIG.stats {
        STATS.with_borrow_mut(|st| match what {
            Progress::Frame => st.frames += 1,
            Progress::Message => st.messages += 1,
            Progress::Read => st.reads += 1,
        });
    }
}

/// PeekMessage found nothing to do. If the program has been spinning, wait (see the module
/// comment) and return true: PeekMessage then looks again.
pub fn peek() -> bool {
    let config = &*CONFIG;
    if !config.on && !config.stats {
        return false;
    }
    poll(Poll::Peek, now_us())
}

/// A clock read (timeGetTime, GetTickCount, QueryPerformanceCounter): the host's time (ns), read
/// after waiting if the program has been spinning.
pub fn clock_ns() -> u64 {
    let now = host::host().time_ns();
    let config = &*CONFIG;
    if !config.on && !config.stats {
        return now;
    }
    if poll(Poll::Clock, now / 1000) {
        host::host().time_ns()
    } else {
        now
    }
}

fn poll(what: Poll, now: u64) -> bool {
    let config = &*CONFIG;
    // A timer callback runs on the program's thread here: it can't wait for its own tick.
    if crate::winmm::in_timer() {
        return false;
    }
    let mut streak = STREAK.get();
    let gap = now.saturating_sub(streak.last);
    let (spinning, ended) = streak.poll(now, config.limits);
    if config.stats {
        record(what, now, gap, ended.unwrap_or(0));
    }
    let mut waited = false;
    if config.on && spinning {
        // Until the next timer callback is due (its ms begins), at most `wait`.
        let now_ms = now / 1000;
        let wait = match crate::winmm::next_timer_in(now_ms as u32) {
            Some(due) => ((now_ms + due as u64) * 1000).saturating_sub(now),
            None => config.wait_us,
        }
        .min(config.wait_us);
        if wait > 0 {
            crate::gil::blocking(|| host::sleep_or_input(std::time::Duration::from_micros(wait)));
            runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
            streak.last = now_us();
            waited = true;
            if config.stats {
                STATS.with_borrow_mut(|st| {
                    st.waits += 1;
                    st.waited_us += streak.last - now;
                });
            }
        }
    }
    STREAK.set(streak);
    waited
}

fn record(what: Poll, now: u64, gap: u64, ended_us: u64) {
    STATS.with_borrow_mut(|st| {
        match what {
            Poll::Peek => st.peeks += 1,
            Poll::Clock => st.clocks += 1,
        }
        let bucket = [10, 50, 100, 250, 500, 1000, 2000]
            .iter()
            .position(|&b| gap < b)
            .unwrap_or(7);
        st.gaps[bucket] += 1;
        st.longest_us = st.longest_us.max(ended_us);
        if st.since == 0 {
            st.since = now;
        }
        if now - st.since >= 1_000_000 {
            let secs = (now - st.since) as f64 / 1e6;
            let (timers, dropped) = crate::winmm::take_timer_counts();
            log::info!(
                "idle: {:.2}s: {} empty peeks, {} clock reads, {} frames, {} messages, {} reads; \
                 waited {} times, {:.1} ms; gaps <10/50/100/250/500/1000/2000/more us {:?}; \
                 longest run {:.1} ms; {} timer callbacks, {} ticks dropped",
                secs,
                st.peeks,
                st.clocks,
                st.frames,
                st.messages,
                st.reads,
                st.waits,
                st.waited_us as f64 / 1e3,
                st.gaps,
                st.longest_us as f64 / 1e3,
                timers,
                dropped
            );
            *st = Stats {
                since: now,
                ..Stats::default()
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        spin_us: 2000,
        gap_us: 500,
    };

    /// Polls every `every` µs from `from` until `until`, with progress before the polls at
    /// which `progress_at` is true; the time of the first poll that would wait.
    fn first_wait(
        s: &mut Streak,
        from: u64,
        until: u64,
        every: u64,
        progress_at: impl Fn(u64) -> bool,
    ) -> Option<u64> {
        let mut t = from;
        while t < until {
            if progress_at(t) {
                s.progress = true;
            }
            if s.poll(t, LIMITS).0 {
                return Some(t);
            }
            t += every;
        }
        None
    }

    #[test]
    fn spin_waits_after_spin_us() {
        // Red Alert between game frames: a poll every 20 µs and nothing else.
        let mut s = Streak::NEW;
        assert_eq!(
            first_wait(&mut s, 1_000_000, 1_100_000, 20, |_| false),
            Some(1_002_000)
        );
    }

    #[test]
    fn frames_never_wait() {
        // A game rendering flat out: polls in a burst at the end of each 2 ms frame, a present
        // before each burst.
        let mut s = Streak::NEW;
        let mut t = 1_000_000;
        for _ in 0..10_000 {
            s.progress = true;
            for i in 0..4 {
                assert!(!s.poll(t + i * 5, LIMITS).0);
            }
            t += 2000;
        }
    }

    #[test]
    fn work_between_polls_never_waits() {
        // A loop that polls between 600 µs pieces of work, showing nothing.
        let mut s = Streak::NEW;
        assert_eq!(
            first_wait(&mut s, 1_000_000, 2_000_000, 600, |_| false),
            None
        );
    }

    #[test]
    fn progress_restarts_the_run() {
        // A frame every 10 ms between spins: each spin waits after 2 ms of its own.
        let mut s = Streak::NEW;
        for frame in 0..100u64 {
            let start = 1_000_000 + frame * 10_000;
            s.progress = true;
            assert_eq!(
                first_wait(&mut s, start, start + 10_000, 20, |_| false),
                Some(start + 2000)
            );
        }
    }

    #[test]
    fn coarse_clock_still_spins() {
        // A clock that only moves in 1 ms steps: a spin's polls read 0 or 1000 µs apart, and
        // the gap allows two steps.
        let limits = Limits {
            gap_us: 2000,
            ..LIMITS
        };
        let mut s = Streak::NEW;
        let mut waited_at = None;
        for i in 0..5000u64 {
            let t = 1_000_000 + (i * 20) / 1000 * 1000;
            if s.poll(t, limits).0 {
                waited_at = Some(t);
                break;
            }
        }
        assert_eq!(waited_at, Some(1_002_000));
    }
}
