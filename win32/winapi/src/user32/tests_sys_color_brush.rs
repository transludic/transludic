//! GetSysColorBrush (issue 1019). Expected values from Wine's dlls/user32/tests/sysparams.c
//! test_GetSysColorBrush (-1 and COLOR_MENUBAR + 1 are NULL, the last error untouched), and
//! dlls/win32u/sysparams.c get_sys_color_brush (one brush per color, a system object that
//! DeleteObject keeps).

use super::*;

const COLOR_WINDOW: i32 = 5;
const COLOR_MENUBAR: i32 = 30;

#[test]
fn sys_color_brush_once_per_color() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::sys_color_brush_once_per_color"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(GetSysColorBrush(ctx, -1), 0);
            assert_eq!(crate::kernel32::last_error(), 0xdead_beef);
            assert_ne!(GetSysColorBrush(ctx, COLOR_MENUBAR), 0);
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(GetSysColorBrush(ctx, COLOR_MENUBAR + 1), 0);
            assert_eq!(crate::kernel32::last_error(), 0xdead_beef);

            let brush = GetSysColorBrush(ctx, COLOR_WINDOW);
            assert_ne!(brush, 0);
            let n = crate::gdi32::lock().objects.iter().count();
            for _ in 0..10 {
                assert_eq!(GetSysColorBrush(ctx, COLOR_WINDOW), brush);
            }
            assert_eq!(crate::gdi32::lock().objects.iter().count(), n);
            // A system object: DeleteObject keeps it.
            assert!(crate::gdi32::DeleteObject(ctx, HANDLE::from_raw(brush)));
            assert!(
                crate::gdi32::lock()
                    .objects
                    .get(HANDLE::from_raw(brush))
                    .is_some()
            );
        },
    );
}
