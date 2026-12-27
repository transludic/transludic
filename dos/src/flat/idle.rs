//! Idle detection for DOS programs (issue 1867): a program that polls for something to do with
//! nothing else going on is busy-waiting, and here it waits instead.
//!
//! The model and its parameters are win32/winapi/src/idle.rs's (read its header): a poll waits
//! when the program has done nothing but poll for a while: since the last frame it finished,
//! file it read, key it got or port it wrote (`progress`), its polls have come close together
//! (its own time between two polls at most `gap`; a longer stretch is work) for at least `spin`.
//! The wait ends when the next timer interrupt is due (the PIT's channel 0, if the PIC lets it
//! through), when input arrives (on the web; natively within the wait), or after at most `wait`.
//! The interrupts that came due are delivered after it, as at any other poll.
//!
//! A DOS program's polls (RBIL, the IBM VGA and 8253 references):
//! - int 16h 01h/11h finding no key; int 33h 0003h (position and buttons);
//! - the VGA's input status (3DAh): a wait here also ends when the retrace bit next changes;
//! - the PIT's counters (40h-42h; a latch command to 43h is part of the poll, not progress);
//! - int 28h (DOS idle) and int 2Fh 1680h (release the time slice): the program says it is idle,
//!   so these wait at once.
//!
//! The time interrupt handlers and the host's work (input, presenting, audio) take between two
//! polls is not the program's own (deliver_pending: `exclude`): SCUMM's timer handler plays its
//! music there while the main loop polls. A program that waits on the BIOS tick count at
//! 0040:006Ch reads memory, which can't be seen from here; it polls something else as well, or
//! spins (issue 1867). Nor do reads of the time (int 1Ah 00h, int 21h 2Ch) wait: I Have No
//! Mouth's start-up times a loop by int 21h 2Ch, and with those reads waiting it skipped its
//! palette fades (a speed calibration that came out slow).
//!
//! Clock polls (3DAh, the PIT's counters) are what a speed calibration counts: reads of the
//! retrace bit per frame, or of a counter per tick. A wait there shrinks the count, and the
//! program takes the machine for a slow one. So for CALIBRATION after the program's first clock
//! poll, and after each mode set (int 10h 00h: a game's setup or level start), they don't
//! wait. A 3DAh poll can also wait on bit 0 (display disabled: every scan line's blanking),
//! which changes far sooner than the retrace bit the wait knows: a program counting scan lines
//! from the retrace's end (a raster effect's wait for line N) would sleep at each line. So 3DAh
//! polls don't wait until the reads have reported LINES scan lines (blanking pulses) since the
//! retrace ended: a count of lines that short is done by then, and a program still polling
//! waits for the next retrace. Every program that polls 3DAh for the retrace pays for those
//! reads each frame (I Have No Mouth: CPU 32% with a whole 480-line frame's worth, 24% with
//! 120 lines, 22% with none), so LINES covers a split near the top of the screen (a status bar
//! or a copper bar's start), not a whole frame; a longer count sleeps through to the retrace.
//!
//! A loop that reads only memory (issue 1867: Fate of Atlantis and Sam & Max wait on a variable
//! their timer handler counts) is found another way, as a cycle (`memory_spin`): between two
//! checks of the real-mode run loop the program did no I/O (port, BIOS or DOS call), and it
//! came back to the same block with the same registers, flags and memory. Nothing but an
//! interrupt can change what it does next, so it waits for one, as `sti; hlt` does: the same
//! wait as `halt`. A loop that counts in memory (a delay loop) changes memory and runs on.
//!
//! Never while interrupts are off (nothing would end the wait), inside an interrupt handler
//! (in_irq; the mouse handler runs inside deliver_pending), or during a frame's wait (pace.rs).
//!
//! THESEUS_DOS_POLL_IDLE=0 turns waiting off; THESEUS_DOS_POLL_IDLE=<spin>,<gap>,<wait>,
//! <clock_gap> (µs) tunes it. THESEUS_DOS_STATS=1 counts the waits (iwaits, iwait_us).

use std::cell::Cell;
use std::sync::LazyLock;
use std::time::Duration;

use runtime::Context;

use super::state;
use super::stats::{self, Stat};

/// What polled.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Poll {
    /// int 16h 01h/11h finding no key.
    Key,
    /// int 33h 0003h.
    Mouse,
    /// Port 3DAh (3BAh).
    Retrace,
    /// The PIT's counters.
    Pit,
    /// int 28h, int 2Fh 1680h.
    Yield,
}

struct Config {
    on: bool,
    spin_us: u64,
    gap_us: u64,
    clock_gap_us: u64,
    wait_us: u64,
}

/// The host clock's step (µs): a coarse clock (a browser's performance.now()) reads a short gap
/// between polls as 0 or one step, so a gap of up to two steps isn't taken for work (as idle.rs).
fn clock_step_us() -> u64 {
    let mut step = u64::MAX;
    for _ in 0..3 {
        let t0 = host::host().real_time_ns();
        let mut t = t0;
        for _ in 0..1_000_000 {
            t = host::host().real_time_ns();
            if t != t0 {
                break;
            }
        }
        step = step.min(t.saturating_sub(t0).div_ceil(1000));
    }
    step.clamp(1, 10_000)
}

static CONFIG: LazyLock<Config> = LazyLock::new(|| {
    let spec = host::env_var("THESEUS_DOS_POLL_IDLE").unwrap_or_default();
    let mut v = spec.split(',').map(|s| s.trim().parse::<u64>().ok());
    let mut next = |default| v.next().flatten().unwrap_or(default);
    // idle.rs's defaults: spin 500 µs, gap 100 µs, wait 1 ms, clock gap 20 µs.
    let (spin_us, gap_us, wait_us, clock_gap_us) = (next(500), next(100), next(1000), next(20));
    // On the virtual clock time stands still between waits: every poll would look like a spin.
    let on = spec.trim() != "0" && !host::vclock::on();
    let step = if on { clock_step_us() } else { 1 };
    Config {
        on,
        spin_us,
        gap_us: gap_us.max(step.saturating_mul(2)),
        clock_gap_us: clock_gap_us.max(step.saturating_mul(2)),
        wait_us,
    }
});

/// After the first clock poll and after a mode set: how long clock polls (3DAh, the PIT's
/// counters) don't wait (host µs; see the top).
const CALIBRATION: u64 = 2_000_000;

/// The scan lines (bit 0 pulses, hw.rs Retrace::status) 3DAh reads report after the retrace
/// ends before a 3DAh poll may wait (see the top).
const LINES: u32 = 120;

/// The program's run of polls (host µs).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Streak {
    /// When the run began.
    start: u64,
    /// When the last poll returned.
    last: u64,
    /// Something not a poll happened since the last poll.
    progress: bool,
    /// `EXCLUDED` at the last poll.
    excluded: u64,
}

impl Streak {
    /// A poll at `now` (host µs), `excluded` the time not the program's own so far: part of the
    /// run if the program's own time since the last poll is at most `gap`. Whether the program
    /// has been spinning for `spin`.
    fn poll(&mut self, now: u64, excluded: u64, spin: u64, gap: u64) -> bool {
        let own = now
            .saturating_sub(self.last)
            .saturating_sub(excluded.saturating_sub(self.excluded));
        if self.progress || own > gap {
            self.start = now;
            self.progress = false;
        }
        self.last = now;
        self.excluded = excluded;
        now.saturating_sub(self.start) >= spin
    }
}

thread_local! {
    static STREAK: Cell<Streak> = const { Cell::new(Streak { start: 0, last: 0, progress: false, excluded: 0 }) };
    /// Host µs spent delivering interrupts and doing the host's work (deliver_pending).
    static EXCLUDED: Cell<u64> = const { Cell::new(0) };
    /// Waits so far (tests).
    static WAITS: Cell<u32> = const { Cell::new(0) };
    /// Until when (host µs) clock polls don't wait; 0 before the first.
    static CALIBRATING_UNTIL: Cell<u64> = const { Cell::new(0) };
    /// The retrace bit (3DAh bit 3) the last read returned.
    static RETRACE_BIT: Cell<u8> = const { Cell::new(0) };
    /// Scan-line pulses 3DAh reads reported since the retrace last ended.
    static LINES_SEEN: Cell<u32> = const { Cell::new(LINES) };
}

/// A mode set (int 10h 00h): clock polls don't wait for a while (a calibration may follow).
pub fn mode_set() {
    CALIBRATING_UNTIL.set(now_us().saturating_add(CALIBRATION));
}

/// The calibration window ends now (svc_tests).
#[cfg(test)]
pub fn end_calibration() {
    CALIBRATING_UNTIL.set(1);
}

/// A 3DAh read returned `v`: count the scan lines reported since the retrace ended (see the
/// top).
// provenance: clean IBM VGA Technical Reference (Input Status Register One: bit 3 vertical
// retrace, bit 0 display disabled)
#[inline]
pub fn retrace_read(v: u8) {
    if RETRACE_BIT.replace(v & 8) != 0 && v & 8 == 0 {
        LINES_SEEN.set(0);
    } else if v == 0x01 {
        LINES_SEEN.set(LINES_SEEN.get().saturating_add(1));
    }
}

/// Waits since the last reset, the streak left as it is (svc_tests).
#[cfg(test)]
pub fn waits() -> u32 {
    WAITS.get()
}

/// Waits since the last reset, and a fresh streak (svc_tests).
#[cfg(test)]
pub fn take_waits() -> u32 {
    STREAK.set(Streak::default());
    WAITS.replace(0)
}

fn now_us() -> u64 {
    clock_ns().checked_div(1000).unwrap_or(0)
}

#[cfg(test)]
thread_local! {
    /// The svc tests' clock (host ns), when one is set: see `clock_ns`.
    static TEST_CLOCK: Cell<Option<u64>> = const { Cell::new(None) };
    /// The PIT runs on the test clock too (see `pit_clock_ns`).
    static PIT_ON_TEST_CLOCK: Cell<bool> = const { Cell::new(false) };
}

/// The clock idle detection, its waits and the retrace (hw.rs vga_status) read: the host's.
/// svc_tests set their own (`set_test_clock`) so that what they assert doesn't depend on how
/// fast the machine runs them (issue 1939: under coverage instrumentation and load, host
/// preemptions between polls broke every spin into short runs, and a 30 ms spin never waited).
/// The PIT keeps the host's clock (`pit_clock_ns`) unless a test moves it onto this one.
#[inline]
pub fn clock_ns() -> u64 {
    #[cfg(test)]
    if let Some(t) = TEST_CLOCK.get() {
        return t;
    }
    host::host().time_ns()
}

/// Sleep `ns` on `clock_ns`'s clock: the host's, or the test clock moves on by `ns`.
fn sleep_ns(ns: u64) {
    #[cfg(test)]
    if let Some(t) = TEST_CLOCK.get() {
        TEST_CLOCK.set(Some(t.saturating_add(ns)));
        return;
    }
    host::sleep_or_input(Duration::from_nanos(ns));
}

/// The PIT (hw.rs pit_now) normally runs on the host clock. The pace and input polling
/// tests put it on the same clock as the waits that deliver the ticks (issues 1941, 1939).
#[inline]
pub fn pit_clock_ns() -> u64 {
    #[cfg(test)]
    if PIT_ON_TEST_CLOCK.get()
        && let Some(t) = TEST_CLOCK.get()
    {
        return t;
    }
    host::host().time_ns()
}

/// Ns until the PIT's next tick on the PIT's clock (`pit_clock_ns`), if IRQ 0 is unmasked.
fn ns_to_tick() -> Option<u64> {
    let tick = state().hw.next_tick_ns()?;
    Some(tick.saturating_sub(pit_clock_ns()))
}

/// Run `clock_ns` from `ns` (host ns), or the host's clock again (None) (svc_tests).
#[cfg(test)]
pub fn set_test_clock(ns: Option<u64>) {
    TEST_CLOCK.set(ns);
}

/// Run the PIT on the test clock too (true), or on the host's.
#[cfg(test)]
pub fn set_pit_on_test_clock(on: bool) {
    PIT_ON_TEST_CLOCK.set(on);
}

/// Whether a test clock is set (`set_test_clock`).
#[cfg(test)]
pub fn test_clock_on() -> bool {
    TEST_CLOCK.get().is_some()
}

/// Move the test clock on by `ns` (svc_tests: a poll's own time).
#[cfg(test)]
pub fn advance_test_clock(ns: u64) {
    if let Some(t) = TEST_CLOCK.get() {
        TEST_CLOCK.set(Some(t.saturating_add(ns)));
    }
}

#[cfg(test)]
thread_local! {
    /// The test display: its first refresh and its period, ns of the test clock.
    static TEST_DISPLAY: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

/// Showing a frame waits for the next refresh of a display with this (first refresh, period),
/// in ns of the test clock (svc_tests); None: it doesn't wait.
#[cfg(test)]
pub fn set_test_display(refresh: Option<(u64, u64)>) {
    TEST_DISPLAY.set(refresh);
}

/// A frame shown (vga.rs show): the test clock moves on to the test display's next refresh.
#[cfg(test)]
pub fn display_refresh() {
    let (Some((first, period)), Some(now)) = (TEST_DISPLAY.get(), TEST_CLOCK.get()) else {
        return;
    };
    advance_test_clock(period - now.saturating_sub(first) % period);
}

/// The program did something besides polling: a frame, a file read, a key, a port write.
#[inline]
pub fn progress() {
    STREAK.with(|s| {
        let mut streak = s.get();
        streak.progress = true;
        s.set(streak);
    });
}

/// Time (host ns) that wasn't the program's own between two polls (deliver_pending).
#[inline]
pub fn exclude(ns: u64) {
    EXCLUDED.set(
        EXCLUDED
            .get()
            .saturating_add(ns.checked_div(1000).unwrap_or(0)),
    );
}

/// A port write: progress, except a PIT latch command (part of a counter poll).
// provenance: clean Intel 8253/8254 datasheet (control word: RW bits 00 = counter latch)
#[inline]
pub fn port_written(port: u16, v: u8) {
    if !(port == 0x43 && v & 0x30 == 0) {
        progress();
    }
}

/// int 21h: file reads, writes and seeks are progress (DOS's console and clock calls are not).
#[inline]
pub fn dos_call(ah: u8) {
    if matches!(ah, 0x3d | 0x3e | 0x3f | 0x40 | 0x42) {
        progress();
    }
}

/// Whether a wait here could end: interrupts on, not in a handler or a frame's wait.
fn can_wait(ctx: &Context) -> bool {
    if !runtime::dos::interrupts_enabled() || super::delivering() || super::pace::waiting() {
        return false;
    }
    // Interpreted real-mode code (DPMI 0300h-0302h) keeps its IF in its own flags.
    if super::dpmi::in_real_code() && ctx.cpu.real_mode && ctx.cpu.flags.bits() & 0x200 == 0 {
        return false;
    }
    !state().in_irq
}

/// The program polled `what` and found nothing to do. If it has been spinning (or yields), wait
/// for the next interrupt or input (see the top), then deliver what came due.
pub fn poll(ctx: &mut Context, what: Poll) {
    let config = &*CONFIG;
    if !config.on || !can_wait(ctx) {
        return;
    }
    let now = now_us();
    let gap = match what {
        Poll::Key | Poll::Mouse | Poll::Yield => config.gap_us,
        Poll::Retrace | Poll::Pit => {
            let until = CALIBRATING_UNTIL.get();
            if until == 0 {
                CALIBRATING_UNTIL.set(now.saturating_add(CALIBRATION).max(1));
                return;
            }
            if now < until || (what == Poll::Retrace && LINES_SEEN.get() < LINES) {
                return;
            }
            config.clock_gap_us
        }
    };
    let mut streak = STREAK.get();
    let spinning = streak.poll(now, EXCLUDED.get(), config.spin_us, gap);
    STREAK.set(streak);
    if spinning || what == Poll::Yield {
        wait(ctx, what);
    }
}

fn wait(ctx: &mut Context, what: Poll) {
    // What is already due first: the wait is for the interrupt after it.
    super::deliver_pending(ctx);
    let now = clock_ns();
    let mut ns = CONFIG.wait_us.saturating_mul(1000);
    if let Some(tick) = ns_to_tick() {
        ns = ns.min(tick);
    }
    if what == Poll::Retrace {
        ns = ns.min(super::hw::retrace_change_in(now));
    }
    if ns == 0 {
        return;
    }
    sleep_ns(ns);
    runtime::tsc_resync();
    let waited = clock_ns().saturating_sub(now);
    // Input that ended the wait early is read now, not at poll_host's next 4 ms.
    if waited < ns {
        super::hw::poll_soon();
    }
    super::deliver_pending(ctx);
    let end = now_us();
    STREAK.with(|s| {
        let mut streak = s.get();
        streak.last = end;
        streak.excluded = EXCLUDED.get();
        s.set(streak);
    });
    WAITS.set(WAITS.get().saturating_add(1));
    stats::count(Stat::IdleWaits);
    stats::add(
        Stat::IdleUs,
        waited
            .checked_div(1000)
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32,
    );
}

/// I/O by the program (a port read or write, a BIOS or DOS call): not a memory spin.
#[inline]
pub fn io() {
    IO.set(IO.get().wrapping_add(1));
}

/// The longest loop `memory_spin` looks for, in blocks.
const SPIN_CYCLE: u32 = 64;
/// The most run-loop checks skipped after a loop that changed memory (a delay loop).
const SPIN_BACKOFF_MAX: u32 = 256;

/// `memory_spin`'s state across the run loop's checks.
#[derive(Clone, Copy, Default)]
struct Spin {
    /// `IO` at the last check.
    io: u32,
    /// Checks still to skip, and the next skip after a loop that changed memory.
    skip: u32,
    backoff: u32,
}

thread_local! {
    static IO: Cell<u32> = const { Cell::new(0) };
    static SPIN: Cell<Spin> = const { Cell::new(Spin { io: 0, skip: 0, backoff: 0 }) };
    /// Memory at a cycle's start (`memory_spin`), kept to save an allocation per check.
    static SNAPSHOT: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What a cycle comes back to: the block about to run, the registers, the flags and IF, and
/// the x87 state (a loop computing on the FPU alone, `fadd; fnstsw ax; sahf; jb`, moves on
/// with every other register unchanged).
#[derive(PartialEq, Eq, Clone, Copy)]
struct Head([u32; 20], Fpu);

/// The x87 registers (their bits: a NaN compares equal to itself), stack top, condition codes
/// and control word.
#[derive(PartialEq, Eq, Clone, Copy)]
struct Fpu([u64; 8], usize, u16, u16);

impl Head {
    fn of(ctx: &Context, f: runtime::Cont) -> Head {
        let r = &ctx.cpu.regs;
        let x = &ctx.cpu.fpu;
        let cont = f.0 as usize as u64;
        let fpu = Fpu(x.st.map(f64::to_bits), x.st_top, x.cc, x.control);
        Head(
            [
                cont as u32,
                (cont >> 32) as u32,
                f.1,
                r.eax,
                r.ecx,
                r.edx,
                r.ebx,
                r.esi,
                r.edi,
                r.esp,
                r.ebp,
                u32::from(r.cs),
                u32::from(r.ds),
                u32::from(r.es),
                u32::from(r.fs),
                u32::from(r.gs),
                u32::from(r.ss),
                r.fs_base,
                ctx.cpu.flags.bits(),
                u32::from(runtime::dos::interrupts_enabled()),
            ],
            fpu,
        )
    }
}

/// The real-mode run loop's check (every few thousand blocks, before deliver_pending), with
/// `f` the block about to run: if the program has done no I/O since the last check and runs a
/// cycle of at most SPIN_CYCLE blocks that comes back to the same state (registers, flags,
/// memory), it waits for the next interrupt (`halt`). The cycle's blocks run here (`f` moves
/// on), as the run loop would have run them.
pub fn memory_spin(ctx: &mut Context, f: &mut runtime::Cont) {
    // Real mode's memory is small enough to compare (1 MB + 64 KB); a flat program's isn't.
    if !CONFIG.on || !ctx.cpu.real_mode {
        return;
    }
    let io = IO.get();
    let mut spin = SPIN.get();
    let quiet = spin.io == io;
    spin.io = io;
    if !quiet {
        spin.backoff = 0;
        spin.skip = 0;
    } else if spin.skip > 0 {
        spin.skip = spin.skip.saturating_sub(1);
    }
    let look = quiet && spin.skip == 0 && can_wait(ctx);
    SPIN.set(spin);
    if !look {
        return;
    }
    // The cycle's length: the first return to the same registers (cheap; most loops that do
    // work move a pointer or a count and never come back).
    let head = Head::of(ctx, *f);
    let mut len = 0;
    for n in 1..=SPIN_CYCLE {
        ctx.cont_pc = f.1;
        *f = f.0(ctx);
        if IO.get() != io {
            return;
        }
        if Head::of(ctx, *f) == head {
            len = n;
            break;
        }
    }
    if len == 0 {
        return;
    }
    // Once more, with the memory compared: a loop counting in memory comes back to the same
    // registers too.
    let same = SNAPSHOT.with_borrow_mut(|snap| {
        let mem = &ctx.memory[0..];
        snap.clear();
        snap.extend_from_slice(mem);
        for _ in 0..len {
            ctx.cont_pc = f.1;
            *f = f.0(ctx);
            if IO.get() != io {
                return false;
            }
        }
        IO.get() == io && Head::of(ctx, *f) == head && ctx.memory[0..] == snap[..]
    });
    if !same {
        let mut spin = SPIN.get();
        spin.backoff = spin.backoff.saturating_mul(2).clamp(1, SPIN_BACKOFF_MAX);
        spin.skip = spin.backoff;
        SPIN.set(spin);
        return;
    }
    stats::count(Stat::Spins);
    WAITS.set(WAITS.get().saturating_add(1));
    // Where (once per loop): the head block's linear address, from the program's block table.
    let at = if f.1 != 0 {
        f.1
    } else {
        ctx.blocks
            .iter()
            .find(|(_, g)| *g as usize == f.0 as usize)
            .map_or(0, |(a, _)| a)
    };
    super::info_once(format!(
        "dos idle: memory spin at {:05x} ({len} blocks, cs={:04x}): waits for interrupts",
        at, ctx.cpu.regs.cs
    ));
    halt(ctx);
}

/// HLT with interrupts on (runtime::dos::halt; issue 1718): wait until an interrupt has been
/// delivered, at most a default BIOS tick (55 ms: with every IRQ masked nothing would come,
/// and the program's `sti; hlt` loop looks again). Where no interrupt can be delivered (the
/// protected-mode IF clear, inside a handler, a reflected IRQ's real-mode code) the wait could
/// only time out: HLT goes on at once. Not even the host's poll (poll_host) runs here: it ends
/// in the program's mouse handler, which mustn't run with IF clear or inside another handler.
pub fn halt(ctx: &mut Context) {
    if !can_wait(ctx) {
        return;
    }
    let before = super::irqs_delivered();
    let start = clock_ns();
    loop {
        super::deliver_pending(ctx);
        let now = clock_ns();
        if super::irqs_delivered() != before || now.saturating_sub(start) >= 55_000_000 {
            return;
        }
        let mut ns = 1_000_000;
        if let Some(tick) = ns_to_tick() {
            ns = ns.min(tick);
        }
        sleep_ns(ns.max(50_000));
        super::hw::poll_soon();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streak_spins_after_close_polls() {
        let mut s = Streak::default();
        assert!(!s.poll(1000, 0, 500, 100));
        assert!(!s.poll(1050, 0, 500, 100));
        let mut t = 1050;
        while t < 1500 {
            t += 50;
            s.poll(t, 0, 500, 100);
        }
        assert!(s.poll(t + 50, 0, 500, 100));
    }

    #[test]
    fn streak_work_or_progress_restarts() {
        let mut s = Streak::default();
        for t in (0..=600).step_by(50) {
            s.poll(t, 0, 500, 100);
        }
        assert!(s.poll(650, 0, 500, 100));
        // 200 µs of the program's own work between two polls: not a spin.
        assert!(!s.poll(850, 0, 500, 100));
        // ... unless it was an interrupt handler's (excluded).
        let mut s = Streak::default();
        for t in (0..=600).step_by(50) {
            s.poll(t, 0, 500, 100);
        }
        assert!(s.poll(850, 180, 500, 100));
        s.progress = true;
        assert!(!s.poll(860, 180, 500, 100));
    }

    #[test]
    fn pit_latch_is_not_progress() {
        STREAK.set(Streak::default());
        port_written(0x43, 0x00);
        port_written(0x43, 0x40);
        assert!(!STREAK.get().progress);
        port_written(0x43, 0x36);
        assert!(STREAK.get().progress);
        STREAK.set(Streak::default());
        port_written(0x3c9, 0x3f);
        assert!(STREAK.get().progress);
    }

    #[test]
    fn scan_lines_count_from_the_retrace_end() {
        retrace_read(0x09);
        retrace_read(0x00);
        assert_eq!(LINES_SEEN.get(), 0, "the retrace ended");
        retrace_read(0x01);
        retrace_read(0x00);
        retrace_read(0x01);
        assert_eq!(LINES_SEEN.get(), 2);
        retrace_read(0x09);
        assert_eq!(LINES_SEEN.get(), 2, "the retrace began: no line");
        retrace_read(0x00);
        assert_eq!(LINES_SEEN.get(), 0);
    }
}
