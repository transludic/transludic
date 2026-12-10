//! shfolder.dll: the redistributable SHGetFolderPath of programs that ran on Windows 95/NT 4;
//! both exports forward to shell32's.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

/// SHGetFolderPathA: shell32's.
// Wine: dlls/shfolder/shfolder.spec (SHGetFolderPathA forwards to shell32.SHGetFolderPathA)
#[win32_derive::dllexport]
pub fn SHGetFolderPathA(
    ctx: &mut Context,
    hwnd: u32,
    csidl: u32,
    hToken: u32,
    dwFlags: u32,
    pszPath: u32,
) -> u32 /* HRESULT */ {
    crate::shell32::SHGetFolderPathA(ctx, hwnd, csidl, hToken, dwFlags, pszPath)
}

/// SHGetFolderPathW: shell32's.
// Wine: dlls/shfolder/shfolder.spec (SHGetFolderPathW forwards to shell32.SHGetFolderPathW)
#[win32_derive::dllexport]
pub fn SHGetFolderPathW(
    ctx: &mut Context,
    hwnd: u32,
    csidl: u32,
    hToken: u32,
    dwFlags: u32,
    pszPath: u32,
) -> u32 /* HRESULT */ {
    crate::shell32::SHGetFolderPathW(ctx, hwnd, csidl, hToken, dwFlags, pszPath)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same answers as shell32's: CSIDL_PERSONAL and CSIDL_APPDATA (without
    /// CSIDL_FLAG_CREATE, so nothing is created on the host), and an unknown folder's
    /// E_INVALIDARG (Wine 12: "csidl 0x7f: hr 0x80070057", tools/wineprobe/shfolder_csidl.wine.txt).
    #[test]
    fn forwards_to_shell32() {
        let mut ctx = crate::test_util::context();
        for csidl in [0x05, 0x1a] {
            assert_eq!(SHGetFolderPathA(&mut ctx, 0, csidl, 0, 0, 0x2000), 0);
            assert_eq!(
                crate::shell32::SHGetFolderPathA(&mut ctx, 0, csidl, 0, 0, 0x3000),
                0
            );
            assert_eq!(ctx.memory.read_str(0x2000), ctx.memory.read_str(0x3000));
            assert!(ctx.memory.read_str(0x2000).starts_with("C:\\"));
            assert_eq!(SHGetFolderPathW(&mut ctx, 0, csidl, 0, 0, 0x4000), 0);
            assert_eq!(
                ctx.memory.read_wstr(0x4000).to_string_lossy(),
                ctx.memory.read_str(0x2000)
            );
        }
        assert_eq!(
            SHGetFolderPathA(&mut ctx, 0, 0x7f, 0, 0, 0x2000),
            0x80070057
        );
        assert_eq!(
            SHGetFolderPathW(&mut ctx, 0, 0x7f, 0, 0, 0x2000),
            0x80070057
        );
    }
}
