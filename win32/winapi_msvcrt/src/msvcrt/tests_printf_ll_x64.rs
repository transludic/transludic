//! "ll" for a 64-bit program is 64 bits: msvcrt.dll 6.00's and msvcr71's one 32-bit "ll" (ms.rs)
//! is a rule of runtimes that served no 64-bit program.
// provenance: clean (expected values: C's long long, 64 bits; the director's rule for 3574)

use super::printf::*;
use super::scanf::*;
use crate::test_util::{call_win64, context};
use runtime::Context;

const OUT: u32 = 0x5000;
const FORMAT: u32 = 0x4000;
const INPUT: u32 = 0x4200;

fn put(ctx: &mut Context, at: u32, s: &str, wide: bool) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        if wide {
            ctx.memory.write::<u16>(at + 2 * i as u32, u);
        } else {
            ctx.memory.write::<u8>(at + i as u32, u as u8);
        }
    }
}

fn got(ctx: &Context, wide: bool) -> String {
    let units: Vec<u16> = (0..256u32)
        .map(|i| {
            if wide {
                ctx.memory.read::<u16>(OUT + 2 * i)
            } else {
                u16::from(ctx.memory.read::<u8>(OUT + i))
            }
        })
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

#[test]
fn printf_ll_is_64_bits() {
    let mut ctx = context();
    for wide in [false, true] {
        put(&mut ctx, FORMAT, "%lld|%llu|%llx|%d", wide);
        let args = [
            OUT.into(),
            FORMAT.into(),
            -5_000_000_000i64 as u64,
            u64::MAX,
            0x1122_3344_5566_7788,
            7,
        ];
        let f = if wide { swprintf_win64 } else { sprintf_win64 };
        call_win64(&mut ctx, f, &args);
        assert_eq!(
            got(&ctx, wide),
            "-5000000000|18446744073709551615|1122334455667788|7",
            "wide {wide}"
        );
    }
}

#[test]
fn scanf_ll_is_64_bits() {
    let mut ctx = context();
    for wide in [false, true] {
        put(
            &mut ctx,
            INPUT,
            "-5000000000 18446744073709551615 1122334455667788",
            wide,
        );
        put(&mut ctx, FORMAT, "%lld %llu %llx", wide);
        for i in 0..4 {
            ctx.memory.write::<u64>(OUT + 8 * i, 0xcccc_cccc_cccc_cccc);
        }
        let args = [
            INPUT.into(),
            FORMAT.into(),
            OUT.into(),
            u64::from(OUT + 8),
            u64::from(OUT + 16),
        ];
        let f = if wide { swscanf_win64 } else { sscanf_win64 };
        assert_eq!(call_win64(&mut ctx, f, &args), 3, "wide {wide}");
        let values = [0, 1, 2, 3].map(|i| ctx.memory.read::<u64>(OUT + 8 * i));
        assert_eq!(
            values,
            [
                -5_000_000_000i64 as u64,
                u64::MAX,
                0x1122_3344_5566_7788,
                0xcccc_cccc_cccc_cccc
            ],
            "wide {wide}"
        );
    }
}
