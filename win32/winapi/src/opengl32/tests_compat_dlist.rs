use super::*;

struct CompatGuard;
impl Drop for CompatGuard {
    fn drop(&mut self) {
        crate::gl::make_current(false);
        list::reset();
    }
}

#[test]
fn compat_front_supports_display_lists_and_begin_end_errors() {
    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    assert!(crate::gl::active());

    // 1. Display list lifecycle (glGenLists / glNewList / glEndList / glCallList / glDeleteLists).
    let base = glGenLists(ctx, 2);
    assert_ne!(base, 0);
    assert_eq!(glIsList(ctx, base), 1);
    assert_eq!(glGetError(ctx), 0);

    // Compile a color change and clear color inside GL_COMPILE: must NOT execute immediately.
    glClearColor(ctx, 0.0, 0.0, 0.0, 1.0);
    glNewList(ctx, base, 0x1300); // GL_COMPILE
    glClearColor(ctx, 0.25, 0.5, 0.75, 1.0);
    glColorMask(ctx, 1, 0, 1, 0);
    glEndList(ctx);
    assert_eq!(glGetError(ctx), 0);

    let out = 0x2000u32;
    glGetFloatv(ctx, 0x0C22, out); // GL_COLOR_CLEAR_VALUE
    assert_eq!(ctx.memory.read::<f32>(out), 0.0);

    // Execute the list: state updates now.
    glCallList(ctx, base);
    assert_eq!(glGetError(ctx), 0);
    glGetFloatv(ctx, 0x0C22, out);
    assert_eq!(ctx.memory.read::<f32>(out), 0.25);
    assert_eq!(ctx.memory.read::<f32>(out + 4), 0.5);
    assert_eq!(ctx.memory.read::<f32>(out + 8), 0.75);

    // 2. Illegal commands inside glBegin/glEnd raise GL_INVALID_OPERATION on compat.
    glBegin(ctx, 4); // GL_TRIANGLES
    glClear(ctx, 0x4000);
    glEnd(ctx);
    assert_eq!(glGetError(ctx), list::GL_INVALID_OPERATION);
    assert_eq!(glGetError(ctx), 0);

    // 3. Illegal glDrawArrays / glRectf inside glBegin/glEnd inside a display list.
    glNewList(ctx, base + 1, 0x1300);
    glBegin(ctx, 0); // GL_POINTS
    glDrawArrays(ctx, 0, 0, 1);
    glEnd(ctx);
    glEndList(ctx);
    assert_eq!(glGetError(ctx), 0);
    glCallList(ctx, base + 1);
    assert_eq!(glGetError(ctx), list::GL_INVALID_OPERATION);

    // 4. Separate glBegin / glVertex / glEnd across display lists works on compat.
    let a = glGenLists(ctx, 2);
    glNewList(ctx, a, 0x1300);
    glBegin(ctx, 0);
    glEndList(ctx);
    glNewList(ctx, a + 1, 0x1300);
    glVertex2f(ctx, 0.0, 0.0);
    glEnd(ctx);
    glEndList(ctx);
    glCallList(ctx, a);
    glCallList(ctx, a + 1);
    assert_eq!(glGetError(ctx), 0);

    glDeleteLists(ctx, base, 2);
    glDeleteLists(ctx, a, 2);
    assert_eq!(glIsList(ctx, base), 0);
}
