//! Shell path helpers (statically linked MFC calls them on module paths).

use runtime::Context;

/// The last path component's start.
fn file_name_at(s: &[u8]) -> usize {
    s.iter()
        .rposition(|&c| c == b'\\' || c == b'/' || c == b':')
        .map_or(0, |i| i + 1)
}

/// `pszPath` advanced by `n` bytes (a position inside its string, which read_cstr found in
/// guest memory, so this doesn't wrap; saturating if it would).
fn at(pszPath: u32, n: usize) -> u32 {
    pszPath.saturating_add(u32::try_from(n).unwrap_or(u32::MAX))
}

#[win32_derive::dllexport]
pub fn PathFindFileNameA(ctx: &mut Context, pszPath: u32) -> u32 {
    at(pszPath, file_name_at(ctx.memory.read_cstr(pszPath)))
}

/// The extension's '.' in the last component, or the terminator.
#[win32_derive::dllexport]
pub fn PathFindExtensionA(ctx: &mut Context, pszPath: u32) -> u32 {
    let b = ctx.memory.read_cstr(pszPath);
    let name_at = file_name_at(b);
    let name = b.get(name_at..).unwrap_or_default();
    match name.iter().rposition(|&c| c == b'.') {
        Some(i) if !name.get(i..).unwrap_or_default().contains(&b' ') => {
            at(pszPath, name_at.saturating_add(i))
        }
        _ => at(pszPath, b.len()),
    }
}

#[win32_derive::dllexport]
pub fn PathIsUNCA(ctx: &mut Context, pszPath: u32) -> bool {
    ctx.memory.read_cstr(pszPath).starts_with(b"\\\\")
}

/// Cut the path to its root ("C:\"); false if it has none.
#[win32_derive::dllexport]
pub fn PathStripToRootA(ctx: &mut Context, pszPath: u32) -> bool {
    let b = ctx.memory.read_cstr(pszPath);
    let root = if b.get(1) == Some(&b':') {
        if b.get(2) == Some(&b'\\') { 3 } else { 2 }
    } else if b.first() == Some(&b'\\') {
        1
    } else {
        return false;
    };
    ctx.memory.write::<u8>(at(pszPath, root), 0);
    true
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    /// Paths at the end of guest memory and at the top of the address space: positions saturate
    /// instead of overflowing, and short strings have no root.
    #[test]
    fn paths_at_edges() {
        let mut ctx = crate::test_util::context();
        let end = ctx.memory.bytes.len() as u32;
        for (at, s) in [
            (0x2000, &b"C:\\dir\\f.txt\0"[..]),
            (end - 4, b"a.b\0"),
            (0x2100, b"\0"),
        ] {
            ctx.memory[at..][..s.len()].copy_from_slice(s);
            let name = PathFindFileNameA(&mut ctx, at);
            let ext = PathFindExtensionA(&mut ctx, at);
            assert!(name >= at && ext >= name, "{at:#x}");
        }
        assert_eq!(PathFindExtensionA(&mut ctx, end - 4), end - 3);
        assert!(!PathStripToRootA(&mut ctx, 0x2100));
        ctx.memory[0x2200..][..2].copy_from_slice(b"C\0");
        assert!(!PathStripToRootA(&mut ctx, 0x2200));
        assert!(PathStripToRootA(&mut ctx, 0x2000));
        assert_eq!(ctx.memory.read::<[u8; 4]>(0x2000), *b"C:\\\0");
    }
}
