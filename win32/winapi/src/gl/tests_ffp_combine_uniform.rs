//! Rendered-pixel tests for FFP texture combine (including ARB vs EXT DOT3 scaling) and fog modes.

use super::super::exports::{self, TEST_SERIAL};

const GL_QUADS: u32 = 0x0007;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_FOG: u32 = 0x0B60;
const GL_FOG_MODE: u32 = 0x0B65;
const GL_FOG_DENSITY: u32 = 0x0B62;
const GL_FOG_START: u32 = 0x0B63;
const GL_FOG_END: u32 = 0x0B64;
const GL_FOG_COLOR: u32 = 0x0B66;
const GL_LINEAR: u32 = 0x2601;
const GL_EXP: u32 = 0x0800;
const GL_EXP2: u32 = 0x0801;
const GL_NEAREST: u32 = 0x2600;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_ENV: u32 = 0x2300;
const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
const GL_TEXTURE_ENV_COLOR: u32 = 0x2201;
const GL_COMBINE: u32 = 0x8570;
const GL_COMBINE_RGB: u32 = 0x8571;
const GL_COMBINE_ALPHA: u32 = 0x8572;
const GL_RGB_SCALE: u32 = 0x8573;
const GL_ALPHA_SCALE: u32 = 0x0D1C;
const GL_ADD_SIGNED: u32 = 0x8574;
const GL_INTERPOLATE: u32 = 0x8575;
const GL_SUBTRACT: u32 = 0x84E7;
const GL_REPLACE: u32 = 0x1E01;
const GL_MODULATE: u32 = 0x2100;
const GL_ADD: u32 = 0x0104;
const GL_CONSTANT: u32 = 0x8576;
const GL_PRIMARY_COLOR: u32 = 0x8577;
const GL_TEXTURE: u32 = 0x1702;
const GL_SRC0_RGB: u32 = 0x8580;
const GL_SRC1_RGB: u32 = 0x8581;
const GL_SRC2_RGB: u32 = 0x8582;
const GL_SRC0_ALPHA: u32 = 0x8588;
const GL_SRC1_ALPHA: u32 = 0x8589;
const GL_SRC2_ALPHA: u32 = 0x858A;
const GL_OPERAND0_RGB: u32 = 0x8590;
const GL_OPERAND1_RGB: u32 = 0x8591;
const GL_OPERAND2_RGB: u32 = 0x8592;
const GL_OPERAND0_ALPHA: u32 = 0x8598;
const GL_OPERAND1_ALPHA: u32 = 0x8599;
const GL_OPERAND2_ALPHA: u32 = 0x859A;
const GL_SRC_COLOR: u32 = 0x0300;
const GL_SRC_ALPHA: u32 = 0x0302;
const GL_DOT3_RGB_ARB: u32 = 0x86AE;
const GL_DOT3_RGBA_ARB: u32 = 0x86AF;
const GL_DOT3_RGB_EXT: u32 = 0x8740;
const GL_DOT3_RGBA_EXT: u32 = 0x8741;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_PROJECTION: u32 = 0x1701;
const GL_MODELVIEW: u32 = 0x1700;

fn upload_1x1(ctx: &mut runtime::Context, tex_id: u32, rgba: [u8; 4]) {
    const ADDR: u32 = 0x4000;
    for (i, b) in rgba.iter().enumerate() {
        ctx.memory.write::<u8>(ADDR + i as u32, *b);
    }
    exports::glBindTexture(ctx, GL_TEXTURE_2D, tex_id);
    exports::glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    exports::glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    exports::glTexImage2D(
        ctx,
        GL_TEXTURE_2D,
        0,
        GL_RGBA,
        1,
        1,
        0,
        GL_RGBA,
        GL_UNSIGNED_BYTE,
        ADDR,
    );
}

fn draw_quad_and_read(ctx: &mut runtime::Context, z: f32) -> [u8; 4] {
    const OUT: u32 = 0x5000;
    exports::glClearColor(ctx, 0.0, 0.0, 0.0, 0.0);
    exports::glClear(ctx, GL_COLOR_BUFFER_BIT);
    exports::glBegin(ctx, GL_QUADS);
    exports::glTexCoord2f(ctx, 0.5, 0.5);
    exports::glVertex3f(ctx, -1.0, -1.0, z);
    exports::glTexCoord2f(ctx, 0.5, 0.5);
    exports::glVertex3f(ctx, 1.0, -1.0, z);
    exports::glTexCoord2f(ctx, 0.5, 0.5);
    exports::glVertex3f(ctx, 1.0, 1.0, z);
    exports::glTexCoord2f(ctx, 0.5, 0.5);
    exports::glVertex3f(ctx, -1.0, 1.0, z);
    exports::glEnd(ctx);
    exports::glReadPixels(ctx, 16, 16, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, OUT);
    [
        ctx.memory.read::<u8>(OUT),
        ctx.memory.read::<u8>(OUT + 1),
        ctx.memory.read::<u8>(OUT + 2),
        ctx.memory.read::<u8>(OUT + 3),
    ]
}

fn write_f4(ctx: &mut runtime::Context, addr: u32, v: [f32; 4]) {
    for (i, x) in v.iter().enumerate() {
        ctx.memory.write::<f32>(addr + 4 * i as u32, *x);
    }
}

fn assert_near(got: [u8; 4], want: [u8; 4], tol: u8, label: &str) {
    for i in 0..4 {
        assert!(
            got[i].abs_diff(want[i]) <= tol,
            "{label}: channel {i} got {got:?}, want {want:?} (tol {tol})"
        );
    }
}

#[test]
fn dot3_arb_scales_and_ext_does_not() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(not(target_family = "wasm"))]
    if !crate::webgpu::native::available() {
        eprintln!("skipping dot3_arb_scales_and_ext_does_not: native GPU unavailable");
        return;
    }

    let mut ctx = crate::test_util::context_with(0x10_0000);
    exports::fresh();
    upload_1x1(&mut ctx, 1, [255, 255, 255, 255]);
    exports::glEnable(&mut ctx, GL_TEXTURE_2D);

    // GL_ARB_texture_env_dot3 vs GL_EXT_texture_env_dot3 (Mesa main/ff_fragment_shader.c:643):
    // arg0 = arg1 = (0.75, 0.5, 0.5) => 4 * dot(arg0 - 0.5, arg1 - 0.5) = 4 * 0.25^2 = 0.25.
    // With GL_RGB_SCALE = 2.0, GL_ALPHA_SCALE = 4.0, primary alpha = 0.125:
    //   DOT3_RGB_ARB  (0x86AE): RGB = 0.25 * 2 = 0.5  (128), A = 0.125 * 4 = 0.5 (128)
    //   DOT3_RGBA_ARB (0x86AF): RGB = 0.25 * 2 = 0.5  (128), A = 0.25  * 4 = 1.0 (255)
    //   DOT3_RGB_EXT  (0x8740): RGB = 0.25     = 0.25 (64),  A = 0.125 * 4 = 0.5 (128)
    //   DOT3_RGBA_EXT (0x8741): RGB = 0.25     = 0.25 (64),  A = 0.25      = 0.25 (64)
    const ENV_ADDR: u32 = 0x4100;
    write_f4(&mut ctx, ENV_ADDR, [0.75, 0.5, 0.5, 0.25]);
    exports::glTexEnvfv(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, ENV_ADDR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_COMBINE);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_RGB, GL_CONSTANT);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC1_RGB, GL_CONSTANT);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND0_RGB, GL_SRC_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND1_RGB, GL_SRC_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_ALPHA, GL_REPLACE);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_ALPHA, GL_PRIMARY_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND0_ALPHA, GL_SRC_ALPHA);
    exports::glTexEnvf(&mut ctx, GL_TEXTURE_ENV, GL_RGB_SCALE, 2.0);
    exports::glTexEnvf(&mut ctx, GL_TEXTURE_ENV, GL_ALPHA_SCALE, 4.0);
    exports::glColor4f(&mut ctx, 0.0, 0.0, 0.0, 0.125);

    for (mode, want, name) in [
        (GL_DOT3_RGB_ARB, [128, 128, 128, 128], "DOT3_RGB_ARB"),
        (GL_DOT3_RGBA_ARB, [128, 128, 128, 255], "DOT3_RGBA_ARB"),
        (GL_DOT3_RGB_EXT, [64, 64, 64, 128], "DOT3_RGB_EXT"),
        (GL_DOT3_RGBA_EXT, [64, 64, 64, 64], "DOT3_RGBA_EXT"),
    ] {
        exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_RGB, mode);
        let px = draw_quad_and_read(&mut ctx, 0.0);
        assert_near(px, want, 2, name);
    }
    assert_eq!(exports::glGetError(&mut ctx), 0);
}

#[test]
fn combine_modes_draw_spec_pixels() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(not(target_family = "wasm"))]
    if !crate::webgpu::native::available() {
        eprintln!("skipping combine_modes_draw_spec_pixels: native GPU unavailable");
        return;
    }

    let mut ctx = crate::test_util::context_with(0x10_0000);
    exports::fresh();
    // Ct = (0.8, 0.4, 0.2, 0.5), Cp = (0.5, 0.5, 0.25, 0.5), Cc = (0.25, 0.75, 0.5, 0.5).
    upload_1x1(&mut ctx, 1, [204, 102, 51, 128]);
    exports::glEnable(&mut ctx, GL_TEXTURE_2D);
    const ENV_ADDR: u32 = 0x4100;
    write_f4(&mut ctx, ENV_ADDR, [0.25, 0.75, 0.5, 0.5]);
    exports::glTexEnvfv(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, ENV_ADDR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_COMBINE);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_RGB, GL_TEXTURE);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC1_RGB, GL_PRIMARY_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC2_RGB, GL_CONSTANT);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND0_RGB, GL_SRC_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND1_RGB, GL_SRC_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND2_RGB, GL_SRC_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_ALPHA, GL_TEXTURE);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC1_ALPHA, GL_PRIMARY_COLOR);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC2_ALPHA, GL_CONSTANT);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND0_ALPHA, GL_SRC_ALPHA);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND1_ALPHA, GL_SRC_ALPHA);
    exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_OPERAND2_ALPHA, GL_SRC_ALPHA);
    exports::glColor4f(&mut ctx, 0.5, 0.5, 0.25, 0.5);

    // Expected values from OpenGL 1.3 spec Table 3.21.
    for (mode, want, name) in [
        (GL_REPLACE, [204, 102, 51, 128], "REPLACE"),
        (GL_MODULATE, [102, 51, 13, 64], "MODULATE"),
        (GL_ADD, [255, 230, 115, 255], "ADD"),
        (GL_ADD_SIGNED, [204, 102, 0, 128], "ADD_SIGNED"),
        (GL_INTERPOLATE, [147, 108, 57, 128], "INTERPOLATE"),
        (GL_SUBTRACT, [77, 0, 0, 0], "SUBTRACT"),
    ] {
        exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_RGB, mode);
        exports::glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_ALPHA, mode);
        let px = draw_quad_and_read(&mut ctx, 0.0);
        assert_near(px, want, 2, name);
    }
    assert_eq!(exports::glGetError(&mut ctx), 0);
}

#[test]
fn fog_modes_draw_spec_pixels() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(not(target_family = "wasm"))]
    if !crate::webgpu::native::available() {
        eprintln!("skipping fog_modes_draw_spec_pixels: native GPU unavailable");
        return;
    }

    let mut ctx = crate::test_util::context_with(0x10_0000);
    exports::fresh();
    exports::glMatrixMode(&mut ctx, GL_PROJECTION);
    exports::glLoadIdentity(&mut ctx);
    exports::glOrtho(&mut ctx, -1.0, 1.0, -1.0, 1.0, 0.5, 10.0);
    exports::glMatrixMode(&mut ctx, GL_MODELVIEW);
    exports::glLoadIdentity(&mut ctx);

    exports::glEnable(&mut ctx, GL_FOG);
    exports::fog_values(GL_FOG_COLOR, &[0.0, 0.0, 1.0, 1.0]);
    exports::fog_values(GL_FOG_START, &[1.0]);
    exports::fog_values(GL_FOG_END, &[5.0]);
    exports::fog_values(GL_FOG_DENSITY, &[0.25]);
    exports::glColor4f(&mut ctx, 1.0, 0.0, 0.0, 1.0);

    // Eye distance c = |-2.0| = 2.0 (OpenGL 1.1 spec 3.10):
    //   GL_LINEAR: f = (5 - 2) / (5 - 1) = 0.75              => (191, 0, 64, 255)
    //   GL_EXP:    f = exp(-0.25 * 2) = exp(-0.5) = 0.60653  => (155, 0, 100, 255)
    //   GL_EXP2:   f = exp(-(0.25 * 2)^2) = exp(-0.25) = 0.77880 => (199, 0, 56, 255)
    for (mode, want, name) in [
        (GL_LINEAR, [191, 0, 64, 255], "GL_LINEAR"),
        (GL_EXP, [155, 0, 100, 255], "GL_EXP"),
        (GL_EXP2, [199, 0, 56, 255], "GL_EXP2"),
    ] {
        exports::fog_values(GL_FOG_MODE, &[mode as f32]);
        let px = draw_quad_and_read(&mut ctx, -2.0);
        assert_near(px, want, 2, name);
    }
    assert_eq!(exports::glGetError(&mut ctx), 0);
}
