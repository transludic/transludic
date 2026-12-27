//! Tests for OpenGL 1.4 glMultiDrawArrays / glMultiDrawElements exports, atomic validation,
//! and actual drawing (K18, K24, K36; OpenGL 1.4 spec 2.8; Mesa `main/draw.c`).

use super::*;

struct CompatGuard;
impl Drop for CompatGuard {
    fn drop(&mut self) {
        crate::gl::make_current(false);
        crate::opengl32::list::reset();
    }
}

#[test]
fn multidraw_exported_validates_all_before_drawing_and_renders() {
    for name in [
        "glMultiDrawArrays",
        "glMultiDrawArraysEXT",
        "glMultiDrawElements",
        "glMultiDrawElementsEXT",
    ] {
        assert!(EXPORTS.contains(&name), "missing export {name}");
        assert!(
            EXPORTS.windows(2).all(|w| w[0] < w[1]),
            "EXPORTS must stay sorted"
        );
    }

    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    crate::opengl32::list::reset();
    let _guard = CompatGuard;

    const GL_TRIANGLES: u32 = 4;
    const GL_INVALID_ENUM: u32 = 0x0500;
    const GL_INVALID_VALUE: u32 = 0x0501;

    // Negative drawcount -> GL_INVALID_VALUE; invalid mode/type -> GL_INVALID_ENUM.
    glMultiDrawArrays(&mut ctx, GL_TRIANGLES, 0, 0, (-1i32) as u32);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), GL_INVALID_VALUE);
    glMultiDrawElements(&mut ctx, GL_TRIANGLES, 0, 0x1405, 0, (-1i32) as u32);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), GL_INVALID_VALUE);
    glMultiDrawArrays(&mut ctx, 99, 0, 0, 0);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), GL_INVALID_ENUM);
    glMultiDrawElements(&mut ctx, GL_TRIANGLES, 0, 0x9999, 0, 0);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), GL_INVALID_ENUM);

    // drawcount == 0 with valid mode/type is a no-op with no error.
    glMultiDrawArrays(&mut ctx, GL_TRIANGLES, 0, 0, 0);
    glMultiDrawElements(&mut ctx, GL_TRIANGLES, 0, 0x1405, 0, 0);
    assert_eq!(crate::opengl32::glGetError(&mut ctx), 0);

    #[cfg(not(target_family = "wasm"))]
    {
        if !crate::webgpu::native::available() {
            eprintln!("multidraw pixel checks skipped (no native WebGPU)");
            return;
        }

        const GL_UNSIGNED_SHORT: u32 = 0x1403;
        const GL_FLOAT: u32 = 0x1406;
        const GL_VERTEX_ARRAY: u32 = 0x8074;

        // Two triangles covering left half (verts 0..3) and right half (verts 3..6) of a 32x32 target.
        let vptr = 0x4000u32;
        let verts: [f32; 12] = [
            -1.0, -1.0, 0.0, -1.0, -1.0, 1.0, // left triangle (covers pixel (4, 4))
            0.0, -1.0, 1.0, -1.0, 1.0, 1.0, // right triangle (covers pixel (28, 4))
        ];
        for (i, &v) in verts.iter().enumerate() {
            ctx.memory.write::<f32>(vptr + 4 * i as u32, v);
        }
        let idx0 = 0x5000u32;
        let idx1 = 0x5010u32;
        for (i, &v) in [0u16, 1, 2].iter().enumerate() {
            ctx.memory.write::<u16>(idx0 + 2 * i as u32, v);
        }
        for (i, &v) in [3u16, 4, 5].iter().enumerate() {
            ctx.memory.write::<u16>(idx1 + 2 * i as u32, v);
        }

        crate::gl::exports::glViewport(&mut ctx, 0, 0, 32, 32);
        crate::gl::exports::glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
        crate::gl::exports::glVertexPointer(&mut ctx, 2, GL_FLOAT, 0, vptr);
        crate::gl::exports::glColor4f(&mut ctx, 0.0, 1.0, 0.0, 1.0);

        let read_px = |ctx: &mut Context, x: u32, y: u32| -> [u8; 4] {
            let out = 0x7000u32;
            crate::gl::exports::glReadPixels(ctx, x, y, 1, 1, 0x1908, 0x1401, out);
            [
                ctx.memory.read::<u8>(out),
                ctx.memory.read::<u8>(out + 1),
                ctx.memory.read::<u8>(out + 2),
                ctx.memory.read::<u8>(out + 3),
            ]
        };

        // 1. K18: counts = {3, -1, 3} MUST validate ALL counts BEFORE drawing -> ZERO pixels drawn!
        let firsts_bad = 0x6000u32;
        let counts_bad = 0x6020u32;
        for (i, (&f, &c)) in [0i32, 0, 3].iter().zip([3i32, -1, 3].iter()).enumerate() {
            ctx.memory.write::<i32>(firsts_bad + 4 * i as u32, f);
            ctx.memory.write::<i32>(counts_bad + 4 * i as u32, c);
        }
        crate::gl::exports::glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
        crate::gl::exports::glClear(&mut ctx, 0x4000);
        glMultiDrawArrays(&mut ctx, GL_TRIANGLES, firsts_bad, counts_bad, 3);
        assert_eq!(crate::opengl32::glGetError(&mut ctx), GL_INVALID_VALUE);
        assert_eq!(
            read_px(&mut ctx, 4, 4),
            [0, 0, 0, 255],
            "glMultiDrawArrays with counts={{3,-1,3}} must not draw earlier sub-draw"
        );
        assert_eq!(read_px(&mut ctx, 28, 4), [0, 0, 0, 255]);

        // Same atomic pre-validation for glMultiDrawElements with counts = {3, -1, 3}.
        let ptrs_bad = 0x6040u32;
        for (i, &p) in [idx0, idx0, idx1].iter().enumerate() {
            ctx.memory.write::<u32>(ptrs_bad + 4 * i as u32, p);
        }
        glMultiDrawElements(
            &mut ctx,
            GL_TRIANGLES,
            counts_bad,
            GL_UNSIGNED_SHORT,
            ptrs_bad,
            3,
        );
        assert_eq!(crate::opengl32::glGetError(&mut ctx), GL_INVALID_VALUE);
        assert_eq!(
            read_px(&mut ctx, 4, 4),
            [0, 0, 0, 255],
            "glMultiDrawElements with counts={{3,-1,3}} must not draw earlier sub-draw"
        );

        // 2. K36: valid glMultiDrawArrays draws BOTH triangles.
        let firsts_ok = 0x6100u32;
        let counts_ok = 0x6120u32;
        for (i, (&f, &c)) in [0i32, 3].iter().zip([3i32, 3].iter()).enumerate() {
            ctx.memory.write::<i32>(firsts_ok + 4 * i as u32, f);
            ctx.memory.write::<i32>(counts_ok + 4 * i as u32, c);
        }
        crate::gl::exports::glClear(&mut ctx, 0x4000);
        glMultiDrawArrays(&mut ctx, GL_TRIANGLES, firsts_ok, counts_ok, 2);
        assert_eq!(crate::opengl32::glGetError(&mut ctx), 0);
        assert_eq!(read_px(&mut ctx, 4, 4), [0, 255, 0, 255]);
        assert_eq!(read_px(&mut ctx, 28, 4), [0, 255, 0, 255]);

        // 3. Valid glMultiDrawElements draws BOTH triangles.
        let ptrs_ok = 0x6140u32;
        ctx.memory.write::<u32>(ptrs_ok, idx0);
        ctx.memory.write::<u32>(ptrs_ok + 4, idx1);
        crate::gl::exports::glColor4f(&mut ctx, 0.0, 0.0, 1.0, 1.0);
        crate::gl::exports::glClear(&mut ctx, 0x4000);
        glMultiDrawElements(
            &mut ctx,
            GL_TRIANGLES,
            counts_ok,
            GL_UNSIGNED_SHORT,
            ptrs_ok,
            2,
        );
        assert_eq!(crate::opengl32::glGetError(&mut ctx), 0);
        assert_eq!(read_px(&mut ctx, 4, 4), [0, 0, 255, 255]);
        assert_eq!(read_px(&mut ctx, 28, 4), [0, 0, 255, 255]);
    }
}
