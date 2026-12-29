//! An out-of-band byte is nothing to receive, whatever the host's poll says. Linux calls a
//! connection with only that byte readable when its receive window is no larger than the last
//! full segment, as here, or when its memory runs short (seen in a merge run). The answers are
//! the recording's: kernel32/testdata/sock_select.wine.txt, "oob byte only" and "oob byte read",
//! where the receive buffer has its usual size.

use super::tests_net_replay::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::ws2_32;

const SO_RCVBUF: i32 = 0x1002;
const MSG_OOB: i32 = 1;
const SEGMENT: [u8; 2000] = [b'a'; 2000];

/// (sender, receiver): the receiver has a small window and has read a full segment.
fn small_window(p: &mut Probe) -> (u32, u32) {
    let (l, port) = p.bound(true);
    assert_eq!(p.set(l, SOL_SOCKET, SO_RCVBUF, 1024), 0);
    assert_eq!(ws2_32::listen(&mut p.ctx, l, 5), 0);
    let c = p.tcp();
    let at = p.lo(port);
    assert_eq!(ws2_32::connect(&mut p.ctx, c, at, 16), 0);
    assert_eq!(p.wait_read(l, GUARD), 1);
    let a = ws2_32::accept(&mut p.ctx, l, 0, 0) as u32;
    p.close(l);
    let mut left = SEGMENT.len() as i32;
    assert_eq!(p.send(c, &SEGMENT, 0), left);
    while left > 0 {
        assert_eq!(p.wait_read(a, GUARD), 1);
        let n = ws2_32::recv(&mut p.ctx, a, BUF, left.min(256), 0);
        assert!(n > 0);
        left = left.saturating_sub(n);
    }
    (c, a)
}

#[test]
fn an_urgent_byte_alone_is_nothing_to_read() {
    in_own_process_with_env(
        concat!(module_path!(), "::an_urgent_byte_alone_is_nothing_to_read"),
        &[("THESEUS_NET", "loopback")],
        || {
            let mut p = Probe::new();
            let (c, a) = small_window(&mut p);
            assert_eq!(p.send(c, b"x", MSG_OOB), 1);
            assert_eq!(p.wait_for(a, 2, GUARD), 1);
            sleep(100);
            p.sel3("only", a, 0);
            // A select that asks to read alone waits its time out.
            assert_eq!(p.wait_read(a, 200), 0);
            assert_eq!(ws2_32::recv(&mut p.ctx, a, BUF, 1, MSG_OOB), 1);
            p.sel3("read", a, 100);
            assert_eq!(
                p.rows,
                [
                    "only: ret 2 err 0 read 0 write 1 except 1",
                    "read: ret 1 err 0 read 0 write 1 except 0",
                ]
            );
            // Ordinary data after it, and the end of the connection, are something to read.
            p.send(c, b"d", 0);
            assert_eq!(p.wait_read(a, GUARD), 1);
            assert_eq!(ws2_32::recv(&mut p.ctx, a, BUF, 8, 0), 1);
            assert_eq!(rd(&p.ctx, BUF, 1), b"d");
            p.close(c);
            assert_eq!(p.wait_read(a, GUARD), 1);
            assert_eq!(ws2_32::recv(&mut p.ctx, a, BUF, 8, 0), 0);
            p.close(a);
        },
    );
}

/// A receive blocked while only an out-of-band byte is there goes on waiting and gets the
/// ordinary byte that follows.
#[test]
fn a_blocked_receive_waits_past_an_urgent_byte() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::a_blocked_receive_waits_past_an_urgent_byte"
        ),
        &[("THESEUS_NET", "loopback")],
        || {
            let mut p = Probe::new();
            let (c, a) = small_window(&mut p);
            assert_eq!(p.send(c, b"x", MSG_OOB), 1);
            assert_eq!(p.wait_for(a, 2, GUARD), 1);
            let j = job(JOB_SIZE, false, move |ctx| {
                let n = ws2_32::recv(ctx, a, BUF, 8, 0);
                (n, rd(ctx, BUF, 1))
            });
            blocked(a, 1);
            assert!(!returned(&j, 300));
            p.send(c, b"d", 0);
            let done = finish(j);
            assert_eq!((done.ret, done.data.as_slice()), (1, &b"d"[..]));
            p.close(a);
            p.close(c);
        },
    );
}
