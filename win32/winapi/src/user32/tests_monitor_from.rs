//! MonitorFromWindow/Point/Rect. Ported from Wine's dlls/user32/tests/monitor.c test_monitors
//! (:1451-1500): an invalid window gives NULL under MONITOR_DEFAULTTONULL and the primary
//! otherwise; an empty rect at 0,0 counts as inside the primary; an empty rect left of it
//! (touching nothing once made 1x1) and a rect just above it give NULL, so the search loop for a
//! monitor above-left of the primary ends at once with one monitor.
// Test code ported from Wine (dlls/user32/tests/monitor.c), LGPL-2.1-or-later; attribution only.

use crate::user32::*;

const RC: u32 = 0x3000;
const TONULL: u32 = 0;
const TOPRIMARY: u32 = 1;
const TONEAREST: u32 = 2;

fn from_rect(ctx: &mut runtime::Context, r: [i32; 4], flags: u32) -> u32 {
    ctx.memory.write::<[i32; 4]>(RC, r);
    MonitorFromRect(ctx, RC, flags)
}

#[test]
fn monitor_from_wine_test_monitors() {
    // (In its own process: the desktop window's rect reads user32's process-wide state.)
    crate::test_util::in_own_process(
        concat!(module_path!(), "::monitor_from_wine_test_monitors"),
        body,
    );
}

fn body() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let primary = MonitorFromPoint(ctx, crate::point_arg(0, 0), TOPRIMARY);
    assert_ne!(primary, 0, "couldn't get primary monitor");

    // :1455-1460: no window.
    assert_eq!(MonitorFromWindow(ctx, 0, TONULL), 0);
    assert_eq!(MonitorFromWindow(ctx, 0, TOPRIMARY), primary);
    assert_eq!(MonitorFromWindow(ctx, 0, TONEAREST), primary);

    // :1462-1469: the 1x1 rect at 0,0.
    for flags in [TONULL, TOPRIMARY, TONEAREST] {
        assert_eq!(from_rect(ctx, [0, 0, 1, 1], flags), primary);
    }
    // :1472-1474: an empty rect at 0,0 is inside the primary.
    assert_eq!(from_rect(ctx, [0, 0, -1, -1], TONULL), primary);
    // :1477-1479: the primary has the most overlap.
    assert_eq!(from_rect(ctx, [-1, 0, 2, 1], TONULL), primary);
    // :1482-1484: an empty rect's width doesn't count (it is 1x1 at -1,0).
    assert_ne!(from_rect(ctx, [-1, 0, 2, -1], TONULL), primary);
    // :1487-1500: nothing above-left of the only monitor: the search loop never runs.
    assert_eq!(from_rect(ctx, [-1, -2, 2, 0], TONULL), 0);
    // ... but the defaults still give the primary (get_monitor_from_rect).
    assert_eq!(from_rect(ctx, [-1, -2, 2, 0], TOPRIMARY), primary);
    assert_eq!(from_rect(ctx, [-1, -2, 2, 0], TONEAREST), primary);
    // monitor_from_point: the 1x1 rect at the point.
    assert_eq!(MonitorFromPoint(ctx, crate::point_arg(-5, -5), TONULL), 0);
    assert_eq!(
        MonitorFromPoint(ctx, crate::point_arg(-5, -5), TONEAREST),
        primary
    );
    // The desktop window is on the primary.
    assert_eq!(MonitorFromWindow(ctx, DESKTOP_HWND, TONULL), primary);
}

/// The legacy host window (handle 1, no table window; IsWindow TRUE) is on the monitor under
/// every flag. No Wine test covers a host window; expected from Wine's implementation:
/// dlls/win32u/sysparams.c monitor_from_window gives the monitor of any valid window's rect.
#[test]
fn legacy_host_window_is_on_the_monitor() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::legacy_host_window_is_on_the_monitor"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            let primary = MonitorFromPoint(ctx, crate::point_arg(0, 0), TOPRIMARY);
            let w = create_host_window("t", 100, 100).to_raw();
            assert!(IsWindow(ctx, HWND::from_raw(w)));
            for flags in [TONULL, TOPRIMARY, TONEAREST] {
                assert_eq!(MonitorFromWindow(ctx, w, flags), primary, "flags {flags}");
            }
        },
    );
}
