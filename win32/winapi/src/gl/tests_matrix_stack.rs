//! Tests for compat matrix stack underflow/overflow errors (A4-13).

use super::*;

#[test]
fn matrix_stack_underflow_and_overflow_set_gl_errors() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10000);
    fresh();

    const OUT: u32 = 0x4000;
    let stacks = [
        (0x1700u32, 0x0D36u32, 0x0BA3u32), // GL_MODELVIEW, MAX_MODELVIEW_STACK_DEPTH, MODELVIEW_STACK_DEPTH
        (0x1701u32, 0x0D38u32, 0x0BA4u32), // GL_PROJECTION, MAX_PROJECTION_STACK_DEPTH, PROJECTION_STACK_DEPTH
        (0x1702u32, 0x0D39u32, 0x0BA5u32), // GL_TEXTURE, MAX_TEXTURE_STACK_DEPTH, TEXTURE_STACK_DEPTH
    ];

    for (mode, max_pname, depth_pname) in stacks {
        glMatrixMode(&mut ctx, mode);

        // Popping a 1-element stack sets GL_STACK_UNDERFLOW (0x0504).
        glPopMatrix(&mut ctx);
        assert_eq!(glGetError(&mut ctx), 0x0504, "underflow mode {mode:#x}");
        assert_eq!(glGetError(&mut ctx), 0);

        // Query GL_MAX_*_STACK_DEPTH and verify pushing up to that exact limit succeeds.
        glGetIntegerv(&mut ctx, max_pname, OUT);
        let max_depth = ctx.memory.read::<i32>(OUT);
        assert!(max_depth >= 2, "mode {mode:#x} max_depth {max_depth}");

        for _ in 1..max_depth {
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
