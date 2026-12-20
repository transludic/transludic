//! WSAStartup on the null network (THESEUS_NET=null) answers as Wine's ws2_32 WSAStartup, which
//! wsock32 forwards to. Ported from Wine's dlls/ws2_32/tests/protocol.c test_startup: the
//! version table, wHighVersion 0x202, "WinSock 2.0", "Running", iMaxSockets/iMaxUdpDg for a
//! 1.x request, lpVendorInfo untouched, WSAVERNOTSUPPORTED for major 0, WSAEFAULT for a NULL
//! WSADATA. Crysis's CryNetwork asks for 2.2 (ordinal 115) and needs 0x202 back (issue 2117).

use super::*;

const WSAEFAULT: u32 = 10014;
const WSAVERNOTSUPPORTED: u32 = 10092;

#[test]
fn null_network_startup_versions() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::null_network_startup_versions"),
        || {
            // SAFETY: this child process runs this one test on one thread, before anything
            // reads the environment.
            unsafe { std::env::set_var("THESEUS_NET", "null") };
            let mut ctx = crate::test_util::context();
            // Wine: dlls/ws2_32/tests/protocol.c test_startup tests[] (version, ret_version).
            let table: [(u32, u16); 13] = [
                (0x0000, 0x0202),
                (0x0100, 0x0202),
                (0x0001, 0x0001),
                (0x0101, 0x0101),
                (0x0201, 0x0101),
                (0xff01, 0x0101),
                (0x0002, 0x0002),
                (0x0102, 0x0102),
                (0x0202, 0x0202),
                (0x0302, 0x0202),
                (0xff02, 0x0202),
                (0x0003, 0x0202),
                (0x00ff, 0x0202),
            ];
            let data = 0x2000u32;
            for (version, ret_version) in table {
                ctx.memory.write::<[u8; 400]>(data, [0xcc; 400]);
                ctx.memory.write::<u32>(data + 396, 0xdead_beef);
                let major = version & 0xff;
                let ret = WSAStartup(&mut ctx, version, data);
                let want = if major != 0 { 0 } else { WSAVERNOTSUPPORTED };
                assert_eq!(ret, want, "version {version:#x}");
                assert_eq!(ctx.memory.read::<u16>(data), ret_version, "{version:#x}");
                assert_eq!(ctx.memory.read::<u16>(data + 2), 0x202, "{version:#x}");
                assert_eq!(ctx.memory.read::<[u8; 12]>(data + 4), *b"WinSock 2.0\0");
                assert_eq!(ctx.memory.read::<[u8; 8]>(data + 261), *b"Running\0");
                let (socks, udp) = if major == 1 { (32767, 65467) } else { (0, 0) };
                assert_eq!(ctx.memory.read::<u16>(data + 390), socks, "{version:#x}");
                assert_eq!(ctx.memory.read::<u16>(data + 392), udp, "{version:#x}");
                assert_eq!(ctx.memory.read::<u32>(data + 396), 0xdead_beef);
                let want_null = if major != 0 {
                    WSAEFAULT
                } else {
                    WSAVERNOTSUPPORTED
                };
                assert_eq!(WSAStartup(&mut ctx, version, 0), want_null, "{version:#x}");
            }
            // CryNetwork's call: ordinal 115, version 2.2.
            ctx.memory.write::<[u8; 400]>(data, [0xcc; 400]);
            assert_eq!(ordinal115(&mut ctx, 0x0202, data), 0);
            assert_eq!(ctx.memory.read::<u16>(data), 0x0202);
            assert_eq!(ctx.memory.read::<u16>(data + 2), 0x0202);
        },
    );
}

/// A WSADATA pointer that can't be written (the null page, or past the end of memory) fails with
/// WSAEFAULT, not success with WSADATA unwritten; major 0 still reports WSAVERNOTSUPPORTED first.
#[test]
fn null_network_startup_unwritable_data() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::null_network_startup_unwritable_data"),
        || {
            // SAFETY: this child process runs this one test on one thread, before anything
            // reads the environment.
            unsafe { std::env::set_var("THESEUS_NET", "null") };
            let mut ctx = crate::test_util::context();
            for data in [0x10u32, 0xffff_ff00] {
                assert_eq!(WSAStartup(&mut ctx, 0x0202, data), WSAEFAULT, "{data:#x}");
                assert_eq!(
                    WSAStartup(&mut ctx, 0x0000, data),
                    WSAVERNOTSUPPORTED,
                    "{data:#x}"
                );
            }
        },
    );
}
