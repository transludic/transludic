// SPDX-License-Identifier: Apache-2.0
//! Unit tests for shlwapi string (`wnsprintfA/W`, `StrChr*`, `StrRChr*`, `StrStr*`, `StrCmp*`,
//! `StrCpy*`, `StrToInt*`, `StrDup*`) and path (`PathAppend*`, `PathCombine*`, `PathCanonicalize*`,
//! `PathAddBackslash*`, `PathRemoveFileSpecA`, `PathFind*W`, `PathRemoveExtension*`) helpers.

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

#[test]
fn shlwapi_string_helpers() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::shlwapi_string_helpers"),
        run_string_tests,
    );
}

fn run_string_tests() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);

    // StrChr / StrRChr / StrStr / StrRStr.
    put_a(&mut ctx, 0x2000, "Hello World Hello");
    put_a(&mut ctx, 0x2040, "world");
    assert_eq!(StrChrA(&mut ctx, 0x2000, b'W' as u32), 0x2006);
    assert_eq!(StrChrIA(&mut ctx, 0x2000, b'w' as u32), 0x2006);
    assert_eq!(StrRChrA(&mut ctx, 0x2000, 0, b'l' as u32), 0x200f);
    assert_eq!(StrStrIA(&mut ctx, 0x2000, 0x2040), 0x2006);
    assert_eq!(StrStrA(&mut ctx, 0x2000, 0x2040), 0);
    assert_eq!(StrRStrIA(&mut ctx, 0x2000, 0, 0x2040), 0x2006);

    put_w(&mut ctx, 0x2100, "Alpha Beta Alpha");
    put_w(&mut ctx, 0x2180, "beta");
    assert_eq!(StrChrW(&mut ctx, 0x2100, b'B' as u32), 0x2100 + 12);
    assert_eq!(StrChrIW(&mut ctx, 0x2100, b'b' as u32), 0x2100 + 12);
    assert_eq!(StrRChrW(&mut ctx, 0x2100, 0, b'A' as u32), 0x2100 + 22);
    assert_eq!(StrStrNIW(&mut ctx, 0x2100, 0x2180, 12), 0x2100 + 12);

    // StrCmpLogicalW.
    put_w(&mut ctx, 0x2200, "file2.txt");
    put_w(&mut ctx, 0x2240, "file10.txt");
    assert_eq!(StrCmpLogicalW(&mut ctx, 0x2200, 0x2240), -1);

    // StrToInt / StrToIntEx.
    put_a(&mut ctx, 0x2300, "-1099");
    assert_eq!(StrToIntA(&mut ctx, 0x2300), -1099);
    put_a(&mut ctx, 0x2310, "0x1A");
    assert!(StrToIntExA(&mut ctx, 0x2310, 1, 0x2320));
    assert_eq!(ctx.memory.read::<i32>(0x2320), 26);

    // StrDupA / StrDupW.
    put_a(&mut ctx, 0x2340, "dup_me");
    let dup = StrDupA(&mut ctx, 0x2340);
    assert_ne!(dup, 0);
    assert_eq!(ctx.memory.read_str(dup), "dup_me");
    crate::kernel32::LocalFree(&mut ctx, dup);

    // wnsprintfA (cdecl varargs via esp).
    put_a(&mut ctx, 0x2400, "val=%d hex=%04X str=%s");
    put_a(&mut ctx, 0x2440, "ok");
    let out_buf = 0x2500;
    let sp = 0x3000;
    ctx.cpu.regs.esp = sp;
    ctx.memory.write::<u32>(sp + 4, out_buf);
    ctx.memory.write::<i32>(sp + 8, 64);
    ctx.memory.write::<u32>(sp + 12, 0x2400);
    ctx.memory.write::<i32>(sp + 16, -7);
    ctx.memory.write::<u32>(sp + 20, 0x2a);
    ctx.memory.write::<u32>(sp + 24, 0x2440);
    let n = wnsprintfA(&mut ctx);
    assert_eq!(ctx.memory.read_str(out_buf), "val=-7 hex=002A str=ok");
    assert_eq!(n, 22);

    // wnsprintfW.
    put_w(&mut ctx, 0x2480, "n=%u");
    ctx.memory.write::<u32>(sp + 4, 0x2600);
    ctx.memory.write::<i32>(sp + 8, 16);
    ctx.memory.write::<u32>(sp + 12, 0x2480);
    ctx.memory.write::<u32>(sp + 16, 42);
    let nw = wnsprintfW(&mut ctx);
    assert_eq!(ctx.memory.read_wstr(0x2600).to_string_lossy(), "n=42");
    assert_eq!(nw, 4);

    // Blocker #1: huge format width/precision must not OOM; returns -1 and caps output.
    put_a(&mut ctx, 0x2400, "%999999999d");
    ctx.memory.write::<u32>(sp + 4, out_buf);
    ctx.memory.write::<i32>(sp + 8, 8);
    ctx.memory.write::<u32>(sp + 12, 0x2400);
    ctx.memory.write::<i32>(sp + 16, 1);
    assert_eq!(wnsprintfA(&mut ctx), -1);
    assert_eq!(ctx.memory.read_str(out_buf), "       ");

    put_a(&mut ctx, 0x2400, "%.999999999d");
    ctx.memory.write::<u32>(sp + 4, out_buf);
    ctx.memory.write::<i32>(sp + 8, 6);
    ctx.memory.write::<u32>(sp + 12, 0x2400);
    ctx.memory.write::<i32>(sp + 16, -1);
    assert_eq!(wnsprintfA(&mut ctx), -1);
    assert_eq!(ctx.memory.read_str(out_buf), "-0000");

    // Negative limit writes leading NUL and returns -1.
    crate::guest::write_bytes(&mut ctx.memory, out_buf, b"ABCD\0");
    assert_eq!(wvnsprintfA(&mut ctx, out_buf, -1, 0x2400, sp + 16), -1);
    assert_eq!(ctx.memory.read::<u8>(out_buf), 0);

    // Blocker #2: bounded string ops stop at limit without scanning past guest memory end.
    let mem_end = ctx.memory.bytes.len() as u32;
    let tail_a = mem_end - 4;
    crate::guest::write_bytes(&mut ctx.memory, tail_a, b"ABCD");
    put_a(&mut ctx, 0x2700, "ABCE");
    assert_eq!(StrCmpNA(&mut ctx, tail_a, 0x2700, 3), 0);
    assert_eq!(StrCmpNIA(&mut ctx, tail_a, 0x2700, 4), -1);
    assert_eq!(
        StrRChrA(&mut ctx, tail_a, tail_a + 3, b'B' as u32),
        tail_a + 1
    );
    put_a(&mut ctx, 0x2710, "bc");
    assert_eq!(StrRStrIA(&mut ctx, tail_a, tail_a + 4, 0x2710), tail_a + 1);

    let tail_w = mem_end - 8;
    let abcd_w: Vec<u8> = "ABCD".encode_utf16().flat_map(u16::to_le_bytes).collect();
    crate::guest::write_bytes(&mut ctx.memory, tail_w, &abcd_w);
    put_w(&mut ctx, 0x2720, "ABCE");
    assert_eq!(StrCmpNW(&mut ctx, tail_w, 0x2720, 3), 0);
    assert_eq!(StrCmpNIW(&mut ctx, tail_w, 0x2720, 4), -1);
    put_w(&mut ctx, 0x2740, "bc");
    assert_eq!(StrStrNIW(&mut ctx, tail_w, 0x2740, 4), tail_w + 2);
    assert_eq!(
        StrRChrW(&mut ctx, tail_w, tail_w + 6, b'C' as u32),
        tail_w + 4
    );
    assert_eq!(StrRStrIW(&mut ctx, tail_w, tail_w + 8, 0x2740), tail_w + 2);
    assert_eq!(StrCpyNW(&mut ctx, 0x2760, tail_w, 4), 0x2760);
    assert_eq!(ctx.memory.read_wstr(0x2760).to_string_lossy(), "ABC");

    // Arbitrary-length digit runs in StrCmpLogicalW (> u64::MAX).
    put_w(&mut ctx, 0x2800, "v99999999999999999999999991");
    put_w(&mut ctx, 0x2860, "v99999999999999999999999992");
    assert_eq!(StrCmpLogicalW(&mut ctx, 0x2800, 0x2860), -1);

    // Blocker #10: StrToInt* conformance (NULL out ptr, no whitespace/'+' in StrToInt, signed hex).
    put_a(&mut ctx, 0x2900, " 42");
    assert_eq!(StrToIntA(&mut ctx, 0x2900), 0);
    put_a(&mut ctx, 0x2900, "+42");
    assert_eq!(StrToIntA(&mut ctx, 0x2900), 0);
    put_w(&mut ctx, 0x2920, " 42");
    assert_eq!(StrToIntW(&mut ctx, 0x2920), 0);
    put_w(&mut ctx, 0x2920, "+42");
    assert_eq!(StrToIntW(&mut ctx, 0x2920), 0);

    put_a(&mut ctx, 0x2900, "123");
    assert!(!StrToIntExA(&mut ctx, 0x2900, 0, 0));
    assert!(!StrToInt64ExA(&mut ctx, 0x2900, 0, 0));
    put_w(&mut ctx, 0x2920, "123");
    assert!(!StrToIntExW(&mut ctx, 0x2920, 0, 0));
    assert!(!StrToInt64ExW(&mut ctx, 0x2920, 0, 0));

    put_a(&mut ctx, 0x2900, "+0x10");
    assert!(StrToIntExA(&mut ctx, 0x2900, 1, 0x2320));
    assert_eq!(ctx.memory.read::<i32>(0x2320), 16);
    put_a(&mut ctx, 0x2900, "-0x10");
    assert!(StrToIntExA(&mut ctx, 0x2900, 1, 0x2320));
    assert_eq!(ctx.memory.read::<i32>(0x2320), 16);
    put_a(&mut ctx, 0x2900, "\x0b+4");
    assert!(!StrToIntExA(&mut ctx, 0x2900, 0, 0x2320));
}

#[test]
fn shlwapi_path_helpers() {
    let mut ctx = crate::test_util::context();
    let p1 = 0x2000;
    let p2 = 0x2200;
    let out = 0x2400;

    // PathCanonicalizeA.
    put_a(&mut ctx, p1, "C:\\a\\b\\..\\c\\.\\file.txt");
    assert!(PathCanonicalizeA(&mut ctx, out, p1));
    assert_eq!(ctx.memory.read_str(out), "C:\\a\\c\\file.txt");

    // PathCombineA & PathAppendA.
    put_a(&mut ctx, p1, "C:\\dir");
    put_a(&mut ctx, p2, "sub\\item.bin");
    assert_eq!(PathCombineA(&mut ctx, out, p1, p2), out);
    assert_eq!(ctx.memory.read_str(out), "C:\\dir\\sub\\item.bin");

    put_a(&mut ctx, p1, "C:\\base");
    put_a(&mut ctx, p2, "..\\other\\x.dll");
    assert!(PathAppendA(&mut ctx, p1, p2));
    assert_eq!(ctx.memory.read_str(p1), "C:\\other\\x.dll");

    // PathAddBackslashA, PathRemoveExtensionA, PathRemoveFileSpecA.
    put_a(&mut ctx, p1, "C:\\dir\\file.exe");
    PathRemoveExtensionA(&mut ctx, p1);
    assert_eq!(ctx.memory.read_str(p1), "C:\\dir\\file");
    assert!(PathRemoveFileSpecA(&mut ctx, p1));
    assert_eq!(ctx.memory.read_str(p1), "C:\\dir");
    let end = PathAddBackslashA(&mut ctx, p1);
    assert_eq!(ctx.memory.read_str(p1), "C:\\dir\\");
    assert_eq!(end, p1 + 7);

    // Wide variants: PathFindFileNameW, PathFindExtensionW, PathIsUNCW, PathCombineW.
    put_w(&mut ctx, p1, "\\\\server\\share\\file.txt");
    assert!(PathIsUNCW(&mut ctx, p1));
    assert_eq!(PathFindFileNameW(&mut ctx, p1), p1 + 15 * 2);
    assert_eq!(PathFindExtensionW(&mut ctx, p1), p1 + 19 * 2);
    put_w(&mut ctx, p1, "D:\\top");
    put_w(&mut ctx, p2, "sub\\a.dat");
    assert_eq!(PathCombineW(&mut ctx, out, p1, p2), out);
    assert_eq!(
        ctx.memory.read_wstr(out).to_string_lossy(),
        "D:\\top\\sub\\a.dat"
    );

    // Blocker #10: UNC PathAppendA/W preserves UNC root; PathStripToRootW strips trailing '\\'.
    put_a(&mut ctx, p1, "C:\\dir");
    put_a(&mut ctx, p2, "\\\\server\\share");
    assert!(PathAppendA(&mut ctx, p1, p2));
    assert_eq!(ctx.memory.read_str(p1), "\\\\server\\share");

    put_w(&mut ctx, p1, "C:\\dir");
    put_w(&mut ctx, p2, "\\\\server\\share");
    assert!(PathAppendW(&mut ctx, p1, p2));
    assert_eq!(
        ctx.memory.read_wstr(p1).to_string_lossy(),
        "\\\\server\\share"
    );

    put_w(&mut ctx, p1, "\\\\server\\share\\sub\\file.txt");
    assert!(PathStripToRootW(&mut ctx, p1));
    assert_eq!(
        ctx.memory.read_wstr(p1).to_string_lossy(),
        "\\\\server\\share"
    );
}
