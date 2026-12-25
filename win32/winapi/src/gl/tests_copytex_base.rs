//! Tests for glCopyTexImage2D base-format swizzle and legacy 1..=4 validation (A4-04).

use super::*;

#[test]
fn copyteximage_rejects_1_to_4_and_swizzles_base_format() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    fresh();

    // GL 1.1 spec 3.8.2: internalformat 1..=4 is GL_INVALID_ENUM for glCopyTexImage2D.
    for fmt in 1..=4u32 {
        glCopyTexImage2D(&mut ctx, e::TEXTURE_2D, 0, fmt, 0, 0, 4, 4, 0);
        assert_eq!(glGetError(&mut ctx), 0x0500, "internalformat {fmt}");
    }

    #[cfg(not(target_family = "wasm"))]
    {
        if !crate::webgpu::native::available() {
            eprintln!("skipping copyteximage pixel check: native GPU unavailable");
            return;
        }

        const GL_QUADS: u32 = 0x0007;
        const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
        const GL_NEAREST: u32 = 0x2600;
        const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
        const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
        const GL_TEXTURE_ENV: u32 = 0x2300;
        const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
        const GL_COMBINE: u32 = 0x8570;
        const GL_COMBINE_RGB: u32 = 0x8571;
        const GL_COMBINE_ALPHA: u32 = 0x8572;
        const GL_REPLACE: u32 = 0x1E01;
        const GL_TEXTURE: u32 = 0x1702;
        const GL_SRC0_RGB: u32 = 0x8580;
        const GL_SRC0_ALPHA: u32 = 0x8588;
        const GL_OPERAND0_RGB: u32 = 0x8590;
        const GL_OPERAND0_ALPHA: u32 = 0x8598;
        const GL_SRC_COLOR: u32 = 0x0300;
        const GL_SRC_ALPHA: u32 = 0x0302;
        const GL_ALPHA: u32 = 0x1906;
        const GL_LUMINANCE: u32 = 0x1909;
        const GL_INTENSITY: u32 = 0x8049;
        const GL_RGBA: u32 = 0x1908;
        const GL_UNSIGNED_BYTE: u32 = 0x1401;
        const OUT: u32 = 0x5000;

        // GL 1.1 Table 3.15 + GL 1.3 texture combine swizzles for copied base formats from
        // framebuffer color (0.8, 0.4, 0.2, 0.6) -> [204, 102, 51, 153]:
        //   GL_INTENSITY: (R, R, R, R)   -> [204, 204, 204, 204]
        //   GL_LUMINANCE: (R, R, R, 1.0) -> [204, 204, 204, 255]
        //   GL_ALPHA:     (0, 0, 0, A)   -> [0,   0,   0,   153]
        for (idx, (fmt, want, name)) in [
            (GL_INTENSITY, [204u8, 204, 204, 204], "GL_INTENSITY"),
            (GL_LUMINANCE, [204u8, 204, 204, 255], "GL_LUMINANCE"),
            (GL_ALPHA, [0u8, 0, 0, 153], "GL_ALPHA"),
        ]
        .into_iter()
        .enumerate()
        {
            glDisable(&mut ctx, e::TEXTURE_2D);
            glClearColor(&mut ctx, 0.8, 0.4, 0.2, 0.6);
            glClear(&mut ctx, GL_COLOR_BUFFER_BIT);

            glBindTexture(&mut ctx, e::TEXTURE_2D, 10 + idx as u32);
            glTexParameteri(&mut ctx, e::TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(&mut ctx, e::TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glCopyTexImage2D(&mut ctx, e::TEXTURE_2D, 0, fmt, 0, 0, 16, 16, 0);

            // Clear framebuffer and draw textured quad reading raw swizzled texture via COMBINE REPLACE.
            glClearColor(&mut ctx, 0.0, 0.0, 0.0, 0.0);
            glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
            glEnable(&mut ctx, e::TEXTURE_2D);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_COMBINE);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_RGB, GL_REPLACE);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_ALPHA, GL_REPLACE);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_RGB, GL_TEXTURE);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_ALPHA, GL_TEXTURE);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND0_RGB, GL_SRC_COLOR);
            glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND0_ALPHA, GL_SRC_ALPHA);
            glColor4f(&mut ctx, 0.1, 0.9, 0.3, 0.7);

            glBegin(&mut ctx, GL_QUADS);
            glTexCoord2f(&mut ctx, 0.5, 0.5);
            glVertex2f(&mut ctx, -1.0, -1.0);
            glTexCoord2f(&mut ctx, 0.5, 0.5);
            glVertex2f(&mut ctx, 1.0, -1.0);
            glTexCoord2f(&mut ctx, 0.5, 0.5);
            glVertex2f(&mut ctx, 1.0, 1.0);
            glTexCoord2f(&mut ctx, 0.5, 0.5);
            glVertex2f(&mut ctx, -1.0, 1.0);
            glEnd(&mut ctx);

            glReadPixels(&mut ctx, 16, 16, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, OUT);
            let got = [
                ctx.memory.read::<u8>(OUT),
                ctx.memory.read::<u8>(OUT + 1),
                ctx.memory.read::<u8>(OUT + 2),
                ctx.memory.read::<u8>(OUT + 3),
            ];
            for i in 0..4 {
                assert!(
                    got[i].abs_diff(want[i]) <= 2,
                    "{name}: channel {i} got {got:?}, want {want:?}"
                );
            }
        }
    }
    assert_eq!(glGetError(&mut ctx), 0);
}
