//! Regression test for C34: SystemParametersInfo handles SPI_GET/SETACTIVEWINDOWTRACKING
//! (0x1000/0x1001), rejects SPI_SETWORKAREA with NULL pvParam, and returns FALSE with the
//! numeric action logged via faked! for unhandled actions instead of returning TRUE with
//! unwritten output.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

const SPI_SETWORKAREA: u32 = 47;
const SPI_GETFILTERKEYS: u32 = 0x0032;
const SPI_GETTOGGLEKEYS: u32 = 0x0034;
const SPI_GETMOUSEKEYS: u32 = 0x0036;
const SPI_GETSTICKYKEYS: u32 = 0x003a;
const SPI_GETACCESSTIMEOUT: u32 = 0x003c;
const SPI_GETHIGHCONTRAST: u32 = 0x0042;
const SPI_GETANIMATION: u32 = 0x0048;
const SPI_GETDEFAULTINPUTLANG: u32 = 0x0059;
const SPI_GETACTIVEWINDOWTRACKING: u32 = 0x1000;
const SPI_SETACTIVEWINDOWTRACKING: u32 = 0x1001;
const SPI_GETFONTSMOOTHINGTYPE: u32 = 0x200a;
const SPI_SETFONTSMOOTHINGTYPE: u32 = 0x200b;
const SPI_GETFONTSMOOTHINGCONTRAST: u32 = 0x200c;
const SPI_SETFONTSMOOTHINGCONTRAST: u32 = 0x200d;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_SPI_VALUE: u32 = 1439;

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

            // 3. R27: common Wine-supported accessibility, animation, input-lang and font-smoothing
            // queries succeed and populate Wine defaults.
            let buf = 0x1_0100;
            // FILTERKEYS (cbSize = 24)
            ctx.memory.write::<[u32; 6]>(buf, [24, 9, 9, 9, 9, 9]);
            assert!(SystemParametersInfoA(ctx, SPI_GETFILTERKEYS, 24, buf, 0));
            assert_eq!(ctx.memory.read::<[u32; 6]>(buf), [24, 0, 0, 0, 0, 0]);
            // Bad cbSize fails.
            ctx.memory.write::<u32>(buf, 4);
            assert!(!SystemParametersInfoA(ctx, SPI_GETFILTERKEYS, 4, buf, 0));

            // TOGGLEKEYS (cbSize = 8)
            ctx.memory.write::<[u32; 2]>(buf, [8, 0xffff]);
            assert!(SystemParametersInfoA(ctx, SPI_GETTOGGLEKEYS, 8, buf, 0));
            assert_eq!(ctx.memory.read::<[u32; 2]>(buf), [8, 0]);

            // MOUSEKEYS (cbSize = 28): Wine defaults iMaxSpeed=360, iTimeToMaxSpeed=1000.
            ctx.memory.write::<[u32; 7]>(buf, [28, 1, 2, 3, 4, 5, 6]);
            assert!(SystemParametersInfoA(ctx, SPI_GETMOUSEKEYS, 28, buf, 0));
            assert_eq!(
                ctx.memory.read::<[u32; 7]>(buf),
                [28, 0, 360, 1000, 0, 0, 0]
            );

            // STICKYKEYS (cbSize = 8)
            ctx.memory.write::<[u32; 2]>(buf, [8, 0x123]);
            assert!(SystemParametersInfoA(ctx, SPI_GETSTICKYKEYS, 8, buf, 0));
            assert_eq!(ctx.memory.read::<[u32; 2]>(buf), [8, 0]);

            // ACCESSTIMEOUT (cbSize = 12)
            ctx.memory.write::<[u32; 3]>(buf, [12, 5, 6]);
            assert!(SystemParametersInfoA(ctx, SPI_GETACCESSTIMEOUT, 12, buf, 0));
            assert_eq!(ctx.memory.read::<[u32; 3]>(buf), [12, 0, 0]);

            // HIGHCONTRAST (cbSize = 12)
            ctx.memory.write::<[u32; 3]>(buf, [12, 7, 8]);
            assert!(SystemParametersInfoA(ctx, SPI_GETHIGHCONTRAST, 12, buf, 0));
            assert_eq!(ctx.memory.read::<[u32; 3]>(buf), [12, 0, 0]);

            // ANIMATIONINFO (cbSize = 8)
            ctx.memory.write::<[u32; 2]>(buf, [8, 1]);
            assert!(SystemParametersInfoA(ctx, SPI_GETANIMATION, 8, buf, 0));
            assert_eq!(ctx.memory.read::<[u32; 2]>(buf), [8, 0]);

            // DEFAULTINPUTLANG -> US English HKL (0x04090409)
            ctx.memory.write::<u32>(out, 0);
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETDEFAULTINPUTLANG,
                0,
                out,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(out), 0x0409_0409);

            // FONTSMOOTHINGTYPE / CONTRAST defaults + round-trip.
            ctx.memory.write::<u32>(out, 0xdead);
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETFONTSMOOTHINGTYPE,
                0,
                out,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(out), 1);
            assert!(SystemParametersInfoA(
                ctx,
                SPI_SETFONTSMOOTHINGTYPE,
                0,
                2,
                0
            ));
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETFONTSMOOTHINGTYPE,
                0,
                out,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(out), 2);

            ctx.memory.write::<u32>(out, 0xdead);
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETFONTSMOOTHINGCONTRAST,
                0,
                out,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(out), 0);
            assert!(SystemParametersInfoA(
                ctx,
                SPI_SETFONTSMOOTHINGCONTRAST,
                0,
                1400,
                0
            ));
            assert!(SystemParametersInfoA(
                ctx,
                SPI_GETFONTSMOOTHINGCONTRAST,
                0,
                out,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(out), 1400);

            // 4. R28: Unhandled action returns FALSE with ERROR_INVALID_SPI_VALUE (1439) and logs.
            ctx.memory.write::<u32>(out, 0x1234_5678);
            crate::kernel32::set_last_error(0);
            assert!(
                !SystemParametersInfoA(ctx, 0x9999, 0, out, 0),
                "unhandled SystemParametersInfo action must not return TRUE with unwritten output"
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_SPI_VALUE);
            let logged = crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, n)| *area == "user32" && what.contains("0x9999") && *n > 0);
            assert!(logged, "unhandled action must be logged with its hex code");
        },
    );
}
