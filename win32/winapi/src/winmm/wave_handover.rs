//! Reporting one mixer pass's finished waveOut blocks (issue 1648).
//!
//! Under load the mixer retires two blocks in one pass. With CALLBACK_EVENT and an auto-reset
//! event, two SetEvents before the program's waiter ran were one wake-up (on Windows a waiter
//! blocked on it is released by the first set), so Wine's winmm wave.c:785 waited 8 s for a
//! WOM_DONE already sent. Each pass now marks each finished block done just before its own
//! WOM_DONE (as Wine's WOD_PushData does), so a program polling WHDR_DONE never sees a block done
//! whose WOM_DONE hasn't been sent; before setting an auto-reset event again it waits, turn
//! released, until the program has taken the last set. The waits are bounded so the mixer can't starve:
//! - only an auto-reset event that is still set is waited on (manual-reset events and the
//!   other callback kinds never wait: nothing merges there);
//! - one pass waits until PASS_CAP_MS of elapsed time (the host clock, virtual under
//!   deterministic turns) from its start, however long each 1 ms sleep's turn really took (one
//!   slow turn can overshoot it), well under the host queue (8 KB, about 46 ms); the time spent
//!   comes off the pass's own 50 ms sleep, so a pass is no longer than without hand-overs;
//! - a hand-over that stayed set for the whole cap starts a cooldown of COOLDOWN hand-overs
//!   that don't wait; the cooldown ends early the first time the program is seen to have taken
//!   a set, so one long stall (a level load) doesn't turn the protection off for the open;
//! - every set sent onto a still-set event (budget spent, timed out, cooling down) is a
//!   possible merged wake-up and is logged with faked!.
// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WINMM_NotifyClient

/// The most one mixer pass waits, in elapsed ms from the pass's start, over all its WOM_DONE
/// hand-overs. Well under the ~46 ms the host stream queue holds.
pub(super) const PASS_CAP_MS: u32 = 10;

/// Hand-overs that don't wait after one timed out, unless the program takes a set sooner.
pub(super) const COOLDOWN: u32 = 16;

/// One open's hand-over state: hand-overs left to skip after a timeout.
#[derive(Default, Debug)]
pub(super) struct HandOver {
    cooldown: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Waited {
    /// Nothing to wait for: the program already took the last set.
    No,
    /// The program took the last set within the budget.
    Taken,
    /// The pass's deadline came first (after shorter waits); the send may merge (faked!).
    OutOfBudget,
    /// The event stayed set for the whole cap: a cooldown starts; the send may merge (faked!).
    TimedOut,
    /// Cooling down after a timeout: no wait; the send may merge (faked!).
    CoolingDown,
}

impl HandOver {
    /// Before the next WOM_DONE's set: while `pending()` (an auto-reset event still set from the
    /// last one), `sleep_1ms()`, until `now()` (ms, wrapping) reaches `deadline`. `started` is
    /// the pass's start, so a whole cap's wait is told from a budget spent by earlier ones.
    pub(super) fn wait(
        &mut self,
        started: u32,
        mut now: impl FnMut() -> u32,
        mut pending: impl FnMut() -> bool,
        mut sleep_1ms: impl FnMut(),
    ) -> Waited {
        if !pending() {
            // The program took the set: protection fully back on.
            self.cooldown = 0;
            return Waited::No;
        }
        if self.cooldown > 0 {
            self.cooldown = self.cooldown.saturating_sub(1);
            merged("cooling down after a hand-over timed out");
            return Waited::CoolingDown;
        }
        let elapsed = |t: u32| t.wrapping_sub(started);
        let begun = now();
        if elapsed(begun) >= PASS_CAP_MS {
            merged("the pass's hand-over budget is spent");
            return Waited::OutOfBudget;
        }
        loop {
            sleep_1ms();
            if !pending() {
                return Waited::Taken;
            }
            let t = now();
            if elapsed(t) >= PASS_CAP_MS {
                if t.wrapping_sub(begun) >= PASS_CAP_MS {
                    self.cooldown = COOLDOWN;
                    merged("the event stayed set for a whole pass's cap");
                    return Waited::TimedOut;
                }
                merged("the pass's hand-over budget is spent");
                return Waited::OutOfBudget;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn cooldown(&self) -> u32 {
        self.cooldown
    }
}

/// A WOM_DONE set onto a still-set auto-reset event: the program may wake once for two.
pub(super) fn merged(why: &'static str) {
    crate::faked::faked!(
        "winmm",
        "waveOut CALLBACK_EVENT: a WOM_DONE's SetEvent went to an auto-reset event still set \
         from the last one (hand-over not waited: budget spent, timed out or cooling down); \
         two WOM_DONEs may wake the program once"
    );
    log::debug!("waveOut WOM_DONE hand-over not waited: {why}");
}

/// One pass's `finished` blocks, in order: each `mark`ed done (WHDR_DONE set, WHDR_INQUEUE
/// cleared) just before its own WOM_DONE is `send`t, with a hand-over (`wait`) between two blocks.
/// A block is never done before the WOM_DONEs of the blocks ahead of it: a program polling
/// WHDR_DONE could otherwise reuse a block whose WOM_DONE is still to come. Nothing more once
/// `closed()` (no WOM_DONE after waveOutClose's WOM_CLOSE).
// Wine: dlls/winmm/waveform.c WOD_PushData (per header: dwFlags |= WHDR_DONE, then
// WINMM_NotifyClient WOM_DONE)
pub(super) fn report(
    finished: &[u32],
    closed: impl Fn() -> bool,
    mut mark: impl FnMut(u32),
    mut send: impl FnMut(u32),
    mut wait: impl FnMut(),
) {
    for (i, &addr) in finished.iter().enumerate() {
        if i > 0 {
            wait();
        }
        if closed() {
            return;
        }
        mark(addr);
        send(addr);
    }
}
