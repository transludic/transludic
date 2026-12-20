//! IDirectSound3DListener::SetOrientation's refusals, ported from Wine's
//! dlls/dsound/tests/ds3d.c (lines 1376-1423, Wine 12.0-rc1): a zero-length or NaN front or top
//! is DSERR_INVALIDPARAM and leaves the orientation as it was; vectors at any angle other than
//! 0 degrees, perpendicular or not, are taken.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn listener_orientation_refusals_as_wine_tests() {
    in_own_process(
        concat!(
            module_path!(),
            "::listener_orientation_refusals_as_wine_tests"
        ),
        || {
            use IDirectSound3DListener as L3;
            let mut ctx = context();
            // dsound's state (the listener lives there), made as for any test buffer.
            dsound::insert_test_buffer(0x7f00_0000);
            const DEFERRED: u32 = 1;
            let n = f32::NAN;
            let refused: [[f32; 6]; 14] = [
                [n, 0., 0., 0., 0., 0.],
                [0., n, 0., 0., 0., 0.],
                [0., 0., n, 0., 0., 0.],
                [0., 0., 0., n, 0., 0.],
                [0., 0., 0., 0., n, 0.],
                [0., 0., 0., 0., 0., n],
                [0., 0., n, 0., n, 0.],
                [n, n, n, n, n, n],
                [0., 0., 0., 0., 0., 0.],
                [1., 1., 1., 1., 1., 1.],
                [0., 1., 0., 0., 1., 0.],
                // Zero-length front or top alone.
                [0., 0., 0., 0., 1., 0.],
                [0., 0., 1., 0., 0., 0.],
                [0., 0., n, 0., 1., 0.],
            ];
            for v in refused {
                let b = v.map(f32::to_bits);
                assert_eq!(
                    L3::SetOrientation(&mut ctx, 0, b[0], b[1], b[2], b[3], b[4], b[5], DEFERRED),
                    DSERR_INVALIDPARAM,
                    "{v:?}"
                );
            }
            // ds3d.c:1396-1403: still the default orientation.
            let (front, top) = (0x3000, 0x3010);
            assert_eq!(L3::GetOrientation(&mut ctx, 0, front, top), S_OK);
            let read = |ctx: &Context, at: u32| {
                [0, 4, 8].map(|o| f32::from_bits(ctx.memory.read::<u32>(at + o)))
            };
            assert_eq!(read(&ctx, front), [0., 0., 1.]);
            assert_eq!(read(&ctx, top), [0., 1., 0.]);
            let taken: [[f32; 6]; 8] = [
                [1., 0., 0., 2., 1., 1.],
                [-1., -1., 0., -1., 0., -1.],
                [2., 0., 0., 1., 105., 1.],
                [2., 0., 0., 1., 150., 1.],
                [2., 0., 0., 1., 1200., 1.],
                [2., 0., 0., 1., 1800., 1.],
                [0., -1., 0., 0., 0., -1.],
                [0., 0., 1., 0., 1., 0.],
            ];
            for v in taken {
                let b = v.map(f32::to_bits);
                assert_eq!(
                    L3::SetOrientation(&mut ctx, 0, b[0], b[1], b[2], b[3], b[4], b[5], DEFERRED),
                    S_OK,
                    "{v:?}"
                );
            }
        },
    );
}
