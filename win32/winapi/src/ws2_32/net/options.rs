//! getsockopt and setsockopt: the options of SOL_SOCKET, IPPROTO_TCP and IPPROTO_IP, with the
//! lengths and errors each takes (sock_opt; Wine's sock.c test_set_getsockopt where it states a
//! value). Other options are refused.

use super::addr::{self, Reach};
use super::calls;
use super::errors::*;
use super::sock::{self, Socket, State, fail};
use super::tcp;
use super::wsa;
use runtime::Context;
use std::cell::Cell;
use std::sync::Arc;

const IPPROTO_IP: i32 = 0;
const IPPROTO_TCP: i32 = 6;
const IPPROTO_UDP: i32 = 17;
const IPPROTO_IPV6: i32 = 41;
const SOL_SOCKET: i32 = 0xffff;
const SO_OPENTYPE: i32 = 0x7008;

/// The largest datagram.
pub const MAX_DATAGRAM: u32 = 65507;
const DEFAULT_BUFFER: u32 = 65536;
/// What the recorded implementation reports for a new socket (sock_opt).
const DEFAULT_TTL: u32 = 64;
const DEFAULT_KEEPIDLE: u32 = 7200;
const DEFAULT_KEEPINTVL: u32 = 75;
const DEFAULT_KEEPCNT: u32 = 9;
/// The room for IPv4 options in a header.
const MAX_IP_OPTIONS: usize = 40;

thread_local! {
    /// SO_OPENTYPE is the calling thread's, whatever socket names it (sock_opt).
    static OPEN_TYPE: Cell<u32> = const { Cell::new(0) };
}

/// The options that are only stored or handed to the host (the rest are fields of State).
/// An accepted socket starts with its listener's.
#[derive(Clone, Default)]
pub struct Opts {
    pub reuseaddr: bool,
    pub exclusive: bool,
    keepalive: bool,
    dontroute: Option<bool>,
    nodelay: bool,
    sndbuf: Option<u32>,
    keepidle: Option<u32>,
    keepintvl: Option<u32>,
    keepcnt: Option<u32>,
    ip_options: Vec<u8>,
    tos: u32,
    multicast_if: [u8; 4],
    multicast_ttl: Option<u32>,
    multicast_loop: Option<bool>,
    /// (group, interface) joined.
    memberships: Vec<[u8; 8]>,
    dontfragment: Option<bool>,
    pktinfo: bool,
}

impl Opts {
    /// What SIO_KEEPALIVE_VALS set (times in seconds), for getsockopt and an accepted socket.
    pub fn keep_alive(&mut self, on: bool, idle: u32, interval: u32) {
        self.keepalive = on;
        if on {
            self.keepidle = Some(idle);
            self.keepintvl = Some(interval);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Opt {
    Debug,
    AcceptConn,
    ReuseAddr,
    KeepAlive,
    DontRoute,
    Broadcast,
    Linger,
    OobInline,
    DontLinger,
    Exclusive,
    SndBuf,
    RcvBuf,
    SndTimeo,
    RcvTimeo,
    Error,
    Type,
    MaxMsgSize,
    RandomizePort,
    ConnectTime,
    NoDelay,
    KeepIdle,
    KeepCnt,
    KeepIntvl,
    IpOptions,
    Tos,
    Ttl,
    MulticastIf,
    MulticastTtl,
    MulticastLoop,
    AddMembership,
    DropMembership,
    DontFragment,
    PktInfo,
}

/// How an option takes and gives its value.
#[derive(Clone, Copy)]
enum Shape {
    /// A BOOLEAN: one byte.
    Byte,
    /// A BOOL that also takes and gives fewer bytes.
    Bool,
    /// Four bytes; a get with less room zeroes it and fails.
    Int,
    /// Four bytes; a get with less room copies nothing.
    Time,
    /// Four bytes; a get leaves *optlen alone.
    Fixed,
    /// The IPPROTO_IP numbers: one to four bytes in, one or four out.
    Ip,
    /// Four bytes; a get with less room sets *optlen to 0.
    Keep,
}

fn shape(opt: Opt) -> Shape {
    use Opt::*;
    match opt {
        KeepAlive | DontRoute | NoDelay => Shape::Byte,
        ReuseAddr | Exclusive | Broadcast | OobInline | DontLinger => Shape::Bool,
        Linger | SndBuf | RcvBuf => Shape::Int,
        SndTimeo | RcvTimeo | AcceptConn | Error | MaxMsgSize | RandomizePort | ConnectTime => {
            Shape::Time
        }
        Debug | Type => Shape::Fixed,
        KeepIdle | KeepCnt | KeepIntvl => Shape::Keep,
        IpOptions | Tos | Ttl | MulticastIf | MulticastTtl | MulticastLoop | AddMembership
        | DropMembership | DontFragment | PktInfo => Shape::Ip,
    }
}

/// The option (level, name) names on this kind of socket, or the error.
fn find(stream: bool, level: i32, name: i32, setting: bool) -> Result<Opt, u32> {
    use Opt::*;
    let opt = match (level, name) {
        (SOL_SOCKET, 0x1) => Some(Debug),
        (SOL_SOCKET, 0x2) if !setting => Some(AcceptConn),
        (SOL_SOCKET, 0x4) => Some(ReuseAddr),
        (SOL_SOCKET, 0x8) => Some(KeepAlive),
        (SOL_SOCKET, 0x10) => Some(DontRoute),
        (SOL_SOCKET, 0x20) => Some(Broadcast),
        // A datagram socket takes SO_LINGER and SO_DONTLINGER and never gives them.
        (SOL_SOCKET, 0x80) if stream || setting => Some(Linger),
        (SOL_SOCKET, -0x81) if stream || setting => Some(DontLinger),
        (SOL_SOCKET, 0x100) => Some(OobInline),
        (SOL_SOCKET, -0x5) => Some(Exclusive),
        (SOL_SOCKET, 0x1001) => Some(SndBuf),
        (SOL_SOCKET, 0x1002) => Some(RcvBuf),
        (SOL_SOCKET, 0x1005) => Some(SndTimeo),
        (SOL_SOCKET, 0x1006) => Some(RcvTimeo),
        (SOL_SOCKET, 0x1007) => Some(Error),
        (SOL_SOCKET, 0x1008) if !setting => Some(Type),
        (SOL_SOCKET, 0x2003) if !setting => Some(MaxMsgSize),
        (SOL_SOCKET, 0x3005) if setting => Some(RandomizePort),
        (SOL_SOCKET, 0x700c) if !setting => Some(ConnectTime),
        // Refused by the recorded implementation too: no line in the log.
        (
            SOL_SOCKET,
            0x2 | 0x40 | 0x80 | -0x81 | 0x1003 | 0x1004 | 0x1008 | 0x2003 | 0x3002 | 0x3005
            | 0x7009 | 0x700a | 0x700c,
        ) => return Err(WSAENOPROTOOPT),
        (IPPROTO_TCP, 1 | 3 | 16 | 17) if !stream => {
            return Err(if setting { WSAEINVAL } else { WSAEOPNOTSUPP });
        }
        (IPPROTO_TCP, 1) => Some(NoDelay),
        (IPPROTO_TCP, 3) => Some(KeepIdle),
        (IPPROTO_TCP, 16) => Some(KeepCnt),
        (IPPROTO_TCP, 17) => Some(KeepIntvl),
        (IPPROTO_TCP, 2 | 4 | 5) => return Err(WSAENOPROTOOPT),
        (IPPROTO_IP, 2) => return Err(WSAEINVAL),
        (IPPROTO_IP, 9 | 10 | 11 | 19) if stream => return Err(WSAEINVAL),
        (IPPROTO_IP, 1) => Some(IpOptions),
        (IPPROTO_IP, 3) => Some(Tos),
        (IPPROTO_IP, 4) => Some(Ttl),
        (IPPROTO_IP, 9) => Some(MulticastIf),
        (IPPROTO_IP, 10) => Some(MulticastTtl),
        (IPPROTO_IP, 11) => Some(MulticastLoop),
        (IPPROTO_IP, 12) if setting && !stream => Some(AddMembership),
        (IPPROTO_IP, 13) if setting && !stream => Some(DropMembership),
        (IPPROTO_IP, 14) => Some(DontFragment),
        (IPPROTO_IP, 19) => Some(PktInfo),
        (SOL_SOCKET | IPPROTO_IP | IPPROTO_TCP | IPPROTO_UDP | IPPROTO_IPV6, _) => None,
        _ => return Err(WSAEINVAL),
    };
    opt.ok_or_else(|| {
        let call = if setting { "setsockopt" } else { "getsockopt" };
        crate::faked::faked!(
            "ws2_32",
            "{call} level {level:#x} option {name:#x}: WSAENOPROTOOPT"
        );
        WSAENOPROTOOPT
    })
}

/// The first `n` (at most 4) bytes the program gives, zero-extended.
fn value_of(ctx: &Context, at: u32, n: u32) -> Result<u32, u32> {
    let n = n.min(4);
    let mut word = [0u8; 4];
    if n != 0 {
        if !crate::kernel32::vprot::range_allows(at, n, false) {
            return Err(WSAEFAULT);
        }
        let bytes = crate::guest::user_bytes(&ctx.memory, at, n as usize).ok_or(WSAEFAULT)?;
        for (to, from) in word.iter_mut().zip(bytes) {
            *to = *from;
        }
    }
    Ok(u32::from_le_bytes(word))
}

/// What a set came to: whether it leaves the last error as it was.
type Keeps = bool;

pub fn setsockopt(ctx: &mut Context, s: u32, level: i32, name: i32, value: u32, len: i32) -> i32 {
    if (level, name) == (SOL_SOCKET, SO_OPENTYPE) {
        return finish(set_open_type(ctx, value, len));
    }
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    finish(set(ctx, &sock, level, name, value, len))
}

fn finish(r: Result<Keeps, u32>) -> i32 {
    match r {
        Ok(true) => 0,
        Ok(false) => sock::done(0),
        Err(e) => fail(e),
    }
}

fn set_open_type(ctx: &Context, value: u32, len: i32) -> Result<Keeps, u32> {
    if value == 0 || (len as u32) < 4 {
        return Err(WSAEFAULT);
    }
    let v = value_of(ctx, value, 4)?;
    OPEN_TYPE.with(|t| t.set(v));
    Ok(false)
}

fn set(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    level: i32,
    name: i32,
    value: u32,
    len: i32,
) -> Result<Keeps, u32> {
    if value == 0 {
        return Err(WSAEFAULT);
    }
    let opt = find(sock.stream, level, name, true)?;
    if opt == Opt::IpOptions {
        return set_ip_options(ctx, sock, value, len);
    }
    if matches!(opt, Opt::AddMembership | Opt::DropMembership) {
        return set_membership(ctx, sock, opt == Opt::AddMembership, value, len);
    }
    // The length as the bytes to take.
    let n = len as u32;
    let v = match shape(opt) {
        Shape::Byte | Shape::Ip | Shape::Keep if len < 0 => return Err(WSAENOBUFS),
        Shape::Byte | Shape::Ip if n == 0 => return Err(WSAEFAULT),
        Shape::Byte => u32::from(value_of(ctx, value, 1)? != 0),
        // SO_DONTLINGER takes a whole BOOL whatever the length says (sock_opt).
        Shape::Bool if opt == Opt::DontLinger => {
            value_of(ctx, value, 4).or_else(|_| value_of(ctx, value, n))?
        }
        Shape::Bool => value_of(ctx, value, n)?,
        // One byte, unless the program gives four (sock_opt's IP_TTL).
        Shape::Ip => value_of(ctx, value, if n < 4 { 1 } else { 4 })?,
        Shape::Int | Shape::Time | Shape::Fixed | Shape::Keep => {
            if n < 4 {
                return Err(WSAEFAULT);
            }
            value_of(ctx, value, 4)?
        }
    };
    let limit = match opt {
        Opt::Tos | Opt::Ttl | Opt::MulticastTtl | Opt::KeepCnt => 255,
        _ => u32::MAX,
    };
    if v > limit {
        return Err(WSAEINVAL);
    }
    let on = v != 0;
    let mut s = sock.lock();
    let host = s.host.clone().ok_or(WSAENOTSOCK)?;
    // IPPROTO_IP options of an IPv6 socket are only kept (IP_TTL: its hop limit).
    let v4 = !sock.v6;
    match opt {
        Opt::Debug | Opt::RandomizePort => return Ok(true),
        // The pending error stays (sock_opt).
        Opt::Error => {}
        Opt::ReuseAddr => {
            if on && s.opts.exclusive {
                return Err(WSAEINVAL);
            }
            // A stream socket's host flag is always on, and `port_taken` decides (calls.rs).
            if !sock.stream {
                host.set_reuse(on).map_err(from_errno)?;
            }
            s.opts.reuseaddr = on;
        }
        Opt::Exclusive => {
            if on && s.opts.reuseaddr {
                return Err(WSAEINVAL);
            }
            s.opts.exclusive = on;
        }
        Opt::KeepAlive => {
            host.set_keepalive(on).map_err(from_errno)?;
            s.opts.keepalive = on;
        }
        Opt::DontRoute => s.opts.dontroute = Some(on),
        Opt::Broadcast => {
            host.set_broadcast(on).map_err(from_errno)?;
            s.broadcast = on;
        }
        Opt::OobInline => {
            host.set_oob_inline(on).map_err(from_errno)?;
            s.oob_inline = on;
        }
        // struct linger: two u_shorts.
        Opt::Linger => {
            s.linger_on = v as u16;
            s.linger_secs = (v >> 16) as u16;
        }
        Opt::DontLinger => s.linger_on = u16::from(!on),
        Opt::SndBuf => {
            // The host's smallest buffer refuses a large datagram, and Microsoft's setsockopt
            // and SOL_SOCKET pages name no such limit: a datagram socket's host buffer doesn't
            // go below the default, nor does anyone's for 0. getsockopt gives the program's
            // number back.
            let room = if sock.stream && v != 0 {
                v
            } else {
                v.max(DEFAULT_BUFFER)
            };
            host.set_send_buffer(room).map_err(from_errno)?;
            s.opts.sndbuf = Some(v);
        }
        Opt::RcvBuf => {
            host.set_recv_buffer(v).map_err(from_errno)?;
            s.rcvbuf = Some(v);
        }
        Opt::RcvTimeo => s.rcvtimeo = v,
        Opt::SndTimeo => s.sndtimeo = v,
        Opt::NoDelay => {
            host.set_nodelay(on).map_err(from_errno)?;
            s.opts.nodelay = on;
        }
        Opt::KeepIdle => {
            host.set_keep_idle(v).map_err(from_errno)?;
            s.opts.keepidle = Some(v);
        }
        Opt::KeepIntvl => {
            host.set_keep_interval(v).map_err(from_errno)?;
            s.opts.keepintvl = Some(v);
        }
        Opt::KeepCnt => {
            host.set_keep_count(v).map_err(from_errno)?;
            s.opts.keepcnt = Some(v);
        }
        Opt::Tos => {
            if v4 {
                host.set_tos(v).map_err(from_errno)?;
            }
            s.opts.tos = v;
        }
        Opt::Ttl => {
            host.set_ttl(sock.v6, v).map_err(from_errno)?;
            s.ttl = v;
        }
        Opt::MulticastIf => {
            if n < 4 {
                return Err(WSAEFAULT);
            }
            let interface = v.to_le_bytes();
            // Loopback: no multicast is sent, so the host needs no interface.
            if v4 && calls::reach() == Reach::Host {
                host.set_multicast_if(interface).map_err(from_errno)?;
            }
            s.opts.multicast_if = interface;
        }
        Opt::MulticastTtl => {
            if v4 {
                host.set_multicast_ttl(v).map_err(from_errno)?;
            }
            s.opts.multicast_ttl = Some(v);
        }
        Opt::MulticastLoop => {
            if v4 {
                host.set_multicast_loop(on).map_err(from_errno)?;
            }
            s.opts.multicast_loop = Some(on);
        }
        Opt::DontFragment => {
            if v4 {
                host.set_dont_fragment(on).map_err(from_errno)?;
            }
            s.opts.dontfragment = Some(on);
        }
        Opt::PktInfo => s.opts.pktinfo = on,
        Opt::AcceptConn
        | Opt::Type
        | Opt::MaxMsgSize
        | Opt::ConnectTime
        | Opt::IpOptions
        | Opt::AddMembership
        | Opt::DropMembership => return Err(WSAENOPROTOOPT),
    }
    Ok(false)
}

/// IP_OPTIONS is kept and given back. It isn't put on packets: a source route would send them
/// through other machines.
fn set_ip_options(ctx: &Context, sock: &Arc<Socket>, value: u32, len: i32) -> Result<Keeps, u32> {
    let len = usize::try_from(len).map_err(|_| WSAENOBUFS)?;
    if len > MAX_IP_OPTIONS {
        return Err(WSAEINVAL);
    }
    let bytes = if len == 0 {
        Vec::new()
    } else {
        crate::guest::user_bytes(&ctx.memory, value, len)
            .ok_or(WSAEFAULT)?
            .to_vec()
    };
    if bytes.iter().any(|&b| b != 0) {
        crate::faked::faked!("ws2_32", "IP_OPTIONS: kept, not put on packets");
    }
    sock.lock().opts.ip_options = bytes;
    Ok(false)
}

/// IP_ADD_MEMBERSHIP and IP_DROP_MEMBERSHIP: struct ip_mreq, the group and the interface.
fn set_membership(
    ctx: &Context,
    sock: &Arc<Socket>,
    add: bool,
    value: u32,
    len: i32,
) -> Result<Keeps, u32> {
    if len < 8 {
        return Err(WSAEFAULT);
    }
    let bytes = crate::guest::user_bytes(&ctx.memory, value, 8).ok_or(WSAEFAULT)?;
    let mreq: [u8; 8] = addr::bytes_at(bytes, 0);
    let [first, ..] = mreq;
    if !(224..=239).contains(&first) {
        return Err(WSAEINVAL);
    }
    let mut s = sock.lock();
    let joined = s.opts.memberships.iter().position(|m| *m == mreq);
    if !add && joined.is_none() {
        return Err(WSAEINVAL);
    }
    // Loopback: nothing can be sent to a group, and joining one would tell the network.
    if calls::reach() == Reach::Host && !sock.v6 {
        let host = s.host.clone().ok_or(WSAENOTSOCK)?;
        host.membership(add, mreq).map_err(from_errno)?;
    } else {
        crate::faked::faked!(
            "ws2_32",
            "multicast membership on the loopback network: kept, the group isn't joined"
        );
    }
    if add {
        s.opts.memberships.push(mreq);
    } else {
        s.opts.memberships.retain(|m| *m != mreq);
    }
    Ok(false)
}

/// The value of `opt` as four little-endian bytes' worth.
fn current(sock: &Socket, s: &mut State, opt: Opt) -> Result<u32, u32> {
    Ok(match opt {
        Opt::Debug => 0,
        Opt::AcceptConn => u32::from(s.tcp() == sock::Tcp::Listening),
        Opt::ReuseAddr => u32::from(s.opts.reuseaddr),
        Opt::Exclusive => u32::from(s.opts.exclusive),
        Opt::KeepAlive => u32::from(s.opts.keepalive),
        // New sockets report it set (sock_opt).
        Opt::DontRoute => u32::from(s.opts.dontroute.unwrap_or(true)),
        Opt::Broadcast => u32::from(s.broadcast),
        Opt::OobInline => u32::from(s.oob_inline),
        Opt::Linger => u32::from(s.linger_on) | u32::from(s.linger_secs) << 16,
        Opt::DontLinger => u32::from(s.linger_on == 0),
        Opt::SndBuf => s.opts.sndbuf.unwrap_or(DEFAULT_BUFFER),
        Opt::RcvBuf => s.rcvbuf.unwrap_or(DEFAULT_BUFFER),
        Opt::SndTimeo => s.sndtimeo,
        Opt::RcvTimeo => s.rcvtimeo,
        Opt::Error => {
            tcp::settle(sock, s);
            s.so_error
        }
        Opt::Type => {
            if sock.stream {
                1
            } else {
                2
            }
        }
        Opt::MaxMsgSize => MAX_DATAGRAM,
        // Seconds since the connection was made; all ones without one (Wine's sock.c).
        Opt::ConnectTime => {
            tcp::settle(sock, s);
            s.connected_at.map_or(u32::MAX, |t| {
                u32::try_from(t.elapsed().as_secs()).unwrap_or(u32::MAX)
            })
        }
        Opt::NoDelay => u32::from(s.opts.nodelay),
        Opt::KeepIdle => s.opts.keepidle.unwrap_or(DEFAULT_KEEPIDLE),
        Opt::KeepIntvl => s.opts.keepintvl.unwrap_or(DEFAULT_KEEPINTVL),
        Opt::KeepCnt => s.opts.keepcnt.unwrap_or(DEFAULT_KEEPCNT),
        Opt::Tos => s.opts.tos,
        Opt::Ttl => match s.ttl {
            0 => DEFAULT_TTL,
            v => v,
        },
        Opt::MulticastIf => u32::from_le_bytes(s.opts.multicast_if),
        Opt::MulticastTtl => s.opts.multicast_ttl.unwrap_or(1),
        Opt::MulticastLoop => u32::from(s.opts.multicast_loop.unwrap_or(true)),
        // A stream socket has it set from the start (Wine's sock.c).
        Opt::DontFragment => u32::from(s.opts.dontfragment.unwrap_or(sock.stream)),
        Opt::PktInfo => u32::from(s.opts.pktinfo),
        Opt::IpOptions | Opt::RandomizePort | Opt::AddMembership | Opt::DropMembership => {
            return Err(WSAENOPROTOOPT);
        }
    })
}

/// Copy `bytes` to the program.
fn give(ctx: &mut Context, at: u32, bytes: &[u8]) -> Result<(), u32> {
    let n = bytes.len() as u32;
    if n != 0
        && (!crate::kernel32::vprot::range_allows(at, n, true)
            || !crate::guest::write_user(&mut ctx.memory, at, bytes))
    {
        return Err(WSAEFAULT);
    }
    Ok(())
}

fn give_len(ctx: &mut Context, len_ptr: u32, n: u32) {
    crate::guest::write_user(&mut ctx.memory, len_ptr, &n.to_le_bytes());
}

pub fn getsockopt(ctx: &mut Context, s: u32, level: i32, name: i32, value: u32, len: u32) -> i32 {
    if (level, name) == (SOL_SOCKET, SO_OPENTYPE) {
        return finish(get_open_type(ctx, value, len));
    }
    let Some(sock) = sock::get(s) else {
        return sock::SOCKET_ERROR;
    };
    finish(get(ctx, &sock, level, name, value, len))
}

fn get_open_type(ctx: &mut Context, value: u32, len: u32) -> Result<Keeps, u32> {
    let room = addr::read_len(ctx, len)?;
    // A negative length counts as a large one here (Wine's sock.c).
    if value == 0 || (room as u32) < 4 {
        return Err(WSAEFAULT);
    }
    let v = OPEN_TYPE.with(Cell::get);
    give(ctx, value, &v.to_le_bytes())?;
    give_len(ctx, len, 4);
    Ok(false)
}

fn get(
    ctx: &mut Context,
    sock: &Arc<Socket>,
    level: i32,
    name: i32,
    value: u32,
    len: u32,
) -> Result<Keeps, u32> {
    let room = addr::read_len(ctx, len)?;
    if value == 0 {
        return Err(WSAEFAULT);
    }
    // SO_PROTOCOL_INFOA and W.
    if level == SOL_SOCKET && matches!(name, 0x2004 | 0x2005) {
        let info = wsa::protocol_info(sock.v6, sock.stream, 0, name == 0x2005);
        if usize::try_from(room).map_or(true, |n| n < info.len()) {
            give_len(ctx, len, info.len() as u32);
            return Err(WSAEFAULT);
        }
        give(ctx, value, &info)?;
        give_len(ctx, len, info.len() as u32);
        return Ok(false);
    }
    let opt = match find(sock.stream, level, name, false) {
        Ok(opt) => opt,
        Err(e) => {
            // A TCP option of a datagram socket still sets the length (sock_opt).
            if e == WSAEOPNOTSUPP {
                give_len(ctx, len, if name == 1 { 1 } else { 4 });
            }
            return Err(e);
        }
    };
    let room = usize::try_from(room)
        .ok()
        .filter(|&n| n != 0)
        .ok_or(WSAEFAULT)?;
    if opt == Opt::IpOptions {
        let bytes = sock.lock().opts.ip_options.clone();
        if room < bytes.len() {
            return Err(WSAEFAULT);
        }
        give(ctx, value, &bytes)?;
        give_len(ctx, len, bytes.len() as u32);
        return Ok(false);
    }
    let v = current(sock, &mut sock.lock(), opt)?.to_le_bytes();
    // As many of the value's bytes as fit.
    let fits = v.get(..room).unwrap_or(&v);
    let short = room < 4;
    match shape(opt) {
        Shape::Byte => {
            give(ctx, value, v.get(..1).unwrap_or_default())?;
            give_len(ctx, len, 1);
        }
        Shape::Bool => {
            give(ctx, value, fits)?;
            give_len(ctx, len, if short { 1 } else { 4 });
        }
        Shape::Ip => {
            let n = if short { 1 } else { 4 };
            give(ctx, value, v.get(..n).unwrap_or_default())?;
            give_len(ctx, len, n as u32);
        }
        // As much room as there is, zeroed (sock_opt; sock.c test_set_getsockopt).
        Shape::Int if short => {
            give(ctx, value, [0u8; 4].get(..room).unwrap_or_default())?;
            return Err(WSAEFAULT);
        }
        Shape::Keep if short => {
            give_len(ctx, len, 0);
            return Err(WSAEFAULT);
        }
        Shape::Time | Shape::Fixed if short => return Err(WSAEFAULT),
        Shape::Int | Shape::Time | Shape::Keep => {
            give(ctx, value, &v)?;
            give_len(ctx, len, 4);
        }
        Shape::Fixed => give(ctx, value, &v)?,
    }
    // SO_TYPE and SO_MAX_MSG_SIZE leave the last error as it was (sock_opt, sock_udp).
    Ok(matches!(opt, Opt::Type | Opt::MaxMsgSize))
}
