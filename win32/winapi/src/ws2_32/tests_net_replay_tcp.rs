//! kernel32/testdata/sock_tcp.wine.txt and its 64-bit twin, replayed: the probe's calls in its
//! order.

use super::tests_net_replay::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::test_util::{CALLBACK_8, ON_CALLBACK};
#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, STACK};
use crate::ws2_32;
use runtime::Context;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const INVALID: u32 = !0;
const IPPROTO_IP: i32 = 0;
const IP_TTL: i32 = 4;
const SO_OOBINLINE: i32 = 0x100;
const SO_SNDTIMEO: i32 = 0x1005;
const SIOCATMARK: i32 = 0x4004_7307;
const MSG_OOB: i32 = 1;
const MSG_PEEK: i32 = 2;
const MSG_WAITALL: i32 = 8;

fn bind_try(p: &mut Probe, name: &str, at: u32, len: i32) {
    let s = p.tcp();
    let (r, e) = p.call(|c| ws2_32::bind(c, s, at, len));
    let mut row = format!("{name}: ret {r} err {e}");
    if r == 0 {
        fill(&mut p.ctx, OUT, 16, 0xcc);
        wr(&mut p.ctx, LEN, &16u32.to_le_bytes());
        ws2_32::getsockname(&mut p.ctx, s, OUT, LEN);
        let len = i32::from_le_bytes(rd(&p.ctx, LEN, 4).try_into().unwrap());
        let a = rd(&p.ctx, OUT, 8);
        row += &format!(
            " len {len} family {:04x} addr {:08x} port {}",
            i16::from_le_bytes([a[0], a[1]]),
            u32::from_be_bytes([a[4], a[5], a[6], a[7]]),
            if a[2..4] == [0, 0] { "0" } else { "set" }
        );
    }
    p.push(row);
    p.close(s);
}

fn binds(p: &mut Probe) {
    let (s, port) = p.bound(true);
    p.name_row("bind loopback port 0: getsockname", s, false, port);
    let any_port = p.lo([0, 0]);
    let same_port = p.lo(port);
    p.row("bind the same socket again", |c| {
        ws2_32::bind(c, s, any_port, 16)
    });
    p.row("bind the same socket to its port", |c| {
        ws2_32::bind(c, s, same_port, 16)
    });
    let s2 = p.tcp();
    p.row("bind a port another socket holds", |c| {
        ws2_32::bind(c, s2, same_port, 16)
    });
    p.name_row("getsockname after that failure", s2, false, port);
    p.row("bind that socket to port 0 then", |c| {
        ws2_32::bind(c, s2, any_port, 16)
    });
    p.close(s2);
    p.close(s);

    for (name, ip) in [
        ("bind 192.0.2.1", 0xc000_0201),
        ("bind 127.0.0.2", 0x7f00_0002),
        ("bind 127.255.255.255", 0x7fff_ffff),
        ("bind 0.0.0.0", 0),
    ] {
        let at = p.at(ip, [0, 0]);
        bind_try(p, name, at, 16);
    }
    bind_try(p, "bind NULL name", 0, 16);
    fill(&mut p.ctx, RAW, 128, 0);
    wr(&mut p.ctx, RAW, &sockaddr(2, LOCALHOST, [0, 0]));
    for len in [0, 1, 2, 8, 15, 17, 128] {
        bind_try(p, &format!("bind namelen {len}"), RAW, len);
    }
    for family in [0u16, 1, 23] {
        wr(&mut p.ctx, RAW, &sockaddr(family, LOCALHOST, [0, 0]));
        bind_try(p, &format!("bind family {family}"), RAW, 16);
    }

    let (s, _) = p.bound(true);
    for len in [-1i32, 0, 8, 15, 16, 32] {
        fill(&mut p.ctx, OUT, 64, 0xcc);
        wr(&mut p.ctx, LEN, &len.to_le_bytes());
        let (r, e) = p.call(|c| ws2_32::getsockname(c, s, OUT, LEN));
        let after = i32::from_le_bytes(rd(&p.ctx, LEN, 4).try_into().unwrap());
        let out = rd(&p.ctx, OUT, 17);
        p.push(format!(
            "getsockname len {len}: ret {r} err {e} len {after} family {} addr {} byte16 {}",
            hex(&out[0..2]),
            hex(&out[4..8]),
            hex(&out[16..17])
        ));
    }
    wr(&mut p.ctx, LEN, &16u32.to_le_bytes());
    p.row("getsockname NULL name", |c| {
        ws2_32::getsockname(c, s, 0, LEN)
    });
    p.close(s);
}

fn connect_row(p: &mut Probe, name: &str, s: u32, at: u32, len: i32) {
    p.row(name, |c| ws2_32::connect(c, s, at, len));
}

fn listen_row(p: &mut Probe, name: &str, s: u32, backlog: i32) {
    p.row(name, |c| ws2_32::listen(c, s, backlog));
}

fn listens(p: &mut Probe) {
    let s = p.tcp();
    listen_row(p, "listen unbound", s, 1);
    p.close(s);
    let (s, port) = p.bound(true);
    listen_row(p, "listen backlog 0", s, 0);
    listen_row(p, "listen again, same backlog", s, 0);
    listen_row(p, "listen again, backlog 5", s, 5);
    let c = p.tcp();
    let to = p.lo(port);
    connect_row(p, "connect to a backlog 0 listener", c, to, 16);
    p.close(c);
    p.close(s);
    for (name, backlog) in [
        ("listen backlog -1", -1),
        ("listen backlog SOMAXCONN", 0x7fff_ffff),
    ] {
        let (s, _) = p.bound(true);
        listen_row(p, name, s, backlog);
        p.close(s);
    }
    let (s, _) = p.bound(false);
    listen_row(p, "listen on udp", s, 1);
    p.close(s);
    let (c, a) = p.pair();
    listen_row(p, "listen on a connected socket", c, 1);
    listen_row(p, "listen on an accepted socket", a, 1);
    p.close(c);
    p.close(a);
}

fn so_error_row(p: &mut Probe, name: &str, s: u32) {
    let (r, e, v, len) = p.get(s, SOL_SOCKET, SO_ERROR);
    p.push(format!("{name}: ret {r} err {e} value {v} len {len}"));
}

/// Whether a call that should take `lo` ms or more did.
fn elapsed(start: Instant, lo: u64, hi: u64) -> String {
    let word = if start.elapsed() < Duration::from_millis(lo) {
        "before"
    } else {
        "within"
    };
    format!(" {word} {lo}..{hi} ms")
}

fn connects(p: &mut Probe) {
    let (l, port) = p.listener();
    let c = p.tcp();
    let to = p.lo(port);
    connect_row(p, "connect", c, to, 16);
    p.name_row("connected getpeername", c, true, port);
    p.name_row("connected getsockname", c, false, port);
    connect_row(p, "connect again", c, to, 16);
    let zero = p.lo([0, 0]);
    connect_row(p, "connect again to port 0", c, zero, 16);
    so_error_row(p, "SO_ERROR connected", c);
    p.sel3("select connected", c, 0);
    p.close(c);

    let (refuser, dead) = p.bound(true);
    let c = p.tcp();
    let to_dead = p.lo(dead);
    let start = Instant::now();
    let (r, e) = p.call(|x| ws2_32::connect(x, c, to_dead, 16));
    let took = elapsed(start, 0, 10000);
    p.push(format!("connect refused: ret {r} err {e}{took}"));
    so_error_row(p, "SO_ERROR after blocking refused", c);
    p.name_row("getsockname after refused", c, false, dead);
    p.name_row("getpeername after refused", c, true, dead);
    p.sel3("select after blocking refused", c, 0);
    let a = p.data(b"a");
    p.row("send after refused", |x| ws2_32::send(x, c, a, 1, 0));
    let to = p.lo(port);
    connect_row(p, "connect the same socket after refused", c, to, 16);
    p.close(c);

    let c = p.tcp();
    let zero = p.lo([0, 0]);
    connect_row(p, "connect port 0", c, zero, 16);
    let any = p.at(0, port);
    connect_row(p, "connect 0.0.0.0 port", c, any, 16);
    p.close(c);
    let c = p.tcp();
    let any = p.at(0, [0, 0]);
    connect_row(p, "connect 0.0.0.0 port 0", c, any, 16);
    let to = p.lo(port);
    connect_row(p, "connect namelen 0", c, to, 0);
    connect_row(p, "connect namelen 8", c, to, 8);
    wr(&mut p.ctx, RAW, &sockaddr(23, LOCALHOST, port));
    connect_row(p, "connect family 23", c, RAW, 16);
    wr(&mut p.ctx, RAW, &sockaddr(0, LOCALHOST, port));
    connect_row(p, "connect family 0", c, RAW, 16);
    p.close(c);
    let to = p.lo(port);
    connect_row(p, "connect on a listener", l, to, 16);

    let c = p.tcp();
    p.nonblock(c, 1);
    connect_row(p, "non-blocking connect", c, to, 16);
    p.sel3("non-blocking connect: select", c, GUARD);
    so_error_row(p, "non-blocking connect: SO_ERROR", c);
    connect_row(p, "non-blocking connect: again when connected", c, to, 16);
    connect_row(p, "non-blocking connect: a third time", c, to, 16);
    p.name_row("non-blocking connect: getpeername", c, true, port);
    p.close(c);

    let c = p.tcp();
    p.nonblock(c, 1);
    let to_dead = p.lo(dead);
    connect_row(p, "non-blocking refused connect", c, to_dead, 16);
    p.wait_for(c, 2, GUARD);
    p.sel3("refused: select", c, 0);
    so_error_row(p, "refused: SO_ERROR", c);
    so_error_row(p, "refused: SO_ERROR again", c);
    p.sel3("refused: select after SO_ERROR", c, 0);
    let a = p.data(b"a");
    p.row("refused: send", |x| ws2_32::send(x, c, a, 1, 0));
    p.recv_row("refused: recv", c, 4, 0, 1);
    p.name_row("refused: getpeername", c, true, dead);
    p.name_row("refused: getsockname", c, false, dead);
    connect_row(p, "refused: connect again", c, to_dead, 16);
    p.wait_for(c, 2, GUARD);
    p.sel3("refused twice: select", c, 0);
    let to = p.lo(port);
    connect_row(p, "refused: connect to a listener", c, to, 16);
    p.sel3("refused then listener: select", c, GUARD);
    so_error_row(p, "refused then listener: SO_ERROR", c);
    p.close(c);

    let c = p.tcp();
    p.nonblock(c, 1);
    let to_dead = p.lo(dead);
    ws2_32::connect(&mut p.ctx, c, to_dead, 16);
    p.wait_for(c, 2, GUARD);
    connect_row(p, "refused, SO_ERROR unread: connect again", c, to_dead, 16);
    p.close(c);
    p.close(refuser);

    p.nonblock(l, 1);
    loop {
        let a = ws2_32::accept(&mut p.ctx, l, 0, 0);
        if a == -1 {
            break;
        }
        p.close(a as u32);
    }
    p.close(l);
    pending(p);
}

/// A connect that stays under way: a full backlog.
fn pending(p: &mut Probe) {
    let (l, port) = p.bound(true);
    ws2_32::listen(&mut p.ctx, l, 0);
    let mut queued = Vec::new();
    let mut under_way = None;
    for _ in 0..32 {
        let q = p.tcp();
        queued.push(q);
        p.nonblock(q, 1);
        let to = p.lo(port);
        ws2_32::connect(&mut p.ctx, q, to, 16);
        if p.wait_for(q, 1, 300) == 0 {
            under_way = Some(q);
            break;
        }
    }
    let Some(c) = under_way else {
        panic!("no connect stayed under way");
    };
    p.sel3("pending: select", c, 0);
    let to = p.lo(port);
    let zero = p.lo([0, 0]);
    connect_row(p, "pending: connect again", c, to, 16);
    connect_row(p, "pending: connect elsewhere", c, zero, 16);
    let a = p.data(b"a");
    p.row("pending: send", |x| ws2_32::send(x, c, a, 1, 0));
    p.recv_row("pending: recv", c, 4, 0, 1);
    p.name_row("pending: getpeername", c, true, port);
    p.name_row("pending: getsockname", c, false, port);
    so_error_row(p, "pending: SO_ERROR", c);
    listen_row(p, "pending: listen", c, 1);
    p.row("pending: bind", |x| ws2_32::bind(x, c, zero, 16));
    p.row("pending: closesocket", |x| ws2_32::closesocket(x, c));
    queued.pop();
    for q in queued {
        p.close(q);
    }
    p.close(l);
}

/// A client connected to `l` and waiting to be accepted.
fn client(p: &mut Probe, l: u32) -> u32 {
    let port = p.port_of(l);
    let c = p.tcp();
    let to = p.lo(port);
    ws2_32::connect(&mut p.ctx, c, to, 16);
    assert_eq!(p.wait_read(l, GUARD), 1);
    c
}

fn accept_len(p: &mut Probe, name: &str, l: u32, use_addr: bool, use_len: bool, len_in: i32) {
    let c = client(p, l);
    let cport = p.port_of(c);
    fill(&mut p.ctx, OUT, 64, 0xcc);
    wr(&mut p.ctx, LEN, &len_in.to_le_bytes());
    let (a, e) = p.call(|x| {
        ws2_32::accept(
            x,
            l,
            if use_addr { OUT } else { 0 },
            if use_len { LEN } else { 0 },
        )
    });
    let len = i32::from_le_bytes(rd(&p.ctx, LEN, 4).try_into().unwrap());
    let addr = addr_text(&p.ctx, OUT, cport);
    let byte16 = hex(&rd(&p.ctx, OUT + 16, 1));
    p.push(format!(
        "{name}: {} err {e} len {len}{addr} byte16 {byte16}",
        kind(a)
    ));
    if a == -1 {
        p.nonblock(l, 1);
        let again = p.socket_row(&format!("{name}: accept after it"), |x| {
            ws2_32::accept(x, l, 0, 0)
        });
        p.nonblock(l, 0);
        if again != INVALID {
            p.close(again);
        }
    } else {
        p.close(a as u32);
    }
    p.close(c);
}

fn accepts(p: &mut Probe) {
    let (l, port) = p.listener();
    accept_len(p, "accept len 16", l, true, true, 16);
    accept_len(p, "accept len 32", l, true, true, 32);
    accept_len(p, "accept NULL NULL", l, false, false, 16);
    accept_len(p, "accept addr, NULL len", l, true, false, 16);
    accept_len(p, "accept NULL addr, len", l, false, true, 16);
    accept_len(p, "accept len 8", l, true, true, 8);
    accept_len(p, "accept len 0", l, true, true, 0);
    accept_len(p, "accept len -1", l, true, true, -1);

    p.nonblock(l, 1);
    fill(&mut p.ctx, OUT, 16, 0xcc);
    wr(&mut p.ctx, LEN, &16u32.to_le_bytes());
    let (a, e) = p.call(|x| ws2_32::accept(x, l, OUT, LEN));
    let len = i32::from_le_bytes(rd(&p.ctx, LEN, 4).try_into().unwrap());
    let addr = addr_text(&p.ctx, OUT, [0, 0]);
    p.push(format!(
        "non-blocking accept, nobody: {} err {e} len {len}{addr}",
        kind(a)
    ));
    let c = client(p, l);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    p.recv_row("accepted from a non-blocking listener: recv", a, 4, 0, 1);
    p.close(a);
    p.close(c);
    p.nonblock(l, 0);

    p.set(l, IPPROTO_IP, IP_TTL, 7);
    p.linger(l, 1, 3);
    let to = p.lo(port);
    let c = p.tcp();
    ws2_32::connect(&mut p.ctx, c, to, 16);
    p.wait_read(l, GUARD);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    let (r1, _, linger, _) = p.get(a, SOL_SOCKET, SO_LINGER);
    let (r2, _, ttl, _) = p.get(a, IPPROTO_IP, IP_TTL);
    let linger = linger as u32;
    p.push(format!(
        "accepted inherits: ret {} linger {} {} ttl {ttl}",
        r1 | r2,
        linger & 0xffff,
        linger >> 16
    ));
    p.close(a);
    p.close(c);
    p.close(l);

    let (l, _) = p.listener();
    let c = client(p, l);
    p.close(c);
    sleep(100);
    let a = p.socket_row("accept after the client closed", |x| {
        ws2_32::accept(x, l, 0, 0)
    });
    if a != INVALID {
        p.recv_row("its recv", a, 4, 0, 1);
        p.close(a);
    }
    let c = client(p, l);
    p.linger(c, 1, 0);
    p.close(c);
    sleep(200);
    p.nonblock(l, 1);
    let a = p.socket_row("accept after the client reset", |x| {
        ws2_32::accept(x, l, 0, 0)
    });
    if a != INVALID {
        p.nonblock(a, 1);
        p.recv_row("its recv after reset", a, 4, 0, 1);
        p.close(a);
    }
    p.nonblock(l, 0);

    p.set(l, SOL_SOCKET, SO_RCVTIMEO, 200);
    let j = job(JOB_SIZE, p.long(), move |ctx| {
        let a = ws2_32::accept(ctx, l, 0, 0);
        (if a == -1 { -1 } else { 0 }, Vec::new())
    });
    blocked(l, 1);
    let r = i32::from(returned(&j, 700));
    p.push(format!(
        "accept on a listener with SO_RCVTIMEO 200: returned within 1 s {r}"
    ));
    let port = p.port_of(l);
    let c = p.tcp();
    let to = p.lo(port);
    ws2_32::connect(&mut p.ctx, c, to, 16);
    let done = finish(j);
    p.push(format!(
        "accept with SO_RCVTIMEO, then a client: ret {} err {}",
        done.ret, done.err
    ));
    p.close(c);
    p.close(l);
}

/// Receive everything that is there (`c` non-blocking).
fn drain(p: &mut Probe, c: u32) {
    while ws2_32::recv(&mut p.ctx, c, BUF, 64, 0) > 0 {}
}

fn flag_row(p: &mut Probe, name: &str, c: u32, a: u32, len: i32, flags: i32) {
    p.nonblock(c, 1);
    drain(p, c);
    p.send(a, b"abcdef", 0);
    p.wait_read(c, GUARD);
    fill(&mut p.ctx, BUF, 64, 0xcc);
    let (r, e) = p.call(|x| ws2_32::recv(x, c, BUF, len, flags));
    let buf = hex(&rd(&p.ctx, BUF, 8));
    let left = fionread(p, c);
    p.push(format!("{name}: ret {r} err {e} buf {buf} left {left}"));
}

fn fionread(p: &mut Probe, s: u32) -> u32 {
    fill(&mut p.ctx, OPT, 4, 0xcc);
    ws2_32::ioctlsocket(&mut p.ctx, s, FIONREAD, OPT);
    u32::from_le_bytes(rd(&p.ctx, OPT, 4).try_into().unwrap())
}

/// A recv on `c` on another thread, its buffer (0xcc before) as the job's data.
fn receiving(c: u32, len: i32, flags: i32, long: bool) -> Job {
    job(JOB_SIZE, long, move |ctx| {
        fill(ctx, BUF, 64, 0xcc);
        let r = ws2_32::recv(ctx, c, BUF, len, flags);
        (r, rd(ctx, BUF, 7))
    })
}

fn result(p: &mut Probe, name: &str, done: &Done) {
    p.push(format!("{name}: ret {} err {}", done.ret, done.err));
}

fn recv_flags(p: &mut Probe) {
    let (c, a) = p.pair();
    for (name, len, flags) in [
        ("recv MSG_PEEK 3", 3, MSG_PEEK),
        ("recv MSG_PEEK 16", 16, MSG_PEEK),
        ("recv len 0", 0, 0),
        ("recv len 0 MSG_PEEK", 0, MSG_PEEK),
        ("recv len -1", -1, 0),
        ("recv MSG_WAITALL non-blocking", 6, MSG_WAITALL),
        ("recv MSG_DONTROUTE", 16, 4),
        ("recv flag 0x10", 16, 0x10),
        ("recv flag 0x100", 16, 0x100),
        ("recv MSG_PARTIAL", 16, 0x8000),
        ("recv flag 0x20000000", 16, 0x2000_0000),
        ("recv MSG_OOB, none sent", 16, MSG_OOB),
    ] {
        flag_row(p, name, c, a, len, flags);
    }
    p.nonblock(c, 1);
    drain(p, c);
    p.send(a, b"abcdef", 0);
    p.wait_read(c, GUARD);
    p.row("recv NULL buffer len 0", |x| ws2_32::recv(x, c, 0, 0, 0));
    p.row("recv NULL buffer len 4", |x| ws2_32::recv(x, c, 0, 4, 0));
    let left = fionread(p, c);
    p.push(format!("recv NULL buffer: left {left}"));
    p.nonblock(c, 1);
    drain(p, c);
    p.recv_row("recv len 0, nothing there, non-blocking", c, 0, 0, 1);
    p.nonblock(c, 0);

    let j = receiving(c, 0, 0, p.long());
    blocked(c, 1);
    let r = i32::from(returned(&j, 300));
    p.push(format!("blocking recv len 0, nothing there: returned {r}"));
    p.send(a, b"k", 0);
    let done = finish(j);
    result(p, "blocking recv len 0, after data", &done);
    p.recv_row("the byte after recv len 0", c, 4, 0, 2);

    let j = receiving(c, 6, MSG_WAITALL, p.long());
    blocked(c, 1);
    p.send(a, b"abc", 0);
    let r = i32::from(returned(&j, 500));
    p.push(format!("recv MSG_WAITALL 6, 3 sent: returned {r}"));
    p.send(a, b"def", 0);
    let done = finish(j);
    result(p, "recv MSG_WAITALL 6, 6 sent", &done);
    p.push(format!("recv MSG_WAITALL buf {}", hex(&done.data)));

    p.send(a, b"abc", 0);
    p.wait_read(c, GUARD);
    let done = finish(receiving(c, 6, MSG_WAITALL | MSG_PEEK, p.long()));
    result(p, "recv MSG_WAITALL|MSG_PEEK, 3 of 6 there", &done);
    p.nonblock(c, 1);
    drain(p, c);
    p.nonblock(c, 0);

    p.send(a, b"abc", 0);
    p.close(a);
    sleep(100);
    p.recv_row(
        "recv MSG_WAITALL 6, peer sent 3 and closed",
        c,
        6,
        MSG_WAITALL,
        6,
    );
    p.close(c);

    for inline in [false, true] {
        out_of_band(p, inline);
    }
}

fn out_of_band(p: &mut Probe, inline: bool) {
    let name = if inline { "oobinline" } else { "oob" };
    let n = |what: &str| format!("{name}: {what}");
    let (c, a) = p.pair();
    p.nonblock(c, 1);
    if inline {
        p.set(c, SOL_SOCKET, SO_OOBINLINE, 1);
    }
    p.send(a, b"ab", 0);
    let mark = p.data(b"c");
    p.row(&n("send MSG_OOB"), |x| ws2_32::send(x, a, mark, 1, MSG_OOB));
    p.wait_for(c, if inline { 0 } else { 2 }, GUARD);
    sleep(100);
    p.sel3(&n("select"), c, 0);
    at_mark(p, &n("SIOCATMARK"), c);
    p.recv_row(&n("recv"), c, 16, 0, 4);
    at_mark(p, &n("SIOCATMARK at the mark"), c);
    p.recv_row(&n("recv again"), c, 16, 0, 2);
    p.recv_row(&n("recv MSG_OOB"), c, 16, MSG_OOB, 2);
    p.recv_row(&n("recv MSG_OOB again"), c, 16, MSG_OOB, 1);
    p.sel3(&n("select after"), c, 0);
    p.close(c);
    p.close(a);
}

fn at_mark(p: &mut Probe, name: &str, s: u32) {
    fill(&mut p.ctx, OPT, 4, 0xcc);
    let (r, e) = p.call(|x| ws2_32::ioctlsocket(x, s, SIOCATMARK, OPT));
    let v = u32::from_le_bytes(rd(&p.ctx, OPT, 4).try_into().unwrap());
    p.push(format!("{name}: ret {r} err {e} value {v}"));
}

fn send_flags(p: &mut Probe) {
    let (c, a) = p.pair();
    p.nonblock(a, 1);
    for flags in [4, MSG_PEEK, 8, 0x10, 0x100, 0x8000, 0x2000_0000] {
        let ab = p.data(b"ab");
        p.row(&format!("send flag {flags:#x}"), |x| {
            ws2_32::send(x, c, ab, 2, flags)
        });
        p.wait_read(a, 100);
        drain(p, a);
    }
    let ab = p.data(b"ab");
    p.row("send len 0", |x| ws2_32::send(x, c, ab, 0, 0));
    p.row("send NULL len 0", |x| ws2_32::send(x, c, 0, 0, 0));
    p.row("send NULL len 4", |x| ws2_32::send(x, c, 0, 4, 0));
    let r = p.wait_read(a, 200);
    p.push(format!("after empty sends: peer readable {r}"));
    p.close(c);
    p.close(a);
}

fn timeouts(p: &mut Probe) {
    let (c, a) = p.pair();
    p.set(c, SOL_SOCKET, SO_RCVTIMEO, 300);
    let start = Instant::now();
    let (r, e) = p.call(|x| ws2_32::recv(x, c, BUF, 4, 0));
    let took = elapsed(start, 200, 5000);
    p.push(format!("SO_RCVTIMEO 300: recv: ret {r} err {e}{took}"));
    so_error_row(p, "after the timeout: SO_ERROR", c);
    p.name_row("after the timeout: getpeername", c, true, [0, 0]);
    let s = p.data(b"s");
    p.row("after the timeout: send", |x| ws2_32::send(x, c, s, 1, 0));
    let r = p.wait_read(a, GUARD);
    p.push(format!("after the timeout: peer readable {r}"));
    p.send(a, b"tu", 0);
    p.wait_read(c, GUARD);
    p.recv_row("after the timeout: recv", c, 4, 0, 3);
    p.set(c, SOL_SOCKET, SO_RCVTIMEO, 1);
    let start = Instant::now();
    let (r, e) = p.call(|x| ws2_32::recv(x, c, BUF, 4, 0));
    let took = elapsed(start, 0, 3000);
    p.push(format!("SO_RCVTIMEO 1: recv: ret {r} err {e}{took}"));
    p.set(c, SOL_SOCKET, SO_RCVTIMEO, 300);
    p.nonblock(c, 1);
    p.recv_row("SO_RCVTIMEO, non-blocking recv", c, 4, 0, 1);
    p.close(c);
    p.close(a);
}

/// WSASend's and WSARecv's row: the result, the count, the flags and `show` bytes of `buf`.
fn wsa_row(p: &mut Probe, name: &str, (r, e): (i32, u32), flags: u32, buf: u32, show: usize) {
    let n = p.word(COUNT);
    let mut row = format!("{name}: ret {r} err {e} n {n:08x} flags {flags:08x}");
    if show != 0 {
        row += &format!(" buf {}", hex(&rd(&p.ctx, buf, show)));
    }
    p.push(row);
}

fn vectored(p: &mut Probe) {
    let (c, a) = p.pair();
    wr(&mut p.ctx, SRC, b"abcde");
    let v = p.wsabufs(&[(SRC, 2), (0, 0), (SRC + 2, 3)]);
    for (name, bufs, count) in [
        ("WSASend 2+0+3", v, 3),
        ("WSASend count 0", v, 0),
        ("WSASend NULL buffers count 0", 0, 0),
    ] {
        fill(&mut p.ctx, COUNT, 4, 0xcc);
        let r = p.call(|x| ws2_32::WSASend(x, c, bufs, count, COUNT, 0, 0, 0));
        wsa_row(p, name, r, 0, 0, 0);
    }
    p.row("WSASend NULL count", |x| {
        ws2_32::WSASend(x, c, v, 1, 0, 0, 0, 0)
    });
    p.wait_read(a, GUARD);
    sleep(100);
    p.nonblock(a, 1);
    let v = p.wsabufs(&[(B1, 3), (B2, 5)]);
    // Receive into `count` buffers with `flags`, both buffers filled with cc first.
    let receive = |p: &mut Probe, count: u32, flags: u32| {
        fill(&mut p.ctx, B1, 3, 0xcc);
        fill(&mut p.ctx, B2, 5, 0xcc);
        fill(&mut p.ctx, COUNT, 4, 0xcc);
        wr(&mut p.ctx, FLAGS, &flags.to_le_bytes());
        p.call(|x| ws2_32::WSARecv(x, a, v, count, COUNT, FLAGS, 0, 0))
    };
    let r = receive(p, 2, MSG_PEEK as u32);
    let flags = p.word(FLAGS);
    wsa_row(p, "WSARecv peek 3+5", r, flags, B2, 5);
    let r = receive(p, 2, 0);
    let flags = p.word(FLAGS);
    wsa_row(p, "WSARecv 3+5", r, flags, B1, 3);
    let second = hex(&rd(&p.ctx, B2, 5));
    p.push(format!("WSARecv 3+5: second buf {second}"));
    for (name, count, flags) in [
        ("WSARecv non-blocking, empty", 2, 0),
        ("WSARecv count 0", 0, 0),
        ("WSARecv MSG_PARTIAL", 1, 0x8000),
    ] {
        let r = receive(p, count, flags);
        let flags = p.word(FLAGS);
        wsa_row(p, name, r, flags, 0, 0);
    }
    wr(&mut p.ctx, FLAGS, &0u32.to_le_bytes());
    let r = p.call(|x| ws2_32::WSARecv(x, a, v, 1, 0, FLAGS, 0, 0));
    wr(&mut p.ctx, COUNT, &0u32.to_le_bytes());
    let flags = p.word(FLAGS);
    wsa_row(p, "WSARecv NULL count", r, flags, 0, 0);
    p.close(c);
    p.wait_read(a, GUARD);
    let r = receive(p, 2, 0);
    let flags = p.word(FLAGS);
    wsa_row(p, "WSARecv peer closed", r, flags, 0, 0);
    p.close(a);
}

/// What the condition function was given.
#[derive(Default)]
struct Cond {
    verdict: u32,
    calls: u32,
    cookie: u32,
    id_len: u32,
    callee_len: u32,
    data_null: bool,
    callee_data_len: i32,
}

const CF_ACCEPT: u32 = 0;
const CALLER: u32 = 0x20500;
const CALLEE: u32 = 0x20600;

/// The condition function's address for this caller.
fn condition_at(p: &Probe) -> u32 {
    #[cfg(feature = "x64")]
    if p.long() {
        return CALLBACK_64;
    }
    CALLBACK_8
}

/// The condition function's lpCallerId, lpCallerData, lpCalleeId, lpCalleeData and
/// dwCallbackData, as the caller's convention passed them (`a`: the first five stack slots).
fn condition_arguments(ctx: &Context, a: [u32; 5]) -> [u64; 5] {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let r = &ctx.cpu64.regs;
        // Above the return address: the 32 bytes of shadow space, then the fifth argument on.
        let stack = |i: u32| ctx.memory.read::<u64>(r.rsp as u32 + 40 + 8 * i);
        return [r.rcx, r.rdx, stack(0), stack(1), stack(3)];
    }
    let esp = ctx.cpu.regs.esp;
    let stack = |i: u32| u64::from(ctx.memory.read::<u32>(esp + 4 + 4 * i));
    [a[0].into(), a[1].into(), a[4].into(), stack(5), stack(7)]
}

/// Make the test's callbacks the condition function, noting its arguments in the returned
/// value.
fn condition() -> Rc<RefCell<Cond>> {
    let cond = Rc::new(RefCell::new(Cond::default()));
    let seen = cond.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, a| {
            let [id, data, callee, callee_data, cookie] = condition_arguments(ctx, a);
            let [id, data, callee, callee_data] =
                [id, data, callee, callee_data].map(|at| at as u32);
            // A WSABUF: its length, and its pointer aligned to the pointer's size.
            let buf = |ctx: &Context, at: u32| match at {
                0 => (0, 0),
                at => (
                    ctx.memory.read::<u32>(at),
                    ctx.memory.read::<u32>(at + crate::guest::ptr_size(ctx)),
                ),
            };
            let mut cond = seen.borrow_mut();
            cond.calls += 1;
            cond.cookie = cookie as u32;
            let (id_len, id_buf) = buf(ctx, id);
            let (callee_len, callee_buf) = buf(ctx, callee);
            cond.id_len = id_len;
            cond.callee_len = callee_len;
            let (data_len, data_buf) = buf(ctx, data);
            cond.data_null = data_len == 0 || data_buf == 0;
            cond.callee_data_len = match callee_data {
                0 => -1,
                at => buf(ctx, at).0 as i32,
            };
            for (from, len, to) in [(id_buf, id_len, CALLER), (callee_buf, callee_len, CALLEE)] {
                if from != 0 && len >= 16 {
                    let bytes = rd(ctx, from, 16);
                    wr(ctx, to, &bytes);
                }
            }
            answer_with(ctx, cond.verdict);
        }))
    });
    cond
}

/// The condition function's result.
fn answer_with(ctx: &mut Context, verdict: u32) {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        ctx.cpu64.regs.rax = verdict.into();
        return;
    }
    ctx.cpu.regs.eax = verdict;
}

fn wsa_accept_case(p: &mut Probe, cond: &RefCell<Cond>, name: &str, l: u32, verdict: u32) {
    let lport = p.port_of(l);
    let c = p.tcp();
    let to = p.lo(lport);
    assert_eq!(ws2_32::connect(&mut p.ctx, c, to, 16), 0);
    let cport = p.port_of(c);
    assert_eq!(p.wait_read(l, GUARD), 1);
    *cond.borrow_mut() = Cond {
        verdict,
        ..Cond::default()
    };
    fill(&mut p.ctx, CALLER, 16, 0);
    fill(&mut p.ctx, CALLEE, 16, 0);
    fill(&mut p.ctx, OUT, 16, 0xcc);
    wr(&mut p.ctx, LEN, &16u32.to_le_bytes());
    let f = condition_at(p);
    let (a, e) = p.call(|x| ws2_32::WSAAccept(x, l, OUT, LEN, f, 77.into()));
    let len = p.word(LEN);
    let row = {
        let c = cond.borrow();
        format!(
            "{name}: {} err {e} calls {} cookie {} id {} callee {} nodata {} calleedata {} len {len}{}",
            kind(a),
            c.calls,
            c.cookie,
            c.id_len,
            c.callee_len,
            i32::from(c.data_null),
            c.callee_data_len,
            addr_text(&p.ctx, OUT, cport)
        )
    };
    p.push(row);
    let row = format!(
        "{name}: caller{} callee{}",
        addr_text(&p.ctx, CALLER, cport),
        addr_text(&p.ctx, CALLEE, lport)
    );
    p.push(row);
    p.nonblock(c, 1);
    if a == -1 {
        p.wait_read(c, 500);
        p.recv_row(&format!("{name}: client recv"), c, 4, 0, 1);
        p.nonblock(l, 1);
        cond.borrow_mut().calls = 0;
        cond.borrow_mut().verdict = CF_ACCEPT;
        let (a, e) = p.call(|x| ws2_32::WSAAccept(x, l, 0, 0, f, 78.into()));
        let calls = cond.borrow().calls;
        p.push(format!(
            "{name}: WSAAccept after it: {} err {e} calls {calls}",
            kind(a)
        ));
        p.nonblock(l, 0);
        if a != -1 {
            p.close(a as u32);
        }
    } else {
        p.close(a as u32);
    }
    p.close(c);
}

fn wsa_connects(p: &mut Probe) {
    let (l, port) = p.listener();
    let cond = condition();
    // A 64-bit program calls back on its own stack.
    #[cfg(feature = "x64")]
    if p.long() {
        p.ctx.cpu64.regs.rsp = STACK.into();
    }
    for (name, verdict) in [
        ("WSAAccept CF_ACCEPT", CF_ACCEPT),
        ("WSAAccept CF_REJECT", 1),
        ("WSAAccept CF_DEFER", 2),
        ("WSAAccept verdict 5", 5),
    ] {
        wsa_accept_case(p, &cond, name, l, verdict);
    }
    p.nonblock(l, 1);
    cond.borrow_mut().calls = 0;
    let f = condition_at(p);
    let (a, e) = p.call(|x| ws2_32::WSAAccept(x, l, 0, 0, f, 1.into()));
    let calls = cond.borrow().calls;
    p.push(format!(
        "WSAAccept nobody: {} err {e} calls {calls}",
        kind(a)
    ));
    p.nonblock(l, 0);
    let c = p.tcp();
    let to = p.lo(port);
    assert_eq!(ws2_32::connect(&mut p.ctx, c, to, 16), 0);
    p.wait_read(l, GUARD);
    let a = p.socket_row("WSAAccept no condition", |x| {
        ws2_32::WSAAccept(x, l, 0, 0, 0, 0.into())
    });
    p.close(a);
    p.close(c);

    let connect = |p: &mut Probe, name: &str, s: u32, at: u32, caller: u32, callee: u32| {
        p.row(name, |x| {
            ws2_32::WSAConnect(x, s, at, 16, caller, callee, 0, 0)
        });
    };
    let c = p.tcp();
    let to = p.lo(port);
    connect(p, "WSAConnect", c, to, 0, 0);
    connect(p, "WSAConnect again", c, to, 0, 0);
    p.close(c);
    wr(&mut p.ctx, SRC, b"abc");
    for (name, len, is_caller) in [
        ("WSAConnect with caller data", 3, true),
        ("WSAConnect with empty callee buffer", 0, false),
    ] {
        let c = p.tcp();
        let v = p.wsabufs(&[(SRC, len)]);
        let (caller, callee) = if is_caller { (v, 0) } else { (0, v) };
        connect(p, name, c, to, caller, callee);
        p.close(c);
    }
    let c = p.tcp();
    p.nonblock(c, 1);
    connect(p, "WSAConnect non-blocking", c, to, 0, 0);
    p.close(c);
    let (refuser, dead) = p.bound(true);
    let c = p.tcp();
    let to = p.lo(dead);
    connect(p, "WSAConnect refused", c, to, 0, 0);
    p.close(c);
    p.close(refuser);
    p.close(l);
}

fn amount(r: i32) -> &'static str {
    match r {
        -1 => "-1",
        r if r as usize == HUGE_LEN => "all",
        _ => "partial",
    }
}

/// Read `s` until 8 MB have come or the stream ends.
fn reading(s: u32, long: bool) -> Job {
    job(JOB_SIZE, long, move |ctx| {
        let mut total = 0;
        while total < HUGE_LEN as i32 {
            let n = ws2_32::recv(ctx, s, BUF, 65536, 0);
            if n <= 0 {
                break;
            }
            total += n;
        }
        (total, Vec::new())
    })
}

fn large(p: &mut Probe) {
    let all = HUGE_LEN as i32;
    let (c, a) = p.pair();
    let j = reading(a, p.long());
    p.row("blocking send of 8 MB, peer reading", |x| {
        ws2_32::send(x, c, HUGE, all, 0)
    });
    let done = finish(j);
    result(p, "the reader got", &done);
    p.close(c);
    p.close(a);

    let (c, a) = p.pair();
    p.nonblock(c, 1);
    ws2_32::send(&mut p.ctx, c, HUGE, all, 0);
    let (mut fails, mut err) = (0, 0);
    for _ in 0..4096 {
        if fails == 5 {
            break;
        }
        let (r, e) = p.call(|x| ws2_32::send(x, c, HUGE, 65536, 0));
        if r < 0 {
            fails += 1;
            err = e;
            sleep(50);
        } else {
            fails = 0;
        }
    }
    p.push(format!(
        "non-blocking sends until full: full {} err {err}",
        i32::from(fails == 5)
    ));
    p.sel3("full: select", c, 0);
    let j = reading(a, p.long());
    let r = p.wait_for(c, 1, GUARD);
    p.push(format!("full, peer reads: writable {r}"));
    p.close(c);
    let r = i32::from(returned(&j, GUARD));
    p.push(format!("full, then closed: reader ended {r}"));
    finish(j);
    p.close(a);

    let (c, a) = p.pair();
    p.set(c, SOL_SOCKET, SO_SNDTIMEO, 200);
    let start = Instant::now();
    let (r, e) = p.call(|x| ws2_32::send(x, c, HUGE, all, 0));
    let took = elapsed(start, 0, 10000);
    p.push(format!(
        "SO_SNDTIMEO 200, 8 MB nobody reads: {} err {e}{took}",
        amount(r)
    ));
    let (mut r, mut e, mut start) = (0, 0, Instant::now());
    for _ in 0..8 {
        start = Instant::now();
        (r, e) = p.call(|x| ws2_32::send(x, c, HUGE, all, 0));
        if r < 0 {
            break;
        }
    }
    let took = elapsed(start, 0, 10000);
    p.push(format!(
        "SO_SNDTIMEO: a later send: {} err {e}{took}",
        amount(r)
    ));
    let (r, e) = p.call(|x| ws2_32::send(x, c, HUGE, all, 0));
    p.push(format!("SO_SNDTIMEO: once more: {} err {e}", amount(r)));
    p.send(a, b"r", 0);
    p.wait_read(c, GUARD);
    p.recv_row("recv after a send timeout", c, 4, 0, 1);
    p.name_row("getpeername after a send timeout", c, true, [0, 0]);
    p.close(a);
    p.close(c);
}

const SKIP: &[&str] = &[
    // How much a non-blocking send takes at once is the host's buffers': Linux takes a part.
    "non-blocking send of 8 MB",
];

const DIFFERS: &[(&str, &str)] = &[
    // The recorded callee data length is memory nobody wrote (it differs between the two
    // recordings); ours passes an empty buffer.
    (
        "WSAAccept CF_ACCEPT: socket",
        "WSAAccept CF_ACCEPT: socket err 0 calls 1 cookie 77 id 16 callee 16 nodata 1 calleedata 0 len 16 family 0002 port same addr 7f000001 zero 0",
    ),
    (
        "WSAAccept CF_REJECT: invalid",
        "WSAAccept CF_REJECT: invalid err 10061 calls 1 cookie 77 id 16 callee 16 nodata 1 calleedata 0 len 16 family 0002 port same addr 7f000001 zero 0",
    ),
    (
        "WSAAccept CF_DEFER: invalid",
        "WSAAccept CF_DEFER: invalid err 11002 calls 1 cookie 77 id 16 callee 16 nodata 1 calleedata 0 len 16 family 0002 port same addr 7f000001 zero 0",
    ),
    (
        "WSAAccept verdict 5: invalid",
        "WSAAccept verdict 5: invalid err 10038 calls 1 cookie 77 id 16 callee 16 nodata 1 calleedata 0 len 16 family 0002 port same addr 7f000001 zero 0",
    ),
    // Microsoft: recv, MSG_WAITALL waits for the full length, and is WSAEOPNOTSUPP on a
    // non-blocking socket or with MSG_PEEK.
    (
        "recv MSG_WAITALL non-blocking:",
        "recv MSG_WAITALL non-blocking: ret -1 err 10045 buf cccccccccccccccc left 6",
    ),
    (
        "recv MSG_WAITALL 6, 3 sent:",
        "recv MSG_WAITALL 6, 3 sent: returned 0",
    ),
    (
        "recv MSG_WAITALL 6, 6 sent:",
        "recv MSG_WAITALL 6, 6 sent: ret 6 err 0",
    ),
    (
        "recv MSG_WAITALL buf",
        "recv MSG_WAITALL buf 616263646566cc",
    ),
    (
        "recv MSG_WAITALL|MSG_PEEK,",
        "recv MSG_WAITALL|MSG_PEEK, 3 of 6 there: ret -1 err 10045",
    ),
    // Microsoft: send, WSAENOTCONN.
    (
        "send after refused:",
        "send after refused: ret -1 err 10057",
    ),
    ("refused: send:", "refused: send: ret -1 err 10057"),
    // Wine's sock.c marks this todo_wine: WSAENOTCONN.
    ("refused: recv:", "refused: recv: ret -1 err 10057 buf cc"),
    // Microsoft: connect, a namelen too small is WSAEFAULT.
    ("connect namelen 0:", "connect namelen 0: ret -1 err 10014"),
    // What follows from that: the socket isn't connected, so the address is looked at.
    ("connect namelen 8:", "connect namelen 8: ret -1 err 10014"),
    ("connect family 23:", "connect family 23: ret -1 err 10014"),
    ("connect family 0:", "connect family 0: ret -1 err 10047"),
    // Wine's sock.c check_fionread_siocatmark marks these todo_wine: FALSE while the
    // out-of-band byte waits.
    ("oob: SIOCATMARK:", "oob: SIOCATMARK: ret 0 err 0 value 0"),
    (
        "oobinline: SIOCATMARK:",
        "oobinline: SIOCATMARK: ret 0 err 0 value 0",
    ),
    (
        "oobinline: SIOCATMARK at the mark:",
        "oobinline: SIOCATMARK at the mark: ret 0 err 0 value 0",
    ),
];

fn replay(long: bool, recording: &str) {
    let mut p = Probe::caller(long);
    binds(&mut p);
    listens(&mut p);
    connects(&mut p);
    accepts(&mut p);
    recv_flags(&mut p);
    send_flags(&mut p);
    timeouts(&mut p);
    vectored(&mut p);
    wsa_connects(&mut p);
    large(&mut p);
    p.listener();
    let to = p.lo([0, 0]);
    bind_try(&mut p, "bind namelen -1", to, -1);
    p.compare(recording, SKIP, DIFFERS);
}

#[test]
fn sock_tcp() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_tcp"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                false,
                include_str!("../kernel32/testdata/sock_tcp.wine.txt"),
            )
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn sock_tcp_w64() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_tcp_w64"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                true,
                include_str!("../kernel32/testdata/sock_tcp.w64.wine.txt"),
            )
        },
    );
}
