//! uxtheme.dll: no visual styles.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

/// IsThemeActive: no theme is loaded, so FALSE, with the last error ERROR_SUCCESS as Wine sets
/// it.
// Wine: dlls/uxtheme/system.c IsThemeActive (bThemeActive: FALSE without a theme)
#[win32_derive::dllexport]
pub fn IsThemeActive(_ctx: &mut Context) -> bool {
    crate::kernel32::set_last_error(0);
    false
}

#[cfg(test)]
mod tests {
    /// IsThemeActive: FALSE and ERROR_SUCCESS (user32/tests/class.c test_uxtheme loads it).
    #[test]
    fn no_theme() {
        let mut ctx = crate::test_util::context();
        crate::kernel32::set_last_error(5);
        assert!(!super::IsThemeActive(&mut ctx));
        assert_eq!(crate::kernel32::last_error(), 0);
    }
}
