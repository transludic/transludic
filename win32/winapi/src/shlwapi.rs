//! Shell path helpers (statically linked MFC calls them on module paths).

use runtime::Context;

/// The last path component's start.
fn file_name_at(s: &[u8]) -> usize {
    s.iter()
        .rposition(|&c| c == b'\\' || c == b'/' || c == b':')
        .map_or(0, |i| i + 1)
}

#[win32_derive::dllexport]
pub fn PathFindFileNameA(ctx: &mut Context, pszPath: u32) -> u32 {
    pszPath + file_name_at(ctx.memory.read_cstr(pszPath)) as u32
}

/// The extension's '.' in the last component, or the terminator.
#[win32_derive::dllexport]
pub fn PathFindExtensionA(ctx: &mut Context, pszPath: u32) -> u32 {
    let b = ctx.memory.read_cstr(pszPath);
    let name = file_name_at(b);
    match b[name..].iter().rposition(|&c| c == b'.') {
        Some(i) if !b[name + i..].contains(&b' ') => pszPath + (name + i) as u32,
        _ => pszPath + b.len() as u32,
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
    let root = if b.len() >= 2 && b[1] == b':' {
        if b.get(2) == Some(&b'\\') { 3 } else { 2 }
    } else if b.first() == Some(&b'\\') {
        1
    } else {
        return false;
    };
    ctx.memory.write::<u8>(pszPath + root as u32, 0);
    true
}
