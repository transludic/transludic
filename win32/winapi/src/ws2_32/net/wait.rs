//! A call that blocks: it registers on its sockets and sleeps on an internal event, alertably,
//! until the network thread (thread.rs), closesocket or its timeout wakes it.
//!
//! Nothing held across the sleep is assumed to last: an APC runs inside it and may close the
//! socket, and the thread may end there. An ended thread is parked for good and drops nothing, so
//! what a blocked call holds is in a list here: `Drop` or `thread_ended` takes it out and
//! cleans up, whichever comes.

use super::sock::{Socket, State, Waiter};
use super::sys::Want;
use crate::HANDLE;
use runtime::Context;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const INFINITE: u32 = !0;
/// The longest one wait: the wait's deadline is a 32-bit clock compared as a signed difference,
/// so anything above 0x7FFF_FFFF ms is over before it starts.
const PIECE: u32 = 0x3FFF_FFFF;

/// How a sleep ended.
#[derive(PartialEq, Eq, Debug)]
pub enum Woke {
    /// Something happened, an APC ran, or one piece of a long wait is over: look again.
    Again,
    TimedOut,
    /// There is no network thread to end the wait.
    NoThread,
}

/// What one blocked call holds.
struct Blocked {
    tid: u32,
    id: u64,
    socks: Vec<Arc<Socket>>,
    event: HANDLE,
    /// The socket whose `sending` counts this call.
    sending: Option<Arc<Socket>>,
}

/// Taken with a socket's lock held or with none; nothing is taken while it is held.
static BLOCKED: Mutex<Vec<Blocked>> = Mutex::new(Vec::new());

fn blocked() -> MutexGuard<'static, Vec<Blocked>> {
    BLOCKED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Waiting {
    tid: u32,
    id: u64,
    event: HANDLE,
    /// None: no timeout.
    until: Option<Instant>,
    /// It has been in `BLOCKED`.
    registered: bool,
}

impl Waiting {
    /// `ms`: how long the call may stay blocked in all, None for ever. Leaves the thread's
    /// last error as it was.
    pub fn new(ctx: &mut Context, ms: Option<u64>) -> Waiting {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let before = crate::last_error::read_last_error(ctx);
        let event = crate::kernel32::CreateEventW(
            ctx,
            crate::Ptr::new(0),
            false,
            false,
            crate::Ptr::new(0),
        );
        crate::kernel32::set_last_error(before);
        Waiting {
            tid: ctx.thread_id,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            event,
            until: ms.and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms))),
            registered: false,
        }
    }

    /// Register for `want` on `sock`, whose locked state is `s`: in the same hold of the lock
    /// as the host call that found nothing, so no news is lost. `send`: see `Waiter::send`.
    pub fn register(&mut self, sock: &Arc<Socket>, s: &mut State, want: Want, send: bool) {
        s.waiters.retain(|w| w.id != self.id);
        let mut all = blocked();
        // Terminated by another thread: it stops in its wait, and nothing would take this out.
        if crate::kernel32::is_terminated(self.tid) {
            return;
        }
        if !all.iter().any(|b| b.id == self.id) {
            all.push(Blocked {
                tid: self.tid,
                id: self.id,
                socks: Vec::new(),
                event: self.event,
                sending: None,
            });
        }
        let Some(b) = all.iter_mut().find(|b| b.id == self.id) else {
            return;
        };
        self.registered = true;
        s.waiters.push(Waiter {
            id: self.id,
            want,
            event: self.event,
            send,
        });
        if send && b.sending.is_none() {
            s.sending = s.sending.saturating_add(1);
            b.sending = Some(sock.clone());
        }
        if !b.socks.iter().any(|held| Arc::ptr_eq(held, sock)) {
            b.socks.push(sock.clone());
        }
    }

    /// Sleep until something happens on a registered socket. Call it holding no lock.
    pub fn sleep(&self, ctx: &mut Context) -> Woke {
        let socks = blocked()
            .iter()
            .find(|b| b.id == self.id)
            .map(|b| b.socks.clone())
            .unwrap_or_default();
        for sock in &socks {
            if !super::thread::watch(sock) {
                return Woke::NoThread;
            }
        }
        drop(socks);
        let ms = match self.until {
            None => INFINITE,
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Woke::TimedOut;
                }
                u32::try_from(left.as_micros().div_ceil(1000))
                    .unwrap_or(PIECE)
                    .min(PIECE)
            }
        };
        let before = crate::last_error::read_last_error(ctx);
        let r = crate::kernel32::wait_handles_ex(ctx, &[self.event], false, ms, true);
        crate::kernel32::set_last_error(before);
        let over = self.until.is_some_and(|until| Instant::now() >= until);
        if r == crate::kernel32::WAIT_TIMEOUT && over {
            Woke::TimedOut
        } else {
            Woke::Again
        }
    }
}

/// Take a blocked call's waiters off its sockets and give back what it held.
fn leave(b: Blocked) {
    for sock in &b.socks {
        let host = {
            let mut s = sock.lock();
            s.waiters.retain(|w| w.id != b.id);
            if b.sending.as_ref().is_some_and(|it| Arc::ptr_eq(it, sock)) {
                s.sending = s.sending.saturating_sub(1);
            }
            // closesocket left the host socket to the blocked sends: this was the last.
            if s.closing && s.sending == 0 {
                s.host.take()
            } else {
                None
            }
        };
        if let Some(host) = host {
            super::thread::forget(sock);
            // No lingering wait: the call may be a terminated thread's. A reset on close
            // waits for nothing.
            super::sock::reset_if_asked(sock, &host);
            drop(host);
        }
    }
    crate::kernel32::close(b.event);
}

/// Take the blocked calls that `wanted` picks out of the list.
fn take(wanted: impl Fn(&Blocked) -> bool) -> Vec<Blocked> {
    let mut all = blocked();
    let (gone, rest) = std::mem::take(&mut *all).into_iter().partition(wanted);
    *all = rest;
    gone
}

/// Thread `tid` has ended (TerminateThread, or ExitThread in an APC): its blocked calls are
/// gone. Call it holding no lock.
pub fn thread_ended(tid: u32) {
    take(|b| b.tid == tid).into_iter().for_each(leave);
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // (The list is unlocked again before `leave` takes a socket's lock.)
        let mine = take(|b| b.id == self.id).pop();
        match mine {
            Some(b) => leave(b),
            // `thread_ended` had it.
            None if self.registered => {}
            None => {
                crate::kernel32::close(self.event);
            }
        }
    }
}

#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::ws2_32::tests_net_util::setup;

    /// A wait with an end further away than the wait's own clock can express is not over at once
    /// (select with a timeout of {2147483647, 0}).
    #[test]
    fn a_far_end_is_not_over_at_once() {
        crate::test_util::in_own_process_with_env(
            concat!(module_path!(), "::a_far_end_is_not_over_at_once"),
            &[("THESEUS_NET", "loopback")],
            || {
                let mut ctx = setup(0x20000);
                let waiting = Waiting::new(&mut ctx, Some(1 << 41));
                let event = waiting.event;
                let other = std::thread::spawn(move || {
                    // If this comes before the wait, the event stays set: no difference.
                    std::thread::sleep(Duration::from_millis(50));
                    crate::kernel32::signal_event(event);
                });
                assert_eq!(waiting.sleep(&mut ctx), Woke::Again);
                assert!(other.join().is_ok());
            },
        );
    }
}
