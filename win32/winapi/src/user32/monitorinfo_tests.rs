//! GetMonitorInfoA/W (The Longest Journey). Ported from Wine's dlls/user32/tests/monitor.c
//! (test_monitors' cbSize tables); the rest takes its expected values from Wine's
//! implementation (dlls/user32/sysparams.c GetMonitorInfoA, dlls/win32u/sysparams.c
//! get_monitor_info).
// Test code ported from Wine (dlls/user32/tests/monitor.c), LGPL-2.1-or-later; attribution only.

use crate::user32::*;

const MI: u32 = 0x3000;
const MONITORINFOF_PRIMARY: u32 = 1;

fn primary(ctx: &mut runtime::Context) -> u32 {
    // MONITOR_DEFAULTTOPRIMARY
    MonitorFromWindow(ctx, 0, 1)
}

/// Clear 120 bytes at MI and set cbSize; the call's result and dwFlags.
fn call(ctx: &mut runtime::Context, cb: u32, ansi: bool) -> (bool, u32) {
    ctx.memory.write::<[u32; 30]>(MI, [0; 30]);
    ctx.memory.write::<u32>(MI, cb);
    let mon = primary(ctx);
    let r = if ansi {
        GetMonitorInfoA(ctx, mon, MI)
    } else {
        GetMonitorInfoW(ctx, mon, MI)
    };
    (r, ctx.memory.read::<u32>(MI + 36))
}

// provenance: wine-data dlls/user32/tests/monitor.c test_monitors
/// Wine: monitor.c test_monitors: GetMonitorInfoA takes MONITORINFO (40) and MONITORINFOEXA
/// (72), GetMonitorInfoW MONITORINFO and MONITORINFOEXW (104); any other cbSize (0, one off,
/// -1, 0xdeadbeef) is FALSE and leaves dwFlags unset; a success sets MONITORINFOF_PRIMARY.
#[test]
fn cb_size_tables() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    for (sizes, ansi) in [(&[40u32, 72][..], true), (&[40, 104][..], false)] {
        for &good in sizes {
            for (cb, ok) in [
                (0, false),
                (good + 1, false),
                (good - 1, false),
                (good, true),
                (u32::MAX, false),
                (0xdead_beef, false),
            ] {
                let (r, flags) = call(ctx, cb, ansi);
                assert_eq!(r, ok, "cb {cb} ansi {ansi}");
                assert_eq!(flags & MONITORINFOF_PRIMARY != 0, ok, "cb {cb} ansi {ansi}");
            }
        }
    }
}

// provenance: wine-informed dlls/user32/sysparams.c GetMonitorInfoA
/// Wine: GetMonitorInfoA converts MONITORINFOEXW's szDevice to ANSI in MONITORINFOEXA; the
/// rects are the screen's (rcWork the same here: no taskbar); another handle is FALSE with
/// ERROR_INVALID_MONITOR_HANDLE (win32u get_monitor_info).
#[test]
fn ansi_device_name_and_bad_handle() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert_eq!(call(ctx, 72, true), (true, MONITORINFOF_PRIMARY));
    assert_eq!(ctx.memory.read_str(MI + 40).to_string(), r"\\.\DISPLAY1");
    let (w, h) = crate::user32::screen();
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(MI + 4),
        [0, 0, w, h, 0, 0, w, h]
    );
    assert_eq!(call(ctx, 104, false), (true, MONITORINFOF_PRIMARY));
    assert_eq!(ctx.memory.read::<u16>(MI + 40), u16::from(b'\\'));
    assert_eq!(ctx.memory.read::<u16>(MI + 48), u16::from(b'D'));

    ctx.memory.write::<u32>(MI, 40);
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!GetMonitorInfoA(ctx, 0x1234, MI));
    assert_eq!(crate::kernel32::last_error(), 1461);
}
