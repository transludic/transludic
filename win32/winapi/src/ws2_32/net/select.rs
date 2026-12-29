//! select and __WSAFDIsSet on host sockets. There is no limit on a set's size (FD_SETSIZE is
//! the program's array, not Winsock's), a ready socket comes back once per set, and nothing of a
//! size the program chooses is allocated: only each distinct socket is remembered
//! (kernel32/testdata/sock_select.wine.txt).

use super::addr::bytes_at;
use super::errors::*;
use super::sock::{Socket, State, Tcp, done, fail};
use super::sys::{self, Want};
use super::tcp;
use super::wait::{Waiting, Woke};
use runtime::Context;
use std::collections::HashMap;
use std::sync::Arc;

const READ: usize = 0;
const WRITE: usize = 1;
const EXCEPT: usize = 2;

/// Where an fd_set's array starts and how long an entry (a SOCKET) is.
fn layout(ctx: &Context) -> (u32, u32) {
    let pointer = crate::guest::ptr_size(ctx);
    (pointer, pointer)
}

/// The fd_count at `set`, once the whole set is known to be the program's memory.
fn count(ctx: &Context, set: u32, write: bool) -> Result<u32, u32> {
    let (start, size) = layout(ctx);
    let read = |at: u32, len: u32| {
        if !crate::kernel32::vprot::range_allows(at, len, write) {
            return Err(WSAEFAULT);
        }
        crate::guest::user_bytes(&ctx.memory, at, len as usize).ok_or(WSAEFAULT)
    };
    let b = read(set, 4)?;
    let n = u32::from_le_bytes(bytes_at(b, 0));
    if n != 0 {
        let len = n.checked_mul(size).ok_or(WSAEFAULT)?;
        read(set.checked_add(start).ok_or(WSAEFAULT)?, len)?;
    }
    Ok(n)
}

/// Entry `i` of a set that `count` has checked.
fn entry(ctx: &Context, set: u32, i: u32) -> u64 {
    let (start, size) = layout(ctx);
    let at = set
        .saturating_add(start)
        .saturating_add(i.saturating_mul(size));
    let mut b = [0u8; 8];
    if let Some(src) = crate::guest::user_bytes(&ctx.memory, at, size as usize) {
        for (to, from) in b.iter_mut().zip(src) {
            *to = *from;
        }
    }
    u64::from_le_bytes(b)
}

struct Asked {
    sock: Arc<Socket>,
    handle: u64,
    sets: [bool; 3],
    ready: [bool; 3],
    written: [bool; 3],
}

/// Each distinct socket of the three sets, in the order first met.
struct Sockets {
    all: Vec<Asked>,
    by_handle: HashMap<u64, usize>,
}

fn gather(ctx: &Context, sets: [u32; 3]) -> Result<Sockets, u32> {
    let mut socks = Sockets {
        all: Vec::new(),
        by_handle: HashMap::new(),
    };
    for (k, &set) in sets.iter().enumerate() {
        if set == 0 {
            continue;
        }
        for i in 0..count(ctx, set, true)? {
            let handle = entry(ctx, set, i);
            let at = match socks.by_handle.get(&handle) {
                Some(&at) => at,
                None => {
                    let sock = u32::try_from(handle)
                        .ok()
                        .and_then(|h| crate::kernel32::socket_of(crate::HANDLE::from_raw(h)))
                        .ok_or(WSAENOTSOCK)?;
                    let at = socks.all.len();
                    socks.all.push(Asked {
                        sock,
                        handle,
                        sets: [false; 3],
                        ready: [false; 3],
                        written: [false; 3],
                    });
                    socks.by_handle.insert(handle, at);
                    at
                }
            };
            if let Some(asked) = socks.all.get_mut(at).and_then(|a| a.sets.get_mut(k)) {
                *asked = true;
            }
        }
    }
    Ok(socks)
}

/// Which of read, write and except hold for `sock` now.
fn now(sock: &Socket, s: &mut State, sets: [bool; 3]) -> [bool; 3] {
    tcp::settle(sock, s);
    if s.closing {
        // A socket closed under a select stays in its read set (sock_select). A select that
        // didn't ask to read ends too.
        return if sets[READ] {
            [true, false, false]
        } else {
            sets
        };
    }
    let Some(host) = &s.host else {
        return [false; 3];
    };
    if sock.stream {
        match s.tcp() {
            Tcp::Idle | Tcp::Connecting => return [false; 3],
            Tcp::Failed => return [false, false, true],
            Tcp::Listening | Tcp::Connected => {}
        }
    }
    // A connection WSAAccept put off is not in the host's queue any more.
    if !s.deferred.is_empty() {
        return [true, false, false];
    }
    let want = Want {
        read: true,
        write: true,
        except: sock.stream && !s.oob_inline,
        closed: false,
    };
    let Ok(ready) = sys::poll(&[(host, want)], None, 0) else {
        return [false; 3];
    };
    let Some(r) = ready.first().copied() else {
        return [false; 3];
    };
    if !sock.stream {
        // A closed port's report makes the next receive fail: readable, and kept for that
        // receive. Any other (a machine that is gone), and all of them with SIO_UDP_CONNRESET
        // off, leave nothing to receive: a program that then calls recvfrom would sleep.
        if r.error {
            let refused = host.take_refusals();
            s.port_reset |= refused && s.connreset;
        }
        let report = s.connreset && s.port_reset;
        return [r.read || report, r.write, false];
    }
    if s.tcp() == Tcp::Listening {
        return [r.read, false, false];
    }
    let over = r.hup || r.error || s.reset;
    let read = over || (sets[READ] && r.read && tcp::readable(s));
    [read, r.write || over, r.except]
}

/// Look at every socket; with `waiting`, register each in the same hold of its lock. True if
/// one is ready in a set it is in.
fn look(socks: &mut Sockets, mut waiting: Option<&mut Waiting>) -> bool {
    let mut any = false;
    for a in &mut socks.all {
        let mut s = a.sock.lock();
        let ready = now(&a.sock, &mut s, a.sets);
        for ((out, asked), holds) in a.ready.iter_mut().zip(a.sets).zip(ready) {
            *out = asked && holds;
            any |= *out;
        }
        if let Some(w) = waiting.as_deref_mut() {
            let want = Want {
                read: a.sets[READ],
                write: a.sets[WRITE],
                except: a.sets[EXCEPT] && !s.oob_inline,
                closed: false,
            };
            w.register(&a.sock, &mut s, want, false);
        }
    }
    any
}

/// Leave in each set the sockets that are ready in it; how many in all.
fn answer(ctx: &mut Context, sets: [u32; 3], socks: &mut Sockets) -> Result<i32, u32> {
    // Checked again: the wait is over, and the memory may have changed.
    for &set in &sets {
        if set != 0 {
            count(ctx, set, true)?;
        }
    }
    let (start, size) = layout(ctx);
    let mut total = 0i32;
    for (k, &set) in sets.iter().enumerate() {
        if set == 0 {
            continue;
        }
        let mut kept = 0u32;
        for i in 0..count(ctx, set, true)? {
            let handle = entry(ctx, set, i);
            let Some(&at) = socks.by_handle.get(&handle) else {
                continue;
            };
            let Some(a) = socks.all.get_mut(at) else {
                continue;
            };
            if a.ready.get(k) == Some(&true)
                && a.written
                    .get_mut(k)
                    .is_some_and(|w| !std::mem::replace(w, true))
            {
                let to = set
                    .saturating_add(start)
                    .saturating_add(kept.saturating_mul(size));
                let bytes = a.handle.to_le_bytes();
                let bytes = bytes.get(..size as usize).unwrap_or(&bytes);
                crate::guest::write_user(&mut ctx.memory, to, bytes);
                kept = kept.saturating_add(1);
            }
        }
        crate::guest::write_user(&mut ctx.memory, set, &kept.to_le_bytes());
        total = total.saturating_add(i32::try_from(kept).unwrap_or(i32::MAX));
    }
    Ok(total)
}

/// The timeval at `at` in milliseconds, rounded up; a negative time is none.
fn milliseconds(ctx: &Context, at: u32) -> Result<u64, u32> {
    if !crate::kernel32::vprot::range_allows(at, 8, false) {
        return Err(WSAEFAULT);
    }
    let b = crate::guest::user_bytes(&ctx.memory, at, 8).ok_or(WSAEFAULT)?;
    let sec = i32::from_le_bytes(bytes_at(b, 0));
    let usec = i32::from_le_bytes(bytes_at(b, 4));
    let micros = i64::from(sec)
        .saturating_mul(1_000_000)
        .saturating_add(i64::from(usec));
    Ok(u64::try_from(micros).unwrap_or(0).div_ceil(1000))
}

fn run(ctx: &mut Context, sets: [u32; 3], timeout: u32) -> Result<i32, u32> {
    let mut socks = gather(ctx, sets)?;
    if socks.all.is_empty() {
        return Err(WSAEINVAL);
    }
    let ms = match timeout {
        0 => None,
        at => Some(milliseconds(ctx, at)?),
    };
    if look(&mut socks, None) || ms == Some(0) {
        return answer(ctx, sets, &mut socks);
    }
    let mut waiting = Waiting::new(ctx, ms);
    while !look(&mut socks, Some(&mut waiting)) {
        match waiting.sleep(ctx) {
            Woke::Again => {}
            Woke::TimedOut => break,
            Woke::NoThread => return Err(WSAENOBUFS),
        }
    }
    answer(ctx, sets, &mut socks)
}

pub fn select(ctx: &mut Context, read: u32, write: u32, except: u32, timeout: u32) -> i32 {
    match run(ctx, [read, write, except], timeout) {
        Ok(n) => done(n),
        Err(e) => fail(e),
    }
}

/// Whether socket `s` is among the set's first fd_count entries.
pub fn is_set(ctx: &Context, s: u32, set: u32) -> bool {
    let Ok(n) = count(ctx, set, false) else {
        return false;
    };
    (0..n).any(|i| entry(ctx, set, i) == u64::from(s))
}
