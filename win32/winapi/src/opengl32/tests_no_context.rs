//! Tests for OpenGL calls with no current context (A4-16; Wine opengl.c:3151, 4618, 6168, 6182-6184).

use super::*;

#[test]
fn no_current_context_returns_null_string_and_invalid_operation_error() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::no_current_context_returns_null_string_and_invalid_operation_error"
        ),
        || {
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x10000);
            let mut ctx = crate::test_util::context_with(0x40000);
            // Before any context is created/made current:
            assert_eq!(glGetError(&mut ctx), list::GL_INVALID_OPERATION);
            assert_eq!(glGetString(&mut ctx, 0x1F00), 0); // GL_VENDOR
            assert_eq!(glGetString(&mut ctx, 0x1F01), 0); // GL_RENDERER
            assert_eq!(glGetString(&mut ctx, 0x1F02), 0); // GL_VERSION

            // A rejected wglCreateContext (invalid DC) must not initialize GL or make a context current.
            assert_eq!(wglCreateContext(&mut ctx, 0xdead), 0);
            assert_eq!(glGetError(&mut ctx), list::GL_INVALID_OPERATION);
            assert_eq!(glGetString(&mut ctx, 0x1F00), 0);
            assert_eq!(glGetString(&mut ctx, 0x1F01), 0);
            assert_eq!(glGetString(&mut ctx, 0x1F02), 0);

            // After a context is created, made current, then released via wglMakeCurrent(0, 0):
            let h = contexts::create();
            assert_ne!(h, 0);
            assert!(contexts::make_current(h));
            assert_eq!(glGetError(&mut ctx), 0);
            assert_ne!(glGetString(&mut ctx, 0x1F00), 0);

            assert!(contexts::release());
            assert_eq!(glGetError(&mut ctx), list::GL_INVALID_OPERATION);
            assert_eq!(glGetString(&mut ctx, 0x1F00), 0);
            assert_eq!(glGetString(&mut ctx, 0x1F01), 0);
            assert_eq!(glGetString(&mut ctx, 0x1F02), 0);
            contexts::delete(h);
        },
    );
}
