//! Metafiles: Windows metafile (WMF, CreateMetaFile) and enhanced metafile (EMF,
//! CreateEnhMetaFile) DCs that record, the metafiles they close into, and their bits.
//!
//! A metafile DC is an ordinary DC of ours (a 1x1 memory DC) with a recorder (`DC::meta`).
//! Records follow [MS-WMF] and [MS-EMF]. What is recorded: the DC state setters (SetBkMode,
//! SetTextAlign, SetBkColor, SetTextColor), SetPixel (META_SETPIXEL, EMR_SETPIXELV: an EMF
//! DC's point joins its rclBounds, emf_update_bounds), palettes (SelectPalette,
//! RealizePalette, with the palette's creation record), and EMF DELETEOBJECT of a recorded
//! palette. GetPixel on a metafile DC is CLR_INVALID; a WMF DC answers GetCurrentObject NULL. Anything else
//! drawn on or selected into a metafile DC isn't recorded: `note_unrecorded` logs it (faked!)
//! from DrawClip::of (every drawing path) and SelectObject. A WMF DC answers TRUE to the
//! setters and to SelectPalette (no state is kept);
//! an EMF DC is a real DC that also records, answering what a DC does.
//! EMF playback (EnumEnhMetaFile, PlayEnhMetaFile) is emf_play.rs; WMF playback (PlayMetaFile,
//! EnumMetaFile) isn't here yet.
// provenance-default: wine-informed dlls/gdi32/metadc.c, dlls/gdi32/emfdc.c, dlls/gdi32/enhmetafile.c, dlls/gdi32/metafile.c ([MS-WMF], [MS-EMF] record layouts)

use std::sync::Arc;

use runtime::Context;

use crate::gdi32::{self, HDC, HGDIOBJ, Object};

/// [MS-WMF] 2.1.1.1 RecordType values recorded here.
pub(crate) const META_EOF: u16 = 0x0000;
pub(crate) const META_REALIZEPALETTE: u16 = 0x0035;
pub(crate) const META_SETBKCOLOR: u16 = 0x0201;
pub(crate) const META_SETBKMODE: u16 = 0x0102;
pub(crate) const META_SETTEXTCOLOR: u16 = 0x0209;
pub(crate) const META_SETTEXTALIGN: u16 = 0x012e;
pub(crate) const META_SELECTPALETTE: u16 = 0x0234;
pub(crate) const META_CREATEPALETTE: u16 = 0x00f7;
pub(crate) const META_SAVEDC: u16 = 0x001e;
pub(crate) const META_RESTOREDC: u16 = 0x0127;
pub(crate) const META_SETPIXEL: u16 = 0x041f;
pub(crate) const META_OFFSETCLIPRGN: u16 = 0x0220;
pub(crate) const META_EXCLUDECLIPRECT: u16 = 0x0415;
pub(crate) const META_INTERSECTCLIPRECT: u16 = 0x0416;
pub(crate) const META_SELECTOBJECT: u16 = 0x012d;
pub(crate) const META_DELETEOBJECT: u16 = 0x01f0;
pub(crate) const META_CREATEREGION: u16 = 0x06ff;

/// [MS-EMF] 2.1.1 RecordType values recorded here.
pub(crate) const EMR_HEADER: u32 = 1;
pub(crate) const EMR_EOF: u32 = 14;
pub(crate) const EMR_SETPIXELV: u32 = 15;
pub(crate) const EMR_SETBKMODE: u32 = 18;
pub(crate) const EMR_SETTEXTALIGN: u32 = 22;
pub(crate) const EMR_SETTEXTCOLOR: u32 = 24;
pub(crate) const EMR_SETBKCOLOR: u32 = 25;
pub(crate) const EMR_DELETEOBJECT: u32 = 40;
pub(crate) const EMR_SELECTPALETTE: u32 = 48;
pub(crate) const EMR_CREATEPALETTE: u32 = 49;
pub(crate) const EMR_REALIZEPALETTE: u32 = 52;
pub(crate) const EMR_SETARCDIRECTION: u32 = 57;
pub(crate) const EMR_SAVEDC: u32 = 33;
pub(crate) const EMR_RESTOREDC: u32 = 34;

/// " EMF", ENHMETA_SIGNATURE.
const ENHMETA_SIGNATURE: u32 = 0x464d_4520;
/// The stock-object bit of an EMF object index, and DEFAULT_PALETTE's stock number.
const ENHMETA_STOCK_OBJECT: u32 = 0x8000_0000;
const DEFAULT_PALETTE: u32 = 15;
/// METAHEADER: mtType MEMORYMETAFILE, mtHeaderSize (words), mtVersion.
const MEMORYMETAFILE: u16 = 1;
const METAHEADER_WORDS: u16 = 9;
const METAVERSION: u16 = 0x0300;
const METAHEADER_SIZE: usize = 18;
/// sizeof(ENHMETAHEADER) as Windows XP+ writes it (through szlMicrometers).
const EMR_HEADER_SIZE: usize = 108;

/// What a metafile DC records into.
pub(crate) enum Recorder {
    /// WMF records after the METAHEADER (written at close), and the object table: the
    /// GDI handle in each slot (a freed slot is None).
    Wmf {
        records: Vec<u8>,
        slots: Vec<Option<u32>>,
        max_record: u32,
    },
    /// EMF records after the EMR_HEADER (written at close), and the object table (index 0 is
    /// the metafile itself: slots[0] is unused).
    Emf {
        records: Vec<u8>,
        nrecords: u32,
        slots: Vec<Option<u32>>,
        pal_entries: Vec<u32>,
        /// rclFrame as CreateEnhMetaFile was given it (left, top, right, bottom), or Wine's
        /// (0, 0, -1, -1) for none: worked out from the bounds at close when left > right.
        frame: [i32; 4],
        /// rclBounds so far, in device units (Wine: dc_attr->emf_bounds), (0, 0, -1, -1)
        /// while nothing that bounds has been drawn.
        bounds: [i32; 4],
    },
}

/// A closed metafile's bits: a whole WMF (METAHEADER first) or EMF (EMR_HEADER first).
#[derive(Debug)]
pub struct MetafileBits {
    pub enhanced: bool,
    pub bits: Vec<u8>,
}

fn push_u16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn push_u32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn u32_at(v: &[u8], at: usize) -> Option<u32> {
    let b = v.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(b.try_into().ok()?))
}

fn u16_at(v: &[u8], at: usize) -> Option<u16> {
    let b = v.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(b.try_into().ok()?))
}

impl Recorder {
    pub(crate) fn wmf_record(&mut self, function: u16, params: &[u16]) {
        if let Recorder::Wmf {
            records,
            max_record,
            ..
        } = self
        {
            // rdSize (words): itself (2), rdFunction (1), the parameters.
            let words = u32::try_from(params.len())
                .unwrap_or(u32::MAX)
                .saturating_add(3);
            push_u32(records, words);
            push_u16(records, function);
            for &p in params {
                push_u16(records, p);
            }
            *max_record = (*max_record).max(words);
        }
    }

    pub(crate) fn emf_record(&mut self, kind: u32, params: &[u32]) {
        if let Recorder::Emf {
            records, nrecords, ..
        } = self
        {
            let size = u32::try_from(params.len())
                .unwrap_or(u32::MAX)
                .saturating_add(2)
                .saturating_mul(4);
            push_u32(records, kind);
            push_u32(records, size);
            for &p in params {
                push_u32(records, p);
            }
            *nrecords = nrecords.saturating_add(1);
        }
    }

    /// The object-table index of `h` if it was recorded already.
    fn find_slot(&self, h: u32) -> Option<usize> {
        let slots = match self {
            Recorder::Wmf { slots, .. } | Recorder::Emf { slots, .. } => slots,
        };
        slots.iter().position(|&s| s == Some(h))
    }

    /// A free object-table index for `h` (WMF: the lowest free slot from 0; EMF: from 1).
    fn add_slot(&mut self, h: u32) -> usize {
        let (slots, first) = match self {
            Recorder::Wmf { slots, .. } => (slots, 0),
            Recorder::Emf { slots, .. } => (slots, 1),
        };
        if slots.is_empty() && first == 1 {
            slots.push(None);
        }
        if let Some(i) = slots.iter().skip(first).position(Option::is_none) {
            let i = i.saturating_add(first);
            if let Some(s) = slots.get_mut(i) {
                *s = Some(h);
            }
            return i;
        }
        slots.push(Some(h));
        slots.len().saturating_sub(1)
    }

    /// The object-table index of palette `hpal` (entries `entries`), recording its creation
    /// ([MS-WMF] META_CREATEPALETTE, [MS-EMF] EMR_CREATEPALETTE: the LOGPALETTE). A WMF
    /// creates it again in a new slot on every selection (Wine metadc.c METADC_SelectPalette ->
    /// metadc_create_palette, no find_object); an EMF only the first time (emfdc.c
    /// EMFDC_SelectPalette's emfdc_find_object), its entries losing their flags and joining the
    /// EOF record's list unless an entry of the same colour is there (emfdc_add_palette_entry).
    fn palette_slot(&mut self, hpal: u32, entries: &[u32]) -> usize {
        if matches!(self, Recorder::Emf { .. })
            && let Some(i) = self.find_slot(hpal)
        {
            return i;
        }
        let i = self.add_slot(hpal);
        let n = u16::try_from(entries.len()).unwrap_or(u16::MAX);
        match self {
            Recorder::Wmf { .. } => {
                let mut p = vec![METAVERSION, n];
                for &e in entries.iter().take(usize::from(n)) {
                    p.push(e as u16);
                    p.push((e >> 16) as u16);
                }
                self.wmf_record(META_CREATEPALETTE, &p);
            }
            Recorder::Emf { pal_entries, .. } => {
                for &e in entries.iter().take(usize::from(n)) {
                    let rgb = e & 0x00ff_ffff;
                    if !pal_entries.contains(&rgb) {
                        pal_entries.push(rgb);
                    }
                }
                let idx = u32::try_from(i).unwrap_or(u32::MAX);
                let mut p = vec![idx, u32::from(METAVERSION) | (u32::from(n) << 16)];
                p.extend(
                    entries
                        .iter()
                        .take(usize::from(n))
                        .map(|&e| e & 0x00ff_ffff),
                );
                self.emf_record(EMR_CREATEPALETTE, &p);
            }
        }
        i
    }
}

/// Which kind of metafile DC `hdc` is, if it is one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MetaKind {
    Wmf,
    Emf,
}

pub(crate) fn meta_kind(hdc: HDC) -> Option<MetaKind> {
    match gdi32::lock().dcs.get(hdc)?.meta.as_deref()? {
        Recorder::Wmf { .. } => Some(MetaKind::Wmf),
        Recorder::Emf { .. } => Some(MetaKind::Emf),
    }
}

/// A DC setter on a metafile DC: a WMF DC records `wmf` and answers Some(TRUE) (Wine
/// metadc.c: METADC_SetBkMode and co. return the record's success); an EMF DC records `emf` and
/// answers None, so the caller goes on to set the DC's state and answer the previous value.
pub(crate) fn record_setter(hdc: HDC, wmf: (u16, &[u16]), emf: (u32, &[u32])) -> Option<u32> {
    let mut gdi = gdi32::lock();
    let rec = gdi.dcs.get_mut(hdc)?.meta.as_deref_mut()?;
    match rec {
        Recorder::Wmf { .. } => {
            rec.wmf_record(wmf.0, wmf.1);
            Some(1)
        }
        Recorder::Emf { .. } => {
            rec.emf_record(emf.0, emf.1);
            None
        }
    }
}

/// A drawing call's rectangle (left, top, right, bottom, logical units) joins an EMF DC's
/// bounds: through the DC's mapping, put in order, then the first rectangle or the union with
/// the bounds so far (Wine: dlls/win32u/emfdrv.c emfdrv_update_bounds). Other DCs: nothing.
pub(crate) fn emf_update_bounds(hdc: HDC, [l, t, r, b]: [i32; 4]) {
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        return;
    };
    let p = dc.mapping.lp_to_dp(crate::POINT { x: l, y: t });
    let q = dc.mapping.lp_to_dp(crate::POINT { x: r, y: b });
    let Some(Recorder::Emf { bounds, .. }) = dc.meta.as_deref_mut() else {
        return;
    };
    let [nl, nt, nr, nb] = [p.x.min(q.x), p.y.min(q.y), p.x.max(q.x), p.y.max(q.y)];
    let [bl, bt, br, bb] = *bounds;
    *bounds = if bl > br {
        [nl, nt, nr, nb]
    } else {
        [bl.min(nl), bt.min(nt), br.max(nr), bb.max(nb)]
    };
}

/// A COLORREF as the two words a WMF record holds.
pub(crate) fn color_words(c: u32) -> [u16; 2] {
    [c as u16, (c >> 16) as u16]
}

/// SelectPalette on a metafile DC: the palette's creation (once) and its selection are
/// recorded. WMF: Some(TRUE), the DC keeps no palette (Wine metadc.c METADC_SelectPalette).
/// EMF: None, so SelectPalette goes on to select it and answer the previous one (emfdc.c
/// EMFDC_SelectPalette; DEFAULT_PALETTE is recorded as its stock index).
pub(crate) fn record_select_palette(hdc: HDC, hpal: HGDIOBJ) -> Option<u32> {
    let default = gdi32::default_palette();
    let mut gdi = gdi32::lock();
    let entries = match gdi.objects.get(hpal) {
        Some(Object::Palette(e)) => e.clone(),
        _ => return None,
    };
    let rec = gdi.dcs.get_mut(hdc)?.meta.as_deref_mut()?;
    match rec {
        Recorder::Wmf { .. } => {
            let i = rec.palette_slot(hpal.to_raw(), &entries);
            rec.wmf_record(META_SELECTPALETTE, &[u16::try_from(i).unwrap_or(u16::MAX)]);
            Some(1)
        }
        Recorder::Emf { .. } => {
            let idx = if hpal == default {
                ENHMETA_STOCK_OBJECT | DEFAULT_PALETTE
            } else {
                let i = rec.palette_slot(hpal.to_raw(), &entries);
                u32::try_from(i).unwrap_or(u32::MAX)
            };
            rec.emf_record(EMR_SELECTPALETTE, &[idx]);
            None
        }
    }
}

/// RealizePalette on a metafile DC: recorded. WMF answers TRUE, EMF 0 (Wine metadc.c
/// METADC_RealizePalette; gdi32 RealizePalette's EMF path goes on to the DC, which realizes
/// nothing: test_emf_palette). An EMF DC with the default palette selected records nothing
/// (emfdc.c EMFDC_RealizePalette).
pub(crate) fn record_realize_palette(hdc: HDC) -> Option<u32> {
    let default_selected = gdi32::dc_selected_palette(hdc).is_none();
    let mut gdi = gdi32::lock();
    let rec = gdi.dcs.get_mut(hdc)?.meta.as_deref_mut()?;
    match rec {
        Recorder::Wmf { .. } => {
            rec.wmf_record(META_REALIZEPALETTE, &[]);
            Some(1)
        }
        Recorder::Emf { .. } => {
            if !default_selected {
                rec.emf_record(EMR_REALIZEPALETTE, &[]);
            }
            Some(0)
        }
    }
}

/// DeleteObject of `h`, before the object itself goes (Wine: dlls/gdi32/objects.c
/// DeleteObject calls each interested DC's delete callback first, selected or not). An EMF DC
/// that recorded it writes EMR_DELETEOBJECT of its index and frees the slot (emfdc.c
/// emfdc_delete_object), so a later object can't take the index while playback still holds
/// this one. A WMF DC is told of nothing: the only objects recorded here are palettes, which
/// Wine's metadc_create_palette doesn't register (GDI_hdc_using_object), so their slots stay.
pub(crate) fn forget_object(gdi: &mut gdi32::State, h: HGDIOBJ) {
    let raw = h.to_raw();
    for (_, dc) in gdi.dcs.iter_mut() {
        let Some(rec) = dc.meta.as_deref_mut() else {
            continue;
        };
        if !matches!(rec, Recorder::Emf { .. }) {
            continue;
        }
        let Some(i) = rec.find_slot(raw) else {
            continue;
        };
        rec.emf_record(EMR_DELETEOBJECT, &[u32::try_from(i).unwrap_or(u32::MAX)]);
        if let Recorder::Emf { slots, .. } = rec
            && let Some(s) = slots.get_mut(i)
        {
            *s = None;
        }
    }
}

/// A clip call on a metafile DC (`wmf`: the WMF record it makes, None for ExtSelectClipRgn,
/// which `record_select_clip` records). A WMF DC records it and answers TRUE (1), touching no
/// clip region of its own (Wine: dlls/gdi32/dc.c IntersectClipRect and co. go to
/// METADC_IntersectClipRect, METADC_ExcludeClipRect, METADC_OffsetClipRgn: metadc_param4/2).
/// An EMF DC isn't recorded (logged) and goes on to clip as a DC (None); so does any other DC.
pub(crate) fn record_clip(hdc: HDC, call: &str, wmf: (u16, &[u16])) -> Option<i32> {
    let mut gdi = gdi32::lock();
    let rec = gdi.dcs.get_mut(hdc)?.meta.as_deref_mut()?;
    match rec {
        Recorder::Wmf { .. } => {
            rec.wmf_record(wmf.0, wmf.1);
            Some(1)
        }
        Recorder::Emf { .. } => {
            drop(gdi);
            emf_clip_unrecorded(call);
            None
        }
    }
}

fn emf_clip_unrecorded(call: &str) {
    crate::faked::hit_dyn(
        "faked",
        "gdi32",
        &format!("{call} on an EMF DC: clips the DC, no EMR_* clip record"),
    );
}

/// ExtSelectClipRgn on a metafile DC. A WMF DC: a mode other than RGN_COPY is ERROR (0), no
/// region NULLREGION (1) with nothing recorded; else the region is recorded
/// (META_CREATEREGION in a new object-table slot, [MS-WMF] 2.2.1.5 Region Object), selected
/// (META_SELECTOBJECT: Windows doesn't write META_SELECTCLIPREGION) and deleted again
/// (META_DELETEOBJECT, the slot freed), and the answer is NULLREGION (1). Wine: dlls/gdi32/
/// metadc.c METADC_ExtSelectClipRgn; the bytes are tests/metafile.c MF_CLIP_BITS (Windows').
/// An EMF DC isn't recorded (logged) and clips as a DC (None); so does any other DC.
pub(crate) fn record_select_clip(
    hdc: HDC,
    rgn: Option<&crate::region::Region>,
    mode: i32,
    copy: i32,
) -> Option<i32> {
    let mut gdi = gdi32::lock();
    let rec = gdi.dcs.get_mut(hdc)?.meta.as_deref_mut()?;
    if matches!(rec, Recorder::Emf { .. }) {
        drop(gdi);
        emf_clip_unrecorded("ExtSelectClipRgn");
        return None;
    }
    if mode != copy {
        return Some(gdi32::RGN_ERROR);
    }
    let Some(rgn) = rgn else {
        return Some(gdi32::NULLREGION);
    };
    let i = rec.add_slot(0);
    let idx = u16::try_from(i).unwrap_or(u16::MAX);
    rec.wmf_record(META_CREATEREGION, &wmf_region(rgn));
    rec.wmf_record(META_SELECTOBJECT, &[idx]);
    rec.wmf_record(META_DELETEOBJECT, &[idx]);
    if let Recorder::Wmf { slots, .. } = rec
        && let Some(s) = slots.get_mut(i)
    {
        *s = None;
    }
    Some(gdi32::NULLREGION)
}

/// [MS-WMF] 2.2.1.5 Region Object's fields for META_CREATEREGION: nextInChain 0, ObjectType 6,
/// ObjectCount (0x2f6 as Windows writes it, MF_CLIP_BITS), RegionSize (bytes from rdFunction
/// on), ScanCount, maxScan, the bounding rectangle, then a Scan Object per band of equal top
/// and bottom: Count (2 per left/right pair), Top, Bottom, the pairs, Count again.
fn wmf_region(rgn: &crate::region::Region) -> Vec<u16> {
    let mut scans: Vec<u16> = Vec::new();
    let (mut bands, mut max_scan) = (0u16, 0u16);
    let mut i = 0;
    while let Some(first) = rgn.rects.get(i) {
        let band: Vec<_> = rgn
            .rects
            .get(i..)
            .unwrap_or_default()
            .iter()
            .take_while(|r| r.top == first.top && r.bottom == first.bottom)
            .collect();
        let count = u16::try_from(band.len().saturating_mul(2)).unwrap_or(u16::MAX);
        scans.extend([count, first.top as u16, first.bottom as u16]);
        for r in &band {
            scans.extend([r.left as u16, r.right as u16]);
        }
        scans.push(count);
        bands = bands.saturating_add(1);
        max_scan = max_scan.max(count);
        i = i.saturating_add(band.len().max(1));
    }
    let b = rgn.bounds();
    let mut p = vec![0, 6, 0x2f6, 0];
    // RegionSize: rdFunction (2 bytes) and the parameters (this word included).
    let words = scans.len().saturating_add(11);
    p.push(u16::try_from(words.saturating_mul(2).saturating_add(2)).unwrap_or(u16::MAX));
    p.extend([bands, max_scan]);
    p.extend([b.left as u16, b.top as u16, b.right as u16, b.bottom as u16]);
    p.extend(scans);
    p
}

/// The metafile DCs alive, for `note_unrecorded` (its own lock: drawing code calls it with or
/// without the gdi32 state locked).
static META_DCS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

fn meta_dcs() -> std::sync::MutexGuard<'static, Vec<u32>> {
    META_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// DC `hdc` is gone (closed, DeleteDC): no longer a metafile DC.
pub(crate) fn forget_meta_dc(hdc: HDC) {
    let raw = hdc.to_raw();
    meta_dcs().retain(|&h| h != raw);
}

/// Drawing on, or SelectObject into, `hdc`: on a metafile DC it isn't recorded (only the
/// setters and palettes are), so the metafile won't hold it. Logged (faked!).
pub(crate) fn note_unrecorded(hdc: HDC, select: bool) {
    if !meta_dcs().contains(&hdc.to_raw()) {
        return;
    }
    if select {
        crate::faked::faked!(
            "gdi32",
            "SelectObject on a metafile DC: selected, not recorded (no CREATE*/SELECTOBJECT record)"
        );
    } else {
        crate::faked::faked!(
            "gdi32",
            "drawing on a metafile DC: drawn into its 1x1 bitmap, not recorded"
        );
    }
}

/// A new metafile DC recording into `rec`.
fn new_meta_dc(rec: Recorder) -> HDC {
    let mut gdi = gdi32::lock();
    let bitmap = crate::bitmap_format::Bitmap::new_simple(1, 1, 0);
    let hdc = gdi.new_memory_dc(bitmap);
    if let Some(dc) = gdi.dcs.get_mut(hdc) {
        dc.meta = Some(Box::new(rec));
        meta_dcs().push(hdc.to_raw());
    }
    hdc
}

/// Wine: dlls/gdi32/metadc.c CreateMetaFileA -> CreateMetaFileW. With a file name the file is
/// created now and the bits go to it at CloseMetaFile (metafile_disk.rs); NULL when it can't be
/// created.
#[win32_derive::dllexport(nolock)]
pub fn CreateMetaFileA(ctx: &mut Context, file: u32) -> HDC {
    create_metafile(ctx, file, false)
}

// Wine: dlls/gdi32/metadc.c CreateMetaFileW
#[win32_derive::dllexport(nolock)]
pub fn CreateMetaFileW(ctx: &mut Context, file: u32) -> HDC {
    create_metafile(ctx, file, true)
}

fn create_metafile(ctx: &mut Context, file: u32, wide: bool) -> HDC {
    let disk = if file != 0 {
        let Some(h) = super::metafile_disk::create_file(ctx, file, wide) else {
            return HDC::null();
        };
        Some(h)
    } else {
        None
    };
    let hdc = new_meta_dc(Recorder::Wmf {
        records: Vec::new(),
        slots: Vec::new(),
        max_record: 0,
    });
    if let Some(h) = disk {
        super::metafile_disk::attach(ctx, hdc, h, file, wide);
    }
    hdc
}

/// Wine: dlls/gdi32/enhmetafile.c CreateEnhMetaFileW. A memory metafile only (a file name is
/// refused, NULL, logged); the reference DC, frame and description aren't kept (the header's
/// frame is the empty one, no description).
#[win32_derive::dllexport(nolock)]
pub fn CreateEnhMetaFileA(ctx: &mut Context, hdc: HDC, file: u32, rect: u32, desc: u32) -> HDC {
    create_enh_metafile(ctx, hdc, file, rect, desc)
}

// Wine: dlls/gdi32/emfdc.c CreateEnhMetaFileW
#[win32_derive::dllexport(nolock)]
pub fn CreateEnhMetaFileW(ctx: &mut Context, hdc: HDC, file: u32, rect: u32, desc: u32) -> HDC {
    create_enh_metafile(ctx, hdc, file, rect, desc)
}

fn create_enh_metafile(ctx: &Context, _hdc: HDC, file: u32, rect: u32, desc: u32) -> HDC {
    if file != 0 {
        crate::faked::faked!(
            "gdi32",
            "CreateEnhMetaFile to a disk file: refused (NULL), memory metafiles only"
        );
        return HDC::null();
    }
    if desc != 0 {
        crate::faked::faked!(
            "gdi32",
            "CreateEnhMetaFile: the description isn't kept in the header"
        );
    }
    // Wine: dlls/gdi32/emfdc.c CreateEnhMetaFileW: the frame given, else (0, 0, -1, -1). (One
    // that can't be read: the latter; Windows would fault.)
    let readable = (rect != 0)
        .then(|| crate::guest::bytes(&ctx.memory, rect, 16))
        .flatten();
    if rect != 0 && readable.is_none() {
        crate::faked::faked!(
            "gdi32",
            "CreateEnhMetaFile with an unreadable frame: frame (0, 0, -1, -1) (Windows faults)"
        );
    }
    let frame = readable
        .map(|b| {
            let at = |i: usize| {
                b.get(i..i.saturating_add(4))
                    .and_then(|v| <[u8; 4]>::try_from(v).ok())
                    .map_or(0, i32::from_le_bytes)
            };
            [at(0), at(4), at(8), at(12)]
        })
        .unwrap_or([0, 0, -1, -1]);
    let hdc = new_meta_dc(Recorder::Emf {
        records: Vec::new(),
        nrecords: 0,
        slots: Vec::new(),
        pal_entries: Vec::new(),
        frame,
        bounds: [0, 0, -1, -1],
    });
    // An EMF DC draws like the display (GetDeviceCaps TECHNOLOGY DT_RASDISPLAY).
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        dc.display = true;
    }
    hdc
}

/// Closes a metafile DC of `want`'s kind into its bits; None (ERROR_INVALID_HANDLE) for
/// anything else.
fn close(hdc: HDC, want: MetaKind) -> Option<MetafileBits> {
    if meta_kind(hdc) != Some(want) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return None;
    }
    let mut gdi = gdi32::lock();
    let mut rec = *gdi.dcs.get_mut(hdc)?.meta.take()?;
    gdi.release_dc(hdc);
    drop(gdi);
    Some(match &mut rec {
        Recorder::Wmf { .. } => {
            rec.wmf_record(META_EOF, &[]);
            let Recorder::Wmf {
                records,
                slots,
                max_record,
            } = rec
            else {
                return None;
            };
            let mut bits = Vec::with_capacity(METAHEADER_SIZE.saturating_add(records.len()));
            push_u16(&mut bits, MEMORYMETAFILE);
            push_u16(&mut bits, METAHEADER_WORDS);
            push_u16(&mut bits, METAVERSION);
            let words = METAHEADER_SIZE.saturating_add(records.len()) >> 1;
            push_u32(&mut bits, u32::try_from(words).unwrap_or(u32::MAX));
            push_u16(&mut bits, u16::try_from(slots.len()).unwrap_or(u16::MAX));
            push_u32(&mut bits, max_record);
            push_u16(&mut bits, 0); // mtNoParameters
            bits.extend_from_slice(&records);
            MetafileBits {
                enhanced: false,
                bits,
            }
        }
        Recorder::Emf { .. } => {
            let Recorder::Emf {
                records,
                nrecords,
                slots,
                pal_entries,
                frame,
                bounds,
            } = rec
            else {
                return None;
            };
            // EMR_EOF: nPalEntries, offPalEntries (16), the entries, nSizeLast.
            let npal = u32::try_from(pal_entries.len()).unwrap_or(u32::MAX);
            let eof_size = npal.saturating_mul(4).saturating_add(20);
            let mut eof = Vec::new();
            push_u32(&mut eof, EMR_EOF);
            push_u32(&mut eof, eof_size);
            push_u32(&mut eof, npal);
            push_u32(&mut eof, 16);
            for &e in &pal_entries {
                push_u32(&mut eof, e);
            }
            push_u32(&mut eof, eof_size);
            let total = EMR_HEADER_SIZE
                .saturating_add(records.len())
                .saturating_add(eof.len());
            let mut bits = Vec::with_capacity(total);
            push_u32(&mut bits, EMR_HEADER);
            push_u32(&mut bits, EMR_HEADER_SIZE as u32);
            for x in bounds {
                push_u32(&mut bits, x as u32); // rclBounds
            }
            let caps = |i| u32::try_from(gdi32::device_caps(i)).unwrap_or(0);
            let (w, h) = (
                caps(gdi32::GetDeviceCapsArg::HORZRES),
                caps(gdi32::GetDeviceCapsArg::VERTRES),
            );
            let (mm_w, mm_h) = (
                w.saturating_mul(254).checked_div(960).unwrap_or(0),
                h.saturating_mul(254).checked_div(960).unwrap_or(0),
            );
            // Wine: emfdc.c CloseEnhMetaFile: a frame never set (left > right) is the bounds
            // in .01 mm (bound * szlMillimeters * 100 / szlDevice, C's truncating division).
            let frame = if frame[0] > frame[2] {
                let to = |v: i32, mm: u32, dev: u32| {
                    i64::from(v)
                        .saturating_mul(i64::from(mm))
                        .saturating_mul(100)
                        .checked_div(i64::from(dev))
                        .and_then(|v| i32::try_from(v).ok())
                        .unwrap_or(0)
                };
                [
                    to(bounds[0], mm_w, w),
                    to(bounds[1], mm_h, h),
                    to(bounds[2], mm_w, w),
                    to(bounds[3], mm_h, h),
                ]
            } else {
                frame
            };
            for x in frame {
                push_u32(&mut bits, x as u32); // rclFrame
            }
            push_u32(&mut bits, ENHMETA_SIGNATURE);
            push_u32(&mut bits, 0x10000); // nVersion
            push_u32(&mut bits, u32::try_from(total).unwrap_or(u32::MAX));
            push_u32(&mut bits, nrecords.saturating_add(2));
            push_u16(
                &mut bits,
                u16::try_from(slots.len().max(1)).unwrap_or(u16::MAX),
            );
            push_u16(&mut bits, 0); // sReserved
            push_u32(&mut bits, 0); // nDescription
            push_u32(&mut bits, 0); // offDescription
            push_u32(&mut bits, npal);
            for x in [w, h, mm_w, mm_h] {
                push_u32(&mut bits, x); // szlDevice, szlMillimeters (96 dpi)
            }
            push_u32(&mut bits, 0); // cbPixelFormat
            push_u32(&mut bits, 0); // offPixelFormat
            push_u32(&mut bits, 0); // bOpenGL
            for x in [
                w.saturating_mul(254_000).checked_div(960).unwrap_or(0),
                h.saturating_mul(254_000).checked_div(960).unwrap_or(0),
            ] {
                push_u32(&mut bits, x); // szlMicrometers
            }
            bits.extend_from_slice(&records);
            bits.extend_from_slice(&eof);
            MetafileBits {
                enhanced: true,
                bits,
            }
        }
    })
}

fn add_metafile(m: MetafileBits) -> HGDIOBJ {
    gdi32::lock().objects.add(Object::Metafile(Arc::new(m)))
}

/// The bits of metafile `h` of the kind asked.
pub(crate) fn bits_of(h: HGDIOBJ, enhanced: bool) -> Option<Arc<MetafileBits>> {
    match gdi32::lock().objects.get(h) {
        Some(Object::Metafile(m)) if m.enhanced == enhanced => Some(m.clone()),
        _ => None,
    }
}

/// Wine: dlls/gdi32/metadc.c CloseMetaFile: the metafile, the DC gone; NULL for a DC that
/// isn't a WMF one. A disk metafile DC's bits are written to its file, which is closed; a
/// failed write is NULL.
#[win32_derive::dllexport(nolock)]
pub fn CloseMetaFile(ctx: &mut Context, hdc: HDC) -> HGDIOBJ {
    let Some(m) = close(hdc, MetaKind::Wmf) else {
        return HGDIOBJ::null();
    };
    let held = match super::metafile_disk::detach(hdc) {
        Some(disk) => match super::metafile_disk::write_and_close(ctx, disk, &m.bits) {
            Some(h) => h,
            None => return HGDIOBJ::null(),
        },
        None => 0,
    };
    let hmf = add_metafile(m);
    super::metafile_disk::hold(hmf.to_raw(), held);
    hmf
}

/// Wine: dlls/gdi32/emfdc.c CloseEnhMetaFile.
#[win32_derive::dllexport(nolock)]
pub fn CloseEnhMetaFile(_ctx: &mut Context, hdc: HDC) -> HGDIOBJ {
    close(hdc, MetaKind::Emf).map_or(HGDIOBJ::null(), add_metafile)
}

fn delete(h: HGDIOBJ, enhanced: bool) -> bool {
    if bits_of(h, enhanced).is_none() {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    gdi32::lock().objects.remove(h);
    true
}

/// Wine: dlls/gdi32/metafile.c DeleteMetaFile.
#[win32_derive::dllexport(nolock)]
pub fn DeleteMetaFile(ctx: &mut Context, hmf: HGDIOBJ) -> bool {
    let ok = delete(hmf, false);
    if ok {
        super::metafile_disk::release(ctx, hmf.to_raw());
    }
    ok
}

/// Wine: dlls/gdi32/enhmetafile.c DeleteEnhMetaFile.
#[win32_derive::dllexport(nolock)]
pub fn DeleteEnhMetaFile(_ctx: &mut Context, hemf: HGDIOBJ) -> bool {
    delete(hemf, true)
}

/// Copies metafile bits out: their size with no buffer, else as many as `size` allows (Wine
/// GetMetaFileBitsEx: min(size, mtSize); GetEnhMetaFileBits: 0 when the buffer is short... a
/// short buffer gets the first `size` bytes in both, as Windows does).
fn get_bits(ctx: &mut Context, h: HGDIOBJ, enhanced: bool, size: u32, buf: u32, call: &str) -> u32 {
    let Some(m) = bits_of(h, enhanced) else {
        crate::kernel32::set_last_error(6);
        return 0;
    };
    let len = u32::try_from(m.bits.len()).unwrap_or(u32::MAX);
    if buf == 0 {
        return len;
    }
    let n = len.min(size);
    let Some(src) = m.bits.get(..n as usize) else {
        return 0;
    };
    if !crate::guest::write_user(&mut ctx.memory, buf, src) {
        crate::guest::bad_pointer(call, buf);
        return 0;
    }
    n
}

/// Wine: dlls/gdi32/metafile.c GetMetaFileBitsEx.
#[win32_derive::dllexport(nolock)]
pub fn GetMetaFileBitsEx(ctx: &mut Context, hmf: HGDIOBJ, size: u32, buf: u32) -> u32 {
    get_bits(ctx, hmf, false, size, buf, "GetMetaFileBitsEx")
}

/// Wine: dlls/gdi32/enhmetafile.c GetEnhMetaFileBits.
#[win32_derive::dllexport(nolock)]
pub fn GetEnhMetaFileBits(ctx: &mut Context, hemf: HGDIOBJ, size: u32, buf: u32) -> u32 {
    get_bits(ctx, hemf, true, size, buf, "GetEnhMetaFileBits")
}

/// Wine: dlls/gdi32/metafile.c SetMetaFileBitsEx: an odd size is NULL with the last error
/// untouched; a zero size, or a header other than a memory metafile's (mtType 1, mtVersion
/// 0x300, mtHeaderSize 9), is NULL with ERROR_INVALID_DATA. The bits are copied whole and mtSize
/// becomes size / 2, whatever the header said (test_SetMetaFileBits).
#[win32_derive::dllexport(nolock)]
pub fn SetMetaFileBitsEx(ctx: &mut Context, size: u32, data: u32) -> HGDIOBJ {
    const ERROR_INVALID_DATA: u32 = 13;
    if size & 1 != 0 {
        return HGDIOBJ::null();
    }
    let src = crate::guest::user_bytes(&ctx.memory, data, size as usize).unwrap_or_default();
    if size == 0
        || u16_at(src, 0) != Some(MEMORYMETAFILE)
        || u16_at(src, 4) != Some(METAVERSION)
        || u16_at(src, 2) != Some(METAHEADER_WORDS)
    {
        crate::kernel32::set_last_error(ERROR_INVALID_DATA);
        return HGDIOBJ::null();
    }
    let mut bits = src.to_vec();
    for (d, s) in bits.iter_mut().skip(6).zip((size >> 1).to_le_bytes()) {
        *d = s; // mtSize = size / 2
    }
    add_metafile(MetafileBits {
        enhanced: false,
        bits,
    })
}

/// Wine: dlls/gdi32/enhmetafile.c SetEnhMetaFileBits -> EMF_Create_HENHMETAFILE: NULL for a
/// buffer shorter than an ENHMETAHEADER, a signature other than " EMF", an nBytes not a
/// multiple of 4 or past the buffer (no last error); ERROR_INVALID_DATA for a first record that
/// isn't EMR_HEADER.
#[win32_derive::dllexport(nolock)]
pub fn SetEnhMetaFileBits(ctx: &mut Context, size: u32, data: u32) -> HGDIOBJ {
    const ERROR_INVALID_DATA: u32 = 13;
    let src = crate::guest::user_bytes(&ctx.memory, data, size as usize).unwrap_or_default();
    if src.len() < EMR_HEADER_SIZE {
        return HGDIOBJ::null();
    }
    if u32_at(src, 0) != Some(EMR_HEADER) {
        crate::kernel32::set_last_error(ERROR_INVALID_DATA);
        return HGDIOBJ::null();
    }
    let n_bytes = u32_at(src, 48).unwrap_or(u32::MAX);
    if u32_at(src, 40) != Some(ENHMETA_SIGNATURE) || n_bytes & 3 != 0 || size < n_bytes {
        return HGDIOBJ::null();
    }
    add_metafile(MetafileBits {
        enhanced: true,
        bits: src.to_vec(),
    })
}

/// Wine: dlls/gdi32/metafile.c CopyMetaFileA -> CopyMetaFileW: a copy in memory, its bits
/// also written to the file `file` names when it isn't NULL (NULL when that file can't be
/// created); an unknown metafile is NULL with ERROR_INVALID_HANDLE.
#[win32_derive::dllexport(nolock)]
pub fn CopyMetaFileA(ctx: &mut Context, hmf: HGDIOBJ, file: u32) -> HGDIOBJ {
    copy_metafile(ctx, hmf, file, false)
}

// Wine: dlls/gdi32/metafile.c CopyMetaFileW
#[win32_derive::dllexport(nolock)]
pub fn CopyMetaFileW(ctx: &mut Context, hmf: HGDIOBJ, file: u32) -> HGDIOBJ {
    copy_metafile(ctx, hmf, file, true)
}

fn copy_metafile(ctx: &mut Context, hmf: HGDIOBJ, file: u32, wide: bool) -> HGDIOBJ {
    let Some(m) = bits_of(hmf, false) else {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return HGDIOBJ::null();
    };
    if file != 0 && !super::metafile_disk::copy_to_file(ctx, file, wide, &m.bits) {
        return HGDIOBJ::null();
    }
    add_metafile(MetafileBits {
        enhanced: false,
        bits: m.bits.clone(),
    })
}

/// Wine: dlls/gdi32/metafile.c GetMetaFileA: the metafile in the file `file` names (NULL for
/// a NULL name, a file that won't open or isn't a metafile: metafile_disk::read_metafile).
#[win32_derive::dllexport(nolock)]
pub fn GetMetaFileA(ctx: &mut Context, file: u32) -> HGDIOBJ {
    get_metafile(ctx, file, false)
}

// Wine: dlls/gdi32/metafile.c GetMetaFileW
#[win32_derive::dllexport(nolock)]
pub fn GetMetaFileW(ctx: &mut Context, file: u32) -> HGDIOBJ {
    get_metafile(ctx, file, true)
}

fn get_metafile(ctx: &mut Context, file: u32, wide: bool) -> HGDIOBJ {
    match super::metafile_disk::read_metafile(ctx, file, wide) {
        Some(bits) => add_metafile(MetafileBits {
            enhanced: false,
            bits,
        }),
        None => HGDIOBJ::null(),
    }
}

/// Wine: dlls/gdi32/enhmetafile.c GetEnhMetaFileHeader: the ENHMETAHEADER's nSize bytes
/// (its size with no buffer), at most `size`.
#[win32_derive::dllexport(nolock)]
pub fn GetEnhMetaFileHeader(ctx: &mut Context, hemf: HGDIOBJ, size: u32, buf: u32) -> u32 {
    let Some(m) = bits_of(hemf, true) else {
        crate::kernel32::set_last_error(6);
        return 0;
    };
    let hsize = u32_at(&m.bits, 4).unwrap_or(0);
    if buf == 0 {
        return hsize;
    }
    let n = hsize.min(size);
    let Some(src) = m.bits.get(..n as usize) else {
        return 0;
    };
    if !crate::guest::write_user(&mut ctx.memory, buf, src) {
        crate::guest::bad_pointer("GetEnhMetaFileHeader", buf);
        return 0;
    }
    n
}

#[cfg(test)]
#[path = "tests_metafile.rs"]
mod tests_metafile;
