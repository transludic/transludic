use runtime::Context;

mod controls;
pub use controls::*;
mod imagelist;
pub use imagelist::*;
mod propsheet;
pub use propsheet::*;

/// InitCommonControls, imported by ordinal: nothing to register.
#[win32_derive::dllexport]
pub fn ordinal17(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn InitCommonControls(_ctx: &mut Context) {}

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
#[path = "comctl32/tests_imagelist_propsheet.rs"]
mod tests_imagelist_propsheet;

#[cfg(test)]
#[path = "comctl32/tests_imagelist_extra.rs"]
mod tests_imagelist_extra;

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
