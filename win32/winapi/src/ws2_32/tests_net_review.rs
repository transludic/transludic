//! Review of ticket 3629, step 1: a call blocked before the socket's state changed, a full
//! receive after both directions ended, 64-bit buffer pointers, and an agent's launch.

#![cfg(all(unix, not(target_family = "wasm")))]

use super::net::errors::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::ws2_32;
use runtime::Context;
use std::time::{Duration, Instant};

const SIZE: usize = 0x20000;
const SET: u32 = 0xc000;
const TIMEVAL: u32 = 0xc100;
const FIONBIO: i32 = 0x8004_667eu32 as i32;

fn run(name: &str, f: impl FnOnce()) {
    in_own_process_with_env(name, &[("THESEUS_NET", "loopback")], f);
}

/// select on `s` in one set (0 read, 1 write, 2 except) of a 32-bit program.
fn select_one(ctx: &mut Context, s: u32, which: usize, ms: u32) -> i32 {
    ctx.memory.write::<u32>(SET, 1);
    ctx.memory.write::<u32>(SET + 4, s);
    ctx.memory.write::<u32>(TIMEVAL, ms / 1000);
    ctx.memory.write::<u32>(TIMEVAL + 4, ms % 1000 * 1000);
    let set = |k| if k == which { SET } else { 0 };
    ws2_32::select(ctx, 0, set(0), set(1), set(2), TIMEVAL)
}

/// Microsoft, select, writefds: "If processing a connect call (nonblocking), connection has
/// succeeded." The connect starts in another thread while the select is blocked.
#[test]
fn select_sees_a_connect_started_after_it() {
    run(
        concat!(module_path!(), "::select_sees_a_connect_started_after_it"),
        || {
            let mut ctx = setup(SIZE);
            let (_l, port) = listener(&mut ctx);
            let c = tcp(&mut ctx);
            ctx.memory.write::<u32>(LEN, 1);
            assert_eq!(ws2_32::ioctlsocket(&mut ctx, c, FIONBIO, LEN), 0);
            let t = guest_thread(9, SIZE, move |ctx| select_one(ctx, c, 1, 10_000));
            blocked(c, 1);
            // Let it get from registering into its sleep: a call that starts later sees the
            // connection anyway, and the test would show nothing.
            std::thread::sleep(Duration::from_millis(300));
            loopback(&mut ctx, port);
            if ws2_32::connect(&mut ctx, c, ADDR, 16) != 0 {
                assert_eq!(error(&mut ctx), WSAEWOULDBLOCK);
            }
            assert_eq!(t.join().unwrap(), Some(1));
        },
    );
}

/// Microsoft, recv, MSG_WAITALL completes when "The connection has been closed"; recorded in
/// sock_tcp: "recv MSG_WAITALL 6, peer sent 3 and closed: ret 3 err 0". Here this end has shut
/// down its sending first, and a select was blocked on the socket when the peer closed.
#[test]
fn waitall_ends_after_both_directions_ended() {
    run(
        concat!(module_path!(), "::waitall_ends_after_both_directions_ended"),
        || {
            let mut ctx = setup(SIZE);
            let (c, a) = pair(&mut ctx);
            assert_eq!(ws2_32::shutdown(&mut ctx, c, 1), 0);
            // Only out-of-band data would end it: it runs to its timeout.
            let t = guest_thread(9, SIZE, move |ctx| select_one(ctx, c, 2, 2000));
            blocked(c, 1);
            assert_eq!(ws2_32::send(&mut ctx, a, BUF, 3, 0), 3);
            assert_eq!(ws2_32::closesocket(&mut ctx, a), 0);
            assert_eq!(t.join().unwrap(), Some(0));
            const MSG_WAITALL: i32 = 8;
            let t = guest_thread(10, SIZE, move |ctx| {
                ws2_32::recv(ctx, c, BUF, 6, MSG_WAITALL)
            });
            let start = Instant::now();
            while !t.is_finished() {
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "recv still waits on a closed connection"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(t.join().unwrap(), Some(3));
        },
    );
}

/// Microsoft, WSASend, WSAEFAULT: a buffer that is not in the user address space. The guest
/// has no memory above 4 GB, so a WSABUF pointing there is refused, not cut to 32 bits.
#[cfg(feature = "x64")]
#[test]
fn a_send_buffer_above_4_gb_is_refused() {
    run(
        concat!(module_path!(), "::a_send_buffer_above_4_gb_is_refused"),
        || {
            let mut ctx = setup(SIZE);
            let (c, a) = pair(&mut ctx);
            ctx.memory.write::<u32>(LEN, 1);
            assert_eq!(ws2_32::ioctlsocket(&mut ctx, a, FIONBIO, LEN), 0);
            ctx.cpu.long_mode = true;
            // {u_long len; char *buf}, the pointer at 8.
            ctx.memory.write::<u32>(SET, 3);
            ctx.memory.write::<u32>(SET + 8, BUF);
            ctx.memory.write::<u32>(SET + 12, 1);
            let r = ws2_32::WSASend(&mut ctx, c, SET, 1, LEN, 0, 0, 0);
            assert_eq!((r, error(&mut ctx)), (-1, WSAEFAULT));
            // Nothing went out.
            assert_eq!(ws2_32::recv(&mut ctx, a, BUF, 16, 0), -1);
            assert_eq!(error(&mut ctx), WSAEWOULDBLOCK);
        },
    );
}

/// The rule (plans/NETWORK.md, section 5): nothing automated leaves the machine. A command run
/// by a coding agent has the desktop's WAYLAND_DISPLAY and the agent's own marker, CLAUDECODE.
/// Only the choice is looked at: no socket is made.
#[cfg(target_os = "linux")]
#[test]
fn an_agents_launch_stays_off_the_host() {
    in_own_process_with_env(
        concat!(module_path!(), "::an_agents_launch_stays_off_the_host"),
        &[
            ("CLAUDECODE", "1"),
            ("DISPLAY", ""),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("SDL_VIDEODRIVER", ""),
            ("SDL_VIDEO_DRIVER", ""),
        ],
        || {
            for name in [
                "NET",
                "HEADLESS",
                "UNATTENDED",
                "VCLOCK",
                "REPLAY",
                "REPLAY_CAPTURE",
                "DETERMINISTIC",
                "BOT",
            ] {
                // SAFETY: a child process that runs this one test, before anything else reads
                // the environment.
                unsafe {
                    std::env::remove_var(format!("THESEUS_{name}"));
                    std::env::remove_var(format!("UTSUSHI_{name}"));
                }
            }
            crate::launcher_asks_for_network();
            assert!(crate::wsock32::real_network().is_none());
        },
    );
}

/// A server closes its listener and starts another on the same port while a player it accepted
/// is still connected. Microsoft, "Using SO_REUSEADDR and SO_EXCLUSIVEADDRUSE", names only
/// SO_EXCLUSIVEADDRUSE sockets as unable to bind until the accepted connection is inactive.
#[test]
fn a_port_binds_again_while_an_accepted_connection_lives() {
    run(
        concat!(
            module_path!(),
            "::a_port_binds_again_while_an_accepted_connection_lives"
        ),
        || {
            let mut ctx = setup(SIZE);
            // `pair` has closed the listener; the accepted end keeps its port.
            let (_c, a) = pair(&mut ctx);
            let port = port_of(&mut ctx, a);
            let again = tcp(&mut ctx);
            loopback(&mut ctx, port);
            let r = ws2_32::bind(&mut ctx, again, ADDR, 16);
            assert_eq!((r, error(&mut ctx)), (0, 0));
            assert_eq!(ws2_32::listen(&mut ctx, again, 5), 0);
        },
    );
}
