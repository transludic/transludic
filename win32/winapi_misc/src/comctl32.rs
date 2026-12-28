use runtime::Context;

mod controls;
pub use controls::*;
mod imagelist;
pub use imagelist::*;
mod propsheet;
pub use propsheet::*;

/// InitCommonControls, imported by ordinal.
// Wine: dlls/comctl32/comctl32.spec InitCommonControls (ordinal 17)
// provenance: clean (calls InitCommonControls)
#[win32_derive::dllexport]
pub fn ordinal17(ctx: &mut Context) {
    InitCommonControls(ctx)
}

/// InitCommonControls: registers nothing (user32's wnd.rs makes the classes on first use).
// Header: commctrl.h InitCommonControls
#[win32_derive::dllexport]
pub fn InitCommonControls(_ctx: &mut Context) {
    crate::faked::faked!(
        kind: "ignores",
        "comctl32",
        "InitCommonControls: registers nothing; user32 makes a common control's class when a window first uses it, most of them without the control's own drawing and messages"
    );
}

/// ImageList_Destroy: TRUE for a live handle created by `ImageList_Create`/`Duplicate`/`Merge`,
/// FALSE for NULL or a handle that isn't an image list (Wine's `is_valid`).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Destroy
// Wine: dlls/comctl32/imagelist.c ImageList_Destroy (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn ImageList_Destroy(_ctx: &mut Context, himl: u32) -> bool {
    if imagelist::destroy(himl) {
        return true;
    }
    if himl != 0 {
        log::warn!("ImageList_Destroy({himl:#x}): not an image list");
    }
    false
}

#[cfg(test)]
#[path = "comctl32/tests_init_common_controls.rs"]
mod tests_init_common_controls;

#[cfg(test)]
#[path = "comctl32/tests_imagelist_propsheet.rs"]
mod tests_imagelist_propsheet;

#[cfg(test)]
#[path = "comctl32/tests_imagelist_extra.rs"]
mod tests_imagelist_extra;

#[cfg(test)]
#[path = "comctl32/tests_w64_review1.rs"]
mod tests_w64_review1;

#[cfg(test)]
#[path = "comctl32/tests_drag_colour.rs"]
mod tests_drag_colour;

#[cfg(test)]
mod tests {
    use super::*;

    /// tools/wineprobe/tlj_misc1.wine.txt: "ImageList_Destroy NULL: 0", "not a list: 0".
    #[test]
    fn image_list_destroy_not_a_list() {
        let mut ctx = crate::test_util::context();
        assert!(!ImageList_Destroy(&mut ctx, 0));
        assert!(!ImageList_Destroy(&mut ctx, 0x2000));
    }
}
