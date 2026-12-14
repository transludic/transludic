//! Metafiles: Windows metafile (WMF, CreateMetaFile) and enhanced metafile (EMF,
//! CreateEnhMetaFile) DCs that record, the metafiles they close into, and their bits.
//!
//! A metafile DC is an ordinary DC of ours (a 1x1 memory DC) with a recorder (`DC::meta`).
//! Records follow [MS-WMF] and [MS-EMF]. What is recorded: the DC state setters (SetBkMode,
//! SetTextAlign, SetBkColor, SetTextColor), palettes (SelectPalette, RealizePalette, with the
//! palette's creation record). Anything else drawn on a metafile DC isn't recorded (faked,
//! logged once). A WMF DC answers TRUE to the setters and to SelectPalette (no state is kept);
//! an EMF DC is a real DC that also records, answering what a DC does.
//! Playback (PlayMetaFile, EnumMetaFile, PlayEnhMetaFile) isn't here yet.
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

/// [MS-EMF] 2.1.1 RecordType values recorded here.
pub(crate) const EMR_HEADER: u32 = 1;
pub(crate) const EMR_EOF: u32 = 14;
pub(crate) const EMR_SETBKMODE: u32 = 18;
pub(crate) const EMR_SETTEXTALIGN: u32 = 22;
pub(crate) const EMR_SETTEXTCOLOR: u32 = 24;
pub(crate) const EMR_SETBKCOLOR: u32 = 25;
pub(crate) const EMR_SELECTPALETTE: u32 = 48;
pub(crate) const EMR_CREATEPALETTE: u32 = 49;
pub(crate) const EMR_REALIZEPALETTE: u32 = 52;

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
    fn wmf_record(&mut self, function: u16, params: &[u16]) {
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

    fn emf_record(&mut self, kind: u32, params: &[u32]) {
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

    /// The object-table index of palette `hpal` (entries `entries`), recording its creation the
    /// first time ([MS-WMF] META_CREATEPALETTE, [MS-EMF] EMR_CREATEPALETTE: the LOGPALETTE;
    /// an EMF's entries lose their flags).
    fn palette_slot(&mut self, hpal: u32, entries: &[u32]) -> usize {
        if let Some(i) = self.find_slot(hpal) {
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
            Recorder::Emf { .. } => {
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
            if let Recorder::Emf { pal_entries, .. } = rec {
                pal_entries.clone_from(&entries.iter().map(|&e| e & 0x00ff_ffff).collect());
                if hpal == default {
                    pal_entries.clear();
                }
            }
            rec.emf_record(EMR_SELECTPALETTE, &[idx]);
            None
        }
    }
}

/// RealizePalette on a metafile DC: recorded. WMF answers TRUE, EMF 0 (Wine metadc.c
/// METADC_RealizePalette; gdi32 RealizePalette's EMF path goes on to the DC, which realizes
/// nothing: test_emf_palette).
pub(crate) fn record_realize_palette(hdc: HDC) -> Option<u32> {
    let mut gdi = gdi32::lock();
    let rec = gdi.dcs.get_mut(hdc)?.meta.as_deref_mut()?;
    match rec {
        Recorder::Wmf { .. } => {
            rec.wmf_record(META_REALIZEPALETTE, &[]);
            Some(1)
        }
        Recorder::Emf { .. } => {
            rec.emf_record(EMR_REALIZEPALETTE, &[]);
            Some(0)
        }
    }
}

/// DeleteObject of `h`: a metafile DC that recorded it frees its slot. (The META_DELETEOBJECT /
/// EMR_DELETEOBJECT record isn't written: faked.)
pub(crate) fn forget_object(gdi: &mut gdi32::State, h: HGDIOBJ) {
    let raw = h.to_raw();
    for (_, dc) in gdi.dcs.iter_mut() {
        if let Some(rec) = dc.meta.as_deref_mut() {
            let slots = match rec {
                Recorder::Wmf { slots, .. } | Recorder::Emf { slots, .. } => slots,
            };
            for s in slots.iter_mut().filter(|s| **s == Some(raw)) {
                crate::faked::faked!(
                    "gdi32",
                    "metafile DC: DeleteObject of a recorded object frees its slot, no DELETEOBJECT record"
                );
                *s = None;
            }
        }
    }
}

/// A new metafile DC recording into `rec`.
fn new_meta_dc(rec: Recorder) -> HDC {
    let mut gdi = gdi32::lock();
    let bitmap = crate::bitmap_format::Bitmap::new_simple(1, 1, 0);
    let hdc = gdi.new_memory_dc(bitmap);
    if let Some(dc) = gdi.dcs.get_mut(hdc) {
        dc.meta = Some(Box::new(rec));
    }
    hdc
}

/// Wine: dlls/gdi32/metadc.c CreateMetaFileW. A memory metafile only: one written to a file
/// (`file` not NULL) is refused (NULL), logged.
#[win32_derive::dllexport]
pub fn CreateMetaFileA(_ctx: &mut Context, file: u32) -> HDC {
    create_metafile(file)
}

// Wine: dlls/gdi32/metadc.c CreateMetaFileW
#[win32_derive::dllexport]
pub fn CreateMetaFileW(_ctx: &mut Context, file: u32) -> HDC {
    create_metafile(file)
}

fn create_metafile(file: u32) -> HDC {
    if file != 0 {
        crate::faked::faked!(
            "gdi32",
            "CreateMetaFile to a disk file: refused (NULL), memory metafiles only"
        );
        return HDC::null();
    }
    new_meta_dc(Recorder::Wmf {
        records: Vec::new(),
        slots: Vec::new(),
        max_record: 0,
    })
}

/// Wine: dlls/gdi32/enhmetafile.c CreateEnhMetaFileW. A memory metafile only (a file name is
/// refused, NULL, logged); the reference DC, frame and description aren't kept (the header's
/// frame is the empty one, no description).
#[win32_derive::dllexport]
pub fn CreateEnhMetaFileA(_ctx: &mut Context, hdc: HDC, file: u32, rect: u32, desc: u32) -> HDC {
    create_enh_metafile(hdc, file, rect, desc)
}

// Wine: dlls/gdi32/emfdc.c CreateEnhMetaFileW
#[win32_derive::dllexport]
pub fn CreateEnhMetaFileW(_ctx: &mut Context, hdc: HDC, file: u32, rect: u32, desc: u32) -> HDC {
    create_enh_metafile(hdc, file, rect, desc)
}

fn create_enh_metafile(_hdc: HDC, file: u32, rect: u32, desc: u32) -> HDC {
    if file != 0 {
        crate::faked::faked!(
            "gdi32",
            "CreateEnhMetaFile to a disk file: refused (NULL), memory metafiles only"
        );
        return HDC::null();
    }
    if rect != 0 || desc != 0 {
        crate::faked::faked!(
            "gdi32",
            "CreateEnhMetaFile: the frame rectangle and description aren't kept in the header"
        );
    }
    let hdc = new_meta_dc(Recorder::Emf {
        records: Vec::new(),
        nrecords: 0,
        slots: Vec::new(),
        pal_entries: Vec::new(),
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
            for x in [0u32, 0, u32::MAX, u32::MAX] {
                push_u32(&mut bits, x); // rclBounds: nothing drawn
            }
            for x in [0u32, 0, u32::MAX, u32::MAX] {
                push_u32(&mut bits, x); // rclFrame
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
            let caps = |i| u32::try_from(gdi32::device_caps(i)).unwrap_or(0);
            let (w, h) = (
                caps(gdi32::GetDeviceCapsArg::HORZRES),
                caps(gdi32::GetDeviceCapsArg::VERTRES),
            );
            for x in [
                w,
                h,
                w.saturating_mul(254).checked_div(960).unwrap_or(0),
                h.saturating_mul(254).checked_div(960).unwrap_or(0),
            ] {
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
fn bits_of(h: HGDIOBJ, enhanced: bool) -> Option<Arc<MetafileBits>> {
    match gdi32::lock().objects.get(h) {
        Some(Object::Metafile(m)) if m.enhanced == enhanced => Some(m.clone()),
        _ => None,
    }
}

/// Wine: dlls/gdi32/metadc.c CloseMetaFile: the metafile, the DC gone; NULL for a DC that
/// isn't a WMF one.
#[win32_derive::dllexport]
pub fn CloseMetaFile(_ctx: &mut Context, hdc: HDC) -> HGDIOBJ {
    close(hdc, MetaKind::Wmf).map_or(HGDIOBJ::null(), add_metafile)
}

/// Wine: dlls/gdi32/emfdc.c CloseEnhMetaFile.
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
pub fn DeleteMetaFile(_ctx: &mut Context, hmf: HGDIOBJ) -> bool {
    delete(hmf, false)
}

/// Wine: dlls/gdi32/enhmetafile.c DeleteEnhMetaFile.
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
pub fn GetMetaFileBitsEx(ctx: &mut Context, hmf: HGDIOBJ, size: u32, buf: u32) -> u32 {
    get_bits(ctx, hmf, false, size, buf, "GetMetaFileBitsEx")
}

/// Wine: dlls/gdi32/enhmetafile.c GetEnhMetaFileBits.
#[win32_derive::dllexport]
pub fn GetEnhMetaFileBits(ctx: &mut Context, hemf: HGDIOBJ, size: u32, buf: u32) -> u32 {
    get_bits(ctx, hemf, true, size, buf, "GetEnhMetaFileBits")
}

/// Whether `bits` start with a METAHEADER this reads (Wine metafile.c MF_Create_HMETAFILE's
/// checks: mtType 1 or 2, mtHeaderSize 9, version 0x100 or 0x300).
fn valid_wmf(bits: &[u8]) -> bool {
    matches!(u16_at(bits, 0), Some(1 | 2))
        && u16_at(bits, 2) == Some(METAHEADER_WORDS)
        && matches!(u16_at(bits, 4), Some(0x100 | 0x300))
}

/// Whether `bits` start with an ENHMETAHEADER (Wine enhmetafile.c EMF_Create_HENHMETAFILE:
/// iType EMR_HEADER and dSignature " EMF").
fn valid_emf(bits: &[u8]) -> bool {
    u32_at(bits, 0) == Some(EMR_HEADER) && u32_at(bits, 40) == Some(ENHMETA_SIGNATURE)
}

/// Wine: dlls/gdi32/metafile.c SetMetaFileBitsEx: NULL (ERROR_INVALID_DATA) for bits that
/// aren't a metafile; a disk metafile's header becomes a memory one's (mtType 1).
#[win32_derive::dllexport]
pub fn SetMetaFileBitsEx(ctx: &mut Context, size: u32, data: u32) -> HGDIOBJ {
    let Some(src) = crate::guest::user_bytes(&ctx.memory, data, size as usize) else {
        crate::kernel32::set_last_error(13); // ERROR_INVALID_DATA
        return HGDIOBJ::null();
    };
    if !valid_wmf(src) {
        crate::kernel32::set_last_error(13);
        return HGDIOBJ::null();
    }
    let mut bits = src.to_vec();
    if let [lo, hi, ..] = bits.as_mut_slice() {
        [*lo, *hi] = MEMORYMETAFILE.to_le_bytes();
    }
    // mtSize from the header, not the buffer size, when it fits (Wine: mh->mtSize * 2).
    if let Some(words) = u32_at(&bits, 6) {
        let n = (words as usize).saturating_mul(2);
        if n >= METAHEADER_SIZE && n <= bits.len() {
            bits.truncate(n);
        }
    }
    add_metafile(MetafileBits {
        enhanced: false,
        bits,
    })
}

/// Wine: dlls/gdi32/enhmetafile.c SetEnhMetaFileBits.
#[win32_derive::dllexport]
pub fn SetEnhMetaFileBits(ctx: &mut Context, size: u32, data: u32) -> HGDIOBJ {
    let Some(src) = crate::guest::user_bytes(&ctx.memory, data, size as usize) else {
        crate::kernel32::set_last_error(13);
        return HGDIOBJ::null();
    };
    if !valid_emf(src) {
        crate::kernel32::set_last_error(13);
        return HGDIOBJ::null();
    }
    let bits = src.to_vec();
    add_metafile(MetafileBits {
        enhanced: true,
        bits,
    })
}

/// Wine: dlls/gdi32/metafile.c CopyMetaFileW: a copy in memory; to a disk file (`file` not
/// NULL) is refused (NULL), logged.
#[win32_derive::dllexport]
pub fn CopyMetaFileA(_ctx: &mut Context, hmf: HGDIOBJ, file: u32) -> HGDIOBJ {
    if file != 0 {
        crate::faked::faked!("gdi32", "CopyMetaFile to a disk file: refused (NULL)");
        return HGDIOBJ::null();
    }
    match bits_of(hmf, false) {
        Some(m) => add_metafile(MetafileBits {
            enhanced: false,
            bits: m.bits.clone(),
        }),
        None => {
            crate::kernel32::set_last_error(6);
            HGDIOBJ::null()
        }
    }
}

/// Wine: dlls/gdi32/enhmetafile.c GetEnhMetaFileHeader: the ENHMETAHEADER's nSize bytes
/// (its size with no buffer), at most `size`.
#[win32_derive::dllexport]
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
mod tests {
    use super::*;

    // provenance: wine-data dlls/gdi32/tests/metafile.c test_mf_palette (palette_bits)
    /// Wine's test_mf_palette: a WMF with an 8-entry palette selected, realized, then the
    /// default palette selected and realized.
    #[test]
    fn wmf_palette_records_as_windows() {
        let mut r = Recorder::Wmf {
            records: Vec::new(),
            slots: Vec::new(),
            max_record: 0,
        };
        let pal: Vec<u32> = (0..8u32)
            .map(|i| {
                0x0400_0000
                    | ((0x30 + i * 0x10) << 16)
                    | ((0x20 + i * 0x10) << 8)
                    | (0x10 + i * 0x10)
            })
            .collect();
        let i = r.palette_slot(0x1050, &pal);
        r.wmf_record(META_SELECTPALETTE, &[i as u16]);
        r.wmf_record(META_REALIZEPALETTE, &[]);
        let def = [0u32; 20];
        let j = r.palette_slot(0x1001, &def);
        assert_eq!((i, j), (0, 1));
        let Recorder::Wmf {
            records,
            max_record,
            ..
        } = &r
        else {
            panic!()
        };
        // META_CREATEPALETTE: rdSize 0x15 words, then palVersion 0x300, 8 entries.
        assert_eq!(&records[..10], &[0x15, 0, 0, 0, 0xf7, 0, 0, 3, 8, 0]);
        assert_eq!(&records[10..14], &[0x10, 0x20, 0x30, 0x04]);
        // META_SELECTPALETTE index 0, META_REALIZEPALETTE.
        assert_eq!(&records[42..54], &[4, 0, 0, 0, 0x34, 2, 0, 0, 3, 0, 0, 0]);
        assert_eq!(*max_record, 0x2d);
    }

    #[test]
    fn emf_object_indices_start_at_one() {
        let mut r = Recorder::Emf {
            records: Vec::new(),
            nrecords: 0,
            slots: Vec::new(),
            pal_entries: Vec::new(),
        };
        assert_eq!(r.palette_slot(0x1050, &[0x0430_2010]), 1);
        let Recorder::Emf { records, .. } = &r else {
            panic!()
        };
        // EMR_CREATEPALETTE: size 0x14, ihPal 1, palVersion 0x300, 1 entry, its flags dropped.
        assert_eq!(u32_at(records, 0), Some(EMR_CREATEPALETTE));
        assert_eq!(u32_at(records, 4), Some(0x14));
        assert_eq!(u32_at(records, 8), Some(1));
        assert_eq!(u32_at(records, 12), Some(0x0008_0300 & 0xffff | (1 << 16)));
        assert_eq!(u32_at(records, 16), Some(0x0030_2010));
    }

    #[test]
    fn metafile_headers_checked() {
        assert!(valid_wmf(&[1, 0, 9, 0, 0, 3]));
        assert!(!valid_wmf(&[3, 0, 9, 0, 0, 3]));
        assert!(!valid_wmf(&[1, 0]));
        assert!(!valid_emf(&[1, 0, 0, 0]));
    }
}
