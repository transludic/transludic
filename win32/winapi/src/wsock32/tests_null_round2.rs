//! The null network, review round 2 of ws2null-fixes (issue 2116): no stream socket ever connects,
//! so receives, sends and shutdown on one are WSAENOTCONN; accept needs listen; listen checks the
//! socket; a datagram connect sets the peer; a refused bind keeps the address; getsockopt answers
//! the common options; and a thread blocked in recv, accept, select or WSAGetOverlappedResult wakes
//! when another thread closes the socket. Expected values: Wine 12's dlls/ws2_32/socket.c,
//! server/sock.c and tests/sock.c (Windows' answers).

use super::*;
use crate::HANDLE;
use crate::test_util::{context, in_own_process};

const WSA_OPERATION_ABORTED: u32 = 995;
const WSA_IO_PENDING: u32 = 997;
const WSAEFAULT: u32 = 10014;
const WSAEINVAL: u32 = 10022;
const WSAENOPROTOOPT: u32 = 10042;
const WSAEOPNOTSUPP: u32 = 10045;
const WSAENOTCONN: u32 = 10057;
const STATUS_CANCELLED: u32 = 0xc000_0120;
const FIONBIO: u32 = 0x8004_667e;
const SOL_SOCKET: u32 = 0xffff;
const IPPROTO_TCP: u32 = 6;

const BUF: u32 = 0x3000; // WSABUF {4, 0x3100}
const COUNT: u32 = 0x3200;
const FLAGS: u32 = 0x3300;
const OV: u32 = 0x3400; // OVERLAPPED: Internal, InternalHigh, Offset, OffsetHigh, hEvent
const ADDR: u32 = 0x3500;
const LEN: u32 = 0x3600;
const OUT: u32 = 0x3700;
const VAL: u32 = 0x3800;

/// A child process on the null network (THESEUS_NET=null), with kernel32's handle table.
fn null_ctx() -> Context {
    // SAFETY: called first in a child process that runs one test on one thread, before
    // anything reads the environment.
    unsafe {
        std::env::remove_var("UTSUSHI_NET");
        std::env::set_var("THESEUS_NET", "null");
    }
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    ctx
}

fn err(ctx: &mut Context) -> u32 {
    WSAGetLastError(ctx)
}

fn addr(ctx: &mut Context, port: u16) {
    let [hi, lo] = port.to_be_bytes();
    ctx.memory
        .write::<[u8; 16]>(ADDR, [2, 0, hi, lo, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
}

/// Must-fix 1: recv, recvfrom, WSARecv (with and without an OVERLAPPED), send, sendto, WSASend
/// and WSASendTo on a stream socket, which never connects, are WSAENOTCONN at once, blocking or
/// not, and after a refused connect.
// Wine: dlls/ntdll/unix/socket.c sock_errno_to_status (ENOTCONN: STATUS_INVALID_CONNECTION),
// dlls/ws2_32/socket.c status table (STATUS_INVALID_CONNECTION: WSAENOTCONN); tests/sock.c
// 13639-13645 (recv and send after a failed connect: WSAENOTCONN on Windows)
#[test]
fn stream_io_is_not_connected() {
    in_own_process(
        concat!(module_path!(), "::stream_io_is_not_connected"),
        || {
            let mut ctx = null_ctx();
            ctx.memory.write::<[u32; 2]>(BUF, [4, 0x3100]);
            ctx.memory.write::<[u32; 5]>(OV, [0xdead, 0xdead, 0, 0, 0]);
            let s = socket(&mut ctx, 2, 1, 6);
            addr(&mut ctx, 7000);
            // Refused (nobody listens); a blocking recv after it must not wait.
            assert_eq!(connect(&mut ctx, s, ADDR, 16), -1);
            let start = std::time::Instant::now();
            assert_eq!(recv(&mut ctx, s, 0x3100, 4, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            // A hang guard only (issue 2569): nothing here closes the socket and no SO_RCVTIMEO
            // is set, so a recv that waited would never return at all.
            assert!(start.elapsed() < std::time::Duration::from_secs(60));
            assert_eq!(recvfrom(&mut ctx, s, 0x3100, 4, 0, 0, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(ws2_32::WSARecv(&mut ctx, s, BUF, 1, COUNT, FLAGS, 0, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(
                ws2_32::WSARecv(&mut ctx, s, BUF, 1, COUNT, FLAGS, OV, 0),
                -1
            );
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(ctx.memory.read::<u32>(OV), 0xdead);
            assert_eq!(send(&mut ctx, s, 0x3100, 4, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(sendto(&mut ctx, s, 0x3100, 4, 0, ADDR, 16), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(ws2_32::WSASend(&mut ctx, s, BUF, 1, COUNT, 0, 0, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(
                ws2_32::WSASendTo(&mut ctx, s, BUF, 1, COUNT, 0, ADDR, 16, 0, 0),
                -1
            );
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            // Non-blocking: the same, not WSAEWOULDBLOCK.
            ctx.memory.write::<u32>(VAL, 1);
            assert_eq!(ioctlsocket(&mut ctx, s, FIONBIO, VAL), 0);
            assert_eq!(recv(&mut ctx, s, 0x3100, 4, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            // Datagram sockets still send.
            let d = socket(&mut ctx, 2, 2, 17);
            assert_eq!(sendto(&mut ctx, d, 0x3100, 4, 0, ADDR, 16), 4);
        },
    );
}

/// Must-fix 2 and 3: listen refuses a datagram socket (WSAEOPNOTSUPP) and an unbound one
/// (WSAEINVAL); accept on a socket that isn't listening is WSAEINVAL at once, and on a datagram
/// socket WSAEOPNOTSUPP (Linux accept: EOPNOTSUPP, as Microsoft's accept documents); once
/// listening, a non-blocking accept is WSAEWOULDBLOCK.
// Wine: dlls/ws2_32/tests/sock.c test_listen (4283-4320); server/sock.c IOCTL_AFD_LISTEN
// (WS_SOCK_DGRAM: STATUS_NOT_SUPPORTED; !bound: STATUS_INVALID_PARAMETER), IOCTL_AFD_WINE_ACCEPT
// (the host accept's EINVAL / EOPNOTSUPP)
#[test]
fn listen_and_accept_check_the_socket() {
    in_own_process(
        concat!(module_path!(), "::listen_and_accept_check_the_socket"),
        || {
            let mut ctx = null_ctx();
            let d = socket(&mut ctx, 2, 2, 17);
            assert_eq!(listen(&mut ctx, d, 1), -1);
            assert_eq!(err(&mut ctx), WSAEOPNOTSUPP);
            assert_eq!(accept(&mut ctx, d, 0, 0), u32::MAX);
            assert_eq!(err(&mut ctx), WSAEOPNOTSUPP);
            let s = socket(&mut ctx, 2, 1, 6);
            assert_eq!(listen(&mut ctx, s, 1), -1);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            // Blocking accept before listen: WSAEINVAL at once (it used to wait forever).
            let start = std::time::Instant::now();
            assert_eq!(accept(&mut ctx, s, 0, 0), u32::MAX);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            // A hang guard only (issue 2569): nothing here closes the socket, so an accept that
            // waited (INFINITE, for a close) would never return at all.
            assert!(start.elapsed() < std::time::Duration::from_secs(60));
            addr(&mut ctx, 7001);
            assert_eq!(bind(&mut ctx, s, ADDR, 16), 0);
            assert_eq!(accept(&mut ctx, s, 0, 0), u32::MAX);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            assert_eq!(listen(&mut ctx, s, 1), 0);
            ctx.memory.write::<u32>(VAL, 1);
            assert_eq!(ioctlsocket(&mut ctx, s, FIONBIO, VAL), 0);
            assert_eq!(accept(&mut ctx, s, 0, 0), u32::MAX);
            assert_eq!(err(&mut ctx), 10035); // WSAEWOULDBLOCK
        },
    );
}

/// Must-fix 3: shutdown on an unconnected (or listening) stream socket is WSAENOTCONN, a `how`
/// past SD_BOTH WSAEINVAL; on a datagram socket it succeeds. A datagram connect sets the peer,
/// which getpeername then gives (WSAEFAULT for a missing or short buffer, *len untouched).
// Wine: dlls/ws2_32/tests/sock.c test_shutdown (10194-10201, 10437-10444), test_getpeername
// (10878-10935); server/sock.c IOCTL_AFD_WINE_SHUTDOWN (how > SD_BOTH: STATUS_INVALID_PARAMETER;
// not connected or connectionless: STATUS_INVALID_CONNECTION), IOCTL_AFD_WINE_GETPEERNAME
#[test]
fn shutdown_and_datagram_peer() {
    in_own_process(
        concat!(module_path!(), "::shutdown_and_datagram_peer"),
        || {
            let mut ctx = null_ctx();
            let s = socket(&mut ctx, 2, 1, 6);
            assert_eq!(shutdown(&mut ctx, s, 1), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(shutdown(&mut ctx, s, 0), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            assert_eq!(shutdown(&mut ctx, s, 3), -1);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            let d = socket(&mut ctx, 2, 2, 17);
            assert_eq!(shutdown(&mut ctx, d, 2), 0);

            let u = socket(&mut ctx, 2, 2, 17);
            ctx.memory.write::<u32>(LEN, 16);
            assert_eq!(getpeername(&mut ctx, u, OUT, LEN), -1);
            assert_eq!(err(&mut ctx), WSAENOTCONN);
            addr(&mut ctx, 139);
            assert_eq!(connect(&mut ctx, u, ADDR, 16), 0);
            assert_eq!(getpeername(&mut ctx, u, 0, 0), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            ctx.memory.write::<u32>(LEN, 0);
            assert_eq!(getpeername(&mut ctx, u, OUT, LEN), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
            assert_eq!(ctx.memory.read::<u32>(LEN), 0);
            ctx.memory.write::<u32>(LEN, 20);
            assert_eq!(getpeername(&mut ctx, u, OUT, LEN), 0);
            assert_eq!(
                ctx.memory.read::<[u8; 16]>(OUT),
                ctx.memory.read::<[u8; 16]>(ADDR)
            );
            assert_eq!(ctx.memory.read::<u32>(LEN), 16);
        },
    );
}

/// Must-fix 4: a second bind is refused before anything changes: getsockname keeps the first
/// address.
// Wine: dlls/ws2_32/tests/sock.c test_bind (a bound socket: WSAEINVAL); server/sock.c
// IOCTL_AFD_BIND (sock->bound: STATUS_INVALID_PARAMETER, the address unchanged)
#[test]
fn second_bind_keeps_the_address() {
    in_own_process(
        concat!(module_path!(), "::second_bind_keeps_the_address"),
        || {
            let mut ctx = null_ctx();
            let s = socket(&mut ctx, 2, 2, 17);
            addr(&mut ctx, 7002);
            assert_eq!(bind(&mut ctx, s, ADDR, 16), 0);
            addr(&mut ctx, 7003);
            assert_eq!(bind(&mut ctx, s, ADDR, 16), -1);
            assert_eq!(err(&mut ctx), WSAEINVAL);
            ctx.memory.write::<u32>(LEN, 16);
            assert_eq!(getsockname(&mut ctx, s, OUT, LEN), 0);
            assert_eq!(ctx.memory.read::<[u8; 2]>(OUT + 2), 7002u16.to_be_bytes());
        },
    );
}

/// getsockopt's 4-byte answer for `name` at `level`, or the error.
fn opt(ctx: &mut Context, s: u32, level: u32, name: u32) -> Result<(u32, u32), u32> {
    ctx.memory.write::<u32>(VAL, 0xdead_beef);
    ctx.memory.write::<u32>(LEN, 4);
    if getsockopt(ctx, s, level, name, VAL, LEN) != 0 {
        return Err(err(ctx));
    }
    Ok((ctx.memory.read::<u32>(VAL), ctx.memory.read::<u32>(LEN)))
}

fn set_opt(ctx: &mut Context, s: u32, level: u32, name: u32, v: u32, len: u32) -> i32 {
    ctx.memory.write::<u32>(VAL, v);
    setsockopt(ctx, s, level, name, VAL, len)
}

/// Must-fix 5: getsockopt answers SO_TYPE, SO_RCVBUF, SO_SNDBUF, SO_MAX_MSG_SIZE, SO_BROADCAST,
/// SO_REUSEADDR, SO_KEEPALIVE, SO_LINGER and TCP_NODELAY with the defaults or the values
/// setsockopt stored, with Wine's lengths.
// Wine: dlls/ws2_32/socket.c getsockopt (SO_MAX_MSG_SIZE: 65507; SO_KEEPALIVE and TCP_NODELAY:
// *optlen 1; SO_BROADCAST/SO_REUSEADDR: *optlen 1 below 4; SO_LINGER on a datagram socket:
// WSAENOPROTOOPT; *optlen <= 0: WSAEFAULT); tests/sock.c test_set_getsockopt (SO_SNDBUF and
// SO_RCVBUF 4096 read back, SO_RCVBUF 0 read back, TCP_NODELAY set with optlen 1 reads 1).
// Defaults: Windows XP's 8192-byte socket buffers (Microsoft KB 214397 / the Winsock
// SO_RCVBUF documentation); Wine reports the host's.
#[test]
fn getsockopt_answers_common_options() {
    in_own_process(
        concat!(module_path!(), "::getsockopt_answers_common_options"),
        || {
            let mut ctx = null_ctx();
            let s = socket(&mut ctx, 2, 1, 6);
            let d = socket(&mut ctx, 2, 2, 17);
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x1008), Ok((1, 4))); // SO_TYPE
            assert_eq!(opt(&mut ctx, d, SOL_SOCKET, 0x1008), Ok((2, 4)));
            assert_eq!(opt(&mut ctx, d, SOL_SOCKET, 0x2003), Ok((65507, 4))); // SO_MAX_MSG_SIZE
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x1002), Ok((8192, 4))); // SO_RCVBUF
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x1001), Ok((8192, 4))); // SO_SNDBUF
            assert_eq!(set_opt(&mut ctx, s, SOL_SOCKET, 0x1001, 4096, 4), 0);
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x1001), Ok((4096, 4)));
            assert_eq!(set_opt(&mut ctx, s, SOL_SOCKET, 0x1002, 0, 4), 0);
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x1002), Ok((0, 4)));
            assert_eq!(opt(&mut ctx, d, SOL_SOCKET, 0x20), Ok((0, 4))); // SO_BROADCAST
            assert_eq!(set_opt(&mut ctx, d, SOL_SOCKET, 0x20, 0xdead_0001, 1), 0);
            assert_eq!(opt(&mut ctx, d, SOL_SOCKET, 0x20), Ok((1, 4)));
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 4), Ok((0, 4))); // SO_REUSEADDR
            assert_eq!(set_opt(&mut ctx, s, SOL_SOCKET, 4, 1, 4), 0);
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 4), Ok((1, 4)));
            // SO_KEEPALIVE and TCP_NODELAY: one byte, *optlen 1.
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 8), Ok((0xdead_be00, 1)));
            assert_eq!(set_opt(&mut ctx, s, IPPROTO_TCP, 1, 1, 1), 0);
            assert_eq!(opt(&mut ctx, s, IPPROTO_TCP, 1), Ok((0xdead_be01, 1)));
            // SO_LINGER: {l_onoff, l_linger}; refused on a datagram socket.
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x80), Ok((0, 4)));
            assert_eq!(set_opt(&mut ctx, s, SOL_SOCKET, 0x80, 0x00bd_0005, 4), 0);
            assert_eq!(opt(&mut ctx, s, SOL_SOCKET, 0x80), Ok((0x00bd_0005, 4)));
            assert_eq!(opt(&mut ctx, d, SOL_SOCKET, 0x80), Err(WSAENOPROTOOPT));
            // *optlen 0: WSAEFAULT.
            ctx.memory.write::<u32>(LEN, 0);
            assert_eq!(getsockopt(&mut ctx, s, SOL_SOCKET, 0x1008, VAL, LEN), -1);
            assert_eq!(err(&mut ctx), WSAEFAULT);
        },
    );
}

fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("deadlocked");
        std::process::exit(3);
    });
}

/// Runs `blocked` on the main thread while a second guest thread (sharing its memory) closes `s`
/// after 300 ms (harness: kernel32/tests_pulse_event.rs).
fn close_from_another_thread(ctx: &mut Context, s: u32, blocked: impl FnOnce(&mut Context)) {
    watchdog(30);
    ctx.thread_id = 1;
    crate::gil::first_thread();
    let mem = ctx.memory.unsafe_clone();
    let ticket = crate::gil::thread_created();
    let t = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, move || {
            let mut worker = context();
            worker.memory = mem;
            worker.thread_id = 2;
            crate::gil::blocking(|| std::thread::sleep(std::time::Duration::from_millis(300)));
            assert_eq!(closesocket(&mut worker, s), 0);
        })
    });
    blocked(ctx);
    crate::gil::blocking(|| t.join().unwrap());
}

/// Must-fix 6: a blocking recv ended by another thread's closesocket fails with
/// WSA_OPERATION_ABORTED.
// Wine: server/sock.c sock_close_handle (the socket's asyncs cancelled: STATUS_CANCELLED),
// dlls/ws2_32/socket.c status table (STATUS_CANCELLED: ERROR_OPERATION_ABORTED)
#[test]
fn close_wakes_blocking_recv() {
    in_own_process(
        concat!(module_path!(), "::close_wakes_blocking_recv"),
        || {
            let mut ctx = null_ctx();
            let s = socket(&mut ctx, 2, 2, 17);
            close_from_another_thread(&mut ctx, s, |ctx| {
                assert_eq!(recv(ctx, s, 0x3100, 4, 0), -1);
                assert_eq!(err(ctx), WSA_OPERATION_ABORTED);
            });
        },
    );
}

/// Must-fix 6: a blocking accept on a listening socket ended by closesocket:
/// WSA_OPERATION_ABORTED.
// Wine: server/sock.c sock_close_handle (accept_q cancelled: STATUS_CANCELLED)
#[test]
fn close_wakes_blocking_accept() {
    in_own_process(
        concat!(module_path!(), "::close_wakes_blocking_accept"),
        || {
            let mut ctx = null_ctx();
            let s = socket(&mut ctx, 2, 1, 6);
            addr(&mut ctx, 7004);
            assert_eq!(bind(&mut ctx, s, ADDR, 16), 0);
            assert_eq!(listen(&mut ctx, s, 1), 0);
            close_from_another_thread(&mut ctx, s, |ctx| {
                assert_eq!(accept(ctx, s, 0, 0), u32::MAX);
                assert_eq!(err(ctx), WSA_OPERATION_ABORTED);
            });
        },
    );
}

/// Must-fix 6: select with no timeout, the socket in the read set closed by another thread:
/// 1, the closed socket readable.
// Wine: dlls/ws2_32/tests/sock.c test_select (SelectCloseThread, 5016-5025: the closed socket
// is readable)
#[test]
fn close_wakes_select() {
    in_own_process(concat!(module_path!(), "::close_wakes_select"), || {
        let mut ctx = null_ctx();
        let s = socket(&mut ctx, 2, 2, 17);
        let rd = 0x5000u32;
        ctx.memory.write::<[u32; 2]>(rd, [1, s]);
        close_from_another_thread(&mut ctx, s, |ctx| {
            assert_eq!(select(ctx, 0, rd, 0, 0, 0), 1);
            assert_eq!(ctx.memory.read::<[u32; 2]>(rd), [1, s]);
        });
    });
}

/// Must-fix 6: WSAGetOverlappedResult(fWait) on a pending overlapped WSARecv, with and without
/// hEvent: closesocket completes it with STATUS_CANCELLED, the wait ends, FALSE with
/// WSA_OPERATION_ABORTED.
// Wine: dlls/ws2_32/socket.c WSAGetOverlappedResult (fWait: WaitForSingleObject on hEvent or the
// socket, then NtStatusToWSAError(Internal)); server/sock.c sock_close_handle
fn close_wakes_overlapped_wait(with_event: bool) {
    let mut ctx = null_ctx();
    ctx.memory.write::<[u32; 2]>(BUF, [4, 0x3100]);
    let s = socket(&mut ctx, 2, 2, 17);
    let ev = if with_event {
        crate::kernel32::CreateEventW(
            &mut ctx,
            crate::Ptr::new(0),
            true,
            false,
            crate::Ptr::new(0),
        )
        .to_raw()
    } else {
        0
    };
    ctx.memory.write::<[u32; 5]>(OV, [0, 0, 0, 0, ev]);
    assert_eq!(
        ws2_32::WSARecv(&mut ctx, s, BUF, 1, COUNT, FLAGS, OV, 0),
        -1
    );
    assert_eq!(err(&mut ctx), WSA_IO_PENDING);
    close_from_another_thread(&mut ctx, s, |ctx| {
        assert!(!ws2_32::WSAGetOverlappedResult(
            ctx, s, OV, COUNT, true, FLAGS
        ));
        assert_eq!(err(ctx), WSA_OPERATION_ABORTED);
        assert_eq!(ctx.memory.read::<u32>(OV), STATUS_CANCELLED);
    });
    if with_event {
        assert_ne!(
            crate::kernel32::WaitForSingleObject(&mut ctx, HANDLE::from_raw(ev), 0),
            0x102
        );
    }
}

#[test]
fn close_wakes_overlapped_wait_on_event() {
    in_own_process(
        concat!(module_path!(), "::close_wakes_overlapped_wait_on_event"),
        || close_wakes_overlapped_wait(true),
    );
}

#[test]
fn close_wakes_overlapped_wait_on_socket() {
    in_own_process(
        concat!(module_path!(), "::close_wakes_overlapped_wait_on_socket"),
        || close_wakes_overlapped_wait(false),
    );
}
