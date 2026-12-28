//! A socket: an object in kernel32's handle table over a host socket, its state, its life.
//!
//! Lock order: a socket's lock (`lock_audit::SOCKET`) is never taken while kernel32's is held,
//! and nothing is taken while it is held.

use super::addr::{self, AF_INET, AF_INET6, Reach};
use super::errors::*;
use super::sys::HostSocket;
use crate::HANDLE;
use crate::gil::lock_audit;
use runtime::Context;
use std::net::SocketAddr;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub const INVALID_SOCKET: u32 = 0xffff_ffff;
pub const SOCKET_ERROR: i32 = -1;

pub const SOCK_STREAM: i32 = 1;
pub const SOCK_DGRAM: i32 = 2;
const SOCK_RAW: i32 = 3;

/// Where a stream socket stands. A datagram socket is always Idle.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tcp {
    #[default]
    Idle,
    Connecting,
    Connected,
    Listening,
    /// A connect was refused or gave up (the error is in `so_error`).
    Failed,
}

#[derive(Default)]
pub struct State {
    /// None once closed. Whoever uses the descriptor after unlocking holds a clone, so its
    /// number isn't given out again while it is in use.
    pub host: Option<Arc<HostSocket>>,
    /// closesocket has run.
    pub closing: bool,
    pub nonblocking: bool,
    pub bound: bool,
    /// The program bound to "any" (or never bound, and was bound for it) where the host has
    /// 127.0.0.1: getsockname says any.
    pub any: bool,
    pub tcp: Tcp,
    /// The peer as the program named it (getpeername; the host forgets it after a reset).
    pub peer: Option<SocketAddr>,
    pub shut_recv: bool,
    pub shut_send: bool,
    /// The connection was reset: every later transfer says so.
    pub reset: bool,
    /// Both directions are over: nothing more will happen to wait for.
    pub hung_up: bool,
    /// SO_ERROR.
    pub so_error: u32,
    /// SO_RCVTIMEO and SO_SNDTIMEO in milliseconds, 0 none.
    pub rcvtimeo: u32,
    pub sndtimeo: u32,
    pub linger_on: bool,
    pub linger_secs: u16,
    pub broadcast: bool,
    /// SIO_UDP_CONNRESET: a closed port is reported (Windows' default).
    pub connreset: bool,
    pub oob_inline: bool,
}

pub struct Socket {
    pub v6: bool,
    pub stream: bool,
    state: Mutex<State>,
}

/// The entry in kernel32's handle table.
pub struct SocketRef {
    pub sock: Arc<Socket>,
    pub refs: u32,
}

/// A socket's state, locked. The audit's guard goes after the lock's.
pub struct Locked<'a> {
    state: MutexGuard<'a, State>,
    _audit: lock_audit::Guard,
}

impl Deref for Locked<'_> {
    type Target = State;
    fn deref(&self) -> &State {
        &self.state
    }
}

impl DerefMut for Locked<'_> {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.state
    }
}

impl Socket {
    pub fn lock(&self) -> Locked<'_> {
        let audit = lock_audit::push(lock_audit::SOCKET, "socket");
        Locked {
            state: self.state.lock().unwrap_or_else(PoisonError::into_inner),
            _audit: audit,
        }
    }

    pub fn new(v6: bool, stream: bool, host: HostSocket) -> Arc<Socket> {
        Arc::new(Socket {
            v6,
            stream,
            state: Mutex::new(State {
                host: Some(Arc::new(host)),
                connreset: true,
                ..State::default()
            }),
        })
    }
}

/// SOCKET_ERROR (or INVALID_SOCKET) with `err` as the last error.
pub fn fail(err: u32) -> i32 {
    crate::kernel32::set_last_error(err);
    SOCKET_ERROR
}

/// A successful call that leaves the last error 0.
pub fn done(ret: i32) -> i32 {
    crate::kernel32::set_last_error(0);
    ret
}

/// How far the running network reaches; None when sockets aren't host sockets.
pub fn reach() -> Option<Reach> {
    crate::wsock32::real_running()
}

/// Whether calls answer here: a real network is selected and WSAStartup has run.
pub fn on() -> bool {
    reach().is_some()
}

/// The socket `s` names, or None with WSAENOTSOCK set.
pub fn get(s: u32) -> Option<Arc<Socket>> {
    let sock = crate::kernel32::socket_of(HANDLE::from_raw(s));
    if sock.is_none() {
        crate::kernel32::set_last_error(WSAENOTSOCK);
    }
    sock
}

/// The host socket type and family for socket()'s arguments (sock_life; Microsoft: socket).
/// A zero is taken from the other arguments.
pub fn kind(af: i32, ty: i32, protocol: i32) -> Result<(bool, bool), u32> {
    let v6 = match af {
        0 if ty != 0 || protocol != 0 => false,
        _ if af == i32::from(AF_INET) => false,
        _ if af == i32::from(AF_INET6) => true,
        _ => return Err(WSAEAFNOSUPPORT),
    };
    let ty = match ty {
        0 if protocol == 17 => SOCK_DGRAM,
        0 => SOCK_STREAM,
        SOCK_STREAM | SOCK_DGRAM | SOCK_RAW => ty,
        _ => return Err(WSAESOCKTNOSUPPORT),
    };
    match (ty, protocol) {
        (SOCK_STREAM, 0 | 6) => Ok((v6, true)),
        (SOCK_DGRAM, 0 | 17) => Ok((v6, false)),
        // Raw sockets need privilege, here as on Windows without it.
        (SOCK_RAW, p) if p != 0 => Err(WSAEACCES),
        _ => Err(WSAEPROTONOSUPPORT),
    }
}

/// socket and WSASocket: a new handle, or INVALID_SOCKET with the error set.
pub fn create(af: i32, ty: i32, protocol: i32, inherit: bool) -> u32 {
    let made = kind(af, ty, protocol).and_then(|(v6, stream)| {
        let host = HostSocket::open(v6, stream).map_err(from_errno)?;
        Ok((v6, stream, host))
    });
    let (v6, stream, host) = match made {
        Ok(made) => made,
        Err(e) => {
            crate::kernel32::set_last_error(e);
            return INVALID_SOCKET;
        }
    };
    if !stream {
        // Closed-port reports on unconnected sockets (Linux; nothing to do elsewhere).
        if let Err(e) = host.report_port_errors(v6, true) {
            log::warn!("socket: no closed-port reports: {}", from_errno(e));
        }
    }
    let handle = crate::kernel32::add_socket(Socket::new(v6, stream, host)).to_raw();
    crate::kernel32::handle_inherits(handle, inherit);
    crate::kernel32::set_last_error(0);
    handle
}

/// closesocket. The last handle takes the socket down (`teardown`).
pub fn close(s: u32) -> i32 {
    if crate::kernel32::close_socket(HANDLE::from_raw(s)) {
        0
    } else {
        fail(WSAENOTSOCK)
    }
}

/// The last WSACleanup: every socket closes, duplicates and all.
pub fn close_all(_ctx: &mut Context) {
    for handle in crate::kernel32::socket_handles() {
        while crate::kernel32::close_socket(handle) {}
    }
}

/// The last handle of `sock` is gone (kernel32 calls this, holding no lock).
pub fn teardown(sock: &Arc<Socket>) {
    let host = {
        let mut s = sock.lock();
        s.closing = true;
        s.host.take()
    };
    if let Some(host) = host {
        release(sock, host);
    }
}

/// Close the descriptor, as SO_LINGER says, or leave that to whoever still polls it.
pub fn release(sock: &Arc<Socket>, host: Arc<HostSocket>) {
    let (on, secs, nonblocking) = {
        let s = sock.lock();
        (s.linger_on, s.linger_secs, s.nonblocking)
    };
    // A non-blocking socket's close never waits (the data goes on being sent); 0 resets.
    let lingers = sock.stream && on && secs != 0 && !nonblocking;
    if sock.stream && on && (secs == 0 || lingers) {
        if let Err(e) = host.set_linger(true, secs) {
            log::warn!("closesocket: SO_LINGER not set: {}", from_errno(e));
        }
    }
    // A select may hold a clone for one poll: give it a moment, so the port is free when this
    // returns. Never without bound: its thread may be suspended or gone, and then the last
    // holder closes.
    let mut host = host;
    for _ in 0..1000 {
        match Arc::try_unwrap(host) {
            Ok(last) => {
                if lingers {
                    crate::gil::blocking(move || drop(last));
                }
                return;
            }
            Err(shared) => host = shared,
        }
        std::thread::yield_now();
    }
}

/// getsockname's address: "any" where the program asked for it and the host has 127.0.0.1.
pub fn shown_name(s: &State, mut at: SocketAddr) -> SocketAddr {
    if s.any {
        at.set_ip(match at {
            SocketAddr::V4(_) => std::net::Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
        });
    }
    at
}

/// Write `name` for getsockname and getpeername.
pub fn put_name(ctx: &mut Context, name: u32, namelen: u32, at: &SocketAddr) -> i32 {
    match addr::write(ctx, name, namelen, at) {
        Ok(()) => done(0),
        Err(e) => fail(e),
    }
}
