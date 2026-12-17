//! The null network behaves as a quiet real network (issue 2116, review round 1 of ws2null-fixes):
//! overlapped receives pend until closesocket or the last WSACleanup cancels them, overlapped
//! sends complete at once, WSAGetOverlappedResult reads the OVERLAPPED, WSAIoctl writes or
//! refuses, select waits out its timeout, stream connects are refused, blocking receives time out,
//! bind and getsockname check guest memory, and THESEUS_NET takes only unset and `null`.
//! Expected values: Wine 12's dlls/ws2_32/socket.c and its tests/sock.c (Windows' answers).

use super::*;
use crate::HANDLE;
use crate::test_util::{CALLBACK_4, context, in_own_process};

const WSA_IO_INCOMPLETE: u32 = 996;
const WSA_IO_PENDING: u32 = 997;
const WSAEFAULT: u32 = 10014;
const WSAEINVAL: u32 = 10022;
const WSAEWOULDBLOCK: u32 = 10035;
const WSAENOTSOCK: u32 = 10038;
const WSAEOPNOTSUPP: u32 = 10045;
const WSAETIMEDOUT: u32 = 10060;
const WSAECONNREFUSED: u32 = 10061;
const WSASYSNOTREADY: u32 = 10091;
const STATUS_PENDING: u32 = 0x103;
const STATUS_CANCELLED: u32 = 0xc000_0120;
const WAIT_TIMEOUT: u32 = 0x102;
const FIONBIO: u32 = 0x8004_667e;
const FIONREAD: u32 = 0x4004_667f;

/// A child process on the null network (THESEUS_NET=null, or unset for the counted default),
/// with kernel32's handle table.
fn null_ctx(net: Option<&str>) -> Context {
    // SAFETY: called first in a child process that runs one test on one thread, before
    // anything reads the environment.
    unsafe {
        std::env::remove_var("UTSUSHI_NET");
        match net {
            Some(v) => std::env::set_var("THESEUS_NET", v),
            None => std::env::remove_var("THESEUS_NET"),
        }
    }
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    ctx
}

fn err(ctx: &mut Context) -> u32 {
    WSAGetLastError(ctx)
}

fn event(ctx: &mut Context, set: bool) -> u32 {
    crate::kernel32::CreateEventW(ctx, crate::Ptr::new(0), true, set, crate::Ptr::new(0)).to_raw()
}

fn is_set(ctx: &mut Context, e: u32) -> bool {
    crate::kernel32::WaitForSingleObject(ctx, HANDLE::from_raw(e), 0) != WAIT_TIMEOUT
}

const BUF: u32 = 0x3000; // WSABUF {4, 0x3100}
const COUNT: u32 = 0x3200;
const FLAGS: u32 = 0x3300;
const OV: u32 = 0x3400; // OVERLAPPED: Internal, InternalHigh, Offset, OffsetHigh, hEvent
const ADDR: u32 = 0x3500;
const LEN: u32 = 0x3600;

fn overlapped(ctx: &mut Context, ev: u32) {
    ctx.memory.write::<[u32; 5]>(OV, [0xdead, 0xdead, 0, 0, ev]);
}

/// Finding 1 and 3: an overlapped WSARecv is pending (Internal STATUS_PENDING, InternalHigh 0,
/// hEvent reset), WSAGetOverlappedResult says WSA_IO_INCOMPLETE; closesocket completes it with
/// STATUS_CANCELLED and sets hEvent; a completion routine is queued instead.
// Wine: dlls/ws2_32/socket.c WS2_recv_base, WSAGetOverlappedResult; server/fd.c (cancelled
// asyncs: STATUS_CANCELLED)
#[test]
fn overlapped_recv_pends_until_close() {
    in_own_process(
        concat!(module_path!(), "::overlapped_recv_pends_until_close"),
        || {
            let mut ctx = null_ctx(Some("null"));
            ctx.memory.write::<[u32; 2]>(BUF, [4, 0x3100]);
            let s = socket(&mut ctx, 2, 2, 17);
            let ev = event(&mut ctx, true);
            overlapped(&mut ctx, ev);
            let r = ws2_32::WSARecv(&mut ctx, s, BUF, 1, COUNT, FLAGS, OV, 0);
            assert_eq!((r, err(&mut ctx)), (-1, WSA_IO_PENDING));
            assert_eq!(ctx.memory.read::<[u32; 2]>(OV), [STATUS_PENDING, 0]);
            assert!(!is_set(&mut ctx, ev), "hEvent reset");
            assert!(!ws2_32::WSAGetOverlappedResult(
                &mut ctx, s, OV, COUNT, false, FLAGS
            ));
            assert_eq!(err(&mut ctx), WSA_IO_INCOMPLETE);

            assert_eq!(closesocket(&mut ctx, s), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(OV), [STATUS_CANCELLED, 0]);
            assert!(is_set(&mut ctx, ev), "hEvent set at close");
            // The socket is gone: WSAENOTSOCK (Wine: socket_list_find).
            assert!(!ws2_32::WSAGetOverlappedResult(
                &mut ctx, s, OV, COUNT, false, FLAGS
            ));
            assert_eq!(err(&mut ctx), WSAENOTSOCK);

            // With a completion routine: queued with WSA_OPERATION_ABORTED at close.
            let s = socket(&mut ctx, 2, 2, 17);
            overlapped(&mut ctx, 0);
            let r = ws2_32::WSARecvFrom(&mut ctx, s, BUF, 1, COUNT, FLAGS, 0, 0, OV, CALLBACK_4);
            assert_eq!((r, err(&mut ctx)), (-1, WSA_IO_PENDING));
            assert!(!crate::kernel32::apc_pending(ctx.thread_id));
            assert_eq!(closesocket(&mut ctx, s), 0);
            assert!(crate::kernel32::apc_pending(ctx.thread_id));
        },
    );
}

/// Finding 1: the last WSACleanup closes every socket (Wine), cancelling its pending receives.
// Wine: dlls/ws2_32/socket.c WSACleanup (!--num_startup: CloseHandle of each socket)
#[test]
fn last_cleanup_cancels_pending_recv() {
    in_own_process(
        concat!(module_path!(), "::last_cleanup_cancels_pending_recv"),
        || {
            let mut ctx = null_ctx(None);
            assert_eq!(WSAStartup(&mut ctx, 0x0202, 0x2000), 0);
            ctx.memory.write::<[u32; 2]>(BUF, [4, 0x3100]);
            let s = socket(&mut ctx, 2, 2, 17);
            let ev = event(&mut ctx, false);
            overlapped(&mut ctx, ev);
            assert_eq!(
                ws2_32::WSARecv(&mut ctx, s, BUF, 1, COUNT, FLAGS, OV, 0),
                -1
            );
            assert_eq!(WSACleanup(&mut ctx), 0);
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_CANCELLED);
            assert!(is_set(&mut ctx, ev));
        },
    );
}

/// Findings 2, 3 and 7: an overlapped WSASend completes at once (Internal 0, InternalHigh the
/// bytes, hEvent set; a completion routine queued), WSAGetOverlappedResult reads it; a NULL
/// byte count without an OVERLAPPED is WSAEFAULT; an unbounded buffer count is refused.
// Wine: dlls/ws2_32/socket.c WS2_sendto (!overlapped && !ret_size: WSAEFAULT), WSAGetOverlappedResult
#[test]
fn overlapped_send_completes_at_once() {
    in_own_process(
        concat!(module_path!(), "::overlapped_send_completes_at_once"),
        || {
            let mut ctx = null_ctx(Some("null"));
            ctx.memory.write::<[u32; 2]>(BUF, [4, 0x3100]);
            let s = socket(&mut ctx, 2, 2, 17);
            let ev = event(&mut ctx, false);
            overlapped(&mut ctx, ev);
            assert_eq!(ws2_32::WSASend(&mut ctx, s, BUF, 1, 0, 0, OV, 0), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(OV), [0, 4]);
            assert!(is_set(&mut ctx, ev), "hEvent set on immediate completion");
            ctx.memory.write::<u32>(COUNT, 0xdead);
            assert!(ws2_32::WSAGetOverlappedResult(
                &mut ctx, s, OV, COUNT, false, FLAGS
            ));
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4);
            assert_eq!(err(&mut ctx), 0);

            overlapped(&mut ctx, 0);
            assert_eq!(
                ws2_32::WSASendTo(&mut ctx, s, BUF, 1, COUNT, 0, 0, 0, OV, CALLBACK_4),
                0
            );
            assert!(crate::kernel32::apc_pending(ctx.thread_id));

            assert_eq!(ws2_32::WSASend(&mut ctx, s, BUF, 1, 0, 0, 0, 0), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            assert_eq!(
                ws2_32::WSASend(&mut ctx, s, BUF, 0x4000_0000, COUNT, 0, 0, 0),
                -1
            );
            assert_eq!(err(&mut ctx), WSAEINVAL);
            assert_eq!(
                ws2_32::WSASend(&mut ctx, 0x7777, BUF, 1, COUNT, 0, 0, 0),
                -1
            );
            assert_eq!(err(&mut ctx), WSAENOTSOCK);
        },
    );
}

/// Finding 4: WSAIoctl writes FIONREAD's 0, gives AcceptEx and GetAcceptExSockaddrs for their
/// GUIDs, WSAEINVAL for another GUID, and refuses the interface lists and unknown codes with
/// WSAEOPNOTSUPP (faked); SIO_UDP_CONNRESET succeeds.
// Wine: dlls/ws2_32/socket.c WSAIoctl (FIONREAD, SIO_GET_EXTENSION_FUNCTION_POINTER guid_funcs,
// unknown GUID WSAEINVAL)
#[test]
fn ioctl_writes_or_refuses() {
    in_own_process(concat!(module_path!(), "::ioctl_writes_or_refuses"), || {
        let mut ctx = null_ctx(Some("null"));
        crate::kernel32::register_module("wsock32");
        crate::kernel32::register_export("wsock32", "AcceptEx", 0x7000_0010);
        crate::kernel32::register_export("wsock32", "GetAcceptExSockaddrs", 0x7000_0020);
        let s = socket(&mut ctx, 2, 1, 6);
        let (inb, outb) = (0x4000u32, 0x4100u32);
        let ioctl = |ctx: &mut Context, code: u32, in_size: u32, out_size: u32| {
            ctx.memory.write::<u32>(outb, 0xdead_beef);
            ctx.memory.write::<u32>(COUNT, 0xdead_beef);
            ws2_32::WSAIoctl(ctx, s, code, inb, in_size, outb, out_size, COUNT, 0, 0)
        };
        assert_eq!(ioctl(&mut ctx, FIONREAD, 0, 4), 0);
        assert_eq!(ctx.memory.read::<u32>(outb), 0);
        assert_eq!(ctx.memory.read::<u32>(COUNT), 4);
        // WSAID_ACCEPTEX, WSAID_GETACCEPTEXSOCKADDRS.
        let tail = [0x95u8, 0xca, 0x00, 0x80, 0x5f, 0x48, 0xa1, 0x92];
        for (d1, want) in [(0xb536_7df1u32, 0x7000_0010u32), (0xb536_7df2, 0x7000_0020)] {
            ctx.memory.write::<u32>(inb, d1);
            ctx.memory.write::<[u16; 2]>(inb + 4, [0xcbac, 0x11cf]);
            ctx.memory.write::<[u8; 8]>(inb + 8, tail);
            assert_eq!(ioctl(&mut ctx, 0xc800_0006, 16, 4), 0);
            assert_eq!(ctx.memory.read::<u32>(outb), want);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4);
        }
        ctx.memory.write::<u32>(inb, 0x1234_5678);
        assert_eq!(ioctl(&mut ctx, 0xc800_0006, 16, 4), -1);
        assert_eq!(err(&mut ctx), WSAEINVAL);
        for code in [0x4004_747f, 0x4800_0016, 0x1234_5678] {
            assert_eq!(ioctl(&mut ctx, code, 0, 64), -1);
            assert_eq!(err(&mut ctx), WSAEOPNOTSUPP);
            assert_eq!(ctx.memory.read::<u32>(outb), 0xdead_beef);
        }
        ctx.memory.write::<u32>(inb, 0);
        assert_eq!(ioctl(&mut ctx, 0x9800_000c, 4, 0), 0);
        assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
        // ioctlsocket's FIONREAD too.
        ctx.memory.write::<u32>(outb, 0xdead_beef);
        assert_eq!(ioctlsocket(&mut ctx, s, FIONREAD, outb), 0);
        assert_eq!(ctx.memory.read::<u32>(outb), 0);
    });
}

/// fd_set of `socks` at `at`.
fn set(ctx: &mut Context, at: u32, socks: &[u32]) {
    ctx.memory.write::<u32>(at, socks.len() as u32);
    for (i, s) in socks.iter().enumerate() {
        ctx.memory.write::<u32>(at + 4 + 4 * i as u32, *s);
    }
}

/// Finding 5: select writes back the sets (nothing readable, the asked-for sockets writable),
/// waits out a timeout with nothing ready, is WSAEINVAL with no sockets and WSAENOTSOCK for a
/// closed one; a stream connect is refused (non-blocking: WSAEWOULDBLOCK, then the except set and
/// SO_ERROR); a datagram connect succeeds.
// Wine: dlls/ws2_32/socket.c select; dlls/ws2_32/tests/sock.c test_select, test_errors
#[test]
fn select_and_connect_as_windows() {
    in_own_process(
        concat!(module_path!(), "::select_and_connect_as_windows"),
        || {
            let mut ctx = null_ctx(Some("null"));
            let (rd, wr, ex, tv) = (0x5000u32, 0x5200u32, 0x5400u32, 0x5600u32);
            let a = socket(&mut ctx, 2, 1, 6);
            let b = socket(&mut ctx, 2, 1, 6);
            let d = socket(&mut ctx, 2, 2, 17);
            ctx.memory.write::<[u32; 2]>(tv, [0, 50_000]);
            set(&mut ctx, rd, &[a, b]);
            // An unconnected stream socket is not writable (server/sock.c: SOCK_UNCONNECTED
            // polls for nothing); a datagram socket is.
            set(&mut ctx, wr, &[b, d]);
            set(&mut ctx, ex, &[a]);
            assert_eq!(select(&mut ctx, 0, rd, wr, ex, tv), 1);
            assert_eq!(ctx.memory.read::<u32>(rd), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(wr), [1, d]);
            assert_eq!(ctx.memory.read::<u32>(ex), 0);
            // Nothing ready: the timeout passes, 0, the sets emptied.
            set(&mut ctx, rd, &[a]);
            let start = std::time::Instant::now();
            assert_eq!(select(&mut ctx, 0, rd, 0, 0, tv), 0);
            assert!(start.elapsed() >= std::time::Duration::from_millis(40));
            assert_eq!(ctx.memory.read::<u32>(rd), 0);
            assert_eq!(select(&mut ctx, 0, 0, 0, 0, tv), -1);
            assert_eq!(err(&mut ctx), WSAEINVAL);

            // connect: refused; non-blocking: pending, then the except set and SO_ERROR.
            ctx.memory.write::<[u8; 16]>(
                ADDR,
                [2, 0, 0x1b, 0x0c, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
            );
            assert_eq!(connect(&mut ctx, a, ADDR, 16), -1);
            assert_eq!(err(&mut ctx), WSAECONNREFUSED);
            ctx.memory.write::<u32>(0x5800, 1);
            assert_eq!(ioctlsocket(&mut ctx, b, FIONBIO, 0x5800), 0);
            assert_eq!(connect(&mut ctx, b, ADDR, 16), -1);
            assert_eq!(err(&mut ctx), WSAEWOULDBLOCK);
            // test_select: the refused socket in all three sets is in the except set only.
            set(&mut ctx, rd, &[b]);
            set(&mut ctx, wr, &[b]);
            set(&mut ctx, ex, &[b]);
            assert_eq!(select(&mut ctx, 0, rd, wr, ex, tv), 1);
            assert_eq!(ctx.memory.read::<u32>(rd), 0);
            assert_eq!(ctx.memory.read::<u32>(wr), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(ex), [1, b]);
            ctx.memory.write::<u32>(LEN, 4);
            assert_eq!(getsockopt(&mut ctx, b, 0xffff, 0x1007, 0x5900, LEN), 0);
            assert_eq!(ctx.memory.read::<u32>(0x5900), WSAECONNREFUSED);
            let u = socket(&mut ctx, 2, 2, 17);
            assert_eq!(connect(&mut ctx, u, ADDR, 16), 0);
            // Implicitly bound (Microsoft's connect/sendto docs): getsockname answers.
            ctx.memory.write::<u32>(LEN, 16);
            assert_eq!(getsockname(&mut ctx, u, 0x5a00, LEN), 0);
            assert_eq!(ctx.memory.read::<u16>(0x5a00), 2);
            let v = socket(&mut ctx, 2, 2, 17);
            assert_eq!(sendto(&mut ctx, v, 0x3100, 4, 0, ADDR, 16), 4);
            assert_eq!(getsockname(&mut ctx, v, 0x5a00, LEN), 0);
            assert_eq!(connect(&mut ctx, u, ADDR, 8), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);

            assert_eq!(closesocket(&mut ctx, a), 0);
            set(&mut ctx, rd, &[a]);
            assert_eq!(select(&mut ctx, 0, rd, 0, 0, tv), -1);
            assert_eq!(err(&mut ctx), WSAENOTSOCK);
            assert_eq!(ctx.memory.read::<[u32; 2]>(rd), [1, a]);
        },
    );
}

/// Finding 5: a blocking recv waits for SO_RCVTIMEO (WSAETIMEDOUT); FIONBIO makes it
/// WSAEWOULDBLOCK at once.
// Wine: dlls/ws2_32/tests/sock.c test_timeout (SO_RCVTIMEO: recv and WSARecv WSAETIMEDOUT)
#[test]
fn blocking_recv_times_out() {
    in_own_process(concat!(module_path!(), "::blocking_recv_times_out"), || {
        let mut ctx = null_ctx(Some("null"));
        let s = socket(&mut ctx, 2, 2, 17);
        ctx.memory.write::<u32>(0x5800, 50);
        assert_eq!(setsockopt(&mut ctx, s, 0xffff, 0x1006, 0x5800, 4), 0);
        let start = std::time::Instant::now();
        assert_eq!(recv(&mut ctx, s, 0x3100, 4, 0), -1);
        assert_eq!(err(&mut ctx), WSAETIMEDOUT);
        assert!(start.elapsed() >= std::time::Duration::from_millis(40));
        ctx.memory.write::<[u32; 2]>(BUF, [4, 0x3100]);
        assert_eq!(ws2_32::WSARecv(&mut ctx, s, BUF, 1, COUNT, FLAGS, 0, 0), -1);
        assert_eq!(err(&mut ctx), WSAETIMEDOUT);
        ctx.memory.write::<u32>(0x5800, 1);
        assert_eq!(ioctlsocket(&mut ctx, s, FIONBIO, 0x5800), 0);
        assert_eq!(recvfrom(&mut ctx, s, 0x3100, 4, 0, 0, 0), -1);
        assert_eq!(err(&mut ctx), WSAEWOULDBLOCK);
        assert_eq!(recv(&mut ctx, 0x7777, 0x3100, 4, 0), -1);
        assert_eq!(err(&mut ctx), WSAENOTSOCK);
    });
}

/// Finding 5: bind and getsockname check guest memory and lengths (WSAEFAULT, no panic);
/// getsockname before bind is WSAEINVAL.
// Wine: dlls/ws2_32/socket.c bind, getsockname; dlls/ws2_32/tests/sock.c test_getsockname
#[test]
fn bind_getsockname_check_memory() {
    in_own_process(
        concat!(module_path!(), "::bind_getsockname_check_memory"),
        || {
            let mut ctx = null_ctx(Some("null"));
            let s = socket(&mut ctx, 2, 2, 17);
            let bad = 0xfff0_0000u32;
            ctx.memory.write::<u32>(LEN, 16);
            assert_eq!(getsockname(&mut ctx, s, ADDR, LEN), -1);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            ctx.memory
                .write::<[u8; 16]>(ADDR, [2, 0, 0xfa, 0x57, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(bind(&mut ctx, s, ADDR, 8), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            assert_eq!(bind(&mut ctx, s, bad, 16), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            assert_eq!(bind(&mut ctx, s, ADDR, 16), 0);
            assert_eq!(bind(&mut ctx, s, ADDR, 16), -1);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            let out = 0x3700u32;
            ctx.memory.write::<[u8; 20]>(out, [0xcc; 20]);
            ctx.memory.write::<u32>(LEN, 8);
            assert_eq!(getsockname(&mut ctx, s, out, LEN), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            assert_eq!(ctx.memory.read::<[u8; 20]>(out), [0xcc; 20]);
            assert_eq!(getsockname(&mut ctx, s, out, bad), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            assert_eq!(getsockname(&mut ctx, s, bad, LEN), -1);
            ctx.memory.write::<u32>(LEN, 20);
            assert_eq!(getsockname(&mut ctx, s, out, LEN), 0);
            assert_eq!(
                ctx.memory.read::<[u8; 16]>(out),
                [2, 0, 0xfa, 0x57, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            );
            assert_eq!(ctx.memory.read::<u32>(LEN), 16);
            assert_eq!(ctx.memory.read::<[u8; 4]>(out + 16), [0xcc; 4]);
        },
    );
}

/// Finding 6: a THESEUS_NET value other than unset or `null` refuses, as `off` does.
#[test]
fn unknown_net_value_refuses() {
    in_own_process(
        concat!(module_path!(), "::unknown_net_value_refuses"),
        || {
            let mut ctx = null_ctx(Some("none"));
            assert_eq!(WSAStartup(&mut ctx, 0x0202, 0x2000), WSASYSNOTREADY);
        },
    );
}
