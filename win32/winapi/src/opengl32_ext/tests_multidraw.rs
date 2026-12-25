//! Tests for OpenGL 1.4 glMultiDrawArrays / glMultiDrawElements exports (A4-09).

use super::*;

#[test]
fn multidraw_exported_and_validates_drawcount() {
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
    let mut ctx = crate::test_util::context();
    crate::gl::exports::fresh();

    // Negative drawcount sets GL_INVALID_VALUE (0x0501).
    glMultiDrawArrays(&mut ctx, 0x0004, 0, 0, (-1i32) as u32);
    assert_eq!(crate::gl::exports::glGetError(&mut ctx), 0x0501);
    glMultiDrawElements(&mut ctx, 0x0004, 0, 0x1405, 0, (-1i32) as u32);
    assert_eq!(crate::gl::exports::glGetError(&mut ctx), 0x0501);

    // drawcount == 0 is a no-op with no error.
    glMultiDrawArrays(&mut ctx, 0x0004, 0, 0, 0);
    glMultiDrawElements(&mut ctx, 0x0004, 0, 0x1405, 0, 0);
    assert_eq!(crate::gl::exports::glGetError(&mut ctx), 0);
}
