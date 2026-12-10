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
            assert_eq!(IDirectDraw::SetDisplayMode(&mut ctx, 0, 800, 600, 16), DD_OK);
            assert_eq!(crate::user32::display_mode(), (800, 600, 16));
            assert_eq!(crate::user32::GetSystemMetrics(&mut ctx, 0), 800);
            assert_eq!(crate::user32::GetSystemMetrics(&mut ctx, 1), 600);
            // RestoreDisplayMode: the registry's mode again (Wine: wined3d_restore_display_modes).
            assert_eq!(IDirectDraw::RestoreDisplayMode(&mut ctx, 0), DD_OK);
            assert_eq!(crate::user32::display_mode(), crate::user32::registry_mode());
        },
    );
}
