//! The gamma ramp on the native window (issue 3329), on SDL's dummy display and software
//! renderer: the pixels shown, as the display would scan them out.
use super::{Host, MainThread};
use crate::{Lut, SingleThreader};
use sdl3_sys as sdl;

#[test]
fn a_ramp_changes_the_shown_frame_and_none_leaves_it() {
    unsafe {
        for (hint, value) in [
            (sdl::hints::SDL_HINT_VIDEO_DRIVER, c"dummy"),
            (sdl::hints::SDL_HINT_AUDIO_DRIVER, c"dummy"),
            (sdl::hints::SDL_HINT_RENDER_DRIVER, c"software"),
        ] {
            assert!(sdl::hints::SDL_SetHint(hint, value.as_ptr()));
        }
    }
    let host = Host {
        main_thread: SingleThreader::new(MainThread::new(false)),
        headless: false,
    };
    let mut window = host.create_window("gamma", 2, 2);
    let mut surface = window.create_surface(2, 2);
    let drawn = [
        [0, 0, 0, 255],
        [255, 255, 255, 255],
        [10, 20, 30, 255],
        [200, 100, 50, 255],
    ];
    surface.set_pixels(drawn.as_flattened(), 8);
    window.render(&mut surface);
    let shown = || {
        let (w, h, px) = host.shown_pixels().expect("a window is shown");
        assert_eq!((w, h), (2, 2));
        px
    };
    assert_eq!(shown(), drawn.as_flattened(), "no ramp");

    // Red inverted, green halved, blue as it is; at once, with no new frame.
    let ramp = std::array::from_fn(|i| match (i / 256, (i % 256) as u16) {
        (0, v) => (255 - v) << 8,
        (1, v) => v << 7,
        (_, v) => v << 8,
    });
    host.set_gamma(Lut::new(&ramp));
    let toned = [
        [255, 0, 0, 255],
        [0, 127, 255, 255],
        [245, 10, 30, 255],
        [55, 50, 50, 255],
    ];
    assert_eq!(shown(), toned.as_flattened(), "a ramp on the frame shown");
    window.render(&mut surface);
    assert_eq!(shown(), toned.as_flattened(), "a ramp on the next frame");

    // The identity ramp: the frame as drawn, which the ramp never touched.
    host.set_gamma(Lut::new(&std::array::from_fn(|i| ((i % 256) as u16) << 8)));
    assert_eq!(shown(), drawn.as_flattened(), "the identity ramp");
}
