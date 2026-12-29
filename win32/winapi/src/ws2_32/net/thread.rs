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

/// The thread's wake pipe and the thread.
fn start() -> Result<Arc<Wake>, String> {
    let wake = Arc::new(Wake::new().map_err(|e| format!("no wake pipe (errno {e})"))?);
    let theirs = wake.clone();
    std::thread::Builder::new()
        .name("sockets".into())
        .spawn(move || run(&theirs))
        .map_err(|e| format!("no network thread: {e}"))?;
    Ok(wake)
}

/// Poll `sock` for its waiters from now on. Starts the thread the first time; false if that
/// fails, and then the socket is on no list (nobody would ever let go of it for `forget`).
#[must_use]
pub fn watch(sock: &Arc<Socket>) -> bool {
    let mut l = list();
    let wake = match &l.wake {
        Some(wake) => wake.clone(),
        None => match start() {
            Ok(wake) => {
                l.wake = Some(wake.clone());
                wake
            }
            Err(e) => {
                log::error!("sockets: {e}: a blocking call fails");
                return false;
            }
        },
    };
    if !l.sockets.iter().any(|s| Arc::ptr_eq(s, sock)) {
        l.sockets.push(sock.clone());
    }
    wake.wake();
    true
}

/// Have the thread look at its sockets again: what one of them waits for may have changed.
pub fn rewatch() {
    if let Some(wake) = &list().wake {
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
    if sock.stream && (s.hung_up || matches!(s.tcp(), Tcp::Idle | Tcp::Failed)) {
        return None;
    }
    let mut want = Want::default();
    for w in &s.waiters {
        want.read |= w.want.read;
        want.write |= w.want.write;
        // A datagram socket has no out-of-band data, and would report its errors for ever.
        want.except |= w.want.except && sock.stream;
    }
    // The end of the other side's sending ends a wait for out-of-band data. It stays true, so
    // it is asked for until it has been seen.
    want.closed = want.except && !s.peer_closed;
    if want == Want::default() {
        return None;
    }
    Some((s.host.clone()?, want))
}

/// How long the thread rests when all the host reported was "readable" with nothing to receive
/// (tcp::readable): the host goes on saying so at once until more comes.
const REST_MS: i32 = 10;

/// Take the waiters of `sock` that `r` answers. The flag: `r` said readable, and nothing is there.
fn answered(sock: &Socket, mut r: Ready) -> (Vec<HANDLE>, bool) {
    let mut s = sock.lock();
    let empty = sock.stream && r.read && !r.error && !r.hup && !super::tcp::readable(&mut s);
    r.read &= !empty;
    if r.hup && sock.stream && s.tcp() == Tcp::Connected {
        s.hung_up = true;
    }
    if r.closed {
        s.peer_closed = true;
    }
    let mut events = Vec::new();
    s.waiters.retain(|w| {
        let hit = r.error
            || r.hup
            || (w.want.read && r.read)
            || (w.want.write && r.write)
            || (w.want.except && (r.except || r.closed));
        if hit {
            events.push(w.event);
        }
        !hit
    });
    (events, empty)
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
        let (mut signalled, mut empty) = (false, false);
        for ((sock, ..), r) in polled.iter().zip(ready) {
            if r != Ready::default() {
                let (events, nothing_there) = answered(sock, r);
                empty |= nothing_there;
                for event in events {
                    signalled = true;
                    crate::kernel32::signal_event(event);
                }
            }
        }
        if empty && !signalled {
            // Anything asked of the thread meanwhile ends the rest.
            let _ = super::sys::poll(&[], Some(wake), REST_MS);
        }
    }
}
