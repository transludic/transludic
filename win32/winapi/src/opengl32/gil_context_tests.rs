//! WGL ownership and release (Wine dlls/opengl32/wgl.c wglMakeContextCurrentARB
//! and wglDeleteContext). Prove that a worker really draws using the transferred GL
//! state, including a display list and a texture created on the original thread.
use super::switch_tests::{GREEN, draw_textured, memory_dc, setup, tex_image};
use super::*;
use crate::test_util::{context_with, in_own_process};

#[test]
fn another_threads_current_context_is_busy() {
    in_own_process(
        concat!(module_path!(), "::another_threads_current_context_is_busy"),
        || {
            let Some(mut ctx) = setup() else { return };
            let dc = memory_dc(&mut ctx);
            let h = wglCreateContext(&mut ctx, dc);
            assert_ne!(h, 0);
            assert!(wglMakeCurrent(&mut ctx, dc, h));
            std::thread::spawn(move || {
                let mut worker = context_with(0x10_0000);
                assert!(
                    !wglMakeCurrent(&mut worker, dc, h),
                    "stole a current context"
                );
                assert_eq!(crate::kernel32::last_error(), 170);
                assert!(!wglDeleteContext(&mut worker, h));
                assert_eq!(crate::kernel32::last_error(), 170);
                assert_eq!(wglGetCurrentContext(&mut worker), 0);
                assert_eq!(wglGetCurrentDC(&mut worker), 0);
            })
            .join()
            .unwrap();
            assert_eq!(wglGetCurrentContext(&mut ctx), h);
            assert_eq!(wglGetCurrentDC(&mut ctx), dc);
            assert!(wglDeleteContext(&mut ctx, h));
        },
    );
}

/// wglMakeCurrent's own answer in that case (tests_wgl_busy::
/// terminated_threads_context_is_busy_until_the_thread_stops has the rest).
#[test]
fn terminated_threads_context_is_error_busy_until_it_stops() {
    in_own_process(
        concat!(
            module_path!(),
            "::terminated_threads_context_is_error_busy_until_it_stops"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let dc = memory_dc(&mut ctx);
            let h = wglCreateContext(&mut ctx, dc);
            assert_ne!(h, 0);
            let (held_tx, held) = std::sync::mpsc::channel();
            let (stop, stop_rx) = std::sync::mpsc::channel::<()>();
            let tid = ctx.thread_id.wrapping_add(1);
            let worker = std::thread::spawn(move || {
                let mut worker = context_with(0x10_0000);
                worker.thread_id = tid;
                assert!(wglMakeCurrent(&mut worker, dc, h));
                held_tx.send(()).unwrap();
                stop_rx.recv().unwrap();
                contexts::thread_exiting(tid);
            });
            held.recv().unwrap();
            contexts::release_owner(tid);
            crate::kernel32::set_last_error(0);
            assert!(!wglMakeCurrent(&mut ctx, dc, h));
            assert_eq!(crate::kernel32::last_error(), 170); // ERROR_BUSY
            stop.send(()).unwrap();
            worker.join().unwrap();
            assert!(wglMakeCurrent(&mut ctx, dc, h));
            assert!(wglDeleteContext(&mut ctx, h));
        },
    );
}

#[test]
fn released_context_draws_on_a_worker() {
    in_own_process(
        concat!(module_path!(), "::released_context_draws_on_a_worker"),
        || {
            let Some(mut ctx) = setup() else { return };
            let dc = memory_dc(&mut ctx);
            let h = wglCreateContext(&mut ctx, dc);
            assert!(wglMakeCurrent(&mut ctx, dc, h));
            glViewport(&mut ctx, 0, 0, 64, 64);
            glBindTexture(&mut ctx, 0x0de1, 1);
            glTexParameteri(&mut ctx, 0x0de1, 0x2801, 0x2600);
            glTexParameteri(&mut ctx, 0x0de1, 0x2800, 0x2600);
            tex_image(&mut ctx, GREEN);
            glNewList(&mut ctx, 2, 0x1300); // GL_COMPILE
            glViewport(&mut ctx, 1, 2, 61, 60);
            glEndList(&mut ctx);
            assert!(wglMakeCurrent(&mut ctx, 0, 0));
            std::thread::spawn(move || {
                let mut worker = context_with(0x10_0000);
                assert!(wglMakeCurrent(&mut worker, dc, h));
                assert_eq!(wglGetCurrentDC(&mut worker), dc);
                assert_eq!(glIsList(&mut worker, 2), 1);
                glCallList(&mut worker, 2);
                assert_eq!(draw_textured(&mut worker), GREEN);
                assert!(wglMakeCurrent(&mut worker, 0, 0));
            })
            .join()
            .unwrap();
            assert!(wglMakeCurrent(&mut ctx, dc, h));
            glGetIntegerv(&mut ctx, 0x0ba2, 0x6000);
            assert_eq!(ctx.memory.read::<[i32; 4]>(0x6000), [1, 2, 61, 60]);
            assert!(wglDeleteContext(&mut ctx, h));
        },
    );
}

#[test]
fn different_current_contexts_keep_their_dcs_and_share_lists() {
    in_own_process(
        concat!(
            module_path!(),
            "::different_current_contexts_keep_their_dcs_and_share_lists"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let first = memory_dc(&mut ctx);
            let second = memory_dc(&mut ctx);
            let a = wglCreateContext(&mut ctx, first);
            let b = wglCreateContext(&mut ctx, second);
            assert!(wglShareLists(&mut ctx, a, b));
            assert!(wglMakeCurrent(&mut ctx, first, a));
            let id = glGenLists(&mut ctx, 1);
            std::thread::spawn(move || {
                let mut worker = context_with(0x10_0000);
                assert!(wglMakeCurrent(&mut worker, second, b));
                assert_eq!(wglGetCurrentContext(&mut worker), b);
                assert_eq!(wglGetCurrentDC(&mut worker), second);
                assert_eq!(glIsList(&mut worker, id), 1);
                glDeleteLists(&mut worker, id, 1);
                assert!(wglMakeCurrent(&mut worker, 0, 0));
            })
            .join()
            .unwrap();
            assert_eq!(wglGetCurrentContext(&mut ctx), a);
            assert_eq!(wglGetCurrentDC(&mut ctx), first);
            assert_eq!(glIsList(&mut ctx, id), 0);
            assert!(wglDeleteContext(&mut ctx, b));
            assert!(wglDeleteContext(&mut ctx, a));
        },
    );
}
