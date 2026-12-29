// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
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
    /// TIME_CALLBACK_EVENT_SET (0x10) or TIME_CALLBACK_EVENT_PULSE (0x20): `callback` is an
    /// event handle to set or pulse instead of a function; 0 for a function.
    event: u32,
}

/// A due periodic timer servicing DirectSound, calling `callback` (tests).
#[cfg(any(test, feature = "test-util"))]
pub fn add_test_audio_timer(id: u32, callback: u32) {
    state().timers.push(Timer {
        id,
        period: 1,
        next: 0,
        periodic: true,
        callback,
        user_data: 0,
        audio: true,
        event: 0,
    });
}

// Wine: dlls/kernel32/sync.c timeGetTime (winmm.spec imports it)
#[win32_derive::dllexport(nolock)]
pub fn timeGetTime(ctx: &mut Context) -> u32 {
    crate::ddraw::flush_held_presents(&mut ctx.memory, true); // (a held primary write, when due)
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    (crate::idle::clock_ns() / 1_000_000) as u32 // host().time(), unless the program spins on it
}

const TIMERR_NOERROR: u32 = 0;
const TIMERR_NOCANDO: u32 = 97;
// provenance-begin: wine-data/fact dlls/winmm/time.c MMSYSTIME_MININTERVAL/MAXINTERVAL (lines 101-102), timers[16] (line 46) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/winmm/time.c MMSYSTIME_MININTERVAL, MMSYSTIME_MAXINTERVAL; timers[16].
const MIN_DELAY: u32 = 1;
const MAX_DELAY: u32 = 65535;
// provenance-end
const MAX_TIMERS: usize = 16;

/// timeBeginPeriod/timeEndPeriod: a period outside 1..=65535 ms is TIMERR_NOCANDO; any other
/// succeeds (timers already run at the finest resolution). Wine: dlls/kernel32/sync.c
/// timeBeginPeriod, timeEndPeriod (MMSYSTIME_MININTERVAL 1, MMSYSTIME_MAXINTERVAL 65535).
// provenance: wine-informed dlls/kernel32/sync.c timeBeginPeriod, timeEndPeriod
fn time_period(uPeriod: u32) -> u32 {
    const TIMERR_NOCANDO: u32 = 97;
    if (1..=65535).contains(&uPeriod) {
        TIMERR_NOERROR
    } else {
        TIMERR_NOCANDO
    }
}

// Wine: dlls/kernel32/sync.c timeBeginPeriod
#[win32_derive::dllexport(nolock)]
pub fn timeBeginPeriod(_ctx: &mut Context, uPeriod: u32) -> u32 {
    time_period(uPeriod)
}

// Wine: dlls/kernel32/sync.c timeEndPeriod
#[win32_derive::dllexport(nolock)]
pub fn timeEndPeriod(_ctx: &mut Context, uPeriod: u32) -> u32 {
    time_period(uPeriod)
}

// Wine: dlls/winmm/time.c timeSetEvent: a delay outside 1..=65535 or a 17th timer fails (0);
// TIME_CALLBACK_EVENT_SET/PULSE make lpTimeProc an event to set or pulse (TIME_MMSysTimeCallback).
#[win32_derive::dllexport(nolock)]
pub fn timeSetEvent(
    ctx: &mut Context,
    uDelay: u32,
    _uResolution: u32,
    lpTimeProc: u32,
    dwUser: u32,
    fuEvent: u32,
) -> u32 {
    const TIME_PERIODIC: u32 = 1;
    if !(MIN_DELAY..=MAX_DELAY).contains(&uDelay) {
        return 0;
    }
    let mut state = state();
    if state.timers.len() >= MAX_TIMERS {
        return 0;
    }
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
        event: fuEvent & 0x30,
    });
    let wake = publish_locked(&mut state);
    drop(state);
    if wake {
        crate::kernel32::wake_timer_waiters();
    }
    start_interrupts(ctx);
    id
}

/// When the earliest timer is due (host time, ms), plus 1; 0 when there are no timers. The ticker
/// requests an interrupt once it's overdue (see start_interrupts).
static DUE: AtomicU32 = AtomicU32::new(0);

/// Update `DUE` and `state.published_due` from `state.timers`, returning `true` only when the
/// earliest deadline moves strictly earlier (or transitions from no timers to at least one) so
/// the caller wakes every parked timer-running wait thread after releasing `winmm::STATE` (H31,
/// H83).
fn publish_locked(state: &mut super::State) -> bool {
    let now = host::host().time();
    let first = state
        .timers
        .iter()
        .map(|t| t.next)
        .min_by_key(|&next| next.wrapping_sub(now) as i32);
    host::set_ticker_due(&DUE, first.map_or(0, |next| next.wrapping_add(1).max(1)));
    let prev = state.published_due;
    state.published_due = first;
    match (prev, first) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(old), Some(new)) => {
            let new_rem = (new.wrapping_sub(now) as i32).max(0);
            let old_rem = (old.wrapping_sub(now) as i32).max(0);
            new_rem < old_rem
        }
    }
}

fn remove_one_shot(id: u32) {
    let wake = {
        let mut state = state();
        state.timers.retain(|t| t.id != id);
        publish_locked(&mut state)
    };
    if wake {
        crate::kernel32::wake_timer_waiters();
    }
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
        #[cfg(target_family = "wasm")]
        host::host().start_ticker(&runtime::interrupt::MAX_DEPTH, &DUE, GRACE_MS);
        #[cfg(not(target_family = "wasm"))]
        host::host().start_ticker_fn(
            || runtime::interrupt::request_timer(TIMER_THREAD.load(Ordering::Relaxed)),
            &DUE,
            GRACE_MS,
        );
    });
}

/// The interrupt handler: due timer callbacks, unless this thread is inside a critical section,
/// which a timer thread would wait for, or its esp isn't on its stack. An interrupt comes at
/// any function entry, including inside hand-written loops that use esp as a data register
/// (Deus Ex's renderer: esp 0x47 with ebp in its data); the callback's frame pushed there
/// overwrote that data and returned to a corrupt stack. The timers then run at the next
/// interrupt or message call, as a timer thread would have run them beside the loop.
fn on_interrupt(ctx: &mut Context) {
    if ctx.thread_id != TIMER_THREAD.load(Ordering::Relaxed)
        || crate::kernel32::in_critical_section()
    {
        return;
    }
    if esp_on_stack(ctx) {
        // Served from guest code (runtime's trampoline): winmm::STATE is self-locked, so no
        // global winapi lock is needed in parallel mode.
        run_timers(ctx);
    } else {
        // Deferred, not dropped: the next run catches the ticks missed meanwhile up (`run`).
        DEFERRED.store(true, Ordering::Relaxed);
    }
}

/// A timer interrupt was skipped (esp off the stack) since the last run: that run runs the
/// periodic ticks it missed (up to MAX_CATCH_UP each) instead of dropping them.
static DEFERRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const MAX_CATCH_UP: u32 = 8;

/// Whether esp is inside the thread's stack (TEB NtTib StackLimit..=StackBase).
fn esp_on_stack(ctx: &mut Context) -> bool {
    let esp = ctx.cpu.regs.esp;
    if ctx.cpu.regs.fs_base == 0 {
        return true; // no TEB (unit tests): nothing to check against
    }
    let tib = &crate::kernel32::teb(ctx).Tib;
    let (base, limit) = (tib.StackBase, tib.StackLimit);
    base == 0 || (limit <= esp && esp <= base)
}

// Wine: dlls/winmm/time.c timeKillEvent: an id that isn't a live timer is TIMERR_NOCANDO.
#[win32_derive::dllexport(nolock)]
pub fn timeKillEvent(_ctx: &mut Context, uTimerID: u32) -> u32 {
    let mut state = state();
    let count = state.timers.len();
    state.timers.retain(|t| t.id != uTimerID);
    let wake = publish_locked(&mut state);
    let removed = state.timers.len() < count;
    drop(state);
    if wake {
        crate::kernel32::wake_timer_waiters();
    }
    if removed {
        TIMERR_NOERROR
    } else {
        TIMERR_NOCANDO
    }
}

thread_local! {
    /// The timer whose callback is running on this thread.
    static CURRENT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Run `f` as if timer `id`'s callback were running on this thread (tests: a DirectSound call
/// then reads positions without mixing first, see dsound pump_with).
#[cfg(any(test, feature = "test-util"))]
pub fn as_timer<R>(id: u32, f: impl FnOnce() -> R) -> R {
    crate::register_hooks();
    let was = CURRENT.replace(Some(id));
    let r = f();
    CURRENT.set(was);
    r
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

/// Whether a timer callback services DirectSound (see `Timer::audio`).
pub fn has_audio_timers() -> bool {
    state().timers.iter().any(|t| t.audio)
}

/// Run the callbacks of timers that are due. Called where the program waits for or polls its
/// messages, so callbacks run between its tasks as they would beside them on another thread.
/// False if this thread couldn't run them (inside a callback, or another thread's pass holds
/// them).
pub fn run_timers(ctx: &mut Context) -> bool {
    let now = host::host().time();
    run(ctx, |t| now.wrapping_sub(t.next) as i32 >= 0, now)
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

/// The thread running timer callbacks (`run`), 0 if none. Windows runs them on one timer
/// thread, one at a time; here any thread that waits or polls runs them, so two threads must
/// not both be in a pass: a callback that blocks (Sleep, a contended critical section) hands
/// the turn over, and the next thread's wait would run the same callbacks again, the first
/// call still unfinished. `CURRENT` alone is per thread and doesn't see that.
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// This thread's claim on RUNNING, for one pass of `run`.
struct Pass;

impl Pass {
    fn take(thread_id: u32) -> Option<Pass> {
        RUNNING
            .compare_exchange(0, thread_id, Ordering::AcqRel, Ordering::Relaxed)
            .ok()
            .map(|_| Pass)
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        RUNNING.store(0, Ordering::Release);
    }
}

/// A thread ends without returning (ExitThread, possibly inside a timer callback): its pass,
/// if it had one, ends with it, or no timer would run again.
pub fn thread_exiting(thread_id: u32) {
    let _ = RUNNING.compare_exchange(thread_id.max(1), 0, Ordering::AcqRel, Ordering::Relaxed);
}

/// What a tick does, by the timer's TIME_CALLBACK_EVENT_* bits.
#[derive(Debug, PartialEq, Eq)]
enum TickAction {
    Call,
    SetEvent,
    PulseEvent,
    Nothing,
}

// Wine: dlls/winmm/time.c TIME_MMSysTimeCallback (switch on wFlags & (EVENT_SET|EVENT_PULSE):
// EVENT_SET, EVENT_PULSE, TIME_CALLBACK_FUNCTION (0); 0x30 matches no case)
// provenance: wine-informed dlls/winmm/time.c TIME_MMSysTimeCallback
fn tick_action(event: u32) -> TickAction {
    match event & 0x30 {
        0 => TickAction::Call,
        0x10 => TickAction::SetEvent,
        0x20 => TickAction::PulseEvent,
        _ => TickAction::Nothing,
    }
}

/// RAII guard around `ctx.call_guest` for `TickAction::Call` (H22 + H12 + H7): restores thread
/// priority, `LastError`, clears `CURRENT`, and removes a one-shot timer even if the callback
/// unwinds via `CallbackJump` (longjmp/SEH) or returns with `ctx.redirect != 0`.
struct TimerCallGuard<'a> {
    ctx: &'a mut Context,
    id: u32,
    periodic: bool,
    was_priority: u32,
    last_error: u32,
}

impl<'a> TimerCallGuard<'a> {
    fn enter(
        ctx: &'a mut Context,
        id: u32,
        periodic: bool,
        was_priority: u32,
        last_error: u32,
    ) -> Self {
        CURRENT.set(Some(id));
        Self {
            ctx,
            id,
            periodic,
            was_priority,
            last_error,
        }
    }
}

impl Drop for TimerCallGuard<'_> {
    fn drop(&mut self) {
        if self.was_priority != THREAD_PRIORITY_ERROR_RETURN {
            let me = crate::HANDLE::from_raw(0xffff_fffe); // GetCurrentThread
            crate::kernel32::SetThreadPriority(self.ctx, me, self.was_priority);
        }
        crate::kernel32::SetLastError(self.ctx, self.last_error);
        CURRENT.set(None);
        if !self.periodic {
            remove_one_shot(self.id);
        }
    }
}

/// False if the timers couldn't be run here (see run_timers).
fn run(ctx: &mut Context, pick: impl Fn(&Timer) -> bool, now: u32) -> bool {
    if in_timer() {
        return false; // no nesting: a callback that pumps messages doesn't run timers again
    }
    // Nor beside another thread's pass (see RUNNING).
    let Some(_pass) = Pass::take(ctx.thread_id.max(1)) else {
        return false;
    };
    // The due timers' ids. One-shot timers stay in the list until just before their call, so
    // a callback earlier in this pass can still kill them (timeKillEvent), as it can kill a
    // periodic one.
    let catch_up = DEFERRED.swap(false, Ordering::Relaxed);
    let (due, wake) = {
        let mut state = state();
        let mut due = Vec::new();
        for t in state.timers.iter_mut().filter(|t| pick(t)) {
            due.push(t.id);
            if !t.periodic {
                continue;
            }
            // Run before it was due (the mixer's audio pass): the next tick is a period from
            // now. Advancing `next` by a period on every early run put it ever further ahead,
            // and the program's timer stalled once the mixer stopped calling (issue 0940).
            if (now.wrapping_sub(t.next) as i32) < 0 {
                t.next = now.wrapping_add(t.period);
                continue;
            }
            // Ticks missed while the program was busy are dropped, not run in a burst; those
            // missed while an interrupt was deferred (on_interrupt) run now, up to MAX_CATCH_UP.
            t.next = t.next.wrapping_add(t.period);
            if now.wrapping_sub(t.next) as i32 >= 0 {
                let missed = now
                    .wrapping_sub(t.next)
                    .checked_div(t.period)
                    .unwrap_or(0)
                    .saturating_add(1);
                let caught = if catch_up {
                    missed.min(MAX_CATCH_UP)
                } else {
                    0
                };
                due.extend(std::iter::repeat_n(t.id, caught as usize));
                DROPPED.fetch_add(missed.saturating_sub(caught), Ordering::Relaxed);
                t.next = now.wrapping_add(t.period);
            }
        }
        let wake = publish_locked(&mut state);
        (due, wake)
    };
    if wake {
        crate::kernel32::wake_timer_waiters();
    }
    for id in due {
        // Skip a timer killed by an earlier callback of this pass. A one-shot timer stays set
        // while its callback runs (the callback may kill it: TIMERR_NOERROR) and ends after it,
        // as Wine's TIME_MMSysTimeCallback.
        let (callback, user_data, periodic, event, wake) = {
            let mut state = state();
            let Some(t) = state.timers.iter_mut().find(|t| t.id == id) else {
                continue;
            };
            if !t.periodic {
                // Not due again while its callback runs (a wait elsewhere would spin on it).
                t.next = now.wrapping_add(i32::MAX as u32);
            }
            let call = (t.callback, t.user_data, t.periodic, t.event);
            let wake = publish_locked(&mut state);
            (call.0, call.1, call.2, call.3, wake)
        };
        if wake {
            crate::kernel32::wake_timer_waiters();
        }
        RUNS.fetch_add(1, Ordering::Relaxed);
        // Preserve the interrupted thread's LastError across every timer action (Windows runs
        // timers on a dedicated timer thread, so SetEvent/PulseEvent failures or callback
        // SetLastError calls never affect the caller's TEB LastError).
        let last_error = crate::last_error::read_last_error(ctx);
        match tick_action(event) {
            TickAction::SetEvent => {
                crate::kernel32::SetEvent(ctx, crate::HANDLE::from_raw(callback));
                crate::kernel32::SetLastError(ctx, last_error);
                if !periodic {
                    remove_one_shot(id);
                }
            }
            TickAction::PulseEvent => {
                crate::kernel32::PulseEvent(ctx, crate::HANDLE::from_raw(callback));
                crate::kernel32::SetLastError(ctx, last_error);
                if !periodic {
                    remove_one_shot(id);
                }
            }
            TickAction::Nothing => {
                // Both TIME_CALLBACK_EVENT_SET and _PULSE: no case of Wine's switch matches,
                // so nothing fires (lpTimeProc is a handle, never code). Issue 0939.
                crate::faked::faked!(
                    kind: "flag",
                    "winmm",
                    "timeSetEvent with TIME_CALLBACK_EVENT_SET|EVENT_PULSE: the tick does nothing (as Wine)"
                );
                if !periodic {
                    remove_one_shot(id);
                }
            }
            TickAction::Call => {
                // The callback is called from inside some API call: keep that caller's registers
                // and LastError (Windows runs timer callbacks on a dedicated timer thread).
                let (regs, flags) = (ctx.cpu.regs.clone(), ctx.cpu.flags);
                // Windows runs the callback on its timer thread at THREAD_PRIORITY_TIME_CRITICAL
                // (Wine: dlls/winmm/time.c TIME_MMTimeStart; tests/timer.c:189). Here it runs on
                // the thread that pumped it, so that thread reports TIME_CRITICAL meanwhile
                // (issue 1366).
                let me = crate::HANDLE::from_raw(0xffff_fffe); // GetCurrentThread
                let was = crate::kernel32::GetThreadPriority(ctx, me);
                let guard = TimerCallGuard::enter(ctx, id, periodic, was, last_error);
                crate::kernel32::SetThreadPriority(guard.ctx, me, THREAD_PRIORITY_TIME_CRITICAL);
                let f = guard.ctx.indirect32(callback);
                // LPTIMECALLBACK(uTimerID, uMsg, dwUser, dw1, dw2)
                guard.ctx.call_guest(f, &[id, 0, user_data, 0, 0]);
                let redirected = guard.ctx.redirect != 0;
                drop(guard);
                // If the timer callback redirected (e.g. longjmp out of the callback), preserve
                // its restored register state and return immediately so `serve_attention` unwinds.
                if redirected {
                    return true;
                }
                (ctx.cpu.regs, ctx.cpu.flags) = (regs, flags);
            }
        }
    }
    true
}

const THREAD_PRIORITY_TIME_CRITICAL: u32 = 15;
const THREAD_PRIORITY_ERROR_RETURN: u32 = 0x7fff_ffff;

/// timeGetDevCaps: TIMECAPS {wPeriodMin, wPeriodMax} in ms.
// Wine: dlls/kernel32/sync.c timeGetDevCaps: a NULL struct or one shorter than TIMECAPS is
// TIMERR_NOCANDO; the periods are MMSYSTIME_MININTERVAL..MAXINTERVAL (1..65535).
#[win32_derive::dllexport(nolock)]
pub fn timeGetDevCaps(ctx: &mut Context, ptc: u32, cbtc: u32) -> u32 {
    if ptc == 0 || cbtc < 8 {
        return TIMERR_NOCANDO;
    }
    ctx.memory.write::<u32>(ptc, MIN_DELAY);
    ctx.memory.write::<u32>(ptc + 4, MAX_DELAY);
    TIMERR_NOERROR
}

/// Tests: push an immediately-due one-shot timer without waking parked waiters, so a wait test
/// can control the exact wake source (e.g. `ReleaseMutex` with an overdue timer already pending).
#[cfg(any(test, feature = "test-util"))]
pub fn test_push_due_timer(callback: u32) -> u32 {
    let mut state = state();
    state.next_timer_id += 1;
    let id = state.next_timer_id;
    state.timers.push(Timer {
        id,
        period: 1,
        next: host::host().time().wrapping_sub(1),
        periodic: false,
        callback,
        user_data: 0,
        audio: false,
        event: 0,
    });
    id
}

/// Tests: another thread's pass holds the timers (`thread_id` in RUNNING), and a one-shot timer
/// is due now, so `run_timers` here runs nothing.
#[cfg(any(test, feature = "test-util"))]
pub fn hold_pass_with_a_due_timer(thread_id: u32, callback: u32) {
    RUNNING.store(thread_id, Ordering::Release);
    let wake = {
        let mut state = state();
        state.next_timer_id += 1;
        let id = state.next_timer_id;
        state.timers.push(Timer {
            id,
            period: 1,
            next: host::host().time(),
            periodic: false,
            callback,
            user_data: 0,
            audio: false,
            event: 0,
        });
        publish_locked(&mut state)
    };
    if wake {
        crate::kernel32::wake_timer_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFERRED, RUNNING, Timer, esp_on_stack, run, timeKillEvent};
    use crate::test_util::{CALLBACK_A, CALLBACK_B, ON_CALLBACK, context};
    use crate::winmm::state;
    use std::sync::atomic::Ordering;

    fn timer(id: u32, periodic: bool, callback: u32) -> Timer {
        Timer {
            id,
            period: 10,
            next: 0,
            periodic,
            callback,
            user_data: id,
            audio: false,
            event: 0,
        }
    }

    /// In one pass of due timers: a one-shot timer fires once and is gone; a periodic timer
    /// or a one-shot timer killed by an earlier callback of the pass doesn't fire.
    #[test]
    fn timers_killed_in_the_same_pass_dont_fire() {
        // Its own process: the timers, RUNNING and DEFERRED are global, and run() skips its
        // pass beside another thread's (a parallel test's).
        crate::test_util::in_own_process(
            concat!(module_path!(), "::timers_killed_in_the_same_pass_dont_fire"),
            timers_killed_in_the_same_pass_dont_fire_body,
        );
    }

    fn timers_killed_in_the_same_pass_dont_fire_body() {
        let mut ctx = context();
        // Ids far from timeSetEvent's, picked by user data so other tests' timers stay out.
        let (a, b, c, d) = (0x7000_0001, 0x7000_0002, 0x7000_0003, 0x7000_0004);
        let mine = move |t: &Timer| (a..=d).contains(&t.id);
        state().timers.extend([
            timer(a, false, CALLBACK_A), // kills b and c
            timer(b, true, CALLBACK_B),
            timer(c, false, CALLBACK_B),
            timer(d, false, CALLBACK_B),
        ]);
        let fired = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let f = fired.clone();
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
                f.borrow_mut().push(args[0]);
                if addr == CALLBACK_A {
                    timeKillEvent(ctx, b);
                    timeKillEvent(ctx, c);
                }
            }))
        });
        run(&mut ctx, mine, 0);
        assert_eq!(*fired.borrow(), vec![a, d]);
        // The one-shots ran or were killed; nothing of these is left.
        assert!(!state().timers.iter().any(|t| mine(t)));
        fired.borrow_mut().clear();
        run(&mut ctx, mine, 100);
        assert!(fired.borrow().is_empty());
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
    }

    /// As Wine's: a one-shot timer is still set while its callback runs, so the callback can
    /// kill it (TIMERR_NOERROR); afterwards, or for an id never set, it's TIMERR_NOCANDO.
    #[test]
    fn one_shot_kills_itself_in_its_callback() {
        // Its own process: the timers, RUNNING and DEFERRED are global, and run() skips its
        // pass beside another thread's (a parallel test's).
        crate::test_util::in_own_process(
            concat!(module_path!(), "::one_shot_kills_itself_in_its_callback"),
            one_shot_kills_itself_in_its_callback_body,
        );
    }

    fn one_shot_kills_itself_in_its_callback_body() {
        let mut ctx = context();
        let a = 0x7100_0001;
        let mine = move |t: &Timer| t.id == a;
        state().timers.push(timer(a, false, CALLBACK_A));
        let results = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let r = results.clone();
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
                r.borrow_mut().push(timeKillEvent(ctx, args[0]));
            }))
        });
        run(&mut ctx, mine, 0);
        assert_eq!(*results.borrow(), vec![super::TIMERR_NOERROR]);
        assert_eq!(timeKillEvent(&mut ctx, a), super::TIMERR_NOCANDO);
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
    }

    /// Timer interrupts only run with esp on the thread's stack (TEB StackLimit..=StackBase): not
    /// inside code that uses esp as a data register (Deus Ex's renderer loops).
    #[test]
    fn interrupts_need_esp_on_the_stack() {
        // Its own process: the timers, RUNNING and DEFERRED are global, and run() skips its
        // pass beside another thread's (a parallel test's).
        crate::test_util::in_own_process(
            concat!(module_path!(), "::interrupts_need_esp_on_the_stack"),
            interrupts_need_esp_on_the_stack_body,
        );
    }

    fn interrupts_need_esp_on_the_stack_body() {
        let mut ctx = context();
        let teb = 0x2000;
        ctx.memory.write::<[u32; 3]>(teb, [0, 0x8000, 0x4000]); // ExceptionList, base, limit
        ctx.cpu.regs.fs_base = teb;
        for (esp, ok) in [
            (0x6000, true),
            (0x8000, true),
            (0x4000, true),
            (0x47, false),
        ] {
            ctx.cpu.regs.esp = esp;
            assert_eq!(esp_on_stack(&mut ctx), ok, "{esp:#x}");
        }
    }

    /// A periodic timer's ticks missed while busy are dropped (one call), but those missed while
    /// an interrupt was deferred (esp off the stack) run in the next pass, up to MAX_CATCH_UP.
    #[test]
    fn deferred_ticks_catch_up() {
        // DEFERRED and RUNNING are process-wide: other tests' passes stay out.
        crate::test_util::in_own_process(
            concat!(module_path!(), "::deferred_ticks_catch_up"),
            deferred_ticks_catch_up_body,
        );
    }

    fn deferred_ticks_catch_up_body() {
        let mut ctx = context();
        let id = 0x7100_0001;
        let mine = move |t: &Timer| t.id == id;
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let c = calls.clone();
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = Some(Box::new(move |_, _, _| c.set(c.get() + 1))));
        state().timers.push(timer(id, true, CALLBACK_A));
        // Due at 0, period 10; at 35 three more ticks were missed (10, 20, 30).
        run(&mut ctx, mine, 35);
        assert_eq!(calls.get(), 1, "busy: missed ticks dropped");
        // Next due 45; deferred, then run at 80: 55..75 missed.
        DEFERRED.store(true, Ordering::Relaxed);
        run(&mut ctx, mine, 80);
        assert_eq!(calls.get(), 1 + 1 + 3, "deferred: missed ticks caught up");
        state().timers.retain(|t| !mine(t));
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
    }

    /// While another thread is in a pass of timer callbacks (one blocked inside its callback,
    /// the turn handed over), a wait or poll on this thread runs none: the periodic timer's
    /// callback isn't entered a second time. Once that pass ends, it runs here.
    #[test]
    fn no_pass_beside_another_threads() {
        // RUNNING is process-wide: the other tests' passes stay out.
        crate::test_util::in_own_process(
            concat!(module_path!(), "::no_pass_beside_another_threads"),
            no_pass_beside_another_threads_body,
        );
    }

    fn no_pass_beside_another_threads_body() {
        use std::sync::atomic::Ordering;
        let mut ctx = context();
        let id = 0x7100_0001;
        let mine = move |t: &Timer| t.id == id;
        state().timers.push(timer(id, true, CALLBACK_A));
        let fired = std::rc::Rc::new(std::cell::Cell::new(0));
        let f = fired.clone();
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = Some(Box::new(move |_, _, _| f.set(f.get() + 1))));
        RUNNING.store(99, Ordering::Relaxed); // thread 99 is inside a callback
        run(&mut ctx, mine, 0);
        assert_eq!(fired.get(), 0);
        RUNNING.store(0, Ordering::Relaxed);
        run(&mut ctx, mine, 0);
        assert_eq!(fired.get(), 1);
        assert_eq!(RUNNING.load(Ordering::Relaxed), 0, "the pass let go");
        state().timers.retain(|t| t.id != id);
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
    }

    #[test]
    fn timer_callback_preserves_last_error() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::timer_callback_preserves_last_error"),
            timer_callback_preserves_last_error_body,
        );
    }

    fn timer_callback_preserves_last_error_body() {
        let mut ctx = context();
        let teb = 0x2000;
        ctx.cpu.regs.fs_base = teb;
        const ORIG_ERR: u32 = 2; // ERROR_FILE_NOT_FOUND
        const CB_ERR: u32 = 87; // ERROR_INVALID_PARAMETER
        crate::kernel32::SetLastError(&mut ctx, ORIG_ERR);

        let id = 0x7100_0002;
        let mine = move |t: &Timer| t.id == id;
        state().timers.push(timer(id, false, CALLBACK_A));
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(|ctx, _, _| {
                crate::kernel32::SetLastError(ctx, CB_ERR);
                assert_eq!(crate::kernel32::GetLastError(ctx), CB_ERR);
            }));
        });
        run(&mut ctx, mine, 0);
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
        state().timers.retain(|t| t.id != id);

        assert_eq!(
            crate::kernel32::GetLastError(&mut ctx),
            ORIG_ERR,
            "timer callback must not clobber the interrupted thread's LastError"
        );
    }

    #[test]
    fn event_set_and_pulse_timer_ticks_preserve_last_error() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::event_set_and_pulse_timer_ticks_preserve_last_error"
            ),
            || {
                crate::kernel32::init_state(0, 0..0);
                let mut ctx = context();
                let teb = 0x2000;
                ctx.cpu.regs.fs_base = teb;
                const ORIG_ERR: u32 = 2; // ERROR_FILE_NOT_FOUND
                const BAD_EVENT_HANDLE: u32 = 0xdead_beef;
                for (i, ev_flag) in [0x10u32, 0x20u32].into_iter().enumerate() {
                    crate::kernel32::SetLastError(&mut ctx, ORIG_ERR);
                    let id = 0x7100_0010 + i as u32;
                    let mine = move |t: &Timer| t.id == id;
                    state().timers.push(Timer {
                        id,
                        period: 10,
                        next: 0,
                        periodic: false,
                        callback: BAD_EVENT_HANDLE,
                        user_data: 0,
                        audio: false,
                        event: ev_flag,
                    });
                    run(&mut ctx, mine, 0);
                    state().timers.retain(|t| t.id != id);
                    assert_eq!(
                        crate::kernel32::GetLastError(&mut ctx),
                        ORIG_ERR,
                        "event timer (flag {ev_flag:#x}) must preserve the interrupted thread's LastError"
                    );
                }
            },
        );
    }

    #[test]
    fn oneshot_timer_removed_when_callback_redirects() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::oneshot_timer_removed_when_callback_redirects"
            ),
            oneshot_timer_removed_when_callback_redirects_body,
        );
    }

    fn oneshot_timer_removed_when_callback_redirects_body() {
        let mut ctx = context();
        let id = 0x7100_0003;
        let mine = move |t: &Timer| t.id == id;
        state().timers.push(timer(id, false, CALLBACK_A));
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(|ctx, _, _| {
                ctx.redirect = 0x405000;
            }));
        });
        run(&mut ctx, mine, 0);
        ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);

        assert_eq!(ctx.redirect, 0x405000);
        assert!(
            !state().timers.iter().any(|t| t.id == id),
            "one-shot timer slot must be removed even when callback redirects"
        );
        assert_ne!(
            timeKillEvent(&mut ctx, id),
            super::TIMERR_NOERROR,
            "removed one-shot timer must no longer be killable"
        );
    }
}

#[cfg(test)]
#[path = "timer_fix_tests.rs"]
mod timer_fix_tests;

#[cfg(test)]
#[path = "timer_priority_tests.rs"]
mod timer_priority_tests;
