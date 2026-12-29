//! wsock32's database lookups (gethostbyaddr, getservbyname, getservbyport: ws2_32's, as Wine
//! forwards them) and its Microsoft extensions AcceptEx and GetAcceptExSockaddrs (mswsock's, as
//! Wine forwards them). Crysis imports all five.

use super::{localhost_hostent, null, ws2_32};
use runtime::Context;

const WSAENOTSOCK: u32 = 10038;
const WSAEFAULT: u32 = 10014;
const WSANO_DATA: u32 = 11004;
/// ERROR_INVALID_PARAMETER as Winsock names it (WSA_INVALID_PARAMETER).
const WSA_INVALID_PARAMETER: u32 = 87;
const ERROR_IO_PENDING: u32 = 997;
const STATUS_PENDING: u32 = 0x103;

// provenance: wine-data/fact dlls/wsock32/wsock32.spec gethostbyaddr
// Wine: dlls/wsock32/wsock32.spec gethostbyaddr (forwarded to ws2_32.gethostbyaddr)
/// gethostbyaddr: ws2_32's; on the null network every address is "localhost", as gethostbyname
/// answers there.
#[win32_derive::dllexport]
pub fn gethostbyaddr(ctx: &mut Context, addr: u32, len: i32, family: i32) -> u32 {
    if null() {
        return localhost_hostent(ctx);
    }
    ws2_32::gethostbyaddr(ctx, addr, len, family)
}

// Wine: dlls/wsock32/wsock32.spec 51 gethostbyaddr
#[win32_derive::dllexport]
pub fn ordinal51(ctx: &mut Context, addr: u32, len: i32, family: i32) -> u32 {
    gethostbyaddr(ctx, addr, len, family)
}

/// The null network has no services database: NULL with WSANO_DATA, Wine's result when it
/// can't read the services file.
// provenance: wine-informed dlls/ws2_32/protocol.c getservbyname
// Wine: dlls/ws2_32/protocol.c getservbyname (read_etc_file fails: SetLastError(WSANO_DATA))
fn no_services() -> u32 {
    crate::faked::faked!(
        "wsock32",
        "getservbyname/getservbyport on the null network: NULL, WSANO_DATA (no services file; Wine reads %SystemRoot%\\system32\\drivers\\etc\\services)"
    );
    crate::kernel32::set_last_error(WSANO_DATA);
    0
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec getservbyname
// Wine: dlls/wsock32/wsock32.spec getservbyname (forwarded to ws2_32.getservbyname)
#[win32_derive::dllexport]
pub fn getservbyname(ctx: &mut Context, name: u32, proto: u32) -> u32 {
    if null() {
        return no_services();
    }
    ws2_32::getservbyname(ctx, name, proto)
}

// Wine: dlls/wsock32/wsock32.spec 55 getservbyname
#[win32_derive::dllexport]
pub fn ordinal55(ctx: &mut Context, name: u32, proto: u32) -> u32 {
    getservbyname(ctx, name, proto)
}

// provenance: wine-data/fact dlls/wsock32/wsock32.spec getservbyport
// Wine: dlls/wsock32/wsock32.spec getservbyport (forwarded to ws2_32.getservbyport)
#[win32_derive::dllexport]
pub fn getservbyport(ctx: &mut Context, port: i32, proto: u32) -> u32 {
    if null() {
        return no_services();
    }
    ws2_32::getservbyport(ctx, port, proto)
}

// Wine: dlls/wsock32/wsock32.spec 56 getservbyport
#[win32_derive::dllexport]
pub fn ordinal56(ctx: &mut Context, port: i32, proto: u32) -> u32 {
    getservbyport(ctx, port, proto)
}

/// AcceptEx. Without a network no socket exists: mswsock asks the acceptor for ws2_32's
/// AcceptEx through WSAIoctl, which fails with WSAENOTSOCK, and AcceptEx returns FALSE with
/// that error, the OVERLAPPED untouched. On the null network the sockets exist: the arguments
/// are checked as ws2_32's AcceptEx checks them (a NULL buffer: WSAEFAULT, as on Windows) and the accept stays pending, since nobody else
/// is on that network to connect (faked: Wine accepts a real connection).
// provenance: wine-informed dlls/mswsock/mswsock.c AcceptEx
// Wine: dlls/mswsock/mswsock.c AcceptEx (get_fn_pointers(acceptor); no acceptex_fn: FALSE); dlls/ws2_32/socket.c WS2_AcceptEx
#[win32_derive::dllexport]
pub fn AcceptEx(
    ctx: &mut Context,
    sListenSocket: u32,
    sAcceptSocket: u32,
    lpOutputBuffer: u32,
    dwReceiveDataLength: u32,
    dwLocalAddressLength: u32,
    dwRemoteAddressLength: u32,
    lpdwBytesReceived: u32,
    lpOverlapped: u32,
) -> i32 {
    let _ = (
        sListenSocket,
        sAcceptSocket,
        dwReceiveDataLength,
        dwLocalAddressLength,
    );
    if !null() {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if crate::ws2_32::net::sock::on() && crate::ws2_32::net::sock::get(sListenSocket).is_some()
        {
            crate::faked::faked!("wsock32", "AcceptEx on a host socket: WSAEOPNOTSUPP");
            crate::kernel32::set_last_error(crate::ws2_32::net::errors::WSAEOPNOTSUPP);
            return 0;
        }
        crate::kernel32::set_last_error(WSAENOTSOCK);
        return 0;
    }
    accept_ex_null(
        ctx,
        lpOutputBuffer,
        dwRemoteAddressLength,
        lpdwBytesReceived,
        lpOverlapped,
    )
}

/// AcceptEx on the null network: the argument checks, then pending.
fn accept_ex_null(
    ctx: &mut Context,
    lpOutputBuffer: u32,
    dwRemoteAddressLength: u32,
    lpdwBytesReceived: u32,
    lpOverlapped: u32,
) -> i32 {
    // Wine: dlls/ws2_32/socket.c WS2_AcceptEx (the checks, in its order)
    if lpOverlapped == 0 {
        crate::kernel32::set_last_error(WSA_INVALID_PARAMETER);
        return 0;
    }
    // Internal = STATUS_PENDING, InternalHigh = 0.
    if !ws2_32::null_net::write_iosb(ctx, lpOverlapped, STATUS_PENDING, 0) {
        crate::guest::bad_pointer("AcceptEx", lpOverlapped);
        crate::kernel32::set_last_error(WSAEFAULT);
        return 0;
    }
    // A NULL buffer is WSAEFAULT on Windows (Wine's sock.c test_AcceptEx "AcceptEx on NULL
    // buffer", todo_wine: Wine's WS2_AcceptEx gives WSAEINVAL); Microsoft's answer, as for
    // GetAcceptExSockaddrs below.
    if lpOutputBuffer == 0 {
        crate::kernel32::set_last_error(WSAEFAULT);
        return 0;
    }
    if dwRemoteAddressLength == 0 {
        crate::kernel32::set_last_error(WSAEFAULT);
        return 0;
    }
    crate::faked::faked!(
        "wsock32",
        "AcceptEx on the null network: stays pending (ERROR_IO_PENDING), nobody can connect (Wine accepts a real connection)"
    );
    // *lpdwBytesReceived = InternalHigh, 0 while pending (WS2_AcceptEx: `if (ret_len)`).
    if lpdwBytesReceived != 0
        && !crate::guest::write_user(&mut ctx.memory, lpdwBytesReceived, &0u32.to_le_bytes())
    {
        crate::guest::bad_pointer("AcceptEx", lpdwBytesReceived);
    }
    crate::kernel32::set_last_error(ERROR_IO_PENDING);
    0
}

// Wine: dlls/wsock32/wsock32.spec 1141 AcceptEx
#[win32_derive::dllexport]
pub fn ordinal1141(
    ctx: &mut Context,
    sListenSocket: u32,
    sAcceptSocket: u32,
    lpOutputBuffer: u32,
    dwReceiveDataLength: u32,
    dwLocalAddressLength: u32,
    dwRemoteAddressLength: u32,
    lpdwBytesReceived: u32,
    lpOverlapped: u32,
) -> i32 {
    AcceptEx(
        ctx,
        sListenSocket,
        sAcceptSocket,
        lpOutputBuffer,
        dwReceiveDataLength,
        dwLocalAddressLength,
        dwRemoteAddressLength,
        lpdwBytesReceived,
        lpOverlapped,
    )
}

/// GetAcceptExSockaddrs: decodes an AcceptEx buffer, which needs no socket. After the received
/// data comes the local address block, then the remote one; each starts with the address's
/// length (an int) and the address follows it. With a local block size of 0 Windows leaves
/// the local outputs untouched (Wine's sock.c test, todo_wine there: Wine writes them).
// provenance: wine-informed dlls/ws2_32/socket.c WS2_GetAcceptExSockaddrs
// Wine: dlls/ws2_32/socket.c WS2_GetAcceptExSockaddrs; dlls/ws2_32/tests/sock.c test_AcceptEx (local size 0)
#[win32_derive::dllexport]
pub fn GetAcceptExSockaddrs(
    ctx: &mut Context,
    lpOutputBuffer: u32,
    dwReceiveDataLength: u32,
    dwLocalAddressLength: u32,
    dwRemoteAddressLength: u32,
    LocalSockaddr: u32,
    LocalSockaddrLength: u32,
    RemoteSockaddr: u32,
    RemoteSockaddrLength: u32,
) {
    let _ = dwRemoteAddressLength;
    let Some(local) = lpOutputBuffer.checked_add(dwReceiveDataLength) else {
        crate::guest::bad_pointer("GetAcceptExSockaddrs", lpOutputBuffer);
        return;
    };
    let Some(remote) = local.checked_add(dwLocalAddressLength) else {
        crate::guest::bad_pointer("GetAcceptExSockaddrs", local);
        return;
    };
    if dwLocalAddressLength != 0 {
        decode_block(ctx, local, LocalSockaddr, LocalSockaddrLength);
    }
    decode_block(ctx, remote, RemoteSockaddr, RemoteSockaddrLength);
}

/// One address block at `block`: *len_out = the int there, *addr_out = the address after it.
fn decode_block(ctx: &mut Context, block: u32, addr_out: u32, len_out: u32) {
    let (Some(len), Some(addr)) = (
        crate::guest::user_bytes(&ctx.memory, block, 4).and_then(|b| <[u8; 4]>::try_from(b).ok()),
        block.checked_add(4),
    ) else {
        crate::guest::bad_pointer("GetAcceptExSockaddrs", block);
        return;
    };
    if !crate::guest::write_user(&mut ctx.memory, len_out, &len)
        || !crate::guest::write_ptr(ctx, addr_out, addr.into())
    {
        crate::guest::bad_pointer("GetAcceptExSockaddrs", addr_out);
    }
}

// Wine: dlls/wsock32/wsock32.spec 1142 GetAcceptExSockaddrs
#[win32_derive::dllexport]
pub fn ordinal1142(
    ctx: &mut Context,
    lpOutputBuffer: u32,
    dwReceiveDataLength: u32,
    dwLocalAddressLength: u32,
    dwRemoteAddressLength: u32,
    LocalSockaddr: u32,
    LocalSockaddrLength: u32,
    RemoteSockaddr: u32,
    RemoteSockaddrLength: u32,
) {
    GetAcceptExSockaddrs(
        ctx,
        lpOutputBuffer,
        dwReceiveDataLength,
        dwLocalAddressLength,
        dwRemoteAddressLength,
        LocalSockaddr,
        LocalSockaddrLength,
        RemoteSockaddr,
        RemoteSockaddrLength,
    )
}

#[cfg(test)]
#[path = "tests_ext.rs"]
mod tests;
