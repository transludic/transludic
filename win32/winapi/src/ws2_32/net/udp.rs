//! What only datagram sockets do: sendto, recvfrom, connect, and the report of a closed port
//! (Microsoft: recvfrom, WSAECONNRESET; SIO_UDP_CONNRESET).

use super::addr::{self, Reach, Use};
use super::bcast;
use super::calls::{Blocking, MSG_OOB, MSG_PEEK, MSG_WAITALL, Step, block, check_flags, reach};
use super::errors::*;
use super::options::MAX_DATAGRAM;
use super::sock::{Socket, State, done};
use super::sys::Want;
use super::wsa::Bufs;
use runtime::Context;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

pub const SIO_UDP_CONNRESET: u32 = 0x9800_000c;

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

/// How often one call takes a closed port's report off the socket and tries again.
const REPORTS: u32 = 64;

/// A send or connect before any bind binds: on the loopback network to 127.0.0.1, so that
/// nothing from outside can reach the socket, while the program sees "any".
fn implicit_bind(sock: &Socket, s: &mut State) -> Result<(), u32> {
    if s.bound {
        return Ok(());
    }
    if reach() == Reach::Loopback {
        let ip: IpAddr = if sock.v6 {
            Ipv6Addr::LOCALHOST.into()
        } else {
            Ipv4Addr::LOCALHOST.into()
        };
        let host = s.host.as_ref().ok_or(WSAENOTSOCK)?;
        host.bind(&SocketAddr::new(ip, 0)).map_err(from_errno)?;
        s.any = true;
    }
    s.bound = true;
    Ok(())
}

fn is_broadcast(to: SocketAddr) -> bool {
    matches!(to.ip(), IpAddr::V4(ip) if ip.is_broadcast())
}

pub fn connect(ctx: &mut Context, sock: &Arc<Socket>, name: u32, len: u32) -> Result<i32, u32> {
    if name == 0 || len < 2 {
        return Err(WSAEFAULT);
    }
    let family = crate::guest::user_bytes(&ctx.memory, name, 2).ok_or(WSAEFAULT)?;
    let unspecified = family == [0, 0];
    let mut s = sock.lock();
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    if unspecified {
        // AF_UNSPEC: no peer any more (sock_udp).
        if s.peer.take().is_some() {
            host.disconnect().map_err(from_errno)?;
            s.any |= std::mem::take(&mut s.hidden_any);
        }
        return Ok(0);
    }
    let to = addr::read(ctx, name, len, sock.v6, WSAEAFNOSUPPORT)?;
    let at = addr::route(reach(), Use::Connect, to, s.broadcast)?;
    implicit_bind(sock, &mut s)?;
    // A connect to the broadcast address needs no SO_BROADCAST; the host's does.
    if is_broadcast(at) {
        host.set_broadcast(true).map_err(from_errno)?;
    }
    host.connect(&at).map_err(from_errno)?;
    s.hidden_any |= std::mem::take(&mut s.any);
    s.peer = Some(to);
    // A success leaves the last error as it was.
    Ok(0)
}

/// `to`: the address and length the program gave, None for the connected peer.
pub fn send_to(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    bufs: Bufs,
    flags: i32,
    to: Option<(u32, u32)>,
) -> Result<i32, u32> {
    if flags & MSG_OOB != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    let how = Blocking {
        timeout: |s| s.sndtimeo,
        closed: WSAENOTSOCK,
        send: true,
        nonblocking_fails: true,
    };
    let n = block(ctx, sock, how, |ctx, s| {
        if s.shut_send {
            return Err(WSAESHUTDOWN);
        }
        let len = bufs.total(ctx)?;
        if len > MAX_DATAGRAM {
            return Err(WSAEMSGSIZE);
        }
        bufs.check(ctx, false)?;
        let at = match to {
            Some((name, namelen)) => {
                let to = addr::read(ctx, name, namelen, sock.v6, WSAEINVAL)?;
                // The loopback network's one function refuses this itself; the host's socket
                // may have SO_BROADCAST set by a connect.
                if is_broadcast(to) && !s.broadcast {
                    return Err(WSAEACCES);
                }
                addr::route(reach(), Use::Send, to, s.broadcast)?
            }
            None => {
                let peer = s.peer.ok_or(WSAENOTCONN)?;
                addr::route(reach(), Use::Connect, peer, true)?
            }
        };
        // One datagram of all the buffers, which is no larger than the largest one.
        let mut bytes = Vec::with_capacity(len as usize);
        bufs.gather(ctx, &mut bytes, MAX_DATAGRAM as usize)?;
        implicit_bind(sock, s)?;
        // Port 0 goes nowhere (sock_udp).
        if at.port() == 0 {
            return Ok(Step::Done(len as usize));
        }
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        // macOS: not recorded. A BSD datagram socket that is connected is taken to refuse
        // sendto, even to its peer.
        let to_peer = cfg!(target_vendor = "apple") && host.peer_addr() == Ok(at);
        for _ in 0..REPORTS {
            // On the loopback network a broadcast is by now one datagram to 127.0.0.1.
            let sent = if to_peer {
                host.send(&bytes, false)
            } else if is_broadcast(at) {
                bcast::send(&host, &bytes, &at)
            } else {
                host.send_to(&bytes, &at)
            };
            match sent {
                Ok(n) => return Ok(Step::Done(n)),
                Err(libc::EAGAIN) => return Ok(Step::Wait(WRITE)),
                // An earlier send's report, not this one's failure.
                Err(libc::ECONNREFUSED) => {
                    host.drain_port_errors();
                    s.port_reset |= s.connreset;
                }
                // The same for the other ICMP reports, which have these errors; a send with
                // no route fails with them itself and leaves no report.
                Err(e @ (libc::EHOSTUNREACH | libc::ENETUNREACH)) => {
                    if host.take_reports() == 0 {
                        return Err(from_errno(e));
                    }
                }
                Err(e) => return Err(from_errno(e)),
            }
        }
        Err(WSAECONNRESET)
    })?;
    Ok(done(n as i32))
}

/// `from`: where to put the sender's address and the program's length for it.
pub fn recv_from(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    bufs: Bufs,
    flags: i32,
    from: Option<(u32, u32)>,
) -> Result<i32, u32> {
    let how = Blocking {
        timeout: |s| s.rcvtimeo,
        closed: WSAEINVAL,
        send: false,
        nonblocking_fails: true,
    };
    check_flags(flags)?;
    // Microsoft: recv, "not supported on datagram sockets".
    if flags & MSG_WAITALL != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    let peek = flags & MSG_PEEK != 0;
    // The other known flags are ignored, MSG_OOB too (sock_udp).
    let mut first = true;
    let (n, truncated, sender) = block(ctx, sock, how, |ctx, s| {
        // As for a stream: shutdown refuses calls that start after it.
        let starting = std::mem::replace(&mut first, false);
        // Unbound: WSAEINVAL (Microsoft: recvfrom).
        if !s.bound {
            return Err(WSAEINVAL);
        }
        if starting && s.shut_recv {
            return Err(WSAESHUTDOWN);
        }
        // The pointers are checked before a datagram is taken (sock_udp: "after NULL buffer").
        let len = bufs.check(ctx, true)?;
        if let Some((_, fromlen)) = from {
            addr::read_len(ctx, fromlen)?;
        }
        if std::mem::take(&mut s.port_reset) && s.connreset {
            return Err(WSAECONNRESET);
        }
        // One buffer is received into; several are filled from a datagram taken whole.
        let mut scratch = Vec::new();
        let into = match bufs {
            Bufs::One(at, _) => {
                crate::guest::user_bytes_mut(&mut ctx.memory, at, len as usize).ok_or(WSAEFAULT)?
            }
            Bufs::Array { .. } => {
                scratch.resize(len.min(0x1_0000) as usize, 0);
                &mut scratch[..]
            }
        };
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        for _ in 0..REPORTS {
            match host.recv(into, peek, false) {
                // A further copy of our own broadcast: take it and look again.
                Ok(r) if bcast::duplicate(r.from, into.get(..r.len).unwrap_or_default()) => {
                    if peek {
                        let _ = host.recv(into, false, false);
                    }
                }
                Ok(r) => {
                    if let Bufs::Array { .. } = bufs {
                        bufs.scatter(ctx, scratch.get(..r.len).unwrap_or(&scratch))?;
                    }
                    return Ok(Step::Done((r.len, r.truncated, r.from)));
                }
                // A report left in the queue would keep poll answering for ever.
                Err(libc::EAGAIN) => {
                    if host.take_refusals() && s.connreset {
                        return Err(WSAECONNRESET);
                    }
                    return Ok(Step::Wait(READ));
                }
                Err(libc::ECONNREFUSED) => {
                    host.drain_port_errors();
                    if s.connreset {
                        return Err(WSAECONNRESET);
                    }
                }
                // An ICMP report of an earlier send: a receive has no route to miss.
                Err(libc::EHOSTUNREACH | libc::ENETUNREACH) => {
                    if host.take_refusals() && s.connreset {
                        return Err(WSAECONNRESET);
                    }
                }
                Err(e) => return Err(from_errno(e)),
            }
        }
        Ok(Step::Wait(READ))
    })?;
    if let (Some((name, fromlen)), Some(sender)) = (from, sender) {
        addr::write(ctx, name, fromlen, &sender)?;
    }
    if truncated {
        return Err(WSAEMSGSIZE);
    }
    Ok(done(n as i32))
}

/// SIO_UDP_CONNRESET: whether a closed port fails the next receive.
pub fn set_connreset(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    input: u32,
    input_len: u32,
) -> Result<(), u32> {
    let n = input_len.min(4);
    if n == 0 || !crate::kernel32::vprot::range_allows(input, n, false) {
        return Err(WSAEFAULT);
    }
    let b = crate::guest::user_bytes(&ctx.memory, input, n as usize).ok_or(WSAEFAULT)?;
    let on = b.iter().any(|&b| b != 0);
    // A stream socket takes it and has nothing to change (sock_opt).
    if sock.stream {
        return Ok(());
    }
    let mut s = sock.lock();
    let host = s.host.as_ref().ok_or(WSAENOTSOCK)?;
    host.report_port_errors(sock.v6, on).map_err(from_errno)?;
    if !on {
        host.drain_port_errors();
        s.port_reset = false;
    }
    s.connreset = on;
    Ok(())
}
