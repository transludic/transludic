//! LoadAcceleratorsA of a table the module doesn't have. Expected values: Wine's
//! dlls/user32/resource.c LoadAcceleratorsA -> LoadAcceleratorsW: FindResourceW(RT_ACCELERATOR)
//! fails, so NULL with that lookup's error and none of its own (the error must be the one
//! FindResourceA gives for the same name and type, whatever the module lacks).

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const RT_ACCELERATOR: u32 = 9;

#[test]
fn load_accelerators_a_missing() {
    in_own_process(
        concat!(module_path!(), "::load_accelerators_a_missing"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"AppAccel\0");
            for name in [0xbeef, NAME] {
                set_last_error(0xdeadbeef);
                let found = crate::kernel32::FindResourceA(&mut ctx, 0, name, RT_ACCELERATOR);
                assert_eq!(found, 0);
                let lookup = last_error();
                assert_ne!(lookup, 0xdeadbeef, "FindResourceA sets an error");
                set_last_error(0xdeadbeef);
                assert_eq!(LoadAcceleratorsA(&mut ctx, 0, name), 0, "{name:#x}");
                assert_eq!(last_error(), lookup, "{name:#x}: the lookup's error");
            }
        },
    );
}
