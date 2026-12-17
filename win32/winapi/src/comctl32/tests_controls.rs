//! InitCommonControlsEx, _TrackMouseEvent, DrawStatusText and ImageList_LoadImageA.

use super::*;

fn faked_hit(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, w, n)| *area == "comctl32" && w.contains(what) && *n > 0)
}

/// Wine's commctrl.c InitCommonControlsEx: NULL and a dwSize other than
/// sizeof(INITCOMMONCONTROLSEX) are FALSE; a well-formed one is TRUE whatever dwICC says.
#[test]
fn init_common_controls_ex_checks_size() {
    let mut ctx = crate::test_util::context();
    assert!(!InitCommonControlsEx(&mut ctx, 0));
    for (size, ok) in [(8u32, true), (0, false), (4, false), (12, false)] {
        ctx.memory.write::<u32>(0x2000, size);
        ctx.memory.write::<u32>(0x2004, 0xffff); // ICC_* all
        assert_eq!(InitCommonControlsEx(&mut ctx, 0x2000), ok, "dwSize {size}");
    }
    assert!(faked_hit("InitCommonControlsEx"));
}

/// Wine: dlls/comctl32/commctrl.c _TrackMouseEvent returns TrackMouseEvent's answer, and
/// dlls/win32u/input.c NtUserTrackMouseEvent answers a TME_QUERY with a 16-byte cbSize TRUE
/// (whatever the window).
#[test]
fn track_mouse_event_is_user32s() {
    let mut ctx = crate::test_util::context();
    ctx.memory
        .write::<[u32; 4]>(0x2000, [16, 0x4000_0000 /* TME_QUERY */, 0, 0]);
    assert_eq!(_TrackMouseEvent(&mut ctx, 0x2000), 1, "TRUE");
}

/// DrawStatusText draws nothing here and says so; ImageList_LoadImageA is refused with NULL,
/// Wine's answer when no image list can be made.
#[test]
fn draw_status_text_and_image_list_load_image_a_refused() {
    let mut ctx = crate::test_util::context();
    DrawStatusText(&mut ctx, 0x1234, 0x2000, 0, 0);
    assert!(faked_hit("DrawStatusText"));
    assert_eq!(
        ImageList_LoadImageA(&mut ctx, 0x40_0000, 100, 16, 0, 0xff00ff, 0, 0),
        0
    );
    assert!(faked_hit("ImageList_LoadImageA"));
}
