use std::cell::Cell;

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
    host::host().time()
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
    _ctx: &mut Context,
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
    id
}

#[win32_derive::dllexport]
pub fn timeKillEvent(_ctx: &mut Context, uTimerID: u32) -> u32 {
    let mut state = state();
    let count = state.timers.len();
    state.timers.retain(|t| t.id != uTimerID);
    if state.timers.len() < count { TIMERR_NOERROR } else { MMSYSERR_INVALPARAM }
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

/// Run the callbacks that service DirectSound buffers, due or not: the mixer calls this before
/// each chunk it takes from the buffers, so a program that refills a streaming buffer a little
/// ahead of the play position has done so, however long since its timer last ran.
pub fn run_audio_timers(ctx: &mut Context) {
    let now = host::host().time();
    run(ctx, |t| t.audio, now);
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
                t.next = now.wrapping_add(t.period);
            }
            t.periodic
        });
        calls
    };
    for (id, callback, user_data) in calls {
        // The callback is called from inside some API call: keep that caller's registers.
        let (regs, flags) = (ctx.cpu.regs.clone(), ctx.cpu.flags);
        CURRENT.set(Some(id));
        let f = ctx.indirect32(callback);
        // LPTIMECALLBACK(uTimerID, uMsg, dwUser, dw1, dw2)
        ctx.call32_x86(f, vec![id, 0, user_data, 0, 0]);
        CURRENT.set(None);
        (ctx.cpu.regs, ctx.cpu.flags) = (regs, flags);
    }
}
