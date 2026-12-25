//! Tests for glRasterPos*, glPixelZoom, and glDrawPixels on the compatibility front (A4-04).

use super::*;

struct CompatGuard;
impl Drop for CompatGuard {
    fn drop(&mut self) {
        crate::gl::make_current(false);
        crate::opengl32::list::reset();
    }
}

#[test]
fn raster_pos_zoom_and_draw_pixels_state_on_compat() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    fresh();
    crate::gl::make_current(true);
    crate::opengl32::list::reset();
    let _guard = CompatGuard;

    const GL_CURRENT_RASTER_POSITION: u32 = 0x0B07;
    const GL_CURRENT_RASTER_POSITION_VALID: u32 = 0x0B08;
    const GL_ZOOM_X: u32 = 0x0D16;
    const GL_ZOOM_Y: u32 = 0x0D17;
    const BUF: u32 = 0x4000;

    // Default raster pos is (0, 0, 0, 1) and valid; glRasterPos2f(0, 0) maps to center of 64x64.
    crate::opengl32::glRasterPos2f(&mut ctx, 0.0, 0.0);
    assert_eq!(
        with(|f| get(f, GL_CURRENT_RASTER_POSITION_VALID)).flatten(),
        Some(vec![1.0])
    );
    assert_eq!(
        with(|f| get(f, GL_CURRENT_RASTER_POSITION)).flatten(),
        Some(vec![32.0, 32.0, 0.5, 1.0])
    );

    // Out-of-frustum raster pos marks valid = false.
    crate::opengl32::glRasterPos2f(&mut ctx, 2.0, 0.0);
    assert_eq!(
        with(|f| get(f, GL_CURRENT_RASTER_POSITION_VALID)).flatten(),
        Some(vec![0.0])
    );

    // glPixelZoom updates ZOOM_X/ZOOM_Y.
    crate::opengl32::glPixelZoom(&mut ctx, 2.0, -1.5);
    assert_eq!(with(|f| get(f, GL_ZOOM_X)).flatten(), Some(vec![2.0]));
    assert_eq!(with(|f| get(f, GL_ZOOM_Y)).flatten(), Some(vec![-1.5]));

    // glDrawPixels with valid raster pos submits a draw without error.
    crate::opengl32::glPixelZoom(&mut ctx, 1.0, 1.0);
    crate::opengl32::glRasterPos2f(&mut ctx, 0.0, 0.0);
    for i in 0..4u32 {
        ctx.memory.write::<u8>(BUF + i * 4, 255);
        ctx.memory.write::<u8>(BUF + i * 4 + 1, 0);
        ctx.memory.write::<u8>(BUF + i * 4 + 2, 128);
        ctx.memory.write::<u8>(BUF + i * 4 + 3, 255);
    }
    let before = with(|f| f.draws).unwrap_or(0);
    crate::opengl32::glDrawPixels(&mut ctx, 2, 2, 0x1908, 0x1401, BUF);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), 0);
    assert_eq!(with(|f| f.draws).unwrap_or(0), before + 1);

    // Negative size sets GL_INVALID_VALUE.
    crate::opengl32::glDrawPixels(&mut ctx, -1, 2, 0x1908, 0x1401, BUF);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), 0x0501);
}
