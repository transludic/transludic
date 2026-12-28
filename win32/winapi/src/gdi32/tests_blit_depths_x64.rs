// SPDX-License-Identifier: Apache-2.0
//! tests_blit_depths.rs's cases from a 64-bit caller.

use runtime::Context;

use super::tests_blit_depths::{Args, CASES, depth, run_case, setup};
use crate::{gdi32, test_util::call_win64};

/// A 32-bit argument in its 64-bit slot.
fn int(v: i32) -> u64 {
    u64::from(v as u32)
}

fn blit64(ctx: &mut Context, a: &Args) -> bool {
    let (dst, src) = (u64::from(a.dst.to_raw()), u64::from(a.src.to_raw()));
    let rop = u64::from(a.rop);
    let ret = if a.dw == a.sw && a.dh == a.sh {
        let args = [dst, 0, 0, int(a.dw), int(a.dh), src, 0, 0, rop];
        call_win64(ctx, gdi32::BitBlt_win64, &args)
    } else {
        let args = [
            dst,
            0,
            0,
            int(a.dw),
            int(a.dh),
            src,
            0,
            0,
            int(a.sw),
            int(a.sh),
            rop,
        ];
        call_win64(ctx, gdi32::StretchBlt_win64, &args)
    };
    ret & 0xffff_ffff != 0
}

#[test]
fn blits_into_8_16_and_24_bits_for_a_64_bit_caller() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::blits_into_8_16_and_24_bits_for_a_64_bit_caller"
        ),
        || {
            let mut ctx = setup();
            for case in CASES {
                run_case(&mut ctx, case, true, blit64);
            }
        },
    );
}

#[test]
fn compatible_bitmap_of_a_new_memory_dc_for_a_64_bit_caller() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::compatible_bitmap_of_a_new_memory_dc_for_a_64_bit_caller"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mem = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let args = [u64::from(mem.to_raw()), 5, 3];
            let raw = call_win64(ctx, gdi32::CreateCompatibleBitmap_win64, &args);
            assert_eq!(depth(ctx, gdi32::HGDIOBJ::from_raw(raw as u32)), (1, 2));

            // With a DIB section selected: one of its format.
            let header = [40u32, 4, 4, 0x0018_0001, 0, 0, 0, 0, 0, 0];
            for (i, v) in (0u32..).zip(header) {
                ctx.memory.write::<u32>(0x3f_0000 + i * 4, v);
            }
            let section = gdi32::CreateDIBSection(
                ctx,
                mem,
                crate::Ptr::new(0x3f_0000),
                0,
                crate::Ptr::new(0),
                0,
                0,
            );
            gdi32::SelectObject(ctx, mem, section);
            let raw = call_win64(ctx, gdi32::CreateCompatibleBitmap_win64, &args);
            assert_eq!(depth(ctx, gdi32::HGDIOBJ::from_raw(raw as u32)), (24, 16));
        },
    );
}
