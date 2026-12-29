//! Winsock 1.1 (wsock32.dll). Wine's wsock32 forwards nearly everything to ws2_32, and so does
//! this one before WSAStartup: each call is ws2_32's, as Winsock is before startup (ws2_32.rs).
//!
//! The network is a null network: a network nobody else is on. WSAStartup succeeds (as Wine's:
//! WSAVERNOTSUPPORTED for major 0, WSAEFAULT for a NULL or unwritable WSADATA), sockets are
//! created, bound and configured, sends go nowhere, and receives find nothing: it behaves as a
//! quiet real network (ws2_32/null_net.rs: blocking receives and select wait, stream connects are
//! refused, overlapped receives stay pending until closesocket). The host is "localhost" at 127.0.0.1. Nothing touches the host's network.
//! It does less than Wine (no traffic at all) and is registered as faked when it starts.
//! `THESEUS_NET` picks how it starts (`loopback` and `host` use the host's sockets, ws2_32/net;
//! from step 4 on a person's launcher asks for `host` when it is unset and somebody is at the
//! run, ws2_32/choice.rs; no launcher does yet):
//! - unset (the default, issue 2116: Crysis's CryNetwork exits when WSAStartup is refused, and an
//!   offline game must start without a hidden variable): the null network runs from a successful
//!   WSAStartup to the WSACleanup that matches the last one (Wine's num_startup count). Outside
//!   that, calls answer as before startup.
//! - `null`: the null network always, with no startup count (UT's `ucc server`, the headless
//!   benchmark).
//! - `off`: no network: WSAStartup is ws2_32's refusal (WSASYSNOTREADY, as Windows without TCP/IP).
//!
//! ws2_32's own WSAStartup still refuses (Hitman: Blood Money's and Halo's imports; issue 2127), but
//! its calls on sockets answer on the null network while it runs.
//!
//! The functions are imported by ordinal (wsock32's export ordinals), so each is exported under
//! both names.

#![allow(non_snake_case)]

use crate::Uptr;
use crate::ws2_32::{self, choice};
use runtime::Context;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Once, OnceLock};

/// The network THESEUS_NET picks (see above).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Net {
    /// Unset: the null network between WSAStartup and the last WSACleanup.
    Counted,
    /// `null`: the null network always.
    Null,
    /// `off`: WSAStartup refused.
    Off,
    /// `loopback`: host sockets that reach this machine only, between WSAStartup and the last
    /// WSACleanup.
    Loopback,
    /// `host`: the same on the host's network.
    Host,
}

impl Net {
    /// THESEUS_NET's value; None for one that names no network here.
    pub(crate) fn named(value: &str) -> Option<Net> {
        match value {
            "null" => Some(Net::Null),
            "off" => Some(Net::Off),
            #[cfg(all(unix, not(target_family = "wasm")))]
            "loopback" => Some(Net::Loopback),
            #[cfg(all(unix, not(target_family = "wasm")))]
            "host" => Some(Net::Host),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Net::Counted | Net::Null => "null",
            Net::Off => "off",
            Net::Loopback => "loopback",
            Net::Host => "host",
        }
    }
}

/// Why NET is what it is, for the log.
static WHY: OnceLock<String> = OnceLock::new();

/// A launcher's choice (ws2_32/choice.rs); else unset, `null`, `loopback` and `host` give a
/// network, and `off` and any other value (warned about, once: LazyLock) refuse, as before the
/// default changed.
static NET: LazyLock<Net> = LazyLock::new(|| {
    let (net, why) = choice::asked().unwrap_or_else(|| {
        match host::env_var("THESEUS_NET").as_deref() {
            None => (Net::Counted, "no launcher".into()),
            Some(value) => {
                let net = Net::named(value).unwrap_or_else(|| {
                    log::warn!(
                        "wsock32: THESEUS_NET={value:?} is not a network here: no network (WSAStartup refused)"
                    );
                    Net::Off
                });
                (net, "THESEUS_NET".into())
            }
        }
    });
    #[cfg(all(unix, not(target_family = "wasm")))]
    let (net, why) = repeatable(net, why);
    // A host with no sockets of ours has the null network.
    #[cfg(not(all(unix, not(target_family = "wasm"))))]
    let net = match net {
        Net::Loopback | Net::Host => Net::Counted,
        other => other,
    };
    let _ = WHY.set(why);
    net
});

/// The first network log line, once per process, at WSAStartup: the mode and the reason.
pub(crate) fn log_network() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let name = NET.name();
        let why = WHY.get().map_or("", String::as_str);
        log::info!("network: {name} ({why})");
    });
}

/// A run that must repeat itself can't use the host's sockets: the null network instead.
#[cfg(all(unix, not(target_family = "wasm")))]
fn repeatable(net: Net, asked: String) -> (Net, String) {
    if !matches!(net, Net::Loopback | Net::Host) {
        return (net, asked);
    }
    let why = ["THESEUS_VCLOCK", "THESEUS_REPLAY", "THESEUS_REPLAY_CAPTURE"]
        .into_iter()
        .find(|&var| host::env_var(var).is_some())
        .or_else(|| crate::gil::deterministic_asked().then_some("deterministic turns"))
        .or_else(|| crate::bot::on().then_some("a test bot"));
    match why {
        None => (net, asked),
        Some(why) => {
            log::warn!("wsock32: {why}: THESEUS_NET's network is not used, the null network is");
            (Net::Null, why.into())
        }
    }
}

/// The host network selected, started or not.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn real_network() -> Option<Reach> {
    match *NET {
        Net::Loopback => Some(Reach::Loopback),
        Net::Host => Some(Reach::Host),
        Net::Counted | Net::Null | Net::Off => None,
    }
}

/// The host network, while a WSAStartup is unmatched.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn real_running() -> Option<Reach> {
    real_network().filter(|_| STARTUPS.load(Ordering::Relaxed) > 0)
}

/// Either DLL's WSAStartup on a host network.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn start_real(ctx: &mut Context, version: u32, data: u32) -> u32 {
    let before = crate::last_error::read_last_error(ctx);
    let wide = ctx.cpu.long_mode();
    let ret = fill_startup(ctx, version, data, wide);
    if ret == 0 {
        count_startup();
    }
    crate::kernel32::set_last_error(before);
    log::info!("WSAStartup({version:#x}) = {ret}: host sockets");
    ret
}

/// One more unmatched WSAStartup. A count past u32::MAX stays at the maximum.
fn count_startup() {
    let _ = STARTUPS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1));
}

/// Successful WSAStartups not yet matched by a WSACleanup (Wine's num_startup; one count for
/// both DLLs on a host network, wsock32's alone on the counted null network).
static STARTUPS: AtomicU32 = AtomicU32::new(0);

/// Whether the null network is running: calls on sockets answer on it (here and in ws2_32).
pub(crate) fn null() -> bool {
    match *NET {
        Net::Null => true,
        Net::Counted => STARTUPS.load(Ordering::Relaxed) > 0,
        Net::Off | Net::Loopback | Net::Host => false,
    }
}

/// WSACleanup on a counted network: one startup fewer; false when none is left to end
/// (the caller then answers as before startup).
// provenance: wine-informed dlls/ws2_32/socket.c WSACleanup
// Wine: dlls/ws2_32/socket.c WSACleanup (num_startup)
pub(crate) fn end_startup() -> bool {
    matches!(*NET, Net::Counted | Net::Loopback | Net::Host)
        && STARTUPS
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok()
}

use crate::ws2_32::null_net;

#[cfg(all(unix, not(target_family = "wasm")))]
use crate::ws2_32::net::addr::Reach;

/// The IPPROTO_IP options that the two public headers number differently (sock_opt):
/// (winsock.h's number, ws2ipdef.h's).
const IP_OPTION_NUMBERS: [(i32, i32); 8] = [
    (2, 9),  // IP_MULTICAST_IF
    (3, 10), // IP_MULTICAST_TTL
    (4, 11), // IP_MULTICAST_LOOP
    (5, 12), // IP_ADD_MEMBERSHIP
    (6, 13), // IP_DROP_MEMBERSHIP
    (7, 4),  // IP_TTL
    (8, 3),  // IP_TOS
    (9, 14), // IP_DONTFRAGMENT
];

/// ws2_32's number for an option wsock32 names. A level other than IPPROTO_IP, and a number
/// the table doesn't have, pass as they are.
fn winsock2_option(level: i32, name: i32) -> i32 {
    const IPPROTO_IP: i32 = 0;
    IP_OPTION_NUMBERS
        .iter()
        .find(|pair| level == IPPROTO_IP && pair.0 == name)
        .map_or(name, |pair| pair.1)
}

/// A null-network call that succeeds.
fn ok(name: &str) -> i32 {
    log::debug!("wsock32: {name} (null network)");
    0
}

const WSAEFAULT: u32 = 10014;
const WSAVERNOTSUPPORTED: u32 = 10092;

/// WSAStartup on the null network, answering as Wine's ws2_32 WSAStartup (wsock32 forwards to
/// it): WSADATA is filled first (wVersion the requested version, clamped to 1.1 within major 1
/// and to 2.2 otherwise; wHighVersion 2.2; "WinSock 2.0", "Running"; iMaxSockets and iMaxUdpDg
/// only for a 1.x request; lpVendorInfo untouched), then major 0 is WSAVERNOTSUPPORTED and a
/// NULL WSADATA WSAEFAULT. The caller counts a successful startup (Net::Counted); under
/// THESEUS_NET=null none is counted and WSACleanup always succeeds.
// provenance: wine-informed dlls/ws2_32/socket.c WSAStartup
// Wine: dlls/ws2_32/socket.c WSAStartup; dlls/ws2_32/tests/protocol.c test_startup
fn null_startup(ctx: &mut Context, version: u32, data: u32) -> u32 {
    let wide = ctx.cpu.long_mode();
    fill_startup(ctx, version, data, wide)
}

/// null_startup's WSADATA and result, in the 32-bit layout or the 64-bit one (`wide`).
fn fill_startup(ctx: &mut Context, version: u32, data: u32, wide: bool) -> u32 {
    let (major, minor) = (version & 0xff, (version >> 8) & 0xff);
    if data != 0 {
        let w_version: u16 = if major == 0 || major > 2 || (major == 2 && minor > 2) {
            0x0202
        } else if major == 1 && minor > 1 {
            0x0101
        } else {
            (version & 0xffff) as u16
        };
        let (max_sockets, max_udp): (u16, u16) = if major == 1 { (32767, 65467) } else { (0, 0) };
        // WSADATA offsets: wVersion 0, wHighVersion 2, szDescription[257] 4,
        // szSystemStatus[129] 261, iMaxSockets 390, iMaxUdpDg 392, lpVendorInfo 396. Wine
        // strcpy()s the strings, so the bytes after each NUL stay as they were. A 64-bit
        // program's order differs: the two maxima at 4 and 6, lpVendorInfo at 8, the strings at
        // 16 and 273 (gdi32's testdata/layouts3.w64.wine.txt "WSADATA").
        let [description, status, sockets, udp] = if wide {
            [16, 273, 4, 6]
        } else {
            [4, 261, 390, 392]
        };
        let fields: [(u32, &[u8]); 6] = [
            (0, &w_version.to_le_bytes()),
            (2, &0x0202u16.to_le_bytes()),
            (description, b"WinSock 2.0\0"),
            (status, b"Running\0"),
            (sockets, &max_sockets.to_le_bytes()),
            (udp, &max_udp.to_le_bytes()),
        ];
        for (offset, bytes) in fields {
            let written = data
                .checked_add(offset)
                .is_some_and(|at| crate::guest::write_user(&mut ctx.memory, at, bytes));
            if !written {
                // Wine writes through the pointer and faults; the call fails here instead, with
                // WSADATA's error (after major 0's, which Wine checks first).
                crate::guest::bad_pointer("WSAStartup", data);
                return if major == 0 {
                    WSAVERNOTSUPPORTED
                } else {
                    WSAEFAULT
                };
            }
        }
    }
    if major == 0 {
        return WSAVERNOTSUPPORTED;
    }
    if data == 0 {
        return WSAEFAULT;
    }
    0
}

const SOCKET_ERROR: i32 = -1;

/// send and sendto on the null network: every byte is sent, nowhere (WSAENOTSOCK for no socket;
/// WSAENOTCONN on a stream socket, which never connects).
// Wine: dlls/ws2_32/socket.c send, sendto (WS2_sendto: the bytes sent; the host sendmsg's ENOTCONN:
// WSAENOTCONN)
fn null_send(s: u32, len: u32) -> i32 {
    if !null_net::sendable(s) {
        return SOCKET_ERROR;
    }
    null_net::implicit_bind(s);
    crate::faked::faked!(
        "wsock32",
        "send on the null network: the bytes go nowhere (Wine sends them on the host's network)"
    );
    i32::try_from(len).unwrap_or(i32::MAX)
}

#[win32_derive::dllexport]
pub fn WSAStartup(ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> u32 {
    let net = *NET;
    log_network();
    if net == Net::Off {
        return ws2_32::WSAStartup(ctx, wVersionRequested, lpWSAData) as u32;
    }
    #[cfg(all(unix, not(target_family = "wasm")))]
    if matches!(net, Net::Loopback | Net::Host) {
        return start_real(ctx, wVersionRequested, lpWSAData);
    }
    crate::faked::faked!(
        "wsock32",
        "WSAStartup: a null network, sockets that send nowhere and receive nothing (Wine reaches the host's network)"
    );
    let ret = null_startup(ctx, wVersionRequested, lpWSAData);
    if ret == 0 && net == Net::Counted {
        count_startup();
    }
    log::info!("wsock32: WSAStartup({wVersionRequested:#x}) = {ret}: null network");
    ret
}

#[win32_derive::dllexport]
pub fn ordinal115(ctx: &mut Context, wVersionRequested: u32, lpWSAData: u32) -> u32 {
    WSAStartup(ctx, wVersionRequested, lpWSAData)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSACleanup
// Wine: dlls/wsock32/wsock32.spec WSACleanup (forwarded to ws2_32.WSACleanup; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn WSACleanup(ctx: &mut Context) -> i32 {
    if *NET == Net::Null {
        return ok("WSACleanup");
    }
    // The startup count is ended in ws2_32's WSACleanup (either DLL's ends either's startup).
    ws2_32::WSACleanup(ctx)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSACleanup
// Wine: dlls/wsock32/wsock32.spec WSACleanup (forwarded to ws2_32.WSACleanup; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal116(ctx: &mut Context) -> i32 {
    WSACleanup(ctx)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSAGetLastError
// Wine: dlls/wsock32/wsock32.spec WSAGetLastError (forwarded to ws2_32.WSAGetLastError; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn WSAGetLastError(ctx: &mut Context) -> u32 {
    ws2_32::WSAGetLastError(ctx) as u32
}

#[win32_derive::dllexport]
pub fn ordinal111(ctx: &mut Context) -> u32 {
    WSAGetLastError(ctx)
}

/// The thread's last error, as ws2_32's (wsock32 forwards it).
// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSASetLastError
// Wine: dlls/wsock32/wsock32.spec WSASetLastError (forwarded to ws2_32.WSASetLastError; expected values: tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn WSASetLastError(ctx: &mut Context, iError: i32) {
    ws2_32::WSASetLastError(ctx, iError)
}

// Wine: dlls/wsock32/wsock32.spec WSASetLastError (ordinal 112)
#[win32_derive::dllexport]
pub fn ordinal112(ctx: &mut Context, iError: i32) {
    WSASetLastError(ctx, iError)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec socket
// Wine: dlls/wsock32/wsock32.spec socket (forwarded to ws2_32.socket; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn socket(ctx: &mut Context, af: i32, type_: i32, protocol: i32) -> u32 {
    if null() {
        return null_net::open(type_);
    }
    ws2_32::socket(ctx, af, type_, protocol) as u32
}

#[win32_derive::dllexport]
pub fn ordinal23(ctx: &mut Context, af: i32, type_: i32, protocol: i32) -> u32 {
    socket(ctx, af, type_, protocol)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec accept
// Wine: dlls/wsock32/wsock32.spec accept (forwarded to ws2_32.accept; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn accept(ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> u32 {
    if null() {
        return null_net::accept(ctx, s) as u32;
    }
    ws2_32::accept(ctx, s, addr, addrlen) as u32
}

#[win32_derive::dllexport]
pub fn ordinal1(ctx: &mut Context, s: u32, addr: u32, addrlen: u32) -> u32 {
    accept(ctx, s, addr, addrlen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec bind
// Wine: dlls/wsock32/wsock32.spec bind (forwarded to ws2_32.bind; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn bind(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    if null() {
        return null_net::bind(ctx, s, name, namelen);
    }
    ws2_32::bind(ctx, s, name, namelen as i32)
}

#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    bind(ctx, s, name, namelen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec closesocket
// Wine: dlls/wsock32/wsock32.spec closesocket (forwarded to ws2_32.closesocket; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn closesocket(ctx: &mut Context, s: u32) -> i32 {
    if null() {
        return if null_net::close(ctx, s) {
            0
        } else {
            SOCKET_ERROR
        };
    }
    ws2_32::closesocket(ctx, s)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec closesocket
// Wine: dlls/wsock32/wsock32.spec closesocket (forwarded to ws2_32.closesocket; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal3(ctx: &mut Context, s: u32) -> i32 {
    closesocket(ctx, s)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec connect
// Wine: dlls/wsock32/wsock32.spec connect (forwarded to ws2_32.connect; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn connect(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    if null() {
        return null_net::connect(ctx, s, name, namelen);
    }
    ws2_32::connect(ctx, s, name, namelen as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec connect
// Wine: dlls/wsock32/wsock32.spec connect (forwarded to ws2_32.connect; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal4(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    connect(ctx, s, name, namelen)
}

/// getpeername: on the null network no stream socket is ever connected (WSAENOTCONN); a
/// connected datagram socket gives its peer (null_net::getpeername).
// provenance: wine-informed dlls/ws2_32/tests/sock.c test_getpeername
// Wine: dlls/ws2_32/tests/sock.c test_getpeername (unconnected: WSAENOTCONN; a connected
// datagram socket: its peer)
#[win32_derive::dllexport]
pub fn getpeername(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    if null() {
        return null_net::getpeername(ctx, s, name, namelen);
    }
    ws2_32::getpeername(ctx, s, name, namelen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec getpeername
// Wine: dlls/wsock32/wsock32.spec getpeername (forwarded to ws2_32.getpeername; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal5(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    getpeername(ctx, s, name, namelen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec getsockname
// Wine: dlls/wsock32/wsock32.spec getsockname (forwarded to ws2_32.getsockname; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn getsockname(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    if null() {
        return null_net::getsockname(ctx, s, name, namelen);
    }
    ws2_32::getsockname(ctx, s, name, namelen)
}

#[win32_derive::dllexport]
pub fn ordinal6(ctx: &mut Context, s: u32, name: u32, namelen: u32) -> i32 {
    getsockname(ctx, s, name, namelen)
}

/// getsockopt: Wine's wsock32 has its own (WS1_getsockopt: Winsock 1 option numbers mapped to
/// Winsock 2's), which ends in ws2_32's getsockopt; for a socket that isn't one that is
/// WSAENOTSOCK (Wine 12: tools/wineprobe/ws2_32_nostartup.wine.txt).
// provenance: wine-informed dlls/wsock32/socket.c WS1_getsockopt
// Wine: dlls/wsock32/socket.c WS1_getsockopt
#[win32_derive::dllexport]
pub fn getsockopt(
    ctx: &mut Context,
    s: u32,
    level: u32,
    optname: u32,
    optval: u32,
    optlen: u32,
) -> i32 {
    if null() {
        return null_net::getsockopt(ctx, s, level, optname, optval, optlen);
    }
    let name = winsock2_option(level as i32, optname as i32);
    ws2_32::getsockopt(ctx, s, level as i32, name, optval, optlen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec getsockopt
// Wine: dlls/wsock32/wsock32.spec getsockopt (forwarded to ws2_32.getsockopt; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal7(
    ctx: &mut Context,
    s: u32,
    level: u32,
    optname: u32,
    optval: u32,
    optlen: u32,
) -> i32 {
    getsockopt(ctx, s, level, optname, optval, optlen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec ioctlsocket
// Wine: dlls/wsock32/wsock32.spec ioctlsocket (forwarded to ws2_32.ioctlsocket; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ioctlsocket(ctx: &mut Context, s: u32, cmd: u32, argp: u32) -> i32 {
    if null() {
        // Wine: dlls/ws2_32/socket.c ioctlsocket (WSAIoctl with argp as both 4-byte buffers)
        return null_net::ioctl(ctx, s, cmd, argp, 4, argp, 4, 0);
    }
    ws2_32::ioctlsocket(ctx, s, cmd as i32, argp)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec ioctlsocket
// Wine: dlls/wsock32/wsock32.spec ioctlsocket (forwarded to ws2_32.ioctlsocket; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal12(ctx: &mut Context, s: u32, cmd: u32, argp: u32) -> i32 {
    ioctlsocket(ctx, s, cmd, argp)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec listen
// Wine: dlls/wsock32/wsock32.spec listen (forwarded to ws2_32.listen; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn listen(ctx: &mut Context, s: u32, backlog: u32) -> i32 {
    if null() {
        return null_net::listen(s);
    }
    ws2_32::listen(ctx, s, backlog as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec listen
// Wine: dlls/wsock32/wsock32.spec listen (forwarded to ws2_32.listen; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal13(ctx: &mut Context, s: u32, backlog: u32) -> i32 {
    listen(ctx, s, backlog)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec recv
// Wine: dlls/wsock32/wsock32.spec recv (forwarded to ws2_32.recv; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn recv(ctx: &mut Context, s: u32, buf: u32, len: u32, flags: u32) -> i32 {
    if null() {
        return null_net::recv_now(ctx, s);
    }
    ws2_32::recv(ctx, s, buf, len as i32, flags as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec recv
// Wine: dlls/wsock32/wsock32.spec recv (forwarded to ws2_32.recv; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal16(ctx: &mut Context, s: u32, buf: u32, len: u32, flags: u32) -> i32 {
    recv(ctx, s, buf, len, flags)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec recvfrom
// Wine: dlls/wsock32/wsock32.spec recvfrom (forwarded to ws2_32.recvfrom; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn recvfrom(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: u32,
    flags: u32,
    from: u32,
    fromlen: u32,
) -> i32 {
    if null() {
        return null_net::recv_now(ctx, s);
    }
    ws2_32::recvfrom(ctx, s, buf, len as i32, flags as i32, from, fromlen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec recvfrom
// Wine: dlls/wsock32/wsock32.spec recvfrom (forwarded to ws2_32.recvfrom; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal17(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: u32,
    flags: u32,
    from: u32,
    fromlen: u32,
) -> i32 {
    recvfrom(ctx, s, buf, len, flags, from, fromlen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec select
// Wine: dlls/wsock32/wsock32.spec select (forwarded to ws2_32.select; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn select(
    ctx: &mut Context,
    nfds: u32,
    readfds: u32,
    writefds: u32,
    exceptfds: u32,
    timeout: u32,
) -> i32 {
    if null() {
        return null_net::select(ctx, readfds, writefds, exceptfds, timeout);
    }
    ws2_32::select(ctx, nfds as i32, readfds, writefds, exceptfds, timeout)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec select
// Wine: dlls/wsock32/wsock32.spec select (forwarded to ws2_32.select; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal18(
    ctx: &mut Context,
    nfds: u32,
    readfds: u32,
    writefds: u32,
    exceptfds: u32,
    timeout: u32,
) -> i32 {
    select(ctx, nfds, readfds, writefds, exceptfds, timeout)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec send
// Wine: dlls/wsock32/wsock32.spec send (forwarded to ws2_32.send; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn send(ctx: &mut Context, s: u32, buf: u32, len: u32, flags: u32) -> i32 {
    if null() {
        return null_send(s, len);
    }
    ws2_32::send(ctx, s, buf, len as i32, flags as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec send
// Wine: dlls/wsock32/wsock32.spec send (forwarded to ws2_32.send; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal19(ctx: &mut Context, s: u32, buf: u32, len: u32, flags: u32) -> i32 {
    send(ctx, s, buf, len, flags)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec sendto
// Wine: dlls/wsock32/wsock32.spec sendto (forwarded to ws2_32.sendto; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn sendto(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: u32,
    flags: u32,
    to: u32,
    tolen: u32,
) -> i32 {
    if null() {
        return null_send(s, len);
    }
    ws2_32::sendto(ctx, s, buf, len as i32, flags as i32, to, tolen as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec sendto
// Wine: dlls/wsock32/wsock32.spec sendto (forwarded to ws2_32.sendto; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal20(
    ctx: &mut Context,
    s: u32,
    buf: u32,
    len: u32,
    flags: u32,
    to: u32,
    tolen: u32,
) -> i32 {
    sendto(ctx, s, buf, len, flags, to, tolen)
}

/// setsockopt: Wine's WS1_setsockopt (option numbers mapped), then ws2_32's: WSAENOTSOCK.
// provenance: wine-informed dlls/wsock32/socket.c WS1_setsockopt
// Wine: dlls/wsock32/socket.c WS1_setsockopt
#[win32_derive::dllexport]
pub fn setsockopt(
    ctx: &mut Context,
    s: u32,
    level: u32,
    optname: u32,
    optval: u32,
    optlen: u32,
) -> i32 {
    if null() {
        return null_net::setsockopt(ctx, s, level, optname, optval, optlen);
    }
    let name = winsock2_option(level as i32, optname as i32);
    ws2_32::setsockopt(ctx, s, level as i32, name, optval, optlen as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec setsockopt
// Wine: dlls/wsock32/wsock32.spec setsockopt (forwarded to ws2_32.setsockopt; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal21(
    ctx: &mut Context,
    s: u32,
    level: u32,
    optname: u32,
    optval: u32,
    optlen: u32,
) -> i32 {
    setsockopt(ctx, s, level, optname, optval, optlen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec shutdown
// Wine: dlls/wsock32/wsock32.spec shutdown (forwarded to ws2_32.shutdown; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn shutdown(ctx: &mut Context, s: u32, how: u32) -> i32 {
    if null() {
        return null_net::shutdown(s, how);
    }
    ws2_32::shutdown(ctx, s, how as i32)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec shutdown
// Wine: dlls/wsock32/wsock32.spec shutdown (forwarded to ws2_32.shutdown; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal22(ctx: &mut Context, s: u32, how: u32) -> i32 {
    shutdown(ctx, s, how)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec gethostbyname
// Wine: dlls/wsock32/wsock32.spec gethostbyname (forwarded to ws2_32.gethostbyname; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn gethostbyname(ctx: &mut Context, name: u32) -> u32 {
    if null() {
        return localhost_hostent(ctx);
    }
    ws2_32::gethostbyname(ctx, name)
}

#[win32_derive::dllexport]
pub fn ordinal52(ctx: &mut Context, name: u32) -> u32 {
    gethostbyname(ctx, name)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec gethostname
// Wine: dlls/wsock32/wsock32.spec gethostname (forwarded to ws2_32.gethostname; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn gethostname(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    ws2_32::gethostname(ctx, name, namelen)
}

#[win32_derive::dllexport]
pub fn ordinal57(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    gethostname(ctx, name, namelen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec htonl
// Wine: dlls/wsock32/wsock32.spec htonl (forwarded to ws2_32.htonl; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn htonl(ctx: &mut Context, hostlong: u32) -> u32 {
    ws2_32::htonl(ctx, hostlong)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec htonl
// Wine: dlls/wsock32/wsock32.spec htonl (forwarded to ws2_32.htonl; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal8(ctx: &mut Context, hostlong: u32) -> u32 {
    htonl(ctx, hostlong)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec ntohl
// Wine: dlls/wsock32/wsock32.spec ntohl (forwarded to ws2_32.ntohl; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ntohl(ctx: &mut Context, netlong: u32) -> u32 {
    ws2_32::ntohl(ctx, netlong)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec ntohl
// Wine: dlls/wsock32/wsock32.spec ntohl (forwarded to ws2_32.ntohl; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal14(ctx: &mut Context, netlong: u32) -> u32 {
    ntohl(ctx, netlong)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec htons
// Wine: dlls/wsock32/wsock32.spec htons (forwarded to ws2_32.htons; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn htons(ctx: &mut Context, hostshort: u32) -> u32 {
    ws2_32::htons(ctx, hostshort)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec htons
// Wine: dlls/wsock32/wsock32.spec htons (forwarded to ws2_32.htons; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, hostshort: u32) -> u32 {
    htons(ctx, hostshort)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec ntohs
// Wine: dlls/wsock32/wsock32.spec ntohs (forwarded to ws2_32.ntohs; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ntohs(ctx: &mut Context, netshort: u32) -> u32 {
    ws2_32::ntohs(ctx, netshort)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec ntohs
// Wine: dlls/wsock32/wsock32.spec ntohs (forwarded to ws2_32.ntohs; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal15(ctx: &mut Context, netshort: u32) -> u32 {
    ntohs(ctx, netshort)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec inet_addr
// Wine: dlls/wsock32/wsock32.spec inet_addr (forwarded to ws2_32.inet_addr; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn inet_addr(ctx: &mut Context, cp: u32) -> u32 {
    ws2_32::inet_addr(ctx, cp)
}

#[win32_derive::dllexport]
pub fn ordinal10(ctx: &mut Context, cp: u32) -> u32 {
    inet_addr(ctx, cp)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec inet_ntoa
// Wine: dlls/wsock32/wsock32.spec inet_ntoa (forwarded to ws2_32.inet_ntoa; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn inet_ntoa(ctx: &mut Context, addr: u32) -> u32 {
    ws2_32::inet_ntoa(ctx, addr)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec inet_ntoa
// Wine: dlls/wsock32/wsock32.spec inet_ntoa (forwarded to ws2_32.inet_ntoa; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal11(ctx: &mut Context, addr: u32) -> u32 {
    inet_ntoa(ctx, addr)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSAAsyncSelect
// Wine: dlls/wsock32/wsock32.spec WSAAsyncSelect (forwarded to ws2_32.WSAAsyncSelect; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn WSAAsyncSelect(ctx: &mut Context, s: u32, hWnd: u32, wMsg: u32, lEvent: i32) -> i32 {
    if null() {
        // Nothing ever becomes ready, so no notification is ever posted. The socket becomes
        // non-blocking (Microsoft's WSAAsyncSelect documentation; Wine's does the same).
        if !null_net::set_nonblocking(s) {
            return SOCKET_ERROR;
        }
        crate::faked::faked!(
            "wsock32",
            "WSAAsyncSelect on the null network: no message is ever posted, FD_CONNECT included (Wine posts the socket's events)"
        );
        return ok("WSAAsyncSelect");
    }
    ws2_32::WSAAsyncSelect(ctx, s, hWnd, wMsg, lEvent)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSAAsyncSelect
// Wine: dlls/wsock32/wsock32.spec WSAAsyncSelect (forwarded to ws2_32.WSAAsyncSelect; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal101(ctx: &mut Context, s: u32, hWnd: u32, wMsg: u32, lEvent: i32) -> i32 {
    WSAAsyncSelect(ctx, s, hWnd, wMsg, lEvent)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSAAsyncGetHostByName
// Wine: dlls/wsock32/wsock32.spec WSAAsyncGetHostByName (forwarded to ws2_32.WSAAsyncGetHostByName; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn WSAAsyncGetHostByName(
    ctx: &mut Context,
    hWnd: u32,
    wMsg: u32,
    name: u32,
    buf: u32,
    buflen: i32,
) -> u32 {
    if null() {
        return async_localhost(ctx, hWnd, wMsg, buf, buflen);
    }
    ws2_32::WSAAsyncGetHostByName(ctx, hWnd, wMsg, name, buf, buflen)
}

/// Bytes of the hostent WSAAsyncGetHostByName copies for the null network's "localhost", with nothing
/// between the parts: the 16-byte hostent, the name with its NUL (10), the empty alias list (4), the
/// address list (8) and the address (4). In a 64-bit program the hostent is 32 bytes (h_aliases
/// 8, h_addrtype 16, h_length 18, h_addr_list 24) and the lists' pointers 8 each.
const ASYNC_HOSTENT_LEN: u32 = 42;
const ASYNC_HOSTENT_LEN_64: u32 = 70;
const WSAENOBUFS: u32 = 10055;

/// WSAAsyncGetHostByName on the null network: every name is "localhost", 127.0.0.1, as
/// gethostbyname answers. The hostent goes into the caller's buffer with its pointers inside
/// it, and the reply's lParam is MAKELPARAM(bytes copied, 0); a buffer too small gets
/// MAKELPARAM(bytes needed, WSAENOBUFS). The layout and these two replies are not compared with a
/// Windows or Wine run.
fn async_localhost(ctx: &mut Context, hWnd: u32, wMsg: u32, buf: u32, buflen: i32) -> u32 {
    let wide = ctx.cpu.long_mode();
    let len = if wide {
        ASYNC_HOSTENT_LEN_64
    } else {
        ASYNC_HOSTENT_LEN
    };
    let reply = if u32::try_from(buflen).is_ok_and(|n| n >= len) {
        // A pointer to `off` in the buffer, and a NULL one.
        let size = crate::guest::ptr_size(ctx) as usize;
        let pointer = |v: u32| u64::from(v).to_le_bytes().into_iter().take(size);
        let at = |off: u32| pointer(buf.wrapping_add(off));
        let [name, aliases, list, addr] = if wide {
            [32, 42, 50, 66]
        } else {
            [16, 26, 30, 38]
        };
        let mut data = Vec::with_capacity(len as usize);
        data.extend(at(name)); // h_name
        data.extend(at(aliases)); // h_aliases
        data.extend_from_slice(&[2, 0, 4, 0]); // h_addrtype AF_INET, h_length 4
        if wide {
            data.extend_from_slice(&[0; 4]);
        }
        data.extend(at(list)); // h_addr_list
        data.extend_from_slice(b"localhost\0");
        data.extend(pointer(0)); // no aliases
        data.extend(at(addr)); // the one address
        data.extend(pointer(0)); // list end
        data.extend_from_slice(&[127, 0, 0, 1]);
        if crate::guest::write_user(&mut ctx.memory, buf, &data) {
            len
        } else {
            crate::guest::bad_pointer("WSAAsyncGetHostByName", buf);
            WSAEFAULT << 16
        }
    } else {
        len | (WSAENOBUFS << 16)
    };
    ws2_32::post_async_reply(hWnd, wMsg, reply)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSAAsyncGetHostByName
// Wine: dlls/wsock32/wsock32.spec WSAAsyncGetHostByName (forwarded to ws2_32.WSAAsyncGetHostByName; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal103(
    ctx: &mut Context,
    hWnd: u32,
    wMsg: u32,
    name: u32,
    buf: u32,
    buflen: i32,
) -> u32 {
    WSAAsyncGetHostByName(ctx, hWnd, wMsg, name, buf, buflen)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSACancelAsyncRequest
// Wine: dlls/wsock32/wsock32.spec WSACancelAsyncRequest (forwarded to ws2_32.WSACancelAsyncRequest; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn WSACancelAsyncRequest(ctx: &mut Context, hAsyncTaskHandle: u32) -> i32 {
    ws2_32::WSACancelAsyncRequest(ctx, hAsyncTaskHandle)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec WSACancelAsyncRequest
// Wine: dlls/wsock32/wsock32.spec WSACancelAsyncRequest (forwarded to ws2_32.WSACancelAsyncRequest; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn ordinal108(ctx: &mut Context, hAsyncTaskHandle: u32) -> i32 {
    WSACancelAsyncRequest(ctx, hAsyncTaskHandle)
}

/// The null network's hostent for any name: "localhost", 127.0.0.1. Allocated once.
fn localhost_hostent(ctx: &mut Context) -> u32 {
    static HOSTENT: AtomicU32 = AtomicU32::new(0);
    let h = HOSTENT.load(Ordering::Relaxed);
    if h != 0 {
        return h;
    }
    // hostent (16 bytes): h_name, h_aliases, h_addrtype (u16), h_length (u16), h_addr_list;
    // then the name, the alias list (empty), the address list and the address. A 64-bit
    // program's hostent is 32 bytes and its pointers 8.
    let h = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 80);
    let [name, aliases, list, addr] = if ctx.cpu.long_mode() {
        [32, 48, 56, 72]
    } else {
        [16, 28, 32, 40]
    };
    let (name, aliases, list, addr) = (
        h.wrapping_add(name),
        h.wrapping_add(aliases),
        h.wrapping_add(list),
        h.wrapping_add(addr),
    );
    crate::guest::fill(&mut ctx.memory, h, 80, 0);
    for (i, &b) in b"localhost\0".iter().enumerate() {
        ctx.memory.write::<u8>(name + i as u32, b);
    }
    let size = crate::guest::ptr_size(ctx);
    let at = |field: u32| h.wrapping_add(field);
    crate::guest::write_ptr(ctx, h, name.into());
    crate::guest::write_ptr(ctx, at(size), aliases.into());
    ctx.memory.write::<u16>(at(size.wrapping_mul(2)), 2); // AF_INET
    ctx.memory
        .write::<u16>(at(size.wrapping_mul(2).wrapping_add(2)), 4);
    crate::guest::write_ptr(ctx, at(size.wrapping_mul(3)), list.into());
    crate::guest::write_ptr(ctx, list, addr.into());
    ctx.memory
        .write::<u32>(addr, u32::from_le_bytes([127, 0, 0, 1]));
    HOSTENT.store(h, Ordering::Relaxed);
    h
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec __WSAFDIsSet
// Wine: dlls/wsock32/wsock32.spec __WSAFDIsSet (forwarded to ws2_32.__WSAFDIsSet; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
#[win32_derive::dllexport]
pub fn __WSAFDIsSet(ctx: &mut Context, fd: Uptr, set: u32) -> i32 {
    ws2_32::__WSAFDIsSet(ctx, fd, set)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec __WSAFDIsSet
// Wine: dlls/wsock32/wsock32.spec __WSAFDIsSet (forwarded to ws2_32.__WSAFDIsSet; expected values: tools/wineprobe/ws2_32_nostartup.wine.txt)
/// __WSAFDIsSet by ordinal (151; Halo): ws2_32's.
#[win32_derive::dllexport]
pub fn ordinal151(ctx: &mut Context, fd: Uptr, set: u32) -> i32 {
    __WSAFDIsSet(ctx, fd, set)
}

// gethostbyaddr, getservbyname, getservbyport, AcceptEx, GetAcceptExSockaddrs: wsock32/ext.rs.
mod ext;
pub use ext::*;

#[cfg(test)]
#[path = "wsock32_tests.rs"]
mod tests;

#[cfg(test)]
mod tests_startup;

#[cfg(test)]
mod tests_w64;

#[cfg(test)]
mod tests_w64_review1;

#[cfg(test)]
mod tests_default_net;

#[cfg(test)]
mod tests_null_quiet;

#[cfg(test)]
mod tests_null_round2;

#[cfg(test)]
mod tests_async_hostbyname;
