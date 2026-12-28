//! A 64-bit program's Winsock structures on the null network (ticket 3574): WSADATA (408 bytes,
//! another field order), hostent (32), fd_set (520, SOCKETs from +8), WSABUF (16), OVERLAPPED
//! (32) and the pointers written back. Recording: gdi32/testdata/layouts3.w64.wine.txt, whose
//! rows the tests name. Values are poisoned, so that a stale half shows.

use super::*;
use crate::test_util::{context_of, in_own_process};

const BUF: u32 = 0x9000;
const SET: u32 = 0x9400;
const SET2: u32 = 0x9700;
const COUNT: u32 = 0x9a00;
const OV: u32 = 0x9b00;
const OUT: u32 = 0x9c00;
const DATA: u32 = 0x9d00;
const POISON: u64 = 0xcccc_cccc_cccc_cccc;

/// A child process whose WSAStartup gives the null network, with kernel32's heap.
fn net_ctx() -> Context {
    // SAFETY: called first in a child process that runs one test on one thread, before
    // anything reads the environment.
    unsafe {
        std::env::remove_var("UTSUSHI_NET");
        std::env::set_var("THESEUS_NET", "null");
    }
    let ctx = context_of(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);
    ctx
}

#[cfg(feature = "x64")]
#[test]
fn wsadata_and_hostent_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::wsadata_and_hostent_64"), || {
        let mut ctx = net_ctx();
        crate::guest::fill(&mut ctx.memory, BUF, 408, 0xcc);
        // Row "WSAStartup: 0, version 0x202".
        let args = [0x202, BUF.into()];
        assert_eq!(call_win64(&mut ctx, WSAStartup_win64, &args), 0);
        assert_eq!(ctx.memory.read::<[u16; 4]>(BUF), [0x202, 0x202, 0, 0]);
        assert_eq!(ctx.memory.read::<u64>(BUF + 8), POISON, "lpVendorInfo");
        assert_eq!(ctx.memory.read::<[u8; 12]>(BUF + 16), *b"WinSock 2.0\0");
        assert_eq!(ctx.memory.read::<[u8; 8]>(BUF + 273), *b"Running\0");

        let args = [BUF.into()];
        let h = call_win64(&mut ctx, gethostbyname_win64, &args);
        assert!(h != 0 && h >> 32 == 0, "hostent {h:#x}");
        let h = h as u32;
        let name = ctx.memory.read::<u64>(h) as u32;
        assert_eq!(ctx.memory.read::<[u8; 10]>(name), *b"localhost\0");
        let aliases = ctx.memory.read::<u64>(h + 8) as u32;
        assert_eq!(ctx.memory.read::<u64>(aliases), 0);
        assert_eq!(ctx.memory.read::<[u16; 2]>(h + 16), [2, 4]);
        let list = ctx.memory.read::<u64>(h + 24) as u32;
        let addr = ctx.memory.read::<u64>(list) as u32;
        assert_eq!(ctx.memory.read::<[u8; 4]>(addr), [127, 0, 0, 1]);
        assert_eq!(ctx.memory.read::<u64>(list + 8), 0);
    });
}

#[cfg(feature = "x64")]
#[test]
fn fd_set_and_wsabuf_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::fd_set_and_wsabuf_64"), || {
        let mut ctx = net_ctx();
        let udp = socket(&mut ctx, 2, 2, 17);
        let other = socket(&mut ctx, 2, 2, 17);
        for (set, s) in [(SET, other), (SET2, udp)] {
            crate::guest::fill(&mut ctx.memory, set, 520, 0xcc);
            ctx.memory.write::<u32>(set, 1);
            ctx.memory.write::<u64>(set + 8, s.into());
        }
        let args = [udp.into(), SET2.into()];
        let is_set = ws2_32::__WSAFDIsSet_win64;
        assert_eq!(call_win64(&mut ctx, is_set, &args), 1);
        let args = [other.into(), SET2.into()];
        assert_eq!(call_win64(&mut ctx, is_set, &args), 0);
        // Nothing is readable and a datagram socket is writable (row "select: 1, sender 0,
        // receiver 1" has the layout).
        let args = [0, SET.into(), SET2.into(), 0, 0];
        assert_eq!(call_win64(&mut ctx, select_win64, &args), 1);
        assert_eq!(ctx.memory.read::<u32>(SET), 0);
        assert_eq!(ctx.memory.read::<u32>(SET2), 1);
        assert_eq!(ctx.memory.read::<u64>(SET2 + 8), u64::from(udp));

        // Row "WSASend of 2 buffers: 0, 6 bytes": two 16-byte WSABUFs.
        ctx.memory
            .write::<[u64; 4]>(BUF, [3, DATA.into(), 3, u64::from(DATA) + 3]);
        crate::guest::fill(&mut ctx.memory, OV, 32, 0xcc);
        ctx.memory.write::<u64>(OV + 24, 0);
        let args = [udp.into(), BUF.into(), 2, COUNT.into(), 0, OV.into(), 0];
        assert_eq!(call_win64(&mut ctx, ws2_32::WSASend_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u32>(COUNT), 6);
        // Internal's low half; the recording leaves the upper one, which isn't asserted.
        assert_eq!(ctx.memory.read::<u32>(OV), 0, "Internal");
        assert_eq!(ctx.memory.read::<u64>(OV + 8), 6, "InternalHigh");
        assert_eq!(ctx.memory.read::<u64>(OV + 16), POISON, "Offset");
    });
}

#[cfg(feature = "x64")]
#[test]
fn out_pointers_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::out_pointers_64"), || {
        let mut ctx = net_ctx();
        // Row "getaddrinfo: 1, upper half written": no name is resolved before ws2_32's own
        // startup, *ppResult is NULL.
        ctx.memory.write::<[u8; 10]>(BUF, *b"localhost\0");
        ctx.memory.write::<u64>(OUT, POISON);
        let args = [BUF.into(), 0, 0, OUT.into()];
        assert_ne!(call_win64(&mut ctx, ws2_32::getaddrinfo_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u64>(OUT), 0);

        // AcceptEx's buffer: the local block (16 + 16), then the remote one.
        ctx.memory.write::<u32>(DATA, 16);
        ctx.memory.write::<u32>(DATA + 32, 16);
        for at in [OUT, OUT + 16] {
            ctx.memory.write::<u64>(at, POISON);
        }
        let args = [
            DATA.into(),
            0,
            32,
            32,
            OUT.into(),
            (OUT + 8).into(),
            (OUT + 16).into(),
            (OUT + 24).into(),
        ];
        call_win64(&mut ctx, GetAcceptExSockaddrs_win64, &args);
        assert_eq!(ctx.memory.read::<u64>(OUT), u64::from(DATA) + 4);
        assert_eq!(ctx.memory.read::<u64>(OUT + 16), u64::from(DATA) + 36);
        assert_eq!(ctx.memory.read::<u32>(OUT + 8), 16);
    });
}

/// Rows "WSAAsyncGetHostByName, 256 bytes: length 70; name +32, aliases +42, list +50, type 2,
/// length 4, first address +66" and "40 bytes: error 10055, length 70".
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit))
#[cfg(feature = "x64")]
#[test]
fn async_host_by_name_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::async_host_by_name_64"), || {
        const MSG: u32 = 0x402;
        let mut ctx = net_ctx();
        assert_eq!(
            call_win64(&mut ctx, WSAStartup_win64, &[0x202, BUF.into()]),
            0
        );
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            SET,
            b"localhost\0"
        ));
        for (size, error) in [(256, 0u32), (40, 10055)] {
            let args = [0x1234, MSG.into(), SET.into(), DATA.into(), size];
            let h = call_win64(&mut ctx, WSAAsyncGetHostByName_win64, &args) as u32;
            assert_ne!(h, 0);
            assert_eq!(
                crate::user32::take_input_message(&mut ctx),
                Some((MSG, h, 70 | (error << 16)))
            );
        }
        let at = |off: u32| u64::from(DATA + off);
        assert_eq!(ctx.memory.read::<u64>(DATA), at(32), "h_name");
        assert_eq!(ctx.memory.read::<u64>(DATA + 8), at(42), "h_aliases");
        assert_eq!(ctx.memory.read::<[u16; 2]>(DATA + 16), [2, 4]);
        assert_eq!(ctx.memory.read::<u64>(DATA + 24), at(50), "h_addr_list");
        assert_eq!(ctx.memory.read::<u64>(DATA + 50), at(66), "first address");
    });
}
