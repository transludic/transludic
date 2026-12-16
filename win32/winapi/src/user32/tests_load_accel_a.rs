//! LoadAcceleratorsA of a table the module doesn't have. Expected values: Wine's
//! dlls/user32/resource.c LoadAcceleratorsA -> LoadAcceleratorsW (FindResourceW fails: NULL), and
//! the missing-resource error of Wine's dlls/user32/tests/resource.c test_LoadStringW (129:
//! ERROR_RESOURCE_NAME_NOT_FOUND from the same resource lookup); never this implementation's output.
// Test code ported from Wine (dlls/user32/tests/resource.c), LGPL-2.1-or-later; attribution only.

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const ERROR_RESOURCE_NAME_NOT_FOUND: u32 = 1814;

#[test]
fn load_accelerators_a_missing() {
    in_own_process(
        concat!(module_path!(), "::load_accelerators_a_missing"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"AppAccel\0");
            set_last_error(0xdeadbeef);
            assert_eq!(LoadAcceleratorsA(&mut ctx, 0, 0xbeef), 0, "by id");
            assert_eq!(last_error(), ERROR_RESOURCE_NAME_NOT_FOUND);
            set_last_error(0xdeadbeef);
            assert_eq!(LoadAcceleratorsA(&mut ctx, 0, NAME), 0, "by name");
            assert_eq!(last_error(), ERROR_RESOURCE_NAME_NOT_FOUND);
        },
    );
}
