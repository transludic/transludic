//! IDirectInput8::EnumDevices with no callback (issue 1209): DIERR_INVALIDPARAM, as Wine's
//! tests/dinput8.c test_EnumDevices and tests/dinput.c test_EnumDevices expect
//! (`EnumDevices(dinput, 0, NULL, NULL, 0)`), never a host panic through address 0.

use super::*;
use crate::test_util::context;

#[test]
fn enum_devices_without_a_callback_is_invalidparam() {
    let mut ctx = context();
    for (ty, flags) in [(0, 0), (0, !0), (0xdead_beef, 0)] {
        assert_eq!(
            IDirectInput8::EnumDevices(&mut ctx, 0x4000, ty, 0, 0.into(), flags),
            0x8007_0057,
            "type {ty:#x} flags {flags:#x}"
        );
    }
}
