//! ws2_32.dll (Winsock 2). Its own WSAStartup is refused (issue 2127: Hitman: Blood Money's online
//! code relies on it). wsock32's WSAStartup starts a null network (wsock32.rs; issue 2116), and
//! while it runs the calls Crysis's CryNetwork makes here on its sockets (WSAIoctl, WSASend,
//! WSARecv, WSASendTo, WSARecvFrom) answer on it. Otherwise everything meets Winsock as Wine leaves
//! it when WSAStartup never succeeded: no socket can be created (WSANOTINITIALISED), every socket a program passes is
//! not one (WSAENOTSOCK), name lookups aren't started (WSANOTINITIALISED). Each of those results
//! was recorded under Wine 12 by deusex-web tools/wineprobe/ws2_32_nostartup.c (its .wine.txt);
//! the edge tests below check them. Address and byte-order helpers need no network and work.
//! The error a call sets is the thread's last error, as Wine's WSAGetLastError reads it.

#![allow(non_snake_case, unused_variables)]

use crate::Uptr;
use runtime::Context;
use std::sync::atomic::{AtomicU32, Ordering};

const WSASYSNOTREADY: i32 = 10091;
const WSAEFAULT: u32 = 10014;
const WSAEINVAL: u32 = 10022;
const WSAENOTSOCK: u32 = 10038;
const WSANOTINITIALISED: u32 = 10093;
/// ERROR_INVALID_PARAMETER as Winsock names it.
const WSA_INVALID_PARAMETER: u32 = 87;
const WSA_WAIT_FAILED: u32 = 0xffff_ffff;
const WSA_MAXIMUM_WAIT_EVENTS: u32 = 64;
/// INVALID_SOCKET and SOCKET_ERROR: all ones (sign-extended to 64 bits for x64 code).
const FAIL: i32 = -1;
const INADDR_NONE: u32 = !0;

/// A call that fails with `err` as its last error (SOCKET_ERROR or INVALID_SOCKET).
fn fail_with(err: u32) -> i32 {
    crate::kernel32::set_last_error(err);
    FAIL
}

/// A call on a socket: none exists, so whatever the program passes is not a socket.
// provenance: clean tools/wineprobe/ws2_32_nostartup.c (Wine 12 run outputs)
fn not_a_socket() -> i32 {
    fail_with(WSAENOTSOCK)
}

/// WSAStartup: WSASYSNOTREADY ("the network subsystem is unavailable"), always (issue 2127; wsock32's
/// starts the null network). Wine fills the WSADATA and succeeds for any version with a nonzero
/// major (WSAVERNOTSUPPORTED for major 0, WSAEFAULT for a NULL WSADATA); here every call is
/// refused, registered as faked.
// provenance: wine-informed dlls/ws2_32/socket.c WSAStartup
// Wine: dlls/ws2_32/socket.c WSAStartup
#[win32_derive::dllexport]
pub fn WSAStartup(_ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> i32 {
    crate::wsock32::log_network();
    // On a host network ws2_32 starts it too, and counts with wsock32.
    #[cfg(all(unix, not(target_family = "wasm")))]
    if crate::wsock32::real_network().is_some() {
        return crate::wsock32::start_real(_ctx, wVersionRequested, lpWSAData) as i32;
    }
    crate::faked::faked!(
        "ws2_32",
        "WSAStartup: WSASYSNOTREADY, no sockets in the browser (Wine succeeds)"
    );
    WSASYSNOTREADY
}

/// WSACleanup: ends one of wsock32's null-network startups (0); the last one closes every socket
/// (as Wine's); with none left, SOCKET_ERROR, WSANOTINITIALISED.
// provenance: wine-informed dlls/ws2_32/socket.c WSACleanup
// Wine: dlls/ws2_32/socket.c WSACleanup (num_startup: decremented, or 0: WSANOTINITIALISED)
#[win32_derive::dllexport]
pub fn WSACleanup(_ctx: &mut Context) -> i32 {
    if crate::wsock32::end_startup() {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if crate::wsock32::real_network().is_some() {
            if !net::sock::on() {
                // The last one (the closes leave the last error as it was).
                let before = crate::last_error::read_last_error(_ctx);
                net::sock::close_all(_ctx);
                crate::kernel32::set_last_error(before);
            }
            return 0;
        }
        if !crate::wsock32::null() {
            null_net::close_all(_ctx);
        }
        return 0;
    }
    fail_with(WSANOTINITIALISED)
}

/// The thread's last error.
// provenance: wine-informed dlls/ws2_32/socket.c WSAGetLastError
// Wine: dlls/ws2_32/socket.c WSAGetLastError (GetLastError)
#[win32_derive::dllexport]
pub fn WSAGetLastError(ctx: &mut Context) -> i32 {
    crate::kernel32::GetLastError(ctx) as i32
}

// provenance: wine-informed dlls/ws2_32/socket.c WSASetLastError
// Wine: dlls/ws2_32/socket.c WSASetLastError (SetLastError)
#[win32_derive::dllexport]
pub fn WSASetLastError(_ctx: &mut Context, iError: i32) {
    crate::kernel32::set_last_error(iError as u32);
}

// provenance: wine-informed dlls/ws2_32/socket.c WSAIoctl
// Wine: dlls/ws2_32/socket.c WSAIoctl (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
/// WSAIoctl, ioctlsocket and the other calls on a socket: WSAENOTSOCK, their out-parameters
/// untouched (Wine 12, never started: tools/wineprobe/ws2_32_nostartup.wine.txt). While the null
/// network runs, its sockets answer there (null_net::ioctl).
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
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        let args = net::calls::Ioctl {
            code: dwIoControlCode,
            input: lpvInBuffer,
            input_len: cbInBuffer,
            output: lpvOutBuffer,
            output_len: cbOutBuffer,
            returned: lpcbBytesReturned,
            overlapped: lpOverlapped,
            completion: lpCompletionRoutine,
        };
        return net::calls::wsa_ioctl(_ctx, s, args);
    }
    if crate::wsock32::null() {
        return null_net::ioctl(
            _ctx,
            s,
            dwIoControlCode,
            lpvInBuffer,
            cbInBuffer,
            lpvOutBuffer,
            cbOutBuffer,
            lpcbBytesReturned,
        );
    }
    not_a_socket()
}
/// socket: INVALID_SOCKET, WSANOTINITIALISED, whatever the family, type and protocol.
// provenance: wine-informed dlls/ws2_32/socket.c WSASocketW
// Wine: dlls/ws2_32/socket.c WSASocketW (num_startup 0)
#[win32_derive::dllexport]
pub fn socket(_ctx: &mut Context, af: i32, ty: i32, protocol: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::sock::create(af, ty, protocol, true) as i32;
    }
    fail_with(WSANOTINITIALISED)
}
/// closesocket: WSANOTINITIALISED (checked before the socket).
// provenance: wine-informed dlls/ws2_32/socket.c closesocket
// Wine: dlls/ws2_32/socket.c closesocket (num_startup 0)
#[win32_derive::dllexport]
pub fn closesocket(_ctx: &mut Context, s: u32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::sock::close(s);
    }
    fail_with(WSANOTINITIALISED)
}
// provenance: wine-informed dlls/ws2_32/socket.c bind
// Wine: dlls/ws2_32/socket.c bind (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn bind(_ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::bind(_ctx, s, name, namelen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c connect
// Wine: dlls/ws2_32/socket.c connect (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn connect(_ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::connect(_ctx, s, name, namelen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c listen
// Wine: dlls/ws2_32/socket.c listen (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn listen(_ctx: &mut Context, s: u32, backlog: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::listen(_ctx, s, backlog);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c accept
// Wine: dlls/ws2_32/socket.c accept (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn accept(_ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::accept(_ctx, s, addr, addrlen) as i32;
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c send
// Wine: dlls/ws2_32/socket.c send (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn send(_ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::send(_ctx, s, buf, len, flags);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c recv
// Wine: dlls/ws2_32/socket.c recv (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn recv(_ctx: &mut Context, s: u32, buf: u32, len: i32, flags: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::recv(_ctx, s, buf, len, flags);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c sendto
// Wine: dlls/ws2_32/socket.c sendto (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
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
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::sendto(_ctx, s, buf, len, flags, to, tolen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c recvfrom
// Wine: dlls/ws2_32/socket.c recvfrom (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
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
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::recvfrom(_ctx, s, buf, len, flags, from, fromlen);
    }
    not_a_socket()
}
/// select: WSAEINVAL when the sets hold no socket at all (NULL or empty), else WSAENOTSOCK for
/// the sockets they hold. The sets are left as they were.
// provenance: wine-informed dlls/ws2_32/socket.c select
// Wine: dlls/ws2_32/socket.c select (poll_count 0: WSAEINVAL)
#[win32_derive::dllexport]
pub fn select(
    ctx: &mut Context,
    nfds: i32,
    readfds: u32,
    writefds: u32,
    exceptfds: u32,
    timeout: u32,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::select::select(ctx, readfds, writefds, exceptfds, timeout);
    }
    let held = [readfds, writefds, exceptfds]
        .into_iter()
        .any(|set| set != 0 && ctx.memory.read::<u32>(set) != 0);
    fail_with(if held { WSAENOTSOCK } else { WSAEINVAL })
}
/// __WSAFDIsSet: whether socket `s` is among the fd_set's first fd_count entries (here at
/// most FD_SETSIZE, 64; Wine reads fd_count as is).
// provenance: wine-informed dlls/ws2_32/socket.c __WSAFDIsSet
// Wine: dlls/ws2_32/socket.c __WSAFDIsSet
#[win32_derive::dllexport]
pub fn __WSAFDIsSet(ctx: &mut Context, fd: Uptr, set: u32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        // (No socket's value has more than 32 bits.)
        return u32::try_from(fd.0).is_ok_and(|fd| net::select::is_set(ctx, fd, set)) as i32;
    }
    let Some(n) =
        crate::guest::user_bytes(&ctx.memory, set, 4).map(|_| ctx.memory.read::<u32>(set))
    else {
        return 0;
    };
    // fd_array is at +4, in a 64-bit program at +8 with 8-byte SOCKETs, compared whole.
    let size = crate::guest::ptr_size(ctx);
    (0..n.min(64))
        .filter_map(|i| set.checked_add(size)?.checked_add(i.checked_mul(size)?))
        .any(|a| crate::guest::read_ptr(ctx, a) == Some(fd.0)) as i32
}
// provenance: wine-informed dlls/ws2_32/socket.c ioctlsocket
// Wine: dlls/ws2_32/socket.c ioctlsocket (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ioctlsocket(_ctx: &mut Context, s: u32, cmd: i32, argp: u32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::ioctlsocket(_ctx, s, cmd, argp);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c setsockopt
// Wine: dlls/ws2_32/socket.c setsockopt (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn setsockopt(
    _ctx: &mut Context,
    s: u32,
    level: i32,
    optname: i32,
    optval: u32,
    optlen: i32,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::options::setsockopt(_ctx, s, level, optname, optval, optlen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c getsockopt
// Wine: dlls/ws2_32/socket.c getsockopt (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn getsockopt(
    _ctx: &mut Context,
    s: u32,
    level: i32,
    optname: i32,
    optval: u32,
    optlen: u32,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::options::getsockopt(_ctx, s, level, optname, optval, optlen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c getsockname
// Wine: dlls/ws2_32/socket.c getsockname (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn getsockname(_ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::getsockname(_ctx, s, name, namelen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c getpeername
// Wine: dlls/ws2_32/socket.c getpeername (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn getpeername(_ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::getpeername(_ctx, s, name, namelen);
    }
    not_a_socket()
}
// provenance: wine-informed dlls/ws2_32/socket.c shutdown
// Wine: dlls/ws2_32/socket.c shutdown (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn shutdown(_ctx: &mut Context, s: u32, how: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::calls::shutdown(_ctx, s, how);
    }
    not_a_socket()
}
#[win32_derive::dllexport]
pub fn htons(_ctx: &mut Context, hostshort: u32) -> u32 {
    (hostshort as u16).swap_bytes() as u32
}
#[win32_derive::dllexport]
pub fn ntohs(_ctx: &mut Context, netshort: u32) -> u32 {
    (netshort as u16).swap_bytes() as u32
}
/// gethostname: "localhost". Wine names the host's machine; the browser has no name to give
/// (registered as faked). A NULL buffer, or one too short for the name and its terminator, is
/// WSAEFAULT with the buffer untouched.
// provenance: wine-informed dlls/ws2_32/protocol.c gethostname
// Wine: dlls/ws2_32/protocol.c gethostname
#[win32_derive::dllexport]
pub fn gethostname(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::names::gethostname(ctx, name, namelen);
    }
    const HOST: &[u8] = b"localhost\0";
    if name == 0 || namelen < HOST.len() as i32 {
        return fail_with(WSAEFAULT);
    }
    crate::faked::faked!(
        "ws2_32",
        "gethostname: \"localhost\", not the machine's name (Wine names the host)"
    );
    if !crate::guest::write_user(&mut ctx.memory, name, HOST) {
        crate::guest::bad_pointer("gethostname", name);
        return FAIL;
    }
    0
}
/// gethostbyname: NULL, WSANOTINITIALISED (no lookup before WSAStartup).
// provenance: wine-informed dlls/ws2_32/protocol.c gethostbyname
// Wine: dlls/ws2_32/protocol.c gethostbyname (num_startup 0)
#[win32_derive::dllexport]
pub fn gethostbyname(_ctx: &mut Context, name: u32) -> u32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::names::gethostbyname(_ctx, name);
    }
    crate::kernel32::set_last_error(WSANOTINITIALISED);
    0
}
/// What a lookup that isn't done answers: WSANOTINITIALISED before WSAStartup, and on a host
/// network, where WSAStartup succeeded, WSANO_RECOVERY: a failure asking again doesn't mend.
fn no_lookup_error() -> u32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return 11003; // WSANO_RECOVERY
    }
    WSANOTINITIALISED
}
/// getaddrinfo before a successful WSAStartup (always, without a host network): *ppResult NULL, then
/// WSANOTINITIALISED, returned and as the last error, as Microsoft documents it. Wine starts
/// with `*info = NULL` too and fails no-name-no-service with WSAHOST_NOT_FOUND, but resolves
/// names without WSAStartup (refused through faked!). Issue 1104: *ppResult was left unset.
// provenance: wine-informed dlls/ws2_32/protocol.c getaddrinfo
// Wine: dlls/ws2_32/protocol.c getaddrinfo (*info = NULL; SetLastError(ret))
#[win32_derive::dllexport]
pub fn getaddrinfo(
    ctx: &mut Context,
    pNodeName: u32,
    pServiceName: u32,
    pHints: u32,
    ppResult: u32,
) -> i32 {
    if ppResult != 0 && !crate::guest::write_ptr(ctx, ppResult, 0) {
        crate::guest::bad_pointer("getaddrinfo", ppResult);
    }
    // Microsoft first: WSANOTINITIALISED before WSAStartup, whatever the arguments (Windows
    // checks startup first). Wine fails no name and no service with WSAHOST_NOT_FOUND before
    // anything else, and resolves names without WSAStartup.
    if pNodeName == 0 && pServiceName == 0 {
        const WSAHOST_NOT_FOUND: u32 = 11001;
        let error = match no_lookup_error() {
            WSANOTINITIALISED => WSANOTINITIALISED,
            _ => WSAHOST_NOT_FOUND, // started: neither name (Microsoft's EAI_NONAME)
        };
        crate::kernel32::set_last_error(error);
        return error as i32;
    }
    let error = no_lookup_error();
    crate::faked::faked!(
        "ws2_32",
        "getaddrinfo: no name is resolved (WSANOTINITIALISED, or WSANO_RECOVERY on a host network)"
    );
    crate::kernel32::set_last_error(error);
    error as i32
}
/// freeaddrinfo: getaddrinfo never hands out a list here, so there is nothing to free.
// Wine: dlls/ws2_32/protocol.c freeaddrinfo (walks and frees the list; NULL is nothing)
#[win32_derive::dllexport]
pub fn freeaddrinfo(_ctx: &mut Context, pAddrInfo: u32) {
    if pAddrInfo != 0 {
        log::warn!("freeaddrinfo({pAddrInfo:#x}): not a list getaddrinfo made");
    }
}
/// getnameinfo before WSAStartup: WSANOTINITIALISED (Microsoft's documented error), set as the
/// last error too (`no_lookup_error`); no lookup is made (Wine's goes to the host: refused through faked!).
// Wine: dlls/ws2_32/protocol.c getnameinfo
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
    let error = no_lookup_error();
    crate::faked::faked!(
        "ws2_32",
        "getnameinfo: no lookup (WSANOTINITIALISED, or WSANO_RECOVERY on a host network)"
    );
    crate::kernel32::set_last_error(error);
    error as i32
}

// The WSAAsync* calls (wsock32 exports them too). Wine answers each request by posting the
// window a message from its thread pool; with nothing to look up here, the reply is posted at
// once (before the call returns, which Wine's comment on run_query allows: PostMessage never
// runs the window procedure).

/// The next async request handle: Wine's per-process counter from 0xdead, low word, never 0.
// provenance: wine-informed dlls/ws2_32/async.c run_query
// Wine: dlls/ws2_32/async.c run_query
fn next_async_handle() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0xdead);
    loop {
        let h = NEXT.fetch_add(1, Ordering::Relaxed).wrapping_add(1) & 0xffff;
        if h != 0 {
            return h;
        }
    }
}

/// WSAAsyncGetHostByName: a request handle, then the reply (wParam the handle, lParam
/// WSAMAKEASYNCREPLY(0, WSANOTINITIALISED): gethostbyname before WSAStartup); the buffer is
/// untouched. On a host network the reply's error is WSANO_RECOVERY, a failure that asking
/// again doesn't mend (faked).
// provenance: wine-informed dlls/ws2_32/async.c WSAAsyncGetHostByName async_gethostbyname copy_he
// Wine: dlls/ws2_32/async.c WSAAsyncGetHostByName
#[win32_derive::dllexport]
pub fn WSAAsyncGetHostByName(
    ctx: &mut Context,
    hWnd: u32,
    wMsg: u32,
    name: u32,
    buf: u32,
    buflen: i32,
) -> u32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        const WSANO_RECOVERY: u32 = 11003;
        crate::faked::faked!(
            "ws2_32",
            "WSAAsyncGetHostByName on a host network: the reply is WSANO_RECOVERY"
        );
        return post_async_reply(hWnd, wMsg, WSANO_RECOVERY << 16);
    }
    post_async_reply(hWnd, wMsg, WSANOTINITIALISED << 16) // MAKELPARAM(0, error)
}

/// Starts an async request: the handle, with the reply (wParam the handle, `lParam`) posted
/// to `hWnd` at once. wsock32's null network answers through it too.
pub(crate) fn post_async_reply(hWnd: u32, wMsg: u32, lParam: u32) -> u32 {
    let h = next_async_handle();
    crate::user32::post_message(crate::HANDLE::from_raw(hWnd), wMsg, h, lParam);
    h
}

/// WSACancelAsyncRequest: 0, as Wine's (a FIXME stub there too: it cancels nothing). Here
/// every reply has been posted already, so there is nothing to cancel.
// provenance: wine-informed dlls/ws2_32/async.c WSACancelAsyncRequest
// Wine: dlls/ws2_32/async.c WSACancelAsyncRequest
#[win32_derive::dllexport]
pub fn WSACancelAsyncRequest(_ctx: &mut Context, hAsyncTaskHandle: u32) -> i32 {
    0
}

/// WSAAsyncSelect: the socket isn't one, WSAENOTSOCK. A host socket: WSAEOPNOTSUPP (faked).
// provenance: wine-informed dlls/ws2_32/socket.c WSAAsyncSelect
// Wine: dlls/ws2_32/socket.c WSAAsyncSelect
#[win32_derive::dllexport]
pub fn WSAAsyncSelect(_ctx: &mut Context, s: u32, hWnd: u32, wMsg: u32, lEvent: i32) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        if net::sock::get(s).is_none() {
            return FAIL;
        }
        crate::faked::faked!("ws2_32", "WSAAsyncSelect on a host socket: WSAEOPNOTSUPP");
        return fail_with(net::errors::WSAEOPNOTSUPP);
    }
    not_a_socket()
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

/// connect (ordinal 4).
// provenance: wine-informed dlls/ws2_32/socket.c connect
// Wine: dlls/ws2_32/ws2_32.spec (ordinal 4 is connect)
#[win32_derive::dllexport]
pub fn ordinal4(ctx: &mut Context, s: u32, name: u32, namelen: i32) -> i32 {
    connect(ctx, s, name, namelen)
}

// Hitman: Blood Money's imports (its online features; WSAStartup failing keeps them off).
/// WSASocketA: as WSASocketW (Wine converts the protocol info and calls it).
// provenance: wine-informed dlls/ws2_32/socket.c WSASocketA
// Wine: dlls/ws2_32/socket.c WSASocketA
#[win32_derive::dllexport]
pub fn WSASocketA(
    ctx: &mut Context,
    af: i32,
    ty: i32,
    protocol: i32,
    lpProtocolInfo: u32,
    g: u32,
    dwFlags: u32,
) -> i32 {
    WSASocketW(ctx, af, ty, protocol, lpProtocolInfo, g, dwFlags)
}

/// WSASocketW: WSAStartup never succeeded, so INVALID_SOCKET with WSANOTINITIALISED, before
/// any argument is looked at (as socket).
// provenance: wine-informed dlls/ws2_32/socket.c WSASocketW
// Wine: dlls/ws2_32/socket.c WSASocketW (num_startup 0: WSANOTINITIALISED, -1)
#[win32_derive::dllexport]
pub fn WSASocketW(
    _ctx: &mut Context,
    af: i32,
    ty: i32,
    protocol: i32,
    lpProtocolInfo: u32,
    g: u32,
    dwFlags: u32,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        const WSA_FLAG_NO_HANDLE_INHERIT: u32 = 0x80;
        let inherit = dwFlags & WSA_FLAG_NO_HANDLE_INHERIT == 0;
        if lpProtocolInfo != 0 {
            return net::wsa::socket_from_info(_ctx, af, ty, protocol, lpProtocolInfo, inherit)
                as i32;
        }
        return net::sock::create(af, ty, protocol, inherit) as i32;
    }
    fail_with(WSANOTINITIALISED)
}

/// WSASend: before startup no socket exists, so SOCKET_ERROR with WSAENOTSOCK (checked first,
/// before the NULL byte count's WSAEFAULT); nothing is written. On the null network: null_net::send.
// provenance: wine-informed dlls/ws2_32/socket.c WSASend
// Wine: dlls/ws2_32/socket.c WSASend -> WS2_sendto (is_valid_socket fails: WSAENOTSOCK)
#[win32_derive::dllexport]
pub fn WSASend(
    _ctx: &mut Context,
    s: u32,
    lpBuffers: u32,
    dwBufferCount: u32,
    lpNumberOfBytesSent: u32,
    dwFlags: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        if lpOverlapped != 0 || lpCompletionRoutine != 0 {
            crate::faked::faked!(
                "ws2_32",
                "WSASend with an OVERLAPPED or a completion routine: WSAEOPNOTSUPP (overlapped \
                 I/O isn't done yet)"
            );
            return fail_with(net::errors::WSAEOPNOTSUPP);
        }
        return net::wsa::send(
            _ctx,
            s,
            lpBuffers,
            dwBufferCount,
            lpNumberOfBytesSent,
            dwFlags,
            None,
        );
    }
    if crate::wsock32::null() {
        return null_net::send(
            _ctx,
            s,
            lpBuffers,
            dwBufferCount,
            lpNumberOfBytesSent,
            lpOverlapped,
            lpCompletionRoutine,
        );
    }
    not_a_socket()
}

/// WSARecv: no buffers is WSAEINVAL, checked before the socket; before startup the socket isn't
/// one: SOCKET_ERROR with WSAENOTSOCK, nothing written. On the null network: null_net::recv.
// provenance: wine-informed dlls/ws2_32/socket.c WSARecv
// Wine: dlls/ws2_32/socket.c WSARecv (dwBufferCount 0: WSAEINVAL) -> WS2_recv_base (the
// device call on a handle that isn't a socket: STATUS_INVALID_HANDLE, mapped to WSAENOTSOCK)
#[win32_derive::dllexport]
pub fn WSARecv(
    _ctx: &mut Context,
    s: u32,
    lpBuffers: u32,
    dwBufferCount: u32,
    lpNumberOfBytesRecvd: u32,
    lpFlags: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> i32 {
    if dwBufferCount == 0 {
        return fail_with(WSAEINVAL);
    }
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        if lpOverlapped != 0 || lpCompletionRoutine != 0 {
            crate::faked::faked!(
                "ws2_32",
                "WSARecv with an OVERLAPPED or a completion routine: WSAEOPNOTSUPP (overlapped \
                 I/O isn't done yet)"
            );
            return fail_with(net::errors::WSAEOPNOTSUPP);
        }
        return net::wsa::recv(
            _ctx,
            s,
            lpBuffers,
            dwBufferCount,
            lpNumberOfBytesRecvd,
            lpFlags,
            None,
        );
    }
    if crate::wsock32::null() {
        return null_net::recv(_ctx, s, dwBufferCount, lpOverlapped, lpCompletionRoutine);
    }
    not_a_socket()
}
/// WSACreateEvent: a manual-reset event, not signalled (kernel32's), as Wine's.
// provenance: wine-informed dlls/ws2_32/socket.c WSACreateEvent
// Wine: dlls/ws2_32/socket.c WSACreateEvent (CreateEventW(NULL, TRUE, FALSE, NULL))
#[win32_derive::dllexport]
pub fn WSACreateEvent(ctx: &mut Context) -> u32 {
    crate::kernel32::CreateEventW(ctx, crate::Ptr::new(0), true, false, crate::Ptr::new(0)).to_raw()
}
// provenance: wine-informed dlls/ws2_32/socket.c WSACloseEvent
// Wine: dlls/ws2_32/socket.c WSACloseEvent (CloseHandle)
#[win32_derive::dllexport]
pub fn WSACloseEvent(ctx: &mut Context, hEvent: u32) -> bool {
    crate::kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(hEvent))
}
// provenance: wine-informed dlls/ws2_32/socket.c WSAResetEvent
// Wine: dlls/ws2_32/socket.c WSAResetEvent (ResetEvent)
#[win32_derive::dllexport]
pub fn WSAResetEvent(ctx: &mut Context, hEvent: u32) -> bool {
    crate::kernel32::ResetEvent(ctx, crate::HANDLE::from_raw(hEvent))
}
/// WSAWaitForMultipleEvents: kernel32's wait on the events (WSA_WAIT_TIMEOUT is WAIT_TIMEOUT),
/// honouring the timeout; it returned WSA_WAIT_TIMEOUT at once, so wait loops spun.
// provenance: wine-informed dlls/ws2_32/socket.c WSAWaitForMultipleEvents
// Wine: dlls/ws2_32/socket.c WSAWaitForMultipleEvents (WaitForMultipleObjectsEx)
#[win32_derive::dllexport]
pub fn WSAWaitForMultipleEvents(
    ctx: &mut Context,
    cEvents: u32,
    lphEvents: u32,
    fWaitAll: bool,
    dwTimeout: u32,
    fAlertable: bool,
) -> u32 {
    // No events (an infinite wait never returned) or more than a wait takes (they were cut to
    // 64): WSA_WAIT_FAILED, WSA_INVALID_PARAMETER, as Wine's WaitForMultipleObjectsEx answers
    // (our kernel32 doesn't check the count yet: deusex-web issue 1234).
    if cEvents == 0 || cEvents > WSA_MAXIMUM_WAIT_EVENTS {
        crate::kernel32::set_last_error(WSA_INVALID_PARAMETER);
        return WSA_WAIT_FAILED;
    }
    crate::kernel32::WaitForMultipleObjectsEx(
        ctx,
        cEvents,
        crate::Ptr::new(lphEvents),
        fWaitAll,
        dwTimeout,
        fAlertable,
    )
}
/// WSAGetOverlappedResult: before startup no socket exists, so no overlapped operation was ever
/// started on one: FALSE, WSAENOTSOCK. On the null network: the OVERLAPPED's status
/// (null_net::overlapped_result).
// Wine: dlls/ws2_32/socket.c WSAGetOverlappedResult
#[win32_derive::dllexport]
pub fn WSAGetOverlappedResult(
    _ctx: &mut Context,
    s: u32,
    lpOverlapped: u32,
    lpcbTransfer: u32,
    fWait: bool,
    lpdwFlags: u32,
) -> bool {
    // Wine: no OVERLAPPED is WSA_INVALID_PARAMETER before anything else.
    if lpOverlapped == 0 {
        crate::kernel32::set_last_error(WSA_INVALID_PARAMETER);
        return false;
    }
    if crate::wsock32::null() {
        return null_net::overlapped_result(_ctx, s, lpOverlapped, lpcbTransfer, fWait, lpdwFlags);
    }
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        if net::sock::get(s).is_some() {
            crate::faked::faked!(
                "ws2_32",
                "WSAGetOverlappedResult on a host socket: WSAEOPNOTSUPP (overlapped I/O isn't \
                 done yet)"
            );
            fail_with(net::errors::WSAEOPNOTSUPP);
        }
        return false;
    }
    not_a_socket();
    false
}
/// WSARecvFrom: before startup no socket exists, so `s` isn't one: SOCKET_ERROR, WSAENOTSOCK (Wine's answer for
/// a handle that isn't a socket; recorded for the other socket calls in ws2_32_nostartup, which
/// all answer so). Microsoft documents WSANOTINITIALISED before a successful WSAStartup; this
/// keeps the file's socket calls on one model (Wine's, from the probe) rather than mixing two,
/// and the move of all of them to Microsoft's is deusex-web issue 1235. On the null network:
/// null_net::recv.
// provenance: wine-informed dlls/ws2_32/socket.c WSARecvFrom
// Wine: dlls/ws2_32/socket.c WSARecvFrom (WSAENOTSOCK for a non-socket handle)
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
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        if lpOverlapped != 0 || lpCompletionRoutine != 0 {
            crate::faked::faked!(
                "ws2_32",
                "WSARecvFrom with an OVERLAPPED or a completion routine: WSAEOPNOTSUPP (overlapped \
                 I/O isn't done yet)"
            );
            return fail_with(net::errors::WSAEOPNOTSUPP);
        }
        if dwBufferCount == 0 {
            return fail_with(WSAEINVAL);
        }
        let from = (lpFrom != 0).then_some((lpFrom, lpFromlen));
        return net::wsa::recv(
            _ctx,
            s,
            lpBuffers,
            dwBufferCount,
            lpNumberOfBytesRecvd,
            lpFlags,
            from,
        );
    }
    if crate::wsock32::null() {
        if dwBufferCount == 0 {
            return fail_with(WSAEINVAL);
        }
        return null_net::recv(_ctx, s, dwBufferCount, lpOverlapped, lpCompletionRoutine);
    }
    not_a_socket()
}
/// WSASendTo: before startup no socket exists, so `s` isn't one: SOCKET_ERROR, WSAENOTSOCK (Wine's answer for
/// a handle that isn't a socket; recorded for the other socket calls in ws2_32_nostartup). On the
/// null network: null_net::send.
// provenance: wine-informed dlls/ws2_32/socket.c WSASendTo
// Wine: dlls/ws2_32/socket.c WSASendTo (WSAENOTSOCK for a non-socket handle)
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
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        if lpOverlapped != 0 || lpCompletionRoutine != 0 {
            crate::faked::faked!(
                "ws2_32",
                "WSASendTo with an OVERLAPPED or a completion routine: WSAEOPNOTSUPP (overlapped \
                 I/O isn't done yet)"
            );
            return fail_with(net::errors::WSAEOPNOTSUPP);
        }
        let to = (lpTo != 0).then_some((lpTo, iTolen as u32));
        return net::wsa::send(
            _ctx,
            s,
            lpBuffers,
            dwBufferCount,
            lpNumberOfBytesSent,
            dwFlags,
            to,
        );
    }
    if crate::wsock32::null() {
        return null_net::send(
            _ctx,
            s,
            lpBuffers,
            dwBufferCount,
            lpNumberOfBytesSent,
            lpOverlapped,
            lpCompletionRoutine,
        );
    }
    not_a_socket()
}

/// WSAAccept: accept, asking the program's condition function about the connection first.
// Wine: dlls/ws2_32/socket.c WSAAccept
#[win32_derive::dllexport]
pub fn WSAAccept(
    ctx: &mut Context,
    s: u32,
    addr: u32,
    addrlen: u32,
    lpfnCondition: u32,
    dwCallbackData: Uptr,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() && lpfnCondition != 0 {
        return net::wsa::accept(ctx, s, addr, addrlen, lpfnCondition, dwCallbackData.0) as i32;
    }
    accept(ctx, s, addr, addrlen)
}

/// WSAConnect: connect. TCP carries no data with a connect, so the caller's and callee's
/// buffers and the quality of service are not used (sock_tcp: it succeeds with them).
#[win32_derive::dllexport]
pub fn WSAConnect(
    ctx: &mut Context,
    s: u32,
    name: u32,
    namelen: i32,
    lpCallerData: u32,
    lpCalleeData: u32,
    lpSQOS: u32,
    lpGQOS: u32,
) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() && (lpCallerData != 0 || lpCalleeData != 0 || lpSQOS | lpGQOS != 0) {
        crate::faked::faked!(
            "ws2_32",
            "WSAConnect's connect data and quality of service: ignored"
        );
    }
    connect(ctx, s, name, namelen)
}

fn duplicate(ctx: &mut Context, s: u32, process: u32, info: u32, wide: bool) -> i32 {
    #[cfg(all(unix, not(target_family = "wasm")))]
    if net::sock::on() {
        return net::wsa::duplicate(ctx, s, process, info, wide);
    }
    not_a_socket()
}

/// WSADuplicateSocketA: what WSASocket needs to share socket `s` (within this process).
// Wine: dlls/ws2_32/socket.c WSADuplicateSocketA
#[win32_derive::dllexport]
pub fn WSADuplicateSocketA(
    ctx: &mut Context,
    s: u32,
    dwProcessId: u32,
    lpProtocolInfo: u32,
) -> i32 {
    duplicate(ctx, s, dwProcessId, lpProtocolInfo, false)
}

/// WSADuplicateSocketW: WSADuplicateSocketA with a WSAPROTOCOL_INFOW.
// Wine: dlls/ws2_32/socket.c WSADuplicateSocketW
#[win32_derive::dllexport]
pub fn WSADuplicateSocketW(
    ctx: &mut Context,
    s: u32,
    dwProcessId: u32,
    lpProtocolInfo: u32,
) -> i32 {
    duplicate(ctx, s, dwProcessId, lpProtocolInfo, true)
}

/// inet_addr: an IPv4 address in dotted form ("a.b.c.d", or "a.b.c" with c a 16-bit part,
/// "a.b" with b 24 bits, "a" 32 bits; each part decimal, octal with a leading 0, or hex with
/// 0x) in network byte order. The text ends at its terminator or at whitespace, which may be
/// followed by anything; anything else, a part out of range or more than four parts is
/// INADDR_NONE. A lone " " is 0. NULL is INADDR_NONE with WSAEFAULT; otherwise the last error
/// is left alone.
// provenance: wine-informed dlls/ws2_32/protocol.c inet_addr
// Wine: dlls/ws2_32/protocol.c inet_addr
#[win32_derive::dllexport]
pub fn inet_addr(ctx: &mut Context, cp: u32) -> u32 {
    if cp == 0 {
        crate::kernel32::set_last_error(WSAEFAULT);
        return INADDR_NONE;
    }
    let s = ctx.memory.read_str(cp);
    parse_ipv4(s.as_bytes()).unwrap_or(INADDR_NONE)
}

/// One number of an address (strtoul's base 0 without its sign or leading whitespace, which
/// inet_addr refuses): its value (saturated at u32::MAX, as strtoul's ULONG_MAX) and the bytes
/// after it; None when no digit starts it.
fn address_part(s: &[u8]) -> Option<(u32, &[u8])> {
    if !s.first()?.is_ascii_digit() {
        return None;
    }
    let (radix, digits) = match s {
        [b'0', b'x' | b'X', rest @ ..] if rest.first().is_some_and(u8::is_ascii_hexdigit) => {
            (16, rest)
        }
        [b'0', ..] => (8, s),
        _ => (10, s),
    };
    let n = digits
        .iter()
        .take_while(|c| (**c as char).is_digit(radix))
        .count();
    let (number, rest) = digits.split_at_checked(n)?;
    let v = number.iter().fold(0u32, |v, &c| {
        let d = (c as char).to_digit(radix).unwrap_or(0);
        v.checked_mul(radix)
            .and_then(|v| v.checked_add(d))
            .unwrap_or(u32::MAX)
    });
    Some((v, rest))
}

fn parse_ipv4(mut s: &[u8]) -> Option<u32> {
    if s == b" " {
        return Some(0);
    }
    let mut parts: Vec<u32> = Vec::with_capacity(4);
    loop {
        let (v, rest) = address_part(s)?;
        parts.push(v);
        match rest.split_first() {
            None => break,
            Some((c, _)) if matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') => break,
            Some((b'.', after)) if parts.len() < 4 => s = after,
            Some(_) => return None,
        }
    }
    // The last part fills the bytes the missing parts leave: "a" 32 bits, "a.b" 24, "a.b.c"
    // 16, "a.b.c.d" 8; the parts before it are a byte each.
    let (&last, head) = parts.split_last()?;
    let limit = u32::MAX
        .checked_shr(8u32.saturating_mul(head.len() as u32))
        .unwrap_or(0);
    if last > limit || head.iter().any(|&p| p > 0xff) {
        return None;
    }
    let tail = last.to_be_bytes();
    let bytes: Vec<u8> = head
        .iter()
        .map(|&p| p as u8)
        .chain(tail.iter().copied().skip(head.len()))
        .collect();
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

#[win32_derive::dllexport]
pub fn ntohl(_ctx: &mut Context, netlong: u32) -> u32 {
    netlong.swap_bytes()
}
/// htonl: the long in network (big-endian) order.
// provenance: wine-informed dlls/ws2_32/protocol.c htonl
// Wine: dlls/ws2_32/protocol.c htonl
#[win32_derive::dllexport]
pub fn htonl(_ctx: &mut Context, hostlong: u32) -> u32 {
    hostlong.swap_bytes()
}
/// inet_ntoa: the dotted address in one buffer per thread on Windows; one shared buffer here.
// provenance: wine-informed dlls/ws2_32/protocol.c inet_ntoa
#[win32_derive::dllexport]
pub fn inet_ntoa(ctx: &mut Context, addr: u32) -> u32 {
    static BUF: AtomicU32 = AtomicU32::new(0);
    let mut buf = BUF.load(Ordering::Relaxed);
    if buf == 0 {
        buf = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, 16);
        BUF.store(buf, Ordering::Relaxed);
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

// Multiplayer-only entry points of id Tech 4 (Prey), by ordinal.

// provenance: wine-informed dlls/ws2_32/socket.c accept
// Wine: dlls/ws2_32/socket.c accept (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
/// accept (ordinal 1).
#[win32_derive::dllexport]
pub fn ordinal1(ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> i32 {
    accept(ctx, s, addr, addrlen)
}

// provenance: wine-informed dlls/ws2_32/socket.c listen
// Wine: dlls/ws2_32/socket.c listen (a socket that isn't one: WSAENOTSOCK, as recorded in tools/wineprobe/ws2_32_nostartup.wine.txt)
/// listen (ordinal 13).
#[win32_derive::dllexport]
pub fn ordinal13(ctx: &mut Context, s: u32, backlog: i32) -> i32 {
    listen(ctx, s, backlog)
}

/// ntohs (ordinal 15).
#[win32_derive::dllexport]
pub fn ordinal15(_ctx: &mut Context, netshort: u32) -> u32 {
    (netshort as u16).swap_bytes() as u32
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

// provenance: wine-informed dlls/ws2_32/socket.c __WSAFDIsSet
// Wine: dlls/ws2_32/socket.c __WSAFDIsSet
/// __WSAFDIsSet (ordinal 151).
#[win32_derive::dllexport]
pub fn ordinal151(ctx: &mut Context, s: Uptr, set: u32) -> i32 {
    __WSAFDIsSet(ctx, s, set)
}

// (Which network a launched program gets.)
pub(crate) mod choice;
// gethostbyaddr, getservbyname, getservbyport: ws2_32/resolve.rs.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) mod net;
mod resolve;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_close;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_errors;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_mode;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_names;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_replay;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_replay_life;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_replay_opt;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_replay_select;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_replay_tcp;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_replay_udp;
#[cfg(test)]
mod tests_net_review;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_udp;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_urgent;
#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests_net_util;

/// Thread `tid` has ended: whatever it was blocked in here is over.
pub(crate) fn thread_ended(tid: u32) {
    #[cfg(all(unix, not(target_family = "wasm")))]
    {
        net::wait::thread_ended(tid);
        net::names::thread_ended(tid);
    }
    #[cfg(not(all(unix, not(target_family = "wasm"))))]
    let _ = tid;
}

// The null network's sockets, for wsock32's calls and ws2_32's WSAIoctl, WSASend, WSARecv,
// WSASendTo, WSARecvFrom and WSAGetOverlappedResult.
pub(crate) mod null_net;
pub use resolve::*;

#[cfg(test)]
#[path = "ws2_32_retro_tests.rs"]
mod retro_tests;

#[cfg(test)]
#[path = "ws2_32_tests.rs"]
mod wine_tests;

#[cfg(test)]
#[path = "ws2_32_wsa_tests.rs"]
mod wsa_tests;

#[cfg(test)]
mod edge_tests {
    // provenance: wine-data dlls/ws2_32/tests (test_gethostname)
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
