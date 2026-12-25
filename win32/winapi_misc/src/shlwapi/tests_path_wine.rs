// SPDX-License-Identifier: Apache-2.0
//! Wine-ported tests for `PathCanonicalizeA/W`, `PathCombineA/W`, `PathAppendA/W` (ported from
//! Wine `dlls/shlwapi/tests/path.c`) and Wine-source-derived tests for `PathSkipRootA/W`
//! (`dlls/kernelbase/path.c:2214-2255`).

use super::*;

fn put_a(ctx: &mut Context, addr: u32, s: &str) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn put_w(ctx: &mut Context, addr: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

/// Ported from Wine `dlls/shlwapi/tests/path.c` `test_PathCanonicalizeA` + L5 edge cases from
/// `dlls/kernelbase/path.c` `PathCanonicalizeW`.
#[test]
fn path_canonicalize_wine() {
    let mut ctx = crate::test_util::context();
    let dst = 0x2000;
    let src = 0x2800;

    // NULL source / NULL dest -> FALSE + ERROR_INVALID_PARAMETER, dst emptied.
    put_a(&mut ctx, dst, "test");
    assert!(!PathCanonicalizeA(&mut ctx, dst, 0));
    assert_eq!(crate::kernel32::last_error(), 87);
    assert_eq!(ctx.memory.read::<u8>(dst), 0);
    put_a(&mut ctx, src, "C:\\");
    assert!(!PathCanonicalizeA(&mut ctx, 0, src));
    assert_eq!(crate::kernel32::last_error(), 87);

    // Wine test_PathCanonicalizeA & PathCanonicalizeW edge cases (L5).
    let cases: &[(&str, &str)] = &[
        ("", "\\"),
        ("C:", "C:\\"),
        ("C:\\", "C:\\"),
        (" ", " "),
        (".", "."),
        ("a\\..", "\\"),
        ("a\\..\\b", "\\b"),
        ("save\\..\\..\\x", "\\x"),
        ("C:foo\\..\\b", "\\b"),
        ("C:\\foo\\.", "C:\\foo\\."),
        ("C:\\foo\\\\bar", "C:\\foo\\\\bar"),
        ("one\\two", "one\\two"),
        ("C:\\one\\.\\..\\two\\three\\..", "C:\\two"),
        (
            "C:\\one/two/three\\four/five\\six",
            "C:\\one/two/three\\four/five\\six",
        ),
        ("C:\\one/.\\two", "C:\\one/.\\two"),
        ("C:\\one/.\\two\\..", "C:\\one/."),
        ("../../one/two/", "../../one/two/"),
        ("../../one/two/\\*", "../../one/two/\\*"),
        ("C:\\one/.\\..\\two/three\\..\\four/.five", "C:\\four/.five"),
    ];
    for &(input, expect) in cases {
        put_a(&mut ctx, dst, "test");
        put_a(&mut ctx, src, input);
        assert!(PathCanonicalizeA(&mut ctx, dst, src), "A input={input:?}");
        assert_eq!(
            ctx.memory.read_str(dst),
            expect,
            "PathCanonicalizeA({input:?})"
        );

        put_w(&mut ctx, dst, "test");
        put_w(&mut ctx, src, input);
        assert!(PathCanonicalizeW(&mut ctx, dst, src), "W input={input:?}");
        assert_eq!(
            ctx.memory.read_wstr(dst).to_string_lossy(),
            expect,
            "PathCanonicalizeW({input:?})"
        );
    }

    // Over-MAX_PATH input fails.
    let too_long = "a".repeat(300);
    put_a(&mut ctx, src, &too_long);
    assert!(!PathCanonicalizeA(&mut ctx, dst, src));

    // L28: bad output pointer fails cleanly.
    put_a(&mut ctx, src, "C:\\a");
    assert!(!PathCanonicalizeA(&mut ctx, 0xffff_fff0, src));
}

/// Ported from Wine `dlls/shlwapi/tests/path.c` `test_PathCombineA`, `test_PathCombineW`, and
/// `test_PathAppendA`, plus L6 UNC root cases.
#[test]
fn path_combine_and_append_wine() {
    let mut ctx = crate::test_util::context();
    let dst = 0x2000;
    let p1 = 0x2800;
    let p2 = 0x3000;

    // NULL/NULL empties dst and returns NULL.
    put_a(&mut ctx, dst, "control");
    assert_eq!(PathCombineA(&mut ctx, dst, 0, 0), 0);
    assert_eq!(ctx.memory.read::<u8>(dst), 0);
    put_w(&mut ctx, dst, "control");
    assert_eq!(PathCombineW(&mut ctx, dst, 0, 0), 0);
    assert_eq!(ctx.memory.read::<u16>(dst), 0);

    let combine_cases: &[(Option<&str>, Option<&str>, &str)] = &[
        (Some("C:\\"), None, "C:\\"),
        (Some("C:\\"), Some(""), "C:\\"),
        (Some(""), Some(""), "\\"),
        (None, Some("one\\two\\three"), "one\\two\\three"),
        (None, Some(""), "\\"),
        (Some("C:"), Some("one\\two\\three"), "C:\\one\\two\\three"),
        (Some("C:\\"), Some("one\\two\\three"), "C:\\one\\two\\three"),
        (
            Some("C:\\"),
            Some("\\one\\two\\three"),
            "C:\\one\\two\\three",
        ),
        (
            Some("C:\\"),
            Some("\\one\\two\\three\\"),
            "C:\\one\\two\\three\\",
        ),
        (
            Some("relative\\dir"),
            Some("\\one\\two\\three\\"),
            "one\\two\\three\\",
        ),
        (Some("C:\\"), Some("one/two/three\\"), "C:\\one/two/three\\"),
        (
            Some("C:\\/\\/"),
            Some("\\one\\two\\three\\"),
            "C:\\one\\two\\three\\",
        ),
        (
            Some("C:\\"),
            Some("one\\..\\two\\.\\three"),
            "C:\\two\\three",
        ),
        (Some("C:\\"), Some(".."), "C:\\"),
        (Some("../../../one/two/"), Some("*"), "../../../one/two/\\*"),
        // L6: UNC root preserved when file starts with single '\'.
        (
            Some("\\\\server\\share\\game"),
            Some("\\data"),
            "\\\\server\\share\\data",
        ),
        (
            Some("\\\\server\\share\\game"),
            Some("\\sub\\file.bin"),
            "\\\\server\\share\\sub\\file.bin",
        ),
    ];

    for &(dir, file, expect) in combine_cases {
        let d_ptr = if let Some(d) = dir {
            put_a(&mut ctx, p1, d);
            p1
        } else {
            0
        };
        let f_ptr = if let Some(f) = file {
            put_a(&mut ctx, p2, f);
            p2
        } else {
            0
        };
        assert_eq!(
            PathCombineA(&mut ctx, dst, d_ptr, f_ptr),
            dst,
            "CombineA({dir:?}, {file:?})"
        );
        assert_eq!(
            ctx.memory.read_str(dst),
            expect,
            "CombineA({dir:?}, {file:?})"
        );

        let dw_ptr = if let Some(d) = dir {
            put_w(&mut ctx, p1, d);
            p1
        } else {
            0
        };
        let fw_ptr = if let Some(f) = file {
            put_w(&mut ctx, p2, f);
            p2
        } else {
            0
        };
        assert_eq!(
            PathCombineW(&mut ctx, dst, dw_ptr, fw_ptr),
            dst,
            "CombineW({dir:?}, {file:?})"
        );
        assert_eq!(
            ctx.memory.read_wstr(dst).to_string_lossy(),
            expect,
            "CombineW({dir:?}, {file:?})"
        );
    }

    // Overflow empties dest (PathCombineA/W & PathAppendA/W, L6).
    let half = "a".repeat(131);
    put_a(&mut ctx, p1, &half);
    put_a(&mut ctx, p2, &half);
    put_a(&mut ctx, dst, "control");
    assert_eq!(PathCombineA(&mut ctx, dst, p1, p2), 0);
    assert_eq!(ctx.memory.read::<u8>(dst), 0);

    // PathAppendA: empty + empty -> "\", overflow clears pszPath (L6).
    put_a(&mut ctx, p1, "");
    put_a(&mut ctx, p2, "");
    assert!(PathAppendA(&mut ctx, p1, p2));
    assert_eq!(ctx.memory.read_str(p1), "\\");

    put_a(&mut ctx, p1, &half);
    put_a(&mut ctx, p2, &half);
    assert!(!PathAppendA(&mut ctx, p1, p2));
    assert_eq!(
        ctx.memory.read::<u8>(p1),
        0,
        "PathAppendA overflow must clear pszPath"
    );

    put_w(&mut ctx, p1, "");
    put_w(&mut ctx, p2, "");
    assert!(PathAppendW(&mut ctx, p1, p2));
    assert_eq!(ctx.memory.read_wstr(p1).to_string_lossy(), "\\");

    put_w(&mut ctx, p1, &half);
    put_w(&mut ctx, p2, &half);
    assert!(!PathAppendW(&mut ctx, p1, p2));
    assert_eq!(
        ctx.memory.read::<u16>(p1),
        0,
        "PathAppendW overflow must clear pszPath"
    );

    // L28 / W9: bad output or unreadable source pointer fails cleanly instead of treating as NULL.
    put_a(&mut ctx, p1, "C:\\");
    put_a(&mut ctx, p2, "a");
    assert_eq!(PathCombineA(&mut ctx, 0xffff_fff0, p1, p2), 0);
    assert_eq!(PathCombineA(&mut ctx, dst, 0xffff_fff0, p2), 0);
    assert_eq!(PathCombineA(&mut ctx, dst, p1, 0xffff_fff0), 0);
    put_w(&mut ctx, p1, "C:\\");
    put_w(&mut ctx, p2, "a");
    assert_eq!(PathCombineW(&mut ctx, dst, 0xffff_fff0, p2), 0);
    assert_eq!(PathCombineW(&mut ctx, dst, p1, 0xffff_fff0), 0);
    assert_eq!(PathCombineW(&mut ctx, dst, 0x100, p2), 0);
}

/// Derived from Wine `dlls/kernelbase/path.c:2214-2255` (`PathSkipRootA/W`, L7).
#[test]
fn path_skip_root_wine() {
    let mut ctx = crate::test_util::context();
    let p = 0x2000;

    // NULL and relative / incomplete roots return NULL.
    assert_eq!(PathSkipRootA(&mut ctx, 0), 0);
    assert_eq!(PathSkipRootW(&mut ctx, 0), 0);
    for reject in [
        "",
        "foo",
        "C:",
        "C:foo",
        "\\foo",
        "\\\\server",
        "\\\\server\\share",
    ] {
        put_a(&mut ctx, p, reject);
        assert_eq!(PathSkipRootA(&mut ctx, p), 0, "PathSkipRootA({reject:?})");
        put_w(&mut ctx, p, reject);
        assert_eq!(PathSkipRootW(&mut ctx, p), 0, "PathSkipRootW({reject:?})");
    }

    // Only "X:\" and "\\server\share\" succeed.
    for &(input, offset) in &[
        ("C:\\", 3usize),
        ("C:\\foo\\bar", 3),
        ("\\\\server\\share\\", 15),
        ("\\\\server\\share\\file.txt", 15),
    ] {
        put_a(&mut ctx, p, input);
        assert_eq!(
            PathSkipRootA(&mut ctx, p),
            p + offset as u32,
            "PathSkipRootA({input:?})"
        );
        put_w(&mut ctx, p, input);
        assert_eq!(
            PathSkipRootW(&mut ctx, p),
            p + (offset as u32) * 2,
            "PathSkipRootW({input:?})"
        );
    }
}
