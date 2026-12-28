// SPDX-License-Identifier: Apache-2.0
//! SetDeviceGammaRamp and GetDeviceGammaRamp from a 64-bit caller (user32/tests_gamma_ramp.rs
//! has the ramps taken and refused from a 32-bit one). Answers: Wine's
//! dlls/gdi32/tests/dc.c test_gamma (1302-1327).
// provenance: wine-data dlls/gdi32/tests/dc.c test_gamma

use runtime::Context;

use crate::{
    gdi32::{self, CreateDCA},
    test_util::{call_win64, context_of, in_own_process},
};

const NAME: u32 = 0x2000;
const RAMP: u32 = 0x3000;
const BACK: u32 = 0x3800;

fn ramp_at(ctx: &Context, at: u32) -> Vec<u16> {
    (0..768)
        .map(|i| ctx.memory.read::<u16>(at + 2 * i))
        .collect()
}

#[test]
fn gamma_ramp_for_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::gamma_ramp_for_a_64_bit_caller"),
        || {
            let mut ctx = context_of(0x100_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0xe0_0000);
            let ctx = &mut ctx;
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                NAME,
                b"DISPLAY\0"
            ));
            let hdc = u64::from(CreateDCA(ctx, NAME, 0, 0, 0).to_raw());
            let get = |ctx: &mut Context| {
                call_win64(ctx, gdi32::GetDeviceGammaRamp_win64, &[hdc, BACK.into()]) as u32
            };
            let set = |ctx: &mut Context| {
                call_win64(ctx, gdi32::SetDeviceGammaRamp_win64, &[hdc, RAMP.into()]) as u32
            };

            // i * 256, taken.
            for i in 0..768u32 {
                ctx.memory
                    .write::<u16>(RAMP + 2 * i, ((i % 256) << 8) as u16);
            }
            assert_eq!(set(ctx), 1);
            assert_eq!(get(ctx), 1);
            let steep = ramp_at(ctx, RAMP);
            assert_eq!(ramp_at(ctx, BACK), steep);

            // One channel all zeroes, refused; the ramp before it stays.
            assert!(crate::guest::fill(&mut ctx.memory, RAMP, 512, 0));
            assert_eq!(set(ctx), 0);
            assert_eq!(get(ctx), 1);
            assert_eq!(ramp_at(ctx, BACK), steep);
        },
    );
}
