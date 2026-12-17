//! wsock32's lookups and AcceptEx extensions without a network (THESEUS_NET unset) and on the
//! null network (THESEUS_NET=null: its branches directly, and the exports in their own process).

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

/// The null network's AcceptEx (THESEUS_NET=null; its branch, called directly). Wine's sock.c
/// test_AcceptEx: a NULL OVERLAPPED is WSA_INVALID_PARAMETER (WS2_AcceptEx); "AcceptEx on NULL
/// buffer" is FALSE with WSAEFAULT on Windows (todo_wine: Wine gives WSAEINVAL), the OVERLAPPED
/// STATUS_PENDING either way; "too small local address size" is FALSE with ERROR_IO_PENDING and
/// STATUS_PENDING; a remote size of 0 is WSAEFAULT (WS2_AcceptEx). Pending, *lpdwBytesReceived is
/// InternalHigh, 0 (WS2_AcceptEx: `if (ret_len) *ret_len = overlapped->InternalHigh`).
#[test]
fn accept_ex_null_network() {
    let mut ctx = crate::test_util::context();
    let (ovl, bytes, buf) = (0x3000, 0x3100, 0x2000);
    let sz = 16 + 16; // sizeof(struct sockaddr_in) + 16
    let reset = |ctx: &mut Context| {
        ctx.memory.write::<[u32; 5]>(ovl, [0xdead_beef; 5]);
        ctx.memory.write::<u32>(bytes, 0xdead_beef);
        crate::kernel32::set_last_error(0);
    };

    reset(&mut ctx);
    assert_eq!(accept_ex_null(&mut ctx, buf, sz, bytes, 0), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 87);

    reset(&mut ctx);
    assert_eq!(accept_ex_null(&mut ctx, 0, sz, bytes, ovl), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10014); // WSAEFAULT
    assert_eq!(ctx.memory.read::<u32>(ovl), 0x103); // STATUS_PENDING

    reset(&mut ctx);
    assert_eq!(accept_ex_null(&mut ctx, buf, 0, bytes, ovl), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10014);
    assert_eq!(ctx.memory.read::<u32>(ovl), 0x103);

    reset(&mut ctx);
    assert_eq!(accept_ex_null(&mut ctx, buf, sz, bytes, ovl), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 997); // ERROR_IO_PENDING
    assert_eq!(ctx.memory.read::<[u32; 2]>(ovl), [0x103, 0]);
    assert_eq!(ctx.memory.read::<u32>(bytes), 0);

    // A NULL lpdwBytesReceived is allowed.
    reset(&mut ctx);
    assert_eq!(accept_ex_null(&mut ctx, buf, sz, 0, ovl), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 997);
}

/// getservbyname/getservbyport on the null network: NULL with WSANO_DATA (11004), Wine's
/// getservbyname when it can't read the services file (dlls/ws2_32/protocol.c). Coverage of the
/// null-network branch; no Wine test checks it.
#[test]
fn no_services_is_wsano_data() {
    crate::kernel32::set_last_error(0);
    assert_eq!(no_services(), 0);
    let mut ctx = crate::test_util::context();
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 11004);
}

/// gethostbyaddr on the null network: the hostent for "localhost", AF_INET, 4-byte addresses,
/// no aliases, one address 127.0.0.1 (Microsoft's hostent layout). Coverage of the null-network
/// branch; Wine's ws2_32 tests have no gethostbyaddr check.
#[test]
fn null_network_hostent_is_localhost() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::null_network_hostent_is_localhost"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let h = localhost_hostent(&mut ctx);
            assert_ne!(h, 0);
            let name = ctx.memory.read::<u32>(h);
            assert_eq!(ctx.memory.read::<[u8; 10]>(name), *b"localhost\0");
            let aliases = ctx.memory.read::<u32>(h + 4);
            assert_eq!(ctx.memory.read::<u32>(aliases), 0);
            assert_eq!(ctx.memory.read::<u16>(h + 8), 2); // AF_INET
            assert_eq!(ctx.memory.read::<u16>(h + 10), 4);
            let list = ctx.memory.read::<u32>(h + 12);
            let addr = ctx.memory.read::<u32>(list);
            assert_eq!(ctx.memory.read::<[u8; 4]>(addr), [127, 0, 0, 1]);
            assert_eq!(ctx.memory.read::<u32>(list + 4), 0);
            // Allocated once: a second lookup is the same hostent.
            assert_eq!(localhost_hostent(&mut ctx), h);
        },
    );
}

/// The exports on the null network (THESEUS_NET=null, set in their own process before the first
/// null() reads it): gethostbyaddr and ordinal 51 give the localhost hostent; getservbyname,
/// getservbyport and their ordinals are NULL with WSANO_DATA; AcceptEx with a NULL buffer is
/// WSAEFAULT with the OVERLAPPED STATUS_PENDING (Windows' side of sock.c "AcceptEx on NULL buffer").
#[test]
fn null_network_exports() {
    crate::test_util::in_own_process(concat!(module_path!(), "::null_network_exports"), || {
        // SAFETY: this child process runs this one test on one thread, before anything reads
        // the environment.
        unsafe { std::env::set_var("THESEUS_NET", "null") };
        let mut ctx = crate::test_util::context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        ctx.memory.write::<[u8; 8]>(0x2000, *b"telnet\0\0");
        ctx.memory.write::<[u8; 4]>(0x2010, *b"tcp\0");
        ctx.memory
            .write::<u32>(0x2020, u32::from_le_bytes([127, 0, 0, 1]));
        let h = gethostbyaddr(&mut ctx, 0x2020, 4, 2);
        assert_ne!(h, 0);
        let name = ctx.memory.read::<u32>(h);
        assert_eq!(ctx.memory.read::<[u8; 10]>(name), *b"localhost\0");
        assert_eq!(ordinal51(&mut ctx, 0x2020, 4, 2), h);
        for f in [
            |c: &mut Context| getservbyname(c, 0x2000, 0x2010),
            |c: &mut Context| ordinal55(c, 0x2000, 0),
            |c: &mut Context| getservbyport(c, 23u16.to_be() as i32, 0x2010),
            |c: &mut Context| ordinal56(c, 23u16.to_be() as i32, 0),
        ] {
            crate::kernel32::set_last_error(0);
            assert_eq!(f(&mut ctx), 0);
            assert_eq!(crate::kernel32::GetLastError(&mut ctx), 11004);
        }
        ctx.memory.write::<[u32; 5]>(0x3000, [0xdead_beef; 5]);
        crate::kernel32::set_last_error(0);
        assert_eq!(
            AcceptEx(&mut ctx, 0x100, 0x104, 0, 0, 32, 32, 0x3100, 0x3000),
            0
        );
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10014);
        assert_eq!(ctx.memory.read::<u32>(0x3000), 0x103);
    });
}
