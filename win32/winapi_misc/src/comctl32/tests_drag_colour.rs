//! The background colour of the list ImageList_GetDragImage returns: testdata/drag_colour.wine.txt,
//! the output of deusex-web's tools/wineprobe/comctl32_drag_colour.c under Wine 12.

use super::*;

const RECORDING: &str = include_str!("testdata/drag_colour.wine.txt");
const OUT: u32 = 0x2000;

/// GetDragImage's list as the recording shows it.
fn show(ctx: &mut Context, what: &str) -> String {
    let list = ImageList_GetDragImage(ctx, OUT, OUT + 8);
    assert_ne!(list, 0);
    assert!(ImageList_GetIconSize(ctx, list, OUT + 16, OUT + 20));
    let [x, y, dx, dy, w, h] = ctx.memory.read::<[i32; 6]>(OUT);
    format!(
        "{what}: a list colour {:08x} {w}x{h} count {} at {x},{y} hot {dx},{dy}",
        ImageList_GetBkColor(ctx, list),
        ImageList_GetImageCount(ctx, list),
    )
}

#[test]
fn a_drag_image_has_no_background_colour() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::a_drag_image_has_no_background_colour"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let list = ImageList_Create(ctx, 16, 16, 0x21, 3, 1);
            let bitmap = crate::gdi32::CreateBitmap(ctx, 16, 16, 1, 32, 0).to_raw();
            for i in 0..3 {
                assert_eq!(ImageList_Add(ctx, list, bitmap, 0), i);
            }
            ImageList_SetBkColor(ctx, list, 0x0003_0201);
            assert!(ImageList_BeginDrag(ctx, list, 1, 4, 5));
            let got = show(ctx, "begun");
            ImageList_EndDrag(ctx);
            let want = RECORDING.lines().find(|l| l.starts_with("begun:"));
            assert_eq!(Some(got.as_str()), want);
        },
    );
}
