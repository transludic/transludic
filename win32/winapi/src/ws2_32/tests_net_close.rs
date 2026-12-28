//! closesocket, shutdown, TerminateThread and an APC under a blocked call (expected values:
//! kernel32/testdata/sock_life.wine.txt, "closesocket under ..." and "shutdown ... under ...").

use super::net::errors::*;
use super::tests_net_util::*;
use crate::test_util::{CALLBACK_A, ON_CALLBACK, in_own_process_with_env};
use crate::{ws2_32, ws2_32::net::sock::waiters_of};
use runtime::Context;

const SIZE: usize = 0x20000;

fn run(name: &str, f: impl FnOnce()) {
    in_own_process_with_env(name, &[("THESEUS_NET", "loopback")], f);
}

macro_rules! here {
    ($name:literal) => {
        concat!(module_path!(), "::", $name)
    };
}

fn recv(ctx: &mut Context, s: u32) -> (i32, u32) {
    let r = ws2_32::recv(ctx, s, BUF, 16, 0);
    (r, error(ctx))
}

/// A thread blocked in recv on `s`.
fn receiver(s: u32) -> std::thread::JoinHandle<Option<(i32, u32)>> {
    let t = guest_thread(9, SIZE, move |ctx| recv(ctx, s));
    blocked(s, 1);
    t
}

#[test]
fn close_under_recv() {
    run(here!("close_under_recv"), || {
        let mut ctx = setup(SIZE);
        let (c, a) = pair(&mut ctx);
        let t = receiver(c);
        ws2_32::WSASetLastError(&mut ctx, 0x1234);
        assert_eq!(ws2_32::closesocket(&mut ctx, c), 0);
        assert_eq!(error(&mut ctx), 0x1234);
        assert_eq!(t.join().unwrap(), Some((-1, WSAEINVAL)));
        // The connection closed with the socket.
        assert_eq!(recv(&mut ctx, a).0, 0);
    });
}

#[test]
fn close_under_accept() {
    run(here!("close_under_accept"), || {
        let mut ctx = setup(SIZE);
        let (l, _) = listener(&mut ctx);
        let t = guest_thread(9, SIZE, move |ctx| {
            let r = ws2_32::accept(ctx, l, 0, 0);
            (r, error(ctx))
        });
        blocked(l, 1);
        // A shut down listener: refused, and the accept stays blocked.
        assert_eq!(ws2_32::shutdown(&mut ctx, l, 2), -1);
        assert_eq!(error(&mut ctx), WSAENOTCONN);
        assert_eq!(waiters_of(l), 1);
        assert_eq!(ws2_32::closesocket(&mut ctx, l), 0);
        assert_eq!(t.join().unwrap(), Some((-1, ERROR_OPERATION_ABORTED)));
    });
}

#[test]
fn shutdown_receive_leaves_a_recv_blocked() {
    run(here!("shutdown_receive_leaves_a_recv_blocked"), || {
        let mut ctx = setup(SIZE);
        let (c, a) = pair(&mut ctx);
        let t = receiver(c);
        assert_eq!(ws2_32::shutdown(&mut ctx, c, 0), 0);
        assert_eq!(waiters_of(c), 1);
        assert!(!t.is_finished());
        assert_eq!(ws2_32::closesocket(&mut ctx, a), 0);
        assert_eq!(t.join().unwrap().map(|r| r.0), Some(0));
    });
}

#[test]
fn close_leaves_a_send_blocked() {
    run(here!("close_leaves_a_send_blocked"), || {
        const ALL: usize = 8 << 20;
        let mut ctx = setup(SIZE);
        let (c, a) = pair(&mut ctx);
        let t = guest_thread(9, ALL + SIZE, move |ctx| {
            ws2_32::send(ctx, c, SIZE as u32, ALL as i32, 0)
        });
        blocked(c, 1);
        assert_eq!(ws2_32::closesocket(&mut ctx, c), 0);
        // The handle is gone, the call is not.
        assert_eq!(ws2_32::send(&mut ctx, c, BUF, 1, 0), -1);
        assert_eq!(error(&mut ctx), WSAENOTSOCK);
        assert!(!t.is_finished());
        // Read it all: the send ends, and then the connection does.
        let mut got = 0;
        loop {
            let n = ws2_32::recv(&mut ctx, a, BUF, 0x4000, 0);
            assert!(n >= 0, "recv: {}", error(&mut ctx));
            if n == 0 {
                break;
            }
            got += n as usize;
        }
        assert_eq!(got, ALL);
        assert_eq!(t.join().unwrap(), Some(ALL as i32));
    });
}

/// A blocked thread that is terminated leaves no waiter behind, and the socket goes on.
#[test]
fn terminate_thread_under_recv_and_accept() {
    run(here!("terminate_thread_under_recv_and_accept"), || {
        let mut ctx = setup(SIZE);
        let (c, a) = pair(&mut ctx);
        let (l, port) = listener(&mut ctx);
        let handles = [9, 10].map(|tid| {
            crate::kernel32::lock()
                .objects
                .add(crate::kernel32::Object::thread(tid, false))
        });
        let t = receiver(c);
        let u = guest_thread(10, SIZE, move |ctx| ws2_32::accept(ctx, l, 0, 0));
        blocked(l, 1);
        for h in handles {
            assert!(crate::kernel32::TerminateThread(&mut ctx, h, 1));
        }
        // Neither call returns: a terminated thread is parked for good, so it is never joined.
        blocked(c, 0);
        blocked(l, 0);
        assert!(!t.is_finished() && !u.is_finished());
        assert_eq!(ws2_32::send(&mut ctx, a, BUF, 3, 0), 3);
        assert_eq!(recv(&mut ctx, c).0, 3);
        let d = tcp(&mut ctx);
        loopback(&mut ctx, port);
        assert_eq!(ws2_32::connect(&mut ctx, d, ADDR, 16), 0);
        assert_ne!(ws2_32::accept(&mut ctx, l, 0, 0), -1);
        for s in [a, c, d, l] {
            assert_eq!(ws2_32::closesocket(&mut ctx, s), 0);
        }
    });
}

/// An APC runs inside the blocked call, which goes on: unless the APC closed its socket.
#[test]
fn apc_inside_recv() {
    run(here!("apc_inside_recv"), || {
        let mut ctx = setup(SIZE);
        for closes in [false, true] {
            let (c, a) = pair(&mut ctx);
            let tid = 9 + u32::from(closes);
            let (ran, seen) = std::sync::mpsc::channel();
            let t = guest_thread(tid, SIZE, move |ctx| {
                ON_CALLBACK.with(|cb| {
                    *cb.borrow_mut() = Some(Box::new(move |ctx, _, _| {
                        if closes {
                            assert_eq!(ws2_32::closesocket(ctx, c), 0);
                        }
                        ran.send(()).unwrap();
                    }))
                });
                recv(ctx, c)
            });
            blocked(c, 1);
            crate::kernel32::queue(tid, CALLBACK_A, vec![0; 5]);
            seen.recv_timeout(std::time::Duration::from_secs(60))
                .expect("the APC runs while recv is blocked");
            if closes {
                assert_eq!(t.join().unwrap(), Some((-1, WSAEINVAL)));
            } else {
                blocked(c, 1);
                assert_eq!(ws2_32::send(&mut ctx, a, BUF, 4, 0), 4);
                assert_eq!(t.join().unwrap().map(|r| r.0), Some(4));
                assert_eq!(ws2_32::closesocket(&mut ctx, c), 0);
            }
            assert_eq!(ws2_32::closesocket(&mut ctx, a), 0);
        }
    });
}

/// MSG_WAITALL with part of the buffer filled: a timeout and a close return what came.
#[test]
fn waitall_keeps_what_came() {
    run(here!("waitall_keeps_what_came"), || {
        const MSG_WAITALL: i32 = 8;
        let mut ctx = setup(SIZE);
        let (c, a) = pair(&mut ctx);
        // SO_RCVTIMEO 100 ms.
        ctx.memory.write::<u32>(LEN, 100);
        assert_eq!(ws2_32::setsockopt(&mut ctx, c, 0xffff, 0x1006, LEN, 4), 0);
        assert_eq!(ws2_32::send(&mut ctx, a, BUF, 3, 0), 3);
        assert_eq!(ws2_32::recv(&mut ctx, c, BUF, 6, MSG_WAITALL), 3);
        assert_eq!(ws2_32::send(&mut ctx, a, BUF, 2, 0), 2);
        assert_eq!(ws2_32::closesocket(&mut ctx, a), 0);
        assert_eq!(ws2_32::recv(&mut ctx, c, BUF, 6, MSG_WAITALL), 2);
        assert_eq!(recv(&mut ctx, c).0, 0);
    });
}
