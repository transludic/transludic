//! THESEUS_NET=loopback: what starts the network, and where an address may lead.

use super::net::addr::{Reach, Use, route};
use super::net::errors::*;
use crate::test_util::{context, in_own_process_with_env};
use runtime::Context;
use std::net::SocketAddr;

fn error(ctx: &mut Context) -> u32 {
    crate::ws2_32::WSAGetLastError(ctx) as u32
}

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    ctx
}

const DATA: u32 = 0x1000;

/// Every destination a program might name, through the one function that decides.
#[test]
fn loopback_reaches_this_machine_only() {
    let v4 = |s: &str| -> SocketAddr { format!("{s}:7777").parse().unwrap() };
    let here = v4("127.0.0.1");
    // (destination, bind, connect, send without SO_BROADCAST, send with it)
    type Out = Result<SocketAddr, u32>;
    let refused: [Out; 4] = [
        Err(WSAEADDRNOTAVAIL),
        Err(WSAENETUNREACH),
        Err(WSAENETUNREACH),
        Err(WSAENETUNREACH),
    ];
    let table: &[(&str, [Out; 4])] = &[
        ("0.0.0.0", [Ok(here); 4]),
        ("127.0.0.1", [Ok(here); 4]),
        ("127.0.0.2", [Ok(v4("127.0.0.2")); 4]),
        ("127.255.255.254", [Ok(v4("127.255.255.254")); 4]),
        (
            "127.255.255.255",
            [
                Ok(v4("127.255.255.255")),
                Ok(here),
                Err(WSAEACCES),
                Ok(here),
            ],
        ),
        (
            "255.255.255.255",
            [Err(WSAEADDRNOTAVAIL), Ok(here), Err(WSAEACCES), Ok(here)],
        ),
        ("192.168.1.10", refused),
        ("192.168.1.255", refused),
        ("10.0.0.1", refused),
        ("8.8.8.8", refused),
        ("224.0.0.1", refused),
        ("239.255.255.250", refused),
        ("[::]", [Ok(v4("[::1]")); 4]),
        ("[::1]", [Ok(v4("[::1]")); 4]),
        ("[::ffff:127.0.0.1]", [Ok(v4("[::ffff:127.0.0.1]")); 4]),
        ("[::ffff:192.168.1.10]", refused),
        ("[fe80::1]", refused),
        ("[ff02::1]", refused),
        ("[2001:db8::1]", refused),
    ];
    for (to, want) in table {
        let asked = [
            (Use::Bind, false),
            (Use::Connect, false),
            (Use::Send, false),
            (Use::Send, true),
        ];
        for ((what, broadcast), want) in asked.into_iter().zip(want) {
            let got = route(Reach::Loopback, what, v4(to), broadcast);
            assert_eq!(got, *want, "{to} {what:?} broadcast {broadcast}");
            assert_eq!(
                route(Reach::Host, what, v4(to), broadcast),
                Ok(v4(to)),
                "host leaves {to} alone"
            );
        }
    }
}

#[test]
fn startup_counts_for_both_dlls() {
    in_own_process_with_env(
        concat!(module_path!(), "::startup_counts_for_both_dlls"),
        &[("THESEUS_NET", "loopback")],
        || {
            let mut ctx = setup();
            assert_eq!(crate::ws2_32::socket(&mut ctx, 2, 1, 6), -1);
            assert_eq!(error(&mut ctx), WSANOTINITIALISED);
            assert_eq!(crate::ws2_32::WSAStartup(&mut ctx, 0x0202, DATA), 0);
            assert_eq!(&ctx.memory[DATA..][..4], &[2, 2, 2, 2]);
            assert_eq!(crate::wsock32::WSAStartup(&mut ctx, 0x0101, DATA), 0);
            assert!(!crate::wsock32::null());
            let s = crate::wsock32::socket(&mut ctx, 2, 2, 17);
            assert_ne!(s, u32::MAX);
            assert_eq!(crate::ws2_32::WSACleanup(&mut ctx), 0);
            // One startup left: the socket still answers.
            assert_eq!(crate::ws2_32::closesocket(&mut ctx, s), 0);
            let s = crate::ws2_32::socket(&mut ctx, 2, 1, 6) as u32;
            assert_ne!(s, u32::MAX);
            assert_eq!(crate::wsock32::WSACleanup(&mut ctx), 0);
            // The last one closed it.
            assert_eq!(crate::kernel32::GetFileType(&mut ctx, s), 0);
            assert_eq!(crate::ws2_32::closesocket(&mut ctx, s), -1);
            assert_eq!(error(&mut ctx), WSANOTINITIALISED);
            assert_eq!(crate::ws2_32::WSACleanup(&mut ctx), -1);
            assert_eq!(error(&mut ctx), WSANOTINITIALISED);
        },
    );
}

#[test]
fn a_run_that_must_repeat_gets_the_null_network() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::a_run_that_must_repeat_gets_the_null_network"
        ),
        &[("THESEUS_NET", "host"), ("THESEUS_VCLOCK", "1")],
        || {
            let _ctx = setup();
            assert!(crate::wsock32::null());
            assert_eq!(crate::wsock32::real_network(), None);
        },
    );
}
