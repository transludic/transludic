//! Renderer::pixel_at, what a scripted wait for a pixel (THESEUS_INPUT until:) reads in the
//! browser (issue 2204), on a real GLES 3 context (EGL surfaceless; skipped without one). The
//! program's pixels count from the top left, as a window's do (Win32 client coordinates); GL's
//! rows count from the bottom (GL ES 3.0 4.3.1 ReadPixels: (x, y) is the lower left corner).
//! Each test runs in a process of its own.

use super::render::Renderer;
use glow::HasContext;

/// Fill the frame's GL rows `rows` (in the program's pixels, bottom first) with `rgb`.
fn fill(r: &Renderer, rows: std::ops::Range<i32>, rgb: [f32; 3]) {
    let k = r.scale() as i32;
    unsafe {
        r.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(r.frame_fbo()));
        r.gl.enable(glow::SCISSOR_TEST);
        r.gl.scissor(0, rows.start * k, 64 * k, (rows.end - rows.start) * k);
        r.gl.clear_color(rgb[0], rgb[1], rgb[2], 1.0);
        r.gl.clear(glow::COLOR_BUFFER_BIT);
        r.gl.disable(glow::SCISSOR_TEST);
    }
}

/// A 64x64 renderer on a real GLES 3 context; None (skipped) without one.
fn renderer() -> Option<Renderer> {
    let glc = match super::egl::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("no EGL context, skipped: {e}");
            return None;
        }
    };
    let Ok(r) = Renderer::new(glc, 64, 64) else {
        panic!("no renderer")
    };
    Some(r)
}

/// The window's top half red, its bottom half blue and its row 1 green, as `pixel_at` must
/// see them (program pixels from the top left).
fn check_halves(r: &mut Renderer) {
    // GL rows 32..64 (the window's top half) red, 0..32 blue, and the window's row 1
    // (GL row 62) green.
    fill(r, 32..64, [1.0, 0.0, 0.0]);
    fill(r, 0..32, [0.0, 0.0, 1.0]);
    fill(r, 62..63, [0.0, 1.0, 0.0]);
    assert_eq!(r.pixel_at(0, 0), Some(0xff_0000), "top left");
    assert_eq!(
        r.pixel_at(63, 31),
        Some(0xff_0000),
        "last row of the top half"
    );
    assert_eq!(r.pixel_at(5, 1), Some(0x00_ff00), "row 1");
    assert_eq!(
        r.pixel_at(10, 32),
        Some(0x00_00ff),
        "first row of the bottom half"
    );
    assert_eq!(r.pixel_at(63, 63), Some(0x00_00ff), "bottom right");
    assert_eq!(r.pixel_at(64, 0), None, "right of the frame");
    assert_eq!(r.pixel_at(0, 64), None, "below the frame");
}

#[test]
fn pixel_at_counts_rows_from_the_top() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::pixel_at_counts_rows_from_the_top"),
        || {
            let Some(mut r) = renderer() else { return };
            assert_eq!(r.scale(), 1);
            check_halves(&mut r);
        },
    );
}

/// At THESEUS_GL_SCALE=2 (the page's ?res / iPad auto scale) a program pixel is 2x2 of the
/// frame's, and reads go through the frame downsampled to the program's size (bind_read), so
/// the same program pixels read the same colors.
#[test]
fn pixel_at_counts_program_pixels_at_scale_2() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::pixel_at_counts_program_pixels_at_scale_2"
        ),
        || {
            // SAFETY: this test's own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_GL_SCALE", "2") };
            let Some(mut r) = renderer() else { return };
            assert_eq!(r.scale(), 2);
            check_halves(&mut r);
        },
    );
}
