//! A socket: an object in kernel32's handle table over a host socket, its state, its life.
//!
//! Lock order: a socket's lock (`lock_audit::SOCKET`) is never taken while kernel32's is held,
//! and nothing is taken while it is held.

use super::addr::{self, AF_INET, AF_INET6, Reach};
use super::errors::*;
use super::sys::{HostSocket, Want};
use crate::HANDLE;
use crate::gil::lock_audit;
use runtime::Context;
use std::collections::VecDeque;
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
    /// `any` as it was before a connect, which names the local address; a datagram socket's
    /// disconnect brings it back.
    pub hidden_any: bool,
    /// Written by `set_tcp` alone.
    tcp: Tcp,
    /// Events of blocked calls, to be set once the socket is unlocked (`Locked`'s drop).
    owed: Vec<HANDLE>,
    /// The peer as the program named it (getpeername; the host forgets it after a reset).
    pub peer: Option<SocketAddr>,
    pub shut_recv: bool,
    pub shut_send: bool,
    /// The connection was reset: every later transfer says so.
    pub reset: bool,
    /// Both directions are over: nothing more will happen to wait for.
    pub hung_up: bool,
    /// The other end has finished sending (seen while a call waited for out-of-band data;
    /// Linux only).
    pub peer_closed: bool,
    /// It came from accept: its port is its listener's, not one it holds.
    pub accepted: bool,
    /// The host's own name as of the last connect (a refused one gives the port back).
    pub local: Option<SocketAddr>,
    /// The calls blocked on this socket (wait.rs); the network thread polls for them.
    pub waiters: Vec<Waiter>,
    /// Sends that are blocked, awake or asleep: closesocket leaves them the host socket.
    pub sending: u32,
    /// IP_TTL (0: never set) and SO_RCVBUF as the program set them.
    pub ttl: u32,
    pub rcvbuf: Option<u32>,
    /// SO_ERROR.
    pub so_error: u32,
    /// SO_RCVTIMEO and SO_SNDTIMEO in milliseconds, 0 none.
    pub rcvtimeo: u32,
    pub sndtimeo: u32,
    /// struct linger's l_onoff, as the program gave it.
    pub linger_on: u16,
    pub linger_secs: u16,
    pub broadcast: bool,
    /// SIO_UDP_CONNRESET: a closed port is reported (Windows' default).
    pub connreset: bool,
    /// A send met a closed port's report: the next receive says so.
    pub port_reset: bool,
    pub oob_inline: bool,
    pub opts: super::options::Opts,
    /// A listener's connections WSAAccept's condition put off (CF_DEFER): the next accepts'.
    /// (More than one only where several threads accept at once.)
    pub deferred: VecDeque<(HostSocket, SocketAddr)>,
    /// One its condition answered with no verdict: held open, never offered again.
    pub orphan: Option<HostSocket>,
    /// When the connection was made (SO_CONNECT_TIME).
    pub connected_at: Option<std::time::Instant>,
}

impl State {
    pub fn tcp(&self) -> Tcp {
        self.tcp
    }

    /// The one writer of `tcp`. What a blocked call may wait for depends on it, so a change
    /// wakes each of them to look again, and the network thread to poll for what they then ask.
    pub fn set_tcp(&mut self, to: Tcp) {
        if self.tcp != to {
            self.tcp = to;
            self.owed.extend(self.waiters.iter().map(|w| w.event));
        }
    }
}

/// A blocked call: what it waits for and the event that wakes it.
pub struct Waiter {
    /// One per blocked call, the same on every socket a select waits on.
    pub id: u64,
    pub want: Want,
    pub event: HANDLE,
    /// A blocked send goes on after closesocket, so the host socket stays open for it.
    pub send: bool,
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
    /// Declared last: dropped once the socket is unlocked.
    owed: Owed,
}

/// Events to set now that no socket is locked.
struct Owed(Vec<HANDLE>);

impl Drop for Owed {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        for event in std::mem::take(&mut self.0) {
            crate::kernel32::signal_event(event);
        }
        super::thread::rewatch();
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.owed.0 = std::mem::take(&mut self.state.owed);
    }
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
            owed: Owed(Vec::new()),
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

/// The last handle of `sock` is gone (kernel32 calls this, holding no lock). Blocked calls are
/// woken to find `closing`; a blocked send stays blocked and keeps the host socket (sock_life).
pub fn teardown(sock: &Arc<Socket>) {
    // A socket WSASocket made a second handle for lives while one is left.
    if crate::kernel32::socket_handles()
        .into_iter()
        .any(|h| crate::kernel32::socket_of(h).is_some_and(|other| Arc::ptr_eq(&other, sock)))
    {
        return;
    }
    let (wake, host) = {
        let mut s = sock.lock();
        s.closing = true;
        s.deferred.clear();
        s.orphan = None;
        let wake: Vec<HANDLE> = s
            .waiters
            .iter()
            .filter(|w| !w.send)
            .map(|w| w.event)
            .collect();
        s.waiters.retain(|w| w.send);
        let host = if s.sending == 0 { s.host.take() } else { None };
        (wake, host)
    };
    for event in wake {
        crate::kernel32::signal_event(event);
    }
    if let Some(host) = host {
        // The closer dropped the handle under kernel32's lock and waits here, after unlocking:
        // the network thread must never wait for that lock while a closer holds it.
        super::thread::forget(sock);
        release(sock, host);
    }
}

/// SO_LINGER with a time of 0: closing the descriptor resets the connection.
pub fn reset_if_asked(sock: &Socket, host: &HostSocket) {
    let asked = {
        let s = sock.lock();
        s.linger_on != 0 && s.linger_secs == 0
    };
    if sock.stream
        && asked
        && let Err(e) = host.set_linger(true, 0)
    {
        log::warn!("closesocket: SO_LINGER not set: {}", from_errno(e));
    }
}

/// Close the descriptor, as SO_LINGER says, or leave that to whoever still polls it.
pub fn release(sock: &Arc<Socket>, host: Arc<HostSocket>) {
    let (on, secs, nonblocking) = {
        let s = sock.lock();
        (s.linger_on != 0, s.linger_secs, s.nonblocking)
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

/// How many calls are blocked on socket `s` (awake ones between two sleeps not counted).
#[cfg(test)]
pub fn waiters_of(s: u32) -> usize {
    crate::kernel32::socket_of(HANDLE::from_raw(s)).map_or(0, |sock| sock.lock().waiters.len())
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
