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

    // K5: even when room() triggers a submit during glDrawPixels, the scratch texture must stay
    // marked in used_tex afterwards so a back-to-back glDrawPixels submits before overwriting it.
    with(|f| {
        f.core
            .scratch
            .resize(crate::webgpu::neutral::SCRATCH_BYTES as usize - 1024, 0);
    });
    crate::opengl32::glDrawPixels(&mut ctx, 2, 2, 0x1908, 0x1401, BUF);
    let marked = with(|f| {
        f.pixels_tex
            .is_some_and(|(_, _, tex, _)| f.core.used_tex.contains(&tex))
    })
    .unwrap_or(false);
    assert!(
        marked,
        "draw_pixels scratch texture must remain marked in used_tex after room() submits"
    );

    // K26: glDrawPixels with fog or texturing enabled registers a faked! divergence.
    let faked_count = || {
        crate::faked::snapshot()
            .into_iter()
            .find(|(_, area, what, _)| {
                *area == "gl" && what.contains("glDrawPixels with texturing or fog on")
            })
            .map_or(0, |(_, _, _, n)| n)
    };
    let before = faked_count();
    glEnable(&mut ctx, 0x0B60); // GL_FOG
    crate::opengl32::glDrawPixels(&mut ctx, 2, 2, 0x1908, 0x1401, BUF);
    assert!(
        faked_count() > before,
        "glDrawPixels with fog enabled must register faked!"
    );
    glDisable(&mut ctx, 0x0B60);
}

#[test]
fn short_vbo_falls_back_to_copying_path() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    fresh();

    const GL_ARRAY_BUFFER: u32 = 0x8892;
    const GL_STATIC_DRAW: u32 = 0x88E4;
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const BUF: u32 = 0x5000;

    // K4: VBO holds only 2 vec2f vertices (16 bytes), but draw references 3 vertices (needs 24).
    // Must fall back to the copying path instead of binding the undersized GPU VBO directly.
    for i in 0..4u32 {
        ctx.memory.write::<f32>(BUF + i * 4, 0.0);
    }
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 7);
    glBufferDataARB(&mut ctx, GL_ARRAY_BUFFER, 16, BUF, GL_STATIC_DRAW);
    glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 0, 0);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    let used_direct_gpu = with(|f| !f.core.drawn.is_empty()).unwrap_or(true);
    assert!(
        !used_direct_gpu,
        "undersized VBO must not take the direct GPU vertex buffer path"
    );
    assert_eq!(glGetError(&mut ctx), 0);
}
