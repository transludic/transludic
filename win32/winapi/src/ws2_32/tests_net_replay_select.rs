//! kernel32/testdata/sock_select.wine.txt and its 64-bit twin, replayed: the probe's calls in
//! its order, once as a 32-bit program and once as a 64-bit one (fd_set's layout).

use super::tests_net_replay::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::ws2_32;
use std::time::{Duration, Instant};

const INVALID: u32 = !0;
const BOGUS: u32 = 0x7ff0;
const EMPTY: u32 = 0xeeee;
const SO_OOBINLINE: i32 = 0x100;
const SETS: [u32; 3] = [READ_SET, WRITE_SET, EXCEPT_SET];

/// The probe's big_set: 200 slots, the first three filled as its `fill` does.
fn big_set(p: &mut Probe, at: u32, count: u32, first: [u32; 3]) {
    let mut slots = [EMPTY; 200];
    for (i, &s) in first.iter().enumerate() {
        if s != 0 || count > i as u32 {
            slots[i] = s;
        }
    }
    p.fd_set(at, &slots);
    wr(&mut p.ctx, at, &count.to_le_bytes());
}

fn slot(p: &mut Probe, at: u32, i: u32, s: u32) {
    let (start, size) = if p.ctx.cpu.long_mode() {
        (8, 8)
    } else {
        (4, 4)
    };
    let b = u64::from(s).to_le_bytes();
    wr(&mut p.ctx, at + start + i * size, &b[..size as usize]);
}

/// select on the sets given (by position in SETS), and each one's count and first four slots.
fn sel_row(p: &mut Probe, name: &str, known: [u32; 4], given: [bool; 3], ms: i32) {
    p.timeval(ms / 1000, ms % 1000 * 1000);
    let at: [u32; 3] = std::array::from_fn(|k| if given[k] { SETS[k] } else { 0 });
    let (r, e) = p.call(|c| ws2_32::select(c, 0, at[0], at[1], at[2], TIMEVAL));
    let mut row = format!("{name}: ret {r} err {e}");
    for (k, tag) in ["read", "write", "except"].iter().enumerate() {
        if !given[k] {
            continue;
        }
        let count = p.count(SETS[k]);
        let slots: String = (0..4)
            .map(|i| {
                let s = p.entry(SETS[k], i);
                if s == EMPTY {
                    return '.';
                }
                known
                    .iter()
                    .position(|&k| k == s)
                    .map_or('?', |k| (b'A' + k as u8) as char)
            })
            .collect();
        row += &format!(" {tag} {count} [{slots}]");
    }
    p.push(row);
}

fn sets(p: &mut Probe) {
    let (u, _) = p.bound(false);
    let (v, vport) = p.bound(false);
    let (empty, _) = p.bound(false);
    let sender = p.udp();
    let closed = p.udp();
    p.close(closed);
    p.sendto(sender, b"1", vport);
    p.wait_read(v, GUARD);
    let known = [u, v, empty, closed];
    const R: [bool; 3] = [true, false, false];
    const W: [bool; 3] = [false, true, false];
    const E: [bool; 3] = [false, false, true];
    const RW: [bool; 3] = [true, true, false];
    const WE: [bool; 3] = [false, true, true];

    p.timeval(0, 0);
    p.row("all sets NULL", |c| ws2_32::select(c, 0, 0, 0, 0, TIMEVAL));
    p.timeval(0, 100_000);
    p.row("all sets NULL, 100 ms", |c| {
        ws2_32::select(c, 0, 0, 0, 0, TIMEVAL)
    });
    for at in SETS {
        big_set(p, at, 0, [0, 0, 0]);
    }
    sel_row(p, "all sets empty", known, [true; 3], 0);
    big_set(p, READ_SET, 0, [u, v, empty]);
    sel_row(p, "count 0 over a filled array", known, R, 0);
    big_set(p, READ_SET, 0, [u, v, empty]);
    big_set(p, WRITE_SET, 1, [u, 0, 0]);
    sel_row(p, "count 0 beside a ready set", known, RW, 0);
    big_set(p, WRITE_SET, 2, [u, u, 0]);
    sel_row(p, "the same socket twice", known, W, 0);
    big_set(p, READ_SET, 3, [v, empty, v]);
    sel_row(p, "ready, not ready, the ready one again", known, R, 0);
    big_set(p, READ_SET, 3, [empty, v, u]);
    big_set(p, WRITE_SET, 3, [u, v, empty]);
    sel_row(p, "mixed read and write", known, RW, 0);
    big_set(p, READ_SET, 2, [empty, u, 0]);
    sel_row(p, "nothing ready, zero timeout", known, R, 0);
    big_set(p, READ_SET, 1, [empty, 0, 0]);
    big_set(p, WRITE_SET, 1, [u, 0, 0]);
    sel_row(p, "one set ready, the other not", known, RW, 1000);
    big_set(p, EXCEPT_SET, 1, [u, 0, 0]);
    sel_row(p, "except set of an idle udp socket", known, E, 100);

    big_set(p, READ_SET, 2, [v, BOGUS, 0]);
    big_set(p, WRITE_SET, 1, [u, 0, 0]);
    sel_row(p, "a bogus socket in the read set", known, RW, 0);
    big_set(p, READ_SET, 1, [v, 0, 0]);
    big_set(p, WRITE_SET, 2, [u, BOGUS, 0]);
    sel_row(p, "a bogus socket in the write set", known, RW, 0);
    for (name, bad) in [
        ("a closed socket", closed),
        ("INVALID_SOCKET", INVALID),
        ("socket 0", 0),
    ] {
        big_set(p, READ_SET, 2, [v, bad, 0]);
        sel_row(p, name, known, R, 0);
    }
    big_set(p, EXCEPT_SET, 1, [BOGUS, 0, 0]);
    big_set(p, WRITE_SET, 1, [u, 0, 0]);
    sel_row(p, "a bogus socket in the except set", known, WE, 0);

    big_set(p, WRITE_SET, 65, [u, u, u]);
    for i in 3..65 {
        slot(p, WRITE_SET, i, u);
    }
    sel_row(p, "65 times one socket", known, W, 0);
    big_set(p, READ_SET, 65, [empty, empty, empty]);
    for i in 3..64 {
        slot(p, READ_SET, i, empty);
    }
    slot(p, READ_SET, 64, v);
    sel_row(p, "65 entries, the last one ready", known, R, 0);

    let many: Vec<u32> = (0..100).map(|_| p.udp()).collect();
    p.fd_set(WRITE_SET, &many);
    p.timeval(1, 0);
    let (r, e) = p.call(|c| ws2_32::select(c, 0, 0, WRITE_SET, 0, TIMEVAL));
    let count = p.count(WRITE_SET);
    let order = (0..count.min(100)).all(|i| p.entry(WRITE_SET, i) == many[i as usize]);
    p.push(format!(
        "100 unbound udp sockets, write: ret {r} err {e} count {count} in order {}",
        i32::from(order)
    ));
    for s in many {
        p.close(s);
    }
    p.timeval(0, 5000);
    big_set(p, WRITE_SET, 1, [u, 0, 0]);
    let r = ws2_32::select(&mut p.ctx, -1, 0, WRITE_SET, 0, TIMEVAL);
    let tv = rd(&p.ctx, TIMEVAL, 8);
    p.push(format!(
        "nfds -1: ret {r}, timeval after {} {}",
        i32::from_le_bytes([tv[0], tv[1], tv[2], tv[3]]),
        i32::from_le_bytes([tv[4], tv[5], tv[6], tv[7]])
    ));

    big_set(p, READ_SET, 65, [0, 0, 0]);
    slot(p, READ_SET, 64, v);
    let r = i32::from(ws2_32::__WSAFDIsSet(&mut p.ctx, crate::Uptr(u64::from(v)), READ_SET) != 0);
    p.push(format!("__WSAFDIsSet: 65th of 65 {r}"));
    wr(&mut p.ctx, READ_SET, &64u32.to_le_bytes());
    let r = i32::from(ws2_32::__WSAFDIsSet(&mut p.ctx, crate::Uptr(u64::from(v)), READ_SET) != 0);
    p.push(format!("__WSAFDIsSet: past the count {r}"));
    for s in [u, v, empty, sender] {
        p.close(s);
    }
}

fn states(p: &mut Probe) {
    let (l, port) = p.listener();
    p.sel3("listener, nothing", l, 100);
    let c = p.tcp();
    let to = p.lo(port);
    ws2_32::connect(&mut p.ctx, c, to, 16);
    p.wait_read(l, GUARD);
    p.sel3("listener, connection pending", l, 0);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    p.sel3("connected, idle", a, 100);
    p.send(c, b"d", 0);
    p.wait_read(a, GUARD);
    p.sel3("connected, data", a, 0);
    p.close(c);
    sleep(200);
    p.sel3("data then peer closed", a, 0);
    ws2_32::recv(&mut p.ctx, a, BUF, 8, 0);
    p.sel3("peer closed, data read", a, 0);
    p.close(a);

    let (c, a) = p.pair();
    p.linger(c, 1, 0);
    p.close(c);
    sleep(200);
    p.sel3("peer reset", a, 0);
    p.close(a);

    let (c, a) = p.pair();
    ws2_32::shutdown(&mut p.ctx, a, 0);
    p.sel3("own SD_RECEIVE", a, 100);
    ws2_32::shutdown(&mut p.ctx, a, 1);
    p.sel3("own SD_SEND too", a, 100);
    p.close(a);
    p.close(c);

    let s = p.tcp();
    p.sel3("tcp as created", s, 100);
    p.close(s);
    let (s, _) = p.bound(true);
    p.sel3("tcp bound", s, 100);
    p.close(s);
    let s = p.udp();
    p.sel3("udp as created", s, 100);
    p.close(s);
    let (s, _) = p.bound(false);
    p.sel3("udp bound", s, 100);
    p.close(s);

    for inline in [false, true] {
        let name = if inline { "oobinline" } else { "oob" };
        let (c, a) = p.pair();
        if inline {
            p.set(a, SOL_SOCKET, SO_OOBINLINE, 1);
        }
        p.send(c, b"x", 1);
        p.wait_for(a, if inline { 0 } else { 2 }, GUARD);
        sleep(100);
        p.sel3(&format!("{name} byte only: all sets"), a, 0);
        ws2_32::recv(&mut p.ctx, a, BUF, 1, if inline { 0 } else { 1 });
        p.sel3(&format!("{name} byte read: all sets"), a, 100);
        p.close(c);
        p.close(a);
    }
    p.close(l);
}

/// A select on another thread for `s` in the sets asked. The job's data: for each of the three
/// sets, its count and whether `s` is in it.
fn watch(long: bool, s: u32, asked: [bool; 3], timeout: Option<i32>) -> Job {
    let j = job(JOB_SIZE, long, move |ctx| {
        let (start, size) = if long { (8, 8) } else { (4, 4) };
        for at in SETS {
            wr(ctx, at, &1u32.to_le_bytes());
            let b = u64::from(s).to_le_bytes();
            wr(ctx, at + start, &b[..size]);
        }
        let tv = match timeout {
            Some(sec) => {
                wr(ctx, TIMEVAL, &sec.to_le_bytes());
                wr(ctx, TIMEVAL + 4, &[0; 4]);
                TIMEVAL
            }
            None => 0,
        };
        let at: [u32; 3] = std::array::from_fn(|k| if asked[k] { SETS[k] } else { 0 });
        let r = ws2_32::select(ctx, 0, at[0], at[1], at[2], tv);
        let mut data = Vec::new();
        for at in SETS {
            let count = rd(ctx, at, 4)[0];
            let held = count != 0 && rd(ctx, at + start, 4) == s.to_le_bytes();
            data.extend([count, u8::from(held)]);
        }
        (r, data)
    });
    blocked(s, 1);
    j
}

fn woken(p: &mut Probe, name: &str, asked: [bool; 3], j: Job) {
    let done = finish(j);
    let mut row = format!("{name}: ret {} err {}", done.ret, done.err);
    for (k, tag) in ["read", "write", "except"].iter().enumerate() {
        if asked[k] {
            row += &format!(" {tag} {} {}", done.data[2 * k], done.data[2 * k + 1]);
        }
    }
    p.push(row);
}

/// Odd timeouts, each on a socket of its own. Those that end are told apart by whether they
/// waited about a second.
fn odd_timeouts(p: &mut Probe, long: bool) {
    const TIMEOUTS: [(i32, i32); 9] = [
        (-1, 0),
        (0, -1),
        (0, -1_000_000),
        (-1, 500_000),
        (1, -900_000),
        (0, 999_999),
        (0, 1_500_000),
        (0x7fff_ffff, 0),
        (-1, -1),
    ];
    let sender = p.udp();
    for (i, timeout) in TIMEOUTS.into_iter().map(Some).chain([None]).enumerate() {
        let (s, port) = p.bound(false);
        let name = match timeout {
            Some((sec, usec)) => format!("timeout {{{sec},{usec}}}"),
            None => "timeout NULL".to_string(),
        };
        if i == 7 || i == 9 {
            let j = watch(long, s, [true, false, false], timeout.map(|t| t.0));
            assert!(!returned(&j, 500));
            p.sendto(sender, b"w", port);
            let done = finish(j);
            p.push(format!("{name}: blocked, woken by data: ret {}", done.ret));
        } else {
            let (sec, usec) = timeout.unwrap_or_default();
            p.fd_set(READ_SET, &[s]);
            p.timeval(sec, usec);
            let start = Instant::now();
            let (r, e) = p.call(|c| ws2_32::select(c, 0, READ_SET, 0, 0, TIMEVAL));
            let took = if start.elapsed() < Duration::from_millis(900) {
                "at once"
            } else {
                "after a while"
            };
            p.push(format!("{name}: ret {r} err {e} {took}"));
        }
        p.close(s);
    }
    let (r, e) = p.call(|c| ws2_32::select(c, 0, 0, 0, 0, 0));
    p.push(format!(
        "all sets NULL, timeout NULL: ret {r} err {e} at once"
    ));
    p.close(sender);
}

fn wakes(p: &mut Probe, long: bool) {
    const R: [bool; 3] = [true, false, false];
    const RE: [bool; 3] = [true, false, true];
    let (l, port) = p.listener();
    let c = p.tcp();
    let j = watch(long, l, R, Some(60));
    let to = p.lo(port);
    ws2_32::connect(&mut p.ctx, c, to, 16);
    woken(p, "woken by a connection", R, j);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    let j = watch(long, a, RE, Some(60));
    p.send(c, b"d", 0);
    woken(p, "woken by data", RE, j);
    p.close(a);
    p.close(c);

    let (c, a) = p.pair();
    let j = watch(long, a, RE, Some(60));
    p.close(c);
    woken(p, "woken by the peer closing", RE, j);
    p.close(a);

    let (c, a) = p.pair();
    let j = watch(long, a, RE, Some(60));
    p.send(c, b"o", 1);
    woken(p, "woken by out-of-band data", RE, j);
    p.close(a);
    p.close(c);

    let (c, a) = p.pair();
    let j = watch(long, a, R, Some(60));
    p.row("shutdown SD_BOTH under select", |x| {
        ws2_32::shutdown(x, a, 2)
    });
    assert!(!returned(&j, 500));
    p.push("select when its socket was shut down: still blocked");
    p.close(a);
    p.close(c);
    finish(j);

    let (c, a) = p.pair();
    let j = watch(long, a, R, Some(60));
    p.row("closesocket under select", |x| ws2_32::closesocket(x, a));
    woken(p, "select when its socket was closed", R, j);
    p.close(c);

    let (s, _) = p.bound(false);
    let j = watch(long, s, R, Some(60));
    p.row("closesocket under select, udp", |x| {
        ws2_32::closesocket(x, s)
    });
    woken(p, "select when its udp socket was closed", R, j);
    p.close(l);
}

/// A connect held up by a full backlog, ended by an accept or by the listener closing.
fn pending(p: &mut Probe, long: bool, refuse: bool) {
    let name = if refuse {
        "pending connect, listener closed"
    } else {
        "pending connect, queue accepted"
    };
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
    let j = watch(long, c, [true; 3], Some(60));
    if refuse {
        p.close(l);
    } else {
        p.nonblock(l, 1);
        for _ in 0..64 {
            if p.wait_read(l, 100) != 1 {
                break;
            }
            let a = ws2_32::accept(&mut p.ctx, l, 0, 0);
            if a != -1 {
                p.close(a as u32);
            }
        }
    }
    woken(p, name, [true; 3], j);
    for q in queued {
        p.close(q);
    }
    if !refuse {
        p.close(l);
    }
}

const SKIP: &[&str] = &[
    // The headers' layouts: not behaviour.
    "sizeof", "offsetof",
];

const DIFFERS: &[(&str, &str)] = &[
    // The same answer, without the probe's timing words: an immediate return isn't timed.
    (
        "all sets NULL, 100 ms:",
        "all sets NULL, 100 ms: ret -1 err 10022",
    ),
];

fn replay(long: bool, recording: &str) {
    let mut p = Probe::new();
    #[cfg(feature = "x64")]
    {
        p.ctx.cpu.long_mode = long;
    }
    #[cfg(not(feature = "x64"))]
    assert!(!long, "a 64-bit recording needs the x64 build");
    sets(&mut p);
    states(&mut p);
    odd_timeouts(&mut p, long);
    wakes(&mut p, long);
    pending(&mut p, long, false);
    pending(&mut p, long, true);
    p.compare(recording, SKIP, DIFFERS);
}

#[test]
fn sock_select() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_select"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                false,
                include_str!("../kernel32/testdata/sock_select.wine.txt"),
            )
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn sock_select_w64() {
    in_own_process_with_env(
        concat!(module_path!(), "::sock_select_w64"),
        &[("THESEUS_NET", "loopback")],
        || {
            replay(
                true,
                include_str!("../kernel32/testdata/sock_select.w64.wine.txt"),
            )
        },
    );
}
