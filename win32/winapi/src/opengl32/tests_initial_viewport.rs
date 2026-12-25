//! Tests for initial GL_VIEWPORT and GL_SCISSOR_BOX on first wglMakeCurrent (A4-20;
//! GL 1.1 spec 2.10.1 / 4.1.2; Wine tests/opengl.c:4327, 4503).

#[cfg(not(target_family = "wasm"))]
use super::*;

#[cfg(not(target_family = "wasm"))]
fn window_dc(ctx: &mut Context, hwnd_raw: u32, w: i32, h: i32) -> u32 {
    crate::user32::state().windows.borrow_mut().windows.insert(
        hwnd_raw,
        crate::user32::WndInfo {
            class: 0xc000,
            wndproc: 0,
            unicode: false,
            style: 0,
            ex_style: 0,
            parent: 0,
            owner: 0,
            id: 0,
            hinstance: 0,
            userdata: 0,
            extra: vec![],
            rect: crate::RECT {
                left: 10,
                top: 20,
                right: 10 + w,
                bottom: 20 + h,
            },
            visible: true,
            style_hidden: false,
            tid: 0,
        },
    );
    let dc = crate::user32::GetDC(ctx, crate::user32::HWND::from_raw(hwnd_raw)).to_raw();
    assert!(wglSetPixelFormat(ctx, dc, 1, 0));
    dc
}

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

            // Create two real window DCs with distinct client sizes (neither equals renderer 256x256).
            let dc1 = window_dc(&mut ctx, 0x2_0100, 84, 61);
            let dc2 = window_dc(&mut ctx, 0x2_0200, 120, 90);

            const GL_VIEWPORT: u32 = 0x0ba2;
            const GL_SCISSOR_BOX: u32 = 0x0c10;
            let read4 = |ctx: &mut Context, pname: u32| -> [i32; 4] {
                glGetIntegerv(ctx, pname, scratch);
                [
                    ctx.memory.read::<i32>(scratch),
                    ctx.memory.read::<i32>(scratch + 4),
                    ctx.memory.read::<i32>(scratch + 8),
                    ctx.memory.read::<i32>(scratch + 12),
                ]
            };

            // First wglMakeCurrent on h1 to dc1 (84x61) initializes viewport and scissor to dc1's client rect.
            let h1 = wglCreateContext(&mut ctx, dc1);
            assert_ne!(h1, 0);
            assert!(wglMakeCurrent(&mut ctx, dc1, h1));
            assert_eq!(read4(&mut ctx, GL_VIEWPORT), [0, 0, 84, 61]);
            assert_eq!(read4(&mut ctx, GL_SCISSOR_BOX), [0, 0, 84, 61]);

            // Subsequent wglMakeCurrent of h1 to a differently sized window (dc2, 120x90) must NOT overwrite.
            assert!(wglMakeCurrent(&mut ctx, dc2, h1));
            assert_eq!(read4(&mut ctx, GL_VIEWPORT), [0, 0, 84, 61]);
            assert_eq!(read4(&mut ctx, GL_SCISSOR_BOX), [0, 0, 84, 61]);

            // A second fresh context h2 made current to dc2 initializes to dc2's client dimensions (120x90).
            let h2 = wglCreateContext(&mut ctx, dc2);
            assert_ne!(h2, 0);
            assert!(wglMakeCurrent(&mut ctx, dc2, h2));
            assert_eq!(read4(&mut ctx, GL_VIEWPORT), [0, 0, 120, 90]);
            assert_eq!(read4(&mut ctx, GL_SCISSOR_BOX), [0, 0, 120, 90]);

            // Switching back to h1 restores h1's viewport and scissor.
            assert!(wglMakeCurrent(&mut ctx, dc1, h1));
            assert_eq!(read4(&mut ctx, GL_VIEWPORT), [0, 0, 84, 61]);
            assert_eq!(read4(&mut ctx, GL_SCISSOR_BOX), [0, 0, 84, 61]);

            assert!(wglMakeCurrent(&mut ctx, 0, 0));
            assert!(wglDeleteContext(&mut ctx, h1));
            assert!(wglDeleteContext(&mut ctx, h2));
        },
    );
}
