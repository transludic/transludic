//! What GetObject returns of a pen for a 64-bit program at counts around the sizes of LOGPEN
//! (16) and EXTLOGPEN (32), and a pattern brush whose lbHatch has its upper half set (ticket
//! 3574). Recording: testdata/w64_review1.w64.wine.txt, whose rows the tests name.
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit))
#![cfg(feature = "x64")]

use runtime::Context;

use crate::gdi32::*;
use crate::test_util::{call_win64, in_own_process};

const BRUSH: u32 = 0x1_0000;
const STYLES: u32 = 0x1_0100;
const OUT: u32 = 0x1_0200;

const PS_NULL: u64 = 5;
const PS_GEOMETRIC: u64 = 0x1_0000;
const PS_USERSTYLE: u64 = 7;
const BS_SOLID: u32 = 0;
const BS_PATTERN: u32 = 3;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x10_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// Rows "<pen> count <count>: <returned>, written to <returned>" and "<pen> NULL: ...". The
/// rows that differ are listed together.
#[test]
fn get_object_of_a_pen_by_count_64() {
    in_own_process(
        concat!(module_path!(), "::get_object_of_a_pen_by_count_64"),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 2]>(BRUSH, [BS_SOLID, 0x0003_0201]);
            ctx.memory.write::<u64>(BRUSH + 8, 0);
            ctx.memory.write::<[u32; 2]>(STYLES, [5, 6]);
            let null = call_win64(&mut ctx, CreatePen_win64, &[PS_NULL, 0, 0]);
            let solid = call_win64(&mut ctx, CreatePen_win64, &[0, 3, 0x0003_0201]);
            let args = [PS_GEOMETRIC, 3, BRUSH.into(), 0, 0];
            let ext = call_win64(&mut ctx, ExtCreatePen_win64, &args);
            let args = [
                PS_GEOMETRIC | PS_USERSTYLE,
                3,
                BRUSH.into(),
                2,
                STYLES.into(),
            ];
            let user = call_win64(&mut ctx, ExtCreatePen_win64, &args);

            const COUNTS: [u32; 13] = [4, 15, 16, 20, 24, 27, 28, 29, 31, 32, 33, 40, 64];
            let table: [(&str, u64, u32, [u32; 13]); 4] = [
                (
                    "null pen",
                    null,
                    16,
                    [0, 0, 16, 16, 16, 16, 16, 16, 16, 32, 16, 16, 16],
                ),
                (
                    "solid pen",
                    solid,
                    16,
                    [0, 0, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16],
                ),
                (
                    "ext pen",
                    ext,
                    28,
                    [0, 0, 0, 0, 0, 0, 28, 28, 28, 28, 28, 28, 28],
                ),
                (
                    "user pen",
                    user,
                    36,
                    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 36, 36],
                ),
            ];
            let mut wrong = Vec::new();
            for (name, pen, size, row) in table {
                assert_ne!(pen, 0, "{name}");
                let got = call_win64(&mut ctx, GetObjectW_win64, &[pen, 0, 0]) as u32;
                if got != size {
                    wrong.push(format!("{name} NULL: {got}, recorded {size}"));
                }
                for (count, expected) in COUNTS.into_iter().zip(row) {
                    assert!(crate::guest::fill(&mut ctx.memory, OUT, 160, 0xcc));
                    let args = [pen, count.into(), OUT.into()];
                    let got = call_win64(&mut ctx, GetObjectW_win64, &args) as u32;
                    let written = crate::guest::bytes(&ctx.memory, OUT, 160)
                        .and_then(|b| b.iter().rposition(|&b| b != 0xcc))
                        .map_or(0, |last| last as u32 + 1);
                    if (got, written) != (expected, expected) {
                        wrong.push(format!(
                            "{name} count {count}: {got}, written to {written}, recorded {expected}"
                        ));
                    }
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        },
    );
}

/// Rows "pattern brush: 1" and "pattern brush, upper half set: 1": of a handle, a 64-bit
/// program's too, the lower 32 bits count.
#[test]
fn a_pattern_brush_ignores_the_handles_upper_half_64() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_pattern_brush_ignores_the_handles_upper_half_64"
        ),
        || {
            let mut ctx = setup();
            let bitmap = call_win64(&mut ctx, CreateBitmap_win64, &[32, 16, 1, 1, 0]);
            assert_ne!(bitmap, 0);
            ctx.memory.write::<[u32; 2]>(BRUSH, [BS_PATTERN, 0]);
            for (row, upper) in [
                ("pattern brush", 0u64),
                ("pattern brush, upper half set", 0x77_0000_0000),
            ] {
                ctx.memory.write::<u64>(BRUSH + 8, bitmap | upper);
                let brush = call_win64(&mut ctx, CreateBrushIndirect_win64, &[BRUSH.into()]);
                assert_ne!(brush, 0, "{row}");
            }
        },
    );
}

/// Recording testdata/w64_enum_fonts.w64.wine.txt: the callback gets all 8 bytes of lParam and
/// a readable LOGFONT, and its last answer is the result; 0 stops the enumeration.
// provenance: clean (recording testdata/w64_enum_fonts.w64.wine.txt (Wine 12, 64-bit))
#[test]
fn enum_font_families_callback_64() {
    use crate::test_util::{CALLBACK_64, ON_CALLBACK, SEEN_64};
    const BIG: u64 = 0x1122_3344_5566_7788;
    in_own_process(
        concat!(module_path!(), "::enum_font_families_callback_64"),
        || {
            let mut ctx = setup();
            for answer in [5u64, 0] {
                let calls = std::rc::Rc::new(std::cell::Cell::new(0));
                let seen = calls.clone();
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move |ctx, _, _| {
                        let lf = ctx.cpu64.regs.rcx as u32;
                        // lfFaceName is at 28 in a LOGFONTA.
                        assert_eq!(ctx.memory.read::<[u8; 7]>(lf + 28), *b"Tahoma\0");
                        seen.set(seen.get() + 1);
                        ctx.cpu64.regs.rax = answer;
                    }))
                });
                ctx.memory.write::<[u8; 60]>(BRUSH, [0; 60]);
                ctx.memory.write::<u8>(BRUSH + 23, 1); // lfCharSet: DEFAULT_CHARSET
                ctx.memory.write::<[u8; 6]>(BRUSH + 28, *b"Tahoma");
                let args = [0, u64::from(BRUSH), CALLBACK_64.into(), BIG, 0];
                let r = call_win64(&mut ctx, EnumFontFamiliesExA_win64, &args);
                assert_eq!(r as u32, answer as u32, "EnumFontFamiliesExA");
                assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 24), BIG);
                assert!(calls.get() >= 1);
                if answer == 0 {
                    assert_eq!(calls.get(), 1);
                }
                ctx.memory.write::<u64>(SEEN_64 + 24, 0);
                let args = [0, u64::from(BRUSH) + 28, CALLBACK_64.into(), BIG];
                let r = call_win64(&mut ctx, EnumFontFamiliesA_win64, &args);
                assert_eq!(r as u32, answer as u32, "EnumFontFamiliesA");
                assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 24), BIG);
            }
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        },
    );
}
