// SPDX-License-Identifier: Apache-2.0
//! What the drawing calls leave in the bitmap CreateCompatibleBitmap makes for a memory DC with a
//! DIB section of 4, 8, 16 or 24 bits selected, and what CopyImage makes of such a section:
//! testdata/blit_sinks.wine.txt.
// provenance: clean (expected values: the recording)

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC, HGDIOBJ},
};

const RECORDED: &str = include_str!("testdata/blit_sinks.wine.txt");

const SECTION: u32 = 0x3f_0000;
const IMAGE: u32 = 0x3f_0800;
const BITS_OUT: u32 = 0x3f_1000;
const PIXELS: u32 = 0x3f_1100;
const VERTICES: u32 = 0x3f_1200;
const MESH: u32 = 0x3f_1300;
const OBJECT: u32 = 0x3f_2000;
const SRCCOPY: u32 = 0x00cc_0020;

/// 0x00RRGGBB: red, green, blue, white.
const FOUR: [u32; 4] = [0xff_0000, 0x00_ff00, 0x00_00ff, 0xff_ffff];

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx.cpu.regs.esp = 0x3e_0000;
    ctx
}

/// Writes a BITMAPINFO of 4 x `height` pixels; up to 8 bits its table is black, then FOUR, then
/// black.
fn info(ctx: &mut Context, at: u32, height: i32, bpp: u32) {
    let mut words = vec![40, 4, height as u32, bpp << 16 | 1, 0, 0, 0, 0, 0, 0];
    if bpp <= 8 {
        words.push(0);
        words.extend(FOUR);
        words.resize(10 + (1 << bpp), 0);
    }
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bytes));
}

struct Page {
    /// Holds a DIB section of the depth looked at.
    dc: HDC,
    section: HGDIOBJ,
    /// Holds a 32-bit one whose pixels are FOUR.
    source: HDC,
    image: HGDIOBJ,
}

fn page(ctx: &mut Context, bpp: u32) -> Page {
    for (at, v) in (PIXELS..).step_by(4).zip(FOUR) {
        ctx.memory.write::<u32>(at, v);
    }
    info(ctx, SECTION, -4, bpp);
    info(ctx, IMAGE, -1, 32);
    let made = |ctx: &mut Context, at: u32| {
        let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(at), 0, Ptr::new(BITS_OUT), 0, 0);
        assert!(!bmp.is_null());
        gdi32::SelectObject(ctx, dc, bmp);
        (dc, bmp)
    };
    let (dc, section) = made(ctx, SECTION);
    let (source, image) = made(ctx, IMAGE);
    let bits = ctx.memory.read::<u32>(BITS_OUT);
    for (at, v) in (bits..).step_by(4).zip(FOUR) {
        ctx.memory.write::<u32>(at, v);
    }
    Page {
        dc,
        section,
        source,
        image,
    }
}

fn drop_page(ctx: &mut Context, page: Page) {
    gdi32::DeleteDC(ctx, page.dc);
    gdi32::DeleteDC(ctx, page.source);
    gdi32::DeleteObject(ctx, page.section);
    gdi32::DeleteObject(ctx, page.image);
}

fn pixels(ctx: &mut Context, dc: HDC) -> String {
    (0..3)
        .map(|x| format!("{:06x}", gdi32::GetPixel(ctx, dc, x, 0)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// GetObject's (size, bits a pixel, width, height as the header has it).
fn describe(ctx: &mut Context, bmp: HGDIOBJ) -> (u32, u16, i32, i32) {
    assert!(crate::guest::fill(&mut ctx.memory, OBJECT, 84, 0));
    let size = gdi32::GetObjectW(ctx, bmp, 84, OBJECT);
    (
        size,
        ctx.memory.read::<u16>(OBJECT + 18),
        ctx.memory.read::<i32>(OBJECT + 4),
        ctx.memory.read::<i32>(OBJECT + 32),
    )
}

/// Draws with `call` into a new compatible bitmap of the page's section.
fn draw(ctx: &mut Context, page: &Page, call: &str) -> String {
    let like = gdi32::CreateCompatibleBitmap(ctx, page.dc, 4, 1);
    assert!(!like.is_null());
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let (bits, image) = (Ptr::new(PIXELS), Ptr::new(IMAGE));
    let mut old = HGDIOBJ::null();
    if call != "setdibits" {
        old = gdi32::SelectObject(ctx, dc, like);
    }
    let ret = match call {
        "bitblt" => i32::from(gdi32::BitBlt(
            ctx,
            dc,
            0,
            0,
            4,
            1,
            page.source,
            0,
            0,
            SRCCOPY,
        )),
        "stretchdibits" => {
            gdi32::StretchDIBits(ctx, dc, 0, 0, 4, 1, 0, 0, 4, 1, PIXELS, IMAGE, 0, SRCCOPY)
        }
        "setdibitstodevice" => {
            gdi32::SetDIBitsToDevice(ctx, dc, 0, 0, 4, 1, 0, 0, 0, 1, bits, image, 0) as i32
        }
        "setdibits" => {
            let lines = gdi32::SetDIBits(ctx, dc, like, 0, 1, bits, image, 0) as i32;
            old = gdi32::SelectObject(ctx, dc, like);
            lines
        }
        // Green is the colour left out.
        "transparentblt" => i32::from(gdi32::GdiTransparentBlt(
            ctx,
            dc,
            0,
            0,
            4,
            1,
            page.source,
            0,
            0,
            4,
            1,
            0x00_ff00,
        )),
        // AC_SRC_OVER, constant alpha 255.
        "alphablend" => i32::from(gdi32::GdiAlphaBlend(
            ctx,
            dc,
            0,
            0,
            4,
            1,
            page.source,
            0,
            0,
            4,
            1,
            0x00ff_0000,
        )),
        // Red at both ends, across the whole row.
        "gradient" => {
            for (at, v) in (VERTICES..)
                .step_by(4)
                .zip([0, 0, 0xff00, 0, 4, 1, 0xff00, 0])
            {
                ctx.memory.write::<u32>(at, v);
            }
            ctx.memory.write::<[u32; 2]>(MESH, [0, 1]);
            i32::from(gdi32::GdiGradientFill(ctx, dc, VERTICES, 2, MESH, 1, 0))
        }
        _ => panic!("no call {call}"),
    };
    let row = format!("ret={ret} {}", pixels(ctx, dc));
    gdi32::SelectObject(ctx, dc, old);
    gdi32::DeleteDC(ctx, dc);
    gdi32::DeleteObject(ctx, like);
    row
}

/// CopyImage of the page's section, no flags, to `size` (0: its own).
fn copy_image(ctx: &mut Context, page: &Page, sized: bool) -> String {
    gdi32::BitBlt(ctx, page.dc, 0, 0, 4, 1, page.source, 0, 0, SRCCOPY);
    let fresh = gdi32::CreateBitmap(ctx, 1, 1, 1, 1, 0);
    gdi32::SelectObject(ctx, page.dc, fresh);
    let (w, h) = if sized { (8, 4) } else { (0, 0) };
    let copy = crate::user32::CopyImage(ctx, page.section.to_raw(), 0, w, h, 0);
    assert_ne!(copy, 0);
    let copy = HGDIOBJ::from_raw(copy);
    let (size, bpp, width, _) = describe(ctx, copy);
    let row = if sized {
        format!("size={size} bpp={bpp} w={width}")
    } else {
        let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        gdi32::SelectObject(ctx, dc, copy);
        let row = format!("size={size} bpp={bpp} {}", pixels(ctx, dc));
        gdi32::DeleteDC(ctx, dc);
        row
    };
    gdi32::DeleteObject(ctx, copy);
    row
}

/// Runs the recorded rows `wanted` picks by their call and names every one that comes out
/// differently.
fn check(wanted: fn(&str) -> bool, run: fn(&mut Context, &Page, &str) -> String) {
    let mut ctx = setup();
    let mut wrong = Vec::new();
    let mut rows = 0;
    for (name, want) in RECORDED
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(": "))
    {
        let (call, bpp) = name.rsplit_once('_').unwrap();
        if !wanted(call) {
            continue;
        }
        rows += 1;
        let page = page(&mut ctx, bpp.parse().unwrap());
        let got = run(&mut ctx, &page, call);
        drop_page(&mut ctx, page);
        if got != want {
            wrong.push(format!("{name}: got {got}, recorded {want}"));
        }
    }
    assert_ne!(rows, 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_call_draws_into_a_compatible_dib_section() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::every_call_draws_into_a_compatible_dib_section"
        ),
        || {
            check(
                |call| !call.starts_with("copyimage") && call != "like",
                draw,
            );
        },
    );
}

#[test]
fn the_compatible_bitmap_is_a_dib_section_of_the_depth() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::the_compatible_bitmap_is_a_dib_section_of_the_depth"
        ),
        || {
            check(
                |call| call == "like",
                |ctx, page, _| {
                    let like = gdi32::CreateCompatibleBitmap(ctx, page.dc, 4, 1);
                    let (size, bpp, _, height) = describe(ctx, like);
                    gdi32::DeleteObject(ctx, like);
                    format!("size={size} bpp={bpp} height={height}")
                },
            );
        },
    );
}

#[test]
fn copy_image_of_a_dib_section_is_a_screen_depth_bitmap() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::copy_image_of_a_dib_section_is_a_screen_depth_bitmap"
        ),
        || {
            check(
                |call| call.starts_with("copyimage"),
                |ctx, page, call| copy_image(ctx, page, call == "copyimage_sized"),
            );
        },
    );
}
