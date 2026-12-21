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
//! (`progress`), its polls have come close together (its own time between two polls, not
//! counting what PeekMessage itself runs, at most `gap` for PeekMessage, `clock_gap` for a
//! clock read; a longer stretch is work) for at least
//! `spin`. Other calls in between don't count: Red Alert's loop also asks for the cursor (3
//! times), the keys and its sound buffers' positions. The wait is short, so the program sees
//! what it waits for as soon as it would have spinning: it ends when the next timer callback is
//! due (PeekMessage runs it on its second look), when input arrives (on the web; natively within
//! the wait), or after at most `wait`, the most a program watching the clock sees it late.
//!
//! A program that renders flat out (Deus Ex, Unreal Tournament) shows a frame between any two
//! polls a frame apart, and polls only a few times in a row, far under `spin`: it never waits.
//!
//! What it can't tell from a spin: work in pieces shorter than the gap, with a poll after each
//! and nothing shown or read. Such a loop gets one piece done per wait (e.g. one that counts how
//! many times it can read the clock in a while, to calibrate delay loops). Red Alert's loop takes
//! 2-15 µs natively and in the browser, well under `gap`; the clock's gap is tighter, since a
//! loop that only reads the clock takes well under a microsecond.
//!
//! THESEUS_IDLE=0 turns waiting off; THESEUS_IDLE=<spin>,<gap>,<wait>,<clock_gap> (µs) tunes it.
//! THESEUS_IDLE=clock waits only at clock reads, never at PeekMessage: for a program whose
//! loaders do a few µs of work and then an empty PeekMessage, over and over (the Dark Engine's
//! progress callback pumps messages), which looks like a spin to PeekMessage but reads no clock;
//! its menus, which do spin, watch the clock between frames.
//! THESEUS_IDLE_STATS=1 logs, every second, what the program polled and how long it waited.
//!
//! A yield (Sleep(0), SwitchToThread) that found no other thread to run is a poll too: a loop of
//! them waits for another thread or the clock, and on Windows (Wine: NtYieldExecution's
//! sched_yield) such a loop keeps a core busy when nothing else is runnable. Here, after `spin`
//! of back-to-back yields (at most YIELD_GAP_US apart: a loop that does work between them never
//! waits) with no message waiting, a yield sleeps for YIELD_WAIT_US (or until the next timer
//! callback is due), so a yield returns at most ~0.5 ms late (the sleep plus the host's timer
//! slack) while the core idles. In parallel mode another guest thread may be running beside the
//! loop (gil::yield_now can't tell): it then sees the loop's reaction to it that much late, as
//! with any wait here. Yields have their own streak, and don't wait under THESEUS_IDLE=clock,
//! nor on a host clock too coarse to measure YIELD_GAP_US (Limits::with_step).

use std::cell::{Cell, RefCell};
use std::sync::LazyLock;

/// How long a program polls with nothing else going on before its polls wait (µs).
const SPIN_US: u64 = 500;
/// The longest wait at a yield (Sleep(0), SwitchToThread) in a spinning loop (µs): the most the
/// loop sees what it waits for late.
const YIELD_WAIT_US: u64 = 400;
/// The most of the program's own time between two yields that still counts as one loop (µs): a
/// loop that does real work between yields (20 µs and up) never waits.
const YIELD_GAP_US: u64 = 15;
/// The longest gap from the end of a wait to the next poll that is taken for the wake-up's own
/// cost, not the program's work (µs; see Streak::poll).
const WAKE_GAP_US: u64 = 100;

struct Config {
    on: bool,
    /// Empty PeekMessages wait too (not with THESEUS_IDLE=clock).
    peek_waits: bool,
    stats: bool,
    limits: Limits,
    wait_us: u64,
}

#[derive(Clone, Copy)]
struct Limits {
    spin_us: u64,
    /// For PeekMessage, and for clock reads.
    gap_us: u64,
    clock_gap_us: u64,
    /// Between two yields: a loop of yields that waits for a flag does next to nothing else.
    yield_gap_us: u64,
    /// Yields may wait: the clock is fine enough to tell a yield loop from work (with_step).
    yields_wait: bool,
}

impl Limits {
    /// Fit the gaps to a host clock with a `step` µs step. A coarse clock reads every short gap
    /// between polls as 0 or one step, so a PeekMessage or clock gap of up to two steps isn't
    /// taken for work. A yield gap isn't widened that way: YIELD_GAP_US is what tells a loop
    /// that only yields (0.3-0.5 µs a call measured natively, issue 2328) from one that works
    /// between yields (20 µs and up), and widening it to WebKit's two 20 µs steps would make a
    /// loop with 30 µs of work between Sleep(0)s sleep 400 µs a yield. When two steps don't fit
    /// in YIELD_GAP_US (WebKit's 20 µs; Chrome's 5 µs and native 1 µs do), yields don't wait.
    fn with_step(&mut self, step: u64) {
        self.gap_us = self.gap_us.max(step.saturating_mul(2));
        self.clock_gap_us = self.clock_gap_us.max(step.saturating_mul(2));
        self.yields_wait = step.saturating_mul(2) <= self.yield_gap_us;
    }
}

/// The host clock's step (µs), measured: a browser may reduce performance.now()'s precision,
/// and a coarse clock reads every short gap between polls as 0 or one step. So a gap of up to
/// two steps isn't taken for work.
fn clock_step_us() -> u64 {
    let mut step = u64::MAX;
    for _ in 0..3 {
        let t0 = host::host().real_time_ns();
        let mut t = t0;
        // At most ~10 ms: a clock coarser than that (or stopped) is taken as 10 ms.
        for _ in 0..1_000_000 {
            t = host::host().real_time_ns();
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
        // On the virtual clock (host::vclock) time stands still between waits: every poll
        // would look like a spin.
        on: spec != "0" && !host::vclock::on(),
        peek_waits: spec.trim() != "clock",
        stats: host::env_var("THESEUS_IDLE_STATS").is_some_and(|s| s != "0"),
        limits: Limits {
            spin_us: next(SPIN_US),
            gap_us: next(100),
            clock_gap_us: 0,
            yield_gap_us: YIELD_GAP_US,
            yields_wait: true,
        },
        wait_us: next(1000),
    };
    config.limits.clock_gap_us = next(20);
    let step = clock_step_us();
    config.limits.with_step(step);
    if config.stats {
        log::info!(
            "idle: waiting {}, spin {} us, gap {} us, clock gap {} us (clock step {} us), wait {} us, yields {}",
            if config.on { "on" } else { "off" },
            config.limits.spin_us,
            config.limits.gap_us,
            config.limits.clock_gap_us,
            step,
            config.wait_us,
            if config.limits.yields_wait {
                "wait"
            } else {
                "don't wait (coarse clock)"
            }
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
    /// Sleep(0) or SwitchToThread, which found no other thread to run.
    Yield,
}

/// What a program did that isn't polling.
#[derive(Clone, Copy, PartialEq)]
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
    /// The last poll waited (`last` is when the wait ended).
    waited: bool,
}

impl Streak {
    const NEW: Streak = Streak {
        start: 0,
        last: 0,
        progress: false,
        waited: false,
    };

    /// A poll at `now`, which counts as part of the run if it came at most `gap` after the last.
    /// Returns whether the program has been spinning (it should wait), and the length of the
    /// run this poll ended, if it ended one.
    ///
    /// The first poll after a wait may come up to WAKE_GAP_US late and still continue the run:
    /// the time from a wait's end to the next poll is mostly the wake-up's (a core coming out of
    /// idle, cold caches; 15-30 µs measured natively at a Sleep(0) after its 400 µs sleep, issue
    /// 2328), not the program's work. Such an excused poll doesn't wait, so a loop that went from
    /// waiting to working stops waiting at its next poll (the gap then is its work).
    fn poll(&mut self, now: u64, spin: u64, gap: u64) -> (bool, Option<u64>) {
        let since = now.saturating_sub(self.last);
        let excused = self.waited && since > gap && since <= WAKE_GAP_US.max(gap);
        self.waited = false;
        let ended = self.progress || (since > gap && !excused);
        let run = ended.then(|| self.last.saturating_sub(self.start));
        if ended {
            self.start = now;
            self.progress = false;
        }
        self.last = now;
        (!excused && now.saturating_sub(self.start) >= spin, run)
    }

    /// The poll's wait ended at `now`.
    fn woke(&mut self, now: u64) {
        self.last = now;
        self.waited = true;
    }

    /// A `what` poll's wait ended at `now`. Only a yield's next poll is excused a late wake-up
    /// (woke): a yield loop's gap is a few µs, so a slow wake-up would read as work, while a
    /// clock or PeekMessage gap already allows 20-100 µs. Excusing those too would let a short
    /// busy-wait right after the wait (work, then `while QPC() - t0 < 100 µs`) wait its second
    /// read for up to THESEUS_IDLE's wait, where the run should restart and spin.
    fn after_wait(&mut self, what: Poll, now: u64) {
        match what {
            Poll::Yield => self.woke(now),
            Poll::Peek | Poll::Clock => self.last = now,
        }
    }
}

/// THESEUS_IDLE_STATS counts, per second.
#[derive(Default)]
struct Stats {
    since: u64,
    peeks: u32,
    clocks: u32,
    yields: u32,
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
    /// The thread's run of yields (Sleep(0), SwitchToThread): apart from STREAK's polls.
    static YIELD_STREAK: Cell<Streak> = const { Cell::new(Streak::NEW) };
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
}

#[cfg(test)]
thread_local! {
    /// A test's clock for this thread (host µs), in place of the host's (idle_tests_yield.rs
    /// on_test_clock): now_us reads it, a wait moves it on by the wait's length (sleep_us), and
    /// yields may wait however coarse the host clock read when CONFIG was made (limits). On the
    /// host's clock, a loaded test machine's preemptions decide what waits (issue 2532).
    static TEST_CLOCK: Cell<Option<u64>> = const { Cell::new(None) };
}

fn now_us() -> u64 {
    #[cfg(test)]
    if let Some(now) = TEST_CLOCK.get() {
        return now;
    }
    host::host().time_ns() / 1000
}

/// `config`'s limits; on a test's clock (TEST_CLOCK), those of a fine (1 µs) host clock.
fn limits(config: &Config) -> Limits {
    #[cfg(test)]
    if TEST_CLOCK.get().is_some() {
        let mut l = config.limits;
        l.with_step(1);
        return l;
    }
    config.limits
}

/// A spinning poll's or yield's wait: `wait` µs with the GIL let go. A test's clock
/// (TEST_CLOCK) moves on by as much.
fn sleep_us(wait: u64) {
    crate::gil::blocking(|| host::sleep_or_input(std::time::Duration::from_micros(wait)));
    #[cfg(test)]
    TEST_CLOCK.set(TEST_CLOCK.get().map(|now| now.saturating_add(wait)));
}

/// The program did something besides polling (see the module comment). Not counted from a
/// timer callback, which would run beside the polling thread (Red Alert's mouse timer redraws
/// the cursor 60 times a second while the game spins).
#[inline]
pub fn progress(what: Progress) {
    if crate::hooks::in_timer() {
        return;
    }
    STREAK.with(|s| {
        let mut streak = s.get();
        streak.progress = true;
        s.set(streak);
    });
    note_progress(what);
    if CONFIG.stats {
        STATS.with_borrow_mut(|st| match what {
            Progress::Frame => st.frames += 1,
            Progress::Message => st.messages += 1,
            Progress::Read => st.reads += 1,
        });
    }
}

/// Progress of the program as a whole, for the page's stall check (`main_heartbeat`): frames
/// and file reads of any thread, and messages of threads other than the main one (the main
/// thread's own message loop going round is what has to be told apart from progress).
static PROGRESS_EPOCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The main thread's last wait for an object ran out (it polls for another thread, e.g. a
/// loader's event), and the epoch at its last heartbeat.
static MAIN_POLLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static BEAT_EPOCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

const MAIN_THREAD_ID: u32 = 1;

fn note_progress(what: Progress) {
    if what == Progress::Message && crate::crash::thread_id() == Some(MAIN_THREAD_ID) {
        return;
    }
    PROGRESS_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// A wait for objects by thread `tid` ended: `timed_out` if what it waited for wasn't
/// signalled. The main thread polling this way is waiting for another thread.
pub fn note_wait(tid: u32, timed_out: bool) {
    if tid == MAIN_THREAD_ID {
        MAIN_POLLING.store(timed_out, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A sign of life from the main thread's message loop or sleep (host::heartbeat). While the
/// main thread polls for another thread (its last wait for an object ran out), its own loop
/// going round isn't life: only progress since the last beat (a frame, a file read, another
/// thread's message) is. So a loader thread that hangs behind a pumping main thread reads as
/// a stall instead of a static screen.
/// Whether it beat.
pub fn main_heartbeat() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let epoch = PROGRESS_EPOCH.load(Relaxed);
    if MAIN_POLLING.load(Relaxed) && BEAT_EPOCH.load(Relaxed) == epoch {
        return false;
    }
    BEAT_EPOCH.store(epoch, Relaxed);
    host::heartbeat();
    true
}

fn enabled() -> bool {
    let config = &*CONFIG;
    config.on || config.stats
}

thread_local! {
    /// When the running PeekMessage began (host µs).
    static PEEK_ENTERED: Cell<u64> = const { Cell::new(0) };
}

/// PeekMessage begins: the program's own time since its last poll ends here. What PeekMessage
/// itself does (timer callbacks, mixing sound) isn't the program's time between polls.
#[inline]
pub fn peek_enter() {
    // Not from a timer callback's PeekMessage, inside the program's.
    if enabled() && !crate::hooks::in_timer() {
        PEEK_ENTERED.set(now_us());
    }
}

/// PeekMessage found nothing to do. If the program has been spinning, wait (see the module
/// comment) and return true: PeekMessage then looks again.
pub fn peek() -> bool {
    enabled() && poll(Poll::Peek, PEEK_ENTERED.get(), now_us())
}

/// PeekMessage returns: the program's time to the next poll begins.
#[inline]
pub fn peek_leave() {
    if enabled() && !crate::hooks::in_timer() {
        STREAK.with(|s| {
            let mut streak = s.get();
            streak.last = now_us();
            s.set(streak);
        });
    }
}

/// A clock read (timeGetTime, GetTickCount, QueryPerformanceCounter): the host's time (ns), read
/// after waiting if the program has been spinning.
pub fn clock_ns() -> u64 {
    if host::vclock::on() {
        // A program may wait for the clock to change by reading it (timer calibration): on the
        // virtual clock each read moves it on a little, so the wait ends, as deterministically.
        host::vclock::advance(std::time::Duration::from_nanos(host::vclock::QUERY_NS));
        return host::vclock::now_ns();
    }
    let now = host::host().time_ns();
    if !enabled() {
        return now;
    }
    if poll(Poll::Clock, now / 1000, now / 1000) {
        host::host().time_ns()
    } else {
        now
    }
}

/// A poll that began at `entered` and found nothing to do at `now` (host µs).
fn poll(what: Poll, entered: u64, now: u64) -> bool {
    let config = &*CONFIG;
    // A timer callback runs on the program's thread here: it can't wait for its own tick.
    if crate::hooks::in_timer() {
        return false;
    }
    let mut streak = STREAK.get();
    let gap = entered.saturating_sub(streak.last);
    let l = limits(config);
    let gap_limit = match what {
        Poll::Peek => l.gap_us,
        Poll::Yield => l.yield_gap_us,
        Poll::Clock => l.clock_gap_us,
    };
    let (spinning, ended) = streak.poll(entered, l.spin_us, gap_limit);
    streak.last = now;
    if config.stats {
        record(what, now, gap, ended.unwrap_or(0));
    }
    let mut waited = false;
    if config.on && spinning && (config.peek_waits || !matches!(what, Poll::Peek)) {
        let now_ms = now / 1000;
        let wait = wait_us(
            what,
            now,
            crate::hooks::next_timer_in(now_ms as u32),
            config.wait_us,
        );
        if wait > 0 {
            sleep_us(wait);
            runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
            streak.after_wait(what, now_us());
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

/// How long a spinning poll at `now` (µs) waits: until the next timer callback is due (its ms
/// begins; `due`: ms from now's), at most `wait` (THESEUS_IDLE's), and at a yield at most
/// YIELD_WAIT_US.
fn wait_us(what: Poll, now: u64, due: Option<i32>, wait: u64) -> u64 {
    let cap = match what {
        Poll::Yield => wait.min(YIELD_WAIT_US),
        Poll::Peek | Poll::Clock => wait,
    };
    let now_ms = now.div_euclid(1000);
    match due {
        Some(due) => now_ms
            .saturating_add(due.max(0) as u64)
            .saturating_mul(1000)
            .saturating_sub(now),
        None => cap,
    }
    .min(cap)
}

/// A yield (Sleep(0), SwitchToThread) found no other thread to run. If the program has been
/// yielding back to back (its own streak: at most `yield_gap` between yields, for `spin`), with
/// no message waiting for it, wait (see the module comment) and return true. Yields keep a
/// streak of their own, so they neither make nor break a spin of PeekMessage or clock reads.
pub fn yielded(ctx: &runtime::Context) -> bool {
    let config = &*CONFIG;
    if !enabled() || crate::hooks::in_timer() {
        return false;
    }
    let now = now_us();
    let limits = limits(config);
    let mut streak = YIELD_STREAK.get();
    let gap = now.saturating_sub(streak.last);
    let (spinning, ended) = streak.poll(now, limits.spin_us, limits.yield_gap_us);
    if config.stats {
        record(Poll::Yield, now, gap, ended.unwrap_or(0));
    }
    // Not under THESEUS_IDLE=clock (only clock reads wait there: see the module comment).
    let mut waited = false;
    if config.on && limits.yields_wait && spinning && config.peek_waits && !messages_waiting(ctx) {
        let due = crate::hooks::next_timer_in(now.div_euclid(1000) as u32);
        let wait = wait_us(Poll::Yield, now, due, config.wait_us);
        if wait > 0 {
            // Wine: dlls/ntdll/unix/sync.c NtDelayExecution: a zero timeout is NtYieldExecution
            // (sched_yield), which returns at once when nothing else is runnable.
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "Sleep(0)/SwitchToThread: a loop of yields with nothing else to run sleeps up to \
                 0.5 ms (Wine and Windows return at once and keep the core busy)"
            );
            sleep_us(wait);
            runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
            streak.after_wait(Poll::Yield, now_us());
            waited = true;
            if config.stats {
                STATS.with_borrow_mut(|st| {
                    st.waits = st.waits.saturating_add(1);
                    st.waited_us = st.waited_us.saturating_add(streak.last.saturating_sub(now));
                });
            }
        }
    }
    YIELD_STREAK.set(streak);
    waited
}

/// The main thread has a message or input waiting (user32's queue status): a yield doesn't
/// wait then. Other threads' loops of yields don't read messages.
fn messages_waiting(ctx: &runtime::Context) -> bool {
    const MAIN_THREAD_ID: u32 = 1;
    ctx.thread_id == MAIN_THREAD_ID
        && crate::hooks::queue_bits(ctx).0 & crate::hooks::QS_ALLINPUT != 0
}

fn record(what: Poll, now: u64, gap: u64, ended_us: u64) {
    STATS.with_borrow_mut(|st| {
        match what {
            Poll::Peek => st.peeks += 1,
            Poll::Clock => st.clocks += 1,
            Poll::Yield => st.yields = st.yields.saturating_add(1),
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
            let (timers, dropped) = crate::hooks::take_timer_counts();
            log::info!(
                "idle: {:.2}s: {} empty peeks, {} clock reads, {} empty yields, {} frames, {} messages, {} reads; \
                 waited {} times, {:.1} ms; gaps <10/50/100/250/500/1000/2000/more us {:?}; \
                 longest run {:.1} ms; {} timer callbacks, {} ticks dropped",
                secs,
                st.peeks,
                st.clocks,
                st.yields,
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

/// Tests' diagnostics: with PACE_DIAG=<file>, appends `line` to it (a test run in its own process
/// shows its output only when it fails).
#[cfg(test)]
fn pace_diag(line: &str) {
    use std::io::Write;
    let Some(path) = std::env::var_os("PACE_DIAG") else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(test)]
#[path = "idle_tests_yield.rs"]
mod tests_yield;

#[cfg(test)]
#[path = "idle_tests_streak.rs"]
mod tests_streak;

#[cfg(test)]
mod tests {

    /// The main thread's message loop is a heartbeat, except while it polls for another thread
    /// (its last wait for an object ran out): then only progress elsewhere (a file read, a
    /// frame, another thread's message) is, so a hung loader behind a pumping main thread reads
    /// as a stall. The main thread's own messages aren't progress.
    #[test]
    fn main_heartbeat_needs_progress_while_polling() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::main_heartbeat_needs_progress_while_polling"
            ),
            || {
                let ctx = crate::test_util::context();
                crate::crash::set_context(&ctx);
                assert!(main_heartbeat());
                assert!(
                    main_heartbeat(),
                    "not polling: the loop going round is life"
                );
                note_wait(1, true);
                assert!(!main_heartbeat(), "polling, nothing happened");
                progress(Progress::Message); // the main thread's own message
                assert!(!main_heartbeat());
                progress(Progress::Read); // the loader read a file
                assert!(main_heartbeat());
                assert!(!main_heartbeat());
                note_wait(2, false); // another thread's wait changes nothing
                assert!(!main_heartbeat());
                note_wait(1, false); // what the main thread waited for came
                assert!(main_heartbeat());
            },
        );
    }

    use super::*;

    pub(super) const SPIN: u64 = 500;
    const GAP: u64 = 100;
    const CLOCK_GAP: u64 = 20;

    /// Polls every `every` µs from `from` until `until` (each allowed `gap` after the last), with
    /// progress before the polls at which `progress_at` is true; the time of the first poll that
    /// would wait.
    pub(super) fn first_wait(
        s: &mut Streak,
        from: u64,
        until: u64,
        every: u64,
        gap: u64,
        progress_at: impl Fn(u64) -> bool,
    ) -> Option<u64> {
        let mut t = from;
        while t < until {
            if progress_at(t) {
                s.progress = true;
            }
            if s.poll(t, SPIN, gap).0 {
                return Some(t);
            }
            t += every;
        }
        None
    }

    #[test]
    fn spin_waits_after_spin_us() {
        // Red Alert between game frames: a PeekMessage every 10 µs and nothing else.
        let mut s = Streak::NEW;
        assert_eq!(
            first_wait(&mut s, 1_000_000, 1_100_000, 10, GAP, |_| false),
            Some(1_000_000 + SPIN)
        );
        // A loop on GetTickCount alone.
        let mut s = Streak::NEW;
        assert_eq!(
            first_wait(&mut s, 1_000_000, 1_100_000, 1, CLOCK_GAP, |_| false),
            Some(1_000_000 + SPIN)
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
                assert!(!s.poll(t + i * 5, SPIN, GAP).0);
            }
            t += 2000;
        }
    }

    #[test]
    fn work_between_polls_never_waits() {
        // Loops that do 150 µs pieces of work between PeekMessages, or 30 µs pieces between clock
        // reads, showing nothing.
        let mut s = Streak::NEW;
        assert_eq!(
            first_wait(&mut s, 1_000_000, 2_000_000, 150, GAP, |_| false),
            None
        );
        let mut s = Streak::NEW;
        assert_eq!(
            first_wait(&mut s, 1_000_000, 2_000_000, 30, CLOCK_GAP, |_| false),
            None
        );
    }

    #[test]
    fn progress_restarts_the_run() {
        // A frame every 10 ms between spins: each spin waits after `spin` of its own.
        let mut s = Streak::NEW;
        for frame in 0..100u64 {
            let start = 1_000_000 + frame * 10_000;
            s.progress = true;
            assert_eq!(
                first_wait(&mut s, start, start + 10_000, 10, GAP, |_| false),
                Some(start + SPIN)
            );
        }
    }

    #[test]
    fn coarse_clock_still_spins() {
        // A clock that only moves in 1 ms steps: a spin's polls read 0 or 1000 µs apart, and
        // the gap allows two steps.
        let mut s = Streak::NEW;
        let mut waited_at = None;
        for i in 0..5000u64 {
            let t = 1_000_000 + (i * 20) / 1000 * 1000;
            if s.poll(t, SPIN, 2000).0 {
                waited_at = Some(t);
                break;
            }
        }
        assert_eq!(waited_at, Some(1_001_000));
    }
}
