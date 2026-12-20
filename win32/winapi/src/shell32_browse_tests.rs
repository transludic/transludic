//! SHBrowseForFolderA: refused as a cancelled dialog (NULL), counted as faked.

use super::*;

#[test]
fn sh_browse_for_folder_a_cancelled() {
    let mut ctx = crate::test_util::context();
    assert_eq!(SHBrowseForFolderA(&mut ctx, 0x2000), 0);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, w, n)| *area == "shell32"
                && w.starts_with("SHBrowseForFolderA")
                && *n >= 1)
    );
}
