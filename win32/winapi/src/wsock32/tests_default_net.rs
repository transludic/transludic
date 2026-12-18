//! The default network (THESEUS_NET unset) is the null network once wsock32's WSAStartup has
//! succeeded, as Wine's WSAStartup succeeds (issue 2116: Crysis's CryNetwork exits when it is
//! refused). Before WSAStartup, and again after the last WSACleanup, every call answers as
//! Winsock before startup (Wine's num_startup count, dlls/ws2_32/socket.c). CryNetwork creates
//! its sockets with wsock32 and passes them to ws2_32's WSAIoctl, WSASend, WSARecv, WSASendTo
//! and WSARecvFrom, which answer on the null network too. THESEUS_NET=off keeps the refusal.

use super::*;

const WSAEWOULDBLOCK: u32 = 10035;
const WSANOTINITIALISED: u32 = 10093;
const WSASYSNOTREADY: u32 = 10091;
const WSA_IO_PENDING: u32 = 997;
/// SIO_UDP_CONNRESET, the ioctl CryEngine-era UDP code sends to drop ICMP port-unreachable resets.
const SIO_UDP_CONNRESET: u32 = 0x9800_000c;

fn unset_net() {
    // SAFETY: called first in a child process that runs one test on one thread, before
    // anything reads the environment.
    unsafe {
        std::env::remove_var("THESEUS_NET");
        std::env::remove_var("UTSUSHI_NET");
    }
}

fn last_error(ctx: &mut Context) -> u32 {
    WSAGetLastError(ctx)
}

#[test]
fn default_network_starts_and_counts() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::default_network_starts_and_counts"),
        || {
            unset_net();
            let mut ctx = crate::test_util::context();
            let (data, wsabuf, payload, count, addr, flags, overlapped) = (
                0x2000u32, 0x3000u32, 0x3100u32, 0x3200u32, 0x3300u32, 0x3400u32, 0x3500u32,
            );

            // Before WSAStartup: Winsock as it is before startup.
            assert_eq!(socket(&mut ctx, 2, 2, 17), !0);
            assert_eq!(last_error(&mut ctx), WSANOTINITIALISED);
            assert_eq!(WSACleanup(&mut ctx), -1);
            assert_eq!(last_error(&mut ctx), WSANOTINITIALISED);

            // CryNetwork's call: ordinal 115, version 2.2.
            ctx.memory.write::<[u8; 400]>(data, [0xcc; 400]);
            assert_eq!(ordinal115(&mut ctx, 0x0202, data), 0);
            assert_eq!(ctx.memory.read::<u16>(data), 0x0202);
            assert_eq!(ctx.memory.read::<u16>(data + 2), 0x0202);

            // The calls CryNetwork makes next (wsock32's imports).
            let s = socket(&mut ctx, 2, 2, 17);
            assert_ne!(s, !0, "socket after WSAStartup");
            // sockaddr_in: AF_INET, port 64087 (network order), INADDR_ANY.
            ctx.memory
                .write::<[u8; 16]>(addr, [2, 0, 0xfa, 0x57, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(bind(&mut ctx, s, addr, 16), 0);
            ctx.memory.write::<u32>(payload, 1);
            assert_eq!(setsockopt(&mut ctx, s, 0xffff, 0x20, payload, 4), 0);
            assert_eq!(ioctlsocket(&mut ctx, s, 0x8004_667e, payload), 0);
            assert_eq!(sendto(&mut ctx, s, payload, 4, 0, addr, 16), 4);
            assert_eq!(recvfrom(&mut ctx, s, payload, 4, 0, 0, 0), -1);
            assert_eq!(last_error(&mut ctx), WSAEWOULDBLOCK);

            // ws2_32's imports, on the socket wsock32 made.
            assert_eq!(
                ws2_32::WSAIoctl(
                    &mut ctx,
                    s,
                    SIO_UDP_CONNRESET,
                    payload,
                    4,
                    0,
                    0,
                    count,
                    0,
                    0
                ),
                0
            );
            ctx.memory.write::<[u32; 2]>(wsabuf, [4, payload]);
            ctx.memory.write::<u32>(count, 0xdead);
            assert_eq!(
                ws2_32::WSASendTo(&mut ctx, s, wsabuf, 1, count, 0, addr, 16, 0, 0),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(count), 4);
            ctx.memory.write::<u32>(count, 0xdead);
            assert_eq!(ws2_32::WSASend(&mut ctx, s, wsabuf, 1, count, 0, 0, 0), 0);
            assert_eq!(ctx.memory.read::<u32>(count), 4);
            assert_eq!(
                ws2_32::WSARecv(&mut ctx, s, wsabuf, 1, count, flags, 0, 0),
                -1
            );
            assert_eq!(last_error(&mut ctx), WSAEWOULDBLOCK);
            assert_eq!(
                ws2_32::WSARecvFrom(&mut ctx, s, wsabuf, 1, count, flags, 0, 0, 0, 0),
                -1
            );
            assert_eq!(last_error(&mut ctx), WSAEWOULDBLOCK);
            // Overlapped: the receive is pending (nothing will arrive).
            assert_eq!(
                ws2_32::WSARecvFrom(&mut ctx, s, wsabuf, 1, count, flags, 0, 0, overlapped, 0),
                -1
            );
            assert_eq!(last_error(&mut ctx), WSA_IO_PENDING);
            assert_eq!(closesocket(&mut ctx, s), 0);

            // Wine: dlls/ws2_32/tests/protocol.c test_startup: each successful WSAStartup is
            // matched by a WSACleanup that succeeds; one more fails with WSANOTINITIALISED.
            assert_eq!(WSAStartup(&mut ctx, 0x0101, data), 0);
            assert_eq!(WSACleanup(&mut ctx), 0);
            assert_eq!(WSACleanup(&mut ctx), 0);
            assert_eq!(WSACleanup(&mut ctx), -1);
            assert_eq!(last_error(&mut ctx), WSANOTINITIALISED);
            // After the last WSACleanup: Winsock as before startup again.
            assert_eq!(socket(&mut ctx, 2, 2, 17), !0);
            assert_eq!(last_error(&mut ctx), WSANOTINITIALISED);
        },
    );
}

/// THESEUS_NET=off: the refusal, opt-in (WSASYSNOTREADY, as Windows without TCP/IP).
#[test]
fn network_off_refuses() {
    crate::test_util::in_own_process(concat!(module_path!(), "::network_off_refuses"), || {
        // SAFETY: this child process runs this one test on one thread, before anything reads
        // the environment.
        unsafe { std::env::set_var("THESEUS_NET", "off") };
        let mut ctx = crate::test_util::context();
        assert_eq!(WSAStartup(&mut ctx, 0x0202, 0x2000), WSASYSNOTREADY);
        assert_eq!(socket(&mut ctx, 2, 2, 17), !0);
        assert_eq!(last_error(&mut ctx), WSANOTINITIALISED);
    });
}
