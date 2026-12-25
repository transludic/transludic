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

    // ReplaceIcon: invalid icon/index fails; -1 appends; existing index replaces.
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, 0), -1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, 0, 0x1111), -1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, 0x1111), 0);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, -1, 0x2222), 1);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, 0, 0x3333), 0);
    assert_eq!(ImageList_ReplaceIcon(&mut ctx, il1, 2, 0x4444), -1);

    // GetImageInfo fills IMAGEINFO with rcImage = {left: i*cx, top: 0, right: (i+1)*cx, bottom: cy}
    let info_ptr = 0x2000;
    assert!(!ImageList_GetImageInfo(&mut ctx, il1, -1, info_ptr));
    assert!(!ImageList_GetImageInfo(&mut ctx, il1, 2, info_ptr));
    assert!(!ImageList_GetImageInfo(&mut ctx, il1, 0, 0));
    assert!(ImageList_GetImageInfo(&mut ctx, il1, 1, info_ptr));
    assert_eq!(
        ctx.memory.read::<[u32; 8]>(info_ptr),
        [0, 0, 0, 0, 16, 0, 32, 20]
    );

    // Draw / DrawIndirect
    assert!(!ImageList_Draw(&mut ctx, il1, 0, 0, 0, 0, 0));
    assert!(!ImageList_Draw(&mut ctx, il1, 5, 0xabcd, 0, 0, 0));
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

    // Merge computes merged bounding box (dx = 4, dy = -4 -> cx = 20, cy = 24)
    assert_eq!(ImageList_Merge(&mut ctx, il1, 9, il2, 0, 0, 0), 0);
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

    // CreatePropertySheetPageA/W validate dwSize >= 40
    assert_eq!(CreatePropertySheetPageA(&mut ctx, 0), 0);
    ctx.memory.write::<[u32; 2]>(buf, [36, 0]);
    assert_eq!(CreatePropertySheetPageA(&mut ctx, buf), 0);
    assert_eq!(CreatePropertySheetPageW(&mut ctx, buf), 0);

    ctx.memory.write::<[u32; 2]>(buf, [40, 0]);
    let pa = CreatePropertySheetPageA(&mut ctx, buf);
    let pw = CreatePropertySheetPageW(&mut ctx, buf);
    assert_ne!(pa, 0);
    assert_ne!(pw, 0);
    assert_ne!(pa, pw);

    assert!(!DestroyPropertySheetPage(&mut ctx, 0));
    assert!(!DestroyPropertySheetPage(&mut ctx, 0x1234));
    assert!(DestroyPropertySheetPage(&mut ctx, pa));
    assert!(!DestroyPropertySheetPage(&mut ctx, pa));
    assert!(DestroyPropertySheetPage(&mut ctx, pw));

    // PropertySheetA/W
    assert_eq!(PropertySheetA(&mut ctx, 0), -1);
    assert_eq!(PropertySheetW(&mut ctx, 0), -1);
    ctx.memory.write::<[u32; 2]>(buf, [20, 0]);
    assert_eq!(PropertySheetA(&mut ctx, buf), -1);
    ctx.memory.write::<[u32; 2]>(buf, [40, 0]);
    assert_eq!(PropertySheetA(&mut ctx, buf), 0);
    assert_eq!(PropertySheetW(&mut ctx, buf), 0);

    // DragList helpers (named + ordinal 13/14)
    assert!(!MakeDragList(&mut ctx, 0));
    assert!(!MakeDragList(&mut ctx, 0x100));
    assert!(!ordinal13(&mut ctx, 0x100));
    assert_eq!(LBItemFromPt(&mut ctx, 0, 10, 20, 0), -1);
    assert_eq!(LBItemFromPt(&mut ctx, 0x100, 10, 20, 1), -1);
    assert_eq!(ordinal14(&mut ctx, 0x100, 10, 20, 0), -1);
}
