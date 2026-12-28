//! A program's sockaddr and the host's address, and the one function that decides where an
//! address of the program's may lead (`route`; deusex-web plans/NETWORK.md 3).

use super::errors::*;
use super::sys::HostInterface;
use runtime::Context;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::Once;

pub const AF_UNSPEC: u16 = 0;
pub const AF_INET: u16 = 2;
/// Winsock's number, not the host's.
pub const AF_INET6: u16 = 23;

/// The `N` bytes at `at`; zeros if they aren't all there.
pub fn bytes_at<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    b.get(at..at.saturating_add(N))
        .and_then(|s| s.try_into().ok())
        .unwrap_or([0; N])
}

/// Copy `bytes` into `into` from `at` on; what doesn't fit is left out.
pub fn put_at(into: &mut [u8], at: usize, bytes: &[u8]) {
    for (to, from) in into.iter_mut().skip(at).zip(bytes) {
        *to = *from;
    }
}

pub const LEN_V4: u32 = 16;
pub const LEN_V6: u32 = 28;

/// How far the program's sockets reach (THESEUS_NET).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    /// `loopback`: this machine only.
    Loopback,
    /// `host`: the host's network.
    Host,
}

/// What an address is about to be used for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Use {
    Bind,
    Connect,
    Send,
}

/// The address to give the host for `to`, or the Winsock error. In `Loopback` nothing outside
/// 127.0.0.0/8 and ::1 comes out of here: "any" is this machine, a broadcast is one datagram to
/// 127.0.0.1, and everything else is refused. `broadcast` is the socket's SO_BROADCAST.
pub fn route(reach: Reach, what: Use, to: SocketAddr, broadcast: bool) -> Result<SocketAddr, u32> {
    if reach == Reach::Host {
        if what != Use::Bind {
            note_beyond_lan(to.ip());
        }
        return Ok(to);
    }
    let port = to.port();
    match to.ip() {
        IpAddr::V4(ip) => {
            route_v4(what, ip, broadcast).map(|ip| SocketAddr::V4(SocketAddrV4::new(ip, port)))
        }
        IpAddr::V6(ip) => {
            let ip = if let Some(v4) = ip.to_ipv4_mapped() {
                route_v4(what, v4, broadcast)?.to_ipv6_mapped()
            } else if ip.is_loopback() || ip.is_unspecified() {
                Ipv6Addr::LOCALHOST
            } else {
                return Err(outside(what));
            };
            Ok(SocketAddr::V6(SocketAddrV6::new(ip, port, 0, 0)))
        }
    }
}

/// One log line the first time the program sends or connects to a machine that is not on the
/// LAN.
fn note_beyond_lan(ip: IpAddr) {
    static REACHED: Once = Once::new();
    if !REACHED.is_completed() && beyond_lan(ip, super::sys::interfaces) {
        REACHED.call_once(|| {
            log::info!("ws2_32: the program reaches beyond the LAN, to {ip}");
        });
    }
}

/// Whether `ip` is another machine that is not on the LAN: not this one, not a private,
/// link-local, multicast or broadcast address, and in no interface's subnet.
/// The interfaces are asked for only where the address alone doesn't tell: this runs for each
/// datagram a LAN game sends.
fn beyond_lan(ip: IpAddr, interfaces: impl FnOnce() -> Vec<HostInterface>) -> bool {
    match ip {
        IpAddr::V4(ip) => beyond_lan_v4(ip, interfaces),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => beyond_lan_v4(v4, interfaces),
            None => {
                !(ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_unicast_link_local()
                    || ip.is_unique_local())
            }
        },
    }
}

fn beyond_lan_v4(ip: Ipv4Addr, interfaces: impl FnOnce() -> Vec<HostInterface>) -> bool {
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || interfaces().iter().any(|i| {
            let mask = u32::from(i.mask);
            mask != 0 && u32::from(ip) & mask == u32::from(i.addr) & mask
        }))
}

fn route_v4(what: Use, ip: Ipv4Addr, broadcast: bool) -> Result<Ipv4Addr, u32> {
    // 127.255.255.255 is loopback's broadcast address; a bind to it is a bind.
    let is_broadcast = ip.is_broadcast() || ip == Ipv4Addr::new(127, 255, 255, 255);
    if is_broadcast && what != Use::Bind {
        // Without SO_BROADCAST a send is refused, a connect is not (sock_udp).
        return if what == Use::Send && !broadcast {
            Err(WSAEACCES)
        } else {
            Ok(Ipv4Addr::LOCALHOST)
        };
    }
    if ip.is_loopback() {
        Ok(ip)
    } else if ip.is_unspecified() {
        Ok(Ipv4Addr::LOCALHOST)
    } else {
        Err(outside(what))
    }
}

/// The error for an address the loopback network doesn't have.
fn outside(what: Use) -> u32 {
    match what {
        // As for an address no interface has (sock_tcp: 192.0.2.1).
        Use::Bind => WSAEADDRNOTAVAIL,
        Use::Connect | Use::Send => WSAENETUNREACH,
    }
}

/// The sockaddr at `name`, `len` bytes long, for a socket of family `v6`. WSAEFAULT if it
/// can't be read or is too short for its family; `other_family` for a family that is neither.
pub fn read(
    ctx: &Context,
    name: u32,
    len: u32,
    v6: bool,
    other_family: u32,
) -> Result<SocketAddr, u32> {
    let bytes = |n: u32| {
        if name == 0 || len < n {
            return Err(WSAEFAULT);
        }
        crate::guest::user_bytes(&ctx.memory, name, n as usize).ok_or(WSAEFAULT)
    };
    let head = bytes(2)?;
    let family = u16::from_le_bytes(bytes_at(head, 0));
    let want = match family {
        AF_INET => LEN_V4,
        AF_INET6 => LEN_V6,
        _ => {
            bytes(LEN_V4)?;
            return Err(other_family);
        }
    };
    let b = bytes(want)?;
    if (family == AF_INET6) != v6 {
        return Err(WSAEAFNOSUPPORT);
    }
    let port = u16::from_be_bytes(bytes_at(b, 2));
    Ok(if v6 {
        let ip: [u8; 16] = bytes_at(b, 8);
        let scope = u32::from_le_bytes(bytes_at(b, 24));
        SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(ip), port, 0, scope))
    } else {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(bytes_at::<4>(b, 4)), port))
    })
}

/// The sockaddr bytes of `addr`.
pub fn bytes_of(addr: &SocketAddr) -> Vec<u8> {
    let mut b = Vec::with_capacity(LEN_V6 as usize);
    match addr {
        SocketAddr::V4(a) => {
            b.extend_from_slice(&AF_INET.to_le_bytes());
            b.extend_from_slice(&a.port().to_be_bytes());
            b.extend_from_slice(&a.ip().octets());
            b.resize(LEN_V4 as usize, 0);
        }
        SocketAddr::V6(a) => {
            b.extend_from_slice(&AF_INET6.to_le_bytes());
            b.extend_from_slice(&a.port().to_be_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
            b.extend_from_slice(&a.ip().octets());
            b.extend_from_slice(&a.scope_id().to_le_bytes());
        }
    }
    b
}

/// The int the program's `len_ptr` holds, if it can be read and written.
pub fn read_len(ctx: &mut Context, len_ptr: u32) -> Result<i32, u32> {
    if !crate::kernel32::vprot::range_allows(len_ptr, 4, true) {
        return Err(WSAEFAULT);
    }
    let b = crate::guest::user_bytes(&ctx.memory, len_ptr, 4).ok_or(WSAEFAULT)?;
    Ok(i32::from_le_bytes(bytes_at(b, 0)))
}

/// Store `addr` at `name` (room: *len_ptr) and its length in *len_ptr. `short` is the error for
/// a room too small (a negative one is WSAEINVAL: sock_tcp's getsockname and accept).
pub fn write(ctx: &mut Context, name: u32, len_ptr: u32, addr: &SocketAddr) -> Result<(), u32> {
    let room = read_len(ctx, len_ptr)?;
    if room < 0 {
        return Err(WSAEINVAL);
    }
    let bytes = bytes_of(addr);
    let n = bytes.len() as u32;
    if (room as u32) < n
        || !crate::kernel32::vprot::range_allows(name, n, true)
        || !crate::guest::write_user(&mut ctx.memory, name, &bytes)
    {
        return Err(WSAEFAULT);
    }
    crate::guest::write_user(&mut ctx.memory, len_ptr, &n.to_le_bytes());
    Ok(())
}
