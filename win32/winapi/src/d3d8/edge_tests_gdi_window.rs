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
            let window = crate::user32::state().window.borrow().clone().unwrap();
            let (_, dev) = device(&mut ctx);
            assert!(window.borrow().gdi_hidden(false));
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 0);
            assert!(!window.borrow().gdi_hidden(false));
        },
    );
}
