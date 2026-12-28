//! A call that blocks: it registers on its sockets and sleeps on an internal event, alertably,
//! until the network thread (thread.rs), closesocket or its timeout wakes it.
//!
//! Nothing held across the sleep is assumed to last: an APC runs inside it and may close the
//! socket, and TerminateThread may end the thread there (`Drop` cleans up).

use super::sock::{Socket, State, Waiter};
use super::sys::Want;
use crate::HANDLE;
use runtime::Context;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const INFINITE: u32 = !0;

/// How a sleep ended.
#[derive(PartialEq, Eq, Debug)]
pub enum Woke {
    /// Something happened, or an APC ran: look again.
    Again,
    TimedOut,
}

pub struct Waiting {
    socks: Vec<Arc<Socket>>,
    id: u64,
    event: HANDLE,
    /// None: no timeout.
    until: Option<Instant>,
    /// The socket whose `sending` counts this call.
    sending: Option<Arc<Socket>>,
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
            socks: Vec::new(),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            event,
            until: ms.and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms))),
            sending: None,
        }
    }

    /// Register for `want` on `sock`, whose locked state is `s`: in the same hold of the lock
    /// as the host call that found nothing, so no news is lost. `send`: see `Waiter::send`.
    pub fn register(&mut self, sock: &Arc<Socket>, s: &mut State, want: Want, send: bool) {
        s.waiters.retain(|w| w.id != self.id);
        s.waiters.push(Waiter {
            id: self.id,
            want,
            event: self.event,
            send,
        });
        if send && self.sending.is_none() {
            s.sending += 1;
            self.sending = Some(sock.clone());
        }
        if !self.socks.iter().any(|held| Arc::ptr_eq(held, sock)) {
            self.socks.push(sock.clone());
        }
    }

    /// Sleep until something happens on a registered socket. Call it holding no lock.
    pub fn sleep(&self, ctx: &mut Context) -> Woke {
        for sock in &self.socks {
            super::thread::watch(sock);
        }
        let ms = match self.until {
            None => INFINITE,
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Woke::TimedOut;
                }
                u32::try_from(left.as_micros().div_ceil(1000))
                    .unwrap_or(INFINITE)
                    .min(INFINITE - 1)
            }
        };
        let before = crate::last_error::read_last_error(ctx);
        let r = crate::kernel32::wait_handles_ex(ctx, &[self.event], false, ms, true);
        crate::kernel32::set_last_error(before);
        if r == crate::kernel32::WAIT_TIMEOUT {
            Woke::TimedOut
        } else {
            Woke::Again
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        for sock in &self.socks {
            let host = {
                let mut s = sock.lock();
                s.waiters.retain(|w| w.id != self.id);
                if self
                    .sending
                    .as_ref()
                    .is_some_and(|it| Arc::ptr_eq(it, sock))
                {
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
                // No lingering: this may be a terminated thread's unwind.
                drop(host);
            }
        }
        crate::kernel32::close(self.event);
    }
}
