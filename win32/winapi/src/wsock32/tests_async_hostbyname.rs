//! WSAAsyncGetHostByName while the null network runs (ticket 1107): the request is answered,
//! not refused with WSANOTINITIALISED. The expected values are the ticket's review (REVIEW1, finding
//! 13): the reply's wParam is the request handle, its lParam is MAKELPARAM(bytes copied, error), the
//! buffer holds a hostent whose pointers point into it, parts packed one after the other (42 bytes),
//! and a buffer under 42 bytes gets WSAENOBUFS with 42 as the size needed. No Windows or Wine run was
//! made of this call. Before a startup the reply is still WSANOTINITIALISED
//! (tools/wineprobe/ws2_32_nostartup.wine.txt:83-87, covered in ws2_32_tests.rs).

use super::*;
use crate::test_util::{context, in_own_process};

const NAME: u32 = 0x3000;
const BUF: u32 = 0x3100;
const WSAENOBUFS: u32 = 10055;
const MSG: u32 = 0x402;

fn null_ctx() -> Context {
    // SAFETY: called first in a child process that runs one test on one thread, before
    // anything reads the environment.
    unsafe {
        std::env::remove_var("UTSUSHI_NET");
        std::env::set_var("THESEUS_NET", "null");
    }
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    ctx
}

#[test]
fn null_network_answers_with_localhost() {
    in_own_process(
        concat!(module_path!(), "::null_network_answers_with_localhost"),
        || {
            let mut ctx = null_ctx();
            ctx.memory[NAME..][..10].copy_from_slice(b"anything\0\0");
            ctx.memory[BUF..][..64].fill(0xcc);
            let h = WSAAsyncGetHostByName(&mut ctx, 0x1234, MSG, NAME, BUF, 1024);
            assert_ne!(h, 0);
            // lParam: 42 bytes copied, error 0.
            assert_eq!(
                crate::user32::take_input_message(&mut ctx),
                Some((MSG, h, 42))
            );
            // hostent: h_name, h_aliases, AF_INET, 4, h_addr_list, all inside the buffer.
            assert_eq!(ctx.memory.read::<u32>(BUF), BUF + 16);
            assert_eq!(ctx.memory.read::<u32>(BUF + 4), BUF + 26);
            assert_eq!(ctx.memory.read::<u16>(BUF + 8), 2);
            assert_eq!(ctx.memory.read::<u16>(BUF + 10), 4);
            assert_eq!(ctx.memory.read::<u32>(BUF + 12), BUF + 30);
            assert_eq!(ctx.memory.read::<[u8; 10]>(BUF + 16), *b"localhost\0");
            assert_eq!(ctx.memory.read::<u32>(BUF + 26), 0);
            assert_eq!(ctx.memory.read::<u32>(BUF + 30), BUF + 38);
            assert_eq!(ctx.memory.read::<u32>(BUF + 34), 0);
            assert_eq!(ctx.memory.read::<[u8; 4]>(BUF + 38), [127, 0, 0, 1]);
        },
    );
}

#[test]
fn null_network_small_buffer_is_wsaenobufs() {
    in_own_process(
        concat!(module_path!(), "::null_network_small_buffer_is_wsaenobufs"),
        || {
            let mut ctx = null_ctx();
            ctx.memory[BUF..][..8].fill(0xcc);
            let h = WSAAsyncGetHostByName(&mut ctx, 0x1234, MSG, NAME, BUF, 16);
            assert_eq!(
                crate::user32::take_input_message(&mut ctx),
                Some((MSG, h, 42 | (WSAENOBUFS << 16)))
            );
            assert_eq!(ctx.memory.read::<u8>(BUF), 0xcc);
        },
    );
}

#[test]
fn null_network_buffer_of_exactly_the_reply_size_is_enough() {
    in_own_process(
        concat!(
            module_path!(),
            "::null_network_buffer_of_exactly_the_reply_size_is_enough"
        ),
        || {
            let mut ctx = null_ctx();
            for len in [42, 43] {
                ctx.memory[BUF..][..64].fill(0xcc);
                let h = WSAAsyncGetHostByName(&mut ctx, 0x1234, MSG, NAME, BUF, len);
                assert_eq!(
                    crate::user32::take_input_message(&mut ctx),
                    Some((MSG, h, 42)),
                    "buflen {len}"
                );
                assert_eq!(ctx.memory.read::<[u8; 4]>(BUF + 38), [127, 0, 0, 1]);
                // Nothing is written past the 42 bytes.
                assert_eq!(ctx.memory.read::<u8>(BUF + 42), 0xcc);
            }
            // One byte short is refused, with the size needed.
            let h = WSAAsyncGetHostByName(&mut ctx, 0x1234, MSG, NAME, BUF, 41);
            assert_eq!(
                crate::user32::take_input_message(&mut ctx),
                Some((MSG, h, 42 | (WSAENOBUFS << 16)))
            );
        },
    );
}
