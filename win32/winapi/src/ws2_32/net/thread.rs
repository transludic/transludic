//! The network thread: it polls the host sockets that have blocked calls, and wakes those
//! calls through their events. It runs no program code, never takes a turn, and holds a
//! socket's lock only to look at its waiters.

use super::sock::{Socket, Tcp};
use super::sys::{HostSocket, Ready, Wake, Want};
use crate::HANDLE;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

struct List {
    sockets: Vec<Arc<Socket>>,
    /// Times the thread has come back to the list: what it polled before is let go.
    round: u64,
    wake: Option<Arc<Wake>>,
}

static LIST: Mutex<List> = Mutex::new(List {
    sockets: Vec::new(),
    round: 0,
    wake: None,
});
static ROUNDS: Condvar = Condvar::new();

fn list() -> MutexGuard<'static, List> {
    LIST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Poll `sock` for its waiters from now on. Starts the thread the first time.
pub fn watch(sock: &Arc<Socket>) {
    let mut l = list();
    if !l.sockets.iter().any(|s| Arc::ptr_eq(s, sock)) {
        l.sockets.push(sock.clone());
    }
    if l.wake.is_none() {
        let wake = match Wake::new() {
            Ok(wake) => Arc::new(wake),
            Err(e) => {
                log::error!("sockets: no wake pipe (errno {e}): blocking calls won't wake");
                return;
            }
        };
        let theirs = wake.clone();
        match std::thread::Builder::new()
            .name("sockets".into())
            .spawn(move || run(&theirs))
        {
            Ok(_) => l.wake = Some(wake),
            Err(e) => log::error!("sockets: no network thread: {e}"),
        }
    }
    if let Some(wake) = &l.wake {
        wake.wake();
    }
}

/// Stop polling `sock`, and return once the thread no longer holds its descriptor. Call it
/// holding no lock.
pub fn forget(sock: &Arc<Socket>) {
    let mut l = list();
    let before = l.sockets.len();
    l.sockets.retain(|s| !Arc::ptr_eq(s, sock));
    if l.sockets.len() == before {
        return;
    }
    let round = l.round;
    if let Some(wake) = &l.wake {
        wake.wake();
    }
    while l.round == round {
        l = ROUNDS.wait(l).unwrap_or_else(PoisonError::into_inner);
    }
}

/// The union of what the waiters of `sock` wait for, with its descriptor.
fn wanted(sock: &Socket) -> Option<(Arc<HostSocket>, Want)> {
    let s = sock.lock();
    // A stream that was never connected reports a hang-up at once, and one that is over has no
    // more to report.
    if sock.stream && (s.hung_up || matches!(s.tcp, Tcp::Idle | Tcp::Failed)) {
        return None;
    }
    let mut want = Want::default();
    for w in &s.waiters {
        want.read |= w.want.read;
        want.write |= w.want.write;
        // A datagram socket has no out-of-band data, and would report its errors for ever.
        want.except |= w.want.except && sock.stream;
    }
    if want == Want::default() {
        return None;
    }
    Some((s.host.clone()?, want))
}

/// Take the waiters of `sock` that `r` answers.
fn answered(sock: &Socket, r: Ready) -> Vec<HANDLE> {
    let mut s = sock.lock();
    if r.hup && sock.stream && s.tcp == Tcp::Connected {
        s.hung_up = true;
    }
    let mut events = Vec::new();
    s.waiters.retain(|w| {
        let hit = r.error
            || r.hup
            || (w.want.read && r.read)
            || (w.want.write && r.write)
            || (w.want.except && r.except);
        if hit {
            events.push(w.event);
        }
        !hit
    });
    events
}

fn run(wake: &Wake) {
    loop {
        let sockets = {
            let mut l = list();
            l.round = l.round.wrapping_add(1);
            ROUNDS.notify_all();
            l.sockets.clone()
        };
        // The descriptor clones live until the next round, which `forget` waits for.
        let polled: Vec<(&Arc<Socket>, Arc<HostSocket>, Want)> = sockets
            .iter()
            .filter_map(|sock| wanted(sock).map(|(host, want)| (sock, host, want)))
            .collect();
        let set: Vec<(&HostSocket, Want)> = polled
            .iter()
            .map(|(_, host, want)| (&**host, *want))
            .collect();
        let ready = match super::sys::poll(&set, Some(wake), -1) {
            Ok(ready) => ready,
            Err(e) => {
                log::error!("sockets: poll failed (errno {e})");
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        wake.drain();
        for ((sock, ..), r) in polled.iter().zip(ready) {
            if r != Ready::default() {
                for event in answered(sock, r) {
                    crate::kernel32::signal_event(event);
                }
            }
        }
    }
}
