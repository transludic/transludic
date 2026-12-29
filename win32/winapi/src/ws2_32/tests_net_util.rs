//! Sockets on the loopback network, for the socket tests. Each thread has a context (and guest
//! memory) of its own; the sockets are the process's.

use super::net::sock::waiters_of;
use crate::test_util::context_with;
use runtime::Context;
use std::time::{Duration, Instant};

pub const WSADATA: u32 = 0x9000;
pub const ADDR: u32 = 0xa000;
pub const LEN: u32 = 0xa100;
pub const BUF: u32 = 0xb000;

pub const NONE: u32 = u32::MAX;

pub fn error(ctx: &mut Context) -> u32 {
    crate::ws2_32::WSAGetLastError(ctx) as u32
}

/// A context with `size` bytes of guest memory, in a started process.
pub fn setup(size: usize) -> Context {
    let mut ctx = context_with(size);
    crate::kernel32::init_state(0x40_0000, 0..0);
    assert_eq!(crate::ws2_32::WSAStartup(&mut ctx, 0x0202, WSADATA), 0);
    ctx
}

pub fn tcp(ctx: &mut Context) -> u32 {
    let s = crate::ws2_32::socket(ctx, 2, 1, 6) as u32;
    assert_ne!(s, NONE);
    s
}

/// 127.0.0.1:port (network order) at ADDR.
pub fn loopback(ctx: &mut Context, port: [u8; 2]) {
    let mut a = [0u8; 16];
    a[0] = 2;
    [a[2], a[3]] = port;
    a[4] = 127;
    a[7] = 1;
    assert!(crate::guest::write_user(&mut ctx.memory, ADDR, &a));
}

pub fn port_of(ctx: &mut Context, s: u32) -> [u8; 2] {
    ctx.memory.write::<u32>(LEN, 16);
    assert_eq!(crate::ws2_32::getsockname(ctx, s, ADDR, LEN), 0);
    let b = crate::guest::user_bytes(&ctx.memory, ADDR + 2, 2).unwrap();
    [b[0], b[1]]
}

pub fn listener(ctx: &mut Context) -> (u32, [u8; 2]) {
    let l = tcp(ctx);
    loopback(ctx, [0, 0]);
    assert_eq!(crate::ws2_32::bind(ctx, l, ADDR, 16), 0);
    assert_eq!(crate::ws2_32::listen(ctx, l, 5), 0);
    let port = port_of(ctx, l);
    (l, port)
}

/// A connected pair: (the connecting end, the accepted one).
pub fn pair(ctx: &mut Context) -> (u32, u32) {
    let (l, port) = listener(ctx);
    let c = tcp(ctx);
    loopback(ctx, port);
    assert_eq!(crate::ws2_32::connect(ctx, c, ADDR, 16), 0);
    let a = crate::ws2_32::accept(ctx, l, 0, 0) as u32;
    assert_ne!(a, NONE);
    assert_eq!(crate::ws2_32::closesocket(ctx, l), 0);
    (c, a)
}

/// Wait until `n` calls are blocked on `s`. The limit is only a guard against a hang.
pub fn blocked(s: u32, n: usize) {
    let start = Instant::now();
    while waiters_of(s) != n {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no {n} calls blocked on socket {s:#x}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Run `f` as guest thread `tid` on a host thread of its own.
pub fn guest_thread<R: Send + 'static>(
    tid: u32,
    size: usize,
    f: impl FnOnce(&mut Context) -> R + Send + 'static,
) -> std::thread::JoinHandle<Option<R>> {
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        let mut out = None;
        crate::gil::thread_body(ticket, || {
            let mut ctx = context_with(size);
            ctx.thread_id = tid;
            // TerminateThread and SuspendThread know the thread by this; `ctx` stays here.
            crate::crash::set_context(&ctx);
            out = Some(f(&mut ctx));
        });
        out
    })
}
