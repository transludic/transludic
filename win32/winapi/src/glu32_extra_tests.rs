use super::*;

const GL_PROJECTION: u32 = 0x1701;
const GL_PROJECTION_MATRIX: u32 = 0x0BA7;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_RGBA: u32 = 0x1908;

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

const MODEL: u32 = 0x1_0000;
const PROJECTION: u32 = 0x1_0100;
const VIEWPORT: u32 = 0x1_0200;
const OBJECT: u32 = 0x1_0300;

/// gluUnProject of the point (75, 50, 0.5) of a 100x100 window (normalized (0.5, 0, 0)) through
/// a diagonal matrix.
fn unproject_diagonal(ctx: &mut Context, diagonal: [f64; 4]) -> Option<[f64; 3]> {
    let mut projection = [0.0; 16];
    let mut model = [0.0; 16];
    for (i, d) in diagonal.into_iter().enumerate() {
        projection[5 * i] = d;
        model[5 * i] = 1.0;
    }
    write_f64_slice(ctx, MODEL, &model);
    write_f64_slice(ctx, PROJECTION, &projection);
    ctx.memory.write::<[i32; 4]>(VIEWPORT, [0, 0, 100, 100]);
    let (x, y, z) = (OBJECT, OBJECT + 8, OBJECT + 16);
    let found = gluUnProject(ctx, 75.0, 50.0, 0.5, MODEL, PROJECTION, VIEWPORT, x, y, z);
    (found == 1).then(|| [x, y, z].map(|a| ctx.memory.read::<f64>(a)))
}

/// GLU 1.3 specification, gluUnProject: it fails when the matrix can't be inverted. Small
/// entries can be: the values are the arithmetic of the definition. (75 of 100 is 0.5 of the
/// range -1..1.)
#[test]
fn unproject_fails_only_for_a_singular_matrix() {
    let mut ctx = crate::test_util::context_of(0x4_0000);
    let near = |got: Option<[f64; 3]>, x: f64| {
        let [gx, gy, gz] = got.expect("invertible");
        assert!((gx / x - 1.0).abs() < 1e-9, "{gx}, expected {x}");
        assert_eq!([gy, gz], [0.0, 0.0]);
    };
    near(
        unproject_diagonal(&mut ctx, [1e-20, 1e-20, 1.0, 1.0]),
        0.5e20,
    );
    // The same matrix times 1e-30: the point doesn't change, for w is scaled as well.
    near(
        unproject_diagonal(&mut ctx, [1e-50, 1e-50, 1e-30, 1e-30]),
        0.5e20,
    );
    assert_eq!(unproject_diagonal(&mut ctx, [1.0, 0.0, 1.0, 1.0]), None);
    // Wine run gluimage.c: nor is a viewport without a width a failure.
    unproject_diagonal(&mut ctx, [1.0; 4]).unwrap();
    ctx.memory.write::<[i32; 4]>(VIEWPORT, [0, 0, 0, 100]);
    let (x, y, z) = (OBJECT, OBJECT + 8, OBJECT + 16);
    let found = gluUnProject(
        &mut ctx, 75.0, 50.0, 0.5, MODEL, PROJECTION, VIEWPORT, x, y, z,
    );
    assert_eq!(found, 1);
}

/// gluBuild2DMipmaps of a 4x4 image, or of another size, with a current GL context.
fn build_status(ctx: &mut Context, w: i32, h: i32, format: u32, ty: u32) -> i32 {
    const IMAGE: u32 = 0x4000;
    gluBuild2DMipmaps(ctx, GL_TEXTURE_2D, 4, w, h, format, ty, IMAGE)
}

/// The formats gluBuild2DMipmaps takes are those the Khronos man page lists; an unknown format
/// or type is GLU_INVALID_ENUM, also when the size is bad as well, and a packed type with another
/// format than its own GLU_INVALID_VALUE (Wine run gluimage.c).
#[test]
fn mipmap_formats_and_types() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::mipmap_formats_and_types"),
        || {
            const GL_UNSIGNED_BYTE_3_3_2: u32 = 0x8032;
            let _g = crate::gl::exports::TEST_SERIAL
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut ctx = crate::test_util::context_of(0x4_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0x2_0000);
            crate::gl::exports::fresh();
            crate::gl::make_current(true);

            // GL_COLOR_INDEX, GL_DEPTH_COMPONENT, GL_RED .. GL_LUMINANCE_ALPHA, GL_BGR, GL_BGRA.
            for format in [0x1900, 0x1902]
                .into_iter()
                .chain(0x1903..=0x190a)
                .chain([0x80e0, 0x80e1])
            {
                let status = build_status(ctx, 4, 4, format, GL_UNSIGNED_BYTE);
                assert_eq!(status, 0, "{format:#x}");
            }
            for (format, ty, error) in [
                (0xdead, GL_UNSIGNED_BYTE, GLU_INVALID_ENUM),
                (GL_RGBA, 0xdead, GLU_INVALID_ENUM),
                (0xdead, GL_UNSIGNED_BYTE_3_3_2, GLU_INVALID_ENUM),
                (GL_RGBA, GL_UNSIGNED_BYTE_3_3_2, GLU_INVALID_VALUE),
                (0x80e0, GL_UNSIGNED_BYTE_3_3_2, GLU_INVALID_VALUE), // GL_BGR
                (0x1902, GL_UNSIGNED_BYTE_3_3_2, GLU_INVALID_VALUE), // GL_DEPTH_COMPONENT
                (0x1900, 0x8367, GLU_INVALID_VALUE), // GL_COLOR_INDEX of 8_8_8_8_REV
            ] {
                for h in [4, 0, -1] {
                    let status = build_status(ctx, 4, h, format, ty);
                    assert_eq!(status, error, "{format:#x}/{ty:#x} 4x{h}");
                }
            }
            let status = build_status(ctx, 4, -1, GL_RGBA, GL_UNSIGNED_BYTE);
            assert_eq!(status, GLU_INVALID_VALUE);
            crate::gl::make_current(false);
        },
    );
}
