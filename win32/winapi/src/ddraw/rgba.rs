//! 16, 24 and 32-bit surface pixels to the RGBA the host shows (Surface::to_rgba, issue 2198).
//!
//! Each channel is read by the surface's channel mask and scaled to 8 bits: a channel of 8 bits
//! or more keeps its top 8, a narrower one has its high bits replicated into the low ones so full
//! scale stays full (5 bits: `x << 3 | x >> 2`, 6 bits: `x << 2 | x >> 4`). That is GDI's rule as
//! Wine's dlls/win32u/dibdrv/primitives.c converts 16-bit DIBs to 32 (convert_to_8888, get_field).
//! wined3d's CPU converter (dlls/wined3d/surface.c convert_r5g6b5_x8r8g8b8) rounds x * 255 / 31
//! (or 63) from tables instead, one apart at 5-bit 3, 7, 24, 28 and 6-bit 11..=15, 48..=52
//! (tests_to_rgba.rs pins both). The masks are worked out once per frame
//! (`Format::new`), and the common formats (RGB565, X1R5G5B5, R8G8B8, X8R8G8B8) have loops of
//! their own; any other masks take the general per-channel path. The output is R, G, B, 0xff
//! per pixel (ABGR8888 in byte order).

/// One channel mask, worked out for the general path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Chan {
    mask: u32,
    shift: u32,
    bits: u32,
}

impl Chan {
    fn new(mask: u32) -> Chan {
        if mask == 0 {
            return Chan {
                mask: 0,
                shift: 0,
                bits: 0,
            };
        }
        let shift = mask.trailing_zeros();
        Chan {
            mask,
            shift,
            bits: (mask >> shift).count_ones(),
        }
    }

    /// The channel's value scaled to 8 bits.
    #[inline(always)]
    fn get(self, v: u32) -> u8 {
        if self.mask == 0 {
            return 0;
        }
        let x = (v & self.mask) >> self.shift;
        if self.bits >= 8 {
            (x >> self.bits.saturating_sub(8)) as u8
        } else {
            // Replicate the high bits into the low ones so full scale stays full.
            let mut out = x << 8u32.saturating_sub(self.bits);
            let mut have = self.bits;
            while have < 8 {
                out |= out >> have;
                have = have.saturating_mul(2);
            }
            out as u8
        }
    }

    /// For a channel of 8 bits or more (or none): the shift that leaves its top 8 bits in the
    /// low byte of `v & mask` (Chan::get's `x >> (bits - 8)` folded into the mask's shift).
    fn wide_shift(self) -> Option<u32> {
        if self.mask == 0 {
            Some(0)
        } else if self.bits >= 8 {
            Some(self.shift.saturating_add(self.bits).saturating_sub(8))
        } else {
            None
        }
    }
}

/// A surface format's conversion, chosen once per frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Format {
    /// 16 bits, R 0xf800, G 0x07e0, B 0x001f.
    Rgb565,
    /// 16 bits, R 0x7c00, G 0x03e0, B 0x001f (X1R5G5B5).
    Rgb555,
    /// 24 bits, R 0xff0000, G 0xff00, B 0xff.
    Rgb888,
    /// 32 bits, R 0xff0000, G 0xff00, B 0xff (X8R8G8B8 / A8R8G8B8).
    Xrgb8888,
    /// 2, 3 or 4 bytes whose channels all have 8 bits or more (or none): each is
    /// `(v & mask) >> shift`'s low byte.
    Wide {
        bpp: usize,
        mask: [u32; 3],
        shift: [u32; 3],
    },
    /// Any other masks: Chan::get per channel.
    General { bpp: usize, chans: [Chan; 3] },
}

impl Format {
    /// The conversion for `bpp` (2, 3 or 4) bytes per pixel and these R, G, B masks; None for
    /// another pixel size.
    pub(super) fn new(bpp: usize, r: u32, g: u32, b: u32) -> Option<Format> {
        if !(2..=4).contains(&bpp) {
            return None;
        }
        Some(match (bpp, r, g, b) {
            (2, 0xf800, 0x07e0, 0x001f) => Format::Rgb565,
            (2, 0x7c00, 0x03e0, 0x001f) => Format::Rgb555,
            (3, 0xff_0000, 0xff00, 0xff) => Format::Rgb888,
            (4, 0xff_0000, 0xff00, 0xff) => Format::Xrgb8888,
            _ => {
                let (cr, cg, cb) = (Chan::new(r), Chan::new(g), Chan::new(b));
                match (cr.wide_shift(), cg.wide_shift(), cb.wide_shift()) {
                    (Some(sr), Some(sg), Some(sb)) => Format::Wide {
                        bpp,
                        mask: [r, g, b],
                        shift: [sr, sg, sb],
                    },
                    _ => Format::General {
                        bpp,
                        chans: [cr, cg, cb],
                    },
                }
            }
        })
    }

    pub(super) fn bytes_per_pixel(&self) -> usize {
        match *self {
            Format::Rgb565 | Format::Rgb555 => 2,
            Format::Rgb888 => 3,
            Format::Xrgb8888 => 4,
            Format::Wide { bpp, .. } | Format::General { bpp, .. } => bpp,
        }
    }

    /// Convert `src`'s whole pixels into `out`, 4 bytes each; a partial pixel at the end of
    /// `src` is dropped, and `out` past the pixels converted is left as it was.
    pub(super) fn convert(&self, src: &[u8], out: &mut [u8]) {
        let out = out.as_chunks_mut::<4>().0;
        match *self {
            // Each pixel is built as one little-endian u32 (R in the low byte), a form the
            // compiler vectorizes; [r, g, b, 0xff] arrays per byte did not (2-3x slower).
            // 5 bits widen as x << 3 | x >> 5 of that (= x << 3 | x >> 2), 6 as x << 2 | x >> 6.
            Format::Rgb565 => {
                for (d, &s) in out.iter_mut().zip(src.as_chunks::<2>().0) {
                    let v = u16::from_le_bytes(s) as u32;
                    let r = (v >> 8) & 0xf8;
                    let g = (v >> 3) & 0xfc;
                    let b = (v << 3) & 0xf8;
                    let (r, g, b) = (r | r >> 5, g | g >> 6, b | b >> 5);
                    *d = (r | g << 8 | b << 16 | 0xff00_0000).to_le_bytes();
                }
            }
            Format::Rgb555 => {
                for (d, &s) in out.iter_mut().zip(src.as_chunks::<2>().0) {
                    let v = u16::from_le_bytes(s) as u32;
                    let r = (v >> 7) & 0xf8;
                    let g = (v >> 2) & 0xf8;
                    let b = (v << 3) & 0xf8;
                    let (r, g, b) = (r | r >> 5, g | g >> 5, b | b >> 5);
                    *d = (r | g << 8 | b << 16 | 0xff00_0000).to_le_bytes();
                }
            }
            Format::Rgb888 => {
                for (d, &[b, g, r]) in out.iter_mut().zip(src.as_chunks::<3>().0) {
                    *d = [r, g, b, 0xff];
                }
            }
            Format::Xrgb8888 => {
                for (d, &s) in out.iter_mut().zip(src.as_chunks::<4>().0) {
                    let v = u32::from_le_bytes(s);
                    *d = ((v >> 16) & 0xff | v & 0xff00 | (v & 0xff) << 16 | 0xff00_0000)
                        .to_le_bytes();
                }
            }
            Format::Wide {
                bpp,
                mask: [mr, mg, mb],
                shift: [sr, sg, sb],
            } => {
                let one = |v: u32| -> [u8; 4] {
                    let (r, g, b) = (
                        (v & mr) >> sr & 0xff,
                        (v & mg) >> sg & 0xff,
                        (v & mb) >> sb & 0xff,
                    );
                    (r | g << 8 | b << 16 | 0xff00_0000).to_le_bytes()
                };
                for_each_pixel(bpp, src, out, one);
            }
            Format::General {
                bpp,
                chans: [cr, cg, cb],
            } => {
                let one = |v: u32| -> [u8; 4] { [cr.get(v), cg.get(v), cb.get(v), 0xff] };
                for_each_pixel(bpp, src, out, one);
            }
        }
    }
}

/// Each whole `bpp`-byte pixel of `src` as a little-endian u32, through `f` into `out`.
#[inline(always)]
fn for_each_pixel(bpp: usize, src: &[u8], out: &mut [[u8; 4]], f: impl Fn(u32) -> [u8; 4]) {
    match bpp {
        2 => {
            for (d, &[a, b]) in out.iter_mut().zip(src.as_chunks::<2>().0) {
                *d = f(u32::from_le_bytes([a, b, 0, 0]));
            }
        }
        3 => {
            for (d, &[a, b, c]) in out.iter_mut().zip(src.as_chunks::<3>().0) {
                *d = f(u32::from_le_bytes([a, b, c, 0]));
            }
        }
        _ => {
            for (d, &p) in out.iter_mut().zip(src.as_chunks::<4>().0) {
                *d = f(u32::from_le_bytes(p));
            }
        }
    }
}

/// Convert rows of pixels (each `None` when it isn't readable) into `out`, resized to 4 bytes per
/// whole pixel; false, with `out` cleared, when a row is missing. `out` keeps its allocation, so a
/// buffer reused frame after frame costs no allocation and no clearing once it has the size.
pub(super) fn convert_rows<'m>(
    format: &Format,
    rows: impl ExactSizeIterator<Item = Option<&'m [u8]>> + Clone,
    out: &mut Vec<u8>,
) -> bool {
    let bpp = format.bytes_per_pixel();
    let mut total = 0usize;
    for row in rows.clone() {
        let Some(row) = row else {
            out.clear();
            return false;
        };
        total = total.saturating_add(row.len().checked_div(bpp).unwrap_or(0).saturating_mul(4));
    }
    out.resize(total, 0);
    let mut at = 0usize;
    for row in rows.flatten() {
        let n = row.len().checked_div(bpp).unwrap_or(0).saturating_mul(4);
        let end = at.saturating_add(n);
        if let Some(dst) = out.get_mut(at..end) {
            format.convert(row, dst);
        }
        at = end;
    }
    true
}

thread_local! {
    /// The RGBA buffer frames are converted into, handed back after each present
    /// (Surface::frame, Frame::recycle) so a frame allocates nothing.
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The reusable RGBA buffer (empty the first time, or while another frame holds it).
pub(super) fn take_scratch() -> Vec<u8> {
    SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

/// Hand a frame's RGBA buffer back for the next one: the last one handed back is kept (the next
/// frame is most likely the same size), and one holding more than twice its frame's bytes (the
/// frame shrank, e.g. a smaller display mode) gives the rest back first.
pub(super) fn give_scratch(mut buf: Vec<u8>) {
    if buf.len().saturating_mul(2) < buf.capacity() {
        buf.shrink_to_fit();
    }
    SCRATCH.with(|s| *s.borrow_mut() = buf);
}
