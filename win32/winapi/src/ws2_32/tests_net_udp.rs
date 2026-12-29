//! UDP on the loopback network: what follows Microsoft's documentation where the recording
//! differs (a closed port, recvfrom unbound), and that no address leads off this machine.

use super::net::errors::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::ws2_32;
use runtime::Context;

const SIZE: usize = 0x20000;
const SIO_UDP_CONNRESET: u32 = 0x9800_000c;

fn run(name: &str, f: impl FnOnce()) {
    in_own_process_with_env(name, &[("THESEUS_NET", "loopback")], f);
}

macro_rules! here {
    ($name:literal) => {
        concat!(module_path!(), "::", $name)
    };
}

fn udp(ctx: &mut Context) -> u32 {
    let s = ws2_32::socket(ctx, 2, 2, 17) as u32;
    assert_ne!(s, NONE);
    s
}

fn bound(ctx: &mut Context) -> (u32, [u8; 2]) {
    let s = udp(ctx);
    loopback(ctx, [0, 0]);
    assert_eq!(ws2_32::bind(ctx, s, ADDR, 16), 0);
    let port = port_of(ctx, s);
    (s, port)
}

fn send_to(ctx: &mut Context, s: u32, port: [u8; 2]) -> i32 {
    loopback(ctx, port);
    ws2_32::sendto(ctx, s, BUF, 1, 0, ADDR, 16)
}

/// Microsoft: the next receive after a send to a closed port fails with WSAECONNRESET,
/// connected or not, unless SIO_UDP_CONNRESET is FALSE.
#[test]
fn a_closed_port_fails_the_next_receive() {
    run(here!("a_closed_port_fails_the_next_receive"), || {
        let mut ctx = setup(SIZE);
        for (connected, report) in [(false, true), (true, true), (false, false), (true, false)] {
            let (gone, dead) = bound(&mut ctx);
            assert_eq!(ws2_32::closesocket(&mut ctx, gone), 0);
            let (u, port) = bound(&mut ctx);
            if !report {
                ctx.memory.write::<u32>(LEN, 0);
                assert_eq!(
                    ws2_32::WSAIoctl(&mut ctx, u, SIO_UDP_CONNRESET, LEN, 4, 0, 0, LEN + 4, 0, 0),
                    0
                );
            }
            if connected {
                loopback(&mut ctx, dead);
                assert_eq!(ws2_32::connect(&mut ctx, u, ADDR, 16), 0);
            }
            assert_eq!(send_to(&mut ctx, u, dead), 1);
            if report {
                // Blocks until the report is there.
                assert_eq!(ws2_32::recv(&mut ctx, u, BUF, 16, 0), -1);
                assert_eq!(error(&mut ctx), WSAECONNRESET, "connected {connected}");
            }
            // Once: the socket goes on. (Connected to the dead port, only that could answer.)
            if !connected {
                let (p, _) = bound(&mut ctx);
                assert_eq!(send_to(&mut ctx, p, port), 1);
                assert_eq!(ws2_32::recv(&mut ctx, u, BUF, 16, 0), 1);
                assert_eq!(ws2_32::closesocket(&mut ctx, p), 0);
            } else {
                let mode = LEN + 8;
                ctx.memory.write::<u32>(mode, 1);
                assert_eq!(
                    ws2_32::ioctlsocket(&mut ctx, u, 0x8004_667e_u32 as i32, mode),
                    0
                );
                assert_eq!(ws2_32::recv(&mut ctx, u, BUF, 16, 0), -1);
                assert_eq!(error(&mut ctx), WSAEWOULDBLOCK, "report {report}");
            }
            assert_eq!(ws2_32::closesocket(&mut ctx, u), 0);
        }
    });
}

/// select on `s` for reading, `ms` at most: whether it is readable.
fn readable(ctx: &mut Context, s: u32, ms: u32) -> bool {
    const SET: u32 = 0xc000;
    const TIME: u32 = 0xc200;
    for (at, v) in [(SET, 1), (SET + 4, s), (TIME, ms / 1000)] {
        ctx.memory.write::<u32>(at, v);
    }
    ctx.memory.write::<u32>(TIME + 4, ms % 1000 * 1000);
    let n = ws2_32::select(ctx, 0, SET, 0, 0, TIME);
    assert!(n == 0 || n == 1, "select: {n}");
    n == 1
}

/// The report of a closed port makes the socket readable until a receive has taken it.
#[test]
fn select_keeps_a_closed_ports_report_for_the_receive() {
    run(
        here!("select_keeps_a_closed_ports_report_for_the_receive"),
        || {
            let mut ctx = setup(SIZE);
            let (gone, dead) = bound(&mut ctx);
            assert_eq!(ws2_32::closesocket(&mut ctx, gone), 0);
            let (u, _) = bound(&mut ctx);
            assert_eq!(send_to(&mut ctx, u, dead), 1);
            assert!(readable(&mut ctx, u, 60_000));
            assert!(readable(&mut ctx, u, 0), "asked again");
            assert_eq!(ws2_32::recv(&mut ctx, u, BUF, 16, 0), -1);
            assert_eq!(error(&mut ctx), WSAECONNRESET);
            assert!(!readable(&mut ctx, u, 0), "after the receive");
        },
    );
}

/// A machine that is gone is nothing to receive: select says so, and doesn't send the program
/// into a recvfrom that sleeps. By hand, in a network namespace of its own (nothing leaves it):
/// `unshare -Urn sh -c 'ip link set lo up; ip link add v0 type veth peer name v1;
/// ip addr add 10.9.9.1/24 dev v0; ip link set v0 up; ip link set v1 up; exec "$@"' x <test
/// binary> --ignored a_machine_that_is_gone`.
#[test]
#[ignore = "needs a network namespace with 10.9.9.0/24 and nobody at .77"]
fn a_machine_that_is_gone_is_nothing_to_receive() {
    in_own_process_with_env(
        here!("a_machine_that_is_gone_is_nothing_to_receive"),
        &[("THESEUS_NET", "host")],
        || {
            // Only where every route is the namespace's own: elsewhere the datagram would go out.
            let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
            let mut routes = routes.lines().skip(1).peekable();
            assert!(
                routes.peek().is_some() && routes.all(|r| r.starts_with("v0\t")),
                "not in the network namespace this test needs"
            );
            let mut ctx = setup(SIZE);
            let u = udp(&mut ctx);
            crate::guest::write_user(&mut ctx.memory, ADDR, &[0; 16]);
            ctx.memory.write::<u8>(ADDR, 2);
            assert_eq!(ws2_32::bind(&mut ctx, u, ADDR, 16), 0);
            ctx.memory.write::<u32>(ADDR + 4, 0x4d09_090a); // 10.9.9.77
            ctx.memory.write::<u16>(ADDR + 2, 0x5c11);
            assert_eq!(ws2_32::sendto(&mut ctx, u, BUF, 1, 0, ADDR, 16), 1);
            // The host gives up looking for the machine after about 3 s.
            assert!(!readable(&mut ctx, u, 5000));
        },
    );
}

#[test]
fn recvfrom_unbound_is_refused() {
    run(here!("recvfrom_unbound_is_refused"), || {
        let mut ctx = setup(SIZE);
        let s = udp(&mut ctx);
        assert_eq!(ws2_32::recvfrom(&mut ctx, s, BUF, 16, 0, 0, 0), -1);
        assert_eq!(error(&mut ctx), WSAEINVAL);
        assert_eq!(ws2_32::recv(&mut ctx, s, BUF, 16, 0), -1);
        assert_eq!(error(&mut ctx), WSAEINVAL);
    });
}

/// Bind, connect and sendto, before and after a connect, refuse a LAN and a multicast address.
#[test]
fn nothing_leaves_the_machine() {
    run(here!("nothing_leaves_the_machine"), || {
        let mut ctx = setup(SIZE);
        let (p, port) = bound(&mut ctx);
        for ip in [[192u8, 168, 1, 10], [10, 0, 0, 1], [224, 0, 0, 1]] {
            let outside = |ctx: &mut Context| {
                loopback(ctx, port);
                assert!(crate::guest::write_user(&mut ctx.memory, ADDR + 4, &ip));
            };
            let u = udp(&mut ctx);
            outside(&mut ctx);
            assert_eq!(ws2_32::bind(&mut ctx, u, ADDR, 16), -1);
            assert_eq!(error(&mut ctx), WSAEADDRNOTAVAIL);
            assert_eq!(ws2_32::sendto(&mut ctx, u, BUF, 1, 0, ADDR, 16), -1);
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            assert_eq!(ws2_32::connect(&mut ctx, u, ADDR, 16), -1);
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            loopback(&mut ctx, port);
            assert_eq!(ws2_32::connect(&mut ctx, u, ADDR, 16), 0);
            outside(&mut ctx);
            assert_eq!(ws2_32::sendto(&mut ctx, u, BUF, 1, 0, ADDR, 16), -1);
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            let t = tcp(&mut ctx);
            outside(&mut ctx);
            assert_eq!(ws2_32::connect(&mut ctx, t, ADDR, 16), -1);
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            // The WSA forms take addresses too: one WSABUF of one byte of BUF.
            const WSABUF: u32 = BUF + 0x40;
            const SENT: u32 = BUF + 0x60;
            assert!(crate::guest::write_user(
                &mut ctx.memory,
                WSABUF,
                &[1u32.to_le_bytes(), BUF.to_le_bytes()].concat()
            ));
            assert_eq!(
                ws2_32::WSASendTo(&mut ctx, u, WSABUF, 1, SENT, 0, ADDR, 16, 0, 0),
                -1
            );
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            assert_eq!(ws2_32::WSAConnect(&mut ctx, u, ADDR, 16, 0, 0, 0, 0), -1);
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            let w = tcp(&mut ctx);
            assert_eq!(ws2_32::WSAConnect(&mut ctx, w, ADDR, 16, 0, 0, 0, 0), -1);
            assert_eq!(error(&mut ctx), WSAENETUNREACH);
            for s in [u, t, w] {
                assert_eq!(ws2_32::closesocket(&mut ctx, s), 0);
            }
        }
        assert_eq!(ws2_32::closesocket(&mut ctx, p), 0);
    });
}

/// Microsoft: FIONREAD counts every queued datagram's bytes; taking the count takes nothing.
#[test]
fn fionread_counts_all_queued_datagrams() {
    run(here!("fionread_counts_all_queued_datagrams"), || {
        const FIONREAD: i32 = 0x4004_667f;
        let mut ctx = setup(SIZE);
        let (r, port) = bound(&mut ctx);
        let s = udp(&mut ctx);
        loopback(&mut ctx, port);
        for n in [5, 0, 7] {
            assert_eq!(ws2_32::sendto(&mut ctx, s, BUF, n, 0, ADDR, 16), n);
        }
        // Loopback delivers in the send; twice, the second count from an untouched queue.
        for _ in 0..2 {
            assert_eq!(ws2_32::ioctlsocket(&mut ctx, r, FIONREAD, LEN), 0);
            assert_eq!(ctx.memory.read::<u32>(LEN), 12);
        }
        for n in [5, 0, 7] {
            assert_eq!(ws2_32::recv(&mut ctx, r, BUF, 64, 0), n);
        }
    });
}

/// Microsoft: recv, an unknown flag is WSAEINVAL, MSG_WAITALL on a datagram socket
/// WSAEOPNOTSUPP.
#[test]
fn flags_a_datagram_receive_refuses() {
    run(here!("flags_a_datagram_receive_refuses"), || {
        let mut ctx = setup(SIZE);
        let (r, _) = bound(&mut ctx);
        for (flags, err) in [(0x40, WSAEINVAL), (8, WSAEOPNOTSUPP)] {
            assert_eq!(ws2_32::recv(&mut ctx, r, BUF, 4, flags), -1);
            assert_eq!(error(&mut ctx), err);
        }
    });
}
