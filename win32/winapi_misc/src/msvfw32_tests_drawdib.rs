//! DrawDibOpen/Begin/Draw/End/Close tests (Wine: dlls/msvfw32/tests/drawdib.c).

use runtime::Context;

use super::*;
use crate::{Ptr, gdi32, kernel32};

const BUF: u32 = 0x3f_0000;
const SRC_BMI: u32 = BUF + 0x1000;
const SRC_BITS: u32 = BUF + 0x2000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn write_bmi32(ctx: &mut Context, addr: u32, w: i32, h: i32, size_image: u32, comp: u32) {
    let mut bi = Vec::new();
    for v in [40u32, w as u32, h as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    for v in [comp, size_image, 0, 0, 0, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bi));
}

#[test]
fn drawdib_lifecycle_and_validation() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::drawdib_lifecycle_and_validation"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            // Invalid handles fail cleanly.
            assert!(!DrawDibClose(ctx, 0));
            assert!(!DrawDibEnd(ctx, 0));
            assert!(!DrawDibBegin(ctx, 0x9999, 0, -1, -1, SRC_BMI, 16, 12, 0));

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);
            assert_ne!(dst_bits, 0);

            // Reject negative/zero width/height and compressed DIBs.
            for (w, h, comp) in [
                (16, -12, 0),
                (-16, 12, 0),
                (-16, -12, 0),
                (0, 0, 0),
                (0, 12, 0),
                (16, 0, 0),
                (16, 12, u32::from_le_bytes(*b"cvid")),
            ] {
                write_bmi32(ctx, SRC_BMI, w, h, 0, comp);
                assert!(
                    !DrawDibDraw(
                        ctx,
                        hdd,
                        hdc.to_raw(),
                        0,
                        0,
                        -1,
                        -1,
                        SRC_BMI,
                        SRC_BITS,
                        0,
                        0,
                        w,
                        h,
                        0
                    ),
                    "expected failure for ({w}, {h}, comp={comp:#x})"
                );
            }

            assert!(DrawDibEnd(ctx, hdd));
            assert!(DrawDibClose(ctx, hdd));
            assert!(!DrawDibClose(ctx, hdd));
        },
    );
}

#[test]
fn drawdib_draw_copies_pixels_and_ignores_bi_size_image() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::drawdib_draw_copies_pixels_and_ignores_bi_size_image"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            // 16x12 bottom-up destination DIBSection.
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);

            let src_data = vec![0x88u8; 16 * 12 * 4];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &src_data
            ));

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);

            // Half-height (16x6) DIB with zero, insufficient (4), and oversized biSizeImage
            // must all draw identically into the top 6 rows (stored rows 6..12 in bottom-up dst).
            for size_image in [0u32, 4, 16 * 12 * 4] {
                let ff = vec![0xffu8; 16 * 12 * 4];
                assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
                write_bmi32(ctx, SRC_BMI, 16, 6, size_image, 0);
                assert!(DrawDibDraw(
                    ctx,
                    hdd,
                    hdc.to_raw(),
                    0,
                    0,
                    -1,
                    -1,
                    SRC_BMI,
                    SRC_BITS,
                    0,
                    0,
                    16,
                    6,
                    0
                ));
                let out = crate::guest::bytes(&ctx.memory, dst_bits, 16 * 12 * 4).unwrap();
                // Bottom 6 rows of bottom-up dst (stored bytes 0..6*64) remain 0xff.
                assert!(
                    out[..6 * 64].iter().all(|&b| b == 0xff),
                    "size_image={size_image}: bottom rows overwritten"
                );
                // Top 6 rows of bottom-up dst (stored bytes 6*64..12*64) become 0x88.
                assert!(
                    out[6 * 64..].iter().all(|&b| b == 0x88),
                    "size_image={size_image}: top rows not drawn"
                );
            }

            assert!(DrawDibClose(ctx, hdd));
        },
    );
}

#[test]
fn drawdib_flags_update_and_per_axis_default_extents() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::drawdib_flags_update_and_per_axis_default_extents"
        ),
        || {
            // Verify standard VFW flag values (DDF_BUFFER = 0x40, DDF_NOTKEYFRAME = 0x400).
            assert_eq!(DDF_BUFFER, 0x0040);
            assert_eq!(DDF_NOTKEYFRAME, 0x0400);
            assert_ne!(DDF_BUFFER, DDF_SAME_HDC);

            let mut ctx = setup();
            let ctx = &mut ctx;

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);

            let src_data = vec![0x55u8; 16 * 12 * 4];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &src_data
            ));
            write_bmi32(ctx, SRC_BMI, 16, 6, 0, 0);

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);

            // Initial draw with DDF_BUFFER | DDF_NOTKEYFRAME.
            let ff = vec![0xffu8; 16 * 12 * 4];
            assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                16,
                6,
                SRC_BMI,
                SRC_BITS,
                0,
                0,
                16,
                6,
                DDF_BUFFER | DDF_NOTKEYFRAME
            ));

            // Clear destination and repaint using DDF_UPDATE with zeroed extents and NULL
            // lpbi/lpBits: must reuse saved extents without re-invoking DrawDibBegin.
            assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                DDF_UPDATE
            ));
            let out = crate::guest::bytes(&ctx.memory, dst_bits, 16 * 12 * 4).unwrap();
            assert!(
                out.get(..6 * 64)
                    .is_some_and(|s| s.iter().all(|&b| b == 0xff)),
                "DDF_UPDATE overwrote bottom rows"
            );
            assert!(
                out.get(6 * 64..)
                    .is_some_and(|s| s.iter().all(|&b| b == 0x55)),
                "DDF_UPDATE did not reuse saved extents"
            );

            // Independent per-axis -1 extents: dxDst = -1 with explicit dyDst = 6,
            // and explicit dxSrc = 8 with dySrc = -1.
            assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                -1,
                6,
                SRC_BMI,
                SRC_BITS,
                0,
                0,
                8,
                -1,
                0
            ));
            let out = crate::guest::bytes(&ctx.memory, dst_bits, 16 * 12 * 4).unwrap();
            // Top-left pixel (row 11 in bottom-up storage, col 0) is drawn (0x55).
            assert_eq!(out.get(11 * 64..11 * 64 + 4), Some(&[0x55; 4][..]));
            // Top-right half (row 11, col 8) was not covered because dxDst resolved to dxSrc=8.
            assert_eq!(
                out.get(11 * 64 + 8 * 4..11 * 64 + 9 * 4),
                Some(&[0xff; 4][..])
            );

            assert!(DrawDibClose(ctx, hdd));
        },
    );
}

#[test]
fn drawdib_update_uses_owned_frame_copy_and_failed_begin_ends_session() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::drawdib_update_uses_owned_frame_copy_and_failed_begin_ends_session"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);

            let src_data = vec![0x33u8; 16 * 6 * 4];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &src_data
            ));
            write_bmi32(ctx, SRC_BMI, 16, 6, 0, 0);

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                16,
                6,
                SRC_BMI,
                SRC_BITS,
                0,
                0,
                16,
                6,
                0
            ));

            // N5: overwrite caller's header and pixel buffers with garbage before DDF_UPDATE;
            // DrawDibDraw must repaint from its own saved copy of the frame.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BMI,
                &[0; 40]
            ));
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &[0xaa; 16 * 6 * 4]
            ));
            let ff = vec![0xffu8; 16 * 12 * 4];
            assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                DDF_UPDATE
            ));
            let out = crate::guest::bytes(&ctx.memory, dst_bits, 16 * 12 * 4).unwrap();
            assert!(
                out.get(..6 * 64)
                    .is_some_and(|s| s.iter().all(|&b| b == 0xff)),
                "DDF_UPDATE overwrote bottom rows"
            );
            assert!(
                out.get(6 * 64..)
                    .is_some_and(|s| s.iter().all(|&b| b == 0x33)),
                "DDF_UPDATE read mutated caller buffer instead of owned frame copy"
            );

            // N22: a failing DrawDibBegin ends the earlier active session first (matching Wine).
            write_bmi32(ctx, SRC_BMI, 16, -6, 0, 0); // inverted DIB -> rejected
            assert!(!DrawDibBegin(
                ctx,
                hdd,
                hdc.to_raw(),
                16,
                6,
                SRC_BMI,
                16,
                6,
                0
            ));
            // Earlier session must no longer be active: DDF_UPDATE with NULL lpbi fails.
            assert!(!DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                DDF_UPDATE
            ));

            assert!(DrawDibClose(ctx, hdd));
        },
    );
}

#[test]
fn drawdib_rejects_huge_headers_and_reuses_or_frees_frame_buffer() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::drawdib_rejects_huge_headers_and_reuses_or_frees_frame_buffer"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);

            // AA5: huge/damaged headers (>= 2 GiB or 32-bit overflow) must return FALSE cleanly
            // without panicking or aborting in DrawDibBegin or DrawDibDraw.
            for (w, h) in [
                (20_000, 30_000), // 2.4 GB at 32bpp (> 2 GiB, < 4 GiB)
                (16_384, 32_768), // 2.0 GiB exact
                (65_536, 65_536), // 16 GiB (> 4 GiB)
            ] {
                write_bmi32(ctx, SRC_BMI, w, h, 0, 0);
                assert!(
                    !DrawDibBegin(ctx, hdd, hdc.to_raw(), 16, 12, SRC_BMI, w, h, 0),
                    "DrawDibBegin should refuse {w}x{h} 32bpp"
                );
                assert!(
                    !DrawDibDraw(
                        ctx,
                        hdd,
                        hdc.to_raw(),
                        0,
                        0,
                        16,
                        12,
                        SRC_BMI,
                        SRC_BITS,
                        0,
                        0,
                        w,
                        h,
                        0
                    ),
                    "DrawDibDraw should refuse {w}x{h} 32bpp"
                );
            }

            // AA14: DrawDibBegin does not pre-allocate saved_bits; subsequent same-size frames
            // reuse the existing buffer allocation; DrawDibEnd frees its capacity.
            write_bmi32(ctx, SRC_BMI, 16, 6, 0, 0);
            assert!(DrawDibBegin(
                ctx,
                hdd,
                hdc.to_raw(),
                16,
                6,
                SRC_BMI,
                16,
                6,
                0
            ));
            assert_eq!(
                drawdib_lock()
                    .entries
                    .get(&hdd)
                    .map(|e| e.saved_bits.capacity()),
                Some(0),
                "DrawDibBegin must not eagerly allocate saved_bits"
            );

            let frame1 = vec![0x44u8; 16 * 6 * 4];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &frame1
            ));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                16,
                6,
                SRC_BMI,
                SRC_BITS,
                0,
                0,
                16,
                6,
                0
            ));
            let ptr1 = drawdib_lock()
                .entries
                .get(&hdd)
                .map(|e| e.saved_bits.as_ptr() as usize);
            let frame2 = vec![0x77u8; 16 * 6 * 4];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &frame2
            ));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                16,
                6,
                SRC_BMI,
                SRC_BITS,
                0,
                0,
                16,
                6,
                0
            ));
            let ptr2 = drawdib_lock()
                .entries
                .get(&hdd)
                .map(|e| e.saved_bits.as_ptr() as usize);
            assert_eq!(ptr1, ptr2, "same-size DrawDibDraw must reuse saved_bits");

            // DDF_UPDATE stages directly into guest memory and paints frame2 (0x77).
            let ff = vec![0xffu8; 16 * 12 * 4];
            assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
            assert!(DrawDibDraw(
                ctx,
                hdd,
                hdc.to_raw(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                DDF_UPDATE
            ));
            let out = crate::guest::bytes(&ctx.memory, dst_bits, 16 * 12 * 4).unwrap();
            assert!(
                out.get(6 * 64..)
                    .is_some_and(|s| s.iter().all(|&b| b == 0x77))
            );

            // DrawDibEnd frees the buffer capacity (Vec::new()).
            assert!(DrawDibEnd(ctx, hdd));
            assert_eq!(
                drawdib_lock()
                    .entries
                    .get(&hdd)
                    .map(|e| (e.saved_bmi.capacity(), e.saved_bits.capacity())),
                Some((0, 0)),
                "DrawDibEnd must release saved_bmi and saved_bits capacity"
            );

            assert!(DrawDibClose(ctx, hdd));
        },
    );
}
