//! Tests for glShadeModel(GL_FLAT / GL_SMOOTH) on the compatibility front (K3).

use super::super::draw::topology;
use super::*;

#[test]
fn shade_model_state_and_errors() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    fresh();

    const GL_FLAT: u32 = 0x1D00;
    const GL_SMOOTH: u32 = 0x1D01;
    const GL_SHADE_MODEL: u32 = 0x0B54;

    assert_eq!(
        with(|f| get(f, GL_SHADE_MODEL)).flatten(),
        Some(vec![GL_SMOOTH as f32])
    );
    glShadeModel(&mut ctx, GL_FLAT);
    assert_eq!(glGetError(&mut ctx), 0);
    assert_eq!(
        with(|f| get(f, GL_SHADE_MODEL)).flatten(),
        Some(vec![GL_FLAT as f32])
    );
    glShadeModel(&mut ctx, 0x9999);
    assert_eq!(glGetError(&mut ctx), 0x0500); // GL_INVALID_ENUM
    assert_eq!(
        with(|f| get(f, GL_SHADE_MODEL)).flatten(),
        Some(vec![GL_FLAT as f32])
    );
}

#[test]
fn topology_flat_puts_gl_provoking_vertex_first_and_keeps_winding() {
    // GL 1.1 spec Table 2.9 provoking vertex placed first for WebGPU @interpolate(flat).
    assert_eq!(topology(e::TRIANGLES, 3, true), (3, Some(vec![2, 0, 1])));
    assert_eq!(
        topology(e::TRIANGLE_STRIP, 4, true),
        (3, Some(vec![2, 0, 1, 3, 2, 1]))
    );
    assert_eq!(
        topology(e::TRIANGLE_FAN, 4, true),
        (3, Some(vec![2, 0, 1, 3, 0, 2]))
    );
    assert_eq!(
        topology(e::QUADS, 4, true),
        (3, Some(vec![3, 0, 1, 3, 1, 2]))
    );
    assert_eq!(
        topology(e::QUAD_STRIP, 4, true),
        (3, Some(vec![3, 0, 1, 3, 2, 0]))
    );
    assert_eq!(
        topology(e::POLYGON, 4, true),
        (3, Some(vec![0, 1, 2, 0, 2, 3]))
    );
    assert_eq!(topology(e::LINES, 2, true), (1, Some(vec![1, 0])));
    assert_eq!(
        topology(e::LINE_STRIP, 3, true),
        (1, Some(vec![1, 0, 2, 1]))
    );
    assert_eq!(
        topology(e::LINE_LOOP, 3, true),
        (1, Some(vec![1, 0, 2, 1, 0, 2]))
    );
    assert_eq!(topology(e::POINTS, 3, true), (0, None));

    // WGSL flat shaders validate under naga and mark only c0 flat.
    #[cfg(not(target_family = "wasm"))]
    {
        let vs = super::super::ffp::vertex(&super::super::ffp::VsKey {
            flat: true,
            ..Default::default()
        });
        let fs = super::super::ffp::fragment(&super::super::ffp::PsKey {
            flat: true,
            ..Default::default()
        });
        crate::gl::arb::tests::validate(&vs).unwrap_or_else(|e| panic!("{e}\n{vs}"));
        crate::gl::arb::tests::validate(&fs).unwrap_or_else(|e| panic!("{e}\n{fs}"));
        assert!(vs.contains("@location(0) @interpolate(flat) c0: vec4f,"));
        assert!(fs.contains("@location(0) @interpolate(flat) c0: vec4f,"));
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn flat_shading_renders_provoking_vertex_vbo_and_over_4mib_mesh() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::webgpu::native::available() {
        eprintln!("skipping flat_shading pixel test: native GPU unavailable");
        return;
    }

    // 16 MiB guest memory so we can allocate a >4 MiB flat-shaded client-array mesh.
    let mut ctx = crate::test_util::context_with(0x100_0000);
    fresh();

    const GL_FLAT: u32 = 0x1D00;
    const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_ARRAY_BUFFER: u32 = 0x8892;
    const GL_STATIC_DRAW: u32 = 0x88E4;
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const GL_COLOR_ARRAY: u32 = 0x8076;
    const OUT: u32 = 0x4000;

    let read = |ctx: &mut runtime::Context| -> [u8; 4] {
        glReadPixels(ctx, 32, 32, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, OUT);
        [
            ctx.memory.read::<u8>(OUT),
            ctx.memory.read::<u8>(OUT + 1),
            ctx.memory.read::<u8>(OUT + 2),
            ctx.memory.read::<u8>(OUT + 3),
        ]
    };

    glShadeModel(&mut ctx, GL_FLAT);

    // 1. GL_QUADS: 4th vertex (yellow) provokes both triangles across the whole screen.
    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glBegin(&mut ctx, e::QUADS);
    glColor4f(&mut ctx, 1.0, 0.0, 0.0, 1.0);
    glVertex2f(&mut ctx, -1.0, -1.0);
    glColor4f(&mut ctx, 0.0, 1.0, 0.0, 1.0);
    glVertex2f(&mut ctx, 1.0, -1.0);
    glColor4f(&mut ctx, 0.0, 0.0, 1.0, 1.0);
    glVertex2f(&mut ctx, 1.0, 1.0);
    glColor4f(&mut ctx, 1.0, 1.0, 0.0, 1.0);
    glVertex2f(&mut ctx, -1.0, 1.0);
    glEnd(&mut ctx);
    assert_eq!(read(&mut ctx), [255, 255, 0, 255], "GL_QUADS provoking v3");

    // 2. GL_POLYGON: 1st vertex (red) provokes (GL 1.1 Table 2.9).
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glBegin(&mut ctx, e::POLYGON);
    glColor4f(&mut ctx, 1.0, 0.0, 0.0, 1.0);
    glVertex2f(&mut ctx, -1.0, -1.0);
    glColor4f(&mut ctx, 0.0, 1.0, 0.0, 1.0);
    glVertex2f(&mut ctx, 1.0, -1.0);
    glColor4f(&mut ctx, 0.0, 0.0, 1.0, 1.0);
    glVertex2f(&mut ctx, 1.0, 1.0);
    glColor4f(&mut ctx, 1.0, 1.0, 0.0, 1.0);
    glVertex2f(&mut ctx, -1.0, 1.0);
    glEnd(&mut ctx);
    assert_eq!(read(&mut ctx), [255, 0, 0, 255], "GL_POLYGON provoking v0");

    // 3. Direct GPU VBO with GL_FLAT (interleaved pos2 + rgba4 = 24 bytes/vert).
    const VBO_ADDR: u32 = 0x5000;
    let vbo_verts: [f32; 18] = [
        -1.0, -1.0, 1.0, 0.0, 0.0, 1.0, // v0 red
        3.0, -1.0, 0.0, 1.0, 0.0, 1.0, // v1 green
        -1.0, 3.0, 0.0, 0.0, 1.0, 1.0, // v2 blue (provoking)
    ];
    for (i, &f) in vbo_verts.iter().enumerate() {
        ctx.memory.write::<f32>(VBO_ADDR + (i as u32) * 4, f);
    }
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
    glBufferDataARB(
        &mut ctx,
        GL_ARRAY_BUFFER,
        (vbo_verts.len() * 4) as u32,
        VBO_ADDR,
        GL_STATIC_DRAW,
    );
    glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
    glEnableClientState(&mut ctx, GL_COLOR_ARRAY);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 24, 0);
    glColorPointer(&mut ctx, 4, e::FLOAT, 24, 8);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    assert_eq!(read(&mut ctx), [0, 0, 255, 255], "VBO GL_FLAT provoking v2");

    // 4. Flat-shaded client-array mesh exceeding 4 MiB of vertex data (180,000 verts = 60,000
    // triangles, 24 bytes/vert = 4.32 MiB > 4 MiB SCRATCH_BYTES). Only the final triangle
    // covers the screen with provoking vertex cyan, proving the draw is split cleanly and NOT
    // dropped or truncated.
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 0);
    const MESH_BASE: u32 = 0x10_0000;
    const NVERTS: u32 = 180_000;
    let last_tri = NVERTS - 3;
    let write_v = |ctx: &mut runtime::Context, idx: u32, x: f32, y: f32, c: [f32; 4]| {
        let a = MESH_BASE + idx * 24;
        ctx.memory.write::<f32>(a, x);
        ctx.memory.write::<f32>(a + 4, y);
        ctx.memory.write::<f32>(a + 8, c[0]);
        ctx.memory.write::<f32>(a + 12, c[1]);
        ctx.memory.write::<f32>(a + 16, c[2]);
        ctx.memory.write::<f32>(a + 20, c[3]);
    };
    // Final triangle covers full NDC with provoking vertex (last) cyan (0, 1, 1, 1).
    write_v(&mut ctx, last_tri, -1.0, -1.0, [1.0, 0.0, 0.0, 1.0]);
    write_v(&mut ctx, last_tri + 1, 3.0, -1.0, [0.0, 1.0, 0.0, 1.0]);
    write_v(&mut ctx, last_tri + 2, -1.0, 3.0, [0.0, 1.0, 1.0, 1.0]);

    glVertexPointer(&mut ctx, 2, e::FLOAT, 24, MESH_BASE);
    glColorPointer(&mut ctx, 4, e::FLOAT, 24, MESH_BASE + 8);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, NVERTS);
    assert_eq!(
        read(&mut ctx),
        [0, 255, 255, 255],
        ">4 MiB flat-shaded mesh must split cleanly and draw final triangle"
    );
    assert_eq!(glGetError(&mut ctx), 0);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn smooth_over_4mib_odd_triangle_strip_draws_final_triangle() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::webgpu::native::available() {
        eprintln!("skipping odd triangle strip pixel test: native GPU unavailable");
        return;
    }

    // 16 MiB guest memory for >4 MiB vertex and index buffers.
    let mut ctx = crate::test_util::context_with(0x100_0000);
    fresh();

    const GL_SMOOTH: u32 = 0x1D01;
    const GL_CULL_FACE: u32 = 0x0B44;
    const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_UNSIGNED_INT: u32 = 0x1405;
    const GL_ARRAY_BUFFER: u32 = 0x8892;
    const GL_STATIC_DRAW: u32 = 0x88E4;
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const GL_COLOR_ARRAY: u32 = 0x8076;
    const OUT: u32 = 0x4000;

    let read = |ctx: &mut runtime::Context| -> [u8; 4] {
        glReadPixels(ctx, 32, 32, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, OUT);
        [
            ctx.memory.read::<u8>(OUT),
            ctx.memory.read::<u8>(OUT + 1),
            ctx.memory.read::<u8>(OUT + 2),
            ctx.memory.read::<u8>(OUT + 3),
        ]
    };

    glShadeModel(&mut ctx, GL_SMOOTH);
    // Enable back-face culling so winding parity across chunk boundaries is also verified.
    glEnable(&mut ctx, GL_CULL_FACE);
    glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
    glEnableClientState(&mut ctx, GL_COLOR_ARRAY);

    // 1. Non-direct non-indexed smooth GL_TRIANGLE_STRIP with odd count > 4 MiB
    // (180,001 verts * 24 bytes = 4.32 MiB). Earlier vertices are degenerate/off-screen;
    // only the final triangle (179_998, 179_999, 180_000) (even strip index -> CCW)
    // covers the screen in magenta.
    const MESH_BASE: u32 = 0x10_0000;
    const NVERTS: u32 = 180_001;
    let write_v = |ctx: &mut runtime::Context, base: u32, idx: u32, x: f32, y: f32, c: [f32; 4]| {
        let a = base + idx * 24;
        ctx.memory.write::<f32>(a, x);
        ctx.memory.write::<f32>(a + 4, y);
        ctx.memory.write::<f32>(a + 8, c[0]);
        ctx.memory.write::<f32>(a + 12, c[1]);
        ctx.memory.write::<f32>(a + 16, c[2]);
        ctx.memory.write::<f32>(a + 20, c[3]);
    };
    write_v(&mut ctx, MESH_BASE, NVERTS - 5, -2.0, -2.0, [0.0; 4]);
    write_v(&mut ctx, MESH_BASE, NVERTS - 4, -2.0, -2.0, [0.0; 4]);
    write_v(
        &mut ctx,
        MESH_BASE,
        NVERTS - 3,
        -1.0,
        -1.0,
        [1.0, 0.0, 1.0, 1.0],
    );
    write_v(
        &mut ctx,
        MESH_BASE,
        NVERTS - 2,
        3.0,
        -1.0,
        [1.0, 0.0, 1.0, 1.0],
    );
    write_v(
        &mut ctx,
        MESH_BASE,
        NVERTS - 1,
        -1.0,
        3.0,
        [1.0, 0.0, 1.0, 1.0],
    );

    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 0);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 24, MESH_BASE);
    glColorPointer(&mut ctx, 4, e::FLOAT, 24, MESH_BASE + 8);
    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glDrawArrays(&mut ctx, e::TRIANGLE_STRIP, 0, NVERTS);
    assert_eq!(
        read(&mut ctx),
        [255, 0, 255, 255],
        ">4 MiB odd-count non-indexed GL_TRIANGLE_STRIP must draw final triangle"
    );

    // 2. Non-direct indexed and direct VBO indexed smooth GL_TRIANGLE_STRIP with odd index
    // count > 4 MiB (1,048,577 u32 indices = 4.19 MiB). Indices 0..len-3 are 0 (off-screen
    // (-2,-2)); only final triangle (1, 2, 3) (even strip index -> CCW) covers the screen.
    const VTX4_BASE: u32 = 0x8000;
    const IDX_BASE: u32 = 0x60_0000;
    const NIDX: u32 = 1_048_577;
    write_v(&mut ctx, VTX4_BASE, 0, -2.0, -2.0, [0.0, 0.0, 0.0, 1.0]);
    write_v(&mut ctx, VTX4_BASE, 1, -1.0, -1.0, [0.0, 1.0, 0.0, 1.0]);
    write_v(&mut ctx, VTX4_BASE, 2, 3.0, -1.0, [0.0, 1.0, 0.0, 1.0]);
    write_v(&mut ctx, VTX4_BASE, 3, -1.0, 3.0, [0.0, 1.0, 0.0, 1.0]);
    ctx.memory.write::<u32>(IDX_BASE + (NIDX - 3) * 4, 1);
    ctx.memory.write::<u32>(IDX_BASE + (NIDX - 2) * 4, 2);
    ctx.memory.write::<u32>(IDX_BASE + (NIDX - 1) * 4, 3);

    // 2a. Non-direct indexed (client vertex array).
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 0);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 24, VTX4_BASE);
    glColorPointer(&mut ctx, 4, e::FLOAT, 24, VTX4_BASE + 8);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glDrawElements(&mut ctx, e::TRIANGLE_STRIP, NIDX, GL_UNSIGNED_INT, IDX_BASE);
    assert_eq!(
        read(&mut ctx),
        [0, 255, 0, 255],
        ">4 MiB odd-count client-array indexed GL_TRIANGLE_STRIP must draw final triangle"
    );

    // 2b. Direct GPU VBO indexed.
    write_v(&mut ctx, VTX4_BASE, 1, -1.0, -1.0, [0.0, 0.0, 1.0, 1.0]);
    write_v(&mut ctx, VTX4_BASE, 2, 3.0, -1.0, [0.0, 0.0, 1.0, 1.0]);
    write_v(&mut ctx, VTX4_BASE, 3, -1.0, 3.0, [0.0, 0.0, 1.0, 1.0]);
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 2);
    glBufferDataARB(&mut ctx, GL_ARRAY_BUFFER, 4 * 24, VTX4_BASE, GL_STATIC_DRAW);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 24, 0);
    glColorPointer(&mut ctx, 4, e::FLOAT, 24, 8);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glDrawElements(&mut ctx, e::TRIANGLE_STRIP, NIDX, GL_UNSIGNED_INT, IDX_BASE);
    assert_eq!(
        read(&mut ctx),
        [0, 0, 255, 255],
        ">4 MiB odd-count direct-VBO indexed GL_TRIANGLE_STRIP must draw final triangle"
    );
    assert_eq!(glGetError(&mut ctx), 0);
}

#[test]
fn flat_shading_without_color_array_shares_smooth_shader_and_y10_canonicalizes_key() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    fresh();

    const GL_FLAT: u32 = 0x1D00;
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const GL_COLOR_ARRAY: u32 = 0x8076;
    const GL_TEXTURE_ENV: u32 = 0x2300;
    const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
    const GL_MODULATE: u32 = 0x2100;
    const GL_COMBINE: u32 = 0x8570;
    const GL_COMBINE_RGB: u32 = 0x8571;
    const GL_REPLACE: u32 = 0x1E01;
    const GL_SRC0_RGB: u32 = 0x8580;
    const GL_SRC2_RGB: u32 = 0x8582;
    const GL_RGB_SCALE: u32 = 0x8573;
    const GL_CONSTANT: u32 = 0x8576;
    const GL_PRIMARY_COLOR: u32 = 0x8577;
    const GL_TEXTURE: u32 = 0x1702;

    // Y6: GL_FLAT with vertex array only (no GL_COLOR_ARRAY) must NOT compile flat shaders
    // because every vertex shares uniform current color.
    let vptr = 0x5000u32;
    for (i, &f) in [-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0].iter().enumerate() {
        ctx.memory.write::<f32>(vptr + 4 * i as u32, f);
    }
    glShadeModel(&mut ctx, GL_FLAT);
    glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
    glDisableClientState(&mut ctx, GL_COLOR_ARRAY);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 0, vptr);
    glColor4f(&mut ctx, 0.0, 1.0, 0.0, 1.0);
    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, 0x4000);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    assert_eq!(glGetError(&mut ctx), 0);
    with(|f| {
        assert!(
            f.modules.keys().all(|k| match k {
                super::super::ModKey::FfpVs(v) => !v.flat,
                super::super::ModKey::FfpFs(p) => !p.flat,
                _ => true,
            }),
            "GL_FLAT without a color array must share smooth shaders (Y6)"
        );
    });

    #[cfg(not(target_family = "wasm"))]
    if crate::webgpu::native::available() {
        glReadPixels(&mut ctx, 32, 32, 1, 1, 0x1908, 0x1401, 0x4000);
        let px = [
            ctx.memory.read::<u8>(0x4000),
            ctx.memory.read::<u8>(0x4001),
            ctx.memory.read::<u8>(0x4002),
            ctx.memory.read::<u8>(0x4003),
        ];
        assert_eq!(px, [0, 255, 0, 255]);
    }

    // Y10: stale GL_COMBINE fields must not cause duplicate fragment shaders under GL_MODULATE,
    // and unused arg2 must not cause duplicate shaders under GL_COMBINE + GL_REPLACE.
    let px_addr = 0x6000u32;
    for i in 0..4u32 {
        ctx.memory.write::<u8>(px_addr + i, 255);
    }
    glEnable(&mut ctx, e::TEXTURE_2D);
    glBindTexture(&mut ctx, e::TEXTURE_2D, 1);
    glTexImage2D(
        &mut ctx,
        e::TEXTURE_2D,
        0,
        e::RGBA,
        1,
        1,
        0,
        e::RGBA,
        e::UNSIGNED_BYTE,
        px_addr,
    );
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_MODULATE);
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_RGB, GL_TEXTURE);
    glTexEnvf(&mut ctx, GL_TEXTURE_ENV, GL_RGB_SCALE, 1.0);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    let mods_after_first = with(|f| f.modules.len()).unwrap_or(0);

    // Mutate combine-only settings while still in GL_MODULATE -> must reuse exact same shader!
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC0_RGB, GL_CONSTANT);
    glTexEnvf(&mut ctx, GL_TEXTURE_ENV, GL_RGB_SCALE, 4.0);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    assert_eq!(
        with(|f| f.modules.len()).unwrap_or(0),
        mods_after_first,
        "unused combine fields under GL_MODULATE must not compile a second shader (Y10)"
    );

    // Under GL_COMBINE + GL_REPLACE, changing unused SRC2_RGB must reuse exact same shader!
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_COMBINE);
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_COMBINE_RGB, GL_REPLACE);
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC2_RGB, GL_CONSTANT);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    let mods_replace = with(|f| f.modules.len()).unwrap_or(0);
    glTexEnvi(&mut ctx, GL_TEXTURE_ENV, GL_SRC2_RGB, GL_PRIMARY_COLOR);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 3);
    assert_eq!(
        with(|f| f.modules.len()).unwrap_or(0),
        mods_replace,
        "unused SRC2_RGB under GL_REPLACE must not compile a second shader (Y10)"
    );
}
