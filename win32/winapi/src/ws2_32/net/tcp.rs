//! What only stream sockets do: connect, listen, accept, send, recv.

use super::addr::{self, Reach, Use};
use super::calls::{
    Blocking, MSG_OOB, MSG_PARTIAL, MSG_PEEK, MSG_WAITALL, NO_TIMEOUT, Step, block, check_flags,
    reach,
};
use super::errors::*;
use super::sock::{self, Socket, State, Tcp, done};
use super::sys::{self, HostSocket, Want};
use super::wsa::Bufs;
use runtime::Context;
use std::net::SocketAddr;
use std::sync::{Arc, Once};
use std::time::Instant;

const READ: Want = Want {
    read: true,
    write: false,
    except: false,
    closed: false,
};
const WRITE: Want = Want {
    read: false,
    write: true,
    except: false,
    closed: false,
};
/// The most one call copies through a buffer of its own.
const SCRATCH: u32 = 0x1_0000;
const EXCEPT: Want = Want {
    read: false,
    write: false,
    except: true,
    closed: false,
};

/// Learn how a connect under way ended, or that the connection was reset. `s` is `sock`'s
/// state.
pub fn settle(sock: &Socket, s: &mut State) {
    if !sock.stream {
        return;
    }
    match s.tcp() {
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
            s.set_tcp(Tcp::Connected);
            s.connected_at = Some(Instant::now());
        }
        e => {
            s.set_tcp(Tcp::Failed);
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

/// Whether a receive on a connection that the host calls readable would find something. Linux
/// also calls one readable whose only byte is out of band when its receive buffer is small or
/// its memory runs short; a receive would then block. The recording has it not readable
/// (sock_select: "oob byte only", "oob byte read").
pub fn readable(s: &mut State) -> bool {
    if s.oob_inline || s.tcp() != Tcp::Connected {
        return true;
    }
    let Some(host) = &s.host else {
        return true;
    };
    match host.recv(&mut [0u8; 1], true, false) {
        Err(libc::EAGAIN) => false,
        Err(e) => {
            // The look may take a reset's report off the host socket: keep it.
            transfer_error(s, e);
            true
        }
        Ok(_) => true,
    }
}

pub fn connect(ctx: &mut Context, sock: &Arc<Socket>, name: u32, len: u32) -> Result<i32, u32> {
    {
        let mut s = sock.lock();
        settle(sock, &mut s);
        // The state is checked before the address (sock_tcp: "connect family 23").
        let refused_before = s.tcp() == Tcp::Failed;
        match s.tcp() {
            Tcp::Listening => return Err(WSAEINVAL),
            Tcp::Connected => return Err(WSAEISCONN),
            Tcp::Connecting => return Err(WSAEALREADY),
            Tcp::Idle | Tcp::Failed => {}
        }
        let to = addr::read(ctx, name, len, sock.v6, WSAEAFNOSUPPORT)?;
        let at = addr::route(reach(), Use::Connect, to, s.broadcast)?;
        s.so_error = 0;
        s.hung_up = false;
        s.peer_closed = false;
        if at.port() == 0 {
            s.set_tcp(Tcp::Failed);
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
        // macOS: not recorded. A BSD socket whose connect was refused is taken to answer the
        // next one with EINVAL.
        #[cfg(target_vendor = "apple")]
        if refused_before && started == Err(libc::EINVAL) {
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
                s.set_tcp(Tcp::Connected);
                s.connected_at = Some(Instant::now());
                return Ok(0);
            }
            Err(libc::EINPROGRESS) => s.set_tcp(Tcp::Connecting),
            Err(e) => {
                s.set_tcp(Tcp::Failed);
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
        match s.tcp() {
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
    let ok = match s.tcp() {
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
    s.set_tcp(Tcp::Listening);
    if reach() == Reach::Host {
        static LISTENS: Once = Once::new();
        LISTENS.call_once(|| {
            log::info!(
                "ws2_32: the program listens on the host's network ({:?}): other machines can connect to it",
                host.local_addr()
            );
        });
    }
    Ok(done(0))
}

pub fn accept(ctx: &mut Context, sock: &Arc<Socket>, addr: u32, addrlen: u32) -> Result<u32, u32> {
    let before = crate::last_error::read_last_error(ctx);
    let (host, from, waited) = take_pending(ctx, sock)?;
    // An accept that had to wait leaves 0, one that did not leaves the error as it was
    // (sock_tcp).
    crate::kernel32::set_last_error(if waited { 0 } else { before });
    finish_accept(ctx, sock, host, from, addr, addrlen)
}

/// Take the next connection off a listener, waiting for one if it blocks: the one WSAAccept
/// deferred, or the host's. The last value: it had to wait.
pub fn take_pending(
    ctx: &mut Context,
    sock: &Arc<Socket>,
) -> Result<(HostSocket, SocketAddr, bool), u32> {
    // SO_RCVTIMEO doesn't end an accept (sock_tcp).
    let how = Blocking {
        timeout: NO_TIMEOUT,
        closed: ERROR_OPERATION_ABORTED,
        send: false,
        nonblocking_fails: true,
    };
    let mut waited = false;
    let (host, from) = block(ctx, sock, how, |_, s| {
        if s.tcp() != Tcp::Listening {
            return Err(WSAEINVAL);
        }
        if let Some(pair) = s.deferred.pop_front() {
            return Ok(Step::Done(pair));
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
    Ok((host, from, waited))
}

/// CF_DEFER: the connection is the next one again; whoever waits on the listener looks.
pub fn defer(sock: &Arc<Socket>, host: HostSocket, from: SocketAddr) {
    let wake: Vec<crate::HANDLE> = {
        let mut s = sock.lock();
        if s.closing {
            return;
        }
        s.deferred.push_back((host, from));
        s.waiters.iter().map(|w| w.event).collect()
    };
    for event in wake {
        crate::kernel32::signal_event(event);
    }
}

/// The socket of a connection taken off `sock`, its address written for the program.
pub fn finish_accept(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    host: HostSocket,
    from: SocketAddr,
    addr: u32,
    addrlen: u32,
) -> Result<u32, u32> {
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
        n.set_tcp(Tcp::Connected);
        n.accepted = true;
        n.bound = true;
        n.peer = Some(from);
        n.local = n.host.as_ref().and_then(|h| h.local_addr().ok());
    }
    let handle = crate::kernel32::add_socket(new).to_raw();
    crate::kernel32::handle_inherits(handle, true);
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
    matches!(s.tcp(), Tcp::Idle | Tcp::Listening | Tcp::Failed).then_some(WSAENOTCONN)
}

/// The error of a failed transfer; a reset connection stays reset.
fn transfer_error(s: &mut State, errno: i32) -> u32 {
    if matches!(errno, libc::ECONNRESET | libc::EPIPE | libc::ECONNABORTED) {
        s.reset = true;
        return WSAECONNRESET;
    }
    from_errno(errno)
}

pub fn send(ctx: &mut Context, sock: &Arc<Socket>, bufs: Bufs, flags: i32) -> Result<i32, u32> {
    let how = Blocking {
        timeout: |s| s.sndtimeo,
        closed: WSAENOTSOCK,
        send: true,
        nonblocking_fails: true,
    };
    let oob = flags & MSG_OOB != 0;
    let mut sent = 0u32;
    // Where the next byte comes from: a buffer and an offset in it.
    let (mut index, mut offset) = (0u32, 0u32);
    let n = block(ctx, sock, how, |ctx, s| {
        settle(sock, s);
        if let Some(e) = unconnected(s) {
            return Err(e);
        }
        if s.tcp() == Tcp::Connecting {
            return Ok(Step::Wait(WRITE));
        }
        if s.shut_send {
            return Err(WSAESHUTDOWN);
        }
        if s.reset {
            return Err(WSAECONNRESET);
        }
        bufs.check(ctx, false)?;
        while let Some((at, len)) = bufs.get(ctx, index)? {
            if offset >= len {
                (index, offset) = (index.saturating_add(1), 0);
                continue;
            }
            let rest = len.saturating_sub(offset) as usize;
            let bytes = crate::guest::user_bytes(&ctx.memory, at.saturating_add(offset), rest)
                .ok_or(WSAEFAULT)?;
            let host = s.host.clone().ok_or(WSAENOTSOCK)?;
            match host.send(bytes, oob) {
                Ok(n) => {
                    let n = u32::try_from(n).unwrap_or(u32::MAX);
                    sent = sent.saturating_add(n);
                    offset = offset.saturating_add(n);
                    if offset < len {
                        return Ok(if s.nonblocking {
                            Step::Done(sent)
                        } else {
                            Step::Wait(WRITE)
                        });
                    }
                }
                Err(libc::EAGAIN) => {
                    return Ok(if s.nonblocking && sent != 0 {
                        Step::Done(sent)
                    } else {
                        Step::Wait(WRITE)
                    });
                }
                Err(e) => return Err(transfer_error(s, e)),
            }
        }
        Ok(Step::Done(sent))
    })?;
    Ok(done(n as i32))
}

pub fn recv(ctx: &mut Context, sock: &Arc<Socket>, bufs: Bufs, flags: i32) -> Result<i32, u32> {
    let how = Blocking {
        timeout: |s| s.rcvtimeo,
        closed: WSAEINVAL,
        send: false,
        nonblocking_fails: true,
    };
    check_flags(flags)?;
    let oob = flags & MSG_OOB != 0;
    let peek = flags & MSG_PEEK != 0;
    // MSG_WAITALL: until the buffers are full, the connection closes or the wait is ended
    // (Microsoft: recv, which also gives the combinations it is refused with).
    let all = flags & MSG_WAITALL != 0;
    if all && flags & (MSG_OOB | MSG_PEEK | MSG_PARTIAL) != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    let mut got = 0u32;
    // Where the next byte goes: a buffer and an offset in it.
    let (mut index, mut offset) = (0u32, 0u32);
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
        if s.tcp() == Tcp::Connecting {
            return Ok(Step::Wait(more));
        }
        if starting && s.shut_recv {
            return Err(WSAESHUTDOWN);
        }
        if s.reset {
            return Err(WSAECONNRESET);
        }
        let total = bufs.check(ctx, true)?;
        if oob && s.oob_inline {
            return Err(WSAEINVAL);
        }
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        // Nothing is there. An out-of-band byte can't come any more once the other end has
        // finished sending (or both directions are over, after which the socket isn't polled):
        // a blocked call ends with 0, as a receive after the peer closed does (sock_tcp:
        // "WSARecv peer closed: ret 0 err 0"; for MSG_OOB not recorded).
        let nothing = |s: &State| -> Result<Step<u32>, u32> {
            Ok(if oob && (s.peer_closed || s.hung_up) && !s.nonblocking {
                Step::Done(0)
            } else {
                Step::Wait(more)
            })
        };
        // A receive of nothing still waits for something to be there.
        if total == 0 {
            return match host.recv(&mut [0u8; 1], true, oob) {
                Ok(_) => Ok(Step::Done(0)),
                Err(libc::EAGAIN) => nothing(s),
                Err(libc::EINVAL) if oob => nothing(s),
                Err(e) => Err(transfer_error(s, e)),
            };
        }
        // A peek starts from the first byte each time, so it can't fill buffer by buffer.
        if peek && matches!(bufs, Bufs::Array { .. }) {
            let mut scratch = vec![0; total.min(SCRATCH) as usize];
            return match host.recv(&mut scratch, true, oob) {
                Ok(r) => {
                    let data = scratch.get(..r.len).unwrap_or(&scratch);
                    bufs.scatter(ctx, data)?;
                    Ok(Step::Done(u32::try_from(data.len()).unwrap_or(u32::MAX)))
                }
                Err(libc::EAGAIN) => nothing(s),
                Err(libc::EINVAL) if oob => nothing(s),
                Err(e) => Err(transfer_error(s, e)),
            };
        }
        while let Some((at, len)) = bufs.get(ctx, index)? {
            if offset >= len {
                (index, offset) = (index.saturating_add(1), 0);
                continue;
            }
            let room = len.saturating_sub(offset) as usize;
            let into =
                crate::guest::user_bytes_mut(&mut ctx.memory, at.saturating_add(offset), room)
                    .ok_or(WSAEFAULT)?;
            match host.recv(into, peek, oob) {
                Ok(r) => {
                    let n = u32::try_from(r.len).unwrap_or(u32::MAX);
                    got = got.saturating_add(n);
                    offset = offset.saturating_add(n);
                    // The other end has closed.
                    if n == 0 {
                        return Ok(Step::Done(got));
                    }
                    // A short read is all there is for now. A call that waits for the full
                    // length reads on, to meet an end of the stream behind these bytes now:
                    // a socket whose two directions are over isn't polled again.
                    if peek || (offset < len && !all) {
                        break;
                    }
                }
                Err(libc::EAGAIN) => break,
                // The host's answer when no out-of-band byte is there.
                Err(libc::EINVAL) if oob => break,
                Err(e) => return Err(transfer_error(s, e)),
            }
        }
        if got != 0 && (!all || got >= total) {
            Ok(Step::Done(got))
        } else {
            nothing(s)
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
