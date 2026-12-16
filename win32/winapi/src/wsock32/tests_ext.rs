//! wsock32's lookups and AcceptEx extensions without a network (THESEUS_NET unset).

use super::*;

/// The lookups are ws2_32's before WSAStartup: NULL, WSANOTINITIALISED (Microsoft's documented
/// error; ws2_32/tests_resolve.rs). The ordinals are the same functions.
#[test]
fn lookups_are_ws2_32s() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 8]>(0x2000, *b"telnet\0\0");
    ctx.memory.write::<[u8; 4]>(0x2010, *b"tcp\0");
    ctx.memory
        .write::<u32>(0x2020, u32::from_le_bytes([127, 0, 0, 1]));
    for f in [
        |c: &mut Context| gethostbyaddr(c, 0x2020, 4, 2),
        |c: &mut Context| ordinal51(c, 0x2020, 4, 2),
        |c: &mut Context| getservbyname(c, 0x2000, 0x2010),
        |c: &mut Context| ordinal55(c, 0x2000, 0),
        |c: &mut Context| getservbyport(c, 23u16.to_be() as i32, 0x2010),
        |c: &mut Context| ordinal56(c, 23u16.to_be() as i32, 0),
    ] {
        crate::kernel32::set_last_error(0xdead_beef);
        assert_eq!(f(&mut ctx), 0);
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10093);
    }
}

/// Wine's sock.c test_AcceptEx: "AcceptEx on invalid listening socket": FALSE, WSAENOTSOCK. With
/// no network every socket is invalid, and mswsock's AcceptEx fails before it touches the
/// OVERLAPPED (dlls/mswsock/mswsock.c: no acceptex_fn).
#[test]
fn accept_ex_without_sockets_is_not_a_socket() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u32; 5]>(0x3000, [0xdead_beef; 5]);
    let sz = 16 + 16; // sizeof(struct sockaddr_in) + 16
    crate::kernel32::set_last_error(0);
    assert_eq!(
        AcceptEx(&mut ctx, !0, 0x104, 0x2000, 0, sz, sz, 0x3100, 0x3000),
        0
    );
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10038);
    assert_eq!(ctx.memory.read::<u32>(0x3000), 0xdead_beef);
    crate::kernel32::set_last_error(0);
    assert_eq!(
        ordinal1141(&mut ctx, 0x100, 0x104, 0x2000, 0, sz, sz, 0x3100, 0x3000),
        0
    );
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10038);
}

/// A buffer laid out as AcceptEx leaves it (WS2_GetAcceptExSockaddrs' layout): 2 data bytes,
/// then each block is the address length and the address. Wine's sock.c test_AcceptEx decodes
/// one with data size 2 and both block sizes sizeof(struct sockaddr_in) + 16.
#[test]
fn get_accept_ex_sockaddrs_decodes_both_blocks() {
    let mut ctx = crate::test_util::context();
    let (buf, sz) = (0x2000u32, 32u32);
    ctx.memory.write::<u16>(buf, 0x4242);
    ctx.memory.write::<u32>(buf + 2, 16);
    ctx.memory.write::<u32>(buf + 2 + sz, 16);
    let (la, ll, ra, rl) = (0x3000, 0x3004, 0x3008, 0x300c);
    GetAcceptExSockaddrs(&mut ctx, buf, 2, sz, sz, la, ll, ra, rl);
    assert_eq!(ctx.memory.read::<u32>(la), buf + 2 + 4);
    assert_eq!(ctx.memory.read::<u32>(ll), 16);
    assert_eq!(ctx.memory.read::<u32>(ra), buf + 2 + sz + 4);
    assert_eq!(ctx.memory.read::<u32>(rl), 16);
    ctx.memory.write::<[u32; 4]>(0x3000, [0; 4]);
    ordinal1142(&mut ctx, buf, 2, sz, sz, la, ll, ra, rl);
    assert_eq!(ctx.memory.read::<u32>(ra), buf + 2 + sz + 4);
}

/// Wine's sock.c test_AcceptEx with a local block size of 0: Windows leaves the local address
/// and its length untouched (0xdeadbeef; todo_wine, Wine writes them) and decodes the remote block.
#[test]
fn get_accept_ex_sockaddrs_local_size_zero_leaves_local_untouched() {
    let mut ctx = crate::test_util::context();
    let buf = 0x2000u32;
    ctx.memory.write::<u32>(buf, 16);
    let (la, ll, ra, rl) = (0x3000, 0x3004, 0x3008, 0x300c);
    ctx.memory.write::<[u32; 4]>(la, [0xdead_beef; 4]);
    GetAcceptExSockaddrs(&mut ctx, buf, 0, 0, 32, la, ll, ra, rl);
    assert_eq!(ctx.memory.read::<u32>(la), 0xdead_beef);
    assert_eq!(ctx.memory.read::<u32>(ll), 0xdead_beef);
    assert_eq!(ctx.memory.read::<u32>(ra), buf + 4);
    assert_eq!(ctx.memory.read::<u32>(rl), 16);
}

/// Sizes that run past the address space are refused without a write.
#[test]
fn get_accept_ex_sockaddrs_overflow_writes_nothing() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u32; 4]>(0x3000, [0xdead_beef; 4]);
    GetAcceptExSockaddrs(
        &mut ctx,
        0x2000,
        u32::MAX,
        32,
        32,
        0x3000,
        0x3004,
        0x3008,
        0x300c,
    );
    assert_eq!(ctx.memory.read::<[u32; 4]>(0x3000), [0xdead_beef; 4]);
}
