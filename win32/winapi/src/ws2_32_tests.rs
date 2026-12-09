// Winsock (ws2_32 and wsock32) as a program meets it after winapi refuses WSAStartup: Wine's
// "never started" state. Every expected value was recorded under Wine 12.0-rc1 (builtin ws2_32
// and wsock32, 32-bit) by deusex-web tools/wineprobe/ws2_32_nostartup.c; its output,
// tools/wineprobe/ws2_32_nostartup.wine.txt, is quoted beside each check. Nothing here creates
// a socket or reaches a network.
// provenance: clean tools/wineprobe/ws2_32_nostartup.c (Wine 12 run outputs)

use crate::test_util::context;
use crate::{ws2_32 as ws2, wsock32 as ws1};
use runtime::Context;

const SENTINEL: i32 = 0xdeadbeef_u32 as i32;
const WSAEFAULT: i32 = 10014;
const WSAEINVAL: i32 = 10022;
const WSAENOTSOCK: i32 = 10038;
const WSANOTINITIALISED: i32 = 10093;
const INVALID_SOCKET: u32 = !0;
/// The probe's socket that isn't one.
const BOGUS: u32 = 0x7ff0;

/// Run `f` after WSASetLastError(0xdeadbeef), as the probe's CALL does: (result, error).
fn call<R>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> R) -> (R, i32) {
    ws2::WSASetLastError(ctx, SENTINEL);
    let r = f(ctx);
    let e = ws2::WSAGetLastError(ctx);
    (r, e)
}

fn put_str(ctx: &mut Context, at: u32, s: &[u8]) {
    ctx.memory[at..][..s.len()].copy_from_slice(s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

/// "WSASetLastError(1234): WSAGetLastError 1234 GetLastError 1234",
/// "SetLastError(4321): WSAGetLastError 4321".
#[test]
fn last_error_is_the_threads() {
    let mut ctx = context();
    ws2::WSASetLastError(&mut ctx, 1234);
    assert_eq!(ws2::WSAGetLastError(&mut ctx), 1234);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1234);
    assert_eq!(ws1::WSAGetLastError(&mut ctx), 1234);
    crate::kernel32::SetLastError(&mut ctx, 4321);
    assert_eq!(ws2::WSAGetLastError(&mut ctx), 4321);
    assert_eq!(ws1::ordinal111(&mut ctx), 4321);
    ws2::ordinal112(&mut ctx, 77);
    assert_eq!(ws2::ordinal111(&mut ctx), 77);
}

/// "WSACleanup: ret -1 err 10093", "socket stream/dgram/bad af: ret -1 err 10093".
#[test]
fn never_started() {
    let mut ctx = context();
    assert_eq!(call(&mut ctx, ws2::WSACleanup), (-1, WSANOTINITIALISED));
    assert_eq!(call(&mut ctx, ws1::WSACleanup), (-1, WSANOTINITIALISED));
    assert_eq!(call(&mut ctx, ws2::ordinal116), (-1, WSANOTINITIALISED));
    for (af, ty, proto) in [(2, 1, 0), (2, 2, 17), (12345, 1, 0)] {
        assert_eq!(
            call(&mut ctx, |c| ws2::socket(c, af, ty, proto)),
            (-1, WSANOTINITIALISED)
        );
        assert_eq!(
            call(&mut ctx, |c| ws1::socket(c, af, ty, proto)),
            (INVALID_SOCKET, WSANOTINITIALISED)
        );
    }
}

/// "<invalid|bogus> closesocket: ret -1 err 10093" (WSANOTINITIALISED before the socket).
#[test]
fn closesocket_never_started() {
    let mut ctx = context();
    for s in [INVALID_SOCKET, BOGUS] {
        assert_eq!(
            call(&mut ctx, |c| ws2::closesocket(c, s)),
            (-1, WSANOTINITIALISED)
        );
        assert_eq!(
            call(&mut ctx, |c| ws1::closesocket(c, s)),
            (-1, WSANOTINITIALISED)
        );
    }
}

/// A sockaddr_in for 127.0.0.1:7777 at `at`.
fn sockaddr(ctx: &mut Context, at: u32) {
    ctx.memory[at..][..16].fill(0);
    ctx.memory.write::<u16>(at, 2);
    ctx.memory.write::<u16>(at + 2, 7777u16.swap_bytes());
    ctx.memory
        .write::<u32>(at + 4, u32::from_le_bytes([127, 0, 0, 1]));
}

const ADDR: u32 = 0x2000;
const LEN: u32 = 0x2020;
const BUF: u32 = 0x2040;
const OPT: u32 = 0x2060;
const SET: u32 = 0x2080;

/// Every call on a socket, for INVALID_SOCKET and a value that isn't a handle: "ret -1 err
/// 10038", with the out-parameters as the probe found them ("accept len 16", "getsockname len
/// 16 family ffffcccc", "getsockopt opt 0x5555 len 4", "ioctlsocket FIONREAD arg 0x5555",
/// "WSAIoctl got 0x5555", "select read count 1").
fn not_sockets(ctx: &mut Context, s: u32, ws1_too: bool) {
    let e = WSAENOTSOCK;
    sockaddr(ctx, ADDR);
    assert_eq!(call(ctx, |c| ws2::bind(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::ordinal2(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::connect(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::listen(c, s, 5)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::ordinal13(c, s, 5)), (-1, e));
    ctx.memory.write::<u32>(LEN, 16);
    assert_eq!(call(ctx, |c| ws2::accept(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::ordinal1(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(ctx.memory.read::<u32>(LEN), 16);
    put_str(ctx, BUF, b"abc");
    assert_eq!(call(ctx, |c| ws2::send(c, s, BUF, 3, 0)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::recv(c, s, BUF, 16, 0)), (-1, e));
    assert_eq!(
        call(ctx, |c| ws2::sendto(c, s, BUF, 3, 0, ADDR, 16)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws2::ordinal20(c, s, BUF, 3, 0, ADDR, 16)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws2::recvfrom(c, s, BUF, 16, 0, ADDR, LEN)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws2::ordinal17(c, s, BUF, 16, 0, ADDR, LEN)),
        (-1, e)
    );
    assert_eq!(ctx.memory.read::<u32>(LEN), 16);
    ctx.memory[ADDR..][..16].fill(0xcc);
    assert_eq!(call(ctx, |c| ws2::getsockname(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::ordinal6(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(ctx.memory.read::<u16>(ADDR), 0xcccc);
    assert_eq!(ctx.memory.read::<u32>(LEN), 16);
    assert_eq!(call(ctx, |c| ws2::getpeername(c, s, ADDR, LEN)), (-1, e));
    ctx.memory.write::<u32>(OPT, 0x5555);
    ctx.memory.write::<u32>(LEN, 4);
    assert_eq!(
        call(ctx, |c| ws2::getsockopt(c, s, 0xffff, 0x1008, OPT, LEN)),
        (-1, e)
    );
    assert_eq!(
        (ctx.memory.read::<u32>(OPT), ctx.memory.read::<u32>(LEN)),
        (0x5555, 4)
    );
    ctx.memory.write::<u32>(OPT, 1);
    assert_eq!(
        call(ctx, |c| ws2::setsockopt(c, s, 0xffff, 4, OPT, 4)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws2::ordinal21(c, s, 0xffff, 0x20, OPT, 4)),
        (-1, e)
    );
    const FIONBIO: i32 = 0x8004667e_u32 as i32;
    const FIONREAD: i32 = 0x4004667f;
    assert_eq!(call(ctx, |c| ws2::ioctlsocket(c, s, FIONBIO, OPT)), (-1, e));
    ctx.memory.write::<u32>(OPT, 0x5555);
    assert_eq!(call(ctx, |c| ws2::ordinal10(c, s, FIONREAD, OPT)), (-1, e));
    assert_eq!(ctx.memory.read::<u32>(OPT), 0x5555);
    assert_eq!(call(ctx, |c| ws2::shutdown(c, s, 2)), (-1, e));
    ctx.memory.write::<u32>(LEN, 0x5555);
    ctx.memory.write::<u32>(OPT, 1);
    assert_eq!(
        call(ctx, |c| ws2::WSAIoctl(
            c,
            s,
            FIONBIO as u32,
            OPT,
            4,
            0,
            0,
            LEN,
            0,
            0
        )),
        (-1, e)
    );
    assert_eq!(ctx.memory.read::<u32>(LEN), 0x5555);
    ctx.memory.write::<[u32; 2]>(SET, [1, s]);
    assert_eq!(call(ctx, |c| ws2::select(c, 0, SET, 0, 0, 0)), (-1, e));
    assert_eq!(ctx.memory.read::<u32>(SET), 1);
    assert_eq!(call(ctx, |c| ws2::select(c, 0, 0, SET, 0, 0)), (-1, e));
    assert_eq!(call(ctx, |c| ws2::select(c, 0, 0, 0, SET, 0)), (-1, e));
    assert_eq!(
        call(ctx, |c| ws2::WSAAsyncSelect(c, s, 0, 0x401, 1)),
        (-1, e)
    );
    if !ws1_too {
        return;
    }
    // wsock32: the same calls by name and by ordinal; getsockopt and setsockopt are its own
    // (WS1_*): "wsock32 getsockopt/setsockopt invalid/bogus: ret -1 err 10038".
    sockaddr(ctx, ADDR);
    assert_eq!(call(ctx, |c| ws1::bind(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal2(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::connect(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal4(c, s, ADDR, 16)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::listen(c, s, 5)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal13(c, s, 5)), (-1, e));
    ctx.memory.write::<u32>(LEN, 16);
    assert_eq!(
        call(ctx, |c| ws1::accept(c, s, ADDR, LEN)),
        (INVALID_SOCKET, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ordinal1(c, s, ADDR, LEN)),
        (INVALID_SOCKET, e)
    );
    assert_eq!(call(ctx, |c| ws1::send(c, s, BUF, 3, 0)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal19(c, s, BUF, 3, 0)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::recv(c, s, BUF, 16, 0)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal16(c, s, BUF, 16, 0)), (-1, e));
    assert_eq!(
        call(ctx, |c| ws1::sendto(c, s, BUF, 3, 0, ADDR, 16)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ordinal20(c, s, BUF, 3, 0, ADDR, 16)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::recvfrom(c, s, BUF, 16, 0, ADDR, LEN)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ordinal17(c, s, BUF, 16, 0, ADDR, LEN)),
        (-1, e)
    );
    assert_eq!(ctx.memory.read::<u32>(LEN), 16);
    ctx.memory[ADDR..][..16].fill(0xcc);
    assert_eq!(call(ctx, |c| ws1::getsockname(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal6(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(ctx.memory.read::<u16>(ADDR), 0xcccc);
    assert_eq!(call(ctx, |c| ws1::getpeername(c, s, ADDR, LEN)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal5(c, s, ADDR, LEN)), (-1, e));
    ctx.memory.write::<u32>(OPT, 0x5555);
    ctx.memory.write::<u32>(LEN, 4);
    assert_eq!(
        call(ctx, |c| ws1::getsockopt(c, s, 0xffff, 0x1008, OPT, LEN)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ordinal7(c, s, 0xffff, 0x1008, OPT, LEN)),
        (-1, e)
    );
    assert_eq!(ctx.memory.read::<u32>(OPT), 0x5555);
    ctx.memory.write::<u32>(OPT, 1);
    assert_eq!(
        call(ctx, |c| ws1::setsockopt(c, s, 0xffff, 4, OPT, 4)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ordinal21(c, s, 0xffff, 0x20, OPT, 4)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ioctlsocket(c, s, FIONBIO as u32, OPT)),
        (-1, e)
    );
    assert_eq!(
        call(ctx, |c| ws1::ordinal12(c, s, FIONREAD as u32, OPT)),
        (-1, e)
    );
    assert_eq!(call(ctx, |c| ws1::shutdown(c, s, 2)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal22(c, s, 2)), (-1, e));
    ctx.memory.write::<[u32; 2]>(SET, [1, s]);
    assert_eq!(call(ctx, |c| ws1::select(c, 0, SET, 0, 0, 0)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::ordinal18(c, s, 0, SET, 0, 0)), (-1, e));
    // "WSAAsyncSelect invalid/bogus/bogus mask 0: ret -1 err 10038".
    assert_eq!(
        call(ctx, |c| ws1::WSAAsyncSelect(c, s, 0, 0x401, 1)),
        (-1, e)
    );
    assert_eq!(call(ctx, |c| ws1::ordinal101(c, s, 0, 0x401, 3)), (-1, e));
    assert_eq!(call(ctx, |c| ws1::WSAAsyncSelect(c, s, 0, 0, 0)), (-1, e));
}

#[test]
fn invalid_socket_is_not_a_socket() {
    let mut ctx = context();
    not_sockets(&mut ctx, INVALID_SOCKET, true);
}

#[test]
fn bogus_socket_is_not_a_socket() {
    let mut ctx = context();
    not_sockets(&mut ctx, BOGUS, true);
}

/// "select null sets: ret -1 err 10022", "select empty sets: ret -1 err 10022".
#[test]
fn select_without_sockets() {
    let mut ctx = context();
    assert_eq!(
        call(&mut ctx, |c| ws2::select(c, 0, 0, 0, 0, 0)),
        (-1, WSAEINVAL)
    );
    ctx.memory.write::<u32>(SET, 0);
    assert_eq!(
        call(&mut ctx, |c| ws2::select(c, 0, SET, SET, SET, 0)),
        (-1, WSAEINVAL)
    );
    assert_eq!(
        call(&mut ctx, |c| ws1::select(c, 0, SET, 0, 0, 0)),
        (-1, WSAEINVAL)
    );
}

/// "gethostbyname localhost: ret 0 err 10093", "gethostbyname NULL: ret 0 err 10093".
#[test]
fn gethostbyname_never_started() {
    let mut ctx = context();
    put_str(&mut ctx, BUF, b"localhost");
    assert_eq!(
        call(&mut ctx, |c| ws2::gethostbyname(c, BUF)),
        (0, WSANOTINITIALISED)
    );
    assert_eq!(
        call(&mut ctx, |c| ws2::gethostbyname(c, 0)),
        (0, WSANOTINITIALISED)
    );
    assert_eq!(
        call(&mut ctx, |c| ws2::ordinal52(c, BUF)),
        (0, WSANOTINITIALISED)
    );
    assert_eq!(
        call(&mut ctx, |c| ws1::gethostbyname(c, BUF)),
        (0, WSANOTINITIALISED)
    );
    assert_eq!(
        call(&mut ctx, |c| ws1::ordinal52(c, 0)),
        (0, WSANOTINITIALISED)
    );
}

/// "gethostname NULL: ret -1 err 10014", "gethostname len 1: ret -1 err 10014" with "buf
/// deadbeef", "gethostname 64: ret 0 err -559038737 nonempty 1". (The name itself is the
/// machine's under Wine; ours is "localhost", registered as faked.)
#[test]
fn gethostname_arguments() {
    let mut ctx = context();
    type F = fn(&mut Context, u32, i32) -> i32;
    for f in [
        ws2::gethostname as F,
        ws2::ordinal57,
        ws1::gethostname,
        ws1::ordinal57,
    ] {
        assert_eq!(call(&mut ctx, |c| f(c, 0, 256)), (-1, WSAEFAULT));
        put_str(&mut ctx, BUF, b"deadbeef");
        assert_eq!(call(&mut ctx, |c| f(c, BUF, 1)), (-1, WSAEFAULT));
        assert_eq!(ctx.memory.read_str(BUF), "deadbeef");
        assert_eq!(call(&mut ctx, |c| f(c, BUF, 64)), (0, SENTINEL));
        assert_ne!(ctx.memory.read::<u8>(BUF), 0);
    }
}

/// The probe's inet_addr inputs (tools/wineprobe/ws2_32_nostartup.c `addrs`) and Wine's
/// results ("inet_addr(i) = ... err -559038737": the last error is left alone). Most inputs
/// come from Wine's test_inet_addr table, in its order (values re-recorded under Wine 12).
// provenance: wine-data dlls/ws2_32/tests/protocol.c test_inet_addr (LGPL-2.1-or-later)
const INET_ADDR: &[(&[u8], u32)] = &[
    (b"1.2.3.4", 0x04030201),
    (b"1 2 3 4", 0x01000000),
    (b"1.2.3. 4", 0xffffffff),
    (b"1.2.3 .4", 0x03000201),
    (b"3.4.5.6.7", 0xffffffff),
    (b" 3.4.5.6", 0xffffffff),
    (b"3.4.5.6 ", 0x06050403),
    (b"1.2.3", 0x03000201),
    (b".1.2.3", 0xffffffff),
    (b"0.0.0.0", 0x00000000),
    (b"", 0xffffffff),
    (b" ", 0x00000000),
    (b"\t", 0xffffffff),
    (b"0xa1a2b3b4 ", 0xb4b3a2a1),
    (b"127.127.127.255", 0xff7f7f7f),
    (b"127.127.127.256", 0xffffffff),
    (b"127.0.0.1:80", 0xffffffff),
    (b"a", 0xffffffff),
    (b"1.2.3.0xaA", 0xaa030201),
    (b"1.1.1.0x", 0xffffffff),
    (b"1.2.3.010", 0x08030201),
    (b"1.2.3.08", 0xffffffff),
    (b"1.1.1.-2", 0xffffffff),
    (b"1.1.1.+2", 0xffffffff),
    (b"1", 0x01000000),
    (b"1.2", 0x02000001),
    (b"203569230", 0x4e38220c),
    (b"0x00010203", 0x03020100),
    (b"017700000001", 0x0100007f),
    (b"0777", 0xff010000),
    (b"4294967295", 0xffffffff),
    (b"4294967296", 0xffffffff),
    (b"1.16777215", 0xffffff01),
    (b"1.16777216", 0xffffffff),
    (b"1.2.65535", 0xffff0201),
    (b"1.2.65536", 0xffffffff),
    (b"255.255.255.255", 0xffffffff),
    (b"::1", 0xffffffff),
    (b"1.2.3.4\n", 0x04030201),
    (b"1.2.3.4\x0b", 0x04030201),
    (b"1.2.3.4x", 0xffffffff),
];

#[test]
fn inet_addr_parses_as_wine() {
    let mut ctx = context();
    // "inet_addr NULL: ret -1 err 10014".
    assert_eq!(
        call(&mut ctx, |c| ws2::inet_addr(c, 0)),
        (0xffffffff, WSAEFAULT)
    );
    for &(text, want) in INET_ADDR {
        put_str(&mut ctx, BUF, text);
        let what = String::from_utf8_lossy(text);
        assert_eq!(
            call(&mut ctx, |c| ws2::inet_addr(c, BUF)),
            (want, SENTINEL),
            "{what:?}"
        );
        assert_eq!(ws2::ordinal11(&mut ctx, BUF), want, "{what:?}");
        assert_eq!(ws1::inet_addr(&mut ctx, BUF), want, "{what:?}");
        assert_eq!(ws1::ordinal10(&mut ctx, BUF), want, "{what:?}");
    }
}

/// "inet_ntoa(04030201) = 1.2.3.4" and the rest of the probe's.
#[test]
fn inet_ntoa_as_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::inet_ntoa_as_wine"),
        inet_ntoa_cases,
    );
}

fn inet_ntoa_cases() {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    for (addr, want) in [
        (0x04030201, "1.2.3.4"),
        (0, "0.0.0.0"),
        (0xffffffff, "255.255.255.255"),
        (0x0100007f, "127.0.0.1"),
        (0x0a0b0c0d, "13.12.11.10"),
    ] {
        let p = ws2::inet_ntoa(&mut ctx, addr);
        assert_eq!(ctx.memory.read_str(p), want);
        let p = ws2::ordinal12(&mut ctx, addr);
        assert_eq!(ctx.memory.read_str(p), want);
        let p = ws1::inet_ntoa(&mut ctx, addr);
        assert_eq!(ctx.memory.read_str(p), want);
        let p = ws1::ordinal11(&mut ctx, addr);
        assert_eq!(ctx.memory.read_str(p), want);
    }
}

/// "htons(0x1234) = 0x3412 ntohs(0x1234) = 0x3412 htons(0x12345678) = 0x7856",
/// "htonl(0x12345678) = 0x78563412 ntohl(0x12345678) = 0x78563412".
#[test]
fn byte_order_as_wine() {
    let mut ctx = context();
    type F = fn(&mut Context, u32) -> u32;
    for f in [ws2::htons as F, ws2::ntohs, ws2::ordinal9, ws2::ordinal15] {
        assert_eq!(f(&mut ctx, 0x1234), 0x3412);
        assert_eq!(f(&mut ctx, 0x12345678), 0x7856);
    }
    for f in [ws1::htons as F, ws1::ntohs, ws1::ordinal9, ws1::ordinal15] {
        assert_eq!(f(&mut ctx, 0x1234), 0x3412);
        assert_eq!(f(&mut ctx, 0x12345678), 0x7856);
    }
    for f in [
        ws2::htonl as F,
        ws2::ntohl,
        ws1::htonl,
        ws1::ntohl,
        ws1::ordinal8,
        ws1::ordinal14,
    ] {
        assert_eq!(f(&mut ctx, 0x12345678), 0x78563412);
    }
}

/// "__WSAFDIsSet: in 1 past count 0 first 1 empty 0" (set {2, [7, 9, 11]}).
#[test]
fn fd_isset_as_wine() {
    let mut ctx = context();
    type F = fn(&mut Context, u32, u32) -> i32;
    for f in [
        ws2::__WSAFDIsSet as F,
        ws2::ordinal151,
        ws1::__WSAFDIsSet,
        ws1::ordinal151,
    ] {
        ctx.memory.write::<[u32; 4]>(SET, [2, 7, 9, 11]);
        assert_eq!(f(&mut ctx, 9, SET), 1);
        assert_eq!(f(&mut ctx, 11, SET), 0);
        assert_eq!(f(&mut ctx, 7, SET), 1);
        ctx.memory.write::<u32>(SET, 0);
        assert_eq!(f(&mut ctx, 7, SET), 0);
    }
}

/// __WSAFDIsSet of an fd_set at the top of the address space: the entries past 4 GB aren't
/// read (no overflow). (A robustness check of ours, no Wine value.)
#[test]
fn fd_isset_at_edges() {
    let mut ctx = context();
    let _ = ws2::__WSAFDIsSet(&mut ctx, 9, u32::MAX - 3);
}

/// WSAStartup is refused whatever the version: winapi's registered divergence (Wine succeeds:
/// "WSAStartup(1.1): 0 ..."), so no Wine value applies; this pins the refusal.
#[test]
fn startup_refused() {
    let mut ctx = context();
    assert_eq!(ws2::WSAStartup(&mut ctx, 0x202, 0x2000), 10091);
    assert_eq!(ws2::ordinal115(&mut ctx, 0x101, 0), 10091);
    assert_eq!(ws1::WSAStartup(&mut ctx, 0x101, 0x2000), 10091);
    assert_eq!(ws1::ordinal115(&mut ctx, 0x101, 0x2000), 10091);
}

/// WSAAsyncGetHostByName in a fresh process (its handles count per process from Wine's 0xdead):
/// "WSAAsyncGetHostByName 0: handle 0xdeae err -559038737", "reply wparam 0xdeae buflen 0
/// error 10093", the second "0xdeaf"; "WSACancelAsyncRequest(that handle): ret 0 err
/// -559038737", "WSACancelAsyncRequest 0 / 0x1234: ret 0 err -559038737".
#[test]
fn async_gethostbyname_never_started() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::async_gethostbyname_never_started"),
        || {
            let mut ctx = context();
            put_str(&mut ctx, BUF, b"localhost");
            put_str(&mut ctx, BUF + 0x20, b"");
            const HOSTBUF: u32 = 0x3000;
            ctx.memory[HOSTBUF..][..64].fill(0xcc);
            let (h, e) = call(&mut ctx, |c| {
                ws1::WSAAsyncGetHostByName(c, 0x1234, 0x402, BUF, HOSTBUF, 1024)
            });
            assert_eq!((h, e), (0xdeae, SENTINEL));
            assert_eq!(
                crate::user32::take_input_message(&mut ctx),
                Some((0x402, 0xdeae, 10093 << 16))
            );
            assert_eq!(
                call(&mut ctx, |c| ws1::WSACancelAsyncRequest(c, h)),
                (0, SENTINEL)
            );
            let (h, e) = call(&mut ctx, |c| {
                ws1::ordinal103(c, 0x1234, 0x402, BUF + 0x20, HOSTBUF, 1024)
            });
            assert_eq!((h, e), (0xdeaf, SENTINEL));
            assert_eq!(
                crate::user32::take_input_message(&mut ctx),
                Some((0x402, 0xdeaf, 10093 << 16))
            );
            assert_eq!(ctx.memory.read::<u8>(HOSTBUF), 0xcc);
            assert_eq!(call(&mut ctx, |c| ws1::ordinal108(c, h)), (0, SENTINEL));
            assert_eq!(
                call(&mut ctx, |c| ws2::WSACancelAsyncRequest(c, 0)),
                (0, SENTINEL)
            );
            assert_eq!(
                call(&mut ctx, |c| ws1::WSACancelAsyncRequest(c, 0x1234)),
                (0, SENTINEL)
            );
            let (h, _) = call(&mut ctx, |c| {
                ws2::WSAAsyncGetHostByName(c, 0x1234, 0x402, BUF, HOSTBUF, 1024)
            });
            assert_eq!(h, 0xdeb0);
        },
    );
}

/// gethostname past the end of guest memory fails instead of slicing past it (bad_pointer's
/// ERROR_NOACCESS, 998); a negative length is WSAEFAULT, buffer untouched. (From main's
/// edge test, kept beside the Wine-probe checks.)
#[test]
fn gethostname_bad_buffers() {
    let mut ctx = context();
    ctx.memory.write::<[u8; 9]>(0x2000, *b"deadbeef\0");
    for (name, len) in [(0, 64), (0x2000, 9), (0x2000, -1), (0x2000, i32::MIN)] {
        crate::kernel32::set_last_error(0);
        assert_eq!(ws2::gethostname(&mut ctx, name, len), -1, "{name:#x} {len}");
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10014);
    }
    assert_eq!(ctx.memory.read::<[u8; 9]>(0x2000), *b"deadbeef\0");
    let end = ctx.memory.bytes.len() as u32;
    assert_eq!(ws2::gethostname(&mut ctx, end - 4, 64), -1);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 998);
    assert_eq!(ws2::gethostname(&mut ctx, 0x2000, 10), 0);
    assert_eq!(ctx.memory.read::<[u8; 10]>(0x2000), *b"localhost\0");
}
