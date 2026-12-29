//! Unit tests for comctl32 ImageList, PropertySheet, and DragList exports.

use super::*;

#[test]
fn imagelist_lifecycle_and_operations() {
    let mut ctx = crate::test_util::context();

    // Invalid creation parameters -> NULL
    assert_eq!(ImageList_Create(&mut ctx, 0, 16, 0, 1, 1), 0);
    assert_eq!(ImageList_Create(&mut ctx, 16, -1, 0, 1, 1), 0);
    assert_eq!(ImageList_Create(&mut ctx, 16, 16, 0, -1, 1), 0);
    assert_eq!(ImageList_Create(&mut ctx, 16, 16, 0, 1, -1), 0);

    let il1 = ImageList_Create(&mut ctx, 16, 20, 0x21, 2, 2);
    assert_ne!(il1, 0);

    // Real icon handles for ReplaceIcon validation (Wine imagelist.c:2520-2532 CopyImage check).
    let icon1 = crate::user32::LoadIconA(&mut ctx, 0, crate::Ptr::new(32512)); // IDI_APPLICATION
    let icon2 = crate::user32::LoadIconA(&mut ctx, 0, crate::Ptr::new(32513)); // IDI_HAND
    let icon3 = crate::user32::LoadIconA(&mut ctx, 0, crate::Ptr::new(32514)); // IDI_QUESTION
    assert_ne!(icon1, 0);

    // N17: ReplaceIcon rejects NULL, bogus/non-icon handles (0x1111), and out-of-range indices.
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, 0), -1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, 0x1111), -1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, 0, icon1), -1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, icon1), 0);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, icon2), 1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, 0, icon3), 0);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, 2, icon1), -1);
    // Append 4 more so we test row wrapping (indices 2..5, TILE_COUNT = 4).
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, icon1), 2);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, icon2), 3);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, icon3), 4);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, icon1), 5);

    // N17: GetImageInfo uses Wine's 4-images-per-row tile grid (TILE_COUNT = 4).
    let info_ptr = 0x2000;
    assert!(!ImageList_GetImageInfo(&mut ctx, il1, -1, info_ptr));
    assert!(!ImageList_GetImageInfo(&mut ctx, il1, 6, info_ptr));
    assert!(!ImageList_GetImageInfo(&mut ctx, il1, 0, 0));
    assert!(ImageList_GetImageInfo(&mut ctx, il1, 1, info_ptr));
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(info_ptr),
        [0, 0, 0, 0, 16, 0, 32, 20]
    );
    assert!(ImageList_GetImageInfo(&mut ctx, il1, 4, info_ptr));
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(info_ptr),
        [0, 0, 0, 0, 0, 20, 16, 40]
    );
    assert!(ImageList_GetImageInfo(&mut ctx, il1, 5, info_ptr));
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(info_ptr),
        [0, 0, 0, 0, 16, 20, 32, 40]
    );

    // Draw / DrawIndirect
    assert!(!ImageList_Draw(&mut ctx, il1, 0, 0, 0, 0, 0));
    assert!(!ImageList_Draw(&mut ctx, il1, 9, 0xabcd, 0, 0, 0));
    assert!(ImageList_Draw(&mut ctx, il1, 1, 0xabcd, 10, 20, 0));

    let dp = 0x2100;
    assert!(!ImageList_DrawIndirect(&mut ctx, 0));
    ctx.memory
        .write::<[u32; 14]>(dp, [40, il1, 0, 0xabcd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(!ImageList_DrawIndirect(&mut ctx, dp));
    ctx.memory.write::<u32>(dp, 56);
    assert!(ImageList_DrawIndirect(&mut ctx, dp));

    // Duplicate creates an independent handle
    assert_eq!(ImageList_Duplicate(&mut ctx, 0xdead), 0);
    let il2 = ImageList_Duplicate(&mut ctx, il1);
    assert_ne!(il2, 0);
    assert_ne!(il2, il1);
    assert!(ImageList_GetImageInfo(&mut ctx, il2, 1, info_ptr));

    // N17: Merge rejects invalid lists, accepts out-of-range indices as blank images (Wine imagelist.c:2025).
    assert_eq!(ImageList_Merge(&mut ctx, 0, 0, il2, 0, 0, 0), 0);
    assert_eq!(ImageList_Merge(&mut ctx, il1, 0, 0xdead, 0, 0, 0), 0);
    let merged_oob = ImageList_Merge(&mut ctx, il1, 99, il2, -1, 0, 0);
    assert_ne!(merged_oob, 0);
    assert!(ImageList_GetImageInfo(&mut ctx, merged_oob, 0, info_ptr));
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(info_ptr),
        [0, 0, 0, 0, 0, 0, 16, 20]
    );
    assert!(ImageList_Destroy(&mut ctx, merged_oob));

    let merged = ImageList_Merge(&mut ctx, il1, 0, il2, 1, 4, -4);
    assert_ne!(merged, 0);
    assert!(ImageList_GetImageInfo(&mut ctx, merged, 0, info_ptr));
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(info_ptr),
        [0, 0, 0, 0, 0, 0, 20, 24]
    );

    // Read / Write / LoadImageW honest refusals
    assert_eq!(ImageList_Read(&mut ctx, 0), 0);
    assert_eq!(ImageList_Read(&mut ctx, 0x3000), 0);
    assert!(!ImageList_Write(&mut ctx, 0, 0x3000));
    assert!(!ImageList_Write(&mut ctx, il1, 0));
    assert!(!ImageList_Write(&mut ctx, il1, 0x3000));
    assert_eq!(
        ImageList_LoadImageW(&mut ctx, 0x40_0000, 100, 16, 1, 0xff00ff, 0, 0),
        0
    );

    // Destroy cleans up and rejects double-destroy
    assert!(ImageList_Destroy(&mut ctx, il1));
    assert!(!ImageList_Destroy(&mut ctx, il1));
    assert!(ImageList_Destroy(&mut ctx, il2));
    assert!(ImageList_Destroy(&mut ctx, merged));
}

#[test]
fn property_sheet_and_drag_list() {
    let mut ctx = crate::test_util::context();
    let buf = 0x2400;
    let phpage_arr = 0x2500;

    // CreatePropertySheetPageA/W validate dwSize >= 40 and log faked!.
    assert_eq!(CreatePropertySheetPageA(&mut ctx, 0), 0);
    ctx.memory
        .write::<[u32; 10]>(buf, [36, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(CreatePropertySheetPageA(&mut ctx, buf), 0);
    assert_eq!(CreatePropertySheetPageW(&mut ctx, buf), 0);

    // Slot [8] (offset 32) is pfnCallback; slot [9] (offset 36) is pcRefParent.
    let addref_count = || -> u64 {
        crate::faked::snapshot()
            .iter()
            .filter(|(_, area, what, _)| *area == "comctl32" && what.contains("PSPCB_ADDREF"))
            .map(|(_, _, _, n)| *n)
            .sum()
    };
    let before_no_cb = addref_count();
    ctx.memory
        .write::<[u32; 10]>(buf, [40, 0x80, 0, 0, 0, 0, 0, 0, 0, 0x40_1234]);
    let p_no_cb = CreatePropertySheetPageA(&mut ctx, buf);
    assert_ne!(p_no_cb, 0);
    assert!(DestroyPropertySheetPage(&mut ctx, p_no_cb));
    assert_eq!(addref_count(), before_no_cb);

    ctx.memory
        .write::<[u32; 10]>(buf, [40, 0x80, 0, 0, 0, 0, 0, 0, 0x40_1234, 0]);
    let pa = CreatePropertySheetPageA(&mut ctx, buf);
    let pw = CreatePropertySheetPageW(&mut ctx, buf);
    assert_ne!(pa, 0);
    assert_ne!(pw, 0);
    assert_ne!(pa, pw);
    assert!(addref_count() > before_no_cb);

    assert!(!DestroyPropertySheetPage(&mut ctx, 0));
    assert!(!DestroyPropertySheetPage(&mut ctx, 0x1234));
    assert!(DestroyPropertySheetPage(&mut ctx, pa));
    assert!(!DestroyPropertySheetPage(&mut ctx, pa));
    assert!(DestroyPropertySheetPage(&mut ctx, pw));

    // N16: PropertySheetA/W destroys HPROPSHEETPAGE handles passed via phpage so they do not leak,
    // and logs faked! for PSPCB_RELEASE when a callback is set.
    let p1 = CreatePropertySheetPageA(&mut ctx, buf);
    let p2 = CreatePropertySheetPageW(&mut ctx, buf);
    ctx.memory.write::<[u32; 2]>(phpage_arr, [p1, p2]);
    assert_eq!(PropertySheetA(&mut ctx, 0), -1);
    assert_eq!(PropertySheetW(&mut ctx, 0), -1);
    ctx.memory
        .write::<[u32; 10]>(buf, [20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(PropertySheetA(&mut ctx, buf), -1);
    ctx.memory
        .write::<[u32; 10]>(buf, [40, 0, 0, 0, 0, 0, 2, 0, phpage_arr, 0]);
    assert_eq!(PropertySheetA(&mut ctx, buf), 0);
    // Both pages were owned and destroyed by PropertySheetA.
    assert!(!DestroyPropertySheetPage(&mut ctx, p1));
    assert!(!DestroyPropertySheetPage(&mut ctx, p2));
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, _)| *area == "comctl32" && what.contains("PSPCB_RELEASE"))
    );

    // PSH_PROPSHEETPAGE (0x08): ppsp points to PROPSHEETPAGE structs, not HPROPSHEETPAGE handles.
    let p3 = CreatePropertySheetPageW(&mut ctx, buf);
    ctx.memory.write::<[u32; 1]>(phpage_arr, [p3]);
    ctx.memory
        .write::<[u32; 10]>(buf, [40, 0x08, 0, 0, 0, 0, 1, 0, phpage_arr, 0]);
    assert_eq!(PropertySheetW(&mut ctx, buf), 0);
    assert!(DestroyPropertySheetPage(&mut ctx, p3));

    // DragList helpers (named + ordinal 13/14)
    assert!(!MakeDragList(&mut ctx, 0));
    assert!(!MakeDragList(&mut ctx, 0x100));
    assert!(!ordinal13(&mut ctx, 0x100));
    assert_eq!(LBItemFromPt(&mut ctx, 0, winapi::point_arg(10, 20), 0), -1);
    assert_eq!(
        LBItemFromPt(&mut ctx, 0x100, winapi::point_arg(10, 20), 1),
        -1
    );
    assert_eq!(ordinal14(&mut ctx, 0x100, winapi::point_arg(10, 20), 0), -1);
}
