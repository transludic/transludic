//! Reporting one mixer pass's finished waveOut blocks (issue 1648).
//!
//! Under load the mixer retires two blocks in one pass. With CALLBACK_EVENT and an auto-reset
//! event, two SetEvents before the program's waiter ran were one wake-up (on Windows a waiter
//! blocked on it is released by the first set), so Wine's winmm wave.c:785 waited 8 s for a
//! WOM_DONE already sent. Each pass now marks every finished block done at once, then sends a
//! WOM_DONE per block; before setting an auto-reset event again it waits, turn released, until
//! the program has taken the last set. The waits are bounded so the mixer can't starve:
//! - only an auto-reset event that is still set is waited on (manual-reset events and the
//!   other callback kinds never wait: nothing merges there);
//! - one pass spends at most PASS_CAP_MS waiting, in total;
//! - an open whose event once stays set for a whole PASS_CAP_MS wait (the program doesn't wait
//!   on it) never waits again, logged with faked!.
// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WINMM_NotifyClient

/// The most one mixer pass waits (ms), over all its WOM_DONE hand-overs: one pass's sleep.
pub(super) const PASS_CAP_MS: u32 = 50;

/// One open's hand-over state: whether it gave up waiting.
#[derive(Default, Debug)]
pub(super) struct HandOver {
    gave_up: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Waited {
    /// Nothing to wait for (not pending, no budget left, or given up).
    No,
    /// The program took the last set within the budget.
    Taken,
    /// The pass's budget ran out first (after shorter waits): this open still waits next pass.
    OutOfBudget,
    /// The event stayed set for the rest of the budget: this open waits no more.
    TimedOut,
}

impl HandOver {
    /// Before the next WOM_DONE's set: while `pending()` (an auto-reset event still set from the
    /// last one), `sleep_1ms()`, taking 1 from `budget` each time.
    pub(super) fn wait(
        &mut self,
        budget: &mut u32,
        mut pending: impl FnMut() -> bool,
        mut sleep_1ms: impl FnMut(),
    ) -> Waited {
        if self.gave_up || *budget == 0 || !pending() {
            return Waited::No;
        }
        let mut waited = 0u32;
        while *budget > 0 {
            sleep_1ms();
            *budget = budget.saturating_sub(1);
            waited = waited.saturating_add(1);
            if !pending() {
                return Waited::Taken;
            }
        }
        if waited < PASS_CAP_MS {
            return Waited::OutOfBudget;
        }
        self.gave_up = true;
        crate::faked::faked!(
            "winmm",
            "waveOut CALLBACK_EVENT: the auto-reset event stayed set through a WOM_DONE hand-over; \
             this open no longer waits, so two WOM_DONEs of one pass may wake the program once"
        );
        Waited::TimedOut
    }

    #[cfg(test)]
    pub(super) fn gave_up(&self) -> bool {
        self.gave_up
    }
}

/// One pass's `finished` blocks: each `mark`ed done first (WHDR_DONE set, WHDR_INQUEUE cleared,
/// as a device reports them together), then `send` a WOM_DONE per block in order, with a
/// hand-over (`wait`) between two sends. Nothing more once `closed()` (no WOM_DONE after
/// waveOutClose's WOM_CLOSE).
pub(super) fn report(
    finished: &[u32],
    closed: impl Fn() -> bool,
    mut mark: impl FnMut(u32),
    mut send: impl FnMut(u32),
    mut wait: impl FnMut(),
) {
    if closed() {
        return;
    }
    for &addr in finished {
        mark(addr);
    }
    for (i, &addr) in finished.iter().enumerate() {
        if i > 0 {
            wait();
        }
        if closed() {
            return;
        }
        send(addr);
    }
}
