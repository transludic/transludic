//! A d3d8 device (d3d9's, made through d3d8::create_device) keeps the host window's GDI pixels
//! off its frames while it lives and lets them show again once released (issue 1143; d3d9's
//! edge_tests_gdi_window).

use super::edge_tests::{device, setup};
use super::*;
use crate::test_util::in_own_process;

#[test]
fn d3d8_device_window_keeps_gdi_pixels_off() {
    in_own_process(
        concat!(module_path!(), "::d3d8_device_window_keeps_gdi_pixels_off"),
        || {
            let mut ctx = setup();
            crate::user32::create_host_window("t", 16, 16);
            let gdi_hidden = || {
                let st = crate::user32::lock();
                st.window
                    .as_ref()
                    .unwrap()
                    .gdi_hidden_in(&st.devices_3d, &st.windows)
            };
            let (_, dev) = device(&mut ctx);
            assert!(gdi_hidden());
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 0);
            assert!(!gdi_hidden());
        },
    );
}
