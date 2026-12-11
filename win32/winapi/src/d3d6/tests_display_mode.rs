//! The d3d6 DirectDraw's SetDisplayMode sets user32's display mode (ddmode step 5), as Wine's
//! ddraw7_SetDisplayMode changes the adapter's mode (wined3d_output_set_display_mode): the Dark
//! Engine's 800x600x16 is what EnumDisplaySettings(CURRENT) and GetSystemMetrics then report.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn set_display_mode_sets_user32s() {
    in_own_process(
        concat!(module_path!(), "::set_display_mode_sets_user32s"),
        || {
            let mut ctx = context();
            crate::user32::create_host_window("t", 640, 480);
            assert_eq!(
                IDirectDraw::SetDisplayMode(&mut ctx, 0, 800, 600, 16),
                DD_OK
            );
            assert_eq!(crate::user32::display_mode(), (800, 600, 16));
            assert_eq!(crate::user32::GetSystemMetrics(&mut ctx, 0), 800);
            assert_eq!(crate::user32::GetSystemMetrics(&mut ctx, 1), 600);
            // RestoreDisplayMode: the registry's mode again (Wine: wined3d_restore_display_modes).
            assert_eq!(IDirectDraw::RestoreDisplayMode(&mut ctx, 0), DD_OK);
            assert_eq!(
                crate::user32::display_mode(),
                crate::user32::registry_mode()
            );
        },
    );
}

/// Wine's ddraw1.c test_coop_level_mode_set_multi: releasing the only DirectDraw object puts
/// the registry's mode back (ddraw_destroy -> RestoreDisplayMode); while another interface of it
/// is still held, the mode stays.
#[test]
fn last_release_restores_the_registry_mode() {
    in_own_process(
        concat!(module_path!(), "::last_release_restores_the_registry_mode"),
        || {
            let mut ctx = context();
            crate::user32::create_host_window("t", 640, 480);
            let (dd1, dd4) = (0x3000, 0x3010);
            {
                let mut st = lock();
                st.ddraw1 = dd1;
                st.ddraw4 = dd4;
                st.refs.insert(dd1, 1);
                st.refs.insert(dd4, 1);
            }
            assert_eq!(
                IDirectDraw::SetDisplayMode(&mut ctx, dd1, 800, 600, 16),
                DD_OK
            );
            assert_eq!(IDirectDraw::Release(&mut ctx, dd1), 0);
            assert_eq!(
                crate::user32::display_mode(),
                (800, 600, 16),
                "IDirectDraw4 still held"
            );
            assert_eq!(IDirectDraw4::Release(&mut ctx, dd4), 0);
            assert_eq!(
                crate::user32::display_mode(),
                crate::user32::registry_mode()
            );
            assert_eq!(
                crate::user32::GetSystemMetrics(&mut ctx, 0) as u32,
                crate::user32::registry_mode().0
            );
        },
    );
}

/// A zero width or height is DD_OK doing nothing (Wine: dlls/ddraw/ddraw.c ddraw7_SetDisplayMode,
/// "Need for Speed Porsche Unleashed expects DD_OK here"): user32's mode and SM_CXSCREEN stay.
#[test]
fn zero_size_mode_is_ok_and_does_nothing() {
    in_own_process(
        concat!(module_path!(), "::zero_size_mode_is_ok_and_does_nothing"),
        || {
            let mut ctx = context();
            crate::user32::create_host_window("t", 640, 480);
            let before = crate::user32::display_mode();
            assert_eq!(IDirectDraw::SetDisplayMode(&mut ctx, 0, 0, 0, 16), DD_OK);
            assert_eq!(IDirectDraw::SetDisplayMode(&mut ctx, 0, 0, 600, 16), DD_OK);
            assert_eq!(crate::user32::display_mode(), before);
            assert_eq!(lock().mode, None);
            assert_eq!(
                crate::user32::GetSystemMetrics(&mut ctx, 0) as u32,
                before.0
            );
        },
    );
}
