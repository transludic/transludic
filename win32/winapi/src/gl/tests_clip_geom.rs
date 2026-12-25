//! Rendered-pixel tests for fragment-shader user clip planes on compat (K2, K6, K7, K14).

use super::*;

#[test]
fn compat_clip_plane_clips_quad_and_vbo_in_fragment_shader() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(not(target_family = "wasm"))]
    if !crate::webgpu::native::available() {
        eprintln!("skipping compat_clip_plane_clips_quad_and_vbo: native GPU unavailable");
        return;
    }

    let mut ctx = crate::test_util::context_with(0x10_0000);
    fresh();

    const GL_CLIP_PLANE0: u32 = 0x3000;
    const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_ARRAY_BUFFER: u32 = 0x8892;
    const GL_STATIC_DRAW: u32 = 0x88E4;
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const OUT: u32 = 0x5000;
    const VBO_DATA: u32 = 0x6000;

    let read = |ctx: &mut runtime::Context, x: u32, y: u32| -> [u8; 4] {
        glReadPixels(ctx, x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, OUT);
        [
            ctx.memory.read::<u8>(OUT),
            ctx.memory.read::<u8>(OUT + 1),
            ctx.memory.read::<u8>(OUT + 2),
            ctx.memory.read::<u8>(OUT + 3),
        ]
    };

    // Plane x <= 0: (-1, 0, 0, 0) keeps left half (x < 32), discards right half (x > 32).
    clip_plane(GL_CLIP_PLANE0, [-1.0, 0.0, 0.0, 0.0]);
    glEnable(&mut ctx, GL_CLIP_PLANE0);

    // 1. Immediate-mode quad.
    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glColor4f(&mut ctx, 1.0, 0.0, 0.0, 1.0);
    glBegin(&mut ctx, e::QUADS);
    glVertex2f(&mut ctx, -1.0, -1.0);
    glVertex2f(&mut ctx, 1.0, -1.0);
    glVertex2f(&mut ctx, 1.0, 1.0);
    glVertex2f(&mut ctx, -1.0, 1.0);
    glEnd(&mut ctx);
    assert_eq!(read(&mut ctx, 16, 32), [255, 0, 0, 255], "left half kept");
    assert_eq!(read(&mut ctx, 48, 32), [0, 0, 0, 255], "right half clipped");

    // 2. Direct GPU VBO draw clips without CPU vertex copying.
    let verts: [f32; 12] = [
        -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, 1.0,
    ];
    for (i, &f) in verts.iter().enumerate() {
        ctx.memory.write::<f32>(VBO_DATA + (i as u32) * 4, f);
    }
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
    glBufferDataARB(
        &mut ctx,
        GL_ARRAY_BUFFER,
        (verts.len() * 4) as u32,
        VBO_DATA,
        GL_STATIC_DRAW,
    );
    glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
    glVertexPointer(&mut ctx, 2, e::FLOAT, 0, 0);

    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glColor4f(&mut ctx, 0.0, 1.0, 0.0, 1.0);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 6);
    assert_eq!(read(&mut ctx, 16, 32), [0, 255, 0, 255], "VBO left kept");
    assert_eq!(read(&mut ctx, 48, 32), [0, 0, 0, 255], "VBO right clipped");

    // 3. Disabling clip plane draws full quad again (plain shader, no clip).
    glDisable(&mut ctx, GL_CLIP_PLANE0);
    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glColor4f(&mut ctx, 0.0, 0.0, 1.0, 1.0);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 6);
    assert_eq!(read(&mut ctx, 16, 32), [0, 0, 255, 255]);
    assert_eq!(read(&mut ctx, 48, 32), [0, 0, 255, 255]);

    // 4. Active ARB vertex program masks clip planes to 0 (K6) so it does not read
    // secondary color as eye position (K7).
    const GL_VERTEX_PROGRAM_ARB: u32 = 0x8620;
    const GL_PROGRAM_FORMAT_ASCII_ARB: u32 = 0x8875;
    let vp_src = b"!!ARBvp1.0\nMOV result.position, vertex.position;\nMOV result.color, vertex.color;\nMOV result.color.secondary, { -5.0, 0.0, 0.0, 1.0 };\nEND\n";
    let vp_addr: u32 = 0x7000;
    for (i, &b) in vp_src.iter().enumerate() {
        ctx.memory.write::<u8>(vp_addr + i as u32, b);
    }
    glBindProgramARB(&mut ctx, GL_VERTEX_PROGRAM_ARB, 1);
    glProgramStringARB(
        &mut ctx,
        GL_VERTEX_PROGRAM_ARB,
        GL_PROGRAM_FORMAT_ASCII_ARB,
        vp_src.len() as u32,
        vp_addr,
    );
    glEnable(&mut ctx, GL_VERTEX_PROGRAM_ARB);
    glEnable(&mut ctx, GL_CLIP_PLANE0);
    // Plane x >= 0 would discard everything if secondary color (-5, 0, 0, 1) were tested.
    clip_plane(GL_CLIP_PLANE0, [1.0, 0.0, 0.0, 0.0]);
    glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
    glColor4f(&mut ctx, 1.0, 1.0, 0.0, 1.0);
    glDrawArrays(&mut ctx, e::TRIANGLES, 0, 6);
    assert_eq!(
        read(&mut ctx, 16, 32),
        [255, 255, 0, 255],
        "ARB VP with clip plane must mask clip off and not test secondary color"
    );
    assert_eq!(glGetError(&mut ctx), 0);
}
