//! WSASocketW/A, WSASend, WSARecv and connect by ordinal 4, with Winsock never started (as
//! WSAStartup leaves it here). Expected values: Wine 12's dlls/ws2_32/socket.c (WSASocketW
//! with num_startup 0: -1, WSANOTINITIALISED; WSARecv with no buffers: WSAEINVAL; WS2_sendto
//! and WS2_recv_base on a handle that isn't a socket: WSAENOTSOCK) and the matching calls
//! recorded under Wine 12 in deusex-web tools/wineprobe/ws2_32_nostartup.wine.txt ("socket
//! stream: ret -1 err 10093", "invalid send: ret -1 err 10038", "invalid connect: ret -1 err
//! 10038"). Read from Wine's source, not a run: WSASend's and WSARecv's own cases.

use super::*;

const SENTINEL: u32 = 0x5555_5555;

fn last_error(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

#[test]
fn wsa_socket_not_initialised() {
    let mut ctx = crate::test_util::context();
    // AF_INET, SOCK_STREAM, IPPROTO_TCP; and a bad family: WSANOTINITIALISED comes first.
    for (af, ty, proto) in [(2, 1, 6), (2, 2, 17), (-1, -1, -1)] {
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(WSASocketW(&mut ctx, af, ty, proto, 0, 0, 1), -1);
        assert_eq!(last_error(&mut ctx), 10093);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(WSASocketA(&mut ctx, af, ty, proto, 0, 0, 1), -1);
        assert_eq!(last_error(&mut ctx), 10093);
    }
}

#[test]
fn wsa_send_not_a_socket() {
    let mut ctx = crate::test_util::context();
    let (bufs, sent) = (0x2000, 0x2100);
    ctx.memory.write::<[u32; 2]>(bufs, [4, 0x2200]);
    ctx.memory.write::<u32>(sent, SENTINEL);
    for (s, count, sent) in [(0xdead, 1, sent), (u32::MAX, 0, sent), (0xdead, 1, 0)] {
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(WSASend(&mut ctx, s, bufs, count, sent, 0, 0, 0), -1);
        // WSAENOTSOCK even with a NULL count pointer: the socket is checked first.
        assert_eq!(last_error(&mut ctx), 10038);
    }
    assert_eq!(ctx.memory.read::<u32>(sent), SENTINEL);
}

#[test]
fn wsa_recv_no_buffers_then_not_a_socket() {
    let mut ctx = crate::test_util::context();
    let (bufs, got, flags) = (0x2000, 0x2100, 0x2104);
    ctx.memory.write::<[u32; 2]>(bufs, [4, 0x2200]);
    ctx.memory.write::<[u32; 2]>(got, [SENTINEL, 0]);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert_eq!(WSARecv(&mut ctx, 0xdead, bufs, 0, got, flags, 0, 0), -1);
    assert_eq!(last_error(&mut ctx), 10022);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert_eq!(WSARecv(&mut ctx, 0xdead, bufs, 1, got, flags, 0, 0), -1);
    assert_eq!(last_error(&mut ctx), 10038);
    assert_eq!(ctx.memory.read::<u32>(got), SENTINEL);
}

#[test]
fn connect_by_ordinal_4() {
    let mut ctx = crate::test_util::context();
    ctx.memory
        .write::<[u8; 16]>(0x2000, [2, 0, 0, 80, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert_eq!(ordinal4(&mut ctx, 0xdead, 0x2000, 16), -1);
    assert_eq!(last_error(&mut ctx), 10038);
}
