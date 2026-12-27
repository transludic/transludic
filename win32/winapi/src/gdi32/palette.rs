// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
//! Palette functions beyond creation and selection (object.rs): the halftone palette, palette
//! animation and the nearest-colour lookup, as Wine's win32u palette.c.

use runtime::Context;

use crate::gdi32::{self, COLORREF, HDC, HGDIOBJ, Object};

// provenance: wine-data dlls/win32u/dib.c get_default_color_table (LGPL-2.1-or-later)
/// Wine's 8-bit default colour table, which its halftone palette is (dlls/win32u/dib.c
/// get_default_color_table, table_8: RGBQUADs, blue first; the first and last ten entries are
/// the default system palette's).
const TABLE_8: [[u8; 3]; 256] = [
    [0x00, 0x00, 0x00],
    [0x00, 0x00, 0x80],
    [0x00, 0x80, 0x00],
    [0x00, 0x80, 0x80],
    [0x80, 0x00, 0x00],
    [0x80, 0x00, 0x80],
    [0x80, 0x80, 0x00],
    [0xc0, 0xc0, 0xc0],
    [0xc0, 0xdc, 0xc0],
    [0xf0, 0xca, 0xa6],
    [0x00, 0x20, 0x40],
    [0x00, 0x20, 0x60],
    [0x00, 0x20, 0x80],
    [0x00, 0x20, 0xa0],
    [0x00, 0x20, 0xc0],
    [0x00, 0x20, 0xe0],
    [0x00, 0x40, 0x00],
    [0x00, 0x40, 0x20],
    [0x00, 0x40, 0x40],
    [0x00, 0x40, 0x60],
    [0x00, 0x40, 0x80],
    [0x00, 0x40, 0xa0],
    [0x00, 0x40, 0xc0],
    [0x00, 0x40, 0xe0],
    [0x00, 0x60, 0x00],
    [0x00, 0x60, 0x20],
    [0x00, 0x60, 0x40],
    [0x00, 0x60, 0x60],
    [0x00, 0x60, 0x80],
    [0x00, 0x60, 0xa0],
    [0x00, 0x60, 0xc0],
    [0x00, 0x60, 0xe0],
    [0x00, 0x80, 0x00],
    [0x00, 0x80, 0x20],
    [0x00, 0x80, 0x40],
    [0x00, 0x80, 0x60],
    [0x00, 0x80, 0x80],
    [0x00, 0x80, 0xa0],
    [0x00, 0x80, 0xc0],
    [0x00, 0x80, 0xe0],
    [0x00, 0xa0, 0x00],
    [0x00, 0xa0, 0x20],
    [0x00, 0xa0, 0x40],
    [0x00, 0xa0, 0x60],
    [0x00, 0xa0, 0x80],
    [0x00, 0xa0, 0xa0],
    [0x00, 0xa0, 0xc0],
    [0x00, 0xa0, 0xe0],
    [0x00, 0xc0, 0x00],
    [0x00, 0xc0, 0x20],
    [0x00, 0xc0, 0x40],
    [0x00, 0xc0, 0x60],
    [0x00, 0xc0, 0x80],
    [0x00, 0xc0, 0xa0],
    [0x00, 0xc0, 0xc0],
    [0x00, 0xc0, 0xe0],
    [0x00, 0xe0, 0x00],
    [0x00, 0xe0, 0x20],
    [0x00, 0xe0, 0x40],
    [0x00, 0xe0, 0x60],
    [0x00, 0xe0, 0x80],
    [0x00, 0xe0, 0xa0],
    [0x00, 0xe0, 0xc0],
    [0x00, 0xe0, 0xe0],
    [0x40, 0x00, 0x00],
    [0x40, 0x00, 0x20],
    [0x40, 0x00, 0x40],
    [0x40, 0x00, 0x60],
    [0x40, 0x00, 0x80],
    [0x40, 0x00, 0xa0],
    [0x40, 0x00, 0xc0],
    [0x40, 0x00, 0xe0],
    [0x40, 0x20, 0x00],
    [0x40, 0x20, 0x20],
    [0x40, 0x20, 0x40],
    [0x40, 0x20, 0x60],
    [0x40, 0x20, 0x80],
    [0x40, 0x20, 0xa0],
    [0x40, 0x20, 0xc0],
    [0x40, 0x20, 0xe0],
    [0x40, 0x40, 0x00],
    [0x40, 0x40, 0x20],
    [0x40, 0x40, 0x40],
    [0x40, 0x40, 0x60],
    [0x40, 0x40, 0x80],
    [0x40, 0x40, 0xa0],
    [0x40, 0x40, 0xc0],
    [0x40, 0x40, 0xe0],
    [0x40, 0x60, 0x00],
    [0x40, 0x60, 0x20],
    [0x40, 0x60, 0x40],
    [0x40, 0x60, 0x60],
    [0x40, 0x60, 0x80],
    [0x40, 0x60, 0xa0],
    [0x40, 0x60, 0xc0],
    [0x40, 0x60, 0xe0],
    [0x40, 0x80, 0x00],
    [0x40, 0x80, 0x20],
    [0x40, 0x80, 0x40],
    [0x40, 0x80, 0x60],
    [0x40, 0x80, 0x80],
    [0x40, 0x80, 0xa0],
    [0x40, 0x80, 0xc0],
    [0x40, 0x80, 0xe0],
    [0x40, 0xa0, 0x00],
    [0x40, 0xa0, 0x20],
    [0x40, 0xa0, 0x40],
    [0x40, 0xa0, 0x60],
    [0x40, 0xa0, 0x80],
    [0x40, 0xa0, 0xa0],
    [0x40, 0xa0, 0xc0],
    [0x40, 0xa0, 0xe0],
    [0x40, 0xc0, 0x00],
    [0x40, 0xc0, 0x20],
    [0x40, 0xc0, 0x40],
    [0x40, 0xc0, 0x60],
    [0x40, 0xc0, 0x80],
    [0x40, 0xc0, 0xa0],
    [0x40, 0xc0, 0xc0],
    [0x40, 0xc0, 0xe0],
    [0x40, 0xe0, 0x00],
    [0x40, 0xe0, 0x20],
    [0x40, 0xe0, 0x40],
    [0x40, 0xe0, 0x60],
    [0x40, 0xe0, 0x80],
    [0x40, 0xe0, 0xa0],
    [0x40, 0xe0, 0xc0],
    [0x40, 0xe0, 0xe0],
    [0x80, 0x00, 0x00],
    [0x80, 0x00, 0x20],
    [0x80, 0x00, 0x40],
    [0x80, 0x00, 0x60],
    [0x80, 0x00, 0x80],
    [0x80, 0x00, 0xa0],
    [0x80, 0x00, 0xc0],
    [0x80, 0x00, 0xe0],
    [0x80, 0x20, 0x00],
    [0x80, 0x20, 0x20],
    [0x80, 0x20, 0x40],
    [0x80, 0x20, 0x60],
    [0x80, 0x20, 0x80],
    [0x80, 0x20, 0xa0],
    [0x80, 0x20, 0xc0],
    [0x80, 0x20, 0xe0],
    [0x80, 0x40, 0x00],
    [0x80, 0x40, 0x20],
    [0x80, 0x40, 0x40],
    [0x80, 0x40, 0x60],
    [0x80, 0x40, 0x80],
    [0x80, 0x40, 0xa0],
    [0x80, 0x40, 0xc0],
    [0x80, 0x40, 0xe0],
    [0x80, 0x60, 0x00],
    [0x80, 0x60, 0x20],
    [0x80, 0x60, 0x40],
    [0x80, 0x60, 0x60],
    [0x80, 0x60, 0x80],
    [0x80, 0x60, 0xa0],
    [0x80, 0x60, 0xc0],
    [0x80, 0x60, 0xe0],
    [0x80, 0x80, 0x00],
    [0x80, 0x80, 0x20],
    [0x80, 0x80, 0x40],
    [0x80, 0x80, 0x60],
    [0x80, 0x80, 0x80],
    [0x80, 0x80, 0xa0],
    [0x80, 0x80, 0xc0],
    [0x80, 0x80, 0xe0],
    [0x80, 0xa0, 0x00],
    [0x80, 0xa0, 0x20],
    [0x80, 0xa0, 0x40],
    [0x80, 0xa0, 0x60],
    [0x80, 0xa0, 0x80],
    [0x80, 0xa0, 0xa0],
    [0x80, 0xa0, 0xc0],
    [0x80, 0xa0, 0xe0],
    [0x80, 0xc0, 0x00],
    [0x80, 0xc0, 0x20],
    [0x80, 0xc0, 0x40],
    [0x80, 0xc0, 0x60],
    [0x80, 0xc0, 0x80],
    [0x80, 0xc0, 0xa0],
    [0x80, 0xc0, 0xc0],
    [0x80, 0xc0, 0xe0],
    [0x80, 0xe0, 0x00],
    [0x80, 0xe0, 0x20],
    [0x80, 0xe0, 0x40],
    [0x80, 0xe0, 0x60],
    [0x80, 0xe0, 0x80],
    [0x80, 0xe0, 0xa0],
    [0x80, 0xe0, 0xc0],
    [0x80, 0xe0, 0xe0],
    [0xc0, 0x00, 0x00],
    [0xc0, 0x00, 0x20],
    [0xc0, 0x00, 0x40],
    [0xc0, 0x00, 0x60],
    [0xc0, 0x00, 0x80],
    [0xc0, 0x00, 0xa0],
    [0xc0, 0x00, 0xc0],
    [0xc0, 0x00, 0xe0],
    [0xc0, 0x20, 0x00],
    [0xc0, 0x20, 0x20],
    [0xc0, 0x20, 0x40],
    [0xc0, 0x20, 0x60],
    [0xc0, 0x20, 0x80],
    [0xc0, 0x20, 0xa0],
    [0xc0, 0x20, 0xc0],
    [0xc0, 0x20, 0xe0],
    [0xc0, 0x40, 0x00],
    [0xc0, 0x40, 0x20],
    [0xc0, 0x40, 0x40],
    [0xc0, 0x40, 0x60],
    [0xc0, 0x40, 0x80],
    [0xc0, 0x40, 0xa0],
    [0xc0, 0x40, 0xc0],
    [0xc0, 0x40, 0xe0],
    [0xc0, 0x60, 0x00],
    [0xc0, 0x60, 0x20],
    [0xc0, 0x60, 0x40],
    [0xc0, 0x60, 0x60],
    [0xc0, 0x60, 0x80],
    [0xc0, 0x60, 0xa0],
    [0xc0, 0x60, 0xc0],
    [0xc0, 0x60, 0xe0],
    [0xc0, 0x80, 0x00],
    [0xc0, 0x80, 0x20],
    [0xc0, 0x80, 0x40],
    [0xc0, 0x80, 0x60],
    [0xc0, 0x80, 0x80],
    [0xc0, 0x80, 0xa0],
    [0xc0, 0x80, 0xc0],
    [0xc0, 0x80, 0xe0],
    [0xc0, 0xa0, 0x00],
    [0xc0, 0xa0, 0x20],
    [0xc0, 0xa0, 0x40],
    [0xc0, 0xa0, 0x60],
    [0xc0, 0xa0, 0x80],
    [0xc0, 0xa0, 0xa0],
    [0xc0, 0xa0, 0xc0],
    [0xc0, 0xa0, 0xe0],
    [0xc0, 0xc0, 0x00],
    [0xc0, 0xc0, 0x20],
    [0xc0, 0xc0, 0x40],
    [0xc0, 0xc0, 0x60],
    [0xc0, 0xc0, 0x80],
    [0xc0, 0xc0, 0xa0],
    [0xf0, 0xfb, 0xff],
    [0xa4, 0xa0, 0xa0],
    [0x80, 0x80, 0x80],
    [0x00, 0x00, 0xff],
    [0x00, 0xff, 0x00],
    [0x00, 0xff, 0xff],
    [0xff, 0x00, 0x00],
    [0xff, 0x00, 0xff],
    [0xff, 0xff, 0x00],
    [0xff, 0xff, 0xff],
];

// provenance: wine-data dlls/win32u/dib.c get_default_color_table (LGPL-2.1-or-later)
/// Wine's 4-bit default colour table (get_default_color_table, table_4: the 16 VGA colours,
/// RGBQUADs, blue first).
const TABLE_4: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x00],
    [0x00, 0x00, 0x80],
    [0x00, 0x80, 0x00],
    [0x00, 0x80, 0x80],
    [0x80, 0x00, 0x00],
    [0x80, 0x00, 0x80],
    [0x80, 0x80, 0x00],
    [0x80, 0x80, 0x80],
    [0xc0, 0xc0, 0xc0],
    [0x00, 0x00, 0xff],
    [0x00, 0xff, 0x00],
    [0x00, 0xff, 0xff],
    [0xff, 0x00, 0x00],
    [0xff, 0x00, 0xff],
    [0xff, 0xff, 0x00],
    [0xff, 0xff, 0xff],
];

/// The colour table Wine gives a device bitmap of `bpp` bits (dlls/win32u/dib.c
/// get_default_color_table: black and white at 1 bit, table_4 at 4, table_8 at 8); none at
/// other depths.
pub(crate) fn default_color_table(bpp: u8) -> Box<[COLORREF]> {
    let rgb = |&[b, g, r]: &[u8; 3]| COLORREF::from_rgb(r, g, b);
    match bpp {
        1 => Box::new([
            COLORREF::from_rgb(0, 0, 0),
            COLORREF::from_rgb(0xff, 0xff, 0xff),
        ]),
        4 => TABLE_4.iter().map(rgb).collect(),
        8 => TABLE_8.iter().map(rgb).collect(),
        _ => Box::new([]),
    }
}

// provenance: wine-port dlls/win32u/palette.c NtGdiCreateHalftonePalette (LGPL-2.1-or-later)
/// CreateHalftonePalette: a logical palette of Wine's 256 halftone colours, flags 0.
// Wine: dlls/win32u/palette.c NtGdiCreateHalftonePalette (get_default_color_table(8) whatever
// the DC: Wine's FIXME, the halftone palette of a display deeper than 8 bits)
#[win32_derive::dllexport(nolock)]
pub fn CreateHalftonePalette(_ctx: &mut Context, _hdc: HDC) -> HGDIOBJ {
    let entries = TABLE_8
        .iter()
        .map(|&[b, g, r]| u32::from_le_bytes([r, g, b, 0]))
        .collect();
    gdi32::lock().objects.add(Object::Palette(entries))
}

// provenance: wine-informed dlls/win32u/palette.c NtGdiResizePalette
/// ResizePalette: changes the number of entries in a logical palette, zero-filling any new
/// entries. Returns FALSE for a non-palette handle or count 0 (Wine: NtGdiResizePalette), plus
/// our own defensive guards refusing the stock DEFAULT_PALETTE (so stock entries aren't mutated)
/// and counts above 65536 (so a guest count can't exhaust host memory).
// Wine: dlls/win32u/palette.c NtGdiResizePalette (DEFAULT_PALETTE and > 65536 guards are ours)
#[win32_derive::dllexport]
pub fn ResizePalette(_ctx: &mut Context, hpal: HGDIOBJ, n: u32) -> bool {
    const MAX_ENTRIES: u32 = 0x1_0000;
    if n == 0 || n > MAX_ENTRIES || hpal == gdi32::default_palette() {
        return false;
    }
    let mut state = gdi32::lock();
    let Some(Object::Palette(pal)) = state.objects.get_mut(hpal) else {
        return false;
    };
    pal.resize(n as usize, 0);
    true
}

/// PALETTEENTRY's peFlags: an entry the program may animate.
const PC_RESERVED: u8 = 0x01;

// provenance: wine-port dlls/win32u/palette.c animate_palette (LGPL-2.1-or-later)
/// AnimatePalette: entries `start..start + count` (cut at the palette's end) replaced by
/// `entries`' where the palette's entry is PC_RESERVED, the others left. TRUE; FALSE for a
/// handle that isn't a palette or a start past its end. The stock DEFAULT_PALETTE is left as
/// it is (TRUE).
// Wine: dlls/gdi32/objects.c AnimatePalette -> win32u/palette.c NtGdiDoPalette (start and count
// are WORDs) -> animate_palette. Its FIXME stands here too: a palette realized in a window
// isn't redrawn (the screen's colours are DirectDraw's here).
#[win32_derive::dllexport(nolock)]
pub fn AnimatePalette(
    ctx: &mut Context,
    hpal: HGDIOBJ,
    iStartIndex: u32,
    cEntries: u32,
    ppe: u32,
) -> bool {
    let (start, count) = (
        usize::from(iStartIndex as u16),
        usize::from(cEntries as u16),
    );
    if hpal == gdi32::default_palette() {
        return true;
    }
    let mut state = gdi32::lock();
    let Some(Object::Palette(pal)) = state.objects.get_mut(hpal) else {
        return false;
    };
    if start >= pal.len() {
        return false;
    }
    let count = count.min(pal.len().saturating_sub(start));
    for (i, e) in pal.iter_mut().skip(start).take(count).enumerate() {
        if e.to_le_bytes()[3] & PC_RESERVED == 0 {
            continue;
        }
        let at = u32::try_from(i.saturating_mul(4))
            .ok()
            .and_then(|o| ppe.checked_add(o));
        // Windows reads the program's entries as it goes: an unreadable one faults there.
        let Some(new) = at.and_then(|at| crate::guest::bytes(&ctx.memory, at, 4)) else {
            crate::guest::bad_pointer("AnimatePalette", ppe);
            return false;
        };
        *e = <[u8; 4]>::try_from(new).map_or(*e, u32::from_le_bytes);
    }
    true
}

// provenance: wine-port dlls/win32u/palette.c NtGdiGetNearestPaletteIndex (LGPL-2.1-or-later)
/// GetNearestPaletteIndex: the index of the palette entry nearest `crColor` (least squared
/// distance in red, green and blue; the first of equals; an exact match ends the search). 0 for
/// a handle that isn't a palette.
// Wine: dlls/win32u/palette.c NtGdiGetNearestPaletteIndex
#[win32_derive::dllexport(nolock)]
pub fn GetNearestPaletteIndex(_ctx: &mut Context, hpal: HGDIOBJ, crColor: COLORREF) -> u32 {
    let state = gdi32::lock();
    let Some(Object::Palette(pal)) = state.objects.get(hpal) else {
        return 0;
    };
    let [r, g, b] = crColor.to_rgb().map(i32::from);
    let mut best = (0u32, i32::MAX);
    for (i, e) in pal.iter().enumerate() {
        if best.1 == 0 {
            break;
        }
        let [er, eg, eb, _] = e.to_le_bytes().map(i32::from);
        // (Each difference is within +-255: no overflow.)
        let sq = |a: i32, b: i32| a.saturating_sub(b).saturating_pow(2);
        let d = sq(er, r)
            .saturating_add(sq(eg, g))
            .saturating_add(sq(eb, b));
        if d < best.1 {
            best = (u32::try_from(i).unwrap_or(u32::MAX), d);
        }
    }
    best.0
}

// provenance: clean tools/wineprobe/jksw_misc.c (Wine 12 run outputs)
#[cfg(test)]
mod tests {
    use super::*;

    /// The probe's line for `name`, after the name (deusex-web tools/wineprobe/jksw_misc.c,
    /// recorded under Wine 12: palette_wine_probe.txt).
    fn probe(name: &str) -> &'static str {
        include_str!("palette_wine_probe.txt")
            .lines()
            .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(' ')))
            .unwrap_or_else(|| panic!("no probe line {name}"))
    }

    fn entries(ctx: &mut Context, pal: HGDIOBJ) -> String {
        assert_eq!(gdi32::GetPaletteEntries(ctx, pal, 0, 4, 0x2100), 4);
        (0..4u32)
            .map(|i| {
                let e = ctx.memory.read::<[u8; 4]>(0x2100 + i * 4);
                format!("{:02x}{:02x}{:02x}{:02x}", e[0], e[1], e[2], e[3])
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// AnimatePalette changes only PC_RESERVED entries, cuts at the palette's end, takes start
    /// and count as WORDs, refuses a start past the end or a handle that isn't a palette, and
    /// leaves DEFAULT_PALETTE (TRUE); GetNearestPaletteIndex as Wine's search. The probe's
    /// palette: (10,20,30), (40,50,60) reserved, (200,0,0) reserved, (0,0,255).
    #[test]
    fn animate_and_nearest_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::animate_and_nearest_as_wine"),
            || {
                let mut ctx = crate::test_util::context();
                let ctx = &mut ctx;
                let lp = 0x2000;
                ctx.memory.write::<[u16; 2]>(lp, [0x300, 4]);
                ctx.memory.write::<[[u8; 4]; 4]>(
                    lp + 4,
                    [
                        [10, 20, 30, 0],
                        [40, 50, 60, PC_RESERVED],
                        [200, 0, 0, PC_RESERVED],
                        [0, 0, 255, 0],
                    ],
                );
                let pal = gdi32::CreatePalette(ctx, lp);
                let anim = 0x2200;
                ctx.memory.write::<[[u8; 4]; 4]>(
                    anim,
                    [
                        [1, 2, 3, 0],
                        [4, 5, 6, 0],
                        [7, 8, 9, PC_RESERVED],
                        [11, 12, 13, 0],
                    ],
                );
                let ret = |r: bool| format!("ret={}", r as i32);
                assert_eq!(ret(AnimatePalette(ctx, pal, 0, 4, anim)), probe("animate"));
                assert_eq!(entries(ctx, pal), probe("animate_entries"));
                assert_eq!(
                    ret(AnimatePalette(ctx, pal, 4, 1, anim)),
                    probe("animate_past")
                );
                assert_eq!(
                    ret(AnimatePalette(ctx, pal, 2, 100, anim)),
                    probe("animate_clipped")
                );
                assert_eq!(entries(ctx, pal), probe("animate_clipped_entries"));
                assert_eq!(
                    ret(AnimatePalette(ctx, pal, 0x10001, 1, anim)),
                    probe("animate_word_start")
                );
                assert_eq!(entries(ctx, pal), probe("animate_word_start_entries"));
                let default = gdi32::default_palette();
                assert_eq!(
                    ret(AnimatePalette(ctx, default, 0, 1, anim)),
                    probe("animate_default")
                );
                let brush = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 0, 0));
                assert_eq!(
                    ret(AnimatePalette(ctx, brush, 0, 1, anim)),
                    probe("animate_notpal")
                );
                assert_eq!(
                    ret(AnimatePalette(ctx, HGDIOBJ::null(), 0, 1, anim)),
                    probe("animate_null")
                );

                let near = |ctx: &mut Context, c: u32| {
                    format!(
                        "ret={}",
                        GetNearestPaletteIndex(
                            ctx,
                            pal,
                            <COLORREF as crate::FromABIParam>::from_abi(c)
                        )
                    )
                };
                assert_eq!(near(ctx, 200), probe("nearest_exact"));
                assert_eq!(near(ctx, 250 << 16), probe("nearest_close"));
                assert_eq!(near(ctx, 0), probe("nearest_tie"));
                assert_eq!(near(ctx, 0x0200_0000 | 0x03_0201), probe("nearest_flags"));
                crate::kernel32::set_last_error(0xdead_beef);
                assert_eq!(
                    format!(
                        "ret={} err={:x}",
                        GetNearestPaletteIndex(ctx, HGDIOBJ::null(), COLORREF::from_rgb(0, 0, 0)),
                        crate::kernel32::GetLastError(ctx)
                    ),
                    probe("nearest_null")
                );
                assert_eq!(
                    format!(
                        "ret={}",
                        GetNearestPaletteIndex(ctx, default, COLORREF::from_rgb(255, 255, 255))
                    ),
                    probe("nearest_default")
                );
            },
        );
    }
}
