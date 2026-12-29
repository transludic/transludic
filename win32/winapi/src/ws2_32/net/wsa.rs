//! The WSA forms of the calls: buffer arrays (WSASend, WSARecv and their From and To forms),
//! WSAAccept's condition function, and a socket made again from a WSAPROTOCOL_INFO
//! (WSADuplicateSocket, SO_PROTOCOL_INFO, WSASocket). Rows: sock_tcp, sock_udp, sock_life.

use super::addr;
use super::calls::MSG_PEEK;
use super::errors::*;
use super::options::MAX_DATAGRAM;
use super::sock::{self, INVALID_SOCKET, SOCKET_ERROR, Socket};
use super::{tcp, udp};
use runtime::Context;
use std::sync::Arc;

/// The program's buffers for one transfer.
#[derive(Clone, Copy)]
pub enum Bufs {
    /// send's and recv's: an address and a length that may be negative.
    One(u32, i32),
    /// `count` WSABUFs at `at`.
    Array { at: u32, count: u32 },
}

impl Bufs {
    /// Buffer `i` as (address, length); None past the last.
    pub fn get(&self, ctx: &Context, i: u32) -> Result<Option<(u32, u32)>, u32> {
        match *self {
            Bufs::One(at, len) => {
                let len = u32::try_from(len).map_err(|_| WSAEFAULT)?;
                Ok((i == 0).then_some((at, len)))
            }
            Bufs::Array { at, count } => {
                if i >= count {
                    return Ok(None);
                }
                // {u_long len; char *buf}: the pointer is aligned to its own size.
                let second = crate::guest::ptr_size(ctx);
                let entry = i
                    .checked_mul(second.saturating_mul(2))
                    .and_then(|o| at.checked_add(o))
                    .ok_or(WSAEFAULT)?;
                let len = crate::guest::user_bytes(&ctx.memory, entry, 4)
                    .map(|b| u32::from_le_bytes(addr::bytes_at(b, 0)))
                    .ok_or(WSAEFAULT)?;
                let at = entry.checked_add(second).ok_or(WSAEFAULT)?;
                let buf = crate::guest::read_ptr(ctx, at).ok_or(WSAEFAULT)?;
                // The program has no memory above 4 GB; a pointer that points nowhere is
                // nothing only in an empty buffer.
                let buf = match u32::try_from(buf) {
                    Ok(buf) => buf,
                    Err(_) if len == 0 => 0,
                    Err(_) => return Err(WSAEFAULT),
                };
                Ok(Some((buf, len)))
            }
        }
    }

    /// The buffers' lengths together.
    pub fn total(&self, ctx: &Context) -> Result<u32, u32> {
        let mut total = 0u32;
        for i in 0..=u32::MAX {
            let Some((_, len)) = self.get(ctx, i)? else {
                break;
            };
            total = total.saturating_add(len);
        }
        Ok(total)
    }

    /// Check that every buffer can be read (or written); their length together.
    pub fn check(&self, ctx: &Context, write: bool) -> Result<u32, u32> {
        let mut total = 0u32;
        for i in 0..=u32::MAX {
            let Some((at, len)) = self.get(ctx, i)? else {
                break;
            };
            if len != 0 && !crate::kernel32::vprot::range_allows(at, len, write) {
                return Err(WSAEFAULT);
            }
            total = total.saturating_add(len);
        }
        Ok(total)
    }

    /// Append the buffers' bytes to `into`, `max` at most.
    pub fn gather(&self, ctx: &Context, into: &mut Vec<u8>, max: usize) -> Result<(), u32> {
        for i in 0..=u32::MAX {
            let Some((at, len)) = self.get(ctx, i)? else {
                break;
            };
            let n = (len as usize).min(max.saturating_sub(into.len()));
            if n != 0 {
                let b = crate::guest::user_bytes(&ctx.memory, at, n).ok_or(WSAEFAULT)?;
                into.extend_from_slice(b);
            }
        }
        Ok(())
    }

    /// Spread `data` over the buffers in order.
    pub fn scatter(&self, ctx: &mut Context, mut data: &[u8]) -> Result<(), u32> {
        for i in 0..=u32::MAX {
            if data.is_empty() {
                break;
            }
            let Some((at, len)) = self.get(ctx, i)? else {
                break;
            };
            let Some((now, rest)) = data.split_at_checked(data.len().min(len as usize)) else {
                break;
            };
            if !now.is_empty() && !crate::guest::write_user(&mut ctx.memory, at, now) {
                return Err(WSAEFAULT);
            }
            data = rest;
        }
        Ok(())
    }
}

fn put_count(ctx: &mut Context, at: u32, n: u32) -> Result<(), u32> {
    if !crate::guest::write_user(&mut ctx.memory, at, &n.to_le_bytes()) {
        return Err(WSAEFAULT);
    }
    Ok(())
}

fn finish(r: Result<(), u32>) -> i32 {
    match r {
        Ok(()) => sock::done(0),
        Err(e) => sock::fail(e),
    }
}

/// WSASend and WSASendTo without an OVERLAPPED. `to`: as sendto's.
pub fn send(
    ctx: &mut Context,
    s: u32,
    buffers: u32,
    count: u32,
    sent: u32,
    flags: u32,
    to: Option<(u32, u32)>,
) -> i32 {
    let Some(sock) = sock::get(s) else {
        return SOCKET_ERROR;
    };
    finish(do_send(ctx, &sock, buffers, count, sent, flags, to))
}

fn do_send(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    buffers: u32,
    count: u32,
    sent: u32,
    flags: u32,
    to: Option<(u32, u32)>,
) -> Result<(), u32> {
    // Without an OVERLAPPED the count must have somewhere to go; nothing is sent otherwise.
    if sent == 0 || !crate::kernel32::vprot::range_allows(sent, 4, true) {
        return Err(WSAEFAULT);
    }
    let bufs = Bufs::Array { at: buffers, count };
    let flags = flags as i32;
    let n = if sock.stream {
        tcp::send(ctx, sock, bufs, flags)?
    } else {
        udp::send_to(ctx, sock, bufs, flags, to)?
    };
    put_count(ctx, sent, n as u32)
}

/// WSARecv and WSARecvFrom without an OVERLAPPED. `from`: as recvfrom's.
pub fn recv(
    ctx: &mut Context,
    s: u32,
    buffers: u32,
    count: u32,
    received: u32,
    flags: u32,
    from: Option<(u32, u32)>,
) -> i32 {
    let Some(sock) = sock::get(s) else {
        return SOCKET_ERROR;
    };
    finish(do_recv(ctx, &sock, buffers, count, received, flags, from))
}

fn do_recv(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    buffers: u32,
    count: u32,
    received: u32,
    flags_at: u32,
    from: Option<(u32, u32)>,
) -> Result<(), u32> {
    if flags_at == 0 {
        return Err(WSAEFAULT);
    }
    let flags = crate::guest::user_bytes(&ctx.memory, flags_at, 4)
        .map(|b| i32::from_le_bytes(addr::bytes_at(b, 0)))
        .ok_or(WSAEFAULT)?;
    if received == 0 {
        // An empty socket still says it would block (sock_tcp: "NULL count"), so look
        // without taking; with something there the call fails and takes nothing.
        let none = Bufs::Array { at: 0, count: 0 };
        let peek = flags | MSG_PEEK;
        let looked = if sock.stream {
            tcp::recv(ctx, sock, none, peek)
        } else {
            udp::recv_from(ctx, sock, none, peek, None)
        };
        return match looked {
            Ok(_) | Err(WSAEMSGSIZE) => Err(WSAEFAULT),
            Err(e) => Err(e),
        };
    }
    if !crate::kernel32::vprot::range_allows(received, 4, true) {
        return Err(WSAEFAULT);
    }
    let bufs = Bufs::Array { at: buffers, count };
    // The flags stay as they came (sock_tcp: MSG_PEEK reads back).
    let n = if sock.stream {
        tcp::recv(ctx, sock, bufs, flags)?
    } else {
        udp::recv_from(ctx, sock, bufs, flags, from)?
    };
    put_count(ctx, received, n as u32)
}

const CF_ACCEPT: u32 = 0;
const CF_REJECT: u32 = 1;
const CF_DEFER: u32 = 2;
const WSATRY_AGAIN: u32 = 11002;

/// WSAAccept with a condition function (Microsoft: WSAAccept; sock_tcp).
pub fn accept(
    ctx: &mut Context,
    s: u32,
    name: u32,
    namelen: u32,
    condition: u32,
    cookie: u64,
) -> u32 {
    let Some(sock) = sock::get(s) else {
        return INVALID_SOCKET;
    };
    do_accept(ctx, &sock, name, namelen, condition, cookie).unwrap_or_else(|e| {
        sock::fail(e);
        INVALID_SOCKET
    })
}

fn do_accept(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    name: u32,
    namelen: u32,
    condition: u32,
    cookie: u64,
) -> Result<u32, u32> {
    if !sock.stream {
        return Err(WSAEOPNOTSUPP);
    }
    let condition = ctx.try_indirect32(condition).ok_or(WSAEFAULT)?;
    // The connection leaves the queue before the program is asked, with no lock held.
    let (host, from, _) = tcp::take_pending(ctx, sock)?;
    let local = host.local_addr().map_err(from_errno)?;

    // The arguments live below the stack pointer while the function runs: three WSABUFs (16
    // bytes each, whichever the width), the group, and the two addresses.
    const SIZE: usize = 128;
    const CALLEE_ID: usize = 16;
    const CALLEE_DATA: usize = 32;
    const GROUP: usize = 48;
    const CALLER_NAME: usize = 64;
    const CALLEE_NAME: usize = 96;
    let saved_esp = ctx.cpu.regs.esp;
    #[cfg(not(feature = "x64"))]
    let top = saved_esp;
    #[cfg(feature = "x64")]
    let top = {
        let rsp = ctx.cpu64.regs.rsp as u32;
        let free = saved_esp != 0 && saved_esp < rsp && rsp - saved_esp < 0x1_0000;
        if ctx.cpu.long_mode && !free {
            rsp
        } else {
            saved_esp
        }
    };
    let at = top.wrapping_sub(0x200) & !15;
    let buf_at = crate::guest::ptr_size(ctx) as usize;
    let mut block = [0u8; SIZE];
    let mut put = |offset: usize, bytes: &[u8]| addr::put_at(&mut block, offset, bytes);
    let address = |offset: usize| at.wrapping_add(offset as u32);
    for (id, name_at, a) in [(0, CALLER_NAME, &from), (CALLEE_ID, CALLEE_NAME, &local)] {
        let bytes = addr::bytes_of(a);
        put(id, &(bytes.len() as u32).to_le_bytes());
        put(id.saturating_add(buf_at), &address(name_at).to_le_bytes());
        put(name_at, &bytes);
    }
    if !crate::guest::write_user(&mut ctx.memory, at, &block) {
        return Err(WSAEFAULT);
    }
    // id, data, quality of service (two), callee's id, callee's data (empty), group, cookie.
    let pointer = |offset| u64::from(address(offset));
    let args = [
        pointer(0),
        0,
        0,
        0,
        pointer(CALLEE_ID),
        pointer(CALLEE_DATA),
        pointer(GROUP),
        cookie,
    ];
    ctx.cpu.regs.esp = at;
    let verdict = crate::kernel32::call_with_values(ctx, condition, &args);
    ctx.cpu.regs.esp = saved_esp;

    // The program is given the peer's address whatever the function answers (sock_tcp); an
    // accept writes it with the new socket (finish_accept). Where it doesn't fit, the
    // verdict's error is the call's all the same.
    if verdict != CF_ACCEPT && name != 0 && namelen != 0 {
        let _ = addr::write(ctx, name, namelen, &from);
    }

    match verdict {
        CF_ACCEPT => {
            crate::kernel32::set_last_error(0);
            tcp::finish_accept(ctx, sock, host, from, name, namelen)
        }
        CF_REJECT => {
            drop(host);
            Err(WSAECONNREFUSED)
        }
        CF_DEFER => {
            tcp::defer(sock, host, from);
            Err(WSATRY_AGAIN)
        }
        other => {
            // Not a verdict: the connection is neither accepted nor closed, and not offered
            // again (sock_tcp: "verdict 5"). The listener keeps the last such one.
            log::warn!("WSAAccept: the condition function returned {other}");
            sock.lock().orphan = Some(host);
            Err(WSAENOTSOCK)
        }
    }
}

const PROTOCOL_INFO_A: usize = 372;
const PROTOCOL_INFO_W: usize = 628;
/// The offsets of iAddressFamily, iSocketType, iProtocol and dwProviderReserved, and of the
/// part before szProtocol.
const INFO_FAMILY: usize = 76;
const INFO_TYPE: usize = 88;
const INFO_PROTOCOL: usize = 92;
const INFO_RESERVED: usize = 112;
const INFO_HEAD: usize = 116;

/// A WSAPROTOCOL_INFOA or W for a socket of this kind. `token` (in dwProviderReserved): the
/// socket WSASocket is to share, 0 for none.
pub fn protocol_info(v6: bool, stream: bool, token: u32, wide: bool) -> Vec<u8> {
    let mut b = vec![
        0u8;
        if wide {
            PROTOCOL_INFO_W
        } else {
            PROTOCOL_INFO_A
        }
    ];
    let mut put = |at: usize, bytes: &[u8]| addr::put_at(&mut b, at, bytes);
    let (af, addr_len) = if v6 {
        (addr::AF_INET6, addr::LEN_V6)
    } else {
        (addr::AF_INET, addr::LEN_V4)
    };
    let (ty, protocol, message, label) = if stream {
        (sock::SOCK_STREAM, 6u32, 0, "TCP/IP")
    } else {
        (sock::SOCK_DGRAM, 17, MAX_DATAGRAM, "UDP/IP")
    };
    put(36, &1u32.to_le_bytes()); // dwCatalogEntryId
    put(40, &1u32.to_le_bytes()); // ProtocolChain.ChainLen: a base protocol
    put(72, &2u32.to_le_bytes()); // iVersion
    put(INFO_FAMILY, &u32::from(af).to_le_bytes());
    put(80, &addr_len.to_le_bytes()); // iMaxSockAddr
    put(84, &addr_len.to_le_bytes()); // iMinSockAddr
    put(INFO_TYPE, &ty.to_le_bytes());
    put(INFO_PROTOCOL, &protocol.to_le_bytes());
    put(108, &message.to_le_bytes()); // dwMessageSize
    put(INFO_RESERVED, &token.to_le_bytes());
    if wide {
        let text: Vec<u8> = label.encode_utf16().flat_map(u16::to_le_bytes).collect();
        put(INFO_HEAD, &text);
    } else {
        put(INFO_HEAD, label.as_bytes());
    }
    b
}

/// WSADuplicateSocketA and W: within the program's own process.
pub fn duplicate(ctx: &mut Context, s: u32, process: u32, info: u32, wide: bool) -> i32 {
    let Some(sock) = sock::get(s) else {
        return SOCKET_ERROR;
    };
    if process != crate::kernel32::GetCurrentProcessId(ctx) {
        if process != 0 {
            crate::faked::faked!(
                "ws2_32",
                "WSADuplicateSocket for another process: WSAEINVAL (sockets aren't shared \
                 between processes)"
            );
        }
        return sock::fail(WSAEINVAL);
    }
    let bytes = protocol_info(sock.v6, sock.stream, s, wide);
    if info == 0 || !crate::guest::write_user(&mut ctx.memory, info, &bytes) {
        return sock::fail(WSAEFAULT);
    }
    // A success leaves the last error as it was.
    0
}

/// WSASocket with a WSAPROTOCOL_INFO: a second handle of the socket it names, or a new socket
/// of its kind. -1 (FROM_PROTOCOL_INFO) takes the argument from the info.
pub fn socket_from_info(
    ctx: &mut Context,
    af: i32,
    ty: i32,
    protocol: i32,
    info: u32,
    inherit: bool,
) -> u32 {
    let Some(head) = crate::guest::user_bytes(&ctx.memory, info, INFO_HEAD) else {
        sock::fail(WSAEFAULT);
        return INVALID_SOCKET;
    };
    let field = |at: usize| i32::from_le_bytes(addr::bytes_at(head, at));
    let token = field(INFO_RESERVED) as u32;
    if token == 0 {
        let pick = |given: i32, at: usize| if given == -1 { field(at) } else { given };
        return sock::create(
            pick(af, INFO_FAMILY),
            pick(ty, INFO_TYPE),
            pick(protocol, INFO_PROTOCOL),
            inherit,
        );
    }
    let Some(shared) = sock::get(token) else {
        return INVALID_SOCKET;
    };
    let handle = crate::kernel32::add_socket(shared).to_raw();
    crate::kernel32::handle_inherits(handle, inherit);
    handle
}
