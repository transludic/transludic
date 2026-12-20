// SPDX-License-Identifier: Apache-2.0
// The expected values restate Wine's test data and the answers of Wine's implementation (cited
// per test); the code is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/xinput1_3/tests/xinput.c:
//   Copyright 2008 Andrew Fenn
//! xinput1_3 as Crysis's CryInput.dll imports it: by ordinal only (2, 3 and 4 of
//! xinput1_3.spec; issue 2120), with no controller connected.

use super::*;

const XINPUT_FLAG_GAMEPAD: u32 = 1;
/// sizeof(XINPUT_CAPABILITIES): Type, SubType, Flags (2), Gamepad (12), Vibration (4).
const CAPS_SIZE: usize = 20;
const CAPS: u32 = 0x2000;

// That ordinals 2, 3 and 4 are builtins is win32/winapi_facade's test (crysis_xinput_ordinals_are_builtins):
// BUILTIN_TABLE over every crate is the facade's.

/// Wine's tests/xinput.c test_get_capabilities with no controller: ERROR_DEVICE_NOT_CONNECTED
/// for pads 0-3 (XINPUT_FLAG_GAMEPAD), ERROR_BAD_ARGUMENTS for XUSER_MAX_COUNT+1. The zeroed
/// capabilities stay as they were: main.c XInputGetCapabilities copies them only on success.
/// By name and through ordinal 4, as CryInput.dll calls it.
#[test]
fn get_capabilities_no_controller() {
    let mut ctx = crate::test_util::context();
    let calls: [fn(&mut Context, u32, u32, u32) -> u32; 2] = [XInputGetCapabilities, ordinal4];
    for call in calls {
        for pad in 0..XUSER_MAX_COUNT {
            crate::guest::write_bytes(&mut ctx.memory, CAPS, &[0; CAPS_SIZE]);
            assert_eq!(
                call(&mut ctx, pad, XINPUT_FLAG_GAMEPAD, CAPS),
                ERROR_DEVICE_NOT_CONNECTED
            );
            assert_eq!(ctx.memory.read::<[u8; CAPS_SIZE]>(CAPS), [0; CAPS_SIZE]);
        }
        crate::guest::write_bytes(&mut ctx.memory, CAPS, &[0; CAPS_SIZE]);
        assert_eq!(
            call(&mut ctx, XUSER_MAX_COUNT + 1, XINPUT_FLAG_GAMEPAD, CAPS),
            ERROR_BAD_ARGUMENTS
        );
        assert_eq!(ctx.memory.read::<[u8; CAPS_SIZE]>(CAPS), [0; CAPS_SIZE]);
        // A pattern rather than zeros: nothing is written at all, not even a zeroing.
        crate::guest::write_bytes(&mut ctx.memory, CAPS, &[0xaa; CAPS_SIZE]);
        assert_eq!(call(&mut ctx, 0, 0, CAPS), ERROR_DEVICE_NOT_CONNECTED);
        assert_eq!(ctx.memory.read::<[u8; CAPS_SIZE]>(CAPS), [0xaa; CAPS_SIZE]);
    }
}
