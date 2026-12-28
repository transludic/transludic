//! The calls both kinds of socket have, and the loop every blocking call goes through. Each
//! returns what the export returns, with the last error set as the recorded implementation
//! leaves it (kernel32/testdata/sock_*.wine.txt).

use super::addr::{self, Reach, Use};
use super::bcast;
use super::errors::*;
use super::names;
use super::sock::{self, Socket, State, Tcp, done, fail};
use super::sys::{self, Want};
use super::wait::{Waiting, Woke};
use super::wsa::Bufs;
use super::{tcp, udp, wait};
use runtime::Context;
use std::net::IpAddr;
use std::sync::Arc;

const FIONBIO: u32 = 0x8004_667e;
const FIONREAD: u32 = 0x4004_667f;
const SIOCATMARK: u32 = 0x4004_7307;
const FIOASYNC: u32 = 0x8004_667d;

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
                if let Some(w) = &waiting {
                    match w.sleep(ctx) {
                        Woke::Again => {}
                        Woke::TimedOut => return Err(WSAETIMEDOUT),
                        Woke::NoThread => return Err(WSAENOBUFS),
                    }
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

/// The error for a port that is held: a socket that asked to share it (SO_REUSEADDR) and may
/// not is told WSAEACCES (sock_opt).
fn in_use(s: &State) -> u32 {
    if s.opts.reuseaddr {
        WSAEACCES
    } else {
        WSAEADDRINUSE
    }
}

/// The program's stream socket `mine` may not bind `port` at `ip` (None: any address) because
/// another of them holds it. The host doesn't decide this: every stream socket there has
/// SO_REUSEADDR (sys.rs), so Linux refuses only a second listener.
///
/// A socket holds its port while it listens, or once it is bound otherwise than by accept
/// (Microsoft, "Using SO_REUSEADDR and SO_EXCLUSIVEADDRUSE",
/// learn.microsoft.com/en-us/windows/win32/winsock/using-so-reuseaddr-and-so-exclusiveaddruse:
/// an accepted connection keeps only an SO_EXCLUSIVEADDRUSE socket from binding again). Two share it only if both asked to and
/// neither listens (sock_opt).
///
/// The wildcard address and a specific one on the same port are refused, as sock_opt records
/// and Windows XP does. Microsoft's page has a table for Windows Server 2003 and later in which
/// some such binds succeed.
fn port_taken(mine: &Arc<Socket>, reuse: bool, ip: Option<IpAddr>, port: u16) -> bool {
    for other in crate::kernel32::socket_handles()
        .into_iter()
        .filter_map(crate::kernel32::socket_of)
        .filter(|other| other.stream && other.v6 == mine.v6 && !Arc::ptr_eq(other, mine))
    {
        let s = other.lock();
        let listens = s.tcp() == Tcp::Listening;
        if !listens && (!s.bound || s.accepted) {
            continue;
        }
        let Some(at) = s.host.as_ref().and_then(|h| h.local_addr().ok()) else {
            continue;
        };
        let held = (!s.any && !at.ip().is_unspecified()).then(|| at.ip());
        let apart = matches!((ip, held), (Some(a), Some(b)) if a != b);
        if at.port() != port || apart || (reuse && s.opts.reuseaddr && !listens) {
            continue;
        }
        if ip.is_some() != held.is_some() {
            crate::faked::faked!(
                "ws2_32",
                "bind: the wildcard and a specific address on one port: refused, as Windows XP does"
            );
        }
        return true;
    }
    false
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
    // Before this socket is locked: the check locks the others, one at a time.
    if sock.stream && at.port() != 0 {
        let (bound, reuse, refused) = {
            let s = sock.lock();
            (s.bound, s.opts.reuseaddr, in_use(&s))
        };
        let ip = (!to.ip().is_unspecified()).then(|| at.ip());
        if !bound && port_taken(sock, reuse, ip, at.port()) {
            return Err(refused);
        }
    }
    let mut s = sock.lock();
    if s.bound {
        return Err(WSAEINVAL);
    }
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    let result = host.bind(&at);
    // Elsewhere than on Linux, a port whose old connections linger needs SO_REUSEADDR now.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let result = match result {
        Err(libc::EADDRINUSE) if sock.stream => host.reuse_address().and_then(|()| host.bind(&at)),
        other => other,
    };
    match result {
        Ok(()) => {
            s.bound = true;
            s.any = to.ip().is_unspecified();
            if !sock.stream
                && reach() == Reach::Host
                && let Ok(bound) = host.local_addr()
            {
                bcast::setup(&host, bound);
            }
            Ok(done(0))
        }
        Err(e) if from_errno(e) == WSAEADDRINUSE => Err(in_use(&s)),
        Err(e) => Err(from_errno(e)),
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
        let kept = if s.tcp() == Tcp::Failed {
            s.local
        } else {
            None
        };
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
        let connected = !sock.stream || matches!(s.tcp(), Tcp::Connected | Tcp::Connecting);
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
    if sock.stream && !matches!(s.tcp(), Tcp::Connected | Tcp::Connecting) {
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

/// FIONREAD. A datagram socket: every queued datagram's bytes (Microsoft: FIONREAD).
fn available(sock: &Arc<Socket>) -> Result<u32, u32> {
    let mut s = sock.lock();
    tcp::settle(sock, &mut s);
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    Ok(if s.reset {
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
    })
}

/// SIOCATMARK. TRUE: no out-of-band data waits (Wine's sock.c check_fionread_siocatmark).
fn at_mark(sock: &Arc<Socket>) -> Result<u32, u32> {
    if !sock.stream {
        return Err(WSAEINVAL);
    }
    let s = sock.lock();
    let host = s.host.as_ref().ok_or(WSAENOTSOCK)?;
    let want = Want {
        except: true,
        ..Want::default()
    };
    let ready = sys::poll(&[(host, want)], None, 0).map_err(from_errno)?;
    Ok(u32::from(!ready.first().is_some_and(|r| r.except)))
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
        FIONREAD => {
            let n = available(sock)?;
            put_u32(ctx, argp, n)?;
        }
        SIOCATMARK => {
            let v = at_mark(sock)?;
            put_u32(ctx, argp, v)?;
        }
        // Refused (sock_opt).
        FIOASYNC => return Err(WSAEOPNOTSUPP),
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
        Some(sock) if sock.stream => ret(tcp::send(ctx, &sock, Bufs::One(buf, len), flags)),
        Some(sock) => ret(udp::send_to(ctx, &sock, Bufs::One(buf, len), flags, None)),
    }
}

pub fn recv(ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    match sock::get(s) {
        None => sock::SOCKET_ERROR,
        Some(sock) if sock.stream => ret(tcp::recv(ctx, &sock, Bufs::One(buf, len), flags)),
        Some(sock) => ret(udp::recv_from(ctx, &sock, Bufs::One(buf, len), flags, None)),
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
        Some(sock) if sock.stream => ret(tcp::send(ctx, &sock, Bufs::One(buf, len), flags)),
        Some(sock) => {
            let to = (to != 0).then_some((to, tolen as u32));
            ret(udp::send_to(ctx, &sock, Bufs::One(buf, len), flags, to))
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
        Some(sock) if sock.stream => ret(tcp::recv(ctx, &sock, Bufs::One(buf, len), flags)),
        Some(sock) => {
            let from = (from != 0).then_some((from, fromlen));
            ret(udp::recv_from(ctx, &sock, Bufs::One(buf, len), flags, from))
        }
    }
}

const SIO_GET_INTERFACE_LIST: u32 = 0x4004_747f;
const SIO_KEEPALIVE_VALS: u32 = 0x9800_0004;
const SIO_GET_EXTENSION_FUNCTION_POINTER: u32 = 0xc800_0006;

/// WSAIoctl's arguments after the socket.
pub struct Ioctl {
    pub code: u32,
    pub input: u32,
    pub input_len: u32,
    pub output: u32,
    pub output_len: u32,
    pub returned: u32,
    pub overlapped: u32,
    pub completion: u32,
}

/// WSAIoctl on a host socket (sock_opt).
pub fn wsa_ioctl(ctx: &mut Context, s: u32, args: Ioctl) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    ret(do_wsa_ioctl(ctx, &sock, &args).map(|()| done(0)))
}

fn do_wsa_ioctl(ctx: &mut Context, sock: &Arc<Socket>, args: &Ioctl) -> Result<(), u32> {
    let code = args.code;
    if args.overlapped != 0 || args.completion != 0 {
        crate::faked::faked!(
            "ws2_32",
            "WSAIoctl {code:#x} with an OVERLAPPED or a completion routine: WSAEOPNOTSUPP"
        );
        return Err(WSAEOPNOTSUPP);
    }
    if args.returned == 0 {
        return Err(WSAEFAULT);
    }
    match code {
        FIONBIO => {
            if args.input_len < 4 {
                return Err(WSAEFAULT);
            }
            do_ioctl(ctx, sock, code, args.input)?;
            put_u32(ctx, args.returned, 0)
        }
        FIONREAD | SIOCATMARK => {
            if args.output_len < 4 {
                return Err(WSAEFAULT);
            }
            do_ioctl(ctx, sock, code, args.output)?;
            put_u32(ctx, args.returned, 4)
        }
        udp::SIO_UDP_CONNRESET => {
            udp::set_connreset(ctx, sock, args.input, args.input_len)?;
            put_u32(ctx, args.returned, 0)
        }
        SIO_GET_INTERFACE_LIST => {
            put_u32(ctx, args.returned, 0)?;
            let list = names::interface_list(reach());
            let n = u32::try_from(list.len()).map_err(|_| WSAEFAULT)?;
            if args.output_len < n || !crate::guest::write_user(&mut ctx.memory, args.output, &list)
            {
                return Err(WSAEFAULT);
            }
            put_u32(ctx, args.returned, n)
        }
        SIO_KEEPALIVE_VALS => {
            put_u32(ctx, args.returned, 0)?;
            keepalive_vals(ctx, sock, args.input, args.input_len)
        }
        SIO_GET_EXTENSION_FUNCTION_POINTER => {
            put_u32(ctx, args.returned, 0)?;
            crate::faked::faked!(
                "ws2_32",
                "no AcceptEx, ConnectEx or other extension function on a host socket: \
                 WSAEOPNOTSUPP"
            );
            Err(WSAEOPNOTSUPP)
        }
        _ => {
            put_u32(ctx, args.returned, 0)?;
            crate::faked::faked!("ws2_32", "WSAIoctl {code:#x}: WSAEOPNOTSUPP");
            Err(WSAEOPNOTSUPP)
        }
    }
}

/// SIO_KEEPALIVE_VALS: struct tcp_keepalive {on, milliseconds idle, milliseconds between}.
fn keepalive_vals(ctx: &Context, sock: &Arc<Socket>, at: u32, len: u32) -> Result<(), u32> {
    if !sock.stream {
        return Err(WSAEINVAL);
    }
    if len < 12 {
        return Err(WSAEFAULT);
    }
    let b = crate::guest::user_bytes(&ctx.memory, at, 12).ok_or(WSAEFAULT)?;
    let word = |i| u32::from_le_bytes(addr::bytes_at(b, i));
    let (on, idle, interval) = (word(0) != 0, word(4), word(8));
    let (idle, interval) = (idle.div_ceil(1000), interval.div_ceil(1000));
    let mut s = sock.lock();
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    host.set_keepalive(on).map_err(from_errno)?;
    if on {
        host.set_keep_idle(idle).map_err(from_errno)?;
        host.set_keep_interval(interval).map_err(from_errno)?;
    }
    s.opts.keep_alive(on, idle, interval);
    Ok(())
}
