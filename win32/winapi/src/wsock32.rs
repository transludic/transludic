//! Winsock 1.1 (wsock32.dll) without a network: as on a Windows machine with no TCP/IP installed.
//! WSAStartup fails with WSASYSNOTREADY, so programs that check it (Unreal's IpDrv) report "no
//! network" and carry on; socket calls made anyway fail with WSAENETDOWN. Byte-order and address
//! helpers work, since they need no network.
//!
//! `THESEUS_NET=null`: a network nobody else is on, for a game server that has to listen (UT's
//! `ucc server`, the headless benchmark). WSAStartup succeeds, sockets are created, bound and
//! configured, sends go nowhere, and receives find nothing (WSAEWOULDBLOCK, select: none
//! ready). The host is "localhost" at 127.0.0.1. Nothing touches the host's network.
//!
//! The functions are imported by ordinal (wsock32's export ordinals), so each is exported under
//! both names.

use runtime::Context;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

const WSAEWOULDBLOCK: u32 = 10035;

/// THESEUS_NET=null (see above).
static NULL: LazyLock<bool> =
    LazyLock::new(|| host::env_var("THESEUS_NET").as_deref() == Some("null"));
fn null() -> bool {
    *NULL
}

/// The null network: the last error, the next socket handle, the last bound port (network order).
static LAST_ERROR: AtomicU32 = AtomicU32::new(0);
static NEXT_SOCKET: AtomicU32 = AtomicU32::new(0x100);
static PORT: AtomicU32 = AtomicU32::new(0);

/// A null-network call that succeeds.
fn ok(name: &str) -> i32 {
    log::debug!("wsock32: {name} (null network)");
    0
}

/// A null-network receive: nothing has arrived.
fn would_block() -> i32 {
    LAST_ERROR.store(WSAEWOULDBLOCK, Ordering::Relaxed);
    SOCKET_ERROR
}

const WSASYSNOTREADY: u32 = 10091;
const WSAENETDOWN: u32 = 10050;
const INVALID_SOCKET: u32 = !0;
const SOCKET_ERROR: i32 = -1;
const INADDR_NONE: u32 = !0;

/// The error WSAGetLastError reports: every call that can fail fails with "network down".
fn fail(name: &str) -> i32 {
    log::warn!("wsock32: {name}: no network");
    SOCKET_ERROR
}

#[win32_derive::dllexport]
pub fn WSAStartup(ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> u32 {
    if null() {
        // WSADATA: wVersion, wHighVersion, szDescription[257], szSystemStatus[129],
        // iMaxSockets, iMaxUdpDg, lpVendorInfo (400 bytes).
        if lpWSAData != 0 {
            ctx.memory[lpWSAData..][..400].fill(0);
            ctx.memory.write::<u16>(lpWSAData, 0x101);
            ctx.memory.write::<u16>(lpWSAData + 2, 0x101);
            for (i, &b) in b"Theseus null network".iter().enumerate() {
                ctx.memory.write::<u8>(lpWSAData + 4 + i as u32, b);
            }
            ctx.memory.write::<u16>(lpWSAData + 390, 256);
            ctx.memory.write::<u16>(lpWSAData + 392, 65467);
        }
        log::info!("wsock32: WSAStartup({wVersionRequested:#x}): null network (THESEUS_NET=null)");
        return 0;
    }
    log::warn!("wsock32: WSAStartup({wVersionRequested:#x}): no network (WSASYSNOTREADY)");
    WSASYSNOTREADY
}

#[win32_derive::dllexport]
pub fn ordinal115(ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> u32 {
    WSAStartup(ctx, wVersionRequested, lpWSAData)
}

#[win32_derive::dllexport]
pub fn WSACleanup(_ctx: &mut Context) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn ordinal116(_ctx: &mut Context) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn WSAGetLastError(_ctx: &mut Context) -> u32 {
    if null() {
        return LAST_ERROR.load(Ordering::Relaxed);
    }
    WSAENETDOWN
}

#[win32_derive::dllexport]
pub fn ordinal111(ctx: &mut Context) -> u32 {
    WSAGetLastError(ctx)
}

#[win32_derive::dllexport]
pub fn socket(_ctx: &mut Context, _af: i32, _type: i32, _protocol: i32) -> u32 {
    if null() {
        return NEXT_SOCKET.fetch_add(4, Ordering::Relaxed);
    }
    fail("socket");
    INVALID_SOCKET
}

#[win32_derive::dllexport]
pub fn ordinal23(ctx: &mut Context, af: i32, type_: i32, protocol: i32) -> u32 {
    socket(ctx, af, type_, protocol)
}

#[win32_derive::dllexport]
pub fn accept(_ctx: &mut Context, _s: u32, _addr: u32, _addrlen: u32) -> u32 {
    if null() {
        would_block();
        return INVALID_SOCKET;
    }
    fail("accept");
    INVALID_SOCKET
}

#[win32_derive::dllexport]
pub fn ordinal1(ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> u32 {
    accept(ctx, s, addr, addrlen)
}

// The calls that report failure with SOCKET_ERROR. No socket was ever created, so any socket a
// program passes is invalid. (Written out one by one: tools/winapi_have.py reads the source.)

#[win32_derive::dllexport]
pub fn bind(ctx: &mut Context, _s: u32, name: u32, _namelen: u32) -> i32 {
    if null() {
        // sockaddr_in: family, port (network order), address.
        let mut port = ctx.memory.read::<u16>(name + 2) as u32;
        if port == 0 {
            port = 7777u16.swap_bytes() as u32;
        }
        PORT.store(port, Ordering::Relaxed);
        return ok("bind");
    }
    fail("bind")
}

#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    bind(ctx, s, name, namelen)
}

#[win32_derive::dllexport]
pub fn closesocket(_ctx: &mut Context, _s: u32) -> i32 {
    if null() {
        return ok("closesocket");
    }
    fail("closesocket")
}

#[win32_derive::dllexport]
pub fn ordinal3(_ctx: &mut Context, _s: u32) -> i32 {
    if null() {
        return ok("closesocket");
    }
    fail("closesocket")
}

#[win32_derive::dllexport]
pub fn connect(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    if null() {
        return ok("connect");
    }
    fail("connect")
}

#[win32_derive::dllexport]
pub fn ordinal4(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    if null() {
        return ok("connect");
    }
    fail("connect")
}

#[win32_derive::dllexport]
pub fn getsockname(ctx: &mut Context, _s: u32, name: u32, namelen: u32) -> i32 {
    if null() {
        ctx.memory[name..][..16].fill(0);
        ctx.memory.write::<u16>(name, 2); // AF_INET
        ctx.memory
            .write::<u16>(name + 2, PORT.load(Ordering::Relaxed) as u16);
        ctx.memory
            .write::<u32>(name + 4, u32::from_le_bytes([127, 0, 0, 1]));
        if namelen != 0 {
            ctx.memory.write::<u32>(namelen, 16);
        }
        return 0;
    }
    fail("getsockname")
}

#[win32_derive::dllexport]
pub fn ordinal6(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    getsockname(ctx, s, name, namelen)
}

#[win32_derive::dllexport]
pub fn getsockopt(
    _ctx: &mut Context,
    _s: u32,
    _level: u32,
    _optname: u32,
    _optval: u32,
    _optlen: u32,
) -> i32 {
    if null() {
        return ok("getsockopt");
    }
    fail("getsockopt")
}

#[win32_derive::dllexport]
pub fn ordinal7(
    _ctx: &mut Context,
    _s: u32,
    _level: u32,
    _optname: u32,
    _optval: u32,
    _optlen: u32,
) -> i32 {
    if null() {
        return ok("getsockopt");
    }
    fail("getsockopt")
}

#[win32_derive::dllexport]
pub fn ioctlsocket(_ctx: &mut Context, _s: u32, _cmd: u32, _argp: u32) -> i32 {
    if null() {
        return ok("ioctlsocket");
    }
    fail("ioctlsocket")
}

#[win32_derive::dllexport]
pub fn ordinal12(_ctx: &mut Context, _s: u32, _cmd: u32, _argp: u32) -> i32 {
    if null() {
        return ok("ioctlsocket");
    }
    fail("ioctlsocket")
}

#[win32_derive::dllexport]
pub fn listen(_ctx: &mut Context, _s: u32, _backlog: u32) -> i32 {
    if null() {
        return ok("listen");
    }
    fail("listen")
}

#[win32_derive::dllexport]
pub fn ordinal13(_ctx: &mut Context, _s: u32, _backlog: u32) -> i32 {
    if null() {
        return ok("listen");
    }
    fail("listen")
}

#[win32_derive::dllexport]
pub fn recv(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
    if null() {
        return would_block();
    }
    fail("recv")
}

#[win32_derive::dllexport]
pub fn ordinal16(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
    if null() {
        return would_block();
    }
    fail("recv")
}

#[win32_derive::dllexport]
pub fn recvfrom(
    _ctx: &mut Context,
    _s: u32,
    _buf: u32,
    _len: u32,
    _flags: u32,
    _from: u32,
    _fromlen: u32,
) -> i32 {
    if null() {
        return would_block();
    }
    fail("recvfrom")
}

#[win32_derive::dllexport]
pub fn ordinal17(
    _ctx: &mut Context,
    _s: u32,
    _buf: u32,
    _len: u32,
    _flags: u32,
    _from: u32,
    _fromlen: u32,
) -> i32 {
    if null() {
        return would_block();
    }
    fail("recvfrom")
}

#[win32_derive::dllexport]
pub fn select(
    _ctx: &mut Context,
    _nfds: u32,
    _readfds: u32,
    _writefds: u32,
    _exceptfds: u32,
    _timeout: u32,
) -> i32 {
    if null() {
        return 0; // nothing ready
    }
    fail("select")
}

#[win32_derive::dllexport]
pub fn ordinal18(
    _ctx: &mut Context,
    _nfds: u32,
    _readfds: u32,
    _writefds: u32,
    _exceptfds: u32,
    _timeout: u32,
) -> i32 {
    if null() {
        return 0; // nothing ready
    }
    fail("select")
}

#[win32_derive::dllexport]
pub fn send(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
    if null() {
        return _len as i32;
    }
    fail("send")
}

#[win32_derive::dllexport]
pub fn ordinal19(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
    if null() {
        return _len as i32;
    }
    fail("send")
}

#[win32_derive::dllexport]
pub fn sendto(
    _ctx: &mut Context,
    _s: u32,
    _buf: u32,
    _len: u32,
    _flags: u32,
    _to: u32,
    _tolen: u32,
) -> i32 {
    if null() {
        return _len as i32;
    }
    fail("sendto")
}

#[win32_derive::dllexport]
pub fn ordinal20(
    _ctx: &mut Context,
    _s: u32,
    _buf: u32,
    _len: u32,
    _flags: u32,
    _to: u32,
    _tolen: u32,
) -> i32 {
    if null() {
        return _len as i32;
    }
    fail("sendto")
}

#[win32_derive::dllexport]
pub fn setsockopt(
    _ctx: &mut Context,
    _s: u32,
    _level: u32,
    _optname: u32,
    _optval: u32,
    _optlen: u32,
) -> i32 {
    if null() {
        return ok("setsockopt");
    }
    fail("setsockopt")
}

#[win32_derive::dllexport]
pub fn ordinal21(
    _ctx: &mut Context,
    _s: u32,
    _level: u32,
    _optname: u32,
    _optval: u32,
    _optlen: u32,
) -> i32 {
    if null() {
        return ok("setsockopt");
    }
    fail("setsockopt")
}

#[win32_derive::dllexport]
pub fn shutdown(_ctx: &mut Context, _s: u32, _how: u32) -> i32 {
    if null() {
        return ok("shutdown");
    }
    fail("shutdown")
}

#[win32_derive::dllexport]
pub fn ordinal22(_ctx: &mut Context, _s: u32, _how: u32) -> i32 {
    if null() {
        return ok("shutdown");
    }
    fail("shutdown")
}

#[win32_derive::dllexport]
pub fn gethostbyname(ctx: &mut Context, _name: u32) -> u32 {
    if null() {
        return localhost_hostent(ctx);
    }
    fail("gethostbyname");
    0
}

#[win32_derive::dllexport]
pub fn ordinal52(ctx: &mut Context, name: u32) -> u32 {
    gethostbyname(ctx, name)
}

#[win32_derive::dllexport]
pub fn gethostname(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    const HOST: &[u8] = b"localhost\0";
    if name == 0 || (namelen as usize) < HOST.len() {
        return fail("gethostname");
    }
    for (i, &b) in HOST.iter().enumerate() {
        ctx.memory.write::<u8>(name + i as u32, b);
    }
    0
}

#[win32_derive::dllexport]
pub fn ordinal57(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    gethostname(ctx, name, namelen)
}

#[win32_derive::dllexport]
pub fn htonl(_ctx: &mut Context, hostlong: u32) -> u32 {
    hostlong.swap_bytes()
}

#[win32_derive::dllexport]
pub fn ordinal8(_ctx: &mut Context, hostlong: u32) -> u32 {
    hostlong.swap_bytes()
}

#[win32_derive::dllexport]
pub fn ntohl(_ctx: &mut Context, netlong: u32) -> u32 {
    netlong.swap_bytes()
}

#[win32_derive::dllexport]
pub fn ordinal14(_ctx: &mut Context, netlong: u32) -> u32 {
    netlong.swap_bytes()
}

#[win32_derive::dllexport]
pub fn htons(_ctx: &mut Context, hostshort: u32) -> u32 {
    (hostshort as u16).swap_bytes() as u32
}

#[win32_derive::dllexport]
pub fn ordinal9(_ctx: &mut Context, hostshort: u32) -> u32 {
    (hostshort as u16).swap_bytes() as u32
}

#[win32_derive::dllexport]
pub fn ntohs(_ctx: &mut Context, netshort: u32) -> u32 {
    (netshort as u16).swap_bytes() as u32
}

#[win32_derive::dllexport]
pub fn ordinal15(_ctx: &mut Context, netshort: u32) -> u32 {
    (netshort as u16).swap_bytes() as u32
}

/// "a.b.c.d" to an address in network byte order, INADDR_NONE if it isn't one.
#[win32_derive::dllexport]
pub fn inet_addr(ctx: &mut Context, cp: u32) -> u32 {
    if cp == 0 {
        return INADDR_NONE;
    }
    let s = ctx.memory.read_str(cp);
    let parts: Vec<Option<u8>> = s.trim().split('.').map(|p| p.parse().ok()).collect();
    match parts[..] {
        [Some(a), Some(b), Some(c), Some(d)] => u32::from_le_bytes([a, b, c, d]),
        _ => INADDR_NONE,
    }
}

#[win32_derive::dllexport]
pub fn ordinal10(ctx: &mut Context, cp: u32) -> u32 {
    inet_addr(ctx, cp)
}

/// The null network's hostent for any name: "localhost", 127.0.0.1. Allocated once.
fn localhost_hostent(ctx: &mut Context) -> u32 {
    static HOSTENT: AtomicU32 = AtomicU32::new(0);
    let h = HOSTENT.load(Ordering::Relaxed);
    if h != 0 {
        return h;
    }
    // hostent (16 bytes): h_name, h_aliases, h_addrtype (u16), h_length (u16), h_addr_list;
    // then the name, the alias list (empty), the address list and the address.
    let h = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 64);
    let (name, aliases, list, addr) = (h + 16, h + 28, h + 32, h + 40);
    ctx.memory[h..][..64].fill(0);
    for (i, &b) in b"localhost\0".iter().enumerate() {
        ctx.memory.write::<u8>(name + i as u32, b);
    }
    ctx.memory.write::<u32>(h, name);
    ctx.memory.write::<u32>(h + 4, aliases);
    ctx.memory.write::<u16>(h + 8, 2); // AF_INET
    ctx.memory.write::<u16>(h + 10, 4);
    ctx.memory.write::<u32>(h + 12, list);
    ctx.memory.write::<u32>(list, addr);
    ctx.memory
        .write::<u32>(addr, u32::from_le_bytes([127, 0, 0, 1]));
    HOSTENT.store(h, Ordering::Relaxed);
    h
}

/// __WSAFDIsSet by ordinal (151; Halo): ws2_32's.
#[win32_derive::dllexport]
pub fn ordinal151(ctx: &mut Context, fd: u32, set: u32) -> i32 {
    crate::ws2_32::__WSAFDIsSet(ctx, fd, set)
}
