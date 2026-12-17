//! LoadAcceleratorsA of a table the module doesn't have. Expected values: Wine's
//! dlls/user32/resource.c LoadAcceleratorsA -> LoadAcceleratorsW: FindResourceW(RT_ACCELERATOR)
//! fails, so NULL with that lookup's error and none of its own. The lookup's error is Wine's
//! dlls/ntdll/resource.c find_entry: a module without a resource directory is
//! STATUS_RESOURCE_DATA_NOT_FOUND (168-169), ERROR_RESOURCE_DATA_NOT_FOUND (1812, winerror.h
//! 1473); one with a directory but not the type or the name is 1813 or 1814 (174, 179).

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const ERROR_RESOURCE_DATA_NOT_FOUND: u32 = 1812;

#[test]
fn load_accelerators_a_missing() {
    in_own_process(
        concat!(module_path!(), "::load_accelerators_a_missing"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"AppAccel\0");
            // (The module here has no image, so no resource directory.)
            for name in [0xbeef, NAME] {
                set_last_error(0xdeadbeef);
                assert_eq!(LoadAcceleratorsA(&mut ctx, 0, name), 0, "{name:#x}");
                assert_eq!(
                    last_error(),
                    ERROR_RESOURCE_DATA_NOT_FOUND,
                    "{name:#x}: the lookup's error"
                );
            }
        },
    );
}
