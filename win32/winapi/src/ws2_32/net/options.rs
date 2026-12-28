//! getsockopt and setsockopt: the options the calls here act on. The rest are refused.

use super::addr;
use super::errors::*;
use super::sock::{self, Socket, done, fail};
use super::tcp;
use runtime::Context;
use std::sync::Arc;

const IPPROTO_IP: i32 = 0;
const SOL_SOCKET: i32 = 0xffff;

const IP_TTL: i32 = 4;
const SO_BROADCAST: i32 = 0x20;
const SO_LINGER: i32 = 0x80;
const SO_DONTLINGER: i32 = !SO_LINGER;
const SO_OOBINLINE: i32 = 0x100;
const SO_RCVBUF: i32 = 0x1002;
const SO_SNDTIMEO: i32 = 0x1005;
const SO_RCVTIMEO: i32 = 0x1006;
const SO_ERROR: i32 = 0x1007;
const SO_MAX_MSG_SIZE: i32 = 0x2003;

/// The largest datagram, and what Windows reports for SO_RCVBUF on a new socket.
pub const MAX_DATAGRAM: u32 = 65507;
const DEFAULT_RCVBUF: u32 = 65536;
const DEFAULT_TTL: u32 = 128;

pub fn setsockopt(ctx: &mut Context, s: u32, level: i32, name: i32, value: u32, len: i32) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    match set(ctx, &sock, level, name, value, len) {
        Ok(()) => done(0),
        Err(e) => fail(e),
    }
}

fn set(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    level: i32,
    name: i32,
    value: u32,
    len: i32,
) -> Result<(), u32> {
    if !crate::kernel32::vprot::range_allows(value, 4, false) || len < 4 {
        return Err(WSAEFAULT);
    }
    let b = crate::guest::user_bytes(&ctx.memory, value, 4).ok_or(WSAEFAULT)?;
    let v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let mut s = sock.lock();
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    match (level, name) {
        // struct linger: two u_shorts.
        (SOL_SOCKET, SO_LINGER) => {
            s.linger_on = v & 0xffff != 0;
            s.linger_secs = (v >> 16) as u16;
        }
        (SOL_SOCKET, SO_DONTLINGER) => s.linger_on = v == 0,
        (SOL_SOCKET, SO_RCVTIMEO) => s.rcvtimeo = v,
        (SOL_SOCKET, SO_SNDTIMEO) => s.sndtimeo = v,
        (SOL_SOCKET, SO_OOBINLINE) => {
            host.set_oob_inline(v != 0).map_err(from_errno)?;
            s.oob_inline = v != 0;
        }
        (SOL_SOCKET, SO_BROADCAST) => {
            host.set_broadcast(v != 0).map_err(from_errno)?;
            s.broadcast = v != 0;
        }
        (SOL_SOCKET, SO_RCVBUF) => {
            host.set_recv_buffer(v).map_err(from_errno)?;
            s.rcvbuf = v;
        }
        (IPPROTO_IP, IP_TTL) => {
            host.set_ttl(sock.v6, v).map_err(from_errno)?;
            s.ttl = v;
        }
        _ => {
            crate::faked::faked!(
                "ws2_32",
                "setsockopt level {level:#x} option {name:#x}: WSAENOPROTOOPT"
            );
            return Err(WSAENOPROTOOPT);
        }
    }
    Ok(())
}

pub fn getsockopt(ctx: &mut Context, s: u32, level: i32, name: i32, value: u32, len: u32) -> i32 {
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    match get(ctx, &sock, level, name, value, len) {
        // This one leaves the last error as it was (sock_udp).
        Ok(()) if (level, name) == (SOL_SOCKET, SO_MAX_MSG_SIZE) => 0,
        Ok(()) => done(0),
        Err(e) => fail(e),
    }
}

fn get(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    level: i32,
    name: i32,
    value: u32,
    len: u32,
) -> Result<(), u32> {
    let room = addr::read_len(ctx, len)?;
    let v = {
        let mut s = sock.lock();
        match (level, name) {
            (SOL_SOCKET, SO_ERROR) => {
                tcp::settle(sock, &mut s);
                s.so_error
            }
            (SOL_SOCKET, SO_LINGER) => u32::from(s.linger_on) | u32::from(s.linger_secs) << 16,
            (SOL_SOCKET, SO_DONTLINGER) => u32::from(!s.linger_on),
            (SOL_SOCKET, SO_RCVTIMEO) => s.rcvtimeo,
            (SOL_SOCKET, SO_SNDTIMEO) => s.sndtimeo,
            (SOL_SOCKET, SO_OOBINLINE) => u32::from(s.oob_inline),
            (SOL_SOCKET, SO_BROADCAST) => u32::from(s.broadcast),
            (SOL_SOCKET, SO_RCVBUF) => match s.rcvbuf {
                0 => DEFAULT_RCVBUF,
                v => v,
            },
            (SOL_SOCKET, SO_MAX_MSG_SIZE) if !sock.stream => MAX_DATAGRAM,
            (IPPROTO_IP, IP_TTL) => match s.ttl {
                0 => DEFAULT_TTL,
                v => v,
            },
            _ => {
                crate::faked::faked!(
                    "ws2_32",
                    "getsockopt level {level:#x} option {name:#x}: WSAENOPROTOOPT"
                );
                return Err(WSAENOPROTOOPT);
            }
        }
    };
    if room < 4
        || !crate::kernel32::vprot::range_allows(value, 4, true)
        || !crate::guest::write_user(&mut ctx.memory, value, &v.to_le_bytes())
    {
        return Err(WSAEFAULT);
    }
    crate::guest::write_user(&mut ctx.memory, len, &4u32.to_le_bytes());
    Ok(())
}
