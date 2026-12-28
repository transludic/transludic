// SPDX-License-Identifier: Apache-2.0
//! Review of shcore's GetDpiForMonitor. Expected values: Microsoft's page: "E_INVALIDARG: The
//! handle, DPI type, or pointers passed in are not valid."
use super::*;

const X: u32 = 0x2000;
const Y: u32 = 0x2004;

#[test]
fn dpi_of_what_is_no_monitor() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::dpi_of_what_is_no_monitor"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            let real = crate::user32::MonitorFromPoint(ctx, 0, 0, 1);
            assert_eq!(
                GetDpiForMonitor(ctx, real, 0, Ptr::new(X), Ptr::new(Y)),
                S_OK
            );
            let mut wrong = vec![];
            for no_monitor in [real.wrapping_add(0x1000), 0xdead, u32::MAX] {
                let r = GetDpiForMonitor(ctx, no_monitor, 0, Ptr::new(X), Ptr::new(Y));
                if r != E_INVALIDARG {
                    wrong.push((no_monitor, r));
                }
            }
            assert_eq!(
                wrong,
                [(0, 0); 0],
                "handles that are no monitor's, and the answers"
            );
        },
    );
}
