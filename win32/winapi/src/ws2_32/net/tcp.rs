//! What only stream sockets do: connect, listen, accept, send, recv.

use super::addr::{self, Use};
use super::calls::{
    Blocking, MSG_OOB, MSG_PARTIAL, MSG_PEEK, MSG_WAITALL, NO_TIMEOUT, Step, block, check_flags,
    reach,
};
use super::errors::*;
use super::sock::{self, Socket, State, Tcp, done};
use super::sys::{self, HostSocket, Want};
use runtime::Context;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

const READ: Want = Want {
    read: true,
    write: false,
    except: false,
};
const WRITE: Want = Want {
    read: false,
    write: true,
    except: false,
};
const EXCEPT: Want = Want {
    read: false,
    write: false,
    except: true,
};

/// Learn how a connect under way ended, or that the connection was reset. `s` is `sock`'s
/// state.
pub fn settle(sock: &Socket, s: &mut State) {
    if !sock.stream {
        return;
    }
    match s.tcp {
        Tcp::Connecting => {}
        Tcp::Connected => return find_reset(s),
        _ => return,
    }
    let Some(host) = &s.host else {
        return;
    };
    let over = sys::poll(&[(host, WRITE)], None, 0)
        .is_ok_and(|ready| ready.first().is_some_and(|r| r.write || r.error || r.hup));
    if !over {
        return;
    }
    match host.take_error() {
        0 => {
            s.tcp = Tcp::Connected;
            s.connected_at = Some(Instant::now());
        }
        e => {
            s.tcp = Tcp::Failed;
            s.so_error = from_errno(e);
        }
    }
}

/// What came in before a reset and wasn't read is lost to the program (sock_life: "abortive"),
/// so look for the reset before reading: the host would give the data first.
fn find_reset(s: &mut State) {
    if s.reset {
        return;
    }
    let Some(host) = &s.host else {
        return;
    };
    let broken = sys::poll(&[(host, Want::default())], None, 0)
        .is_ok_and(|ready| ready.first().is_some_and(|r| r.error));
    if broken && host.take_error() != 0 {
        s.reset = true;
    }
}

pub fn connect(ctx: &mut Context, sock: &Arc<Socket>, name: u32, len: u32) -> Result<i32, u32> {
    {
        let mut s = sock.lock();
        settle(sock, &mut s);
        // The state is checked before the address (sock_tcp: "connect family 23").
        let refused_before = s.tcp == Tcp::Failed;
        match s.tcp {
            Tcp::Listening => return Err(WSAEINVAL),
            Tcp::Connected => return Err(WSAEISCONN),
            Tcp::Connecting => return Err(WSAEALREADY),
            Tcp::Idle | Tcp::Failed => {}
        }
        let to = addr::read(ctx, name, len, sock.v6, WSAEAFNOSUPPORT)?;
        let at = addr::route(reach(), Use::Connect, to, s.broadcast)?;
        s.so_error = 0;
        s.hung_up = false;
        if at.port() == 0 {
            s.tcp = Tcp::Failed;
            s.so_error = WSAECONNREFUSED;
            return Err(WSAECONNREFUSED);
        }
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        let mut started = host.connect(&at);
        // Linux answers the first connect after a failed one with ECONNABORTED, and only
        // then lets the socket start again.
        if refused_before && started == Err(libc::ECONNABORTED) {
            started = host.connect(&at);
        }
        s.bound = true;
        // Connected, getsockname names the address the connection has.
        s.any = false;
        s.local = host.local_addr().ok();
        s.peer = Some(if to.ip().is_unspecified() { at } else { to });
        match started {
            // A success leaves the last error as it was.
            Ok(()) => {
                s.tcp = Tcp::Connected;
                s.connected_at = Some(Instant::now());
                return Ok(0);
            }
            Err(libc::EINPROGRESS) => s.tcp = Tcp::Connecting,
            Err(e) => {
                s.tcp = Tcp::Failed;
                s.so_error = from_errno(e);
                return Err(s.so_error);
            }
        }
        if s.nonblocking {
            return Err(WSAEWOULDBLOCK);
        }
    }
    let how = Blocking {
        timeout: NO_TIMEOUT,
        // No recording of a connect closed under: WSAEINTR, as for a cancelled blocking call.
        closed: WSAEINTR,
        send: false,
        nonblocking_fails: false,
    };
    let before = crate::last_error::read_last_error(ctx);
    block(ctx, sock, how, |_, s| {
        settle(sock, s);
        match s.tcp {
            Tcp::Connected => Ok(Step::Done(())),
            Tcp::Connecting => Ok(Step::Wait(WRITE)),
            _ => Err(s.so_error),
        }
    })?;
    crate::kernel32::set_last_error(before);
    Ok(0)
}

pub fn listen(sock: &Arc<Socket>, backlog: i32) -> Result<i32, u32> {
    let mut s = sock.lock();
    let ok = match s.tcp {
        Tcp::Listening => true,
        Tcp::Idle => s.bound,
        Tcp::Connecting | Tcp::Connected | Tcp::Failed => false,
    };
    if !ok {
        return Err(WSAEINVAL);
    }
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    // Negative is taken as SOMAXCONN is.
    let backlog = if backlog < 0 { 4096 } else { backlog.min(4096) };
    host.listen(backlog).map_err(from_errno)?;
    s.tcp = Tcp::Listening;
    Ok(done(0))
}

pub fn accept(ctx: &mut Context, sock: &Arc<Socket>, addr: u32, addrlen: u32) -> Result<u32, u32> {
    // SO_RCVTIMEO doesn't end an accept (sock_tcp).
    let how = Blocking {
        timeout: NO_TIMEOUT,
        closed: ERROR_OPERATION_ABORTED,
        send: false,
        nonblocking_fails: true,
    };
    let before = crate::last_error::read_last_error(ctx);
    let mut waited = false;
    let (host, from): (HostSocket, SocketAddr) = block(ctx, sock, how, |_, s| {
        if s.tcp != Tcp::Listening {
            return Err(WSAEINVAL);
        }
        let host = s.host.as_ref().ok_or(WSAENOTSOCK)?;
        match host.accept() {
            Ok(pair) => Ok(Step::Done(pair)),
            Err(libc::EAGAIN | libc::ECONNABORTED) => {
                waited = true;
                Ok(Step::Wait(READ))
            }
            Err(e) => Err(from_errno(e)),
        }
    })?;
    let new = Socket::new(sock.v6, true, host);
    let inherited = {
        let s = sock.lock();
        (
            s.nonblocking,
            s.linger_on,
            s.linger_secs,
            s.rcvtimeo,
            s.sndtimeo,
            s.oob_inline,
            s.broadcast,
            s.ttl,
            s.rcvbuf,
            s.opts.clone(),
        )
    };
    {
        let mut n = new.lock();
        (
            n.nonblocking,
            n.linger_on,
            n.linger_secs,
            n.rcvtimeo,
            n.sndtimeo,
            n.oob_inline,
            n.broadcast,
            n.ttl,
            n.rcvbuf,
            n.opts,
        ) = inherited;
        n.connected_at = Some(Instant::now());
        n.tcp = Tcp::Connected;
        n.bound = true;
        n.peer = Some(from);
        n.local = n.host.as_ref().and_then(|h| h.local_addr().ok());
    }
    let handle = crate::kernel32::add_socket(new).to_raw();
    crate::kernel32::handle_inherits(handle, true);
    // An accept that had to wait leaves 0, one that did not leaves the error as it was
    // (sock_tcp).
    crate::kernel32::set_last_error(if waited { 0 } else { before });
    // The connection is taken before the address is written: a bad length loses it (sock_tcp).
    if addr != 0 && addrlen != 0 {
        if let Err(e) = addr::write(ctx, addr, addrlen, &from) {
            crate::kernel32::close_socket(crate::HANDLE::from_raw(handle));
            return Err(e);
        }
        crate::kernel32::set_last_error(0);
    }
    Ok(handle)
}

/// Why a stream socket can't transfer, if it can't. A connect under way is not a reason: a
/// non-blocking call finds nothing to do, a blocking one waits for it.
fn unconnected(s: &State) -> Option<u32> {
    matches!(s.tcp, Tcp::Idle | Tcp::Listening | Tcp::Failed).then_some(WSAENOTCONN)
}

/// The error of a failed transfer; a reset connection stays reset.
fn transfer_error(s: &mut State, errno: i32) -> u32 {
    if matches!(errno, libc::ECONNRESET | libc::EPIPE | libc::ECONNABORTED) {
        s.reset = true;
        return WSAECONNRESET;
    }
    from_errno(errno)
}

pub fn send(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    buf: u32,
    len: i32,
    flags: i32,
) -> Result<i32, u32> {
    let how = Blocking {
        timeout: |s| s.sndtimeo,
        closed: WSAENOTSOCK,
        send: true,
        nonblocking_fails: true,
    };
    let oob = flags & MSG_OOB != 0;
    let mut sent = 0usize;
    let n = block(ctx, sock, how, |ctx, s| {
        settle(sock, s);
        if let Some(e) = unconnected(s) {
            return Err(e);
        }
        if s.tcp == Tcp::Connecting {
            return Ok(Step::Wait(WRITE));
        }
        if s.shut_send {
            return Err(WSAESHUTDOWN);
        }
        if s.reset {
            return Err(WSAECONNRESET);
        }
        let len = usize::try_from(len).map_err(|_| WSAEFAULT)?;
        if !crate::kernel32::vprot::range_allows(buf, len as u32, false) {
            return Err(WSAEFAULT);
        }
        let bytes = crate::guest::user_bytes(&ctx.memory, buf, len).ok_or(WSAEFAULT)?;
        if len == 0 {
            return Ok(Step::Done(0));
        }
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        match host.send(bytes.get(sent..).unwrap_or_default(), oob) {
            Ok(n) => {
                sent = sent.saturating_add(n);
                if sent >= len || s.nonblocking {
                    Ok(Step::Done(sent))
                } else {
                    Ok(Step::Wait(WRITE))
                }
            }
            Err(libc::EAGAIN) => Ok(Step::Wait(WRITE)),
            Err(e) => Err(transfer_error(s, e)),
        }
    })?;
    Ok(done(n as i32))
}

pub fn recv(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    buf: u32,
    len: i32,
    flags: i32,
) -> Result<i32, u32> {
    let how = Blocking {
        timeout: |s| s.rcvtimeo,
        closed: WSAEINVAL,
        send: false,
        nonblocking_fails: true,
    };
    check_flags(flags)?;
    let oob = flags & MSG_OOB != 0;
    let peek = flags & MSG_PEEK != 0;
    // MSG_WAITALL: until the buffer is full, the connection closes or the wait is ended
    // (Microsoft: recv, which also gives the combinations it is refused with).
    let all = flags & MSG_WAITALL != 0;
    if all && flags & (MSG_OOB | MSG_PEEK | MSG_PARTIAL) != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    let mut got = 0u32;
    let mut first = true;
    let n = block(ctx, sock, how, |ctx, s| {
        // shutdown(SD_RECEIVE) refuses calls that start after it, not one blocked already
        // (sock_life).
        let starting = std::mem::replace(&mut first, false);
        settle(sock, s);
        if let Some(e) = unconnected(s) {
            return Err(e);
        }
        if all && starting && s.nonblocking {
            return Err(WSAEOPNOTSUPP);
        }
        let more = if oob { EXCEPT } else { READ };
        if s.tcp == Tcp::Connecting {
            return Ok(Step::Wait(more));
        }
        if starting && s.shut_recv {
            return Err(WSAESHUTDOWN);
        }
        if s.reset {
            return Err(WSAECONNRESET);
        }
        let len = u32::try_from(len).map_err(|_| WSAEFAULT)?;
        // What is left of the buffer.
        let (at, room) = (buf.saturating_add(got), len.saturating_sub(got));
        if !crate::kernel32::vprot::range_allows(at, room, true) {
            return Err(WSAEFAULT);
        }
        let into =
            crate::guest::user_bytes_mut(&mut ctx.memory, at, room as usize).ok_or(WSAEFAULT)?;
        if oob && s.oob_inline {
            return Err(WSAEINVAL);
        }
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        // A receive of nothing still waits for something to be there.
        let taken = if len == 0 {
            host.recv(&mut [0u8; 1], true, oob).map(|_| 0)
        } else {
            host.recv(into, peek, oob).map(|r| r.len)
        };
        match taken {
            Ok(n) => {
                got = got.saturating_add(u32::try_from(n).unwrap_or(u32::MAX));
                if all && n != 0 && got < len {
                    Ok(Step::Wait(more))
                } else {
                    Ok(Step::Done(got))
                }
            }
            Err(libc::EAGAIN) => Ok(Step::Wait(more)),
            // The host's answer when no out-of-band byte is there.
            Err(libc::EINVAL) if oob => Ok(Step::Wait(more)),
            Err(e) => Err(transfer_error(s, e)),
        }
    });
    match n {
        Ok(n) => Ok(done(n as i32)),
        // Bytes already in the program's buffer are not lost: a wait that ends otherwise
        // (timeout, reset, closesocket) returns their count.
        Err(_) if got != 0 => Ok(done(got as i32)),
        Err(e) => Err(e),
    }
}
