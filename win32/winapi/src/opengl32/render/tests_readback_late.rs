//! Renderer::read_frame_late (issue 2200): a frame's pixels are copied back only when they're
//! wanted, and a wanted frame comes back as before, one present late. On a real GLES 3 context
//! (EGL surfaceless; skipped without one). Each frame is cleared to a colour of its own, so a
//! frame off by one shows.

use super::{Late, Renderer};
use glow::HasContext;

const W: u32 = 8;
const H: u32 = 8;

fn colour(i: u8) -> [u8; 4] {
    [
        i.wrapping_mul(40),
        255 - i.wrapping_mul(30),
        i.wrapping_mul(17),
        255,
    ]
}

/// Draw frame `i` (cleared to its colour) and present it: what read_frame_late gave, and the
/// pixels it read.
fn present(r: &mut Renderer, i: u8, wanted: bool) -> (Late, Vec<u8>) {
    let c = colour(i);
    let shown = r.shown();
    unsafe {
        r.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(shown));
        r.gl.disable(glow::SCISSOR_TEST);
        r.gl.clear_color(
            f32::from(c[0]) / 255.0,
            f32::from(c[1]) / 255.0,
            f32::from(c[2]) / 255.0,
            1.0,
        );
        r.gl.clear(glow::COLOR_BUFFER_BIT);
    }
    let mut out = Vec::new();
    let late = r.read_frame_late(&mut out, wanted);
    (late, out)
}

fn all(out: &[u8], i: u8) -> bool {
    out.len() == (W * H * 4) as usize && out.chunks(4).all(|p| p == colour(i))
}

#[test]
fn only_wanted_frames_are_read_back() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::only_wanted_frames_are_read_back"),
        || {
            crate::kernel32::init_state(0, 0..0);
            let glc = match crate::opengl32::egl::create() {
                Ok(g) => g,
                Err(e) => {
                    eprintln!("no EGL context, skipped: {e}");
                    return;
                }
            };
            let mut r = Renderer::new(glc, W, H).expect("renderer");
            assert!(!r.readback.sync);
            // Not wanted: nothing copied, the frame before is Unread (the first: First).
            assert_eq!(present(&mut r, 0, false).0, Late::First);
            assert_eq!(present(&mut r, 1, false).0, Late::Unread(W, H));
            assert_eq!(r.readback_copies(), 0, "no copy of a frame nobody wants");
            // Wanted: copied now, given at the next present, whatever that one wants.
            assert_eq!(present(&mut r, 2, true).0, Late::Unread(W, H));
            assert_eq!(r.readback_copies(), 1);
            let (late, out) = present(&mut r, 3, false);
            assert_eq!(late, Late::Read(W, H));
            assert!(all(&out, 2), "frame 2's pixels at frame 3's present");
            assert_eq!(r.readback_copies(), 1);
            assert_eq!(present(&mut r, 4, false).0, Late::Unread(W, H));
            // Every frame wanted: each one a present late, as before.
            assert_eq!(present(&mut r, 5, true).0, Late::Unread(W, H));
            for i in 6..9 {
                let (late, out) = present(&mut r, i, true);
                assert_eq!(late, Late::Read(W, H));
                assert!(all(&out, i - 1), "frame {}'s pixels at frame {i}'s", i - 1);
            }
            assert_eq!(r.readback_copies(), 5, "frames 2 and 5-8");
        },
    );
}
