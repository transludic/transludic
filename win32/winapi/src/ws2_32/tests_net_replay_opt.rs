//! kernel32/testdata/sock_opt.wine.txt and its 64-bit twin, replayed: the probe's calls in its
//! order (options on a TCP, a UDP and a listening socket, pointers, two sockets on one port,
//! ioctls, WSAIoctl, wsock32's option numbers, lengths).

use super::tests_net_replay::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::{ws2_32, wsock32};

const SOL: i32 = 0xffff;
const TCP: i32 = 6;
const UDP: i32 = 17;
const IP: i32 = 0;
const SO_REUSEADDR: i32 = 4;
const SO_EXCLUSIVE: i32 = !SO_REUSEADDR;
const SO_KEEPALIVE: i32 = 8;
const SO_TYPE: i32 = 0x1008;
const SO_CONNECT_TIME: i32 = 0x700c;
const SIOCATMARK: i32 = 0x4004_7307;
const FIOASYNC: i32 = 0x8004_667du32 as i32;
const SIO_KEEPALIVE_VALS: u32 = 0x9800_0004;
const SIO_UDP_CONNRESET: u32 = 0x9800_000c;

/// The 4-byte value window of a get (16 of the 24 bytes are the option's), and set's value.
const VAL: u32 = 0x14000;
const VAL_LEN: u32 = 0x14020;
const INPUT: u32 = 0x14100;
const OUTPUT: u32 = 0x14200;
const COUNT: u32 = 0x14300;

/// name, level, option, the value set, whether the value as created depends on the machine.
type Row = (&'static str, i32, i32, u32, bool);

const OPTIONS: [Row; 41] = [
    ("SO_DEBUG", SOL, 0x1, 1, false),
    ("SO_ACCEPTCONN", SOL, 0x2, 1, false),
    ("SO_REUSEADDR", SOL, SO_REUSEADDR, 1, false),
    ("SO_KEEPALIVE", SOL, SO_KEEPALIVE, 1, false),
    ("SO_DONTROUTE", SOL, 0x10, 1, false),
    ("SO_BROADCAST", SOL, 0x20, 1, false),
    ("SO_USELOOPBACK", SOL, 0x40, 1, false),
    ("SO_LINGER", SOL, 0x80, 0x0007_0001, false),
    ("SO_OOBINLINE", SOL, 0x100, 1, false),
    ("SO_DONTLINGER", SOL, !0x80, 0, false),
    ("SO_EXCLUSIVEADDRUSE", SOL, SO_EXCLUSIVE, 1, false),
    ("SO_SNDBUF", SOL, 0x1001, 32768, true),
    ("SO_RCVBUF", SOL, 0x1002, 32768, true),
    ("SO_SNDLOWAT", SOL, 0x1003, 4, false),
    ("SO_RCVLOWAT", SOL, 0x1004, 4, false),
    ("SO_SNDTIMEO", SOL, 0x1005, 1234, false),
    ("SO_RCVTIMEO", SOL, 0x1006, 1234, false),
    ("SO_ERROR", SOL, 0x1007, 5, false),
    ("SO_TYPE", SOL, SO_TYPE, 5, false),
    ("SO_MAX_MSG_SIZE", SOL, 0x2003, 5, false),
    ("SO_CONDITIONAL_ACCEPT", SOL, 0x3002, 1, false),
    ("SO_RANDOMIZE_PORT", SOL, 0x3005, 1, false),
    ("SO_MAXDG", SOL, 0x7009, 5, false),
    ("SO_MAXPATHDG", SOL, 0x700a, 5, false),
    ("SO_OPENTYPE", SOL, 0x7008, 0x20, false),
    ("SO_CONNECT_TIME", SOL, SO_CONNECT_TIME, 5, false),
    ("TCP_NODELAY", TCP, 1, 1, false),
    ("TCP_EXPEDITED_1122", TCP, 2, 1, false),
    ("TCP_KEEPALIVE", TCP, 3, 30, false),
    ("TCP_MAXSEG", TCP, 4, 512, true),
    ("TCP_MAXRT", TCP, 5, 9, false),
    ("TCP_KEEPCNT", TCP, 16, 3, false),
    ("TCP_KEEPINTVL", TCP, 17, 3, false),
    ("IP_OPTIONS", IP, 1, 0, false),
    ("IP_HDRINCL", IP, 2, 1, false),
    ("IP_TOS", IP, 3, 8, false),
    ("IP_TTL", IP, 4, 9, false),
    ("IP_MULTICAST_TTL", IP, 10, 3, false),
    ("IP_MULTICAST_LOOP", IP, 11, 0, false),
    ("IP_DONTFRAGMENT", IP, 14, 1, false),
    ("IP_PKTINFO", IP, 19, 1, false),
];

fn word(p: &Probe, at: u32) -> u32 {
    u32::from_le_bytes(rd(&p.ctx, at, 4).try_into().unwrap())
}

fn put(p: &mut Probe, at: u32, v: u32) {
    wr(&mut p.ctx, at, &v.to_le_bytes());
}

/// getsockopt into a 0xcc window said to hold 16 bytes.
fn get_part(p: &mut Probe, s: u32, level: i32, name: i32, host: bool) -> String {
    fill(&mut p.ctx, VAL, 24, 0xcc);
    put(p, VAL_LEN, 16);
    let (r, e) = p.call(|c| ws2_32::getsockopt(c, s, level, name, VAL, VAL_LEN));
    let len = word(p, VAL_LEN) as i32;
    let mut text = format!("get {r} err {e} len {len}");
    if r == 0 && host {
        let v = word(p, VAL);
        text += if v != 0 { " value nonzero" } else { " value 0" };
    } else {
        text += &format!(" v {}", hex(&rd(&p.ctx, VAL, 8)));
    }
    text
}

fn table(p: &mut Probe) {
    for (kind, name) in ["tcp", "udp", "listener"].iter().enumerate() {
        for (option, level, opt, value, host) in OPTIONS {
            let s = match kind {
                0 => p.tcp(),
                1 => p.udp(),
                _ => p.listener().0,
            };
            let before = get_part(p, s, level, opt, host);
            put(p, INPUT, value);
            let (r, e) = p.call(|c| ws2_32::setsockopt(c, s, level, opt, INPUT, 4));
            // A buffer size the program set reads back as set.
            let after = get_part(p, s, level, opt, host && (r != 0 || opt == 4));
            let mut row = format!("{name} {option}: {before} | set {r} err {e} | {after}");
            if opt == !0x80 || opt == SO_EXCLUSIVE {
                fill(&mut p.ctx, VAL, 8, 0xcc);
                put(p, VAL_LEN, 4);
                if ws2_32::getsockopt(&mut p.ctx, s, SOL, SO_LINGER, VAL, VAL_LEN) == 0 {
                    row += &format!(" | linger {}", hex(&rd(&p.ctx, VAL, 4)));
                }
            }
            p.push(row);
            p.close(s);
        }
    }
}

fn pointers(p: &mut Probe) {
    let s = p.tcp();
    put(p, INPUT, 1);
    let get = |p: &mut Probe, name: &str, s: u32, level: i32, opt: i32, at: u32, len: u32| {
        fill(&mut p.ctx, VAL, 16, 0xcc);
        put(p, VAL_LEN, 4);
        let (r, e) = p.call(|c| ws2_32::getsockopt(c, s, level, opt, at, len));
        let n = word(p, VAL_LEN) as i32;
        let v = hex(&rd(&p.ctx, VAL, 4));
        p.push(format!("{name}: ret {r} err {e} len {n} v {v}"));
    };
    for (name, level, opt) in [
        ("getsockopt unknown option", SOL, 0x7777),
        ("getsockopt unknown level", 12345, 1),
        ("getsockopt unknown TCP option", TCP, 0x7777),
        ("getsockopt unknown IP option", IP, 0x7777),
        ("getsockopt UDP level on tcp", UDP, 1),
    ] {
        get(p, name, s, level, opt, VAL, VAL_LEN);
    }
    for (name, level, opt, at, len) in [
        ("setsockopt unknown option", SOL, 0x7777, INPUT, 4),
        ("setsockopt unknown level", 12345, 1, INPUT, 4),
        ("setsockopt NULL value len 4", SOL, SO_KEEPALIVE, 0, 4),
        ("setsockopt NULL value len 0", SOL, SO_KEEPALIVE, 0, 0),
        ("setsockopt NULL value SO_LINGER", SOL, SO_LINGER, 0, 4),
    ] {
        p.row(name, |c| ws2_32::setsockopt(c, s, level, opt, at, len));
    }
    get(p, "getsockopt NULL value", s, SOL, SO_TYPE, 0, VAL_LEN);
    get(p, "getsockopt NULL length", s, SOL, SO_TYPE, VAL, 0);
    p.close(s);
    get(p, "getsockopt closed socket", s, SOL, SO_TYPE, VAL, VAL_LEN);
    p.row("setsockopt closed socket", |c| {
        ws2_32::setsockopt(c, s, SOL, SO_KEEPALIVE, INPUT, 4)
    });
}

/// 0 no option, 1 SO_REUSEADDR, 2 SO_EXCLUSIVEADDRUSE.
fn set_share(p: &mut Probe, s: u32, which: usize) -> u32 {
    if which == 0 {
        return 0;
    }
    let option = if which == 1 {
        SO_REUSEADDR
    } else {
        SO_EXCLUSIVE
    };
    put(p, INPUT, 1);
    let (r, e) = p.call(|c| ws2_32::setsockopt(c, s, SOL, option, INPUT, 4));
    if r != 0 { e } else { 0 }
}

/// Two sockets on one port.
#[allow(clippy::too_many_arguments)]
fn share(
    p: &mut Probe,
    tag: &str,
    stream: bool,
    first: usize,
    second: usize,
    ips: (u32, u32),
    listen_first: bool,
    late: bool,
) {
    const NAMES: [&str; 3] = ["none", "reuse", "exclusive"];
    let mut pair = [0; 2];
    for s in &mut pair {
        *s = if stream { p.tcp() } else { p.udp() };
    }
    let [a, b] = pair;
    let mut s1 = 0;
    if !late {
        s1 = set_share(p, a, first);
    }
    let at = p.at(ips.0, [0, 0]);
    let (b1, e1) = p.call(|c| ws2_32::bind(c, a, at, 16));
    if late {
        s1 = set_share(p, a, first);
    }
    let port = p.port_of(a);
    let (l1, el1) = if listen_first {
        p.call(|c| ws2_32::listen(c, a, 2))
    } else {
        (0, 0)
    };
    let s2 = set_share(p, b, second);
    let at = p.at(ips.1, port);
    let (b2, e2) = p.call(|c| ws2_32::bind(c, b, at, 16));
    let (l2, el2) = if b2 == 0 && stream {
        p.call(|c| ws2_32::listen(c, b, 2))
    } else {
        (0, 0)
    };
    p.push(format!(
        "{} {tag} {} then {}: set {s1} bind {b1} err {e1} listen {l1} err {el1} | \
         set {s2} bind {b2} err {e2} listen {l2} err {el2}",
        if stream { "tcp" } else { "udp" },
        NAMES[first],
        NAMES[second],
    ));
    p.close(a);
    p.close(b);
}

fn reuse(p: &mut Probe) {
    let lo = LOCALHOST;
    for first in 0..3 {
        for second in 0..3 {
            share(p, "lo/lo", false, first, second, (lo, lo), false, false);
            share(
                p,
                "lo/lo bound",
                true,
                first,
                second,
                (lo, lo),
                false,
                false,
            );
            share(
                p,
                "lo/lo listening",
                true,
                first,
                second,
                (lo, lo),
                true,
                false,
            );
            share(p, "any/lo", false, first, second, (0, lo), false, false);
            share(p, "lo/any", true, first, second, (lo, 0), true, false);
        }
    }
    for first in 1..3 {
        for second in 0..3 {
            share(
                p,
                "set after bind",
                false,
                first,
                second,
                (lo, lo),
                false,
                true,
            );
            share(
                p,
                "set after bind",
                true,
                first,
                second,
                (lo, lo),
                true,
                true,
            );
        }
    }
    let s = p.tcp();
    for (name, option, value) in [
        ("SO_REUSEADDR 1", SO_REUSEADDR, 1),
        ("then SO_EXCLUSIVEADDRUSE 1", SO_EXCLUSIVE, 1),
        ("SO_REUSEADDR 0", SO_REUSEADDR, 0),
        ("SO_EXCLUSIVEADDRUSE 1", SO_EXCLUSIVE, 1),
        ("then SO_REUSEADDR 1", SO_REUSEADDR, 1),
    ] {
        put(p, INPUT, value);
        p.row(name, |c| ws2_32::setsockopt(c, s, SOL, option, INPUT, 4));
    }
    p.close(s);
}

/// getsockopt of an int: the row without its end.
fn int_row(p: &mut Probe, s: u32, option: i32) -> (i32, u32, i32, u32) {
    p.get(s, SOL, option)
}

fn connect_time(p: &mut Probe, name: &str, s: u32) {
    let (r, e, v, len) = int_row(p, s, SO_CONNECT_TIME);
    let value = match v {
        -1 => "ffffffff",
        v if v == 0xccccccccu32 as i32 => "cc",
        0..30 => "small",
        _ => "other",
    };
    p.push(format!("{name}: ret {r} err {e} value {value} len {len}"));
}

fn states(p: &mut Probe) {
    let (l, port) = p.listener();
    let c = p.tcp();
    let at = p.lo(port);
    ws2_32::connect(&mut p.ctx, c, at, 16);
    p.wait_read(l, 3000);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    connect_time(p, "SO_CONNECT_TIME listener", l);
    p.close(a);
    p.close(c);

    let (refuser, dead) = p.bound(true);
    let c = p.tcp();
    let at = p.lo(dead);
    ws2_32::connect(&mut p.ctx, c, at, 16);
    for name in [
        "SO_ERROR after blocking refused",
        "SO_ERROR after blocking refused, again",
    ] {
        let (r, e, v, _) = int_row(p, c, SO_ERROR);
        p.push(format!("{name}: ret {r} err {e} value {v}"));
    }
    p.close(c);
    let c = p.tcp();
    p.nonblock(c, 1);
    let at = p.lo(dead);
    ws2_32::connect(&mut p.ctx, c, at, 16);
    p.wait_for(c, 2, 5000);
    put(p, INPUT, 0);
    p.row("setsockopt SO_ERROR with one pending", |x| {
        ws2_32::setsockopt(x, c, SOL, SO_ERROR, INPUT, 4)
    });
    let (r, e, v, _) = int_row(p, c, SO_ERROR);
    p.push(format!("SO_ERROR after that: ret {r} err {e} value {v}"));
    p.close(c);
    p.close(refuser);
    p.close(l);
}

fn ioctl_row(p: &mut Probe, name: &str, s: u32, cmd: i32, value: u32) {
    put(p, INPUT, value);
    let (r, e) = p.call(|c| ws2_32::ioctlsocket(c, s, cmd, INPUT));
    let v = word(p, INPUT);
    p.push(format!("{name}: ret {r} err {e} value {v:08x}"));
}

fn ioctls(p: &mut Probe) {
    const CC: u32 = 0xcccc_cccc;
    let s = p.tcp();
    ioctl_row(p, "FIONBIO 1", s, FIONBIO, 1);
    p.recv_row("recv unconnected after FIONBIO 1", s, 4, 0, 1);
    ioctl_row(p, "FIONBIO 2", s, FIONBIO, 2);
    ioctl_row(p, "FIONBIO 0", s, FIONBIO, 0);
    p.row("FIONBIO NULL", |c| ws2_32::ioctlsocket(c, s, FIONBIO, 0));
    ioctl_row(p, "FIONREAD unconnected", s, FIONREAD, CC);
    p.row("FIONREAD NULL", |c| ws2_32::ioctlsocket(c, s, FIONREAD, 0));
    ioctl_row(p, "SIOCATMARK unconnected", s, SIOCATMARK, CC);
    ioctl_row(p, "FIOASYNC 1", s, FIOASYNC, 1);
    ioctl_row(p, "unknown ioctl 0x12345678", s, 0x1234_5678, 1);
    ioctl_row(p, "unknown ioctl 0", s, 0, 1);
    p.close(s);
    ioctl_row(p, "ioctlsocket closed socket", s, FIONREAD, CC);
    p.row("ioctlsocket closed socket NULL", |c| {
        ws2_32::ioctlsocket(c, s, FIONREAD, 0)
    });

    let (l, port) = p.listener();
    ioctl_row(p, "FIONREAD listener", l, FIONREAD, CC);
    let c = p.tcp();
    let at = p.lo(port);
    ws2_32::connect(&mut p.ctx, c, at, 16);
    p.wait_read(l, GUARD);
    ioctl_row(p, "FIONREAD listener, one pending", l, FIONREAD, CC);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    ioctl_row(p, "FIONREAD nothing", a, FIONREAD, CC);
    ioctl_row(p, "SIOCATMARK nothing", a, SIOCATMARK, CC);
    p.send(c, b"0123456789", 0);
    p.wait_read(a, GUARD);
    sleep(50);
    ioctl_row(p, "FIONREAD 10 bytes", a, FIONREAD, CC);
    p.close(c);
    sleep(100);
    ioctl_row(p, "FIONREAD 10 bytes, peer closed", a, FIONREAD, CC);
    ws2_32::recv(&mut p.ctx, a, BUF, 64, 0);
    ioctl_row(p, "FIONREAD at end of stream", a, FIONREAD, CC);
    p.close(a);
    p.close(l);

    let (u, port) = p.bound(false);
    let s = p.udp();
    ioctl_row(p, "udp FIONREAD nothing", u, FIONREAD, CC);
    ioctl_row(p, "udp SIOCATMARK", u, SIOCATMARK, CC);
    p.sendto(s, b"abcde", port);
    p.sendto(s, b"fghijkl", port);
    p.wait_read(u, GUARD);
    sleep(50);
    ioctl_row(p, "udp FIONREAD 5 and 7", u, FIONREAD, CC);
    p.close(s);
    p.close(u);
}

/// WSAIoctl: the input at INPUT, the output at OUTPUT, the count (preset 0xcc) if asked for.
fn wsa_row(
    p: &mut Probe,
    name: &str,
    s: u32,
    code: u32,
    input: (u32, u32),
    output: (u32, u32),
    count: bool,
) {
    put(p, COUNT, 0xcccc_cccc);
    let returned = if count { COUNT } else { 0 };
    let (r, e) = p.call(|c| {
        ws2_32::WSAIoctl(
            c, s, code, input.0, input.1, output.0, output.1, returned, 0, 0,
        )
    });
    let n = word(p, COUNT);
    p.push(format!("{name}: ret {r} err {e} bytes {n:08x}"));
}

/// Room for the interface list.
const LIST: u32 = 0x15000;

fn interface_rows(p: &mut Probe, s: u32) {
    const SIO_GET_INTERFACE_LIST: u32 = 0x4004_747f;
    for size in [0, 1, 75, 76, 2048] {
        let name = format!("SIO_GET_INTERFACE_LIST out {size}");
        wsa_row(
            p,
            &name,
            s,
            SIO_GET_INTERFACE_LIST,
            (0, 0),
            (LIST, size),
            true,
        );
    }
    put(p, COUNT, 0);
    fill(&mut p.ctx, LIST, 2048, 0xcc);
    let (r, _) =
        p.call(|c| ws2_32::WSAIoctl(c, s, SIO_GET_INTERFACE_LIST, 0, 0, LIST, 2048, COUNT, 0, 0));
    let n = word(p, COUNT);
    p.push(format!(
        "interface list: ret {r} entries {} rest {}",
        n / 76,
        n % 76
    ));
    for k in 0..(n / 76).min(8) {
        let info = rd(&p.ctx, LIST + 76 * k, 76);
        // The address's first byte.
        if info.get(8) == Some(&127) {
            p.push(format!(
                "loopback flags {:08x} address {} broadcast {} netmask {}",
                word(p, LIST + 76 * k),
                hex(&info[4..28]),
                hex(&info[28..52]),
                hex(&info[52..76])
            ));
        }
    }
    wsa_row(
        p,
        "SIO_GET_INTERFACE_LIST NULL count",
        s,
        SIO_GET_INTERFACE_LIST,
        (0, 0),
        (LIST, 2048),
        false,
    );
}

fn wsa_ioctls(p: &mut Probe) {
    let s = p.udp();
    let t = p.tcp();
    // struct tcp_keepalive {1, 1000, 1000}.
    for (i, v) in [1u32, 1000, 1000].into_iter().enumerate() {
        put(p, INPUT + 4 * i as u32, v);
    }
    let none = (0, 0);
    interface_rows(p, s);
    wsa_row(
        p,
        "SIO_KEEPALIVE_VALS in 8",
        t,
        SIO_KEEPALIVE_VALS,
        (INPUT, 8),
        none,
        true,
    );
    wsa_row(
        p,
        "SIO_KEEPALIVE_VALS udp",
        s,
        SIO_KEEPALIVE_VALS,
        (INPUT, 12),
        none,
        true,
    );
    put(p, OUTPUT, 0);
    wsa_row(
        p,
        "SIO_UDP_CONNRESET in 1",
        s,
        SIO_UDP_CONNRESET,
        (OUTPUT, 1),
        none,
        true,
    );
    wsa_row(
        p,
        "SIO_UDP_CONNRESET in 8",
        s,
        SIO_UDP_CONNRESET,
        (INPUT, 8),
        none,
        true,
    );
    wsa_row(
        p,
        "SIO_UDP_CONNRESET tcp",
        t,
        SIO_UDP_CONNRESET,
        (OUTPUT, 4),
        none,
        true,
    );
    put(p, VAL, 1);
    let v = (VAL, 4);
    let nbio = FIONBIO as u32;
    let nread = FIONREAD as u32;
    wsa_row(p, "WSAIoctl FIONBIO in 4", s, nbio, v, none, true);
    wsa_row(p, "WSAIoctl FIONBIO in 2", s, nbio, (VAL, 2), none, true);
    wsa_row(p, "WSAIoctl FIONBIO NULL count", s, nbio, v, none, false);
    wsa_row(p, "WSAIoctl FIONREAD out 4", s, nread, none, v, true);
    wsa_row(p, "WSAIoctl FIONREAD out 2", s, nread, none, (VAL, 2), true);
    wsa_row(p, "WSAIoctl unknown", s, 0x1234_5678, none, none, true);
    p.close(s);
    p.close(t);
}

/// The IP option `old` through wsock32 and `new` through ws2_32.
fn get_both(p: &mut Probe, name: &str, s: u32, old: u32, new: i32) {
    put(p, VAL, 0xcccc_cccc);
    put(p, VAL_LEN, 4);
    let (ra, ea) = p.call(|c| wsock32::getsockopt(c, s, 0, old, VAL, VAL_LEN));
    let (al, a) = (word(p, VAL_LEN), word(p, VAL) as i32);
    put(p, VAL, 0xcccc_cccc);
    put(p, VAL_LEN, 4);
    let (rb, eb) = p.call(|c| ws2_32::getsockopt(c, s, IP, new, VAL, VAL_LEN));
    let (bl, b) = (word(p, VAL_LEN), word(p, VAL) as i32);
    p.push(format!(
        "{name}: wsock32 {old} -> {ra} err {ea} len {al} value {a} | \
         ws2_32 {new} -> {rb} err {eb} len {bl} value {b}"
    ));
}

fn ws1_numbers(p: &mut Probe) {
    p.push("wsock32 has setsockopt 1 getsockopt 1");
    for (option, old, new, value) in [
        ("IP_TOS", 8, 3, 8u32),
        ("IP_TTL", 7, 4, 11),
        ("IP_MULTICAST_TTL", 3, 10, 5),
        ("IP_MULTICAST_LOOP", 4, 11, 0),
        ("IP_DONTFRAGMENT", 9, 14, 1),
    ] {
        let s = p.udp();
        put(p, INPUT, value);
        let name = format!("{option} set through wsock32");
        p.row(&name, |c| wsock32::setsockopt(c, s, 0, old, INPUT, 4));
        get_both(p, &name, s, old, new);
        put(p, INPUT, value + 1);
        let name = format!("{option} set through ws2_32");
        p.row(&name, |c| ws2_32::setsockopt(c, s, IP, new, INPUT, 4));
        get_both(p, &name, s, old, new);
        p.close(s);
    }

    let s = p.udp();
    wr(&mut p.ctx, INPUT, &LOCALHOST.to_be_bytes());
    p.row("IP_MULTICAST_IF 127.0.0.1 through wsock32", |c| {
        wsock32::setsockopt(c, s, 0, 2, INPUT, 4)
    });
    for (name, ws1) in [
        ("IP_MULTICAST_IF through ws2_32", false),
        ("IP_MULTICAST_IF through wsock32", true),
    ] {
        put(p, VAL, 0);
        put(p, VAL_LEN, 4);
        let (r, e) = p.call(|c| {
            if ws1 {
                wsock32::getsockopt(c, s, 0, 2, VAL, VAL_LEN)
            } else {
                ws2_32::getsockopt(c, s, IP, 9, VAL, VAL_LEN)
            }
        });
        let len = word(p, VAL_LEN);
        let v = hex(&rd(&p.ctx, VAL, 4));
        p.push(format!("{name}: ret {r} err {e} len {len} v {v}"));
    }
    // struct ip_mreq with 127.0.0.1 for both: not a group.
    wr(&mut p.ctx, INPUT, &LOCALHOST.to_be_bytes());
    wr(&mut p.ctx, INPUT + 4, &LOCALHOST.to_be_bytes());
    p.row("wsock32 add membership (5), len 4", |c| {
        wsock32::setsockopt(c, s, 0, 5, INPUT, 4)
    });
    p.row("ws2_32 option 5, len 4", |c| {
        ws2_32::setsockopt(c, s, IP, 5, INPUT, 4)
    });
    p.row("ws2_32 add membership (12), len 4", |c| {
        ws2_32::setsockopt(c, s, IP, 12, INPUT, 4)
    });
    p.row("wsock32 add membership of 127.0.0.1", |c| {
        wsock32::setsockopt(c, s, 0, 5, INPUT, 8)
    });
    p.row("ws2_32 add membership of 127.0.0.1", |c| {
        ws2_32::setsockopt(c, s, IP, 12, INPUT, 8)
    });
    p.row("wsock32 drop membership (6) never joined", |c| {
        wsock32::setsockopt(c, s, 0, 6, INPUT, 8)
    });
    p.row("ws2_32 drop membership (13) never joined", |c| {
        ws2_32::setsockopt(c, s, IP, 13, INPUT, 8)
    });
    p.close(s);

    let s = p.tcp();
    put(p, INPUT, 1);
    p.row("wsock32 TCP_NODELAY", |c| {
        wsock32::setsockopt(c, s, 6, 1, INPUT, 4)
    });
    p.row("wsock32 SO_KEEPALIVE", |c| {
        wsock32::setsockopt(c, s, 0xffff, 8, INPUT, 4)
    });
    p.row("wsock32 unknown IP option", |c| {
        wsock32::setsockopt(c, s, 0, 0x7777, INPUT, 4)
    });
    p.close(s);
}

fn lengths(p: &mut Probe) {
    for (option, level, opt, value) in [
        ("SO_KEEPALIVE", SOL, SO_KEEPALIVE, 1u32),
        ("SO_BROADCAST", SOL, 0x20, 1),
        ("TCP_NODELAY", TCP, 1, 1),
        ("SO_LINGER", SOL, 0x80, 0x0007_0001),
        ("SO_DONTLINGER", SOL, !0x80, 0),
        ("SO_RCVBUF", SOL, 0x1002, 32768),
        ("SO_RCVTIMEO", SOL, 0x1006, 1234),
        ("IP_TTL", IP, 4, 9),
    ] {
        for len in [0i32, 1, 2, 3, 4, 8, -1] {
            let s = if opt == 0x20 { p.udp() } else { p.tcp() };
            fill(&mut p.ctx, INPUT, 16, 0xcc);
            wr(&mut p.ctx, INPUT, &[value.to_le_bytes()[0]]);
            let (r, e) = p.call(|c| ws2_32::setsockopt(c, s, level, opt, INPUT, len));
            let mut row = format!("{option} len {len}: set {r} err {e}");

            fill(&mut p.ctx, VAL, 16, 0xcc);
            put(p, VAL_LEN, 4);
            let r = ws2_32::getsockopt(&mut p.ctx, s, level, opt, VAL, VAL_LEN);
            let n = word(p, VAL_LEN) as i32;
            row += &format!(" then {r} len {n} v {}", hex(&rd(&p.ctx, VAL, 4)));

            fill(&mut p.ctx, VAL, 16, 0xcc);
            put(p, VAL_LEN, len as u32);
            let (r, e) = p.call(|c| ws2_32::getsockopt(c, s, level, opt, VAL, VAL_LEN));
            let n = word(p, VAL_LEN) as i32;
            row += &format!(" | get {r} err {e} len {n} v {}", hex(&rd(&p.ctx, VAL, 8)));
            p.push(row);
            p.close(s);
        }
    }
}

fn replay(long: bool, recording: &str) {
    let mut p = Probe::caller(long);
    table(&mut p);
    pointers(&mut p);
    reuse(&mut p);
    states(&mut p);
    ioctls(&mut p);
    wsa_ioctls(&mut p);
    ws1_numbers(&mut p);
    lengths(&mut p);
    let s = p.tcp();
    put(&mut p, INPUT, 1);
    p.row("setsockopt len 100000", |c| {
        ws2_32::setsockopt(c, s, SOL, SO_KEEPALIVE, INPUT, 100_000)
    });
    let differs = [
        // Microsoft: FIONREAD on a datagram socket is every queued datagram's bytes.
        (
            "udp FIONREAD 5 and 7:",
            "udp FIONREAD 5 and 7: ret 0 err 0 value 0000000c",
        ),
        // sock.c test_set_getsockopt, todo_wine for SO_LINGER: l_onoff is kept as given
        // (0xcc01 here), where the recorded implementation makes it 1.
        (
            "SO_LINGER len 4:",
            "SO_LINGER len 4: set 0 err 0 then 0 len 4 v 01cccccc \
             | get 0 err 0 len 4 v 01cccccccccccccc",
        ),
        (
            "SO_LINGER len 8:",
            "SO_LINGER len 8: set 0 err 0 then 0 len 4 v 01cccccc \
             | get 0 err 0 len 4 v 01cccccccccccccc",
        ),
        (
            "SO_LINGER len -1:",
            "SO_LINGER len -1: set 0 err 0 then 0 len 4 v 01cccccc \
             | get -1 err 10014 len -1 v cccccccccccccccc",
        ),
        // The default buffer is 65536 here; the recording machine's host has 131072.
        (
            "SO_RCVBUF len 0:",
            "SO_RCVBUF len 0: set -1 err 10014 then 0 len 4 v 00000100 \
             | get -1 err 10014 len 0 v cccccccccccccccc",
        ),
        (
            "SO_RCVBUF len 1:",
            "SO_RCVBUF len 1: set -1 err 10014 then 0 len 4 v 00000100 \
             | get -1 err 10014 len 1 v 00cccccccccccccc",
        ),
        (
            "SO_RCVBUF len 2:",
            "SO_RCVBUF len 2: set -1 err 10014 then 0 len 4 v 00000100 \
             | get -1 err 10014 len 2 v 0000cccccccccccc",
        ),
        (
            "SO_RCVBUF len 3:",
            "SO_RCVBUF len 3: set -1 err 10014 then 0 len 4 v 00000100 \
             | get -1 err 10014 len 3 v 000000cccccccccc",
        ),
    ];
    p.compare(recording, &[], &differs);
}

#[test]
fn sock_opt() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_opt"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                false,
                include_str!("../kernel32/testdata/sock_opt.wine.txt"),
            )
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn sock_opt_w64() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_opt_w64"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                true,
                include_str!("../kernel32/testdata/sock_opt.w64.wine.txt"),
            )
        },
    );
}
