use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

use crate::winmm::state;

/// A timeSetEvent timer.
///
/// Timers run on the program's own thread, at points where it is between tasks (see
/// `run_timers`), rather than on a timer thread of their own as on Windows. The web has no
/// threads for them, and natively winapi's locks (critical sections, mutexes) are no-ops that
/// would let a timer thread race the program.
pub struct Timer {
    id: u32,
    period: u32,
    next: u32,
    periodic: bool,
    callback: u32,
    user_data: u32,
    /// The callback services a DirectSound buffer (it asked for a play position): the mixer
    /// runs it before each chunk it mixes, see `run_audio_timers`.
    audio: bool,
}

#[win32_derive::dllexport]
pub fn timeGetTime(_ctx: &mut Context) -> u32 {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    (crate::idle::clock_ns() / 1_000_000) as u32 // host().time(), unless the program spins on it
}

const TIMERR_NOERROR: u32 = 0;
const MMSYSERR_INVALPARAM: u32 = 11;

#[win32_derive::dllexport]
pub fn timeBeginPeriod(_ctx: &mut Context, _uPeriod: u32) -> u32 {
    TIMERR_NOERROR
}

#[win32_derive::dllexport]
pub fn timeEndPeriod(_ctx: &mut Context, _uPeriod: u32) -> u32 {
    TIMERR_NOERROR
}

#[win32_derive::dllexport]
pub fn timeSetEvent(
    ctx: &mut Context,
    uDelay: u32,
    _uResolution: u32,
    lpTimeProc: u32,
    dwUser: u32,
    fuEvent: u32,
) -> u32 {
    const TIME_PERIODIC: u32 = 1;
    if fuEvent & 0xf0 != 0 {
        log::warn!("timeSetEvent: event timers ({fuEvent:#x}) are not supported");
        return 0;
    }
    let mut state = state();
    state.next_timer_id += 1;
    let id = state.next_timer_id;
    state.timers.push(Timer {
        id,
        period: uDelay.max(1),
        next: host::host().time().wrapping_add(uDelay),
        periodic: fuEvent & TIME_PERIODIC != 0,
        callback: lpTimeProc,
        user_data: dwUser,
        audio: false,
    });
    publish(&state.timers);
    start_interrupts(ctx);
    id
}

/// When the earliest timer is due (host time, ms), plus 1; 0 when there are no timers. The ticker
/// requests an interrupt once it's overdue (see start_interrupts).
static DUE: AtomicU32 = AtomicU32::new(0);

fn publish(timers: &[Timer]) {
    let now = host::host().time();
    let first = timers
        .iter()
        .map(|t| t.next)
        .min_by_key(|&next| next.wrapping_sub(now) as i32);
    DUE.store(
        first.map_or(0, |next| next.wrapping_add(1).max(1)),
        Ordering::Relaxed,
    );
}

/// The thread that set the first timer, which runs their callbacks on interrupts.
static TIMER_THREAD: AtomicU32 = AtomicU32::new(0);

/// Timers also run as interrupts (runtime::interrupt): a program that busy-waits for a counter
/// its timer callback advances, without passing through the message calls where timers
/// otherwise run, sees it advance, as it would with the callback on a thread of its own. Only
/// timers overdue by GRACE_MS are run this way: a program that polls its messages often runs
/// them first, and isn't interrupted. THESEUS_TIMER_INTERRUPTS=0 turns this off.
const GRACE_MS: u32 = 8;

fn start_interrupts(ctx: &Context) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if host::env_var("THESEUS_TIMER_INTERRUPTS").as_deref() == Some("0") {
            return;
        }
        TIMER_THREAD.store(ctx.thread_id, Ordering::Relaxed);
        runtime::interrupt::set_handler(on_interrupt);
        host::host().start_ticker(&runtime::interrupt::MAX_DEPTH, &DUE, GRACE_MS);
    });
}

/// The interrupt handler: due timer callbacks, unless this thread is inside a critical section,
/// which a timer thread would wait for.
fn on_interrupt(ctx: &mut Context) {
    if ctx.thread_id == TIMER_THREAD.load(Ordering::Relaxed)
        && !crate::kernel32::in_critical_section()
    {
        run_timers(ctx);
    }
}

#[win32_derive::dllexport]
pub fn timeKillEvent(_ctx: &mut Context, uTimerID: u32) -> u32 {
    let mut state = state();
    let count = state.timers.len();
    state.timers.retain(|t| t.id != uTimerID);
    publish(&state.timers);
    if state.timers.len() < count {
        TIMERR_NOERROR
    } else {
        MMSYSERR_INVALPARAM
    }
}

thread_local! {
    /// The timer whose callback is running on this thread.
    static CURRENT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Whether a timer callback is running on this thread.
pub fn in_timer() -> bool {
    CURRENT.get().is_some()
}

/// The running timer callback services DirectSound (see `Timer::audio`).
pub fn mark_audio_timer() {
    if let Some(id) = CURRENT.get() {
        if let Some(t) = state().timers.iter_mut().find(|t| t.id == id) {
            t.audio = true;
        }
    }
}

/// Run the callbacks of timers that are due. Called where the program waits for or polls its
/// messages, so callbacks run between its tasks as they would beside them on another thread.
pub fn run_timers(ctx: &mut Context) {
    let now = host::host().time();
    run(ctx, |t| now.wrapping_sub(t.next) as i32 >= 0, now);
}

/// Milliseconds from `now` until the next timer is due (0 if one is due), if any timer is set
/// and may run (not from inside a timer callback).
pub fn next_timer_in(now: u32) -> Option<i32> {
    if in_timer() {
        return None;
    }
    state()
        .timers
        .iter()
        .map(|t| (t.next.wrapping_sub(now) as i32).max(0))
        .min()
}

/// Run the callbacks that service DirectSound buffers, due or not: the mixer calls this before
/// each chunk it takes from the buffers, so a program that refills a streaming buffer a little
/// ahead of the play position has done so, however long since its timer last ran.
pub fn run_audio_timers(ctx: &mut Context) {
    let now = host::host().time();
    run(ctx, |t| t.audio, now);
}

/// Timer callbacks run and ticks dropped (see `run`), for crate::idle's statistics.
static RUNS: AtomicU32 = AtomicU32::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);

/// Timer callbacks run and ticks dropped since the last call.
pub fn take_timer_counts() -> (u32, u32) {
    (
        RUNS.swap(0, Ordering::Relaxed),
        DROPPED.swap(0, Ordering::Relaxed),
    )
}

fn run(ctx: &mut Context, pick: impl Fn(&Timer) -> bool, now: u32) {
    if in_timer() {
        return; // no nesting: a callback that pumps messages doesn't run timers again
    }
    let calls: Vec<(u32, u32, u32)> = {
        let mut state = state();
        let mut calls = Vec::new();
        state.timers.retain_mut(|t| {
            if !pick(t) {
                return true;
            }
            calls.push((t.id, t.callback, t.user_data));
            // Ticks missed while the program was busy are dropped, not run in a burst.
            t.next = t.next.wrapping_add(t.period);
            if now.wrapping_sub(t.next) as i32 >= 0 {
                let missed = now.wrapping_sub(t.next) / t.period + 1;
                DROPPED.fetch_add(missed, Ordering::Relaxed);
                t.next = now.wrapping_add(t.period);
            }
            t.periodic
        });
        RUNS.fetch_add(calls.len() as u32, Ordering::Relaxed);
        publish(&state.timers);
        calls
    };
    for (id, callback, user_data) in calls {
        // The callback is called from inside some API call: keep that caller's registers.
        let (regs, flags) = (ctx.cpu.regs.clone(), ctx.cpu.flags);
        CURRENT.set(Some(id));
        let f = ctx.indirect32(callback);
        // LPTIMECALLBACK(uTimerID, uMsg, dwUser, dw1, dw2)
        ctx.call_guest(f, &[id, 0, user_data, 0, 0]);
        CURRENT.set(None);
        (ctx.cpu.regs, ctx.cpu.flags) = (regs, flags);
    }
}

/// timeGetDevCaps: TIMECAPS {wPeriodMin, wPeriodMax} in ms.
#[win32_derive::dllexport]
pub fn timeGetDevCaps(ctx: &mut Context, ptc: u32, cbtc: u32) -> u32 {
    if cbtc < 8 {
        return 97; // TIMERR_STRUCT
    }
    ctx.memory.write::<u32>(ptc, 1);
    ctx.memory.write::<u32>(ptc + 4, 1_000_000);
    TIMERR_NOERROR
}
