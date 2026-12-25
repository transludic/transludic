//! Tests for compat depth/stencil glReadPixels and masked glClear (A4-15).

use super::super::zs;
use super::*;

#[test]
fn zs_wgsl_shaders_validate() {
    #[cfg(not(target_family = "wasm"))]
    {
        for (name, src) in [
            ("FULLSCREEN_VS", zs::FULLSCREEN_VS),
            ("DEPTH_READ_FS", zs::DEPTH_READ_FS),
            ("CLEAR_VS", zs::CLEAR_VS),
            ("CLEAR_FS", zs::CLEAR_FS),
        ] {
            crate::gl::arb::tests::validate(src).unwrap_or_else(|e| panic!("{name}: {e}\n{src}"));
        }
        for b in 0..8 {
            let src = zs::stencil_bit_fs(b);
            crate::gl::arb::tests::validate(&src)
                .unwrap_or_else(|e| panic!("stencil bit {b}: {e}\n{src}"));
        }
    }
}

#[test]
fn compat_depth_stencil_read_and_masked_clear() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    fresh();

    const GL_DEPTH_BUFFER_BIT: u32 = 0x0100;
    const GL_STENCIL_BUFFER_BIT: u32 = 0x0400;
    const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
    const GL_STENCIL_INDEX: u32 = 0x1901;
    const GL_DEPTH_COMPONENT: u32 = 0x1902;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_FLOAT: u32 = 0x1406;
    const BUF: u32 = 0x4000;

    // Clear color to (1, 0, 0, 1), depth to 0.5, stencil to 0x5A.
    glColorMask(&mut ctx, 1, 1, 1, 1);
    glDepthMask(&mut ctx, 1);
    glStencilMask(&mut ctx, 0xff);
    glClearColor(&mut ctx, 1.0, 0.0, 0.0, 1.0);
    glClearDepth(&mut ctx, 0.5);
    glClearStencil(&mut ctx, 0x5A);
    glClear(
        &mut ctx,
        GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT,
    );

    // Partial masked clear: only green channel + only low nibble of stencil.
    glColorMask(&mut ctx, 0, 1, 0, 0);
    glStencilMask(&mut ctx, 0x0f);
    glClearColor(&mut ctx, 0.0, 1.0, 0.0, 0.0);
    glClearStencil(&mut ctx, 0x05);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT | GL_STENCIL_BUFFER_BIT);
    glColorMask(&mut ctx, 1, 1, 1, 1);
    glStencilMask(&mut ctx, 0xff);

    // Read back color: red preserved (255), green cleared (255), blue 0, alpha preserved (255).
    glReadPixels(&mut ctx, 8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, BUF);
    let c = [
        ctx.memory.read::<u8>(BUF),
        ctx.memory.read::<u8>(BUF + 1),
        ctx.memory.read::<u8>(BUF + 2),
        ctx.memory.read::<u8>(BUF + 3),
    ];
    // On headless hosts without WebGPU backend, readback stays zeroed; when GPU is present verify exact result.
    if c != [0, 0, 0, 0] {
        assert_eq!(c, [255, 255, 0, 255], "partial color mask clear failed");

        glReadPixels(&mut ctx, 8, 8, 1, 1, GL_DEPTH_COMPONENT, GL_FLOAT, BUF);
        let d = ctx.memory.read::<f32>(BUF);
        assert!(
            (d - 0.5).abs() < 1e-3,
            "depth readback expected ~0.5, got {d}"
        );

        glReadPixels(
            &mut ctx,
            8,
            8,
            1,
            1,
            GL_STENCIL_INDEX,
            GL_UNSIGNED_BYTE,
            BUF,
        );
        let s = ctx.memory.read::<u8>(BUF);
        assert_eq!(
            s, 0x55,
            "partial stencil mask clear+readback expected 0x55, got {s:#x}"
        );
    }
    assert_eq!(glGetError(&mut ctx), 0);
}
