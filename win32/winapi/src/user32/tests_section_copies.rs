// SPDX-License-Identifier: Apache-2.0
//! CopyImage of 1- and 16-bit DIB sections, and DrawIconEx into a DIB section that was deleted
//! while it is selected: testdata/draw_more.wine.txt.
// provenance: clean (expected values: the recording)

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC, HGDIOBJ},
    test_util::in_own_process,
    user32::*,
};

const RECORDED: &str = include_str!("testdata/draw_more.wine.txt");

const INFO: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const MASK: u32 = 0x3f_1100;
const COLOURS: u32 = 0x3f_1200;
const ICON: u32 = 0x3f_1300;
const OBJECT: u32 = 0x3f_2000;
const LR_COPYRETURNORG: u32 = 0x4;
const DI_NORMAL: u32 = 0x3;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx.cpu.regs.esp = 0x3e_0000;
    ctx
}

fn recorded(name: &str) -> &'static str {
    RECORDED
        .lines()
        .filter_map(|l| l.split_once(": "))
        .find(|(n, _)| *n == name)
        .map(|(_, want)| want)
        .unwrap()
}

/// A top-down section of 4 x 1 pixels whose table starts with `table` (0x00RRGGBB), and where
/// its bits are.
fn section(ctx: &mut Context, bpp: u32, table: [u32; 2]) -> (HGDIOBJ, u32) {
    let words = [40, 4, 1u32.wrapping_neg(), bpp << 16 | 1, 0, 0, 0, 0, 0, 0];
    let bytes: Vec<u8> = words
        .into_iter()
        .chain(table)
        .flat_map(u32::to_le_bytes)
        .collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, INFO, &bytes));
    let bmp = gdi32::CreateDIBSection(
        ctx,
        HDC::null(),
        Ptr::new(INFO),
        0,
        Ptr::new(BITS_OUT),
        0,
        0,
    );
    assert!(!bmp.is_null());
    (bmp, ctx.memory.read::<u32>(BITS_OUT))
}

/// CopyImage at the section's own size: whether the section itself came back, the bits a pixel,
/// and the first two pixels.
fn copy(ctx: &mut Context, bpp: u32, table: [u32; 2], flags: u32) -> String {
    let (bmp, bits) = section(ctx, bpp, table);
    ctx.memory.write::<u8>(bits, 0x50);
    let copy = CopyImage(ctx, bmp.to_raw(), 0, 0, 0, flags);
    assert_ne!(copy, 0);
    let made = HGDIOBJ::from_raw(copy);
    assert!(crate::guest::fill(&mut ctx.memory, OBJECT, 24, 0));
    gdi32::GetObjectW(ctx, made, 24, OBJECT);
    let depth = ctx.memory.read::<u16>(OBJECT + 18);
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    gdi32::SelectObject(ctx, dc, made);
    let row = format!(
        "same={} bpp={depth} {:06x} {:06x}",
        i32::from(made == bmp),
        gdi32::GetPixel(ctx, dc, 0, 0),
        gdi32::GetPixel(ctx, dc, 1, 0)
    );
    gdi32::DeleteDC(ctx, dc);
    row
}

#[test]
fn copies_of_sections() {
    in_own_process(concat!(module_path!(), "::copies_of_sections"), || {
        let ctx = &mut setup();
        let mut wrong = Vec::new();
        for (name, bpp, table, flags) in [
            ("copy_black_white", 1, [0, 0xff_ffff], 0),
            ("copy_two_colours", 1, [0xff_0000, 0x00_ff00], 0),
            ("copy_returnorg_16", 16, [0, 0], LR_COPYRETURNORG),
        ] {
            let got = copy(ctx, bpp, table, flags);
            if got != recorded(name) {
                wrong.push(format!("{name}: got {got}, recorded {}", recorded(name)));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// Deleting a selected bitmap waits until it is no longer selected; drawing into it doesn't
/// end that.
fn deleted_section(name: &str, bpp: u32) {
    let ctx = &mut setup();
    // An opaque white icon.
    assert!(crate::guest::fill(&mut ctx.memory, MASK, 32, 0));
    assert!(crate::guest::fill(&mut ctx.memory, COLOURS, 128, 0xff));
    let mask = gdi32::CreateBitmap(ctx, 4, 1, 1, 1, MASK).to_raw();
    let colour = gdi32::CreateBitmap(ctx, 4, 1, 1, 32, COLOURS).to_raw();
    ctx.memory.write(ICON, [1u32, 0, 0, mask, colour]);
    let icon = CreateIconIndirect(ctx, ICON);
    assert_ne!(icon, 0);

    let (bmp, _) = section(ctx, bpp, [0, 0]);
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    gdi32::SelectObject(ctx, dc, bmp);
    let deleted = gdi32::DeleteObject(ctx, bmp);
    let drawn = DrawIconEx(ctx, dc, 0, 0, icon, 4, 1, 0, 0, DI_NORMAL);
    let got = format!(
        "deleted={} drawn={} size={} pixel={:06x}",
        i32::from(deleted),
        i32::from(drawn),
        gdi32::GetObjectA(ctx, bmp, 24, OBJECT),
        gdi32::GetPixel(ctx, dc, 0, 0)
    );
    assert_eq!(got, recorded(name));
}

#[test]
fn an_icon_drawn_into_a_deleted_section_still_selected() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_icon_drawn_into_a_deleted_section_still_selected"
        ),
        || deleted_section("deleted_section_16", 16),
    );
}
