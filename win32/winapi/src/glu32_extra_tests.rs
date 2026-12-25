use super::*;

const GL_PROJECTION: u32 = 0x1701;
const GL_PROJECTION_MATRIX: u32 = 0x0BA7;
const GL_TEXTURE_2D: u32 = 0x0DE1;

fn write_f64_slice(ctx: &mut Context, addr: u32, vals: &[f64]) {
    let mut bytes = Vec::with_capacity(vals.len() * 8);
    for &v in vals {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    crate::guest::write_bytes(&mut ctx.memory, addr, &bytes);
}

#[test]
fn glu_project_unproject_roundtrip_and_singular_rejection() {
    let mut ctx = crate::test_util::context_of(0x4_0000);
    let model_addr = 0x1_0000;
    let proj_addr = 0x1_0100;
    let view_addr = 0x1_0200;
    let wx = 0x1_0300;
    let wy = 0x1_0308;
    let wz = 0x1_0310;
    let ox = 0x1_0320;
    let oy = 0x1_0328;
    let oz = 0x1_0330;

    // Simple camera translation (0, 0, -5) and 90-deg perspective projection.
    let mut model = [0.0f64; 16];
    model[0] = 1.0;
    model[5] = 1.0;
    model[10] = 1.0;
    model[14] = -5.0;
    model[15] = 1.0;
    let proj = perspective_matrix(90.0, 2.0, 1.0, 101.0).unwrap();
    let view: [i32; 4] = [0, 0, 800, 400];

    write_f64_slice(&mut ctx, model_addr, &model);
    write_f64_slice(&mut ctx, proj_addr, &proj);
    crate::guest::write_bytes(
        &mut ctx.memory,
        view_addr,
        &view
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    );

    // Project (1.5, -0.75, 0.25) -> window coordinates -> unproject back.
    assert_eq!(
        gluProject(
            &mut ctx, 1.5, -0.75, 0.25, model_addr, proj_addr, view_addr, wx, wy, wz
        ),
        1
    );
    let sx = ctx.memory.read::<f64>(wx);
    let sy = ctx.memory.read::<f64>(wy);
    let sz = ctx.memory.read::<f64>(wz);
    assert!(sx > 400.0 && sx < 800.0, "sx={sx}");
    assert!(sy > 0.0 && sy < 200.0, "sy={sy}");
    assert!(sz > 0.0 && sz < 1.0, "sz={sz}");

    assert_eq!(
        gluUnProject(
            &mut ctx, sx, sy, sz, model_addr, proj_addr, view_addr, ox, oy, oz
        ),
        1
    );
    assert!((ctx.memory.read::<f64>(ox) - 1.5).abs() < 1e-9);
    assert!((ctx.memory.read::<f64>(oy) - (-0.75)).abs() < 1e-9);
    assert!((ctx.memory.read::<f64>(oz) - 0.25).abs() < 1e-9);

    // Singular projection matrix fails gluUnProject cleanly.
    write_f64_slice(&mut ctx, proj_addr, &[0.0f64; 16]);
    assert_eq!(
        gluUnProject(
            &mut ctx, sx, sy, sz, model_addr, proj_addr, view_addr, ox, oy, oz
        ),
        0
    );
}

#[test]
fn glu_ortho2d_quadric_setters_error_string_and_mipmaps() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::glu_ortho2d_quadric_setters_error_string_and_mipmaps"
        ),
        || {
            let _g = crate::gl::exports::TEST_SERIAL
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut ctx = crate::test_util::context_of(0x4_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0x2_0000);
            crate::gl::exports::fresh();
            crate::gl::make_current(true);
            struct Off;
            impl Drop for Off {
                fn drop(&mut self) {
                    crate::gl::make_current(false);
                }
            }
            let _off = Off;

            // gluOrtho2D updates projection matrix.
            crate::opengl32::glMatrixMode(&mut ctx, GL_PROJECTION);
            crate::opengl32::glLoadIdentity(&mut ctx);
            gluOrtho2D(&mut ctx, 0.0, 640.0, 0.0, 480.0);
            let addr = 0x3000;
            crate::opengl32::glGetFloatv(&mut ctx, GL_PROJECTION_MATRIX, addr);
            let m0 = ctx.memory.read::<f32>(addr);
            let m5 = ctx.memory.read::<f32>(addr + 20);
            assert!((m0 - (2.0 / 640.0)).abs() < 1e-5, "m0={m0}");
            assert!((m5 - (2.0 / 480.0)).abs() < 1e-5, "m5={m5}");

            // Quadric setters + sphere drawing in wireframe/textured/inside modes.
            let q = gluNewQuadric(&mut ctx);
            gluQuadricDrawStyle(&mut ctx, q, GLU_LINE);
            gluQuadricNormals(&mut ctx, q, GLU_FLAT);
            gluQuadricTexture(&mut ctx, q, 1);
            gluQuadricOrientation(&mut ctx, q, GLU_INSIDE);
            gluSphere(&mut ctx, q, 1.0, 6, 4);
            gluQuadricDrawStyle(&mut ctx, q, GLU_FILL);
            gluSphere(&mut ctx, q, 1.0, 6, 4);
            assert_eq!(crate::opengl32::glGetError(&mut ctx), 0);
            gluDeleteQuadric(&mut ctx, q);

            // gluErrorString returns known strings and NULL for unknown codes.
            let ok_ptr = gluErrorString(&mut ctx, 0);
            assert_ne!(ok_ptr, 0);
            assert_eq!(ctx.memory.read_str(ok_ptr), "no error");
            let iv_ptr = gluErrorString(&mut ctx, 0x0501);
            assert_eq!(ctx.memory.read_str(iv_ptr), "invalid value");
            assert_eq!(gluErrorString(&mut ctx, 0x9999), 0);

            // gluBuild2DMipmaps builds levels 0..=2 for a 4x4 RGBA image.
            let pixels = vec![128u8; 4 * 4 * 4];
            let pix_addr = 0x4000;
            crate::guest::write_bytes(&mut ctx.memory, pix_addr, &pixels);
            assert_eq!(
                gluBuild2DMipmaps(
                    &mut ctx,
                    GL_TEXTURE_2D,
                    GL_RGBA as i32,
                    4,
                    4,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pix_addr,
                ),
                0
            );
            assert_eq!(
                gluBuild2DMipmaps(
                    &mut ctx,
                    GL_TEXTURE_2D,
                    GL_RGBA as i32,
                    0,
                    4,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pix_addr,
                ),
                GLU_INVALID_VALUE
            );
            assert_eq!(
                gluBuild2DMipmaps(
                    &mut ctx,
                    GL_TEXTURE_2D,
                    GL_RGBA as i32,
                    4,
                    4,
                    0xdead,
                    GL_UNSIGNED_BYTE,
                    pix_addr,
                ),
                GLU_INVALID_ENUM
            );
        },
    );
}
