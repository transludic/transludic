//! Tests for initial GL_VIEWPORT and GL_SCISSOR_BOX on first wglMakeCurrent (A4-20;
//! GL 1.1 spec 2.10.1 / 4.1.2; Wine tests/opengl.c:4327, 4503).

#[cfg(not(target_family = "wasm"))]
use super::*;

#[cfg(not(target_family = "wasm"))]
#[test]
fn first_make_current_initializes_viewport_and_scissor_once() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::first_make_current_initializes_viewport_and_scissor_once"
        ),
        || {
            let Ok(glc) = egl::create() else {
                eprintln!("no EGL context, skipped");
                return;
            };
            let Ok(r) = render::Renderer::new(glc, 256, 256) else {
                return;
            };
            GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x10000);
            let mut ctx = crate::test_util::context_with(0x40000);
            let scratch = 0x4000u32;

            // Before init_viewport_scissor, a fresh context falls back to renderer size (256x256).
            let h1 = contexts::create();
            assert!(contexts::make_current(h1));
            front::init_viewport_scissor(84, 61);

            const GL_VIEWPORT: u32 = 0x0ba2;
            const GL_SCISSOR_BOX: u32 = 0x0c10;
            glGetIntegerv(&mut ctx, GL_VIEWPORT, scratch);
            let vp: Vec<i32> = (0..4)
                .map(|i| ctx.memory.read::<i32>(scratch + 4 * i))
                .collect();
            assert_eq!(vp, vec![0, 0, 84, 61]);

            glGetIntegerv(&mut ctx, GL_SCISSOR_BOX, scratch);
            let sc: Vec<i32> = (0..4)
                .map(|i| ctx.memory.read::<i32>(scratch + 4 * i))
                .collect();
            assert_eq!(sc, vec![0, 0, 84, 61]);

            // Subsequent init_viewport_scissor on an already-initialized context must NOT overwrite.
            front::init_viewport_scissor(123, 45);
            glGetIntegerv(&mut ctx, GL_VIEWPORT, scratch);
            let vp2: Vec<i32> = (0..4)
                .map(|i| ctx.memory.read::<i32>(scratch + 4 * i))
                .collect();
            assert_eq!(vp2, vec![0, 0, 84, 61]);

            // A second fresh context initializes to its own target window dimensions.
            let h2 = contexts::create();
            assert!(contexts::make_current(h2));
            front::init_viewport_scissor(120, 90);
            glGetIntegerv(&mut ctx, GL_VIEWPORT, scratch);
            let vp3: Vec<i32> = (0..4)
                .map(|i| ctx.memory.read::<i32>(scratch + 4 * i))
                .collect();
            assert_eq!(vp3, vec![0, 0, 120, 90]);

            // Switching back to h1 restores h1's viewport.
            assert!(contexts::make_current(h1));
            glGetIntegerv(&mut ctx, GL_VIEWPORT, scratch);
            let vp4: Vec<i32> = (0..4)
                .map(|i| ctx.memory.read::<i32>(scratch + 4 * i))
                .collect();
            assert_eq!(vp4, vec![0, 0, 84, 61]);

            contexts::delete(h1);
            contexts::delete(h2);
        },
    );
}
