//! ws2_32.dll (Winsock 2): no network. WSAStartup fails, so programs run without networking
//! (a game then plays locally); anything that gets further fails as a network that is down.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

const WSASYSNOTREADY: i32 = 10091;
const WSAENETDOWN: i32 = 10050;
const WSAHOST_NOT_FOUND: i32 = 11001;
/// INVALID_SOCKET and SOCKET_ERROR: all ones (sign-extended to 64 bits for x64 code).
const FAIL: i32 = -1;
/// A bad address in the arguments (winsock.h: WSABASEERR + 14).
const WSAEFAULT: i32 = 10014;

/// WSAStartup: WSASYSNOTREADY ("the network subsystem is unavailable"), always: there are no
/// sockets in the browser. Wine fills the WSADATA and succeeds for any version with a nonzero
/// major (WSAVERNOTSUPPORTED for major 0, WSAEFAULT for a NULL WSADATA); here every call is
/// refused, registered as faked.
// Wine: dlls/ws2_32/socket.c WSAStartup
#[win32_derive::dllexport]
pub fn WSAStartup(_ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> i32 {
    crate::faked::faked!(
        "ws2_32",
        "WSAStartup: WSASYSNOTREADY, no sockets in the browser (Wine succeeds)"
    );
    WSASYSNOTREADY
}
#[win32_derive::dllexport]
pub fn WSACleanup(_ctx: &mut Context) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn WSAGetLastError(_ctx: &mut Context) -> i32 {
    WSAENETDOWN
}
#[win32_derive::dllexport]
pub fn WSASetLastError(_ctx: &mut Context, iError: i32) {}
#[win32_derive::dllexport]
pub fn WSAIoctl(
    _ctx: &mut Context,
    s: u32,
    dwIoControlCode: u32,
    lpvInBuffer: u32,
    cbInBuffer: u32,
    lpvOutBuffer: u32,
    cbOutBuffer: u32,
    lpcbBytesReturned: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn socket(_ctx: &mut Context, af: i32, ty: i32, protocol: i32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn closesocket(_ctx: &mut Context, s: u32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn bind(_ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn connect(_ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn listen(_ctx: &mut Context, s: u32, backlog: i32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn accept(_ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn send(_ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn recv(_ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn sendto(
    _ctx: &mut Context,
    s: u32,
    buf: u32,
    len: i32,
    flags: i32,
    to: u32,
    tolen: i32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn recvfrom(
    _ctx: &mut Context,
    s: u32,
    buf: u32,
    len: i32,
    flags: i32,
    from: u32,
    fromlen: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn select(
    _ctx: &mut Context,
    nfds: i32,
    readfds: u32,
    writefds: u32,
    exceptfds: u32,
    timeout: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn __WSAFDIsSet(_ctx: &mut Context, fd: u32, set: u32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn ioctlsocket(_ctx: &mut Context, s: u32, cmd: i32, argp: u32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn setsockopt(
    _ctx: &mut Context,
    s: u32,
    level: i32,
    optname: i32,
    optval: u32,
    optlen: i32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn getsockopt(
    _ctx: &mut Context,
    s: u32,
    level: i32,
    optname: i32,
    optval: u32,
    optlen: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn getsockname(_ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn getpeername(_ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn htons(_ctx: &mut Context, hostshort: u32) -> u32 {
    (hostshort as u16).swap_bytes() as u32
}
#[win32_derive::dllexport]
pub fn ntohs(_ctx: &mut Context, netshort: u32) -> u32 {
    (netshort as u16).swap_bytes() as u32
}
/// gethostname: "localhost".
// Wine: dlls/ws2_32/protocol.c gethostname: a NULL buffer, or one too short for the name and its
// nul (namelen <= strlen, a negative namelen too), is SOCKET_ERROR with WSAEFAULT; the strcpy
// into a buffer outside the memory faults (guest::bad_pointer, SOCKET_ERROR).
#[win32_derive::dllexport]
pub fn gethostname(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    let host = b"localhost\0";
    if name == 0 || namelen < host.len() as i32 {
        crate::kernel32::set_last_error(WSAEFAULT as u32);
        return FAIL;
    }
    if !crate::guest::write_user(&mut ctx.memory, name, host) {
        crate::guest::bad_pointer("gethostname", name);
        return FAIL;
    }
    0
}
#[win32_derive::dllexport]
pub fn gethostbyname(_ctx: &mut Context, name: u32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn getaddrinfo(
    _ctx: &mut Context,
    pNodeName: u32,
    pServiceName: u32,
    pHints: u32,
    ppResult: u32,
) -> i32 {
    WSAHOST_NOT_FOUND
}
#[win32_derive::dllexport]
pub fn freeaddrinfo(_ctx: &mut Context, pAddrInfo: u32) {}
#[win32_derive::dllexport]
pub fn getnameinfo(
    _ctx: &mut Context,
    pSockaddr: u32,
    SockaddrLength: i32,
    pNodeBuffer: u32,
    NodeBufferSize: u32,
    pServiceBuffer: u32,
    ServiceBufferSize: u32,
    Flags: i32,
) -> i32 {
    WSAHOST_NOT_FOUND
}

// Imported by ordinal (Warcraft II Remastered): ws2_32's export ordinals.

#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    bind(ctx, s, name, namelen)
}
#[win32_derive::dllexport]
pub fn ordinal3(ctx: &mut Context, s: u32) -> i32 {
    closesocket(ctx, s)
}
#[win32_derive::dllexport]
pub fn ordinal6(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    getsockname(ctx, s, name, namelen)
}
// Halo imports these by ordinal too.
#[win32_derive::dllexport]
pub fn ordinal11(ctx: &mut Context, cp: u32) -> u32 {
    inet_addr(ctx, cp)
}
#[win32_derive::dllexport]
pub fn ordinal12(ctx: &mut Context, addr: u32) -> u32 {
    inet_ntoa(ctx, addr)
}
#[win32_derive::dllexport]
pub fn ordinal52(ctx: &mut Context, name: u32) -> u32 {
    gethostbyname(ctx, name)
}
#[win32_derive::dllexport]
pub fn ordinal57(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    gethostname(ctx, name, namelen)
}
#[win32_derive::dllexport]
pub fn ordinal111(ctx: &mut Context) -> i32 {
    WSAGetLastError(ctx)
}
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, hostshort: u32) -> u32 {
    htons(ctx, hostshort)
}
#[win32_derive::dllexport]
pub fn ordinal10(ctx: &mut Context, s: u32, cmd: i32, argp: u32) -> i32 {
    ioctlsocket(ctx, s, cmd, argp)
}
#[win32_derive::dllexport]
pub fn ordinal17(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: i32,
    flags: i32,
    from: u32,
    fromlen: u32,
) -> i32 {
    recvfrom(ctx, s, buf, len, flags, from, fromlen)
}
#[win32_derive::dllexport]
pub fn ordinal20(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: i32,
    flags: i32,
    to: u32,
    tolen: i32,
) -> i32 {
    sendto(ctx, s, buf, len, flags, to, tolen)
}
#[win32_derive::dllexport]
pub fn ordinal21(
    ctx: &mut Context,
    s: u32,
    level: i32,
    optname: i32,
    optval: u32,
    optlen: i32,
) -> i32 {
    setsockopt(ctx, s, level, optname, optval, optlen)
}
#[win32_derive::dllexport]
pub fn ordinal23(ctx: &mut Context, af: i32, ty: i32, protocol: i32) -> i32 {
    socket(ctx, af, ty, protocol)
}
#[win32_derive::dllexport]
pub fn ordinal115(ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> i32 {
    WSAStartup(ctx, wVersionRequested, lpWSAData)
}
#[win32_derive::dllexport]
pub fn ordinal116(ctx: &mut Context) -> i32 {
    WSACleanup(ctx)
}

// Hitman: Blood Money's imports (its online features; WSAStartup failing keeps them off).
#[win32_derive::dllexport]
pub fn WSASocketA(
    _ctx: &mut Context,
    af: i32,
    ty: i32,
    protocol: i32,
    lpProtocolInfo: u32,
    g: u32,
    dwFlags: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn WSACreateEvent(_ctx: &mut Context) -> u32 {
    0 // WSA_INVALID_EVENT
}
#[win32_derive::dllexport]
pub fn WSACloseEvent(_ctx: &mut Context, hEvent: u32) -> bool {
    true
}
#[win32_derive::dllexport]
pub fn WSAResetEvent(_ctx: &mut Context, hEvent: u32) -> bool {
    true
}
#[win32_derive::dllexport]
pub fn WSAWaitForMultipleEvents(
    _ctx: &mut Context,
    cEvents: u32,
    lphEvents: u32,
    fWaitAll: bool,
    dwTimeout: u32,
    fAlertable: bool,
) -> u32 {
    0x102 // WSA_WAIT_TIMEOUT
}
#[win32_derive::dllexport]
pub fn WSAGetOverlappedResult(
    _ctx: &mut Context,
    s: u32,
    lpOverlapped: u32,
    lpcbTransfer: u32,
    fWait: bool,
    lpdwFlags: u32,
) -> bool {
    false
}
#[win32_derive::dllexport]
pub fn WSARecvFrom(
    _ctx: &mut Context,
    s: u32,
    lpBuffers: u32,
    dwBufferCount: u32,
    lpNumberOfBytesRecvd: u32,
    lpFlags: u32,
    lpFrom: u32,
    lpFromlen: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn WSASendTo(
    _ctx: &mut Context,
    s: u32,
    lpBuffers: u32,
    dwBufferCount: u32,
    lpNumberOfBytesSent: u32,
    dwFlags: u32,
    lpTo: u32,
    iTolen: i32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> i32 {
    FAIL
}
#[win32_derive::dllexport]
pub fn inet_addr(ctx: &mut Context, cp: u32) -> u32 {
    crate::wsock32::inet_addr(ctx, cp)
}
#[win32_derive::dllexport]
pub fn ntohl(_ctx: &mut Context, netlong: u32) -> u32 {
    netlong.swap_bytes()
}
/// htonl: the long in network (big-endian) order.
// Wine: dlls/ws2_32/protocol.c htonl
#[win32_derive::dllexport]
pub fn htonl(_ctx: &mut Context, hostlong: u32) -> u32 {
    hostlong.swap_bytes()
}
/// inet_ntoa: the dotted address in one buffer per thread on Windows; one shared buffer here.
#[win32_derive::dllexport]
pub fn inet_ntoa(ctx: &mut Context, addr: u32) -> u32 {
    static BUF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let mut buf = BUF.load(std::sync::atomic::Ordering::Relaxed);
    if buf == 0 {
        buf = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, 16);
        BUF.store(buf, std::sync::atomic::Ordering::Relaxed);
    }
    let b = addr.to_le_bytes();
    let s = format!("{}.{}.{}.{}\0", b[0], b[1], b[2], b[3]);
    // Wine: dlls/ws2_32/protocol.c inet_ntoa: sprintf into the per-thread buffer (16 bytes: the
    // longest address and its nul fit). Ours is a heap block, so it is guest memory.
    if !crate::guest::write_bytes(&mut ctx.memory, buf, s.as_bytes()) {
        log::error!("inet_ntoa: buffer {buf:#x} isn't guest memory");
        return 0;
    }
    buf
}

// Multiplayer-only entry points of id Tech 4 (Prey): listening and accepting aren't supported.

/// accept (ordinal 1): INVALID_SOCKET.
#[win32_derive::dllexport]
pub fn ordinal1(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("ws2_32!accept", 0xffff_ffffu32, a0, a1, a2)
}

/// listen (ordinal 13): SOCKET_ERROR.
#[win32_derive::dllexport]
pub fn ordinal13(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("ws2_32!listen", 0xffff_ffffu32, a0, a1)
}

/// ntohs (ordinal 15).
#[win32_derive::dllexport]
pub fn ordinal15(_ctx: &mut Context, netshort: u32) -> u32 {
    (netshort as u16).swap_bytes() as u32
}

/// gethostbyaddr (ordinal 51): no host.
#[win32_derive::dllexport]
pub fn ordinal51(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("ws2_32!gethostbyaddr", 0u32, a0, a1, a2)
}

/// WSASetLastError (ordinal 112).
#[win32_derive::dllexport]
pub fn ordinal112(ctx: &mut Context, iError: i32) {
    WSASetLastError(ctx, iError)
}

/// WSACancelBlockingCall (ordinal 113): nothing blocks.
#[win32_derive::dllexport]
pub fn ordinal113(_ctx: &mut Context) -> i32 {
    0
}

/// __WSAFDIsSet (ordinal 151): whether socket `s` is in the fd_set (count, then sockets).
// Wine: dlls/ws2_32/socket.c __WSAFDIsSet (fd_count read as is there; here at most FD_SETSIZE,
// 64, entries)
#[win32_derive::dllexport]
pub fn ordinal151(ctx: &mut Context, s: u32, set: u32) -> u32 {
    let n = ctx.memory.read::<u32>(set).min(64);
    (0..n)
        .filter_map(|i| set.checked_add(4)?.checked_add(i.checked_mul(4)?))
        .any(|a| ctx.memory.read::<u32>(a) == s) as u32
}

#[cfg(test)]
mod edge_tests {
    /// WSAStartup refuses whatever the version: no sockets in the browser.
    #[test]
    fn startup_refused() {
        let mut ctx = crate::test_util::context();
        assert_eq!(
            super::WSAStartup(&mut ctx, 0x202, 0x2000),
            super::WSASYSNOTREADY
        );
        assert_eq!(super::WSAStartup(&mut ctx, 0x101, 0), super::WSASYSNOTREADY);
    }

    /// htonl and ntohl swap a long's bytes (Wine: dlls/ws2_32/protocol.c).
    #[test]
    fn byte_order() {
        let mut ctx = crate::test_util::context();
        assert_eq!(super::htonl(&mut ctx, 0x1234_5678), 0x7856_3412);
        assert_eq!(super::ntohl(&mut ctx, 0x7856_3412), 0x1234_5678);
    }

    /// __WSAFDIsSet of an fd_set at the top of the address space: the entries past 4 GB aren't
    /// read (no overflow); one in the set is found.
    #[test]
    fn fd_isset_at_edges() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<[u32; 3]>(0x2000, [2, 7, 9]);
        assert_eq!(super::ordinal151(&mut ctx, 9, 0x2000), 1);
        assert_eq!(super::ordinal151(&mut ctx, 8, 0x2000), 0);
        let _ = super::ordinal151(&mut ctx, 9, u32::MAX - 3);
    }

    // provenance: wine-data dlls/ws2_32/tests (test_gethostname) (LGPL-2.1-or-later)
    /// gethostname: Wine's protocol.c refuses a NULL buffer, a short one and a negative length
    /// with SOCKET_ERROR and WSAEFAULT, leaving the buffer as it was (tests/protocol.c
    /// test_gethostname: NULL, and a length of strlen(name), are WSAEFAULT; strlen + 1 succeeds);
    /// a buffer past the memory fails instead of slicing past it.
    #[test]
    fn gethostname_bad_buffers() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<[u8; 9]>(0x2000, *b"deadbeef\0");
        for (name, len) in [(0, 64), (0x2000, 9), (0x2000, -1), (0x2000, i32::MIN)] {
            crate::kernel32::set_last_error(0);
            assert_eq!(
                super::gethostname(&mut ctx, name, len),
                -1,
                "{name:#x} {len}"
            );
            assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10014);
        }
        assert_eq!(ctx.memory.read::<[u8; 9]>(0x2000), *b"deadbeef\0");
        let end = ctx.memory.bytes.len() as u32;
        assert_eq!(super::gethostname(&mut ctx, end - 4, 64), -1);
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 998);
        assert_eq!(super::gethostname(&mut ctx, 0x2000, 10), 0);
        assert_eq!(ctx.memory.read::<[u8; 10]>(0x2000), *b"localhost\0");
    }
}
