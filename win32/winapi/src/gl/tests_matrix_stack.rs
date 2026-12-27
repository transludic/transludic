//! Tests for compat matrix stack underflow/overflow errors (A4-13).

use super::*;

#[test]
fn matrix_stack_underflow_and_overflow_set_gl_errors() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10000);
    fresh();

    // OpenGL 1.1 spec Table 6.24 minimum stack depths: MODELVIEW >= 32, PROJECTION >= 2, TEXTURE >= 2.
    const OUT: u32 = 0x4000;
    let stacks = [
        (0x1700u32, 0x0D36u32, 0x0BA3u32, 32i32), // GL_MODELVIEW, MAX_MODELVIEW_STACK_DEPTH, MODELVIEW_STACK_DEPTH
        (0x1701u32, 0x0D38u32, 0x0BA4u32, 2i32), // GL_PROJECTION, MAX_PROJECTION_STACK_DEPTH, PROJECTION_STACK_DEPTH
        (0x1702u32, 0x0D39u32, 0x0BA5u32, 2i32), // GL_TEXTURE, MAX_TEXTURE_STACK_DEPTH, TEXTURE_STACK_DEPTH
    ];

    for (mode, max_pname, depth_pname, min_spec) in stacks {
        glMatrixMode(&mut ctx, mode);

        // Popping a 1-element stack sets GL_STACK_UNDERFLOW (0x0504).
        glPopMatrix(&mut ctx);
        assert_eq!(glGetError(&mut ctx), 0x0504, "underflow mode {mode:#x}");
        assert_eq!(glGetError(&mut ctx), 0);

        // Query GL_MAX_*_STACK_DEPTH: must meet the GL 1.1 Table 6.24 spec minimum.
        glGetIntegerv(&mut ctx, max_pname, OUT);
        let max_depth = ctx.memory.read::<i32>(OUT);
        assert!(
            max_depth >= min_spec,
            "mode {mode:#x} max_depth {max_depth} < GL 1.1 spec minimum {min_spec}"
        );

        // Pushing to the fixed spec minimum must always succeed without error.
        for _ in 1..min_spec {
            glPushMatrix(&mut ctx);
        }
        assert_eq!(glGetError(&mut ctx), 0, "spec-min fill mode {mode:#x}");
        glGetIntegerv(&mut ctx, depth_pname, OUT);
        assert_eq!(ctx.memory.read::<i32>(OUT), min_spec);

        // Pushing the remaining slots up to GL_MAX_*_STACK_DEPTH must also succeed.
        for _ in min_spec..max_depth {
            glPushMatrix(&mut ctx);
        }
        assert_eq!(glGetError(&mut ctx), 0, "fill mode {mode:#x}");
        glGetIntegerv(&mut ctx, depth_pname, OUT);
        assert_eq!(ctx.memory.read::<i32>(OUT), max_depth);

        // One more push exceeds GL_MAX_*_STACK_DEPTH and sets GL_STACK_OVERFLOW (0x0503).
        glPushMatrix(&mut ctx);
        assert_eq!(glGetError(&mut ctx), 0x0503, "overflow mode {mode:#x}");
        assert_eq!(glGetError(&mut ctx), 0);
        glGetIntegerv(&mut ctx, depth_pname, OUT);
        assert_eq!(ctx.memory.read::<i32>(OUT), max_depth);

        // Pop back to depth 1 and verify underflow again.
        for _ in 1..max_depth {
            glPopMatrix(&mut ctx);
        }
        assert_eq!(glGetError(&mut ctx), 0);
        glPopMatrix(&mut ctx);
        assert_eq!(glGetError(&mut ctx), 0x0504);
        assert_eq!(glGetError(&mut ctx), 0);
    }
}
