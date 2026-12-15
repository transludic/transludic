//! ThunkConnect32 without a 16-bit side (issue 1902, Red Alert's THIPX32.DLL): the faked!
//! connection. A topic module of its own.
// Wine: dlls/krnl386.exe16/thunk.c ThunkConnect32 (magic check, ThunkDataLS32 layout)

use super::*;
use crate::test_util::in_own_process;

const TD: u32 = 0x2000;

fn thunk_data(ctx: &mut runtime::Context, magic: &[u8; 4]) {
    for i in 0..0x40u32 {
        ctx.memory.write::<u8>(TD + i, 0xcc);
    }
    for (i, &b) in magic.iter().enumerate() {
        ctx.memory.write::<u8>(TD + i as u32, b);
    }
    ctx.memory.write::<u32>(TD + 0x1c, 0x2c); // offsetQTThunk
    ctx.memory.write::<u32>(TD + 0x20, 0x24); // offsetFTProlog (THIPX32's: TD + 0x24)
}

/// "ThunkConnect32: no 16-bit side ..." (faked!): a 32-to-16 ("LS01") thunk connects and its
/// relays return 0; a 16-to-32 ("SL01") one connects untouched; bad magic fails (Wine: 0).
#[test]
fn thunk_connect_without_16_bit_side() {
    in_own_process(
        concat!(module_path!(), "::thunk_connect_without_16_bit_side"),
        || {
            let mut ctx = crate::test_util::context();
            init_state(0x40_0000, 0..0);
            thunk_data(&mut ctx, b"LS01");
            assert_eq!(ThunkConnect32(&mut ctx, TD, 0, 0, 0, 0x1000_0000, 1), 1);
            for relay in [0x24, 0x2c] {
                let code: Vec<u8> = (0..4)
                    .map(|i| ctx.memory.read::<u8>(TD + relay + i))
                    .collect();
                assert_eq!(code, [0x31, 0xc0, 0xc3, 0xcc], "relay at +{relay:#x}");
            }
            assert_eq!(ThunkConnect32(&mut ctx, TD, 0, 0, 0, 0x1000_0000, 0), 1);

            thunk_data(&mut ctx, b"SL01");
            assert_eq!(ThunkConnect32(&mut ctx, TD, 0, 0, 0, 0x1000_0000, 1), 1);
            assert_eq!(ctx.memory.read::<u8>(TD + 0x24), 0xcc);

            thunk_data(&mut ctx, b"XX01");
            assert_eq!(ThunkConnect32(&mut ctx, TD, 0, 0, 0, 0x1000_0000, 1), 0);
        },
    );
}
