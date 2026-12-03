//! Winsock 1.1 (wsock32.dll) without a network: as on a Windows machine with no TCP/IP installed.
//! WSAStartup fails with WSASYSNOTREADY, so programs that check it (Unreal's IpDrv) report "no
//! network" and carry on; socket calls made anyway fail with WSAENETDOWN. Byte-order and address
//! helpers work, since they need no network.
//!
//! The functions are imported by ordinal (wsock32's export ordinals), so each is exported under
//! both names.

use runtime::Context;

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
pub fn WSAStartup(_ctx: &mut Context, wVersionRequested: u32, _lpWSAData: u32) -> u32 {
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
    WSAENETDOWN
}

#[win32_derive::dllexport]
pub fn ordinal111(_ctx: &mut Context) -> u32 {
    WSAENETDOWN
}

#[win32_derive::dllexport]
pub fn socket(_ctx: &mut Context, _af: i32, _type: i32, _protocol: i32) -> u32 {
    fail("socket");
    INVALID_SOCKET
}

#[win32_derive::dllexport]
pub fn ordinal23(ctx: &mut Context, af: i32, type_: i32, protocol: i32) -> u32 {
    socket(ctx, af, type_, protocol)
}

#[win32_derive::dllexport]
pub fn accept(_ctx: &mut Context, _s: u32, _addr: u32, _addrlen: u32) -> u32 {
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
pub fn bind(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    fail("bind")
}

#[win32_derive::dllexport]
pub fn ordinal2(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    fail("bind")
}

#[win32_derive::dllexport]
pub fn closesocket(_ctx: &mut Context, _s: u32) -> i32 {
    fail("closesocket")
}

#[win32_derive::dllexport]
pub fn ordinal3(_ctx: &mut Context, _s: u32) -> i32 {
    fail("closesocket")
}

#[win32_derive::dllexport]
pub fn connect(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    fail("connect")
}

#[win32_derive::dllexport]
pub fn ordinal4(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    fail("connect")
}

#[win32_derive::dllexport]
pub fn getsockname(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    fail("getsockname")
}

#[win32_derive::dllexport]
pub fn ordinal6(_ctx: &mut Context, _s: u32, _name: u32, _namelen: u32) -> i32 {
    fail("getsockname")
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
    fail("getsockopt")
}

#[win32_derive::dllexport]
pub fn ioctlsocket(_ctx: &mut Context, _s: u32, _cmd: u32, _argp: u32) -> i32 {
    fail("ioctlsocket")
}

#[win32_derive::dllexport]
pub fn ordinal12(_ctx: &mut Context, _s: u32, _cmd: u32, _argp: u32) -> i32 {
    fail("ioctlsocket")
}

#[win32_derive::dllexport]
pub fn listen(_ctx: &mut Context, _s: u32, _backlog: u32) -> i32 {
    fail("listen")
}

#[win32_derive::dllexport]
pub fn ordinal13(_ctx: &mut Context, _s: u32, _backlog: u32) -> i32 {
    fail("listen")
}

#[win32_derive::dllexport]
pub fn recv(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
    fail("recv")
}

#[win32_derive::dllexport]
pub fn ordinal16(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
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
    fail("select")
}

#[win32_derive::dllexport]
pub fn send(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
    fail("send")
}

#[win32_derive::dllexport]
pub fn ordinal19(_ctx: &mut Context, _s: u32, _buf: u32, _len: u32, _flags: u32) -> i32 {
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
    fail("setsockopt")
}

#[win32_derive::dllexport]
pub fn shutdown(_ctx: &mut Context, _s: u32, _how: u32) -> i32 {
    fail("shutdown")
}

#[win32_derive::dllexport]
pub fn ordinal22(_ctx: &mut Context, _s: u32, _how: u32) -> i32 {
    fail("shutdown")
}

#[win32_derive::dllexport]
pub fn gethostbyname(_ctx: &mut Context, _name: u32) -> u32 {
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
