//! Surface::to_rgba's per-format fast paths (rgba.rs, issue 2198) against the conversion they
//! replaced, kept here as the oracle: a pure refactor, so the expected bytes are the pre-change
//! behaviour's, for every 16-bit value of RGB565 and X1R5G5B5, random 24 and 32-bit pixels under
//! the common and unusual masks, and rows at odd pitches and widths.

use super::rgba::{Format, convert_rows, give_scratch, take_scratch};

/// The pre-issue-2198 conversion of Surface::to_rgba's 2..=4-byte arm, verbatim but for taking
/// the packed pixels, bytes per pixel and masks as arguments.
fn old_to_rgba(pixels: &[u8], bpp: usize, r: u32, g: u32, b: u32) -> Vec<u8> {
    let chan = |mask: u32, v: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let bits = (mask >> shift).count_ones();
        let x = (v & mask) >> shift;
        if bits >= 8 {
            (x >> bits.saturating_sub(8)) as u8
        } else {
            // Replicate the high bits into the low ones so full scale stays full.
            let mut out = x << 8u32.saturating_sub(bits);
            let mut have = bits;
            while have < 8 {
                out |= out >> have;
                have = have.saturating_mul(2);
            }
            out as u8
        }
    };
    let values: Vec<u32> = match bpp {
        2 => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[a, b]| u32::from_le_bytes([a, b, 0, 0]))
            .collect(),
        3 => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
            .collect(),
        _ => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&p| u32::from_le_bytes(p))
            .collect(),
    };
    let mut buf = Vec::with_capacity(values.len().saturating_mul(4));
    for v in values {
        buf.push(chan(r, v));
        buf.push(chan(g, v));
        buf.push(chan(b, v));
        buf.push(0xff);
    }
    buf
}

/// xorshift64: the same pseudo-random pixels every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// The new conversion of packed pixels (one row), with `out` starting dirty so a byte left
/// unwritten shows.
fn new_to_rgba(pixels: &[u8], bpp: usize, r: u32, g: u32, b: u32) -> Vec<u8> {
    let format = Format::new(bpp, r, g, b).expect("format");
    let mut out = vec![0xa5; 7];
    assert!(convert_rows(
        &format,
        std::iter::once(Some(pixels)),
        &mut out
    ));
    out
}

fn all_16bit() -> Vec<u8> {
    (0..=u16::MAX).flat_map(u16::to_le_bytes).collect()
}

#[test]
fn rgb565_every_value() {
    assert_eq!(Format::new(2, 0xf800, 0x07e0, 0x001f), Some(Format::Rgb565));
    let px = all_16bit();
    assert_eq!(
        new_to_rgba(&px, 2, 0xf800, 0x07e0, 0x001f),
        old_to_rgba(&px, 2, 0xf800, 0x07e0, 0x001f)
    );
}

#[test]
fn rgb555_every_value() {
    assert_eq!(Format::new(2, 0x7c00, 0x03e0, 0x001f), Some(Format::Rgb555));
    let px = all_16bit();
    assert_eq!(
        new_to_rgba(&px, 2, 0x7c00, 0x03e0, 0x001f),
        old_to_rgba(&px, 2, 0x7c00, 0x03e0, 0x001f)
    );
}

/// 16-bit masks without a loop of their own (BGR565, X4R4G4B4, A1R5G5B5 with alpha set, a
/// missing channel, a non-contiguous mask, masks past 16 bits) take the general path.
#[test]
fn other_16bit_masks_every_value() {
    let px = all_16bit();
    for (r, g, b) in [
        (0x001f, 0x07e0, 0xf800),
        (0x0f00, 0x00f0, 0x000f),
        (0x7c00, 0x03e0, 0x001f | 0x8000),
        (0xf800, 0, 0x001f),
        (0, 0, 0),
        (0xa500, 0x00f0, 0x0003),
        (0xffff, 0x00ff, 0xff00),
        (0x1_f800, 0xff_0000, 0x001f),
        (0x8000, 0x4000, 0x0001),
    ] {
        assert_eq!(
            new_to_rgba(&px, 2, r, g, b),
            old_to_rgba(&px, 2, r, g, b),
            "masks {r:#x} {g:#x} {b:#x}"
        );
    }
}

#[test]
fn wide_formats_random_pixels() {
    let mut rng = Rng(0x2198_2198_2198_2198);
    assert_eq!(
        Format::new(3, 0xff_0000, 0xff00, 0xff),
        Some(Format::Rgb888)
    );
    assert_eq!(
        Format::new(4, 0xff_0000, 0xff00, 0xff),
        Some(Format::Xrgb8888)
    );
    for bpp in [3usize, 4] {
        // 4099 pixels plus a partial one, which is dropped.
        let px = rng.bytes(4099 * bpp + bpp - 1);
        for (r, g, b) in [
            (0xff_0000, 0xff00, 0xff),
            (0xff, 0xff00, 0xff_0000),
            (0xff00_0000, 0xff_0000, 0xff00),
            (0x3ff0_0000, 0x000f_fc00, 0x0000_03ff),
            (0xffff_0000, 0, 0x0000_ffff),
            (0x00f0_0000, 0x0000_f000, 0x0000_00f0),
            (0xff_0000, 0x0f00, 0x3),
            (0xf0f0_0000, 0x0000_ff00, 0x0000_00ff),
            (0, 0, 0),
            (0xffff_ffff, 0x8000_0001, 0x7e),
        ] {
            assert_eq!(
                new_to_rgba(&px, bpp, r, g, b),
                old_to_rgba(&px, bpp, r, g, b),
                "bpp {bpp} masks {r:#x} {g:#x} {b:#x}"
            );
        }
    }
}

/// Which loop a format takes: the named ones, Wide when every channel has 8 bits or more (or
/// none), General otherwise.
#[test]
fn format_selection() {
    assert_eq!(
        Format::new(3, 0xff, 0xff00, 0xff_0000),
        Some(Format::Wide {
            bpp: 3,
            mask: [0xff, 0xff00, 0xff_0000],
            shift: [0, 8, 16],
        })
    );
    assert_eq!(
        Format::new(4, 0x3ff0_0000, 0x000f_fc00, 0),
        Some(Format::Wide {
            bpp: 4,
            mask: [0x3ff0_0000, 0x000f_fc00, 0],
            shift: [22, 12, 0],
        })
    );
    for (bpp, r, g, b) in [
        (2usize, 0x0f00u32, 0x00f0u32, 0x000fu32),
        (4, 0xff_0000, 0xff00, 0x7f),
        (2, 0x001f, 0x07e0, 0xf800),
    ] {
        assert!(
            matches!(Format::new(bpp, r, g, b), Some(Format::General { .. })),
            "{bpp} {r:#x} {g:#x} {b:#x}"
        );
    }
    for (bpp, want) in [(2usize, 2usize), (3, 3), (4, 4)] {
        let f = Format::new(bpp, 0x1, 0x2, 0x4).expect("format");
        assert_eq!(f.bytes_per_pixel(), want);
    }
    assert_eq!(Format::Rgb565.bytes_per_pixel(), 2);
    assert_eq!(Format::Rgb555.bytes_per_pixel(), 2);
    assert_eq!(Format::Rgb888.bytes_per_pixel(), 3);
    assert_eq!(Format::Xrgb8888.bytes_per_pixel(), 4);
}

/// The frame buffer handed back after a present comes back for the next frame, allocation and
/// all, and the larger of two handed back is the one kept.
#[test]
fn scratch_buffer_is_reused() {
    let _ = take_scratch();
    let big = Vec::<u8>::with_capacity(4096);
    let ptr = big.as_ptr();
    give_scratch(big);
    give_scratch(Vec::with_capacity(16));
    let back = take_scratch();
    assert_eq!(back.as_ptr(), ptr);
    assert!(back.capacity() >= 4096);
    // Taken: the next take is a fresh, empty buffer.
    assert_eq!(take_scratch().capacity(), 0);
    give_scratch(back);
    let again = take_scratch();
    assert_eq!(again.as_ptr(), ptr);
}

#[test]
fn unsupported_pixel_sizes() {
    for bpp in [0usize, 1, 5, 8] {
        assert_eq!(Format::new(bpp, 0xf800, 0x07e0, 0x001f), None, "{bpp}");
    }
}

/// Rows at a pitch past their bytes (as Surface::rgba_into reads them from guest memory)
/// convert as the old path did after packed_pixels joined them; a missing row is no frame.
#[test]
fn odd_pitches_and_widths() {
    let mut rng = Rng(0x0dd_0dd_0dd);
    let formats: [(usize, u32, u32, u32); 6] = [
        (2, 0xf800, 0x07e0, 0x001f),
        (2, 0x7c00, 0x03e0, 0x001f),
        (2, 0x0f00, 0x00f0, 0x000f),
        (3, 0xff_0000, 0xff00, 0xff),
        (4, 0xff_0000, 0xff00, 0xff),
        (4, 0x3ff0_0000, 0x000f_fc00, 0x0000_03ff),
    ];
    for (bpp, r, g, b) in formats {
        let format = Format::new(bpp, r, g, b).expect("format");
        for width in [1usize, 2, 3, 7, 63, 64, 333] {
            let row = width * bpp;
            for pad in [0usize, 1, 2, 3, 5, 8, 13] {
                let pitch = row + pad;
                for height in [0usize, 1, 2, 5] {
                    let mem = rng.bytes(pitch * height + 3);
                    let rows = (0..height).map(|y| mem.get(y * pitch..y * pitch + row));
                    let packed: Vec<u8> = rows.clone().flatten().flatten().copied().collect();
                    // The buffer is reused across sizes, as the frame's scratch buffer is.
                    let mut out = rng.bytes(height * 17);
                    assert!(convert_rows(&format, rows, &mut out));
                    assert_eq!(
                        out,
                        old_to_rgba(&packed, bpp, r, g, b),
                        "bpp {bpp} width {width} pitch {pitch} height {height}"
                    );
                }
            }
        }
        // A row past the end of memory: nothing to show, and the buffer is emptied.
        let mem = rng.bytes(64);
        let rows = [Some(&mem[..8]), None, Some(&mem[8..16])];
        let mut out = vec![1u8; 32];
        assert!(!convert_rows(&format, rows.into_iter(), &mut out));
        assert!(out.is_empty());
    }
}

/// The reused buffer keeps its allocation: once it has a frame's size, the next frame of that
/// size allocates nothing.
#[test]
fn reused_buffer_keeps_its_allocation() {
    let format = Format::new(2, 0xf800, 0x07e0, 0x001f).expect("format");
    let px = all_16bit();
    let mut out = Vec::new();
    assert!(convert_rows(
        &format,
        std::iter::once(Some(&px[..])),
        &mut out
    ));
    let ptr = out.as_ptr();
    assert!(convert_rows(
        &format,
        std::iter::once(Some(&px[..])),
        &mut out
    ));
    assert_eq!(out.as_ptr(), ptr);
    assert_eq!(out.len(), 65536 * 4);
}

/// Surface::frame hands the host a 16 or 32-bit surface's pixels as to_rgba converts them (the
/// old conversion's bytes), and Frame::recycle hands the buffer back for the next frame.
#[test]
fn frame_is_to_rgba_in_a_reused_buffer() {
    use super::ddraw::{Frame, surface_of};
    use super::tests_pitch::{DESC, OUT, SYSTEMMEMORY, clear, map, new_ddraw, rd, setup, wr};
    crate::test_util::in_own_process(
        concat!(module_path!(), "::frame_is_to_rgba_in_a_reused_buffer"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx);
            let mut rng = Rng(0xf4a3e);
            for (bits, r, g, b) in [
                (16u32, 0xf800u32, 0x07e0u32, 0x001fu32),
                (16, 0x7c00, 0x03e0, 0x001f),
                (32, 0xff_0000, 0xff00, 0xff),
            ] {
                let (w, h) = (5u32, 3u32);
                clear(ctx, DESC, 108);
                wr(ctx, DESC, 108);
                wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
                wr(ctx, DESC + 8, h);
                wr(ctx, DESC + 12, w);
                let pf = DESC + 72;
                wr(ctx, pf, 32);
                wr(ctx, pf + 4, 0x40); // DDPF_RGB
                wr(ctx, pf + 12, bits);
                wr(ctx, pf + 16, r);
                wr(ctx, pf + 20, g);
                wr(ctx, pf + 24, b);
                wr(ctx, DESC + 104, 0x40 | SYSTEMMEMORY); // OFFSCREENPLAIN
                assert_eq!(
                    super::IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0),
                    super::DD::OK
                );
                let s = rd(ctx, OUT);
                let (p, pitch) = map(ctx, s);
                let bpp = (bits / 8) as usize;
                let row = w as usize * bpp;
                // 5 pixels of 2 bytes are 10 of a 16-byte row: the frame skips the rest.
                assert!(pitch as usize > row, "{bits}: pitch {pitch}");
                let fill = rng.bytes(pitch as usize * h as usize);
                crate::guest::write_bytes(&mut ctx.memory, p, &fill);
                // Each row's first `row` bytes, at a stride of pitch (non-zero: above).
                let packed: Vec<u8> = (0..h as usize)
                    .flat_map(|y| fill[y * pitch as usize..][..row].iter().copied())
                    .collect();
                let want = old_to_rgba(&packed, bpp, r, g, b);
                let (surf, _) = surface_of(s).expect("surface");
                let surf = surf.borrow();
                let got = surf.to_rgba(&ctx.memory, &None).expect("to_rgba");
                assert_eq!(&*got, &want[..], "{bits}: to_rgba");
                let _ = take_scratch();
                let Some(Frame::Rgba(px)) = surf.frame(&ctx.memory, &None) else {
                    panic!("{bits}: no RGBA frame");
                };
                assert_eq!(&*px, &want[..], "{bits}: frame");
                Frame::Rgba(px).recycle();
                let back = take_scratch();
                assert!(back.capacity() >= want.len(), "{bits}: not recycled");
                give_scratch(back);
            }
        },
    );
}

/// `cargo test --release -p winapi tests_to_rgba::bench -- --ignored --nocapture`: ns per
/// 640x480 frame, old conversion vs new, for RGB565 and X8R8G8B8 (issue 2198's microbenchmark).
#[test]
#[ignore]
fn bench() {
    let mut rng = Rng(0xbe_4c4);
    for (bpp, r, g, b) in [
        (2usize, 0xf800u32, 0x07e0u32, 0x001fu32),
        (2, 0x7c00, 0x03e0, 0x001f),
        (3, 0xff_0000, 0xff00, 0xff),
        (4, 0xff_0000, 0xff00, 0xff),
        (2, 0x0f00, 0x00f0, 0x000f),
    ] {
        let px = rng.bytes(640 * 480 * bpp);
        let format = Format::new(bpp, r, g, b).expect("format");
        let frames = 200u32;
        let t = std::time::Instant::now();
        let mut sink = 0u64;
        for _ in 0..frames {
            let v = old_to_rgba(std::hint::black_box(&px), bpp, r, g, b);
            sink = sink.wrapping_add(v[v.len() / 2] as u64);
        }
        let old = t.elapsed() / frames;
        let mut out = Vec::new();
        let t = std::time::Instant::now();
        for _ in 0..frames {
            convert_rows(
                &format,
                std::iter::once(Some(std::hint::black_box(&px[..]))),
                &mut out,
            );
            sink = sink.wrapping_add(out[out.len() / 2] as u64);
        }
        let new = t.elapsed() / frames;
        println!(
            "to_rgba bench bpp {bpp} masks {r:#x}/{g:#x}/{b:#x} 640x480: old {old:?}/frame, new {new:?}/frame, {:.1}x ({sink})",
            old.as_secs_f64() / new.as_secs_f64()
        );
    }
}
