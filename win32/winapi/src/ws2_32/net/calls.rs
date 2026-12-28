//! The calls both kinds of socket have, and the loop every blocking call goes through. Each
//! returns what the export returns, with the last error set as the recorded implementation
//! leaves it (kernel32/testdata/sock_*.wine.txt).

use super::addr::{self, Reach, Use};
use super::errors::*;
use super::sock::{self, Socket, State, Tcp, done, fail};
use super::sys::{self, Want};
use super::wait::{Waiting, Woke};
use super::{tcp, udp, wait};
use runtime::Context;
use std::sync::Arc;

const FIONBIO: u32 = 0x8004_667e;
const FIONREAD: u32 = 0x4004_667f;
const SIOCATMARK: u32 = 0x4004_7307;

pub const MSG_OOB: i32 = 1;
pub const MSG_PEEK: i32 = 2;
pub const MSG_WAITALL: i32 = 8;
pub const MSG_PARTIAL: i32 = 0x8000;

/// The flags a receive takes: Microsoft's four and MSG_DONTROUTE, and those the recorded
/// receives succeed with (0x10, 0x100, 0x2000_0000: sock_tcp, sock_udp). Any other is
/// WSAEINVAL (Microsoft: recv).
pub fn check_flags(flags: i32) -> Result<(), u32> {
    const KNOWN: i32 =
        MSG_OOB | MSG_PEEK | 4 | MSG_WAITALL | 0x10 | 0x100 | MSG_PARTIAL | 0x2000_0000;
    if flags & !KNOWN != 0 {
        return Err(WSAEINVAL);
    }
    Ok(())
}

/// What one try under the socket's lock came to.
pub enum Step<T> {
    Done(T),
    /// The host has nothing yet.
    Wait(Want),
}

/// Who is trying, and how a wait of theirs ends.
pub struct Blocking {
    /// SO_RCVTIMEO or SO_SNDTIMEO applies, and is this (milliseconds, 0 none).
    pub timeout: fn(&State) -> u32,
    /// The error of a call whose socket is closed under it.
    pub closed: u32,
    /// A send goes on after closesocket.
    pub send: bool,
    /// A socket set non-blocking gets WSAEWOULDBLOCK instead of the wait. (False only for a
    /// connect, which answers for itself.)
    pub nonblocking_fails: bool,
}

pub const NO_TIMEOUT: fn(&State) -> u32 = |_| 0;

/// Run `attempt` under the socket's lock until it has an answer; while the host has nothing and
/// the socket blocks, sleep. `attempt` sees the program's memory as it is after each sleep.
pub fn block<T>(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    how: Blocking,
    mut attempt: impl FnMut(&mut Context, &mut State) -> Result<Step<T>, u32>,
) -> Result<T, u32> {
    let mut waiting: Option<Waiting> = None;
    loop {
        let timeout = {
            // Declared after `waiting`: unlocked before `waiting` is dropped on every path.
            let mut s = sock.lock();
            if s.closing && (!how.send || s.host.is_none()) {
                return Err(if waiting.is_some() {
                    how.closed
                } else {
                    WSAENOTSOCK
                });
            }
            let want = match attempt(ctx, &mut s)? {
                Step::Done(v) => return Ok(v),
                Step::Wait(want) => want,
            };
            if s.nonblocking && how.nonblocking_fails {
                return Err(WSAEWOULDBLOCK);
            }
            match &mut waiting {
                Some(w) => {
                    w.register(sock, &mut s, want, how.send);
                    None
                }
                None => Some((how.timeout)(&s)),
            }
        };
        match timeout {
            // The event is made with no lock held; then try again, and register in the same
            // hold of the lock.
            Some(ms) => {
                let ms = (ms != 0).then_some(u64::from(ms));
                waiting = Some(wait::Waiting::new(ctx, ms));
            }
            None => {
                if let Some(w) = &waiting
                    && w.sleep(ctx) == Woke::TimedOut
                {
                    return Err(WSAETIMEDOUT);
                }
            }
        }
    }
}

/// The reach of the running network; a call gets here only while one runs.
pub fn reach() -> Reach {
    sock::reach().unwrap_or(Reach::Loopback)
}

fn ret(r: Result<i32, u32>) -> i32 {
    match r {
        Ok(v) => v,
        Err(e) => fail(e),
    }
}

/// Another of the program's stream sockets holds `port`.
fn port_taken(mine: &Arc<Socket>, port: u16) -> bool {
    crate::kernel32::socket_handles()
        .into_iter()
        .filter_map(crate::kernel32::socket_of)
        .filter(|other| other.stream && !Arc::ptr_eq(other, mine))
        .any(|other| {
            let s = other.lock();
            s.host
                .as_ref()
                .and_then(|h| h.local_addr().ok())
                .is_some_and(|at| at.port() == port)
        })
}

pub fn bind(ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    let Ok(len) = u32::try_from(namelen) else {
        return fail(WSAENOBUFS);
    };
    ret(do_bind(ctx, &sock, name, len))
}

fn do_bind(ctx: &mut Context, sock: &Arc<Socket>, name: u32, len: u32) -> Result<i32, u32> {
    let to = addr::read(ctx, name, len, sock.v6, WSAEAFNOSUPPORT)?;
    let at = addr::route(reach(), Use::Bind, to, false)?;
    let mut reused = false;
    loop {
        let mut s = sock.lock();
        if s.bound {
            return Err(WSAEINVAL);
        }
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        match host.bind(&at) {
            Ok(()) => {
                s.bound = true;
                s.any = to.ip().is_unspecified();
                return Ok(done(0));
            }
            // Windows lets a port be bound again while connections of a closed listener
            // linger on it; the host only with SO_REUSEADDR, set where none of ours holds it.
            Err(e) if from_errno(e) == WSAEADDRINUSE && sock.stream && !reused => {
                drop(s);
                if at.port() == 0 || port_taken(sock, at.port()) {
                    return Err(WSAEADDRINUSE);
                }
                host.reuse_address().map_err(from_errno)?;
                reused = true;
            }
            Err(e) => return Err(from_errno(e)),
        }
    }
}

pub fn getsockname(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    let at = {
        let s = sock.lock();
        if !s.bound {
            return fail(WSAEINVAL);
        }
        // A refused connect gives the host's port back; Windows keeps the name.
        let kept = if s.tcp == Tcp::Failed { s.local } else { None };
        let at = match (kept, &s.host) {
            (Some(at), _) => at,
            (None, Some(host)) => match host.local_addr() {
                Ok(at) => at,
                Err(e) => return fail(from_errno(e)),
            },
            (None, None) => return fail(WSAENOTSOCK),
        };
        sock::shown_name(&s, at)
    };
    sock::put_name(ctx, name, namelen, &at)
}

pub fn getpeername(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    let peer = {
        let mut s = sock.lock();
        tcp::settle(&sock, &mut s);
        let connected = !sock.stream || matches!(s.tcp, Tcp::Connected | Tcp::Connecting);
        s.peer.filter(|_| connected)
    };
    match peer {
        Some(at) => sock::put_name(ctx, name, namelen, &at),
        None => fail(WSAENOTCONN),
    }
}

pub fn shutdown(_ctx: &mut Context, s: u32, how: i32) -> i32 {
    const SD_RECEIVE: i32 = 0;
    const SD_SEND: i32 = 1;
    const SD_BOTH: i32 = 2;
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    if !matches!(how, SD_RECEIVE | SD_SEND | SD_BOTH) {
        return fail(WSAEINVAL);
    }
    let mut s = sock.lock();
    tcp::settle(&sock, &mut s);
    if sock.stream && !matches!(s.tcp, Tcp::Connected | Tcp::Connecting) {
        return fail(WSAENOTCONN);
    }
    // Receiving is only refused from here on: the host keeps receiving, and a receive already
    // blocked stays blocked (sock_life).
    if how != SD_SEND {
        s.shut_recv = true;
    }
    if how != SD_RECEIVE {
        s.shut_send = true;
        if sock.stream
            && let Some(host) = &s.host
            && let Err(e) = host.shutdown(1)
        {
            log::debug!("shutdown: {}", from_errno(e));
        }
    }
    done(0)
}

/// Store a u_long for the program.
fn put_u32(ctx: &mut Context, at: u32, v: u32) -> Result<(), u32> {
    if !crate::kernel32::vprot::range_allows(at, 4, true)
        || !crate::guest::write_user(&mut ctx.memory, at, &v.to_le_bytes())
    {
        return Err(WSAEFAULT);
    }
    Ok(())
}

pub fn ioctlsocket(ctx: &mut Context, s: u32, cmd: i32, argp: u32) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    ret(do_ioctl(ctx, &sock, cmd as u32, argp))
}

fn do_ioctl(ctx: &mut Context, sock: &Arc<Socket>, cmd: u32, argp: u32) -> Result<i32, u32> {
    match cmd {
        FIONBIO => {
            if !crate::kernel32::vprot::range_allows(argp, 4, false) {
                return Err(WSAEFAULT);
            }
            let b = crate::guest::user_bytes(&ctx.memory, argp, 4).ok_or(WSAEFAULT)?;
            let on = b.iter().any(|&b| b != 0);
            sock.lock().nonblocking = on;
        }
        // A datagram socket: every queued datagram's bytes (Microsoft: FIONREAD).
        FIONREAD => {
            let n = {
                let mut s = sock.lock();
                tcp::settle(sock, &mut s);
                let host = s.host.clone().ok_or(WSAENOTSOCK)?;
                if s.reset {
                    // After a reset there is nothing.
                    0
                } else if sock.stream {
                    // (The host has no count for a listener.)
                    host.readable_bytes().unwrap_or(0)
                } else if let Some((n, report)) = host.queued_bytes() {
                    s.port_reset |= report && s.connreset;
                    n
                } else {
                    crate::faked::faked!(
                        "ws2_32",
                        "FIONREAD on a datagram socket: the first datagram's size only"
                    );
                    host.readable_bytes().unwrap_or(0)
                }
            };
            put_u32(ctx, argp, n)?;
        }
        // TRUE: no out-of-band data waits (Wine's sock.c check_fionread_siocatmark).
        SIOCATMARK => {
            if !sock.stream {
                return Err(WSAEINVAL);
            }
            let waits = {
                let s = sock.lock();
                let host = s.host.as_ref().ok_or(WSAENOTSOCK)?;
                let want = Want {
                    except: true,
                    ..Want::default()
                };
                let ready = sys::poll(&[(host, want)], None, 0).map_err(from_errno)?;
                ready.first().is_some_and(|r| r.except)
            };
            put_u32(ctx, argp, u32::from(!waits))?;
        }
        _ => {
            crate::faked::faked!("ws2_32", "ioctlsocket {cmd:#x}: WSAEOPNOTSUPP");
            return Err(WSAEOPNOTSUPP);
        }
    }
    Ok(done(0))
}

pub fn connect(ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::connect(ctx, &sock, name, namelen as u32)),
        Some(sock) => ret(udp::connect(ctx, &sock, name, namelen as u32)),
    }
}

pub fn listen(_ctx: &mut Context, s: u32, backlog: i32) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::listen(&sock, backlog)),
        Some(_) => fail(WSAEOPNOTSUPP),
    }
}

pub fn accept(ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> u32 {
    let made = match sock::get(s) {
        None => return sock::INVALID_SOCKET,
        Some(sock) if sock.stream => tcp::accept(ctx, &sock, addr, addrlen),
        Some(_) => Err(WSAEOPNOTSUPP),
    };
    made.unwrap_or_else(|e| {
        fail(e);
        sock::INVALID_SOCKET
    })
}

pub fn send(ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::send(ctx, &sock, buf, len, flags)),
        Some(sock) => ret(udp::send_to(ctx, &sock, buf, len, flags, None)),
    }
}

pub fn recv(ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::recv(ctx, &sock, buf, len, flags)),
        Some(sock) => ret(udp::recv_from(ctx, &sock, buf, len, flags, None)),
    }
}

/// sendto. A stream socket's address is ignored.
pub fn sendto(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: i32,
    flags: i32,
    to: u32,
    tolen: i32,
) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::send(ctx, &sock, buf, len, flags)),
        Some(sock) => {
            let to = (to != 0).then_some((to, tolen as u32));
            ret(udp::send_to(ctx, &sock, buf, len, flags, to))
        }
    }
}

/// recvfrom. A stream socket's address is left alone.
pub fn recvfrom(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: i32,
    flags: i32,
    from: u32,
    fromlen: u32,
) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::recv(ctx, &sock, buf, len, flags)),
        Some(sock) => {
            let from = (from != 0).then_some((from, fromlen));
            ret(udp::recv_from(ctx, &sock, buf, len, flags, from))
        }
    }
}

/// WSAIoctl on a host socket, without an OVERLAPPED: SIO_UDP_CONNRESET.
pub fn wsa_ioctl(
    ctx: &mut Context,
    s: u32,
    code: u32,
    input: u32,
    input_len: u32,
    returned: u32,
    overlapped: u32,
    completion: u32,
) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    if code != udp::SIO_UDP_CONNRESET || overlapped != 0 || completion != 0 {
        crate::faked::faked!(
            "ws2_32",
            "WSAIoctl {code:#x} (overlapped {overlapped:#x}): WSAEOPNOTSUPP"
        );
        return fail(WSAEOPNOTSUPP);
    }
    ret(udp::set_connreset(ctx, &sock, input, input_len)
        .and_then(|()| put_u32(ctx, returned, 0))
        .map(|()| done(0)))
}
