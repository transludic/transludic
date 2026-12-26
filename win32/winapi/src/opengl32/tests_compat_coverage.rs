use super::*;

#[test]
fn compat_gl11_exports_are_not_stubbed_and_check_begin_end_and_dlist() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    list::reset();

    // Inside glBegin/glEnd, every non-vertex command must raise GL_INVALID_OPERATION.
    let checks: Vec<(&str, fn(&mut Context))> = vec![
        ("glAccum", |c| glAccum(c, 0x0104, 1.0)),
        ("glCopyPixels", |c| glCopyPixels(c, 0, 0, 1, 1, 0x1800)),
        ("glCopyTexImage1D", |c| {
            glCopyTexImage1D(c, 0x0DE0, 0, 0x1908, 0, 0, 4, 0)
        }),
        ("glCopyTexSubImage1D", |c| {
            glCopyTexSubImage1D(c, 0x0DE0, 0, 0, 0, 0, 4)
        }),
        ("glEdgeFlagPointer", |c| glEdgeFlagPointer(c, 0, 0)),
        ("glGetPointerv", |c| glGetPointerv(c, 0x808E, 0x2000)),
        ("glGetTexImage", |c| {
            glGetTexImage(c, 0x0DE1, 0, 0x1908, 0x1401, 0x2000)
        }),
        ("glGetTexParameterfv", |c| {
            glGetTexParameterfv(c, 0x0DE1, 0x1004, 0x2000)
        }),
        ("glTexSubImage1D", |c| {
            glTexSubImage1D(c, 0x0DE0, 0, 0, 4, 0x1908, 0x1401, 0)
        }),
    ];

    for (name, f) in &checks {
        list::reset();
        assert!(list::begin(true));
        f(ctx);
        assert!(list::begin(false));
        assert_eq!(
            list::get_error(),
            list::GL_INVALID_OPERATION,
            "{name} inside glBegin/glEnd must set GL_INVALID_OPERATION"
        );
    }

    // Display list compilation rules (GL 1.1 spec 5.4):
    // glCopyPixels / glAccum / glCopyTex*1D / glTexSubImage1D compile into the list.
    list::reset();
    let dlist = list::gen_lists(1);
    list::new_list(dlist, 0x1300); // GL_COMPILE
    glCopyPixels(ctx, 0, 0, 1, 1, 0x1800);
    glAccum(ctx, 0x0104, 1.0);
    glCopyTexImage1D(ctx, 0x0DE0, 0, 0x1908, 0, 0, 4, 0);
    glCopyTexSubImage1D(ctx, 0x0DE0, 0, 0, 0, 0, 4);
    glTexSubImage1D(ctx, 0x0DE0, 0, 0, 4, 0x1908, 0x1401, 0);
    list::end_list();
    assert_eq!(list::get_error(), list::GL_NO_ERROR);
    assert_eq!(list::len(dlist), Some(5));

    // Client state / Get commands execute immediately and do NOT compile into display lists.
    let dlist2 = list::gen_lists(1);
    list::new_list(dlist2, 0x1300);
    glEdgeFlagPointer(ctx, 0, 0);
    glGetPointerv(ctx, 0x808E, 0x2000);
    glGetTexParameterfv(ctx, 0x0DE1, 0x1004, 0x2000);
    glGetTexImage(ctx, 0x0DE1, 0, 0x1908, 0x1401, 0x2000);
    list::end_list();
    assert_eq!(list::get_error(), list::GL_NO_ERROR);
    assert_eq!(list::len(dlist2), Some(0));

    // Error validation outside glBegin/glEnd.
    glAccum(ctx, 0x0104, 1.0);
    assert_eq!(list::get_error(), list::GL_INVALID_OPERATION);
    glAccum(ctx, 0xDEAD, 1.0);
    assert_eq!(list::get_error(), list::GL_INVALID_ENUM);
    glCopyPixels(ctx, 0, 0, -1i32 as u32, 1, 0x1800);
    assert_eq!(list::get_error(), list::GL_INVALID_VALUE);
    glGetPointerv(ctx, 0xDEAD, 0x2000);
    assert_eq!(list::get_error(), list::GL_INVALID_ENUM);
    glGetTexParameterfv(ctx, 0xDEAD, 0x1004, 0x2000);
    assert_eq!(list::get_error(), list::GL_INVALID_ENUM);
}
