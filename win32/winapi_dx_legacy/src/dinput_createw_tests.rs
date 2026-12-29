//! DirectInputCreateW parameter validation and delegation to dinput7.

use super::*;
use crate::test_util::{context, in_own_process};

const INSTANCE: u32 = 0x400000;
const OUT: u32 = 0x2000;
const OUTER: u32 = 0x2040;
const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
const DIERR_NOTINITIALIZED: u32 = 0x8007_0015;
const DIERR_OLDDIRECTINPUTVERSION: u32 = 0x8007_047e;
const DIERR_BETADIRECTINPUTVERSION: u32 = 0x8007_0481;

#[test]
fn direct_input_create_w_validates_and_creates() {
    in_own_process(
        concat!(
            module_path!(),
            "::direct_input_create_w_validates_and_creates"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x8000);
            for (i, m) in crate::dinput7::IDirectInput7::EXPORTS.iter().enumerate() {
                crate::kernel32::register_export("dinput7", m, 0x100 + i as u32);
            }
            for (i, m) in crate::dinput8::IDirectInputDevice8::EXPORTS
                .iter()
                .enumerate()
            {
                crate::kernel32::register_export("dinput8", m, 0x200 + i as u32);
            }

            // NULL out pointer -> E_POINTER.
            assert_eq!(DirectInputCreateW(ctx, INSTANCE, 0x700, 0, 0), E_POINTER);

            // Outer unknown -> DI_OK with *ppDI cleared to NULL.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(DirectInputCreateW(ctx, INSTANCE, 0x700, OUT, OUTER), DI_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            // Invalid / version error cases clear *ppDI to 0.
            for (hinst, ver, expected) in [
                (0, 0, DIERR_INVALIDPARAM),
                (0, 0x700, DIERR_INVALIDPARAM),
                (INSTANCE, 0, DIERR_NOTINITIALIZED),
                (INSTANCE, 0x6ff, DIERR_BETADIRECTINPUTVERSION),
                (INSTANCE, 0x701, DIERR_OLDDIRECTINPUTVERSION),
            ] {
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                assert_eq!(DirectInputCreateW(ctx, hinst, ver, OUT, 0), expected);
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            }

            // Valid DX7 and DX3 (even with NULL hinst) succeed.
            for (hinst, ver) in [(0, 0x300), (INSTANCE, 0x700)] {
                ctx.memory.write::<u32>(OUT, 0);
                assert_eq!(DirectInputCreateW(ctx, hinst, ver, OUT, 0), DI_OK);
                let di = ctx.memory.read::<u32>(OUT);
                assert_ne!(di, 0);
                assert_eq!(crate::dinput7::IDirectInput7::Release(ctx, di), 0);
            }
        },
    );
}
