//! Windows bitmap font files (.fon: an NE executable of FONT resources; a bare .fnt), as
//! AddFontResource and AddFontMemResourceEx take them.
//!
//! Wine reads them through FreeType's winfnt driver: each FNT resource is a face of one size
//! (dlls/win32u/freetype.c freetype_add_font, AddFaceToList; freetype_set_bitmap_text_metrics
//! reads the FNT header). Our bitmap faces are strike-only TrueType files (font.rs STRIKES),
//! so a .fon's raster resources are rebuilt as one: the FNT headers become Strikes, the glyphs
//! an EBLC/EBDT pair, glyph `b + 1` for each byte b, a cmap from code page 1252.

use super::font::Strike;

/// One raster FNT resource: its header's fields and its glyphs (width, rows top-down, each
/// padded to a byte).
pub struct Fnt {
    pub face: String,
    pub strike: Strike,
    pub glyphs: Vec<(u8, u32, Vec<u8>)>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*s.first()?, *s.get(1)?]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u8_at(b: &[u8], at: usize) -> Option<u8> {
    b.get(at).copied()
}

/// The FONT resources (RT_FONT, 0x8008) of an NE file. FreeType: winfnt.c fnt_face_get_dll_font
/// (the resource table: an alignment shift, then type records of NAMEINFO entries).
fn ne_fonts(data: &[u8]) -> Option<Vec<&[u8]>> {
    if data.get(..2)? != b"MZ" {
        return None;
    }
    let ne = u32_at(data, 0x3c)? as usize;
    if data.get(ne..ne.checked_add(2)?)? != b"NE" {
        return None;
    }
    let mut at = ne.checked_add(u16_at(data, ne.checked_add(0x24)?)? as usize)?;
    let shift = u16_at(data, at)? as u32;
    at = at.checked_add(2)?;
    let mut fonts = Vec::new();
    loop {
        let type_id = u16_at(data, at)?;
        if type_id == 0 {
            break;
        }
        let count = u16_at(data, at.checked_add(2)?)? as usize;
        at = at.checked_add(8)?;
        for _ in 0..count {
            if type_id == 0x8008 {
                let off = (u16_at(data, at)? as usize).checked_shl(shift)?;
                let len = (u16_at(data, at.checked_add(2)?)? as usize).checked_shl(shift)?;
                if let Some(res) = data.get(off..off.checked_add(len)?) {
                    fonts.push(res);
                }
            }
            at = at.checked_add(12)?;
        }
    }
    Some(fonts)
}

/// One FNT resource (versions 2 and 3; raster only). FreeType: winfnt.c fnt_font_load,
/// FNT_Load_Glyph (column-major glyph bitmaps, a byte wide each column). None for a vector
/// font or a malformed one.
fn parse_fnt(b: &[u8]) -> Option<Fnt> {
    let version = u16_at(b, 0)?;
    if version != 0x200 && version != 0x300 {
        return None;
    }
    let df_type = u16_at(b, 66)?;
    if df_type & 1 != 0 {
        crate::faked::faked!("gdi32", "a vector FNT font: not added");
        return None;
    }
    let (vert_res, horiz_res) = (u16_at(b, 70)?, u16_at(b, 72)?);
    let ascent = u16_at(b, 74)? as i32;
    let internal_leading = u16_at(b, 76)? as i32;
    let external_leading = u16_at(b, 78)? as i32;
    let italic = u8_at(b, 80)?;
    let weight = u16_at(b, 83)?;
    let charset = u8_at(b, 85)?;
    let height = u16_at(b, 88)? as i32;
    let pitch_and_family = u8_at(b, 90)?;
    let avg_width = u16_at(b, 91)? as i32;
    let max_width = u16_at(b, 93)? as i32;
    let first = u8_at(b, 95)?;
    let last = u8_at(b, 96)?;
    let default = u8_at(b, 97)?;
    let brk = u8_at(b, 98)?;
    let face_at = u32_at(b, 105)? as usize;
    let face: String = b
        .get(face_at..)?
        .iter()
        .take_while(|&&c| c != 0)
        .take(31)
        .map(|&c| crate::kernel32::cp1252_to_unicode(c))
        .filter_map(|u| char::from_u32(u as u32))
        .collect();
    if last < first || height <= 0 {
        return None;
    }
    let (table, entry) = if version == 0x200 {
        (118usize, 4usize)
    } else {
        (148, 6)
    };
    let mut glyphs = Vec::new();
    for i in 0..=(last.saturating_sub(first) as usize) {
        let e = table.checked_add(i.checked_mul(entry)?)?;
        let width = u16_at(b, e)?;
        let off = if version == 0x200 {
            u16_at(b, e.checked_add(2)?)? as usize
        } else {
            u32_at(b, e.checked_add(2)?)? as usize
        };
        let cols = (width as usize).div_ceil(8);
        let h = height as usize;
        let mut rows = vec![0u8; cols.checked_mul(h)?];
        for c in 0..cols {
            for r in 0..h {
                let src = off.checked_add(c.checked_mul(h)?)?.checked_add(r)?;
                if let (Some(&v), Some(d)) = (
                    b.get(src),
                    rows.get_mut(r.checked_mul(cols)?.checked_add(c)?),
                ) {
                    *d = v;
                }
            }
        }
        let byte = (first as u32).checked_add(i as u32)?;
        // EBDT's small metrics hold a byte: wider glyphs are left empty.
        let width = u8::try_from(width).unwrap_or_else(|_| {
            crate::faked::faked!(
                "gdi32",
                "a .fon glyph wider than 255 pixels (EBDT small metrics hold a byte): drawn empty"
            );
            0
        });
        glyphs.push((width, byte, rows));
    }
    let strike = Strike {
        height,
        ascent,
        internal_leading,
        external_leading,
        avg_width,
        max_width,
        weight,
        // Wine: freetype_set_bitmap_text_metrics: tmDefaultChar and tmBreakChar are the
        // header's offsets from the first character.
        default_char: default.saturating_add(first),
        pitch_and_family,
        first_char: first,
        last_char: last,
        break_char: brk.saturating_add(first),
        italic,
        charset,
        dpi: (horiz_res as i32, vert_res as i32),
    };
    Some(Fnt {
        face,
        strike,
        glyphs,
    })
}

/// A file's raster FNT fonts: an NE .fon's FONT resources, or a bare .fnt.
pub fn parse(data: &[u8]) -> Vec<Fnt> {
    match ne_fonts(data) {
        Some(res) => res.into_iter().filter_map(parse_fnt).collect(),
        None => parse_fnt(data).into_iter().collect(),
    }
}

fn be16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn be32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// A strike-only TrueType file for one face's FNT fonts (every size of it): glyph b + 1 for
/// byte b, a format 4 cmap of the bytes' code page 1252 characters, and per size an EBLC
/// strike (index format 1, image format 1: small metrics, byte-aligned rows) over that FNT's
/// first..last bytes. head, hhea and maxp make it a font ttf_parser opens.
pub fn build_ttf(fonts: &[&Fnt]) -> Vec<u8> {
    let num_glyphs: u16 = 257;
    let max_height = fonts
        .iter()
        .map(|f| f.strike.height)
        .max()
        .unwrap_or(1)
        .max(1);

    // EBDT and EBLC.
    let mut ebdt = Vec::new();
    be32(&mut ebdt, 0x0002_0000);
    let mut sizes = Vec::new(); // (first glyph, last glyph, image offset, offsets)
    for f in fonts {
        let start = ebdt.len() as u32;
        let mut offsets = Vec::new();
        let ascent = f.strike.ascent.clamp(-128, 127) as i8;
        for (width, _, rows) in &f.glyphs {
            offsets.push((ebdt.len() as u32).saturating_sub(start));
            ebdt.push(f.strike.height.clamp(0, 255) as u8); // height
            ebdt.push(*width); // width
            ebdt.push(0); // bearingX
            ebdt.push(ascent as u8); // bearingY
            ebdt.push(*width); // advance
            if *width != 0 {
                ebdt.extend_from_slice(rows);
            }
        }
        offsets.push((ebdt.len() as u32).saturating_sub(start));
        let first = f.glyphs.first().map_or(1, |g| g.1.saturating_add(1)) as u16;
        let last = f.glyphs.last().map_or(1, |g| g.1.saturating_add(1)) as u16;
        sizes.push((first, last, start, offsets, f.strike));
    }
    let mut eblc = Vec::new();
    be32(&mut eblc, 0x0002_0000);
    be32(&mut eblc, sizes.len() as u32);
    let records_end = 8usize.saturating_add(sizes.len().saturating_mul(48));
    let mut arrays = Vec::new(); // the index subtable arrays and subtables, after the records
    for (first, last, start, offsets, s) in &sizes {
        let array_at = records_end.saturating_add(arrays.len()) as u32;
        let mut a = Vec::new();
        be16(&mut a, *first);
        be16(&mut a, *last);
        be32(&mut a, 8); // the subtable right after this 8-byte array
        be16(&mut a, 1); // indexFormat
        be16(&mut a, 1); // imageFormat
        be32(&mut a, *start);
        for o in offsets {
            be32(&mut a, *o);
        }
        let size = a.len() as u32;
        arrays.extend_from_slice(&a);
        be32(&mut eblc, array_at);
        be32(&mut eblc, size);
        be32(&mut eblc, 1); // numberOfIndexSubTables
        be32(&mut eblc, 0); // colorRef
        for _ in 0..2 {
            // hori and vert sbitLineMetrics
            eblc.push(s.ascent.clamp(-128, 127) as i8 as u8);
            eblc.push(s.ascent.saturating_sub(s.height).clamp(-128, 127) as i8 as u8);
            eblc.push(s.max_width.clamp(0, 255) as u8);
            eblc.extend_from_slice(&[0; 9]);
        }
        be16(&mut eblc, *first);
        be16(&mut eblc, *last);
        eblc.push(s.height.clamp(0, 255) as u8); // ppemX
        eblc.push(s.height.clamp(0, 255) as u8); // ppemY
        eblc.push(1); // bitDepth
        eblc.push(1); // flags: horizontal
    }
    eblc.extend_from_slice(&arrays);

    // cmap: format 4, a segment per byte's character (sorted), then 0xffff.
    let mut map: Vec<(u16, u16)> = (0u16..=255)
        .map(|b| {
            (
                crate::kernel32::cp1252_to_unicode(b as u8),
                b.saturating_add(1),
            )
        })
        .collect();
    map.sort_unstable();
    map.dedup_by_key(|m| m.0);
    let seg_count = (map.len() as u16).saturating_add(1);
    let mut sub = Vec::new();
    be16(&mut sub, 4);
    be16(&mut sub, 0); // length, below
    be16(&mut sub, 0);
    be16(&mut sub, seg_count.saturating_mul(2));
    let mut pow = 1u16;
    while pow.saturating_mul(2) <= seg_count && pow < 0x4000 {
        pow = pow.saturating_mul(2);
    }
    let search = pow.saturating_mul(2);
    be16(&mut sub, search);
    be16(&mut sub, pow.trailing_zeros() as u16);
    be16(&mut sub, seg_count.saturating_mul(2).saturating_sub(search));
    for (u, _) in &map {
        be16(&mut sub, *u);
    }
    be16(&mut sub, 0xffff);
    be16(&mut sub, 0);
    for (u, _) in &map {
        be16(&mut sub, *u);
    }
    be16(&mut sub, 0xffff);
    for (u, g) in &map {
        be16(&mut sub, g.wrapping_sub(*u));
    }
    be16(&mut sub, 1);
    for _ in 0..seg_count {
        be16(&mut sub, 0);
    }
    let len = (sub.len() as u16).to_be_bytes();
    for (d, v) in sub.iter_mut().skip(2).zip(len) {
        *d = v;
    }
    let mut cmap = Vec::new();
    be16(&mut cmap, 0);
    be16(&mut cmap, 1);
    be16(&mut cmap, 3); // Windows
    be16(&mut cmap, 1); // Unicode BMP
    be32(&mut cmap, 12);
    cmap.extend_from_slice(&sub);

    let mut head = Vec::new();
    be32(&mut head, 0x0001_0000);
    be32(&mut head, 0x0001_0000);
    be32(&mut head, 0); // checkSumAdjustment
    be32(&mut head, 0x5f0f_3cf5);
    be16(&mut head, 0);
    // unitsPerEm: the tallest strike, at least 16 (ttf-parser, as the OpenType spec, refuses a
    // head outside 16..=16384; Small Fonts' strike is 11 pixels).
    be16(&mut head, max_height.clamp(16, 16384) as u16); // unitsPerEm
    head.extend_from_slice(&[0; 16]); // created, modified
    head.extend_from_slice(&[0; 8]); // the bounding box
    be16(&mut head, 0); // macStyle
    be16(&mut head, 1); // lowestRecPPEM
    be16(&mut head, 2);
    be16(&mut head, 0);
    be16(&mut head, 0);

    let mut hhea = Vec::new();
    be32(&mut hhea, 0x0001_0000);
    let s0 = fonts.first().map(|f| f.strike);
    be16(&mut hhea, s0.map_or(0, |s| s.ascent) as u16);
    be16(
        &mut hhea,
        s0.map_or(0, |s| s.ascent.saturating_sub(s.height)) as u16,
    );
    hhea.extend_from_slice(&[0; 26]);
    be16(&mut hhea, 0); // numberOfHMetrics

    let mut maxp = Vec::new();
    be32(&mut maxp, 0x0000_5000);
    be16(&mut maxp, num_glyphs);

    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"EBDT", ebdt),
        (b"EBLC", eblc),
        (b"cmap", cmap),
        (b"head", head),
        (b"hhea", hhea),
        (b"maxp", maxp),
    ];
    tables.sort_by_key(|t| *t.0);
    let mut out = Vec::new();
    be32(&mut out, 0x0001_0000);
    be16(&mut out, tables.len() as u16);
    be16(&mut out, 64);
    be16(&mut out, 2);
    be16(
        &mut out,
        (tables.len() as u16).saturating_mul(16).saturating_sub(64),
    );
    let mut offset = 12usize.saturating_add(tables.len().saturating_mul(16));
    for (tag, data) in &tables {
        out.extend_from_slice(*tag);
        be32(&mut out, 0);
        be32(&mut out, offset as u32);
        be32(&mut out, data.len() as u32);
        offset = offset.saturating_add(data.len().next_multiple_of(4));
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// The first resource of `type_id` in an NE file's resource table. Wine: dlls/gdi32/text.c
/// find_resource.
fn ne_resource(data: &[u8], type_id: u16) -> Option<&[u8]> {
    if data.get(..2)? != b"MZ" {
        return None;
    }
    let ne = u32_at(data, 0x3c)? as usize;
    if ne >= 0x1000 {
        return None; // RTL_IMAGE_MAX_DOS_HEADER
    }
    let mut at = ne.checked_add(u16_at(data, ne.checked_add(0x24)?)? as usize)?;
    let shift = u16_at(data, at)? as u32;
    at = at.checked_add(2)?;
    loop {
        let t = u16_at(data, at)?;
        if t == 0 {
            return None;
        }
        let count = u16_at(data, at.checked_add(2)?)? as usize;
        if t == type_id {
            if count == 0 {
                return None;
            }
            let off = (u16_at(data, at.checked_add(8)?)? as usize).checked_shl(shift)?;
            let len = (u16_at(data, at.checked_add(10)?)? as usize).checked_shl(shift)?;
            return data.get(off..off.checked_add(len)?);
        }
        at = at.checked_add(8)?.checked_add(count.checked_mul(12)?)?;
    }
}

/// A .fot's TrueType file name (its 0x80cc resource) and whether it's hidden (its FONTDIR's
/// dfType has 0x80). Wine: dlls/gdi32/text.c get_scalable_filename.
pub fn fot_target(data: &[u8]) -> Option<(String, bool)> {
    let fontdir = ne_resource(data, 0x8007)?;
    let hidden = fontdir.get(70).is_some_and(|t| t & 0x80 != 0);
    let name = ne_resource(data, 0x80cc)?;
    let end = name.iter().position(|&c| c == 0)?;
    let s = name
        .get(..end)?
        .iter()
        .map(|&c| crate::kernel32::cp1252_to_unicode(c))
        .filter_map(|u| char::from_u32(u as u32))
        .collect();
    Some((s, hidden))
}

fn put(out: &mut [u8], at: usize, v: &[u8]) {
    for (o, b) in out.iter_mut().skip(at).zip(v) {
        *o = *b;
    }
}

/// CreateScalableFontResource's .fot: an NE library of two resources, the FONTDIR (0x8007)
/// and the TrueType file's name (0x80cc), laid out as Wine's create_fot writes it. `font_file`
/// is the name as given (ANSI bytes, no NUL); `fontdir` font.rs font_dir's 251 bytes.
/// Wine: dlls/gdi32/text.c create_fot.
pub fn build_fot(font_file: &[u8], fontdir: &[u8]) -> Vec<u8> {
    const NE_SIZE: usize = 64;
    const RSRC_SIZE: usize = 52;
    let lfanew: usize = 128;
    let last_part = match font_file.iter().rposition(|&c| c == b'\\') {
        Some(i) => font_file.get(i.saturating_add(1)..).unwrap_or_default(),
        None => font_file,
    };
    let import_name_len = last_part.len().saturating_add(1);
    let res_name_len = last_part
        .iter()
        .position(|&c| c == b'.')
        .unwrap_or(import_name_len.saturating_sub(1));
    // The face name: szFaceName (at 118) past the family name.
    let names = fontdir.get(118..).unwrap_or_default();
    let family_end = names.iter().position(|&c| c == 0).unwrap_or(names.len());
    let rest = names
        .get(family_end.saturating_add(1)..)
        .unwrap_or_default();
    let face_name = rest
        .get(..rest.iter().position(|&c| c == 0).unwrap_or(rest.len()))
        .unwrap_or_default();
    let non_res_name_len = 8usize.saturating_add(face_name.len());
    let font_file_len = font_file.len().saturating_add(1);

    let cbnrestab = 1usize.saturating_add(non_res_name_len).saturating_add(3);
    let rsrctab = NE_SIZE;
    let restab = rsrctab.saturating_add(RSRC_SIZE);
    let imptab = restab
        .saturating_add(1)
        .saturating_add(res_name_len)
        .saturating_add(5);
    let enttab = imptab.saturating_add(1).saturating_add(import_name_len);
    let cbenttab = 2usize;
    let nrestab = enttab
        .saturating_add(cbenttab)
        .saturating_add(2)
        .saturating_add(lfanew);
    let scalable_off = nrestab.saturating_add(cbnrestab).saturating_add(0xf) >> 4;
    let scalable_len = font_file_len.saturating_add(0xf) >> 4;
    let fontdir_off = scalable_off.saturating_add(scalable_len);
    let fontdir_len = 251usize.saturating_add(0xf) >> 4;
    let size = fontdir_off.saturating_add(fontdir_len) << 4;
    let mut out = vec![0u8; size];

    put(&mut out, 0, b"MZ");
    put(&mut out, 0x3c, &(lfanew as u32).to_le_bytes());
    put(&mut out, 64, b"This is a TrueType resource file");
    let w = |v: usize| (v as u16).to_le_bytes();
    let mut ne = Vec::with_capacity(NE_SIZE);
    ne.extend_from_slice(b"NE");
    ne.extend_from_slice(&[5, 1]);
    ne.extend_from_slice(&w(enttab));
    ne.extend_from_slice(&w(cbenttab));
    ne.extend_from_slice(&0u32.to_le_bytes()); // crc
    ne.extend_from_slice(&0x8000u16.to_le_bytes()); // NE_FFLAGS_LIBMODULE
    ne.extend_from_slice(&[0; 4]); // autodata, heap
    ne.extend_from_slice(&[0; 2]); // stack
    ne.extend_from_slice(&[0; 8]); // csip, sssp
    ne.extend_from_slice(&[0; 4]); // cseg, cmod
    ne.extend_from_slice(&w(cbnrestab));
    ne.extend_from_slice(&w(NE_SIZE)); // segtab
    ne.extend_from_slice(&w(rsrctab));
    ne.extend_from_slice(&w(restab));
    ne.extend_from_slice(&w(imptab)); // modtab
    ne.extend_from_slice(&w(imptab));
    ne.extend_from_slice(&(nrestab as u32).to_le_bytes());
    ne.extend_from_slice(&[0; 2]); // cmovent
    ne.extend_from_slice(&4u16.to_le_bytes()); // align
    ne.extend_from_slice(&2u16.to_le_bytes()); // cres
    ne.extend_from_slice(&[2, 0]); // NE_OSFLAGS_WINDOWS
    ne.extend_from_slice(&[0; 6]); // pretthunks, psegrefbytes, swaparea
    ne.extend_from_slice(&0x300u16.to_le_bytes());
    put(&mut out, lfanew, &ne);

    let mut r = Vec::with_capacity(RSRC_SIZE);
    r.extend_from_slice(&4u16.to_le_bytes());
    for (type_id, off, len, id) in [
        (0x8007u16, fontdir_off, fontdir_len, 0x2cu16),
        (0x80cc, scalable_off, scalable_len, 0x8001),
    ] {
        r.extend_from_slice(&type_id.to_le_bytes());
        r.extend_from_slice(&1u16.to_le_bytes());
        r.extend_from_slice(&0u32.to_le_bytes());
        r.extend_from_slice(&w(off));
        r.extend_from_slice(&w(len));
        r.extend_from_slice(&0x0c50u16.to_le_bytes());
        r.extend_from_slice(&id.to_le_bytes());
        r.extend_from_slice(&0u32.to_le_bytes());
    }
    r.extend_from_slice(&0u16.to_le_bytes());
    r.extend_from_slice(&[7, b'F', b'O', b'N', b'T', b'D', b'I', b'R']);
    put(&mut out, lfanew.saturating_add(rsrctab), &r);

    let at = lfanew.saturating_add(restab);
    put(&mut out, at, &[res_name_len as u8]);
    put(
        &mut out,
        at.saturating_add(1),
        last_part.get(..res_name_len).unwrap_or_default(),
    );
    let at = lfanew.saturating_add(imptab);
    put(&mut out, at, &[import_name_len as u8]);
    put(&mut out, at.saturating_add(1), last_part);
    put(&mut out, nrestab, &[non_res_name_len as u8]);
    put(&mut out, nrestab.saturating_add(1), b"FONTRES:");
    put(&mut out, nrestab.saturating_add(9), face_name);
    put(&mut out, scalable_off << 4, font_file);
    put(&mut out, fontdir_off << 4, fontdir);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gdi32::font;

    /// A glyph drawn into its cell (advance x height, the top row the ascent above the
    /// baseline), as 0/1 pixels.
    fn cell(img: &ttf_parser::RasterGlyphImage, ascent: i32, height: i32, advance: i32) -> Vec<u8> {
        let mut out = vec![0u8; (advance * height) as usize];
        let row_bytes = (img.width as usize).div_ceil(8);
        let top = ascent - (img.y as i32 + img.height as i32);
        for y in 0..img.height as i32 {
            for x in 0..img.width as i32 {
                let bit = match img.format {
                    ttf_parser::RasterImageFormat::BitmapMonoPacked => {
                        (y * img.width as i32 + x) as usize
                    }
                    _ => y as usize * row_bytes * 8 + x as usize,
                };
                if img.data[bit / 8] & (0x80 >> (bit % 8)) != 0 {
                    let (cx, cy) = (x + img.x as i32, y + top);
                    if (0..advance).contains(&cx) && (0..height).contains(&cy) {
                        out[(cy * advance + cx) as usize] = 1;
                    }
                }
            }
        }
        out
    }

    /// Wine's own sserife.fon (fonts/Makefile: sfnt2fon from ms_sans_serif.ttf's strikes; the
    /// installed Wine's copy): its three FNT fonts are the sizes and metrics of Wine's gdi32
    /// font.c test_bitmap_font_metrics (font.rs STRIKES), and the strike TrueType file rebuilt
    /// from them draws each character as ms_sans_serif.ttf's strikes do.
    #[test]
    fn sserife_fon_as_wine() {
        let Ok(data) = std::fs::read("/usr/share/wine/fonts/sserife.fon") else {
            eprintln!("skipped: no Wine sserife.fon");
            return;
        };
        let fonts = parse(&data);
        assert_eq!(fonts.len(), 3);
        let sans = font::FACES
            .iter()
            .find(|f| f.family == "MS Sans Serif")
            .unwrap();
        let want = font::strikes(sans);
        for (f, w) in fonts.iter().zip(want) {
            assert_eq!(f.face, "MS Sans Serif");
            let s = f.strike;
            assert_eq!(
                (
                    s.height,
                    s.ascent,
                    s.internal_leading,
                    s.avg_width,
                    s.max_width,
                    s.weight
                ),
                (
                    w.height,
                    w.ascent,
                    w.internal_leading,
                    w.avg_width,
                    w.max_width,
                    w.weight
                )
            );
            assert_eq!(
                (s.default_char, s.pitch_and_family),
                (w.default_char, w.pitch_and_family)
            );
            assert_eq!(
                (s.first_char, s.last_char, s.break_char),
                (0x20, 0xff, 0x20)
            );
        }
        let refs: Vec<&Fnt> = fonts.iter().collect();
        let ttf = build_ttf(&refs);
        let ours = ttf_parser::Face::parse(&ttf, 0).unwrap();
        font::use_wine_fonts();
        let orig = font::font_file(sans).unwrap();
        let orig = ttf_parser::Face::parse(&orig, 0).unwrap();
        for s in want {
            let ppem = s.height as u16;
            for ch in ['A', 'g', 'W', 'i', '1', '\u{e9}'] {
                let g = ours.glyph_index(ch).unwrap();
                let a = ours.glyph_raster_image(g, ppem).unwrap();
                assert_eq!(a.pixels_per_em, ppem);
                let advance = a.width as i32;
                let b = orig
                    .glyph_raster_image(orig.glyph_index(ch).unwrap(), ppem)
                    .unwrap();
                assert_eq!(
                    cell(&a, s.ascent, s.height, advance),
                    cell(&b, s.ascent, s.height, advance),
                    "{ch} at {ppem}"
                );
            }
        }
    }

    /// Every Wine bitmap .fon (including Small Fonts' 11-pixel and Courier's 13-pixel ones)
    /// rebuilds as a TrueType file ttf_parser opens, with each strike's glyphs.
    #[test]
    fn every_wine_fon_rebuilds() {
        // In a process of its own (issue 0790): adding and removing fonts changes the face list
        // every other font test in this process reads.
        crate::test_util::in_own_process(
            concat!(module_path!(), "::every_wine_fon_rebuilds"),
            || {
                if !std::path::Path::new("/usr/share/wine/fonts").is_dir() {
                    eprintln!("skipped: no /usr/share/wine/fonts");
                    return;
                }
                for name in [
                    "sserife.fon",
                    "vgasys.fon",
                    "coure.fon",
                    "smalle.fon",
                    "vgafix.fon",
                ] {
                    let data = std::fs::read(format!("/usr/share/wine/fonts/{name}")).unwrap();
                    let fonts = parse(&data);
                    assert!(!fonts.is_empty(), "{name}");
                    let refs: Vec<&Fnt> = fonts.iter().collect();
                    let ttf = build_ttf(&refs);
                    let f =
                        ttf_parser::Face::parse(&ttf, 0).unwrap_or_else(|e| panic!("{name}: {e}"));
                    for fnt in &fonts {
                        let g = f.glyph_index('A').unwrap();
                        let img = f.glyph_raster_image(g, fnt.strike.height as u16).unwrap();
                        assert_eq!(img.pixels_per_em as i32, fnt.strike.height, "{name}");
                    }
                    assert_eq!(
                        font::add_font_file(&format!("/test/{name}"), data, false),
                        fonts.len() as u32
                    );
                    assert!(font::remove_font_file(&format!("/test/{name}"), false));
                }
            },
        );
    }

    /// AddFontResource of a .fon adds each FNT font (Wine: freetype_add_font returns the faces
    /// it added); RemoveFontResource takes them out again.
    /// (Its own path: the test above adds and removes /test/vgasys.fon on another thread, which
    /// took this test's font out from under it; issue 0781.)
    #[test]
    fn fon_added_as_wine() {
        // In a process of its own (issue 0790): adding and removing fonts changes the face list
        // every other font test in this process reads.
        crate::test_util::in_own_process(concat!(module_path!(), "::fon_added_as_wine"), || {
            let Ok(data) = std::fs::read("/usr/share/wine/fonts/vgasys.fon") else {
                eprintln!("skipped: no Wine vgasys.fon");
                return;
            };
            assert_eq!(
                font::add_font_file("/test/fon_added_as_wine/vgasys.fon", data, false),
                1
            );
            assert!(
                font::all_faces()
                    .iter()
                    .any(|f| f.family == "System" && f.file.starts_with("<added"))
            );
            let added = font::all_faces()
                .into_iter()
                .find(|f| f.file.starts_with("<added") && f.family == "System")
                .unwrap();
            assert!(font::is_bitmap(added));
            assert!(added.bold, "System is FW_BOLD: NTM_BOLD (get_ntm_flags)");
            assert!(font::remove_font_file(
                "/test/fon_added_as_wine/vgasys.fon",
                false
            ));
            assert_eq!(
                font::add_font_file("/test/junk.fon", b"MZ not a font".to_vec(), false),
                0
            );
        });
    }
}
