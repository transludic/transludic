//! kernel32/testdata/sock_life.wine.txt and its 64-bit twin (the same rows), replayed: the
//! probe's calls in its order.

use super::tests_net_replay::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::{HANDLE, Ptr, kernel32, ws2_32};

const INVALID: u32 = !0;
const BOGUS: u32 = 0x7ff0;
const INFO: u32 = 0x20700;

fn event(p: &mut Probe) -> u32 {
    kernel32::CreateEventA(&mut p.ctx, Ptr::new(0), true, false, Ptr::new(0)).to_raw()
}

fn close_handle(p: &mut Probe, h: u32) -> i32 {
    i32::from(kernel32::CloseHandle(&mut p.ctx, HANDLE::from_raw(h)))
}

fn kinds(p: &mut Probe) {
    const KINDS: [(i32, i32, i32); 26] = [
        (2, 1, 0),
        (2, 1, 6),
        (2, 2, 0),
        (2, 2, 17),
        (2, 0, 0),
        (2, 0, 6),
        (2, 0, 17),
        (0, 1, 6),
        (0, 2, 17),
        (0, 0, 6),
        (2, 1, 17),
        (2, 2, 6),
        (2, 3, 0),
        (2, 3, 255),
        (2, 3, 1),
        (23, 1, 6),
        (23, 2, 17),
        (6, 1, 0),
        (6, 2, 1000),
        (1, 1, 0),
        (100, 1, 0),
        (2, 4, 0),
        (2, 5, 0),
        (2, 1, 1),
        (2, 1, 256),
        (-1, -1, -1),
    ];
    for (af, ty, protocol) in KINDS {
        let s = p.socket_row(&format!("socket({af},{ty},{protocol})"), |c| {
            ws2_32::socket(c, af, ty, protocol)
        });
        if s != INVALID {
            // SO_PROTOCOL_INFOA's address family, socket type and protocol.
            wr(&mut p.ctx, LEN, &372u32.to_le_bytes());
            fill(&mut p.ctx, INFO, 372, 0);
            if ws2_32::getsockopt(&mut p.ctx, s, SOL_SOCKET, 0x2004, INFO, LEN) == 0 {
                let (af, ty, protocol) = (p.word(INFO + 76), p.word(INFO + 88), p.word(INFO + 92));
                let row = p.rows.pop().unwrap_or_default();
                p.push(format!("{row} info af {af} type {ty} proto {protocol}"));
            }
            p.close(s);
        }
    }
}

fn handle_flags(p: &mut Probe, name: &str, s: u32) {
    fill(&mut p.ctx, OPT, 4, 0xcc);
    let (r, e) = p.call(|c| i32::from(kernel32::GetHandleInformation(c, s, OPT)));
    let flags = u32::from_le_bytes(rd(&p.ctx, OPT, 4).try_into().unwrap());
    p.push(format!("{name}: ret {r} err {e} flags {flags:08x}"));
}

fn handles(p: &mut Probe) {
    let s = p.tcp();
    handle_flags(p, "GetHandleInformation socket()", s);
    p.row("GetFileType socket", |c| kernel32::GetFileType(c, s) as i32);
    p.close(s);
    for (name, info, flags) in [
        (
            "WSASocketA flags 0",
            "GetHandleInformation WSASocket flags 0",
            0,
        ),
        (
            "WSASocketA flags OVERLAPPED|NO_HANDLE_INHERIT",
            "GetHandleInformation WSASocket NO_HANDLE_INHERIT",
            0x81,
        ),
        ("WSASocketA flags 0x100", "", 0x100),
    ] {
        let s = p.socket_row(name, |c| ws2_32::WSASocketA(c, 2, 1, 6, 0, 0, flags));
        if !info.is_empty() {
            handle_flags(p, info, s);
        }
        p.close(s);
    }

    let (c, a) = p.pair();
    p.nonblock(a, 1);
    p.row("CloseHandle connected socket", |x| {
        i32::from(kernel32::CloseHandle(x, HANDLE::from_raw(c)))
    });
    let ab = p.data(b"ab");
    p.row("send after CloseHandle", |x| ws2_32::send(x, c, ab, 2, 0));
    p.row("closesocket after CloseHandle", |x| {
        ws2_32::closesocket(x, c)
    });
    let r = p.wait_read(a, GUARD);
    p.push(format!("peer after CloseHandle: readable {r}"));
    p.recv_row("peer recv after CloseHandle", a, 4, 0, 4);
    p.close(a);

    let (c, a) = p.pair();
    p.row("DuplicateHandle socket", |x| {
        i32::from(kernel32::DuplicateHandle(x, !0, c, !0, OPT, 0, false, 2))
    });
    let dup = u32::from_le_bytes(rd(&p.ctx, OPT, 4).try_into().unwrap());
    p.nonblock(a, 1);
    p.row("closesocket the original", |x| ws2_32::closesocket(x, c));
    let ab = p.data(b"ab");
    p.row("send on the duplicate", |x| ws2_32::send(x, dup, ab, 2, 0));
    let r = p.wait_read(a, GUARD);
    p.push(format!("peer after duplicate send: readable {r}"));
    p.recv_row("peer recv after duplicate send", a, 4, 0, 4);
    p.row("closesocket the duplicate", |x| ws2_32::closesocket(x, dup));
    p.close(a);
    let s = p.tcp();
    let me = kernel32::GetCurrentProcessId(&mut p.ctx);
    let r = p.row("WSADuplicateSocketA own process", |c| {
        ws2_32::WSADuplicateSocketA(c, s, me, INFO)
    });
    if r == 0 {
        let dup = p.socket_row("WSASocketA from the protocol info", |c| {
            ws2_32::WSASocketA(c, -1, -1, -1, INFO, 0, 0)
        });
        if dup != INVALID {
            p.close(dup);
        }
    }
    p.row("WSADuplicateSocketA process 0", |c| {
        ws2_32::WSADuplicateSocketA(c, s, 0, INFO)
    });
    p.row("WSADuplicateSocketA bad socket", |c| {
        ws2_32::WSADuplicateSocketA(c, BOGUS, me, INFO)
    });
    p.close(s);
}

/// A blocked recv on `s`.
fn receiving(s: u32, long: bool) -> Job {
    let j = job(JOB_SIZE, long, move |ctx| {
        (ws2_32::recv(ctx, s, BUF, 64, 0), Vec::new())
    });
    blocked(s, 1);
    j
}

fn accepting(l: u32, long: bool) -> Job {
    let j = job(JOB_SIZE, long, move |ctx| {
        let a = ws2_32::accept(ctx, l, 0, 0);
        (if a == -1 { -1 } else { 0 }, Vec::new())
    });
    blocked(l, 1);
    j
}

fn result(p: &mut Probe, name: &str, j: Job) {
    let done = finish(j);
    p.push(format!("{name}: ret {} err {}", done.ret, done.err));
}

fn close_calls(p: &mut Probe) {
    let long = p.long();
    let s = p.tcp();
    for (name, s) in [
        ("closesocket", s),
        ("closesocket again", s),
        ("closesocket 0", 0),
        ("closesocket INVALID_SOCKET", INVALID),
        ("closesocket bogus", BOGUS),
    ] {
        p.row(name, |c| ws2_32::closesocket(c, s));
    }
    let e = event(p);
    p.row("closesocket an event handle", |c| ws2_32::closesocket(c, e));
    p.row("SetEvent after that", |c| {
        i32::from(kernel32::SetEvent(c, HANDLE::from_raw(e)))
    });
    // (An event stands for the probe's file: any handle that is no socket.)
    let file = event(p);
    p.row("closesocket a file handle", |c| {
        ws2_32::closesocket(c, file)
    });
    close_handle(p, e);
    close_handle(p, file);

    let (l, _) = p.listener();
    let j = accepting(l, long);
    p.row("closesocket listener under accept", |c| {
        ws2_32::closesocket(c, l)
    });
    result(p, "accept when its listener closed", j);

    let (c, a) = p.pair();
    let j = receiving(c, long);
    p.nonblock(a, 1);
    p.row("closesocket under recv", |x| ws2_32::closesocket(x, c));
    result(p, "recv when its socket closed", j);
    let r = p.wait_read(a, GUARD);
    p.push(format!("peer of a socket closed under recv: readable {r}"));
    p.recv_row("peer recv then", a, 4, 0, 1);
    p.close(a);

    let (s, _) = p.bound(false);
    let j = job(JOB_SIZE, long, move |ctx| {
        (ws2_32::recvfrom(ctx, s, BUF, 64, 0, 0, 0), Vec::new())
    });
    blocked(s, 1);
    p.row("closesocket under recvfrom", |c| ws2_32::closesocket(c, s));
    result(p, "recvfrom when its socket closed", j);

    let (c, a) = p.pair();
    let j = job(MAIN_SIZE, long, move |ctx| {
        (ws2_32::send(ctx, c, HUGE, HUGE_LEN as i32, 0), Vec::new())
    });
    blocked(c, 1);
    p.row("closesocket under send", |x| ws2_32::closesocket(x, c));
    assert!(!returned(&j, 300));
    p.push("send when its socket closed: still blocked");
    p.close(a);
    finish(j);

    let (c, a) = p.pair();
    let j = receiving(c, long);
    p.row("shutdown SD_RECEIVE under recv", |x| {
        ws2_32::shutdown(x, c, 0)
    });
    assert!(!returned(&j, 300));
    p.push("recv after SD_RECEIVE from another thread: still blocked after 2 s");
    p.close(a);
    result(p, "recv after SD_RECEIVE from another thread", j);
    p.close(c);

    let (c, a) = p.pair();
    let j = receiving(c, long);
    p.row("shutdown SD_SEND under recv", |x| ws2_32::shutdown(x, c, 1));
    let r = i32::from(returned(&j, 300));
    p.push(format!(
        "recv after SD_SEND from another thread: returned {r}"
    ));
    p.send(a, b"q", 0);
    result(p, "recv after SD_SEND, then data", j);
    p.close(c);
    p.close(a);

    let (l, _) = p.listener();
    let j = accepting(l, long);
    p.row("shutdown SD_BOTH on listener under accept", |x| {
        ws2_32::shutdown(x, l, 2)
    });
    let r = i32::from(returned(&j, 500));
    p.push(format!(
        "accept after shutdown of its listener: returned {r}"
    ));
    p.close(l);
    result(p, "accept after shutdown, then close", j);
}

fn shutdowns(p: &mut Probe) {
    for (how, how_name) in ["SD_RECEIVE", "SD_SEND", "SD_BOTH"].iter().enumerate() {
        let how = how as i32;
        let (c, a) = p.pair();
        p.nonblock(c, 1);
        p.nonblock(a, 1);
        let n = |what: &str| format!("{how_name} {what}");
        p.row(&n("shutdown"), |x| ws2_32::shutdown(x, c, how));
        let ab = p.data(b"ab");
        p.row(&n("own send"), |x| ws2_32::send(x, c, ab, 2, 0));
        p.recv_row(&n("own recv"), c, 4, 0, 4);
        p.wait_read(a, GUARD);
        p.sel3(&n("peer select"), a, 0);
        p.recv_row(&n("peer recv"), a, 4, 0, 4);
        p.recv_row(&n("peer recv again"), a, 4, 0, 4);
        let xy = p.data(b"xy");
        p.row(&n("peer send"), |x| ws2_32::send(x, a, xy, 2, 0));
        p.wait_read(c, GUARD);
        p.sel3(&n("own select after peer sent"), c, 0);
        p.recv_row(&n("own recv after peer sent"), c, 4, 0, 4);
        sleep(200);
        let xy = p.data(b"xy");
        p.row(&n("peer send again"), |x| ws2_32::send(x, a, xy, 2, 0));
        p.recv_row(&n("peer recv at last"), a, 4, 0, 4);
        p.row(&n("shutdown twice"), |x| ws2_32::shutdown(x, c, how));
        p.name_row(&n("getpeername"), c, true, [0, 0]);
        p.close(c);
        p.close(a);
    }

    let (c, a) = p.pair();
    p.nonblock(c, 1);
    p.send(a, b"12", 0);
    p.wait_read(c, GUARD);
    p.row("SD_RECEIVE with unread data", |x| ws2_32::shutdown(x, c, 0));
    p.sel3("SD_RECEIVE with unread data: select", c, 0);
    p.recv_row("SD_RECEIVE with unread data: recv", c, 4, 0, 4);
    p.row("shutdown how 3", |x| ws2_32::shutdown(x, c, 3));
    p.row("shutdown how -1", |x| ws2_32::shutdown(x, c, -1));
    p.close(c);
    p.close(a);

    let s = p.tcp();
    p.row("shutdown unconnected tcp", |x| ws2_32::shutdown(x, s, 2));
    p.row("shutdown unconnected tcp how 3", |x| {
        ws2_32::shutdown(x, s, 3)
    });
    p.close(s);
    let (s, _) = p.bound(true);
    p.row("shutdown bound tcp", |x| ws2_32::shutdown(x, s, 1));
    p.close(s);
    let (s, _) = p.listener();
    p.row("shutdown listener", |x| ws2_32::shutdown(x, s, 2));
    p.nonblock(s, 1);
    p.socket_row("accept after shutdown of the listener", |x| {
        ws2_32::accept(x, s, 0, 0)
    });
    p.close(s);
    let s = p.udp();
    p.row("shutdown unbound udp", |x| ws2_32::shutdown(x, s, 0));
    p.close(s);
    let (s, port) = p.bound(false);
    p.nonblock(s, 1);
    p.row("shutdown bound udp SD_RECEIVE", |x| {
        ws2_32::shutdown(x, s, 0)
    });
    p.recv_row("recv after udp SD_RECEIVE", s, 4, 0, 4);
    p.row("shutdown bound udp SD_SEND", |x| ws2_32::shutdown(x, s, 1));
    let to = p.lo(port);
    let a = p.data(b"a");
    p.row("sendto after udp SD_SEND", |x| {
        ws2_32::sendto(x, s, a, 1, 0, to, 16)
    });
    p.close(s);
    p.row("shutdown closed socket", |x| ws2_32::shutdown(x, s, 2));
    p.row("shutdown closed socket how 3", |x| {
        ws2_32::shutdown(x, s, 3)
    });
}

fn so_error_row(p: &mut Probe, name: &str, s: u32) {
    let (r, e, v, _) = p.get(s, SOL_SOCKET, SO_ERROR);
    p.push(format!("{name}: ret {r} err {e} value {v}"));
}

fn closes_seen_by_peer(p: &mut Probe) {
    let (c, a) = p.pair();
    p.nonblock(a, 1);
    p.send(c, b"hello", 0);
    p.row("graceful closesocket", |x| ws2_32::closesocket(x, c));
    p.wait_read(a, GUARD);
    sleep(100);
    p.recv_row("graceful: peer recv", a, 16, 0, 6);
    p.recv_row("graceful: peer recv at end", a, 16, 0, 1);
    p.recv_row("graceful: peer recv at end again", a, 16, 0, 1);
    p.sel3("graceful: peer select", a, 0);
    let x1 = p.data(b"x");
    p.row("graceful: peer send", |x| ws2_32::send(x, a, x1, 1, 0));
    sleep(200);
    p.row("graceful: peer send later", |x| {
        ws2_32::send(x, a, x1, 1, 0)
    });
    p.recv_row("graceful: peer recv after sends", a, 16, 0, 1);
    so_error_row(p, "graceful: peer SO_ERROR", a);
    p.close(a);

    let (c, a) = p.pair();
    p.nonblock(a, 1);
    p.send(c, b"hi", 0);
    p.wait_read(a, GUARD);
    p.linger(c, 1, 0);
    p.row("abortive closesocket", |x| ws2_32::closesocket(x, c));
    sleep(200);
    p.sel3("abortive: peer select", a, 0);
    p.recv_row("abortive: peer recv", a, 16, 0, 2);
    p.recv_row("abortive: peer recv again", a, 16, 0, 2);
    p.recv_row("abortive: peer recv third", a, 16, 0, 2);
    let x1 = p.data(b"x");
    p.row("abortive: peer send", |x| ws2_32::send(x, a, x1, 1, 0));
    so_error_row(p, "abortive: peer SO_ERROR", a);
    p.name_row("abortive: peer getpeername", a, true, [0, 0]);
    p.close(a);

    let (c, a) = p.pair();
    p.nonblock(a, 1);
    p.send(a, b"zz", 0);
    p.wait_read(c, GUARD);
    p.row("closesocket with unread data", |x| {
        ws2_32::closesocket(x, c)
    });
    sleep(200);
    p.recv_row("closed with unread data: peer recv", a, 16, 0, 1);
    let x1 = p.data(b"x");
    p.row("closed with unread data: peer send", |x| {
        ws2_32::send(x, a, x1, 1, 0)
    });
    p.close(a);

    let (c, a) = p.pair();
    p.linger(c, 1, 5);
    p.row("closesocket with linger 5, nothing unsent", |x| {
        ws2_32::closesocket(x, c)
    });
    p.close(a);

    let (c, a) = p.pair();
    p.nonblock(c, 1);
    for _ in 0..4096 {
        if ws2_32::send(&mut p.ctx, c, HUGE, 65536, 0) < 0 {
            break;
        }
    }
    p.linger(c, 1, 1);
    p.row("non-blocking closesocket, linger 1, unsent data", |x| {
        ws2_32::closesocket(x, c)
    });
    wr(&mut p.ctx, OPT, &[0; 4]);
    p.row("the socket after that: ioctlsocket", |x| {
        ws2_32::ioctlsocket(x, c, FIONBIO, OPT)
    });
    p.close(a);
}

/// Every call in every state, each on a fresh non-blocking socket.
fn states(p: &mut Probe) {
    const STATES: [&str; 11] = [
        "fresh",
        "bound",
        "listening",
        "connected",
        "shut down",
        "udp fresh",
        "udp bound",
        "socket 0",
        "INVALID_SOCKET",
        "file handle",
        "closed",
    ];
    const OPS: [&str; 7] = [
        "recv",
        "send",
        "listen",
        "accept",
        "connect",
        "getsockname",
        "getpeername",
    ];
    let (l, lport) = p.listener();
    for (i, state) in STATES.iter().enumerate() {
        for (k, op) in OPS.iter().enumerate() {
            let mut peer = None;
            let s = match i {
                0 => p.tcp(),
                1 => p.bound(true).0,
                2 => p.listener().0,
                3 | 4 => {
                    let (s, a) = p.pair();
                    peer = Some(a);
                    if i == 4 {
                        ws2_32::shutdown(&mut p.ctx, s, 2);
                    }
                    s
                }
                5 => p.udp(),
                6 => p.bound(false).0,
                7 => 0,
                8 => INVALID,
                9 => event(p),
                _ => {
                    let s = p.tcp();
                    p.close(s);
                    s
                }
            };
            if i < 7 {
                p.nonblock(s, 1);
            }
            let name = format!("state {state}, {op}");
            match k {
                0 => p.recv_row(&name, s, 4, 0, 1),
                1 => {
                    let a = p.data(b"a");
                    p.row(&name, |x| ws2_32::send(x, s, a, 1, 0));
                }
                2 => {
                    p.row(&name, |x| ws2_32::listen(x, s, 1));
                }
                3 => {
                    let got = p.socket_row(&name, |x| ws2_32::accept(x, s, 0, 0));
                    if got != INVALID {
                        p.close(got);
                    }
                }
                4 => {
                    let to = p.lo(lport);
                    p.row(&name, |x| ws2_32::connect(x, s, to, 16));
                }
                5 => p.name_row(&name, s, false, [0, 0]),
                _ => p.name_row(&name, s, true, lport),
            }
            if i < 7 {
                p.close(s);
            }
            if i == 9 {
                close_handle(p, s);
            }
            if let Some(a) = peer {
                p.close(a);
            }
        }
    }
    p.close(l);
}

/// The last WSACleanup with sockets open, and what they are after.
fn cleanup(p: &mut Probe) {
    p.row("second WSAStartup", |x| {
        ws2_32::WSAStartup(x, 0x0202, WSADATA)
    });
    let (u, port) = p.bound(false);
    let (_, a) = p.pair();
    p.nonblock(a, 1);
    p.row("WSACleanup, one startup left", ws2_32::WSACleanup);
    p.name_row("getsockname after it", u, false, port);
    p.row("last WSACleanup", ws2_32::WSACleanup);
    let to = p.lo(port);
    let one = p.data(b"a");
    p.row("sendto after the last WSACleanup", |x| {
        ws2_32::sendto(x, u, one, 1, 0, to, 16)
    });
    p.name_row("getsockname after the last WSACleanup", u, false, port);
    p.row("closesocket after the last WSACleanup", |x| {
        ws2_32::closesocket(x, u)
    });
    p.socket_row("socket after the last WSACleanup", |x| {
        ws2_32::socket(x, 2, 1, 0)
    });
    p.row("WSACleanup once more", ws2_32::WSACleanup);
    p.row("WSAStartup again", |x| {
        ws2_32::WSAStartup(x, 0x0202, WSADATA)
    });
    p.name_row("getsockname of the old udp socket", u, false, port);
    p.row("closesocket of the old udp socket", |x| {
        ws2_32::closesocket(x, u)
    });
    p.recv_row("recv on the old accepted socket", a, 4, 0, 1);
    let s = p.udp();
    let at = p.lo(port);
    p.row("bind the old socket's port again", |x| {
        ws2_32::bind(x, s, at, 16)
    });
    p.close(s);
}

const SKIP: &[&str] = &[
    // ReadFile and WriteFile on a socket: step 3.
    "WriteFile on",
    "ReadFile on",
];

const DIFFERS: &[(&str, &str)] = &[
    // The recorded success with ERROR_INVALID_HANDLE: the handle is gone, so it is no socket.
    (
        "closesocket after CloseHandle:",
        "closesocket after CloseHandle: ret -1 err 10038",
    ),
    // Microsoft: send, WSAENOTCONN.
    ("state fresh, send:", "state fresh, send: ret -1 err 10057"),
    ("state bound, send:", "state bound, send: ret -1 err 10057"),
    (
        "state listening, send:",
        "state listening, send: ret -1 err 10057",
    ),
    // Microsoft: recv, a socket not bound is WSAEINVAL.
    (
        "state udp fresh, recv:",
        "state udp fresh, recv: ret -1 err 10022 buf cc",
    ),
    // Microsoft: WSAENOTSOCK for a handle that is no socket.
    (
        "state file handle, listen:",
        "state file handle, listen: ret -1 err 10038",
    ),
    (
        "state file handle, accept:",
        "state file handle, accept: invalid err 10038",
    ),
    (
        "state file handle, connect:",
        "state file handle, connect: ret -1 err 10038",
    ),
    (
        "state file handle, getsockname:",
        "state file handle, getsockname: ret -1 err 10038 len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    // The last error stays as it was.
    ("last WSACleanup:", "last WSACleanup: ret 0 err 4660"),
];

fn replay(long: bool, recording: &str) {
    let mut p = Probe::caller(long);
    kinds(&mut p);
    handles(&mut p);
    close_calls(&mut p);
    shutdowns(&mut p);
    closes_seen_by_peer(&mut p);
    states(&mut p);
    cleanup(&mut p);
    let me = kernel32::GetCurrentProcessId(&mut p.ctx);
    p.row("WSADuplicateSocketA NULL info", |c| {
        ws2_32::WSADuplicateSocketA(c, BOGUS, me, 0)
    });
    p.compare(recording, SKIP, DIFFERS);
}

#[test]
fn sock_life() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_life"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                false,
                include_str!("../kernel32/testdata/sock_life.wine.txt"),
            )
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn sock_life_w64() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_life_w64"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                true,
                include_str!("../kernel32/testdata/sock_life.w64.wine.txt"),
            )
        },
    );
}
