//! The null network's sockets (wsock32.rs: running between wsock32's WSAStartup and the last
//! WSACleanup, or always under THESEUS_NET=null). Both DLLs' calls on sockets answer here: Crysis's
//! CryNetwork makes its sockets with wsock32 and passes them to ws2_32's WSAIoctl, WSASend,
//! WSARecv, WSASendTo and WSARecvFrom (issue 2116).
//!
//! It behaves as a quiet real network that nobody else is on: sends go nowhere and report every
//! byte sent; nothing ever arrives, so a receive on a non-blocking socket is WSAEWOULDBLOCK, an
//! overlapped one stays pending until the socket closes (then STATUS_CANCELLED), and a blocking
//! one waits for its SO_RCVTIMEO or the close. Stream connects are refused (no listener answers),
//! so no stream socket is ever connected: its receives, sends and shutdown are WSAENOTCONN, and
//! accept on a listening one waits for nothing. select waits out its timeout. Each socket is tracked (Wine's socket_list), so a closed or
//! unknown socket is WSAENOTSOCK.

use super::fail_with;
use crate::HANDLE;
use runtime::Context;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

const WSA_OPERATION_ABORTED: u32 = 995;
const WSA_IO_INCOMPLETE: u32 = 996;
/// WSA_IO_PENDING (ERROR_IO_PENDING): an overlapped operation started and has not completed.
const WSA_IO_PENDING: u32 = 997;
const WSAEFAULT: u32 = 10014;
const WSAEINVAL: u32 = 10022;
const WSAEWOULDBLOCK: u32 = 10035;
const WSAENOTSOCK: u32 = 10038;
const WSAENOPROTOOPT: u32 = 10042;
const WSAEOPNOTSUPP: u32 = 10045;
const WSAENOTCONN: u32 = 10057;
const WSAETIMEDOUT: u32 = 10060;
const WSAECONNREFUSED: u32 = 10061;
const STATUS_PENDING: u32 = 0x103;
const STATUS_CANCELLED: u32 = 0xc000_0120;
const INFINITE: u32 = 0xffff_ffff;

const FIONBIO: u32 = 0x8004_667e;
const FIONREAD: u32 = 0x4004_667f;
const SIO_UDP_CONNRESET: u32 = 0x9800_000c;
const SIO_GET_EXTENSION_FUNCTION_POINTER: u32 = 0xc800_0006;
const SIO_GET_INTERFACE_LIST: u32 = 0x4004_747f;
const SIO_ADDRESS_LIST_QUERY: u32 = 0x4800_0016;
/// WSAID_ACCEPTEX and WSAID_GETACCEPTEXSOCKADDRS (mswsock.h), as GUID bytes.
/// {b5367df1-cbac-11cf-95ca-00805f48a192}
const WSAID_ACCEPTEX: [u8; 16] = [
    0xf1, 0x7d, 0x36, 0xb5, 0xac, 0xcb, 0xcf, 0x11, 0x95, 0xca, 0x00, 0x80, 0x5f, 0x48, 0xa1, 0x92,
];
/// {b5367df2-cbac-11cf-95ca-00805f48a192}
const WSAID_GETACCEPTEXSOCKADDRS: [u8; 16] = [
    0xf2, 0x7d, 0x36, 0xb5, 0xac, 0xcb, 0xcf, 0x11, 0x95, 0xca, 0x00, 0x80, 0x5f, 0x48, 0xa1, 0x92,
];

/// The socket options the null network answers (winsock.h, ws2def.h).
const SOL_SOCKET: u32 = 0xffff;
const SO_REUSEADDR: u32 = 0x4;
const SO_KEEPALIVE: u32 = 0x8;
const SO_BROADCAST: u32 = 0x20;
const SO_LINGER: u32 = 0x80;
const SO_SNDBUF: u32 = 0x1001;
const SO_RCVBUF: u32 = 0x1002;
const SO_RCVTIMEO: u32 = 0x1006;
const SO_ERROR: u32 = 0x1007;
const SO_TYPE: u32 = 0x1008;
const SO_MAX_MSG_SIZE: u32 = 0x2003;
const IPPROTO_TCP: u32 = 6;
const TCP_NODELAY: u32 = 1;
/// SO_RCVBUF and SO_SNDBUF before a setsockopt: Windows XP's 8192-byte socket buffers (Wine
/// reports the host socket's).
const DEFAULT_SOCKBUF: u32 = 8192;
/// SO_MAX_MSG_SIZE. Wine: dlls/ws2_32/socket.c getsockopt (a global 65507)
const MAX_MSG_SIZE: u32 = 65507;

/// The options setsockopt stores and getsockopt reads back.
#[derive(Clone, Copy)]
struct Opts {
    /// SO_RCVTIMEO in milliseconds (0: none).
    rcvtimeo: u32,
    rcvbuf: u32,
    sndbuf: u32,
    broadcast: bool,
    reuseaddr: bool,
    keepalive: bool,
    nodelay: bool,
    /// LINGER {l_onoff, l_linger}, two u_shorts.
    linger: [u8; 4],
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            rcvtimeo: 0,
            rcvbuf: DEFAULT_SOCKBUF,
            sndbuf: DEFAULT_SOCKBUF,
            broadcast: false,
            reuseaddr: false,
            keepalive: false,
            nodelay: false,
            linger: [0; 4],
        }
    }
}

/// An overlapped receive waiting for data that never comes.
struct Pending {
    overlapped: u32,
    routine: u32,
    thread_id: u32,
}

#[derive(Default)]
struct Sock {
    stream: bool,
    nonblocking: bool,
    /// The sockaddr_in it is bound to (the port filled in for port 0).
    bound: Option<[u8; 16]>,
    /// listen succeeded (accept waits instead of WSAEINVAL).
    listening: bool,
    /// A datagram socket's connected peer (getpeername).
    peer: Option<[u8; 16]>,
    /// SO_ERROR: WSAECONNREFUSED after a non-blocking connect.
    error: u32,
    opts: Opts,
    /// A manual-reset event set when the socket closes (0 until a blocking wait needs one).
    closed: u32,
    recvs: Vec<Pending>,
}

static SOCKETS: Mutex<BTreeMap<u32, Sock>> = Mutex::new(BTreeMap::new());
static NEXT_SOCKET: AtomicU32 = AtomicU32::new(0x100);
/// The next port bind gives for port 0 (the dynamic range, host order).
static NEXT_PORT: AtomicU32 = AtomicU32::new(49152);

fn table() -> MutexGuard<'static, BTreeMap<u32, Sock>> {
    SOCKETS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `f` on socket `s`; None (and WSAENOTSOCK set) when it isn't one.
fn with<R>(s: u32, f: impl FnOnce(&mut Sock) -> R) -> Option<R> {
    let r = table().get_mut(&s).map(f);
    if r.is_none() {
        crate::kernel32::set_last_error(WSAENOTSOCK);
    }
    r
}

fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let bytes = crate::guest::user_bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn write_u32(ctx: &mut Context, addr: u32, v: u32) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &v.to_le_bytes())
}

/// The bytes of a ULONG_PTR in an OVERLAPPED: Internal is at 0, InternalHigh at one of these,
/// Offset at two and hEvent 8 past Offset (32 bytes in a 64-bit program, 20 in a 32-bit one).
fn ov_ptr(ctx: &Context) -> u32 {
    crate::guest::ptr_size(ctx)
}

/// An OVERLAPPED's Internal = `status` and InternalHigh = `bytes`, both whole; false when they
/// can't be written.
pub(crate) fn write_iosb(ctx: &mut Context, overlapped: u32, status: u32, bytes: u32) -> bool {
    let iosb = if ctx.cpu.long_mode() {
        [
            u64::from(status).to_le_bytes(),
            u64::from(bytes).to_le_bytes(),
        ]
        .concat()
    } else {
        [status.to_le_bytes(), bytes.to_le_bytes()].concat()
    };
    crate::guest::write_user(&mut ctx.memory, overlapped, &iosb)
}

/// hEvent of the OVERLAPPED at `overlapped`; None when it can't be read.
fn ov_event(ctx: &Context, overlapped: u32) -> Option<u32> {
    let at = overlapped.checked_add(ov_ptr(ctx).wrapping_mul(2).wrapping_add(8))?;
    read_u32(ctx, at)
}

/// socket: a new socket of `type_` (SOCK_STREAM 1: connects are refused).
// provenance: wine-informed dlls/ws2_32/socket.c WSASocketW
// Wine: dlls/ws2_32/socket.c WSASocketW (socket_list_add)
pub(crate) fn open(type_: i32) -> u32 {
    let s = NEXT_SOCKET.fetch_add(4, Ordering::Relaxed);
    table().insert(
        s,
        Sock {
            stream: type_ == 1,
            ..Sock::default()
        },
    );
    s
}

/// Completes an overlapped operation: OVERLAPPED.Internal/InternalHigh, then the completion
/// routine queued to the thread that started it, or, without one, hEvent set.
// provenance: wine-informed dlls/ws2_32/socket.c WS2_recv_base
// Wine: dlls/ws2_32/socket.c WS2_recv_base, WS2_sendto (with a completion routine the event is
// NULL and socket_apc calls it with (NtStatusToWSAError(status), Information, overlapped, 0))
fn complete(ctx: &mut Context, p: &Pending, status: u32, bytes: u32, error: u32) {
    if !write_iosb(ctx, p.overlapped, status, bytes) {
        crate::guest::bad_pointer("ws2_32 overlapped completion", p.overlapped);
        return;
    }
    if p.routine != 0 {
        crate::kernel32::queue(
            p.thread_id,
            p.routine,
            vec![
                u64::from(error),
                u64::from(bytes),
                u64::from(p.overlapped),
                0,
            ],
        );
    } else if let Some(event) = ov_event(ctx, p.overlapped)
        && event != 0
    {
        crate::kernel32::signal_event(HANDLE::from_raw(event));
    }
}

/// closesocket: false (WSAENOTSOCK) for no socket. Its pending receives complete with
/// STATUS_CANCELLED (WSA_OPERATION_ABORTED), and a thread blocked on it wakes.
// provenance: wine-informed dlls/ws2_32/socket.c closesocket
// Wine: dlls/ws2_32/socket.c closesocket (socket_list_remove, CloseHandle), server/fd.c
// (outstanding asyncs terminate with STATUS_CANCELLED), dlls/ws2_32/socket.c status table
// (STATUS_CANCELLED: ERROR_OPERATION_ABORTED)
pub(crate) fn close(ctx: &mut Context, s: u32) -> bool {
    let Some(sock) = table().remove(&s) else {
        crate::kernel32::set_last_error(WSAENOTSOCK);
        return false;
    };
    for p in &sock.recvs {
        complete(ctx, p, STATUS_CANCELLED, 0, WSA_OPERATION_ABORTED);
    }
    if sock.closed != 0 {
        // Waiters hold the event for their wait (kernel32 wait_handles grabs it).
        crate::kernel32::signal_event(HANDLE::from_raw(sock.closed));
        crate::kernel32::CloseHandle(ctx, HANDLE::from_raw(sock.closed));
    }
    true
}

/// The last WSACleanup: every socket closes, as in Wine.
// Wine: dlls/ws2_32/socket.c WSACleanup (!--num_startup: CloseHandle of each socket)
pub(crate) fn close_all(ctx: &mut Context) {
    let all: Vec<u32> = table().keys().copied().collect();
    for s in all {
        close(ctx, s);
    }
}

/// The event set when `s` closes (made on first use); None if `s` is not a socket.
fn closed_event(ctx: &mut Context, s: u32) -> Option<u32> {
    if let Some(e) = table().get(&s).map(|k| k.closed)
        && e != 0
    {
        return Some(e);
    }
    let e = crate::kernel32::CreateEventW(ctx, crate::Ptr::new(0), true, false, crate::Ptr::new(0))
        .to_raw();
    let mut t = table();
    match t.get_mut(&s) {
        Some(k) if k.closed == 0 => {
            k.closed = e;
            Some(e)
        }
        other => {
            let kept = other.map(|k| k.closed);
            drop(t);
            crate::kernel32::CloseHandle(ctx, HANDLE::from_raw(e));
            kept
        }
    }
}

/// Waits up to `ms` (INFINITE: no limit) for `s` to close, through the scheduler (the turn is
/// handed over); true if it closed.
fn wait_closed(ctx: &mut Context, s: u32, ms: u32) -> bool {
    let Some(e) = closed_event(ctx, s) else {
        return true;
    };
    crate::kernel32::wait_handles(ctx, &[HANDLE::from_raw(e)], false, ms)
        != crate::kernel32::WAIT_TIMEOUT
}

/// A receive with no OVERLAPPED (recv, recvfrom, WSARecv): nothing arrives. A stream socket is
/// never connected: WSAENOTCONN. Non-blocking: WSAEWOULDBLOCK. Blocking: it waits for SO_RCVTIMEO
/// (WSAETIMEDOUT) or for the socket to close (WSA_OPERATION_ABORTED, as the cancelled receive).
// provenance: wine-informed dlls/ws2_32/socket.c WS2_recv_base
// Wine: dlls/ws2_32/socket.c WS2_recv_base (no OVERLAPPED: waits on the sync event);
// dlls/ntdll/unix/socket.c sock_errno_to_status (the host recvmsg's ENOTCONN:
// STATUS_INVALID_CONNECTION), dlls/ws2_32/socket.c status table (WSAENOTCONN);
// dlls/ws2_32/tests/sock.c 13639-13645 (recv/send after a failed connect: WSAENOTCONN);
// dlls/ws2_32/tests/sock.c test_timeout (SO_RCVTIMEO 100: recv and WSARecv WSAETIMEDOUT)
pub(crate) fn recv_now(ctx: &mut Context, s: u32) -> i32 {
    let Some((stream, nonblocking, timeout)) =
        with(s, |k| (k.stream, k.nonblocking, k.opts.rcvtimeo))
    else {
        return -1;
    };
    if stream {
        return fail_with(WSAENOTCONN);
    }
    crate::faked::faked!(
        "ws2_32",
        "recv on the null network: nothing ever arrives (Wine receives from the host's network)"
    );
    if nonblocking {
        return fail_with(WSAEWOULDBLOCK);
    }
    let ms = if timeout == 0 { INFINITE } else { timeout };
    if wait_closed(ctx, s, ms) {
        fail_with(WSA_OPERATION_ABORTED)
    } else {
        fail_with(WSAETIMEDOUT)
    }
}

/// WSARecv and WSARecvFrom: with an OVERLAPPED the receive is pending (Internal STATUS_PENDING,
/// InternalHigh 0, hEvent reset unless a completion routine is given) until the socket closes;
/// on a stream socket (never connected) it is WSAENOTCONN at once.
// provenance: wine-informed dlls/ws2_32/socket.c WS2_recv_base
// Wine: dlls/ws2_32/socket.c WS2_recv_base (piosb->Status = STATUS_PENDING; the event is reset
// by NtDeviceIoControlFile; STATUS_PENDING: WSA_IO_PENDING)
pub(super) fn recv(ctx: &mut Context, s: u32, count: u32, overlapped: u32, routine: u32) -> i32 {
    if count == 0 || count > MAX_BUFFERS {
        return fail_with(WSAEINVAL);
    }
    if overlapped == 0 {
        return recv_now(ctx, s);
    }
    match with(s, |k| k.stream) {
        None => return -1,
        // Never connected: the host recvmsg fails at once, nothing pends.
        Some(true) => return fail_with(WSAENOTCONN),
        Some(false) => {}
    }
    crate::faked::faked!(
        "ws2_32",
        "overlapped WSARecv on the null network: pending until closesocket (Wine receives from the host's network)"
    );
    if !write_iosb(ctx, overlapped, STATUS_PENDING, 0) {
        return fail_with(WSAEFAULT);
    }
    if routine == 0
        && let Some(event) = ov_event(ctx, overlapped)
        && event != 0
    {
        crate::kernel32::ResetEvent(ctx, HANDLE::from_raw(event));
    }
    let thread_id = ctx.thread_id;
    with(s, |k| {
        k.recvs.push(Pending {
            overlapped,
            routine,
            thread_id,
        })
    });
    fail_with(WSA_IO_PENDING)
}

/// The most WSABUFs a send or receive takes (Linux's UIO_MAXIOV, which Wine's sendmsg is
/// bounded by; more is WSAEINVAL here rather than a host error).
const MAX_BUFFERS: u32 = 1024;

/// WSASend and WSASendTo: every byte of the buffers is sent (nowhere), at once; on a stream
/// socket (never connected) WSAENOTCONN. The count goes to
/// `*sent`; a NULL `sent` without an OVERLAPPED is WSAEFAULT. With an OVERLAPPED the immediate
/// completion is recorded there (Internal 0, InternalHigh the count) and hEvent set, or the
/// completion routine queued.
// provenance: wine-informed dlls/ws2_32/socket.c WS2_sendto
// Wine: dlls/ws2_32/socket.c WS2_sendto (!overlapped && !ret_size: WSAEFAULT; immediate success
// completes the IOSB and signals the event or queues socket_apc)
pub(super) fn send(
    ctx: &mut Context,
    s: u32,
    buffers: u32,
    count: u32,
    sent: u32,
    overlapped: u32,
    routine: u32,
) -> i32 {
    if with(s, |_| ()).is_none() {
        return -1;
    }
    if overlapped == 0 && sent == 0 {
        return fail_with(WSAEFAULT);
    }
    if count > MAX_BUFFERS {
        return fail_with(WSAEINVAL);
    }
    if !sendable(s) {
        return -1;
    }
    let mut total: u32 = 0;
    // WSABUF: len u32, then the buffer's pointer: 8 bytes, 16 in a 64-bit program.
    let stride = crate::guest::ptr_size(ctx).wrapping_mul(2);
    for i in 0..count {
        let len = i
            .checked_mul(stride)
            .and_then(|off| buffers.checked_add(off))
            .and_then(|at| read_u32(ctx, at));
        let Some(len) = len else {
            return fail_with(WSAEFAULT);
        };
        total = total.saturating_add(len);
    }
    crate::faked::faked!(
        "ws2_32",
        "send on the null network: the bytes go nowhere (Wine sends them on the host's network)"
    );
    if sent != 0 && !write_u32(ctx, sent, total) {
        return fail_with(WSAEFAULT);
    }
    if overlapped != 0 {
        let p = Pending {
            overlapped,
            routine,
            thread_id: ctx.thread_id,
        };
        complete(ctx, &p, 0, total, 0);
    }
    crate::kernel32::set_last_error(0);
    0
}

/// Whether `s` can send: a datagram socket can; a stream socket is never connected
/// (WSAENOTCONN), and no socket is WSAENOTSOCK.
// Wine: dlls/ntdll/unix/socket.c sock_errno_to_status (ENOTCONN: STATUS_INVALID_CONNECTION);
// dlls/ws2_32/tests/sock.c 13643-13645 (send after a failed connect: WSAENOTCONN on Windows)
pub(crate) fn sendable(s: u32) -> bool {
    match with(s, |k| k.stream) {
        None => false,
        Some(true) => {
            crate::kernel32::set_last_error(WSAENOTCONN);
            false
        }
        Some(false) => true,
    }
}

/// WSAGetOverlappedResult on a null socket: WSA_IO_INCOMPLETE while the operation is pending
/// (or, with fWait, waits for hEvent or the socket's close), then the OVERLAPPED's result.
// provenance: wine-informed dlls/ws2_32/socket.c WSAGetOverlappedResult
// Wine: dlls/ws2_32/socket.c WSAGetOverlappedResult (socket_list_find; Internal STATUS_PENDING:
// WSA_IO_INCOMPLETE or WaitForSingleObject(hEvent or the socket); then InternalHigh, Offset and
// NtStatusToWSAError(Internal))
pub(super) fn overlapped_result(
    ctx: &mut Context,
    s: u32,
    overlapped: u32,
    transfer: u32,
    wait: bool,
    flags: u32,
) -> bool {
    if with(s, |_| ()).is_none() {
        return false;
    }
    let read = |ctx: &Context, off: u32| overlapped.checked_add(off).and_then(|a| read_u32(ctx, a));
    let Some(mut status) = read(ctx, 0) else {
        crate::kernel32::set_last_error(WSAEFAULT);
        return false;
    };
    if status == STATUS_PENDING {
        if !wait {
            crate::kernel32::set_last_error(WSA_IO_INCOMPLETE);
            return false;
        }
        let event = ov_event(ctx, overlapped).unwrap_or(0);
        if event != 0 {
            crate::kernel32::wait_handles(ctx, &[HANDLE::from_raw(event)], false, INFINITE);
        } else {
            wait_closed(ctx, s, INFINITE);
        }
        status = read(ctx, 0).unwrap_or(STATUS_CANCELLED);
    }
    if transfer != 0 {
        let at = ov_ptr(ctx);
        write_u32(ctx, transfer, read(ctx, at).unwrap_or(0));
    }
    if flags != 0 {
        let at = ov_ptr(ctx).wrapping_mul(2);
        write_u32(ctx, flags, read(ctx, at).unwrap_or(0));
    }
    let (error, ok) = match status {
        0 => (0, true),
        STATUS_CANCELLED => (WSA_OPERATION_ABORTED, false),
        STATUS_PENDING => (WSA_IO_INCOMPLETE, false),
        _ => (WSAEINVAL, false),
    };
    crate::kernel32::set_last_error(error);
    ok
}

/// WSAIoctl (and ioctlsocket, which Wine passes to it with 4-byte buffers) on a null socket.
/// FIONBIO sets non-blocking mode; FIONREAD is 0 bytes waiting; SIO_UDP_CONNRESET has nothing
/// to change (no ICMP ever arrives); SIO_GET_EXTENSION_FUNCTION_POINTER gives AcceptEx and
/// GetAcceptExSockaddrs (wsock32/ext.rs) and WSAEINVAL for any other GUID. The interface lists
/// and every other code are refused with WSAEOPNOTSUPP (faked).
// provenance: wine-informed dlls/ws2_32/socket.c WSAIoctl
// Wine: dlls/ws2_32/socket.c WSAIoctl (FIONBIO: IS_INTRESOURCE(in_buff) WSAEFAULT; FIONREAD:
// *ret_size = sizeof(u_long); SIO_GET_EXTENSION_FUNCTION_POINTER: guid_funcs, else WSAEINVAL;
// unknown codes: the server's STATUS_NOT_SUPPORTED, WSAEOPNOTSUPP)
pub(crate) fn ioctl(
    ctx: &mut Context,
    s: u32,
    code: u32,
    in_buf: u32,
    in_size: u32,
    out_buf: u32,
    out_size: u32,
    returned: u32,
) -> i32 {
    if with(s, |_| ()).is_none() {
        return -1;
    }
    let out: Option<u32> = match code {
        FIONBIO => {
            let Some(on) = (in_size >= 4).then(|| read_u32(ctx, in_buf)).flatten() else {
                return fail_with(WSAEFAULT);
            };
            with(s, |k| k.nonblocking = on != 0);
            None
        }
        FIONREAD => {
            if out_size < 4 || !write_u32(ctx, out_buf, 0) {
                return fail_with(WSAEFAULT);
            }
            Some(4)
        }
        SIO_UDP_CONNRESET => None,
        SIO_GET_EXTENSION_FUNCTION_POINTER => {
            let guid = (in_size >= 16)
                .then(|| crate::guest::user_bytes(&ctx.memory, in_buf, 16))
                .flatten()
                .and_then(|b| <[u8; 16]>::try_from(b).ok());
            let Some(guid) = guid else {
                return fail_with(WSAEFAULT);
            };
            let name = match guid {
                WSAID_ACCEPTEX => "AcceptEx",
                WSAID_GETACCEPTEXSOCKADDRS => "GetAcceptExSockaddrs",
                _ => {
                    crate::faked::faked!(
                        "ws2_32",
                        "WSAIoctl(SIO_GET_EXTENSION_FUNCTION_POINTER) on the null network: only AcceptEx and GetAcceptExSockaddrs, WSAEINVAL for others (Wine also has ConnectEx, DisconnectEx, TransmitFile, WSARecvMsg, WSASendMsg)"
                    );
                    return fail_with(WSAEINVAL);
                }
            };
            let Some(addr) = crate::kernel32::lookup_export("wsock32", name) else {
                crate::faked::faked!(
                    "ws2_32",
                    "WSAIoctl(SIO_GET_EXTENSION_FUNCTION_POINTER): wsock32's AcceptEx/GetAcceptExSockaddrs not registered, WSAEINVAL (Wine always has them)"
                );
                return fail_with(WSAEINVAL);
            };
            let size = crate::guest::ptr_size(ctx);
            if out_size < size || !crate::guest::write_ptr(ctx, out_buf, addr.into()) {
                return fail_with(WSAEFAULT);
            }
            Some(size)
        }
        SIO_GET_INTERFACE_LIST | SIO_ADDRESS_LIST_QUERY => {
            crate::faked::faked!(
                "ws2_32",
                "WSAIoctl(SIO_GET_INTERFACE_LIST/SIO_ADDRESS_LIST_QUERY) on the null network: WSAEOPNOTSUPP (Wine lists the host's adapters)"
            );
            return fail_with(WSAEOPNOTSUPP);
        }
        _ => {
            crate::faked::faked!(
                "ws2_32",
                "WSAIoctl on the null network: codes other than FIONBIO, FIONREAD, SIO_UDP_CONNRESET and SIO_GET_EXTENSION_FUNCTION_POINTER are WSAEOPNOTSUPP (Wine passes them to the socket)"
            );
            log::debug!("ws2_32: WSAIoctl({code:#x}) (null network): WSAEOPNOTSUPP");
            return fail_with(WSAEOPNOTSUPP);
        }
    };
    if returned != 0 {
        write_u32(ctx, returned, out.unwrap_or(0));
    }
    crate::kernel32::set_last_error(0);
    0
}

/// The sockaddr_in at `name`, `namelen` bytes long: WSAEFAULT if shorter than one or unreadable.
fn sockaddr_in(ctx: &Context, name: u32, namelen: u32) -> Option<[u8; 16]> {
    if namelen < 16 {
        return None;
    }
    crate::guest::user_bytes(&ctx.memory, name, 16).and_then(|b| b.try_into().ok())
}

/// bind: checks the address (WSAEFAULT for a short or unreadable one), WSAEINVAL if already
/// bound (the first address kept); port 0 gets a port from the dynamic range.
// provenance: wine-informed dlls/ws2_32/socket.c bind
// Wine: dlls/ws2_32/socket.c bind (namelen too short or no name: WSAEFAULT; bound: WSAEINVAL from
// the server, server/sock.c IOCTL_AFD_BIND, before the address changes); dlls/ws2_32/tests/sock.c
// test_bind
pub(crate) fn bind(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    let Some(mut addr) = sockaddr_in(ctx, name, namelen) else {
        if with(s, |_| ()).is_none() {
            return -1;
        }
        return fail_with(WSAEFAULT);
    };
    // A bound socket is refused before anything changes (its address, the next port).
    let bound = with(s, |k| {
        if k.bound.is_some() {
            return false;
        }
        let [_, _, hi, lo, ..] = &mut addr;
        if [*hi, *lo] == [0, 0] {
            let port = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
            [*hi, *lo] = u16::try_from(port).unwrap_or(49152).to_be_bytes();
        }
        k.bound = Some(addr);
        true
    });
    match bound {
        None => -1,
        Some(false) => fail_with(WSAEINVAL),
        Some(true) => 0,
    }
}

/// getsockname: the bound address; WSAEINVAL before bind, WSAEFAULT if *namelen is short or
/// either pointer is bad.
// provenance: wine-informed dlls/ws2_32/socket.c getsockname
// Wine: dlls/ws2_32/socket.c getsockname (!name || !namelen: WSAEFAULT; unbound: WSAEINVAL;
// *namelen too small: WSAEFAULT)
pub(crate) fn getsockname(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    let Some(bound) = with(s, |k| k.bound) else {
        return -1;
    };
    let Some(len) = read_u32(ctx, namelen) else {
        return fail_with(WSAEFAULT);
    };
    let Some(addr) = bound else {
        return fail_with(WSAEINVAL);
    };
    if (len as i32) < 16 || !crate::guest::write_user(&mut ctx.memory, name, &addr) {
        return fail_with(WSAEFAULT);
    }
    write_u32(ctx, namelen, 16);
    0
}

/// connect: nobody listens on the null network. A stream connect is refused (WSAECONNREFUSED;
/// non-blocking: WSAEWOULDBLOCK, then select reports it in the except set and SO_ERROR is
/// WSAECONNREFUSED). A datagram connect sets the peer (getpeername answers it) and succeeds.
// provenance: wine-informed dlls/ws2_32/socket.c connect
// Wine: dlls/ws2_32/socket.c connect; dlls/ws2_32/tests/sock.c test_errors (connect to 127.0.0.1
// with no listener: WSAECONNREFUSED), test_select (non-blocking: except set, SO_ERROR)
pub(crate) fn connect(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    let Some((stream, nonblocking)) = with(s, |k| (k.stream, k.nonblocking)) else {
        return -1;
    };
    let Some(peer) = sockaddr_in(ctx, name, namelen) else {
        return fail_with(WSAEFAULT);
    };
    if !stream {
        implicit_bind(s);
        with(s, |k| k.peer = Some(peer));
        crate::kernel32::set_last_error(0);
        return 0;
    }
    crate::faked::faked!(
        "wsock32",
        "connect on the null network: refused, even to this process's own listener (Wine connects on the host's network)"
    );
    if nonblocking {
        with(s, |k| k.error = WSAECONNREFUSED);
        return fail_with(WSAEWOULDBLOCK);
    }
    fail_with(WSAECONNREFUSED)
}

/// sendto and a datagram connect bind an unbound socket implicitly (Microsoft's sendto and connect
/// documentation): INADDR_ANY and a port from the dynamic range.
// Wine: server/sock.c (the host binds on first send/connect; getsockname then answers)
pub(crate) fn implicit_bind(s: u32) {
    let port = u16::try_from(NEXT_PORT.load(Ordering::Relaxed)).unwrap_or(49152);
    let fresh = with(s, |k| {
        if k.bound.is_none() {
            let [hi, lo] = port.to_be_bytes();
            k.bound = Some([2, 0, hi, lo, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            true
        } else {
            false
        }
    });
    if fresh == Some(true) {
        NEXT_PORT.fetch_add(1, Ordering::Relaxed);
    }
}

/// getpeername: a datagram socket's connected peer; a stream socket (never connected) or a
/// datagram one without a peer is WSAENOTCONN. A NULL or short buffer is WSAEFAULT, *namelen
/// untouched.
// provenance: wine-informed dlls/ws2_32/socket.c getpeername
// Wine: dlls/ws2_32/socket.c getpeername (len NULL: 0); server/sock.c IOCTL_AFD_WINE_GETPEERNAME
// (not connected, or datagram without a peer: STATUS_INVALID_CONNECTION; reply buffer short:
// STATUS_BUFFER_TOO_SMALL, WSAEFAULT); dlls/ws2_32/tests/sock.c test_getpeername (10878-10935)
pub(crate) fn getpeername(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    let Some(peer) = with(s, |k| k.peer) else {
        return -1;
    };
    let Some(peer) = peer else {
        return fail_with(WSAENOTCONN);
    };
    let len = if namelen == 0 {
        Some(0)
    } else {
        read_u32(ctx, namelen)
    };
    let Some(len) = len else {
        return fail_with(WSAEFAULT);
    };
    if (len as i32) < 16 || !crate::guest::write_user(&mut ctx.memory, name, &peer) {
        return fail_with(WSAEFAULT);
    }
    write_u32(ctx, namelen, 16);
    crate::kernel32::set_last_error(0);
    0
}

/// listen: a datagram socket is WSAEOPNOTSUPP, an unbound one WSAEINVAL; otherwise accept then
/// waits on it. Nobody ever connects (faked).
// provenance: wine-informed dlls/ws2_32/socket.c listen
// Wine: dlls/ws2_32/socket.c listen; server/sock.c IOCTL_AFD_LISTEN (WS_SOCK_DGRAM:
// STATUS_NOT_SUPPORTED; !bound: STATUS_INVALID_PARAMETER); dlls/ws2_32/tests/sock.c test_listen
pub(crate) fn listen(s: u32) -> i32 {
    let Some((stream, bound)) = with(s, |k| (k.stream, k.bound.is_some())) else {
        return -1;
    };
    if !stream {
        return fail_with(WSAEOPNOTSUPP);
    }
    if !bound {
        return fail_with(WSAEINVAL);
    }
    crate::faked::faked!(
        "wsock32",
        "listen on the null network: nobody ever connects, accept waits for nothing (Wine listens on the host's network)"
    );
    with(s, |k| k.listening = true);
    crate::kernel32::set_last_error(0);
    0
}

/// shutdown: `how` past SD_BOTH is WSAEINVAL; a stream socket (never connected, or listening) is
/// WSAENOTCONN; a datagram socket succeeds with nothing to stop (faked: later sends aren't
/// refused).
// provenance: wine-informed dlls/ws2_32/socket.c shutdown
// Wine: server/sock.c IOCTL_AFD_WINE_SHUTDOWN (how > SD_BOTH: STATUS_INVALID_PARAMETER; neither
// connected nor connectionless: STATUS_INVALID_CONNECTION); dlls/ws2_32/tests/sock.c
// test_shutdown (10194-10201, 10437-10444)
pub(crate) fn shutdown(s: u32, how: u32) -> i32 {
    let Some(stream) = with(s, |k| k.stream) else {
        return -1;
    };
    if how > 2 {
        return fail_with(WSAEINVAL);
    }
    if stream {
        return fail_with(WSAENOTCONN);
    }
    crate::faked::faked!(
        "wsock32",
        "shutdown of a datagram socket on the null network: later sends and receives aren't refused (Wine shuts the host socket down)"
    );
    crate::kernel32::set_last_error(0);
    0
}

/// accept: a datagram socket is WSAEOPNOTSUPP, one that never called listen WSAEINVAL. Nobody
/// connects: non-blocking, WSAEWOULDBLOCK; blocking, it waits until the socket closes
/// (WSA_OPERATION_ABORTED).
// provenance: wine-informed dlls/ws2_32/socket.c accept
// Wine: dlls/ws2_32/socket.c accept (IOCTL_AFD_WINE_ACCEPT; pending: waits on the sync event);
// server/sock.c accept_socket (the host accept's error: EINVAL before listen, EOPNOTSUPP on a
// datagram socket; Microsoft's accept documents both)
pub(crate) fn accept(ctx: &mut Context, s: u32) -> i32 {
    let Some((stream, listening, nonblocking)) =
        with(s, |k| (k.stream, k.listening, k.nonblocking))
    else {
        return -1;
    };
    if !stream {
        return fail_with(WSAEOPNOTSUPP);
    }
    if !listening {
        return fail_with(WSAEINVAL);
    }
    if nonblocking {
        return fail_with(WSAEWOULDBLOCK);
    }
    wait_closed(ctx, s, INFINITE);
    fail_with(WSA_OPERATION_ABORTED)
}

/// WSAAsyncSelect makes the socket non-blocking (Microsoft documents it; Wine does the same).
// Wine: dlls/ws2_32/socket.c WSAAsyncSelect (IOCTL_AFD_WINE_SET_NONBLOCKING via the server)
pub(crate) fn set_nonblocking(s: u32) -> bool {
    with(s, |k| k.nonblocking = true).is_some()
}

/// The first `min(len, 4)` bytes at `val` as a little-endian value (Wine copies that many into a
/// zeroed DWORD); None for len <= 0 or unreadable memory.
fn read_short(ctx: &Context, val: u32, len: u32) -> Option<u32> {
    let n = usize::try_from((len as i32).clamp(0, 4)).ok()?;
    if n == 0 {
        return None;
    }
    let bytes = crate::guest::user_bytes(&ctx.memory, val, n)?;
    let mut v = [0u8; 4];
    for (d, b) in v.iter_mut().zip(bytes) {
        *d = *b;
    }
    Some(u32::from_le_bytes(v))
}

/// setsockopt: SO_RCVTIMEO is kept (blocking receives time out with it); SO_RCVBUF, SO_SNDBUF,
/// SO_BROADCAST, SO_REUSEADDR, SO_KEEPALIVE, SO_LINGER and TCP_NODELAY are stored for getsockopt
/// with no effect (faked); the rest change nothing (faked).
// Wine: dlls/ws2_32/socket.c setsockopt (SO_RCVTIMEO: a DWORD of milliseconds; SO_BROADCAST,
// SO_REUSEADDR, SO_KEEPALIVE, TCP_NODELAY: min(optlen, 4) bytes, optlen <= 0 WSAEFAULT;
// SO_LINGER: optlen < sizeof(LINGER) WSAEFAULT)
pub(crate) fn setsockopt(
    ctx: &mut Context,
    s: u32,
    level: u32,
    name: u32,
    val: u32,
    len: u32,
) -> i32 {
    if with(s, |_| ()).is_none() {
        return -1;
    }
    let dword = |ctx: &Context| (len >= 4).then(|| read_u32(ctx, val)).flatten();
    // The store for a kept option (None: not kept); WSAEFAULT returned for a bad value.
    let store: Option<fn(&mut Opts, u32)> = match (level, name) {
        (SOL_SOCKET, SO_RCVTIMEO) => Some(|o, v| o.rcvtimeo = v),
        (SOL_SOCKET, SO_RCVBUF) => Some(|o, v| o.rcvbuf = v),
        (SOL_SOCKET, SO_SNDBUF) => Some(|o, v| o.sndbuf = v),
        (SOL_SOCKET, SO_LINGER) => Some(|o, v| o.linger = v.to_le_bytes()),
        (SOL_SOCKET, SO_BROADCAST) => Some(|o, v| o.broadcast = v != 0),
        (SOL_SOCKET, SO_REUSEADDR) => Some(|o, v| o.reuseaddr = v != 0),
        (SOL_SOCKET, SO_KEEPALIVE) => Some(|o, v| o.keepalive = v != 0),
        (IPPROTO_TCP, TCP_NODELAY) => Some(|o, v| o.nodelay = v != 0),
        _ => None,
    };
    let Some(store) = store else {
        crate::faked::faked!(
            "wsock32",
            "setsockopt on the null network: other options are accepted without effect (Wine sets the option on the host socket)"
        );
        crate::kernel32::set_last_error(0);
        return 0;
    };
    let flag = matches!(
        (level, name),
        (SOL_SOCKET, SO_BROADCAST | SO_REUSEADDR | SO_KEEPALIVE) | (IPPROTO_TCP, TCP_NODELAY)
    );
    let v = if flag {
        read_short(ctx, val, len)
    } else {
        dword(ctx)
    };
    let Some(v) = v else {
        return fail_with(WSAEFAULT);
    };
    if (level, name) != (SOL_SOCKET, SO_RCVTIMEO) {
        crate::faked::faked!(
            "wsock32",
            "setsockopt on the null network: SO_RCVBUF, SO_SNDBUF, SO_BROADCAST, SO_REUSEADDR, SO_KEEPALIVE, SO_LINGER and TCP_NODELAY are stored for getsockopt and change nothing (Wine sets them on the host socket)"
        );
    }
    with(s, |k| store(&mut k.opts, v));
    crate::kernel32::set_last_error(0);
    0
}

/// getsockopt: SO_ERROR (the refused connect's WSAECONNREFUSED, else 0), SO_RCVTIMEO, SO_TYPE,
/// SO_MAX_MSG_SIZE (65507), SO_RCVBUF and SO_SNDBUF (stored, else Windows XP's 8192: faked),
/// SO_BROADCAST, SO_REUSEADDR, SO_KEEPALIVE, SO_LINGER (stream only) and TCP_NODELAY (stored,
/// else off), with Wine's lengths; *optlen <= 0 is WSAEFAULT. Other options are refused with
/// WSAENOPROTOOPT (faked).
// provenance: wine-informed dlls/ws2_32/socket.c getsockopt
// Wine: dlls/ws2_32/socket.c getsockopt (!optlen || *optlen <= 0: WSAEFAULT; SO_KEEPALIVE and
// TCP_NODELAY: *optlen 1 and one byte; SO_BROADCAST/SO_REUSEADDR: *optlen 1 below 4; SO_LINGER,
// SO_RCVBUF, SO_SNDBUF, SO_TYPE, SO_MAX_MSG_SIZE: *optlen < 4 WSAEFAULT; SO_LINGER on a datagram
// socket: WSAENOPROTOOPT; SO_TYPE leaves *optlen); dlls/ws2_32/tests/sock.c test_set_getsockopt,
// test_select (SO_ERROR WSAECONNREFUSED, read twice)
pub(crate) fn getsockopt(
    ctx: &mut Context,
    s: u32,
    level: u32,
    name: u32,
    val: u32,
    len: u32,
) -> i32 {
    let Some((stream, error, o)) = with(s, |k| (k.stream, k.error, k.opts)) else {
        return -1;
    };
    let Some(n) = read_u32(ctx, len).filter(|&n| (n as i32) > 0) else {
        return fail_with(WSAEFAULT);
    };
    // (value, the least *optlen, bytes written, the *optlen written back: None leaves it).
    let short = if n >= 4 { 4 } else { 1 };
    let (v, need, write, out): (u32, u32, u32, Option<u32>) = match (level, name) {
        (SOL_SOCKET, SO_ERROR) => (error, 4, 4, Some(4)),
        (SOL_SOCKET, SO_RCVTIMEO) => (o.rcvtimeo, 4, 4, Some(4)),
        (SOL_SOCKET, SO_TYPE) => (if stream { 1 } else { 2 }, 4, 4, None),
        (SOL_SOCKET, SO_MAX_MSG_SIZE) => (MAX_MSG_SIZE, 4, 4, Some(4)),
        (SOL_SOCKET, SO_RCVBUF | SO_SNDBUF) => {
            crate::faked::faked!(
                "wsock32",
                "getsockopt(SO_RCVBUF/SO_SNDBUF) on the null network: the stored value, else Windows XP's 8192 (Wine reads the host socket's)"
            );
            let v = if name == SO_RCVBUF {
                o.rcvbuf
            } else {
                o.sndbuf
            };
            (v, 4, 4, Some(4))
        }
        (SOL_SOCKET, SO_BROADCAST) => (u32::from(o.broadcast), 1, n.min(4), Some(short)),
        (SOL_SOCKET, SO_REUSEADDR) => (u32::from(o.reuseaddr), 1, n.min(4), Some(short)),
        (SOL_SOCKET, SO_KEEPALIVE) => (u32::from(o.keepalive), 1, 1, Some(1)),
        (IPPROTO_TCP, TCP_NODELAY) => (u32::from(o.nodelay), 1, 1, Some(1)),
        (SOL_SOCKET, SO_LINGER) => {
            if n < 4 {
                return fail_with(WSAEFAULT);
            }
            if !stream {
                return fail_with(WSAENOPROTOOPT);
            }
            (u32::from_le_bytes(o.linger), 4, 4, Some(4))
        }
        _ => {
            crate::faked::faked!(
                "wsock32",
                "getsockopt on the null network: options other than SO_ERROR, SO_RCVTIMEO, SO_TYPE, SO_MAX_MSG_SIZE, SO_RCVBUF, SO_SNDBUF, SO_BROADCAST, SO_REUSEADDR, SO_KEEPALIVE, SO_LINGER and TCP_NODELAY are WSAENOPROTOOPT (Wine reads the host socket)"
            );
            log::debug!(
                "wsock32: getsockopt({level:#x}, {name:#x}) (null network): WSAENOPROTOOPT"
            );
            return fail_with(WSAENOPROTOOPT);
        }
    };
    let bytes = v.to_le_bytes();
    let Some(bytes) = usize::try_from(write).ok().and_then(|w| bytes.get(..w)) else {
        return fail_with(WSAEFAULT);
    };
    if n < need || !crate::guest::write_user(&mut ctx.memory, val, bytes) {
        return fail_with(WSAEFAULT);
    }
    if let Some(out) = out {
        write_u32(ctx, len, out);
    }
    crate::kernel32::set_last_error(0);
    0
}

/// The sockets in the fd_set at `set` (NULL: none); None if it can't be read.
fn fd_set(ctx: &Context, set: u32) -> Option<Vec<u32>> {
    if set == 0 {
        return Some(Vec::new());
    }
    let count = read_u32(ctx, set)?.min(64); // FD_SETSIZE
    // fd_array is at +4, in a 64-bit program at +8 with 8-byte SOCKETs.
    let size = crate::guest::ptr_size(ctx);
    (0..count)
        .map(|i| {
            let at = i
                .checked_mul(size)
                .and_then(|o| o.checked_add(size))
                .and_then(|o| set.checked_add(o))?;
            let socket = read_u32(ctx, at)?;
            // A value above 4 GB is no socket (0 is none either).
            if size == 8 && read_u32(ctx, at.checked_add(4)?)? != 0 {
                return Some(0);
            }
            Some(socket)
        })
        .collect()
}

fn write_fd_set(ctx: &mut Context, set: u32, socks: &[u32]) {
    if set == 0 {
        return;
    }
    if ctx.cpu.long_mode() {
        // The padding after fd_count stays as it was.
        let array: Vec<u8> = socks
            .iter()
            .flat_map(|&s| u64::from(s).to_le_bytes())
            .collect();
        if let Some(at) = set.checked_add(8)
            && write_u32(ctx, set, socks.len() as u32)
        {
            crate::guest::write_user(&mut ctx.memory, at, &array);
        }
        return;
    }
    let mut bytes = Vec::with_capacity(socks.len().saturating_add(1).saturating_mul(4));
    bytes.extend_from_slice(&(socks.len() as u32).to_le_bytes());
    for s in socks {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    crate::guest::write_user(&mut ctx.memory, set, &bytes);
}

/// select: nothing is ever readable; datagram sockets are writable, stream sockets never (none
/// ever connects: Wine's server polls an unconnected one for nothing), and a refused
/// non-blocking connect is in the except set only. With nothing ready it waits for the timeout (NULL:
/// forever) through the scheduler; a socket in the read set closing meanwhile ends it with that
/// socket readable (one only in the except set: WSAENOTSOCK). No sockets at all: WSAEINVAL; a
/// socket that isn't one: WSAENOTSOCK, the sets unchanged.
// provenance: wine-informed dlls/ws2_32/socket.c select
// Wine: dlls/ws2_32/socket.c select (!poll_count: WSAEINVAL; timeout NULL: TIMEOUT_INFINITE;
// STATUS_TIMEOUT: 0 with the sets cleared); server/sock.c sock_get_poll_events (SOCK_UNCONNECTED:
// no events); dlls/ws2_32/tests/sock.c test_select (refused connect: 1, the except set only; closed
// socket: WSAENOTSOCK, sets unchanged; closing during select: readable, or WSAENOTSOCK for the
// except set alone)
pub(crate) fn select(ctx: &mut Context, read: u32, write: u32, except: u32, timeout: u32) -> i32 {
    let (Some(r), Some(w), Some(e)) = (fd_set(ctx, read), fd_set(ctx, write), fd_set(ctx, except))
    else {
        return fail_with(WSAEFAULT);
    };
    if r.is_empty() && w.is_empty() && e.is_empty() {
        return fail_with(WSAEINVAL);
    }
    let (writable, refused): (Vec<u32>, Vec<u32>) = {
        let t = table();
        if r.iter().chain(&w).chain(&e).any(|s| !t.contains_key(s)) {
            drop(t);
            return fail_with(WSAENOTSOCK);
        }
        (
            w.iter()
                .copied()
                .filter(|s| t.get(s).is_some_and(|k| !k.stream))
                .collect(),
            e.iter()
                .copied()
                .filter(|s| t.get(s).is_some_and(|k| k.error != 0))
                .collect(),
        )
    };
    let ms = if timeout == 0 {
        INFINITE
    } else {
        let (Some(sec), Some(usec)) = (
            read_u32(ctx, timeout),
            timeout.checked_add(4).and_then(|a| read_u32(ctx, a)),
        ) else {
            return fail_with(WSAEFAULT);
        };
        let ms = u64::from(sec)
            .saturating_mul(1000)
            .saturating_add(u64::from(usec).checked_div(1000).unwrap_or(0));
        // A finite wait past u32 milliseconds is the longest finite one, not INFINITE.
        u32::try_from(ms).unwrap_or(0xffff_fffe)
    };
    let ready = writable.len().saturating_add(refused.len());
    if ready > 0 || ms == 0 {
        write_fd_set(ctx, read, &[]);
        write_fd_set(ctx, write, &writable);
        write_fd_set(ctx, except, &refused);
        crate::kernel32::set_last_error(0);
        return i32::try_from(ready).unwrap_or(i32::MAX);
    }
    // Nothing ready: wait for the timeout, or for a socket in the sets to close.
    let socks: Vec<u32> = r.iter().chain(&e).copied().take(64).collect();
    let events: Vec<HANDLE> = socks
        .iter()
        .filter_map(|&s| closed_event(ctx, s).map(HANDLE::from_raw))
        .collect();
    let waited = crate::kernel32::wait_handles(ctx, &events, false, ms);
    if waited == crate::kernel32::WAIT_TIMEOUT {
        write_fd_set(ctx, read, &[]);
        write_fd_set(ctx, write, &[]);
        write_fd_set(ctx, except, &[]);
        crate::kernel32::set_last_error(0);
        return 0;
    }
    let closed: Vec<u32> = {
        let t = table();
        r.iter().copied().filter(|s| !t.contains_key(s)).collect()
    };
    if closed.is_empty() {
        return fail_with(WSAENOTSOCK);
    }
    write_fd_set(ctx, read, &closed);
    write_fd_set(ctx, write, &[]);
    write_fd_set(ctx, except, &[]);
    crate::kernel32::set_last_error(0);
    i32::try_from(closed.len()).unwrap_or(i32::MAX)
}
