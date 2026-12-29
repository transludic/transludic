// SPDX-License-Identifier: Apache-2.0
//! The processor's key as a 64-bit program reads it: its strings come from 64-bit cpuid
//! (runtime ops/misc.rs cpuid64: family 6, model 106, stepping 0), and the speed is the same.
//! The spelling of Identifier: recorded (tools/wineprobe/advapi32_processor.c, built 64-bit).

use super::*;
use crate::test_util::{call_win64, context, in_own_process};

const HKLM: u64 = 0xffff_ffff_8000_0002;
const KEY_READ: u64 = 0x2_0019;

const SUB: u32 = 0x2000;
const NAME: u32 = 0x2100;
const OUT: u32 = 0x2400;
const TYPE: u32 = 0x2408;
const SIZE: u32 = 0x240c;
const DATA: u32 = 0x2500;

fn put(ctx: &mut Context, at: u32, s: &str) -> u64 {
    let b: Vec<u8> = s.bytes().chain([0]).collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &b);
    u64::from(at)
}

fn query(ctx: &mut Context, key: u32, name: &str) -> (u64, u32, u32) {
    let name = put(ctx, NAME, name);
    ctx.memory.write::<u32>(SIZE, 128);
    let r = call_win64(
        ctx,
        RegQueryValueExA_win64,
        &[
            u64::from(key),
            name,
            0,
            u64::from(TYPE),
            u64::from(DATA),
            u64::from(SIZE),
        ],
    );
    (
        r,
        ctx.memory.read::<u32>(TYPE),
        ctx.memory.read::<u32>(SIZE),
    )
}

#[test]
fn a_64_bit_program() {
    in_own_process(concat!(module_path!(), "::a_64_bit_program"), || {
        let mut ctx = context();
        let sub = put(
            &mut ctx,
            SUB,
            "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0",
        );
        ctx.memory.write::<u64>(OUT, 0);
        assert_eq!(
            call_win64(
                &mut ctx,
                RegOpenKeyExA_win64,
                &[HKLM, sub, 0, KEY_READ, u64::from(OUT)]
            ),
            0
        );
        let key = ctx.memory.read::<u32>(OUT);
        assert_eq!(query(&mut ctx, key, "~MHz"), (0, 4, 4));
        assert_eq!(ctx.memory.read::<u32>(DATA), crate::cpu_info::mhz());
        let identifier = "Intel64 Family 6 Model 106 Stepping 0"; // the spelling: tools/wineprobe/advapi32_processor.c
        assert_eq!(
            query(&mut ctx, key, "Identifier"),
            (0, 1, (identifier.len() as u32).wrapping_add(1))
        );
        assert_eq!(ctx.memory.read_str(DATA), identifier);
        assert_eq!(query(&mut ctx, key, "VendorIdentifier"), (0, 1, 13));
        assert_eq!(ctx.memory.read_str(DATA), "GenuineIntel");
    });
}
