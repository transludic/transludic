//! GetSystemPaletteEntries on the true-colour display: Wine's dlls/gdi32/tests/palette.c
//! check_system_palette_entries (lines 203-291): 0 for the screen DC and for an invalid handle,
//! the entries filled from DEFAULT_PALETTE all the same (0-9 its first 10 colours, 246-255 its
//! last 10, black between).
// provenance: wine-data dlls/gdi32/tests/palette.c (ported checks: attribution only)

use runtime::Context;

use crate::gdi32::{self, HDC};

const DEFPAL: u32 = 0x3f_0000;
const ENTRIES: u32 = 0x3f_1000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn fill(ctx: &mut Context, at: u32, n: u32, byte: u8) {
    for i in 0..n {
        ctx.memory.write::<u8>(at + i, byte);
    }
}

/// check_system_palette_entries(hdc).
fn check(ctx: &mut Context, hdc: HDC) {
    fill(ctx, DEFPAL, 80, 0xaa);
    let stock = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE));
    assert_eq!(gdi32::GetPaletteEntries(ctx, stock, 0, 20, DEFPAL), 20);
    let defpal = |ctx: &Context, i: u32| ctx.memory.read::<u32>(DEFPAL + i * 4) & 0x00ff_ffff;
    let entry = |ctx: &Context, i: u32| ctx.memory.read::<u32>(ENTRIES + i * 4);
    // (start, count): the entry i of the output is system entry start + i.
    for (start, count) in [(0u32, 256u32), (0, 10), (10, 246), (246, 10)] {
        fill(ctx, ENTRIES, 1024, 0x55);
        assert_eq!(
            gdi32::GetSystemPaletteEntries(ctx, hdc, start, count, crate::Ptr::new(ENTRIES)),
            0,
            "start {start} count {count}"
        );
        for i in 0..count {
            let sys = start + i;
            let expect = match sys {
                0..=9 => defpal(ctx, sys),
                246..=255 => defpal(ctx, sys - 246 + 10),
                _ => 0,
            };
            assert_eq!(entry(ctx, i), expect, "start {start}, entry {i}");
        }
    }
}

#[test]
fn system_palette_entries_on_a_true_colour_display() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::system_palette_entries_on_a_true_colour_display"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // Wine's test runs it on GetDC(0) when RASTERCAPS has no RC_PALETTE.
            assert_eq!(
                gdi32::GetDeviceCaps(ctx, HDC::null(), Ok(gdi32::GetDeviceCapsArg::RASTERCAPS))
                    & 0x100,
                0
            );
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            check(ctx, hdc);
            check(ctx, HDC::from_raw(0xdead_beef));
            // objects.c: a NULL buffer or a start past 255 writes nothing; a range past 255 stops there.
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, hdc, 0, 256, crate::Ptr::new(0)),
                0
            );
            fill(ctx, ENTRIES, 1024, 0x55);
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, hdc, 256, 4, crate::Ptr::new(ENTRIES)),
                0
            );
            assert_eq!(entry_raw(ctx, 0), 0x5555_5555);
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, hdc, 250, 10, crate::Ptr::new(ENTRIES)),
                0
            );
            assert_eq!(entry_raw(ctx, 6), 0x5555_5555);
        },
    );
}

fn entry_raw(ctx: &Context, i: u32) -> u32 {
    ctx.memory.read::<u32>(ENTRIES + i * 4)
}
