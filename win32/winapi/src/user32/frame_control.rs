//! DrawFrameControl. Nothing is drawn (faked), as DrawEdge (extra.rs).
// provenance-default: wine-informed

use runtime::Context;

const DFC_CAPTION: u32 = 1;
const DFC_MENU: u32 = 2;
const DFC_SCROLL: u32 = 3;
const DFC_BUTTON: u32 = 4;

/// Wine: dlls/user32/uitools.c DrawFrameControl: DFC_BUTTON, DFC_CAPTION, DFC_MENU and
/// DFC_SCROLL are drawn (UITOOLS95_DrawFrame*: TRUE); any other type (DFC_POPUPMENU included)
/// is FALSE. Here the known types draw nothing and are TRUE (faked). (CryScriptSystem.dll
/// imports it.)
#[win32_derive::dllexport(nolock)]
pub fn DrawFrameControl(_ctx: &mut Context, hdc: u32, rc: u32, uType: u32, uState: u32) -> bool {
    match uType {
        DFC_BUTTON | DFC_CAPTION | DFC_MENU | DFC_SCROLL => {
            crate::faked::faked!(
                "user32",
                "DrawFrameControl: nothing drawn (Wine draws the button, caption, menu or scroll bar part with DrawEdge and the Marlett glyphs)"
            );
            true
        }
        _ => false,
    }
}
