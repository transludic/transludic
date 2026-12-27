//! xinput1_4 with no controller connected: the answers of xinput1_3 (Wine's
//! dlls/xinput1_3/tests/xinput.c, test_get_state and the others, which run against every XInput
//! DLL), for 1_4's own exports and ordinals (dlls/xinput1_4/xinput1_4.spec).
//! XInputGetAudioDeviceIds: Microsoft's page of that name (an empty port is
//! ERROR_DEVICE_NOT_CONNECTED).

use super::*;
use runtime::Context;

const NOT_CONNECTED: u32 = 1167;
const BAD_ARGUMENTS: u32 = 160;
const EMPTY: u32 = 4306;
const ANY: u32 = 0xff;
const OUT: u32 = 0x2000;

fn untouched(ctx: &Context) -> bool {
    ctx.memory.read::<[u8; 64]>(OUT) == [0xaa; 64]
}

/// Each call that names a pad, by name and by ordinal.
fn calls(ctx: &mut Context, pad: u32) -> Vec<(&'static str, u32)> {
    vec![
        ("GetState", XInputGetState(ctx, pad, OUT)),
        ("2", ordinal2(ctx, pad, OUT)),
        ("GetStateEx", XInputGetStateEx(ctx, pad, OUT)),
        ("100", ordinal100(ctx, pad, OUT)),
        ("SetState", XInputSetState(ctx, pad, OUT)),
        ("3", ordinal3(ctx, pad, OUT)),
        ("GetCapabilities", XInputGetCapabilities(ctx, pad, 0, OUT)),
        ("4", ordinal4(ctx, pad, 0, OUT)),
        ("GetBattery", XInputGetBatteryInformation(ctx, pad, 0, OUT)),
        ("7", ordinal7(ctx, pad, 0, OUT)),
        ("GetKeystroke", XInputGetKeystroke(ctx, pad, 0, OUT)),
        ("8", ordinal8(ctx, pad, 0, OUT)),
    ]
}

#[test]
fn no_controller_answers() {
    let mut ctx = crate::test_util::context();
    assert!(crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xaa; 64]));
    for pad in 0..4 {
        for (call, r) in calls(&mut ctx, pad) {
            assert_eq!(r, NOT_CONNECTED, "{call} {pad}");
        }
    }
    for (call, r) in calls(&mut ctx, 4) {
        assert_eq!(r, BAD_ARGUMENTS, "{call}");
    }
    assert_eq!(XInputGetState(&mut ctx, 0, 0), BAD_ARGUMENTS);
    assert_eq!(XInputGetKeystroke(&mut ctx, ANY, 0, OUT), EMPTY);
    XInputEnable(&mut ctx, 0);
    ordinal5(&mut ctx, 1);
    assert!(untouched(&ctx));
}

#[test]
fn audio_device_ids_and_capabilities_ex() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert!(crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xaa; 64]));
    let ids = |ctx: &mut Context, pad| {
        let r = XInputGetAudioDeviceIds(ctx, pad, OUT, OUT + 8, OUT + 16, OUT + 24);
        assert_eq!(ordinal10(ctx, pad, OUT, OUT + 8, OUT + 16, OUT + 24), r);
        r
    };
    let caps = |ctx: &mut Context, pad| {
        let r = XInputGetCapabilitiesEx(ctx, 1, pad, 0, OUT);
        assert_eq!(ordinal108(ctx, 1, pad, 0, OUT), r);
        r
    };
    // CapabilitiesEx: probe/xinput14.c, pads 0, 3, 4 and 255.
    for pad in 0..4 {
        assert_eq!(ids(ctx, pad), NOT_CONNECTED);
        assert_eq!(caps(ctx, pad), NOT_CONNECTED);
    }
    // No source: as for the other calls. Microsoft's page doesn't say, and Wine lacks the call.
    assert_eq!(ids(ctx, 4), BAD_ARGUMENTS);
    for pad in [4, 255] {
        assert_eq!(caps(ctx, pad), BAD_ARGUMENTS);
    }
    assert!(untouched(ctx));
}

#[test]
fn the_faked_answer_is_xinput1_4s() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::the_faked_answer_is_xinput1_4s"),
        || {
            let mut ctx = crate::test_util::context();
            assert_eq!(XInputGetState(&mut ctx, 0, OUT), NOT_CONNECTED);
            let areas: Vec<&str> = crate::faked::snapshot()
                .iter()
                .filter(|s| s.2.contains("XInput"))
                .map(|s| s.1)
                .collect();
            assert_eq!(areas, ["xinput1_4"]);
        },
    );
}

#[cfg(feature = "x64")]
mod called_x64 {
    use super::*;
    use crate::test_util::{call_win64, context};

    #[test]
    fn five_arguments() {
        let mut ctx = context();
        let out = u64::from(OUT);
        for (pad, want) in [(0, NOT_CONNECTED), (4, BAD_ARGUMENTS)] {
            let args = [pad, out, out + 8, out + 16, out + 24];
            assert_eq!(
                call_win64(&mut ctx, XInputGetAudioDeviceIds_win64, &args),
                u64::from(want)
            );
            assert_eq!(
                call_win64(&mut ctx, ordinal2_win64, &[pad, out]),
                u64::from(want)
            );
        }
    }
}
