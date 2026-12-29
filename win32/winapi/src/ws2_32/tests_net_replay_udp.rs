//! kernel32/testdata/sock_udp.wine.txt and its 64-bit twin (the same rows), replayed: the
//! probe's calls in its order.

use super::tests_net_replay::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::ws2_32;
use std::time::{Duration, Instant};

const SO_BROADCAST: i32 = 0x20;
const SO_RCVBUF: i32 = 0x1002;
const SO_MAX_MSG_SIZE: i32 = 0x2003;
const SIO_UDP_CONNRESET: u32 = 0x9800_000c;
const MSG_OOB: i32 = 1;
const MSG_PEEK: i32 = 2;

/// A recvfrom of what was sent: the result, bytes, and the from address relative to `same`.
fn from_row(p: &mut Probe, name: &str, s: u32, len: i32, flags: i32, addr_len: i32, same: [u8; 2]) {
    fill(&mut p.ctx, BUF, 64, 0xcc);
    fill(&mut p.ctx, OUT, 16, 0xcc);
    wr(&mut p.ctx, LEN, &addr_len.to_le_bytes());
    let (r, e) = p.call(|c| ws2_32::recvfrom(c, s, BUF, len, flags, OUT, LEN));
    let buf = hex(&rd(&p.ctx, BUF, 8));
    let alen = i32::from_le_bytes(rd(&p.ctx, LEN, 4).try_into().unwrap());
    let addr = addr_text(&p.ctx, OUT, same);
    p.push(format!(
        "{name}: ret {r} err {e} buf {buf} len {alen}{addr}"
    ));
}

/// Take whatever is queued, errors included.
fn drop_all(p: &mut Probe, s: u32) {
    p.nonblock(s, 1);
    for _ in 0..16 {
        if p.wait_read(s, 0) != 1 {
            break;
        }
        ws2_32::recv(&mut p.ctx, s, BUF, 512, 0);
    }
}

/// sendto with the buffer and address the program passes.
#[allow(clippy::too_many_arguments)]
fn sendto_row(p: &mut Probe, name: &str, s: u32, buf: u32, len: i32, flags: i32, to: u32, n: i32) {
    p.row(name, |c| ws2_32::sendto(c, s, buf, len, flags, to, n));
}

fn result(p: &mut Probe, name: &str, j: Job) {
    let done = finish(j);
    p.push(format!("{name}: ret {} err {}", done.ret, done.err));
}

fn receiving(s: u32, long: bool) -> Job {
    job(JOB_SIZE, long, move |ctx| {
        (ws2_32::recvfrom(ctx, s, BUF, 16, 0, 0, 0), Vec::new())
    })
}

fn sends(p: &mut Probe) {
    let (r, rport) = p.bound(false);
    p.nonblock(r, 1);
    let s = p.udp();
    p.name_row("getsockname unbound udp", s, false, [0, 0]);
    let to = p.lo(rport);
    let abc = p.data(b"abc");
    sendto_row(p, "sendto from unbound", s, abc, 3, 0, to, 16);
    let port = p.port_of(s);
    p.push(format!("after sendto: bound {}", i32::from(port != [0, 0])));
    p.name_row("getsockname after sendto", s, false, port);
    p.wait_read(r, GUARD);
    from_row(p, "recvfrom it", r, 16, 0, 16, port);
    let a = p.data(b"a");
    p.row("send unconnected", |c| ws2_32::send(c, s, a, 1, 0));
    sendto_row(p, "sendto NULL address", s, a, 1, 0, 0, 0);
    sendto_row(p, "sendto NULL address len 16", s, a, 1, 0, 0, 16);
    let zero = p.lo([0, 0]);
    sendto_row(p, "sendto port 0", s, a, 1, 0, zero, 16);
    let any = p.at(0, rport);
    sendto_row(p, "sendto 0.0.0.0", s, a, 1, 0, any, 16);
    drop_all(p, r);
    for len in [0, 8, 15, 128] {
        fill(&mut p.ctx, RAW, 128, 0);
        wr(&mut p.ctx, RAW, &sockaddr(2, LOCALHOST, rport));
        sendto_row(p, &format!("sendto tolen {len}"), s, a, 1, 0, RAW, len);
    }
    wr(&mut p.ctx, RAW, &sockaddr(23, LOCALHOST, rport));
    sendto_row(p, "sendto family 23", s, a, 1, 0, RAW, 16);
    wr(&mut p.ctx, RAW, &sockaddr(0, LOCALHOST, rport));
    sendto_row(p, "sendto family 0", s, a, 1, 0, RAW, 16);
    let to = p.lo(rport);
    sendto_row(p, "sendto NULL buffer len 4", s, 0, 4, 0, to, 16);
    sendto_row(p, "sendto NULL buffer len 0", s, 0, 0, 0, to, 16);
    sendto_row(p, "sendto MSG_OOB", s, a, 1, MSG_OOB, to, 16);
    sendto_row(p, "sendto MSG_DONTROUTE", s, a, 1, 4, to, 16);
    sendto_row(p, "sendto flag 0x100", s, a, 1, 0x100, to, 16);
    drop_all(p, r);
    p.close(s);

    let s = p.udp();
    p.nonblock(s, 1);
    from_row(p, "recvfrom unbound non-blocking", s, 16, 0, 16, [0, 0]);
    p.recv_row("recv unbound non-blocking", s, 16, 0, 1);
    p.nonblock(s, 0);
    let j = receiving(s, p.long());
    result(p, "recvfrom unbound blocking", j);
    p.close(s);
    p.close(r);
}

/// "abcdef" and "XY" from `s`, both waiting in `r`.
fn send2(p: &mut Probe, s: u32, r: u32, rport: [u8; 2]) {
    p.sendto(s, b"abcdef", rport);
    p.sendto(s, b"XY", rport);
    p.wait_read(r, GUARD);
}

fn receives(p: &mut Probe) {
    let (r, rport) = p.bound(false);
    let (s, sport) = p.bound(false);
    p.nonblock(r, 1);

    send2(p, s, r, rport);
    from_row(p, "recvfrom len 3 of 6", r, 3, 0, 16, sport);
    from_row(p, "the next recvfrom", r, 16, 0, 16, sport);
    from_row(p, "then", r, 16, 0, 16, sport);
    send2(p, s, r, rport);
    from_row(p, "recvfrom MSG_PEEK len 3 of 6", r, 3, MSG_PEEK, 16, sport);
    from_row(p, "recvfrom MSG_PEEK len 16", r, 16, MSG_PEEK, 16, sport);
    from_row(p, "recvfrom after the peeks", r, 16, 0, 16, sport);
    drop_all(p, r);
    send2(p, s, r, rport);
    from_row(p, "recvfrom len 0", r, 0, 0, 16, sport);
    from_row(p, "after len 0", r, 16, 0, 16, sport);
    drop_all(p, r);
    send2(p, s, r, rport);
    p.recv_row("recv len 3 of 6", r, 3, 0, 4);
    p.recv_row("recv the next", r, 16, 0, 3);
    send2(p, s, r, rport);
    fill(&mut p.ctx, BUF, 64, 0xcc);
    let (res, e) = p.call(|c| ws2_32::recvfrom(c, r, BUF, 16, 0, 0, 0));
    let buf = hex(&rd(&p.ctx, BUF, 7));
    p.push(format!(
        "recvfrom NULL from, NULL fromlen: ret {res} err {e} buf {buf}"
    ));
    drop_all(p, r);
    send2(p, s, r, rport);
    wr(&mut p.ctx, LEN, &16u32.to_le_bytes());
    let (res, e) = p.call(|c| ws2_32::recvfrom(c, r, BUF, 16, 0, 0, LEN));
    let alen = i32::from_le_bytes(rd(&p.ctx, LEN, 4).try_into().unwrap());
    p.push(format!(
        "recvfrom NULL from, fromlen 16: ret {res} err {e} len {alen}"
    ));
    drop_all(p, r);
    send2(p, s, r, rport);
    from_row(p, "recvfrom fromlen 8", r, 16, 0, 8, sport);
    from_row(p, "after fromlen 8", r, 16, 0, 16, sport);
    drop_all(p, r);
    send2(p, s, r, rport);
    from_row(p, "recvfrom fromlen 32", r, 16, 0, 32, sport);
    drop_all(p, r);
    send2(p, s, r, rport);
    p.row("recvfrom NULL buffer", |c| {
        ws2_32::recvfrom(c, r, 0, 16, 0, 0, 0)
    });
    from_row(p, "after NULL buffer", r, 16, 0, 16, sport);
    drop_all(p, r);
    send2(p, s, r, rport);
    from_row(p, "recvfrom MSG_OOB", r, 16, MSG_OOB, 16, sport);
    from_row(p, "recvfrom flag 0x100", r, 16, 0x100, 16, sport);
    drop_all(p, r);
    send2(p, s, r, rport);
    let left = fionread(p, r);
    p.push(format!("FIONREAD with 6 and 2 queued: {left}"));
    drop_all(p, r);

    let to = p.lo(rport);
    let a = p.data(b"a");
    sendto_row(p, "sendto len 0", s, a, 0, 0, to, 16);
    let res = p.wait_read(r, GUARD);
    p.push(format!("empty datagram: readable {res}"));
    let left = fionread(p, r);
    p.push(format!("empty datagram: FIONREAD {left}"));
    from_row(p, "recvfrom the empty datagram", r, 16, 0, 16, sport);
    from_row(p, "after the empty datagram", r, 16, 0, 16, sport);
    p.sendto(s, b"", rport);
    p.wait_read(r, GUARD);
    p.recv_row("recv len 16 of an empty datagram", r, 16, 0, 1);

    p.nonblock(r, 0);
    p.set(r, SOL_SOCKET, SO_RCVTIMEO, 300);
    let start = Instant::now();
    let (res, e) = p.call(|c| ws2_32::recvfrom(c, r, BUF, 16, 0, 0, 0));
    let word = if start.elapsed() < Duration::from_millis(200) {
        "before"
    } else {
        "within"
    };
    p.push(format!(
        "SO_RCVTIMEO 300: recvfrom: ret {res} err {e} {word} 200..5000 ms"
    ));
    p.sendto(s, b"t", rport);
    p.wait_read(r, GUARD);
    from_row(p, "recvfrom after the timeout", r, 16, 0, 16, sport);
    p.set(r, SOL_SOCKET, SO_RCVTIMEO, 0);
    let j = receiving(r, p.long());
    blocked(r, 1);
    let res = i32::from(returned(&j, 300));
    p.push(format!("blocking recvfrom, nothing there: returned {res}"));
    p.sendto(s, b"wake", rport);
    result(p, "blocking recvfrom woken by a datagram", j);
    p.close(r);
    p.close(s);
}

fn fionread(p: &mut Probe, s: u32) -> u32 {
    fill(&mut p.ctx, OPT, 4, 0xcc);
    ws2_32::ioctlsocket(&mut p.ctx, s, FIONREAD, OPT);
    u32::from_le_bytes(rd(&p.ctx, OPT, 4).try_into().unwrap())
}

fn connect_row(p: &mut Probe, name: &str, s: u32, at: u32) {
    p.row(name, |c| ws2_32::connect(c, s, at, 16));
}

fn connects(p: &mut Probe) {
    let (peer, pport) = p.bound(false);
    let (q, qport) = p.bound(false);
    let (other, oport) = p.bound(false);
    let u = p.udp();
    let to_p = p.lo(pport);
    connect_row(p, "udp connect unbound", u, to_p);
    let uport = p.port_of(u);
    p.name_row("udp getsockname connected", u, false, uport);
    p.name_row("udp getpeername", u, true, pport);
    p.nonblock(u, 1);
    let a = p.data(b"a");
    p.row("udp send connected", |c| ws2_32::send(c, u, a, 1, 0));
    p.wait_read(peer, GUARD);
    from_row(p, "peer got it", peer, 16, 0, 16, uport);
    let b = p.data(b"b");
    sendto_row(p, "udp sendto connected, NULL address", u, b, 1, 0, 0, 0);
    p.wait_read(peer, GUARD);
    from_row(p, "peer got that", peer, 16, 0, 16, uport);
    let to_other = p.lo(oport);
    let c1 = p.data(b"c");
    sendto_row(
        p,
        "udp sendto connected, other address",
        u,
        c1,
        1,
        0,
        to_other,
        16,
    );
    let got = p.wait_read(other, GUARD);
    let not = p.wait_read(peer, 100);
    p.push(format!("the other address got it {got}, the peer {not}"));
    drop_all(p, other);
    drop_all(p, peer);
    p.sendto(other, b"no", uport);
    let res = p.wait_read(u, 300);
    p.push(format!(
        "datagram from a third socket to a connected one: readable {res}"
    ));
    from_row(p, "recvfrom then", u, 16, 0, 16, oport);
    p.sendto(peer, b"ok", uport);
    p.wait_read(u, GUARD);
    from_row(p, "datagram from the peer", u, 16, 0, 16, pport);
    let to_q = p.lo(qport);
    connect_row(p, "udp connect again to another", u, to_q);
    p.name_row("udp getpeername after that", u, true, qport);
    p.name_row("udp getsockname after that", u, false, uport);
    let zero = p.lo([0, 0]);
    connect_row(p, "udp connect port 0", u, zero);
    p.name_row("udp getpeername after port 0", u, true, qport);
    let to_q = p.lo(qport);
    ws2_32::connect(&mut p.ctx, u, to_q, 16);
    let any = p.at(0, [0, 0]);
    connect_row(p, "udp connect 0.0.0.0:0", u, any);
    p.name_row("udp getpeername after 0.0.0.0:0", u, true, qport);
    let a = p.data(b"a");
    p.row("udp send after 0.0.0.0:0", |c| ws2_32::send(c, u, a, 1, 0));
    let to_q = p.lo(qport);
    ws2_32::connect(&mut p.ctx, u, to_q, 16);
    fill(&mut p.ctx, RAW, 16, 0);
    connect_row(p, "udp connect AF_UNSPEC", u, RAW);
    p.name_row("udp getpeername after AF_UNSPEC", u, true, qport);
    let a = p.data(b"a");
    p.row("udp send after AF_UNSPEC", |c| ws2_32::send(c, u, a, 1, 0));
    p.name_row("udp getsockname after AF_UNSPEC", u, false, uport);
    p.sendto(other, b"yes", uport);
    let res = p.wait_read(u, 1000);
    p.push(format!("datagram after disconnect: readable {res}"));
    drop_all(p, u);
    p.close(u);

    let (u, uport) = p.bound(false);
    p.nonblock(u, 1);
    p.sendto(other, b"early", uport);
    p.wait_read(u, GUARD);
    let to_p = p.lo(pport);
    ws2_32::connect(&mut p.ctx, u, to_p, 16);
    from_row(p, "queued from a third before connect", u, 16, 0, 16, oport);
    p.close(u);
    p.close(peer);
    p.close(q);
    p.close(other);
}

fn reset_ctl(p: &mut Probe, name: &str, s: u32, on: u32) {
    wr(&mut p.ctx, OPT, &on.to_le_bytes());
    fill(&mut p.ctx, OPT_LEN, 4, 0xcc);
    let (r, e) = p.call(|c| ws2_32::WSAIoctl(c, s, SIO_UDP_CONNRESET, OPT, 4, 0, 0, OPT_LEN, 0, 0));
    let n = u32::from_le_bytes(rd(&p.ctx, OPT_LEN, 4).try_into().unwrap());
    p.push(format!("{name}: ret {r} err {e} bytes {n:08x}"));
}

fn closed_port(p: &mut Probe) {
    let (gone, dead) = p.bound(false);
    p.close(gone);
    let (live, pport) = p.bound(false);
    for (i, mode) in ["default", "CONNRESET off", "CONNRESET on", "connected"]
        .iter()
        .enumerate()
    {
        let n = |what: &str| format!("{mode}: {what}");
        let (u, uport) = p.bound(false);
        p.nonblock(u, 1);
        if i == 1 {
            reset_ctl(p, "SIO_UDP_CONNRESET FALSE", u, 0);
        }
        if i == 2 {
            reset_ctl(p, "SIO_UDP_CONNRESET FALSE first", u, 0);
            reset_ctl(p, "SIO_UDP_CONNRESET TRUE", u, 1);
        }
        let to_dead = p.lo(dead);
        if i == 3 {
            ws2_32::connect(&mut p.ctx, u, to_dead, 16);
        }
        let a = p.data(b"a");
        sendto_row(p, &n("send to a closed port"), u, a, 1, 0, to_dead, 16);
        p.wait_read(u, 500);
        p.sel3(&n("select then"), u, 0);
        from_row(p, &n("recvfrom"), u, 16, 0, 16, dead);
        from_row(p, &n("recvfrom again"), u, 16, 0, 16, dead);

        p.sendto(u, b"a", dead);
        sleep(200);
        let to = p.lo(if i == 3 { dead } else { pport });
        let b = p.data(b"b");
        sendto_row(
            p,
            &n("a second sendto with the report unread"),
            u,
            b,
            1,
            0,
            to,
            16,
        );
        sleep(200);
        drop_all(p, u);
        p.sendto(u, b"a", dead);
        p.sendto(live, b"live", uport);
        sleep(200);
        from_row(p, &n("report and a datagram: first"), u, 16, 0, 16, pport);
        from_row(p, &n("report and a datagram: second"), u, 16, 0, 16, pport);
        p.close(u);
        drop_all(p, live);
    }
    p.close(live);
}

fn sizes(p: &mut Probe) {
    // Zeros, and room for them.
    const BIG: u32 = 0x20000;
    const GOT: u32 = 0x40000;
    let (r, rport) = p.bound(false);
    let (s, _) = p.bound(false);
    p.set(r, SOL_SOCKET, SO_RCVBUF, 1 << 20);
    p.nonblock(r, 1);
    let (res, e, v, len) = p.get(s, SOL_SOCKET, SO_MAX_MSG_SIZE);
    p.push(format!(
        "SO_MAX_MSG_SIZE: ret {res} err {e} value {v} len {len}"
    ));
    for (i, n) in [65507, 65508, 65536, 70000].into_iter().enumerate() {
        let to = p.lo(rport);
        sendto_row(p, &format!("sendto {n} bytes"), s, BIG, n, 0, to, 16);
        p.wait_read(r, if i > 0 { 200 } else { GUARD });
        let got = ws2_32::recvfrom(&mut p.ctx, r, GOT, 70000, 0, 0, 0);
        p.push(format!("recvfrom after {n}: ret {got} err 4660"));
    }
    p.close(r);
    p.close(s);
}

fn broadcasts(p: &mut Probe) {
    let (s, port) = p.bound(false);
    let (res, e, v, len) = p.get(s, SOL_SOCKET, SO_BROADCAST);
    p.push(format!(
        "SO_BROADCAST as created: ret {res} err {e} value {v} len {len}"
    ));
    let a = p.data(b"a");
    let all = p.at(0xffff_ffff, port);
    sendto_row(
        p,
        "sendto 255.255.255.255 without SO_BROADCAST",
        s,
        a,
        1,
        0,
        all,
        16,
    );
    let local = p.at(0x7fff_ffff, port);
    sendto_row(
        p,
        "sendto 127.255.255.255 without SO_BROADCAST",
        s,
        a,
        1,
        0,
        local,
        16,
    );
    connect_row(p, "connect 255.255.255.255 without SO_BROADCAST", s, all);
    p.row("send then", |c| ws2_32::send(c, s, a, 1, 0));
    p.name_row("getpeername then", s, true, port);
    p.close(s);
}

/// Calls that could end the program.
fn last(p: &mut Probe) {
    let (r, rport) = p.bound(false);
    let (s, sport) = p.bound(false);
    p.nonblock(r, 1);
    send2(p, s, r, rport);
    fill(&mut p.ctx, OUT, 16, 0xcc);
    let (res, e) = p.call(|c| ws2_32::recvfrom(c, r, BUF, 16, 0, OUT, 0));
    let addr = addr_text(&p.ctx, OUT, sport);
    p.push(format!(
        "recvfrom from, NULL fromlen: ret {res} err {e}{addr}"
    ));
    from_row(p, "after NULL fromlen", r, 16, 0, 16, sport);
    let to = p.lo(rport);
    let a = p.data(b"a");
    sendto_row(p, "sendto tolen -1", s, a, 1, 0, to, -1);
    p.close(r);
    p.close(s);
}

fn vectored(p: &mut Probe) {
    let (r, rport) = p.bound(false);
    let (s, sport) = p.bound(false);
    p.nonblock(r, 1);
    wr(&mut p.ctx, SRC, b"abcdef");
    let to = p.lo(rport);
    let v = p.wsabufs(&[(SRC, 2), (SRC + 2, 4)]);
    // Send `count` buffers to `to`; the row with the count of bytes sent.
    let send = |p: &mut Probe, name: &str, count: u32, to: u32, tolen: i32| {
        fill(&mut p.ctx, COUNT, 4, 0xcc);
        let (ret, e) = p.call(|x| ws2_32::WSASendTo(x, s, v, count, COUNT, 0, to, tolen, 0, 0));
        let n = p.word(COUNT);
        p.push(format!("{name}: ret {ret} err {e} n {n:08x}"));
    };
    send(p, "WSASendTo 2+4", 2, to, 16);
    p.row("WSASendTo NULL count", |x| {
        ws2_32::WSASendTo(x, s, v, 2, 0, 0, to, 16, 0, 0)
    });
    send(p, "WSASendTo count 0", 0, to, 16);
    send(p, "WSASendTo no address, unconnected", 2, 0, 0);
    sleep(100);
    while ws2_32::recv(&mut p.ctx, r, BUF, 64, 0) >= 0 {}
    for (i, name) in [
        "WSARecvFrom 3+5 of 6",
        "WSARecvFrom 3 of 6",
        "WSARecvFrom nothing there",
    ]
    .into_iter()
    .enumerate()
    {
        if i < 2 {
            p.sendto(s, b"abcdef", rport);
            p.wait_read(r, GUARD);
        }
        let v = p.wsabufs(&[(B1, 3), (B2, 5)]);
        fill(&mut p.ctx, B1, 3, 0xcc);
        fill(&mut p.ctx, B2, 5, 0xcc);
        fill(&mut p.ctx, OUT, 16, 0xcc);
        wr(&mut p.ctx, LEN, &16u32.to_le_bytes());
        fill(&mut p.ctx, COUNT, 4, 0xcc);
        wr(&mut p.ctx, FLAGS, &0u32.to_le_bytes());
        let count = if i == 1 { 1 } else { 2 };
        let (ret, e) =
            p.call(|x| ws2_32::WSARecvFrom(x, r, v, count, COUNT, FLAGS, OUT, LEN, 0, 0));
        let row = format!(
            "{name}: ret {ret} err {e} n {:08x} flags {:08x} buf {}{} len {}{}",
            p.word(COUNT),
            p.word(FLAGS),
            hex(&rd(&p.ctx, B1, 3)),
            hex(&rd(&p.ctx, B2, 5)),
            p.word(LEN),
            addr_text(&p.ctx, OUT, sport)
        );
        p.push(row);
    }
    p.close(r);
    p.close(s);
}

const SKIP: &[&str] = &[
    // Ours answers at once (below), so nothing is left blocked.
    "recvfrom unbound blocking: still",
];

const DIFFERS: &[(&str, &str)] = &[
    // Microsoft: FIONREAD on a datagram socket is the total queued, not the first one's size.
    (
        "FIONREAD with 6 and 2 queued:",
        "FIONREAD with 6 and 2 queued: 8",
    ),
    // Microsoft: recvfrom and recv, a socket not bound is WSAEINVAL.
    (
        "recvfrom unbound non-blocking:",
        "recvfrom unbound non-blocking: ret -1 err 10022 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    (
        "recv unbound non-blocking:",
        "recv unbound non-blocking: ret -1 err 10022 buf cc",
    ),
    // Microsoft: recvfrom, a fromlen too small is WSAEFAULT.
    (
        "recvfrom fromlen 8:",
        "recvfrom fromlen 8: ret -1 err 10014 buf 616263646566cccc len 8 family ffffcccc port other addr cccccccc zero cc",
    ),
    // Microsoft: recvfrom, WSAECONNRESET for a closed port, unless SIO_UDP_CONNRESET is off.
    (
        "default: select then:",
        "default: select then: ret 2 err 0 read 1 write 1 except 0",
    ),
    (
        "default: recvfrom:",
        "default: recvfrom: ret -1 err 10054 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    (
        "default: report and a datagram: first:",
        "default: report and a datagram: first: ret -1 err 10054 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    (
        "default: report and a datagram: second:",
        "default: report and a datagram: second: ret 4 err 0 buf 6c697665cccccccc len 16 family 0002 port same addr 7f000001 zero 0",
    ),
    (
        "CONNRESET on: select then:",
        "CONNRESET on: select then: ret 2 err 0 read 1 write 1 except 0",
    ),
    (
        "CONNRESET on: recvfrom:",
        "CONNRESET on: recvfrom: ret -1 err 10054 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    (
        "CONNRESET on: report and a datagram: first:",
        "CONNRESET on: report and a datagram: first: ret -1 err 10054 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    (
        "CONNRESET on: report and a datagram: second:",
        "CONNRESET on: report and a datagram: second: ret 4 err 0 buf 6c697665cccccccc len 16 family 0002 port same addr 7f000001 zero 0",
    ),
    (
        "connected: select then:",
        "connected: select then: ret 2 err 0 read 1 write 1 except 0",
    ),
    (
        "connected: recvfrom:",
        "connected: recvfrom: ret -1 err 10054 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    (
        "connected: report and a datagram: first:",
        "connected: report and a datagram: first: ret -1 err 10054 buf cccccccccccccccc len 16 family ffffcccc port other addr cccccccc zero cc",
    ),
    // The recorded implementation loses both datagrams; ours checks fromlen before it takes one.
    (
        "after NULL fromlen:",
        "after NULL fromlen: ret 6 err 0 buf 616263646566cccc len 16 family 0002 port same addr 7f000001 zero 0",
    ),
];

fn replay(long: bool, recording: &str) {
    let mut p = Probe::caller(long);
    sends(&mut p);
    receives(&mut p);
    connects(&mut p);
    closed_port(&mut p);
    sizes(&mut p);
    broadcasts(&mut p);
    vectored(&mut p);
    last(&mut p);
    p.compare(recording, SKIP, DIFFERS);
}

#[test]
fn sock_udp() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_udp"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                false,
                include_str!("../kernel32/testdata/sock_udp.wine.txt"),
            )
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn sock_udp_w64() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_udp_w64"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                true,
                include_str!("../kernel32/testdata/sock_udp.w64.wine.txt"),
            )
        },
    );
}
