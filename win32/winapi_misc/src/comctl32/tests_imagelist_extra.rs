//! Unit tests for extended comctl32 ImageList operations (Add, AddMasked, Count, Size, Remove,
//! Replace, GetIcon, BkColor, Overlay, DrawEx, Copy, Drag).

use super::*;

#[test]
fn imagelist_add_count_size_remove_color_overlay_and_drag() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::imagelist_add_count_size_remove_color_overlay_and_drag"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);

            let himl = ImageList_Create(&mut ctx, 16, 16, 1, 4, 4);
            assert_ne!(himl, 0);
            assert_eq!(ImageList_GetImageCount(&mut ctx, 0), 0);
            assert_eq!(ImageList_GetImageCount(&mut ctx, himl), 0);

            // GetIconSize / SetIconSize
            let cx_ptr = 0x2000;
            let cy_ptr = 0x2004;
            assert!(!ImageList_GetIconSize(&mut ctx, 0, cx_ptr, cy_ptr));
            assert!(!ImageList_GetIconSize(&mut ctx, himl, 0, cy_ptr));
            assert!(ImageList_GetIconSize(&mut ctx, himl, cx_ptr, cy_ptr));
            assert_eq!(ctx.memory.read::<i32>(cx_ptr), 16);
            assert_eq!(ctx.memory.read::<i32>(cy_ptr), 16);

            // Add a 48x16 bitmap -> adds 3 tiles (48 / 16 = 3)
            let bmp3 = crate::gdi32::CreateBitmap(&mut ctx, 48, 16, 1, 32, 0).to_raw();
            assert_ne!(bmp3, 0);
            assert_eq!(ImageList_Add(&mut ctx, 0, bmp3, 0), -1);
            assert_eq!(ImageList_Add(&mut ctx, himl, 0, 0), -1);
            assert_eq!(ImageList_Add(&mut ctx, himl, bmp3, 0), 0);
            assert_eq!(ImageList_GetImageCount(&mut ctx, himl), 3);

            // AddMasked with 32x16 bitmap -> adds 2 more tiles starting at index 3
            let bmp2 = crate::gdi32::CreateBitmap(&mut ctx, 32, 16, 1, 32, 0).to_raw();
            assert_ne!(bmp2, 0);
            assert_eq!(ImageList_AddMasked(&mut ctx, himl, bmp2, 0x00ff_00ff), 3);
            assert_eq!(ImageList_GetImageCount(&mut ctx, himl), 5);

            // Replace / Copy / Remove / SetImageCount
            assert!(ImageList_Replace(&mut ctx, himl, 1, bmp2, 0));
            assert!(!ImageList_Replace(&mut ctx, himl, 9, bmp2, 0));
            assert!(ImageList_Copy(&mut ctx, himl, 0, himl, 4, 1));
            assert!(!ImageList_Copy(&mut ctx, himl, 0, himl + 4, 0, 0));
            assert!(ImageList_Remove(&mut ctx, himl, 4));
            assert_eq!(ImageList_GetImageCount(&mut ctx, himl), 4);
            assert!(!ImageList_Remove(&mut ctx, himl, 4));

            // GetIcon (from bitmap slot -> stand-in icon; from real icon slot -> copied icon)
            let icon_from_bmp = ImageList_GetIcon(&mut ctx, himl, 0, 0);
            assert_ne!(icon_from_bmp, 0);
            assert_eq!(ImageList_GetIcon(&mut ctx, himl, 99, 0), 0);

            // BkColor
            assert_eq!(ImageList_GetBkColor(&mut ctx, himl), 0xffff_ffff);
            assert_eq!(
                ImageList_SetBkColor(&mut ctx, himl, 0x0011_2233),
                0xffff_ffff
            );
            assert_eq!(ImageList_GetBkColor(&mut ctx, himl), 0x0011_2233);

            // Overlay images (1..=15 valid)
            assert!(!ImageList_SetOverlayImage(&mut ctx, himl, 0, 0));
            assert!(!ImageList_SetOverlayImage(&mut ctx, himl, 0, 16));
            assert!(!ImageList_SetOverlayImage(&mut ctx, himl, 10, 1));
            assert!(ImageList_SetOverlayImage(&mut ctx, himl, 1, 1));

            // DrawEx
            assert!(!ImageList_DrawEx(&mut ctx, himl, 0, 0, 0, 0, 0, 0, 0, 0, 0));
            assert!(ImageList_DrawEx(
                &mut ctx, himl, 1, 0x1234, 5, 6, 16, 16, 0, 0, 0
            ));

            // Drag lifecycle
            assert_eq!(ImageList_GetDragImage(&mut ctx, 0, 0), 0);
            assert!(!ImageList_BeginDrag(&mut ctx, himl, 99, 2, 3));
            assert!(ImageList_BeginDrag(&mut ctx, himl, 1, 4, 5));
            assert!(ImageList_DragEnter(&mut ctx, 0x100, 10, 20));
            assert!(ImageList_DragMove(&mut ctx, 30, 40));
            assert!(ImageList_DragShowNolock(&mut ctx, false));
            assert!(ImageList_SetDragCursorImage(&mut ctx, himl, 0, 7, 8));
            let pt_ptr = 0x2100;
            let hs_ptr = 0x2108;
            // The drag image is a list of its own; its hotspot is BeginDrag's (Wine test
            // dlls/comctl32/tests/imagelist.c test_hotspot; Wine run imagelist.c).
            let drag = ImageList_GetDragImage(&mut ctx, pt_ptr, hs_ptr);
            assert!(drag != 0 && drag != himl);
            assert_eq!(ctx.memory.read::<[i32; 2]>(pt_ptr), [30, 40]);
            assert_eq!(ctx.memory.read::<[i32; 2]>(hs_ptr), [4, 5]);
            assert!(ImageList_DragLeave(&mut ctx, 0x100));
            ImageList_EndDrag(&mut ctx);
            assert_eq!(ImageList_GetDragImage(&mut ctx, 0, 0), 0);

            // SetImageCount / SetIconSize / Remove(-1)
            assert!(ImageList_SetImageCount(&mut ctx, himl, 2));
            assert_eq!(ImageList_GetImageCount(&mut ctx, himl), 2);
            assert!(ImageList_Remove(&mut ctx, himl, -1));
            assert_eq!(ImageList_GetImageCount(&mut ctx, himl), 0);
            assert!(ImageList_SetIconSize(&mut ctx, himl, 32, 24));
            assert!(ImageList_GetIconSize(&mut ctx, himl, cx_ptr, cy_ptr));
            assert_eq!(ctx.memory.read::<i32>(cx_ptr), 32);
            assert_eq!(ctx.memory.read::<i32>(cy_ptr), 24);

            assert!(ImageList_Destroy(&mut ctx, himl));
            crate::gdi32::DeleteObject(&mut ctx, crate::gdi32::HGDIOBJ::from_raw(bmp3));
            crate::gdi32::DeleteObject(&mut ctx, crate::gdi32::HGDIOBJ::from_raw(bmp2));
        },
    );
}

/// Runs `body` in a process of its own with a context, and a scratch address for results.
fn with_lists(name: &str, body: fn(&mut runtime::Context)) {
    crate::test_util::in_own_process(name, || {
        let mut ctx = crate::test_util::context_of(4 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        body(&mut ctx);
    });
}

const OUT: u32 = 0x2000;

/// A list of `count` images of `cx` by `cy`.
fn list_of(ctx: &mut runtime::Context, cx: i32, cy: i32, count: i32) -> u32 {
    let himl = ImageList_Create(ctx, cx, cy, 0, 0, 3);
    assert_ne!(himl, 0);
    let bitmap = crate::gdi32::CreateBitmap(ctx, cx, cy, 1, 1, 0).to_raw();
    for i in 0..count {
        assert_eq!(ImageList_Add(ctx, himl, bitmap, 0), i);
    }
    crate::gdi32::DeleteObject(ctx, crate::gdi32::HGDIOBJ::from_raw(bitmap));
    himl
}

/// The drag image's hotspot and size, or None without a drag.
fn drag_image(ctx: &mut runtime::Context) -> Option<([i32; 2], [i32; 2])> {
    let himl = ImageList_GetDragImage(ctx, 0, OUT);
    if himl == 0 {
        return None;
    }
    assert!(ImageList_GetIconSize(ctx, himl, OUT + 8, OUT + 12));
    Some((ctx.memory.read(OUT), ctx.memory.read(OUT + 8)))
}

/// Wine test dlls/comctl32/tests/imagelist.c test_begindrag, 409-425: a second BeginDrag without
/// EndDrag fails and leaves the first drag as it was.
#[test]
fn a_second_begin_drag_fails_and_the_first_stays() {
    with_lists(
        concat!(
            module_path!(),
            "::a_second_begin_drag_fails_and_the_first_stays"
        ),
        |ctx| {
            let himl = list_of(ctx, 7, 13, 3);
            assert!(ImageList_BeginDrag(ctx, himl, 1, 0, 0));
            assert!(!ImageList_BeginDrag(ctx, himl, 0, 3, 5));
            assert_eq!(drag_image(ctx), Some(([0, 0], [7, 13])));
            // The same with an index that doesn't exist.
            assert!(!ImageList_BeginDrag(ctx, himl, 3, 3, 5));
            assert_eq!(drag_image(ctx), Some(([0, 0], [7, 13])));
            ImageList_EndDrag(ctx);
            assert_eq!(drag_image(ctx), None);
        },
    );
}

/// Wine test imagelist.c test_begindrag, 436-446: "Invalid negative image indexes succeed".
#[test]
fn begin_drag_takes_negative_indexes() {
    with_lists(
        concat!(module_path!(), "::begin_drag_takes_negative_indexes"),
        |ctx| {
            let himl = list_of(ctx, 7, 13, 3);
            for track in [-17, -1] {
                assert!(ImageList_BeginDrag(ctx, himl, track, 0, 0), "{track}");
                assert_eq!(drag_image(ctx), Some(([0, 0], [7, 13])), "{track}");
                ImageList_EndDrag(ctx);
            }
        },
    );
}

/// Wine test imagelist.c test_hotspot, 450-509, with its sizes and hotspots: the drag image takes
/// the cursor image in and grows for it, its hotspot stays the one BeginDrag gave.
#[test]
fn a_drag_cursor_image_is_merged_and_the_hotspot_stays() {
    with_lists(
        concat!(
            module_path!(),
            "::a_drag_cursor_image_is_merged_and_the_hotspot_stays"
        ),
        |ctx| {
            const HOTSPOTS: [[i32; 2]; 4] = [[10, 7], [47, 31], [-9, -8], [-7, 35]];
            let himl1 = list_of(ctx, 47, 31, 1);
            let himl2 = list_of(ctx, 11, 17, 1);
            for first in HOTSPOTS {
                for [dx2, dy2] in HOTSPOTS {
                    assert!(ImageList_BeginDrag(ctx, himl1, 0, first[0], first[1]));
                    assert!(ImageList_SetDragCursorImage(ctx, himl2, 0, dx2, dy2));
                    let size = [
                        47.max(11 + dx2).max(47 - dx2),
                        31.max(17 + dy2).max(31 - dy2),
                    ];
                    assert_eq!(drag_image(ctx), Some((first, size)), "{dx2},{dy2}");
                    ImageList_EndDrag(ctx);
                }
            }
            // The program's own lists keep their size.
            assert!(ImageList_GetIconSize(ctx, himl1, OUT, OUT + 4));
            assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [47, 31]);
        },
    );
}

/// Wine test imagelist.c test_DrawIndirect, 627-637: an image SetImageCount made can be replaced.
#[test]
fn an_image_from_set_image_count_can_be_replaced() {
    with_lists(
        concat!(
            module_path!(),
            "::an_image_from_set_image_count_can_be_replaced"
        ),
        |ctx| {
            let himl = list_of(ctx, 48, 48, 2);
            let bitmap = crate::gdi32::CreateBitmap(ctx, 48, 48, 1, 1, 0).to_raw();
            assert!(ImageList_SetImageCount(ctx, himl, 3));
            assert!(ImageList_Replace(ctx, himl, 2, bitmap, 0));
        },
    );
}

/// Wine run imagelist.c: SetOverlayImage takes image -1 (no image) and one past the last.
#[test]
fn overlay_images_from_none_to_one_past_the_last() {
    with_lists(
        concat!(
            module_path!(),
            "::overlay_images_from_none_to_one_past_the_last"
        ),
        |ctx| {
            let himl = list_of(ctx, 16, 16, 3);
            for (image, taken) in [
                (-2, false),
                (-1, true),
                (0, true),
                (2, true),
                (3, true),
                (4, false),
                (100, false),
            ] {
                assert_eq!(
                    ImageList_SetOverlayImage(ctx, himl, image, 1),
                    taken,
                    "{image}"
                );
            }
        },
    );
}

/// Wine run imagelist.c ("no drag"): without a drag DragLeave is TRUE, the others are FALSE.
#[test]
fn without_a_drag_only_leaving_succeeds() {
    with_lists(
        concat!(module_path!(), "::without_a_drag_only_leaving_succeeds"),
        |ctx| {
            let himl = list_of(ctx, 16, 16, 1);
            assert!(ImageList_DragLeave(ctx, 0));
            assert!(ImageList_DragLeave(ctx, 0x100));
            assert!(!ImageList_DragEnter(ctx, 0x100, 1, 2));
            assert!(!ImageList_DragMove(ctx, 1, 2));
            assert!(!ImageList_DragShowNolock(ctx, true));
            assert!(!ImageList_SetDragCursorImage(ctx, himl, 0, 1, 1));
        },
    );
}

/// Wine run imagelist.c ("merged twice", "SetDragCursorImage(image 2 of 2)", "bad list"): a new
/// cursor image replaces the one before it; an index without an image merges an empty one; a
/// list that isn't there is FALSE and changes nothing.
#[test]
fn a_new_drag_cursor_image_replaces_the_last() {
    with_lists(
        concat!(
            module_path!(),
            "::a_new_drag_cursor_image_replaces_the_last"
        ),
        |ctx| {
            let himl1 = list_of(ctx, 47, 31, 1);
            let himl2 = list_of(ctx, 11, 17, 2);
            assert!(ImageList_BeginDrag(ctx, himl1, 0, 10, 7));
            assert!(ImageList_SetDragCursorImage(ctx, himl2, 0, -9, -8));
            let merged = Some(([10, 7], [56, 39]));
            assert_eq!(drag_image(ctx), merged);
            assert!(!ImageList_SetDragCursorImage(ctx, himl2 + 0x1000, 0, 1, 1));
            assert_eq!(drag_image(ctx), merged);
            for image in [0, 2, -1] {
                assert!(ImageList_SetDragCursorImage(ctx, himl2, image, 1, 1));
                assert_eq!(drag_image(ctx), Some(([10, 7], [47, 31])), "{image}");
            }
            ImageList_EndDrag(ctx);
        },
    );
}
