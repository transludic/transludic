//! Regression test for C34: SystemParametersInfo handles SPI_GET/SETACTIVEWINDOWTRACKING
//! (0x1000/0x1001), rejects SPI_SETWORKAREA with NULL pvParam, and returns FALSE with the
//! numeric action logged via faked! for unhandled actions instead of returning TRUE with
//! unwritten output.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

const SPI_SETWORKAREA: u32 = 47;
const SPI_GETACTIVEWINDOWTRACKING: u32 = 0x1000;
const SPI_SETACTIVEWINDOWTRACKING: u32 = 0x1001;
const ERROR_INVALID_PARAMETER: u32 = 87;

#[test]
fn sysparams_activewindowtracking_null_workarea_and_unhandled_action() {
    in_own_process(
        concat!(
            module_path!(),
            "::sysparams_activewindowtracking_null_workarea_and_unhandled_action"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            // 1. SPI_GETACTIVEWINDOWTRACKING must write the output BOOL (not leave sentinel).
            let out = 0x1_0000;
            ctx.memory.write::<u32>(out, 0xdead_beef);
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETACTIVEWINDOWTRACKING,
                0,
                out,
                0
            ));
            assert_eq!(
                ctx.memory.read::<u32>(out),
                0,
                "SPI_GETACTIVEWINDOWTRACKING must write default value"
            );
            assert!(SystemParametersInfoA(
                ctx,
                SPI_SETACTIVEWINDOWTRACKING,
                0,
                1,
                0
            ));
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETACTIVEWINDOWTRACKING,
                0,
                out,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(out), 1);

            // 2. SPI_SETWORKAREA with NULL pvParam must fail (Wine: sysparams.c:6475).
            crate::kernel32::set_last_error(0);
            assert!(
                !SystemParametersInfoA(ctx, SPI_SETWORKAREA, 0, 0, 0),
                "SPI_SETWORKAREA(NULL) must return FALSE"
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

            // 3. Unhandled action must return FALSE and log the numeric action.
            ctx.memory.write::<u32>(out, 0x1234_5678);
            crate::kernel32::set_last_error(0);
            assert!(
                !SystemParametersInfoA(ctx, 0x9999, 0, out, 0),
                "unhandled SystemParametersInfo action must not return TRUE with unwritten output"
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
            let logged = crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, n)| *area == "user32" && what.contains("0x9999") && *n > 0);
            assert!(logged, "unhandled action must be logged with its hex code");
        },
    );
}
