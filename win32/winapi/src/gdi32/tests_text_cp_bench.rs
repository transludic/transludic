//! Cost of the A text code-page lookup (issue 1671): GetTextExtentExPointA and GetTextMetricsA
//! on ANSI, DEFAULT and RUSSIAN Tahoma fonts, in ns per call. Ignored by default; run with
//! `cargo test -p winapi --lib --profile fast -- --ignored --nocapture text_cp_bench`.

use super::*;
use crate::test_util::context;

const FACE: u32 = 0x2000;
const TEXT: u32 = 0x3000;
const SIZE: u32 = 0x3100;
const TM: u32 = 0x3200;
const N: u32 = 20_000;

#[test]
#[ignore]
fn text_cp_bench() {
    let mut ctx = context();
    font::use_wine_fonts();
    crate::guest::write_bytes(&mut ctx.memory, FACE, b"Tahoma\0");
    crate::guest::write_bytes(&mut ctx.memory, TEXT, b"Hello, world 123");
    for (name, charset) in [("ANSI", 0u32), ("DEFAULT", 1), ("RUSSIAN", 204)] {
        let hdc = CreateCompatibleDC(&mut ctx, HDC::null());
        let f = CreateFontA(&mut ctx, 12, 0, 0, 0, 0, 0, 0, 0, charset, 0, 0, 0, 0, FACE);
        SelectObject(&mut ctx, hdc, f);
        let t = std::time::Instant::now();
        for _ in 0..N {
            assert!(GetTextExtentExPointA(
                &mut ctx, hdc, TEXT, 16, -1, 0, 0, SIZE
            ));
        }
        let extent = t.elapsed().as_nanos() / u128::from(N);
        let t = std::time::Instant::now();
        for _ in 0..N {
            assert!(GetTextMetricsA(&mut ctx, hdc, TM));
        }
        let metrics = t.elapsed().as_nanos() / u128::from(N);
        eprintln!(
            "text_cp_bench {name}: GetTextExtentExPointA {extent} ns, GetTextMetricsA {metrics} ns"
        );
    }
}
