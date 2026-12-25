//! Tests for compat matrix stack underflow/overflow errors (A4-13).

use super::*;

#[test]
fn matrix_stack_underflow_and_overflow_set_gl_errors() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    fresh();

    // Popping a 1-element stack sets GL_STACK_UNDERFLOW (0x0504).
    glPopMatrix(&mut ctx);
    assert_eq!(glGetError(&mut ctx), 0x0504);
    assert_eq!(glGetError(&mut ctx), 0);

    // Pushing to the stack limit (64) succeeds, pushing past sets GL_STACK_OVERFLOW (0x0503).
    for _ in 0..63 {
        glPushMatrix(&mut ctx);
    }
    assert_eq!(glGetError(&mut ctx), 0);
    glPushMatrix(&mut ctx);
    assert_eq!(glGetError(&mut ctx), 0x0503);
    assert_eq!(glGetError(&mut ctx), 0);
}
