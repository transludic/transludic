//! __WSAFDIsSet for a 64-bit program, whose SOCKETs are compared with all 64 bits (ticket
//! 3574). Recording: testdata/w64_review1.w64.wine.txt, rows "is ... set".
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit))
#![cfg(feature = "x64")]

use crate::test_util::{call_win64, context_of, in_own_process};
use crate::ws2_32::{__WSAFDIsSet_win64, ordinal151_win64};

const SET: u32 = 0x9000;
const INVALID_SOCKET: u64 = u64::MAX;

#[test]
fn fd_is_set_compares_whole_sockets_64() {
    in_own_process(
        concat!(module_path!(), "::fd_is_set_compares_whole_sockets_64"),
        || {
            let mut ctx = context_of(0x40000);
            crate::kernel32::init_state(0, 0..0);
            // set {100, INVALID_SOCKET, 500000200}
            assert!(crate::guest::fill(&mut ctx.memory, SET, 520, 0xcc));
            ctx.memory.write::<u32>(SET, 3);
            ctx.memory
                .write::<[u64; 3]>(SET + 8, [0x100, INVALID_SOCKET, 0x5_0000_0200]);
            let mut wrong = Vec::new();
            for (row, socket, expected) in [
                ("100", 0x100, 1u32),
                ("100000100", 0x1_0000_0100, 0),
                ("INVALID_SOCKET", INVALID_SOCKET, 1),
                ("ffffffff", 0xffff_ffff, 0),
                ("200", 0x200, 0),
                ("500000200", 0x5_0000_0200, 1),
            ] {
                let args = [socket, SET.into()];
                let named = call_win64(&mut ctx, __WSAFDIsSet_win64, &args) as u32;
                let ordinal = call_win64(&mut ctx, ordinal151_win64, &args) as u32;
                if (named, ordinal) != (expected, expected) {
                    wrong.push(format!(
                        "is {row} set: {named}, by ordinal 151 {ordinal}, recorded {expected}"
                    ));
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        },
    );
}
