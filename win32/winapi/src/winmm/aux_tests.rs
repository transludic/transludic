//! auxGetDevCapsA as Wine's winmm answers without an auxiliary device (dlls/winmm/winmm.c
//! auxGetDevCapsA: NULL caps MMSYSERR_INVALPARAM; auxGetDevCapsW's MMDRV_Get finds no device:
//! MMSYSERR_BADDEVICEID, the caps untouched).

use super::*;
use crate::test_util::context;

#[test]
fn aux_get_dev_caps_a_without_a_device() {
    let mut ctx = context();
    let caps = 0x3000;
    ctx.memory.write::<[u32; 4]>(caps, [0x5555_5555; 4]);
    assert_eq!(auxGetDevCapsA(&mut ctx, 0, 0, 48), 11);
    for id in [0, 1, 0xffff_ffff] {
        assert_eq!(auxGetDevCapsA(&mut ctx, id, caps, 48), 2);
    }
    assert_eq!(ctx.memory.read::<[u32; 4]>(caps), [0x5555_5555; 4]);
}
