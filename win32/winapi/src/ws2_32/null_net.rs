//! ws2_32's calls on the null network (wsock32.rs: running between wsock32's WSAStartup and the
//! last WSACleanup, or always under THESEUS_NET=null). Crysis's CryNetwork makes its sockets with
//! wsock32 and passes them to WSAIoctl, WSASend, WSARecv, WSASendTo and WSARecvFrom (issue 2116).
//! As wsock32's null calls: sends go nowhere and report every byte sent, receives find nothing.

use super::fail_with;
use runtime::Context;

const WSAEWOULDBLOCK: u32 = 10035;
const WSAEFAULT: u32 = 10014;
const WSAEOPNOTSUPP: u32 = 10045;
/// WSA_IO_PENDING (ERROR_IO_PENDING): an overlapped operation started and has not completed.
const WSA_IO_PENDING: u32 = 997;
/// SIO_GET_EXTENSION_FUNCTION_POINTER.
const SIO_GET_EXTENSION_FUNCTION_POINTER: u32 = 0xc800_0006;

/// The u32 at `addr`, if the program can read it.
fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let bytes = crate::guest::user_bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// WSAIoctl on the null network: SIO_GET_EXTENSION_FUNCTION_POINTER is refused (no function
/// table here; Wine hands out its AcceptEx and the like), any other control succeeds without
/// effect, with no bytes returned. Both registered as faked.
// provenance: wine-informed dlls/ws2_32/socket.c WSAIoctl
// Wine: dlls/ws2_32/socket.c WSAIoctl (SIO_GET_EXTENSION_FUNCTION_POINTER, server ioctls)
pub(super) fn ioctl(ctx: &mut Context, code: u32, bytes_returned: u32) -> i32 {
    if code == SIO_GET_EXTENSION_FUNCTION_POINTER {
        crate::faked::faked!(
            "ws2_32",
            "WSAIoctl(SIO_GET_EXTENSION_FUNCTION_POINTER) on the null network: WSAEOPNOTSUPP (Wine returns its extension functions)"
        );
        return fail_with(WSAEOPNOTSUPP);
    }
    crate::faked::faked!(
        "ws2_32",
        "WSAIoctl on the null network: succeeds without effect (Wine passes it to the socket)"
    );
    log::debug!("ws2_32: WSAIoctl({code:#x}) (null network)");
    if bytes_returned != 0 {
        crate::guest::write_user(&mut ctx.memory, bytes_returned, &0u32.to_le_bytes());
    }
    0
}

/// WSASend and WSASendTo on the null network: every byte of the buffers is sent (nowhere), at
/// once; the count goes to `*sent`. Buffers the program can't read are WSAEFAULT.
// provenance: wine-informed dlls/ws2_32/socket.c WSASendTo
// Wine: dlls/ws2_32/socket.c WSASendTo (lpNumberOfBytesSent: the bytes sent; immediate success)
pub(super) fn send(ctx: &mut Context, buffers: u32, count: u32, sent: u32) -> i32 {
    let mut total: u32 = 0;
    for i in 0..count {
        // WSABUF (x86): len u32, buf u32.
        let len = i
            .checked_mul(8)
            .and_then(|off| buffers.checked_add(off))
            .and_then(|at| read_u32(ctx, at));
        let Some(len) = len else {
            return fail_with(WSAEFAULT);
        };
        total = total.saturating_add(len);
    }
    if sent != 0 && !crate::guest::write_user(&mut ctx.memory, sent, &total.to_le_bytes()) {
        return fail_with(WSAEFAULT);
    }
    0
}

/// WSARecv and WSARecvFrom on the null network: nothing arrives. Without an OVERLAPPED that is
/// WSAEWOULDBLOCK; with one the receive is pending (WSA_IO_PENDING) and never completes.
// provenance: wine-informed dlls/ws2_32/socket.c WSARecvFrom
// Wine: dlls/ws2_32/socket.c WS2_recv_base (STATUS_PENDING: WSA_IO_PENDING; no data on a
// non-blocking socket: WSAEWOULDBLOCK)
pub(super) fn recv(overlapped: u32) -> i32 {
    fail_with(if overlapped != 0 {
        WSA_IO_PENDING
    } else {
        WSAEWOULDBLOCK
    })
}
