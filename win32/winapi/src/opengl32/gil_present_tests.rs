//! WGL swaps target the DC's drawable (Wine dlls/opengl32/wgl.c wglSwapBuffers).
//! Our GL 1.x framebuffer stays with the host thread, which must be reported.
use super::{
    switch_tests::{memory_dc, setup},
    *,
};
use crate::test_util::{context_with, in_own_process};

#[test]
fn swapping_another_threads_pixels_reports_the_difference() {
    in_own_process(
        concat!(
            module_path!(),
            "::swapping_another_threads_pixels_reports_the_difference"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let dc = memory_dc(&mut ctx);
            let h = wglCreateContext(&mut ctx, dc);
            assert!(wglMakeCurrent(&mut ctx, dc, h));
            glClear(&mut ctx, 0x4000);
            assert!(wglMakeCurrent(&mut ctx, 0, 0));
            std::thread::spawn(move || {
                let mut worker = context_with(0x10_0000);
                assert!(wglSwapBuffers(&mut worker, dc));
            })
            .join()
            .unwrap();
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, area, what, n)| *kind == "differs"
                        && *area == "opengl32"
                        && what.contains("SwapBuffers on a different thread")
                        && *n == 1)
            );
            assert!(wglDeleteContext(&mut ctx, h));
        },
    );
}
