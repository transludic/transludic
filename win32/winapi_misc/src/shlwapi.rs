// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// file_name_at, PathFindExtensionA follow Wine (found by the provenance review, issue 628 follow-
// up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/path.c:
//   Copyright 2018 Nikolay Sivov
//   Copyright 2018 Zhiyi Zhang
//   Copyright 2021-2023 Zebediah Figura
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Shell path helpers (statically linked MFC calls them on module paths).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

mod istream;
pub use istream::*;
mod kb_size;
pub use kb_size::*;
mod path;
pub use path::*;
mod path_wine;
mod printf_wine;
mod string;
pub use string::*;
mod url_assoc;
pub use url_assoc::*;
mod wide;
pub use wide::*;

#[cfg(test)]
#[path = "shlwapi/tests_kb_size.rs"]
mod kb_size_tests;
#[cfg(test)]
#[path = "shlwapi/tests_path_wine.rs"]
mod path_wine_tests;
#[cfg(test)]
#[path = "shlwapi/tests_string_path.rs"]
mod string_path_tests;
#[cfg(test)]
#[path = "shlwapi/tests_string_wine.rs"]
mod string_wine_tests;

/// `pszPath` advanced by `n` bytes (a position inside its string, which read_cstr found in
/// guest memory, so this doesn't wrap; saturating if it would).
fn at(pszPath: u32, n: usize) -> u32 {
    pszPath.saturating_add(u32::try_from(n).unwrap_or(u32::MAX))
}

// provenance: wine-port dlls/kernelbase/path.c PathFindFileNameA (lines 1631-1646) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The file name's start: after the last '\\', '/' or ':' that a character other than a
/// separator follows (a trailing separator doesn't start an empty name).
fn file_name_at(s: &[u8]) -> usize {
    let mut last = 0;
    for (i, w) in s.windows(2).enumerate() {
        if let [c, next] = *w {
            if matches!(c, b'\\' | b'/' | b':') && next != b'\\' && next != b'/' {
                last = i.saturating_add(1);
            }
        }
    }
    last
}

// Wine: dlls/kernelbase/path.c PathFindFileNameA (NULL for a NULL path).
#[win32_derive::dllexport]
pub fn PathFindFileNameA(ctx: &mut Context, pszPath: u32) -> u32 {
    if pszPath == 0 {
        return 0;
    }
    at(pszPath, file_name_at(ctx.memory.read_cstr(pszPath)))
}

// provenance: wine-port dlls/kernelbase/path.c PathFindExtensionA (lines 1200-1219) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The extension's '.': the last '.' with no '\\' or ' ' after it, else the terminator.
// Wine: dlls/kernelbase/path.c PathFindExtensionA (NULL for a NULL path; only '\\' and ' '
// end an extension, not '/').
#[win32_derive::dllexport]
pub fn PathFindExtensionA(ctx: &mut Context, pszPath: u32) -> u32 {
    if pszPath == 0 {
        return 0;
    }
    let b = ctx.memory.read_cstr(pszPath);
    let mut dot = None;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'\\' | b' ' => dot = None,
            b'.' => dot = Some(i),
            _ => {}
        }
    }
    at(pszPath, dot.unwrap_or(b.len()))
}

#[win32_derive::dllexport]
pub fn PathIsUNCA(ctx: &mut Context, pszPath: u32) -> bool {
    ctx.memory.read_cstr(pszPath).starts_with(b"\\\\")
}

/// Cut the path to its root ("C:\"); false if it has none.
// Wine: dlls/kernelbase/path.c PathStripToRootA (a path without a root is emptied; Wine's UNC
// roots, "\\\\server\\share", are cut to "\\" here: no game passes one).
#[win32_derive::dllexport]
pub fn PathStripToRootA(ctx: &mut Context, pszPath: u32) -> bool {
    if pszPath == 0 {
        return false;
    }
    let b = ctx.memory.read_cstr(pszPath);
    let root = if b.get(1) == Some(&b':') {
        if b.get(2) == Some(&b'\\') { 3 } else { 2 }
    } else if b.first() == Some(&b'\\') {
        1
    } else {
        ctx.memory.write::<u8>(pszPath, 0);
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
        assert_eq!(
            ctx.memory.read::<u8>(0x2200),
            0,
            "a path without a root is emptied"
        );
        assert!(PathStripToRootA(&mut ctx, 0x2000));
        assert_eq!(ctx.memory.read::<[u8; 4]>(0x2000), *b"C:\\\0");
    }

    /// As Wine: '/' doesn't end an extension but a ' ' does; a trailing separator doesn't start
    /// an empty file name; NULL gives NULL.
    #[test]
    fn wine_semantics() {
        let mut ctx = crate::test_util::context();
        let put = |ctx: &mut Context, s: &[u8]| {
            crate::guest::write_bytes(&mut ctx.memory, 0x3000, s);
            0x3000
        };
        let p = put(&mut ctx, b"C:\\dir.x\\file.txt\0");
        assert_eq!(PathFindFileNameA(&mut ctx, p), p + 9);
        assert_eq!(PathFindExtensionA(&mut ctx, p), p + 13);
        let p = put(&mut ctx, b"a.b/c\0");
        assert_eq!(PathFindExtensionA(&mut ctx, p), p + 1);
        let p = put(&mut ctx, b"a.b c\0");
        assert_eq!(PathFindExtensionA(&mut ctx, p), p + 5);
        let p = put(&mut ctx, b"dir\\\0");
        assert_eq!(PathFindFileNameA(&mut ctx, p), p);
        assert_eq!(PathFindFileNameA(&mut ctx, 0), 0);
        assert_eq!(PathFindExtensionA(&mut ctx, 0), 0);
        assert!(!PathStripToRootA(&mut ctx, 0));
    }
}
