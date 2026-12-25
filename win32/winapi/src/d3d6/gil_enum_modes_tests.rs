//! EnumDisplayModes describes a candidate, independently of the active mode
//! (Wine dlls/ddraw/ddraw.c ddraw7_EnumDisplayModes and ddraw7_GetDisplayMode).
use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn candidates_use_their_own_mode_for_both_descriptor_sizes() {
    in_own_process(
        concat!(
            module_path!(),
            "::candidates_use_their_own_mode_for_both_descriptor_sizes"
        ),
        || {
            let mut ctx = context();
            lock().mode = Some((640, 480, 32));
            let desc = 0x2000;
            for size in [108_u32, 124] {
                ctx.memory.write::<u32>(desc, size);
                display_mode_desc(&mut ctx, desc, (800, 600, 16));
                assert_eq!(ctx.memory.read::<u32>(desc), size);
                assert_eq!(ctx.memory.read::<u32>(desc + 8), 600);
                assert_eq!(ctx.memory.read::<u32>(desc + 12), 800);
                assert_eq!(ctx.memory.read::<u32>(desc + 16), 1600);
                assert_eq!(ctx.memory.read::<u32>(desc + 84), 16);
                assert_eq!(display_mode(), (640, 480, 32));
            }
        },
    );
}
