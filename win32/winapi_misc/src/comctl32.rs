use runtime::Context;

mod controls;
pub use controls::*;

/// InitCommonControls, imported by ordinal: nothing to register.
#[win32_derive::dllexport]
pub fn ordinal17(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn InitCommonControls(_ctx: &mut Context) {}

/// ImageList_Destroy: FALSE, as Wine's for a handle that isn't an image list (is_valid). No
/// image list is ever made here (ImageList_Create isn't implemented), so no handle is one.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Destroy
// Wine: dlls/comctl32/imagelist.c ImageList_Destroy (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn ImageList_Destroy(_ctx: &mut Context, himl: u32) -> bool {
    if himl != 0 {
        log::warn!("ImageList_Destroy({himl:#x}): not an image list (none are made here)");
    }
    false
}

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
