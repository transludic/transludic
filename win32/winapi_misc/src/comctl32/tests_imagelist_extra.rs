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
            assert_eq!(ImageList_GetDragImage(&mut ctx, pt_ptr, hs_ptr), himl);
            assert_eq!(ctx.memory.read::<[i32; 2]>(pt_ptr), [30, 40]);
            assert_eq!(ctx.memory.read::<[i32; 2]>(hs_ptr), [7, 8]);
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
