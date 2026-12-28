// SPDX-License-Identifier: Apache-2.0
//! Review of what a manifest declares. Expected values: Microsoft, "Application manifests", the
//! table of dpiAwareness: "Contains no recognized items | The current process is dpi unaware by
//! default. You can programmatically change this setting by calling the SetProcessDpiAwareness or
//! SetProcessDPIAware function", and "the dpiAwareness overrides the dpiAware element".
use super::{Awareness, manifest};

#[test]
fn nothing_recognized_declares_nothing() {
    let mut wrong = vec![];
    for xml in [
        "<dpiAwareness>later</dpiAwareness>",
        "<dpiAwareness></dpiAwareness>",
        "<dpiAwareness>later, per monitor</dpiAwareness>",
        // (There, with nothing recognized in it: dpiAware doesn't count.)
        "<dpiAwareness/><dpiAware>true</dpiAware>",
        "<dpiAware>true</dpiAware><dpiAwareness>later</dpiAwareness>",
    ] {
        let got = manifest(xml);
        if got.is_some() {
            wrong.push((xml, got));
        }
    }
    assert_eq!(wrong, [("", None::<Awareness>); 0], "still to be declared");
}
