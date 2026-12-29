// provenance-default: wine-informed (behaviour and error codes from Wine's dlls/ole32/clipboard.c; own structure)
//! The OLE clipboard: OleSetClipboard, OleGetClipboard, OleFlushClipboard and
//! OleIsCurrentClipboard (the exports are in ole32.rs), over user32's clipboard. OleGetClipboard's
//! IDataObject (Wine's "snapshot") is a pseudo-DLL of its own, "ole32_clip", so a layout opts in
//! with "dynamic ole32_clip" and no ole32 importer's builtins renumber; without it OleGetClipboard
//! is refused (REGDB_E_CLASSNOTREG, logged).
//!
//! Where this differs from Wine (each logged with faked!):
//! - There is no clipboard window: user32 has no message-only windows (issue 1411). The clipboard
//!   is opened with NULL, so GetClipboardOwner and the "DataObject" format's window are NULL.
//! - So there is no WM_RENDERFORMAT either: OleSetClipboard renders each TYMED_HGLOBAL format at
//!   once. Formats offered only on other media stay delayed-rendering promises (NULL data).
//! - A program emptying the clipboard isn't seen as WM_DESTROYCLIPBOARD; the next OLE clipboard
//!   call notices the "DataObject" format is gone and releases the source then.
//! - No marshalled data object ("Wine Marshalled DataObject"): the snapshot reaches the source
//!   directly, as Wine's in-process unmarshal does.
//! - The snapshot's GetDataHere is refused (E_NOTIMPL) for now.

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    com::{self, com_methods},
    kernel32,
    ole32::guest_method,
    user32::{self, HWND},
};

pub const DLL: &str = "ole32_clip";

pub const S_OK: u32 = 0;
pub const S_FALSE: u32 = 1;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_FAIL: u32 = 0x8000_4005;
pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const E_OUTOFMEMORY: u32 = 0x8007_000e;
pub const DV_E_FORMATETC: u32 = 0x8004_0064;
pub const DV_E_TYMED: u32 = 0x8004_0069;
pub const DV_E_CLIPFORMAT: u32 = 0x8004_006a;
pub const DATA_S_SAMEFORMATETC: u32 = 0x0004_0130;
pub const CLIPBRD_E_CANT_OPEN: u32 = 0x8004_01d0;
pub const CLIPBRD_E_CANT_EMPTY: u32 = 0x8004_01d1;
pub const CLIPBRD_E_CANT_SET: u32 = 0x8004_01d2;
pub const CLIPBRD_E_CANT_CLOSE: u32 = 0x8004_01d4;
pub const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;

pub const TYMED_NULL: u32 = 0;
pub const TYMED_HGLOBAL: u32 = 1;
pub const TYMED_ISTREAM: u32 = 4;
pub const TYMED_ISTORAGE: u32 = 8;
pub const TYMED_GDI: u32 = 16;
pub const TYMED_MFPICT: u32 = 32;
pub const TYMED_ENHMF: u32 = 64;

const DATADIR_GET: u32 = 1;
const DVASPECT_CONTENT: u32 = 1;
const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_OEMTEXT: u32 = 7;
const CF_UNICODETEXT: u32 = 13;
const CF_ENHMETAFILE: u32 = 14;
const CF_HDROP: u32 = 15;
const CF_LOCALE: u32 = 16;

/// IDataObject's vtable slots (objidl.idl).
const ADDREF: u32 = 1;
const RELEASE: u32 = 2;
const GETDATA: u32 = 3;
const ENUMFORMATETC: u32 = 8;
/// IEnumFORMATETC::Next.
const NEXT: u32 = 3;

/// Formats taken from one EnumFormatEtc at most (a guard against an enumerator that never ends).
const MAX_FORMATS: u32 = 1024;
/// Wine's ole_priv_data header (unk1, size, unk2, count, unk3[2]) and entry (FORMATETC,
/// first_use, unk[2]) sizes.
const PRIV_HEADER: u32 = 24;
const PRIV_ENTRY: u32 = 32;

const IID_IUNKNOWN: [u8; 16] = guid(0x0000_0000);
const IID_IDATAOBJECT: [u8; 16] = guid(0x0000_010e);
const IID_IENUMFORMATETC: [u8; 16] = guid(0x0000_0103);

/// An OLE GUID {d1-0000-0000-C000-000000000046} as stored.
const fn guid(d1: u32) -> [u8; 16] {
    let a = d1.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
    ]
}

/// A FORMATETC: cfFormat (a WORD, padded), ptd, dwAspect, lindex, tymed. ptd is a pointer: a
/// 64-bit program's FORMATETC is 32 bytes with the last four at 8, 16, 20 and 24, a 32-bit one's
/// 20 (objidl.h). `wide` says which.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FormatEtc {
    pub cf: u32,
    pub ptd: u32,
    pub aspect: u32,
    pub lindex: u32,
    pub tymed: u32,
}

impl FormatEtc {
    const fn size(wide: bool) -> u32 {
        if wide { 32 } else { 20 }
    }

    /// A ptd above 4 GB, where no memory of the program's is, reads as u32::MAX.
    fn read(ctx: &Context, p: u32, wide: bool) -> Option<FormatEtc> {
        let w = |at: u32| rd32(ctx, p.wrapping_add(at));
        let [ptd, aspect, lindex, tymed] = if wide {
            [8, 16, 20, 24]
        } else {
            [4, 8, 12, 16]
        };
        let far = wide && w(12)? != 0;
        Some(FormatEtc {
            cf: w(0)? & 0xffff,
            ptd: if far { u32::MAX } else { w(ptd)? },
            aspect: w(aspect)?,
            lindex: w(lindex)?,
            tymed: w(tymed)?,
        })
    }

    fn bytes(&self, wide: bool) -> Vec<u8> {
        let &FormatEtc {
            cf,
            ptd,
            aspect,
            lindex,
            tymed,
        } = self;
        let words = if wide {
            vec![cf, 0, ptd, 0, aspect, lindex, tymed, 0]
        } else {
            vec![cf, ptd, aspect, lindex, tymed]
        };
        words.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
}

/// A STGMEDIUM's size, and where its handle and pUnkForRelease are: 24 bytes, 8 and 16 in a
/// 64-bit program (`wide`), 12 bytes, 4 and 8 in a 32-bit one.
const fn medium_layout(wide: bool) -> (u32, u32, u32) {
    if wide { (24, 8, 16) } else { (12, 4, 8) }
}

/// Zero the STGMEDIUM at `med`.
fn clear_medium(ctx: &mut Context, med: u32) {
    let (size, _, _) = medium_layout(ctx.cpu.long_mode());
    let zeros = [0u8; 24];
    if let Some(zeros) = zeros.get(..size as usize) {
        crate::guest::write_user(&mut ctx.memory, med, zeros);
    }
}

struct Snapshot {
    refs: u32,
    /// The source data object, AddRef'd at the snapshot's first GetData (Wine: snapshot->data,
    /// from get_current_dataobject).
    data: u32,
}

#[derive(Default)]
struct Clip {
    /// The data object OleSetClipboard was given, AddRef'd (Wine: ole_clipbrd->src_data).
    src: u32,
    /// Its formats as enumerated, for OleSetClipboard's rendering.
    formats: Vec<(FormatEtc, bool)>,
    /// Bumped whenever the OLE clipboard changes: the latest snapshot is reused while it's
    /// current (Wine compares GetClipboardSequenceNumber, which user32 doesn't count: issue 1411).
    generation: u32,
    latest: Option<(u32, u32)>,
    snapshots: crate::fxhash::FxHashMap<u32, Snapshot>,
    /// The snapshots' IEnumFORMATETCs.
    enums: crate::fxhash::FxHashMap<u32, FormatEnum>,
}

/// A clipboard format as EnumFormatEtc lists it: its FORMATETC (ptd unused) and its target
/// device's bytes (a DVTARGETDEVICE, its size first), if it has one.
#[derive(Clone, Debug, PartialEq)]
struct Listed {
    fmt: FormatEtc,
    td: Option<Vec<u8>>,
}

/// An IEnumFORMATETC over a copy of the formats taken when it was made (Wine: enum_fmtetc).
struct FormatEnum {
    refs: u32,
    pos: u32,
    formats: std::sync::Arc<Vec<Listed>>,
}

static CLIP: std::sync::Mutex<Option<Clip>> = std::sync::Mutex::new(None);

fn clip<R>(f: impl FnOnce(&mut Clip) -> R) -> R {
    let mut g = CLIP.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

fn rd32(ctx: &Context, addr: u32) -> Option<u32> {
    crate::guest::bytes(&ctx.memory, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn put32(ctx: &mut Context, addr: u32, v: u32) {
    if addr != 0 {
        crate::guest::write_user(&mut ctx.memory, addr, &v.to_le_bytes());
    }
}

fn alloc(ctx: &mut Context, size: u32) -> u32 {
    let p = kernel32::lock().process_heap.alloc(&mut ctx.memory, size);
    if p != 0 {
        crate::guest::write_user(&mut ctx.memory, p, &vec![0u8; size as usize]);
    }
    p
}

fn free(ctx: &mut Context, p: u32) {
    if p != 0 {
        kernel32::lock().process_heap.free(&mut ctx.memory, p);
    }
}

fn format_id(name: &str) -> u32 {
    user32::user_atom(name).map_or(0, u32::from)
}

/// "Ole Private Data": the source's FORMATETCs (Wine: ole_private_data_clipboard_format).
pub fn cf_ole_private_data() -> u32 {
    format_id("Ole Private Data")
}

/// "DataObject": the OLE clipboard window's handle (Wine: dataobject_clipboard_format).
pub fn cf_dataobject() -> u32 {
    format_id("DataObject")
}

/// A copy of the HGLOBAL `src` (Wine: dup_global_mem); 0 when `src` is NULL or the copy can't
/// be made.
fn dup_global(ctx: &mut Context, src: u32) -> u32 {
    if src == 0 {
        return 0;
    }
    let size = kernel32::GlobalSize(ctx, src);
    let dst = kernel32::GlobalAlloc(ctx, kernel32::GMEM::MOVEABLE, size);
    if dst == 0 {
        return 0;
    }
    let s = kernel32::GlobalLock(ctx, src);
    let d = kernel32::GlobalLock(ctx, dst);
    let bytes = crate::guest::bytes(&ctx.memory, s, size as usize).map(<[u8]>::to_vec);
    if let Some(b) = bytes {
        crate::guest::write_user(&mut ctx.memory, d, &b);
    }
    kernel32::GlobalUnlock(ctx, dst);
    kernel32::GlobalUnlock(ctx, src);
    dst
}

/// A new moveable HGLOBAL holding `bytes`; 0 when it can't be made.
fn global_with(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let h = kernel32::GlobalAlloc(ctx, kernel32::GMEM::MOVEABLE, bytes.len() as u32);
    if h != 0 {
        let p = kernel32::GlobalLock(ctx, h);
        crate::guest::write_user(&mut ctx.memory, p, bytes);
        kernel32::GlobalUnlock(ctx, h);
    }
    h
}

fn global_free(ctx: &mut Context, h: u32) {
    kernel32::GlobalFree(ctx, crate::Ptr::new(h));
}

fn open(ctx: &mut Context) -> bool {
    user32::OpenClipboard(ctx, HWND::from_raw(0))
}

/// Whether OLE's source is gone from the clipboard: a program emptied it (Wine's clipboard window
/// gets WM_DESTROYCLIPBOARD and releases the source then). Checked at each OLE clipboard call.
fn drop_if_emptied(ctx: &mut Context) {
    let cf = cf_dataobject();
    let src = clip(|c| c.src);
    if src == 0 || user32::IsClipboardFormatAvailable(ctx, cf) {
        return;
    }
    crate::faked::faked!(
        "ole32",
        "OLE clipboard: no clipboard window, so a program emptying the clipboard is noticed at the next OLE clipboard call (Wine: WM_DESTROYCLIPBOARD)"
    );
    set_src(ctx, 0);
}

/// Release the current source and take `data` (AddRef'd) in its place.
// Wine: dlls/ole32/clipboard.c set_src_dataobject (without the marshalling)
fn set_src(ctx: &mut Context, data: u32) {
    let old = clip(|c| {
        c.formats.clear();
        c.generation = c.generation.wrapping_add(1);
        std::mem::replace(&mut c.src, 0)
    });
    if old != 0 {
        guest_method(ctx, old, RELEASE, &[]);
    }
    if data != 0 {
        guest_method(ctx, data, ADDREF, &[]);
        clip(|c| c.src = data);
    }
}

/// The source's DATADIR_GET formats: None with EnumFormatEtc's failure.
fn enum_formats(ctx: &mut Context, data: u32) -> Result<Vec<FormatEtc>, u32> {
    // The enumerator's pointer, then the one FORMATETC asked for.
    let wide = ctx.cpu.long_mode();
    let pointer = crate::guest::ptr_size(ctx);
    let out = alloc(ctx, pointer.wrapping_add(FormatEtc::size(wide)));
    if out == 0 {
        return Err(E_OUTOFMEMORY);
    }
    let fe = out.wrapping_add(pointer);
    let hr = guest_method(ctx, data, ENUMFORMATETC, &[DATADIR_GET, out]).unwrap_or(E_FAIL);
    let en = crate::guest::read_ptr(ctx, out)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let mut fmts = Vec::new();
    if hr & 0x8000_0000 == 0 && en != 0 {
        while (fmts.len() as u32) < MAX_FORMATS
            && guest_method(ctx, en, NEXT, &[1, fe, 0]) == Some(S_OK)
        {
            let Some(mut f) = FormatEtc::read(ctx, fe, wide) else {
                break;
            };
            if f.ptd != 0 {
                crate::faked::faked!(
                    "ole32",
                    "OleSetClipboard: a format's target device isn't kept (Ole Private Data lists it with none)"
                );
                if f.ptd != u32::MAX {
                    crate::ole32::CoTaskMemFree(ctx, f.ptd);
                }
                f.ptd = 0;
            }
            fmts.push(f);
        }
        guest_method(ctx, en, RELEASE, &[]);
    }
    free(ctx, out);
    if hr & 0x8000_0000 != 0 {
        return Err(hr);
    }
    Ok(fmts)
}

/// Put the source's formats on the open clipboard: a promise (NULL data) per format at its first
/// use, then "Ole Private Data" listing them all.
// Wine: dlls/ole32/clipboard.c set_clipboard_formats (the ole_priv_data layout: a header, an
// entry per format and a zeroed pad entry, sized sizeof(ole_priv_data) -- which holds one entry --
// plus an entry per format plus the pad, so one more zeroed entry trails; first_use marks a
// format's first entry)
fn set_clipboard_formats(ctx: &mut Context, data: u32) -> u32 {
    let fmts = match enum_formats(ctx, data) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let count = fmts.len() as u32;
    let needed = PRIV_ENTRY
        .saturating_mul(count.saturating_add(2))
        .saturating_add(PRIV_HEADER);
    let mut priv_data = Vec::with_capacity(needed as usize);
    for v in [0, needed, 1, count, 0, 0] {
        priv_data.extend_from_slice(&u32::to_le_bytes(v));
    }
    let mut listed = Vec::with_capacity(fmts.len());
    for (i, f) in fmts.iter().enumerate() {
        let first_use = !fmts.iter().take(i).any(|g| g.cf == f.cf);
        // The block is only ole32's to read: its entries keep the 20-byte form in both.
        priv_data.extend_from_slice(&f.bytes(false));
        priv_data.extend_from_slice(&u32::to_le_bytes(first_use as u32));
        priv_data.extend_from_slice(&[0u8; 8]);
        if first_use {
            user32::SetClipboardData(ctx, f.cf, 0);
        }
        listed.push((*f, first_use));
    }
    priv_data.extend_from_slice(&[0u8; 2 * PRIV_ENTRY as usize]);
    clip(|c| c.formats = listed);
    let h = global_with(ctx, &priv_data);
    if h == 0 {
        return E_OUTOFMEMORY;
    }
    if user32::SetClipboardData(ctx, cf_ole_private_data(), h) == 0 {
        global_free(ctx, h);
        return CLIPBRD_E_CANT_SET;
    }
    S_OK
}

/// "DataObject": the clipboard window's handle, NULL once flushed (Wine: set_dataobject_format).
fn set_dataobject_format(ctx: &mut Context, hwnd: u32) -> u32 {
    let h = global_with(ctx, &hwnd.to_le_bytes());
    if h == 0 {
        return E_OUTOFMEMORY;
    }
    if user32::SetClipboardData(ctx, cf_dataobject(), h) == 0 {
        global_free(ctx, h);
        return CLIPBRD_E_CANT_SET;
    }
    S_OK
}

/// Render the source's formats now, onto the open clipboard: each TYMED_HGLOBAL one is copied
/// from the source's GetData (Wine: render_format's get_data_from_global, which Wine runs on
/// WM_RENDERFORMAT). A format that fails, or is offered on another medium, stays a promise.
fn render_formats(ctx: &mut Context, data: u32) {
    let fmts: Vec<FormatEtc> = clip(|c| {
        c.formats
            .iter()
            .filter(|(_, first)| *first)
            .map(|(f, _)| *f)
            .collect()
    });
    if fmts.is_empty() {
        return;
    }
    crate::faked::faked!(
        "ole32",
        "OleSetClipboard: no clipboard window, so formats are rendered at once (Wine renders them on WM_RENDERFORMAT)"
    );
    let wide = ctx.cpu.long_mode();
    let (medium_size, handle_at, _) = medium_layout(wide);
    let format_size = FormatEtc::size(wide);
    let scratch = alloc(ctx, format_size.wrapping_add(medium_size));
    if scratch == 0 {
        return;
    }
    let (fe, med) = (scratch, scratch.wrapping_add(format_size));
    for f in fmts {
        // Wine's render_format prefers ISTORAGE, then ISTREAM, then HGLOBAL; all three end as an
        // HGLOBAL on the clipboard, so a format with HGLOBAL in its mask renders through that.
        if f.tymed & TYMED_HGLOBAL == 0 {
            crate::faked::faked!(
                "ole32",
                "OleSetClipboard: a format offered on a medium other than TYMED_HGLOBAL isn't rendered (stays a delayed-rendering promise)"
            );
            continue;
        }
        if f.tymed & (TYMED_ISTORAGE | TYMED_ISTREAM) != 0 {
            crate::faked::faked!(
                kind: "differs",
                "ole32",
                "OleSetClipboard: a format offered on HGLOBAL and a stream or storage is rendered through GetData(TYMED_HGLOBAL) (Wine asks for the storage or stream first)"
            );
        }
        let want = FormatEtc {
            tymed: TYMED_HGLOBAL,
            ..f
        };
        crate::guest::write_user(&mut ctx.memory, fe, &want.bytes(wide));
        clear_medium(ctx, med);
        let hr = guest_method(ctx, data, GETDATA, &[fe, med]).unwrap_or(E_FAIL);
        if hr & 0x8000_0000 != 0 {
            continue;
        }
        let at = med.wrapping_add(handle_at);
        let far = wide && rd32(ctx, at.wrapping_add(4)) != Some(0);
        let h = if far { 0 } else { rd32(ctx, at).unwrap_or(0) };
        let copy = dup_global(ctx, h);
        crate::ole32::ReleaseStgMedium(ctx, med);
        if copy != 0 && user32::SetClipboardData(ctx, f.cf, copy) == 0 {
            global_free(ctx, copy);
        }
    }
    free(ctx, scratch);
}

// Wine: dlls/ole32/clipboard.c OleSetClipboard (CO_E_NOTINITIALIZED without OleInitialize on
// this thread; open, empty, take the source, list its formats, "DataObject", close; on failure
// the source is dropped)
pub fn ole_set_clipboard(ctx: &mut Context, data: u32) -> u32 {
    if !crate::ole32::ole_initialized(ctx) {
        return CO_E_NOTINITIALIZED;
    }
    if !open(ctx) {
        return CLIPBRD_E_CANT_OPEN;
    }
    let mut hr = S_OK;
    if !user32::EmptyClipboard(ctx) {
        hr = CLIPBRD_E_CANT_EMPTY;
    } else {
        set_src(ctx, data);
        if data != 0 {
            hr = set_clipboard_formats(ctx, data);
            if hr & 0x8000_0000 == 0 {
                hr = set_dataobject_format(ctx, 0);
            }
            if hr & 0x8000_0000 == 0 {
                render_formats(ctx, data);
            }
        }
    }
    if !user32::CloseClipboard(ctx) {
        hr = CLIPBRD_E_CANT_CLOSE;
    }
    if hr & 0x8000_0000 != 0 {
        set_src(ctx, 0);
    }
    hr
}

// Wine: dlls/ole32/clipboard.c OleGetClipboard (NULL out E_INVALIDARG; the latest snapshot while
// the clipboard is unchanged, else a new one; works without OleInitialize)
pub fn ole_get_clipboard(ctx: &mut Context, obj: u32) -> u32 {
    if obj == 0 {
        return E_INVALIDARG;
    }
    put32(ctx, obj, 0);
    drop_if_emptied(ctx);
    let latest = clip(|c| {
        let generation = c.generation;
        match c.latest {
            Some((snap, g)) if g == generation => {
                if let Some(s) = c.snapshots.get_mut(&snap) {
                    s.refs = s.refs.saturating_add(1);
                }
                Some(snap)
            }
            _ => None,
        }
    });
    let snap = match latest {
        Some(s) => s,
        None => {
            let s = match com::try_new_object_ptr(
                ctx,
                DLL,
                std::ptr::addr_of_mut!(IDataObject::VTABLE),
                IDataObject::EXPORTS,
            ) {
                Ok(s) => s,
                Err(hr) => return hr,
            };
            clip(|c| {
                c.snapshots.insert(s, Snapshot { refs: 1, data: 0 });
                c.latest = Some((s, c.generation));
            });
            s
        }
    };
    put32(ctx, obj, snap);
    S_OK
}

// Wine: dlls/ole32/clipboard.c OleFlushClipboard (E_FAIL without OleInitialize; nothing to do
// without a source; else the formats are rendered, "DataObject" becomes NULL and the source is
// released, the formats staying on the clipboard)
pub fn ole_flush_clipboard(ctx: &mut Context) -> u32 {
    if !crate::ole32::ole_initialized(ctx) {
        return E_FAIL;
    }
    drop_if_emptied(ctx);
    if clip(|c| c.src) == 0 {
        return S_OK;
    }
    if !open(ctx) {
        return CLIPBRD_E_CANT_OPEN;
    }
    // (The formats were rendered at OleSetClipboard: Wine's WM_RENDERALLFORMATS.)
    let hr = set_dataobject_format(ctx, 0);
    set_src(ctx, 0);
    if !user32::CloseClipboard(ctx) {
        return CLIPBRD_E_CANT_CLOSE;
    }
    hr
}

// Wine: dlls/ole32/clipboard.c OleIsCurrentClipboard (S_FALSE for NULL)
pub fn ole_is_current_clipboard(ctx: &mut Context, data: u32) -> u32 {
    drop_if_emptied(ctx);
    if data != 0 && data == clip(|c| c.src) {
        S_OK
    } else {
        S_FALSE
    }
}

/// OleUninitialize's last call in the process: the source is let go without its Release ("This
/// reference is then leaked").
// Wine: dlls/ole32/clipboard.c clipbrd_uninitialize (AddRef, then set_src_dataobject(NULL))
pub fn uninitialize() {
    clip(|c| {
        c.src = 0;
        c.formats.clear();
        c.generation = c.generation.wrapping_add(1);
    });
}

/// The type of medium the clipboard's data of a non-OLE format can be had on.
// Wine: dlls/ole32/clipboard.c get_tymed_from_nonole_cf
fn tymed_of_nonole_cf(cf: u32) -> u32 {
    match cf {
        // (CF_LOCALE: Windows' answer, a todo_wine line of ole32's clipboard.c.)
        0xc000.. | CF_TEXT | CF_OEMTEXT | CF_UNICODETEXT | CF_HDROP | CF_LOCALE => {
            TYMED_ISTREAM | TYMED_HGLOBAL
        }
        CF_ENHMETAFILE => TYMED_ENHMF,
        CF_METAFILEPICT => TYMED_MFPICT,
        CF_BITMAP => TYMED_GDI,
        _ => TYMED_NULL,
    }
}

/// The first "Ole Private Data" entry for `cf` on the open clipboard (Wine: get_priv_data,
/// find_format_in_list).
fn priv_entry(ctx: &mut Context, cf: u32) -> Option<FormatEtc> {
    let h = user32::GetClipboardData(ctx, cf_ole_private_data());
    if h == 0 {
        return None;
    }
    let size = kernel32::GlobalSize(ctx, h);
    let p = kernel32::GlobalLock(ctx, h);
    let count = rd32(ctx, p.wrapping_add(12)).unwrap_or(0);
    let fits = size
        .saturating_sub(PRIV_HEADER)
        .checked_div(PRIV_ENTRY)
        .unwrap_or(0);
    let found = (0..count.min(fits))
        .filter_map(|i| {
            FormatEtc::read(
                ctx,
                p.wrapping_add(PRIV_ENTRY.wrapping_mul(i).wrapping_add(PRIV_HEADER)),
                false,
            )
        })
        .find(|f| f.cf == cf);
    kernel32::GlobalUnlock(ctx, h);
    found
}

/// The snapshot's GetData from the clipboard itself (no source, or the source failed).
// Wine: dlls/ole32/clipboard.c snapshot_GetData (after the source), get_stgmed_for_global,
// get_stgmed_for_stream
fn get_data_from_clipboard(ctx: &mut Context, fmt: FormatEtc, med: u32) -> u32 {
    if fmt.lindex != u32::MAX || !user32::IsClipboardFormatAvailable(ctx, fmt.cf) {
        return DV_E_FORMATETC;
    }
    let mask = match priv_entry(ctx, fmt.cf) {
        Some(entry) => {
            // (Entries here never have a target device: td_equal(fmt->ptd, NULL).)
            if fmt.ptd != entry.ptd {
                return DV_E_FORMATETC;
            }
            let media = TYMED_ISTREAM | TYMED_HGLOBAL | TYMED_ISTORAGE;
            let m = fmt.tymed & entry.tymed;
            if m == 0 && entry.tymed & media != 0 {
                fmt.tymed & media
            } else {
                m
            }
        }
        None => fmt.tymed & tymed_of_nonole_cf(fmt.cf),
    };
    if mask == 0 {
        return DV_E_TYMED;
    }
    let h = user32::GetClipboardData(ctx, fmt.cf);
    if h == 0 {
        return DV_E_FORMATETC;
    }
    if mask & (TYMED_HGLOBAL | TYMED_ISTREAM) == 0 {
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "OleGetClipboard's IDataObject::GetData: only TYMED_HGLOBAL and TYMED_ISTREAM come from the clipboard (storage, metafile and bitmap media: E_FAIL)"
        );
        return E_FAIL;
    }
    let dup = dup_global(ctx, h);
    if dup == 0 {
        return E_OUTOFMEMORY;
    }
    let (_, handle_at, unk_at) = medium_layout(ctx.cpu.long_mode());
    clear_medium(ctx, med);
    let out = med.wrapping_add(handle_at);
    if mask & TYMED_HGLOBAL != 0 {
        put32(ctx, med, TYMED_HGLOBAL);
        put32(ctx, out, dup);
        return S_OK;
    }
    let hr = crate::ole32_stg::create_stream_on_hglobal(ctx, dup, true, out);
    if hr != S_OK {
        global_free(ctx, dup);
        return hr;
    }
    put32(ctx, med, TYMED_ISTREAM);
    put32(ctx, med.wrapping_add(unk_at), 0);
    S_OK
}

/// The open clipboard's formats for EnumFormatEtc: the "Ole Private Data" entries when the
/// clipboard has them (target devices from the offsets they store), else each of its formats
/// (EnumClipboardFormats) with the media tymed_of_nonole_cf gives it.
// Wine: dlls/ole32/clipboard.c get_priv_data (Wine copies the header's size without checking
// it; here entries and target devices past the block are left out)
fn clipboard_formats(ctx: &mut Context) -> Vec<Listed> {
    let h = user32::GetClipboardData(ctx, cf_ole_private_data());
    let p = if h != 0 {
        kernel32::GlobalLock(ctx, h)
    } else {
        0
    };
    if p != 0 {
        let size = kernel32::GlobalSize(ctx, h).min(rd32(ctx, p.wrapping_add(4)).unwrap_or(0));
        let count = rd32(ctx, p.wrapping_add(12)).unwrap_or(0);
        let fits = size
            .saturating_sub(PRIV_HEADER)
            .checked_div(PRIV_ENTRY)
            .unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count.min(fits) {
            let at = p.wrapping_add(PRIV_HEADER.wrapping_add(PRIV_ENTRY.wrapping_mul(i)));
            let Some(mut fmt) = FormatEtc::read(ctx, at, false) else {
                break;
            };
            let off = std::mem::take(&mut fmt.ptd);
            let td = (off != 0)
                .then(|| {
                    let len = rd32(ctx, p.wrapping_add(off))?;
                    (off.checked_add(len)? <= size)
                        .then(|| {
                            crate::guest::bytes(&ctx.memory, p.wrapping_add(off), len as usize)
                        })
                        .flatten()
                        .map(<[u8]>::to_vec)
                })
                .flatten();
            out.push(Listed { fmt, td });
        }
        kernel32::GlobalUnlock(ctx, h);
        return out;
    }
    let mut out = Vec::new();
    let mut cf = 0;
    while (out.len() as u32) < MAX_FORMATS {
        cf = user32::EnumClipboardFormats(ctx, cf);
        if cf == 0 {
            break;
        }
        out.push(Listed {
            fmt: FormatEtc {
                cf,
                ptd: 0,
                aspect: DVASPECT_CONTENT,
                lindex: u32::MAX,
                tymed: tymed_of_nonole_cf(cf),
            },
            td: None,
        });
    }
    out
}

/// A new IEnumFORMATETC over `formats`, at `pos`, written to `out`.
// Wine: dlls/ole32/clipboard.c enum_fmtetc_construct
fn new_format_enum(
    ctx: &mut Context,
    formats: std::sync::Arc<Vec<Listed>>,
    pos: u32,
    out: u32,
) -> u32 {
    let e = match com::try_new_object_ptr(
        ctx,
        DLL,
        std::ptr::addr_of_mut!(IEnumFORMATETC::VTABLE),
        IEnumFORMATETC::EXPORTS,
    ) {
        Ok(e) => e,
        Err(hr) => return hr,
    };
    clip(|c| {
        c.enums.insert(
            e,
            FormatEnum {
                refs: 1,
                pos,
                formats,
            },
        )
    });
    put32(ctx, out, e);
    S_OK
}

pub mod IDataObject {
    use super::*;

    com_methods!(
        "IDataObject",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetData",
            "GetDataHere",
            "QueryGetData",
            "GetCanonicalFormatEtc",
            "SetData",
            "EnumFormatEtc",
            "DAdvise",
            "DUnadvise",
            "EnumDAdvise"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // Wine: dlls/ole32/clipboard.c snapshot_QueryInterface (NULL out E_INVALIDARG; IUnknown and
    // IDataObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_INVALIDARG;
        }
        put32(ctx, ppv, 0);
        let iid =
            crate::guest::bytes(&ctx.memory, riid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok());
        match iid {
            Some(i) if i == IID_IUNKNOWN || i == IID_IDATAOBJECT => {
                AddRef(ctx, this);
                put32(ctx, ppv, this);
                S_OK
            }
            _ => E_NOINTERFACE,
        }
    }

    // Wine: dlls/ole32/clipboard.c snapshot_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        clip(|c| {
            c.snapshots.get_mut(&this).map_or(0, |s| {
                s.refs = s.refs.saturating_add(1);
                s.refs
            })
        })
    }

    // Wine: dlls/ole32/clipboard.c snapshot_Release (the last one forgets the latest snapshot
    // and releases the source it holds)
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = clip(|c| {
            let Some(s) = c.snapshots.get_mut(&this) else {
                return (0, None);
            };
            s.refs = s.refs.saturating_sub(1);
            if s.refs > 0 {
                return (s.refs, None);
            }
            if c.latest.is_some_and(|(l, _)| l == this) {
                c.latest = None;
            }
            (0, c.snapshots.remove(&this).map(|s| s.data))
        });
        if let Some(data) = gone {
            if data != 0 {
                guest_method(ctx, data, RELEASE, &[]);
            }
            free(ctx, this);
        }
        refs
    }

    // Wine: dlls/ole32/clipboard.c snapshot_GetData (NULL arguments E_INVALIDARG; the medium is
    // zeroed; the source's GetData when there is one and it succeeds, else the clipboard's data)
    #[win32_derive::dllexport]
    pub fn GetData(ctx: &mut Context, this: u32, pformatetcIn: u32, pmedium: u32) -> u32 {
        if pformatetcIn == 0 || pmedium == 0 {
            return E_INVALIDARG;
        }
        clear_medium(ctx, pmedium);
        drop_if_emptied(ctx);
        if !open(ctx) {
            return CLIPBRD_E_CANT_OPEN;
        }
        // The source, as Wine's get_current_dataobject unmarshals it (AddRef'd, held).
        let take = clip(|c| {
            let src = c.src;
            match c.snapshots.get_mut(&this) {
                Some(s) if s.data == 0 && src != 0 => {
                    s.data = src;
                    (src, true)
                }
                Some(s) => (s.data, false),
                None => (0, false),
            }
        });
        let (data, new) = take;
        if new {
            guest_method(ctx, data, ADDREF, &[]);
        }
        let mut hr = E_FAIL;
        if data != 0 {
            hr = guest_method(ctx, data, GETDATA, &[pformatetcIn, pmedium]).unwrap_or(E_FAIL);
        }
        if data == 0 || hr & 0x8000_0000 != 0 {
            hr = match FormatEtc::read(ctx, pformatetcIn, ctx.cpu.long_mode()) {
                Some(fmt) => get_data_from_clipboard(ctx, fmt, pmedium),
                None => E_INVALIDARG,
            };
        }
        if !user32::CloseClipboard(ctx) {
            hr = CLIPBRD_E_CANT_CLOSE;
        }
        hr
    }

    #[win32_derive::dllexport]
    pub fn GetDataHere(_ctx: &mut Context, _this: u32, _pformatetc: u32, _pmedium: u32) -> u32 {
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "OleGetClipboard's IDataObject::GetDataHere: not implemented yet (E_NOTIMPL; Wine fills the caller's medium)"
        );
        E_NOTIMPL
    }

    // Wine: dlls/ole32/clipboard.c snapshot_QueryGetData (NULL E_INVALIDARG; DVASPECT_CONTENT
    // and lindex -1 only; whether the clipboard has the format)
    #[win32_derive::dllexport]
    pub fn QueryGetData(ctx: &mut Context, _this: u32, pformatetc: u32) -> u32 {
        if pformatetc == 0 {
            return E_INVALIDARG;
        }
        let Some(fmt) = FormatEtc::read(ctx, pformatetc, ctx.cpu.long_mode()) else {
            return E_INVALIDARG;
        };
        if fmt.aspect != DVASPECT_CONTENT || fmt.lindex != u32::MAX {
            return DV_E_FORMATETC;
        }
        drop_if_emptied(ctx);
        if user32::IsClipboardFormatAvailable(ctx, fmt.cf) {
            S_OK
        } else {
            DV_E_CLIPFORMAT
        }
    }

    // Wine: dlls/ole32/clipboard.c snapshot_GetCanonicalFormatEtc (NULL E_INVALIDARG; the
    // format is copied out; DATA_S_SAMEFORMATETC)
    #[win32_derive::dllexport]
    pub fn GetCanonicalFormatEtc(
        ctx: &mut Context,
        _this: u32,
        pformatectIn: u32,
        pformatetcOut: u32,
    ) -> u32 {
        if pformatectIn == 0 || pformatetcOut == 0 {
            return E_INVALIDARG;
        }
        let size = FormatEtc::size(ctx.cpu.long_mode()) as usize;
        let bytes = crate::guest::bytes(&ctx.memory, pformatectIn, size).map(<[u8]>::to_vec);
        if let Some(b) = bytes {
            crate::guest::write_user(&mut ctx.memory, pformatetcOut, &b);
        }
        DATA_S_SAMEFORMATETC
    }

    // Wine: dlls/ole32/clipboard.c snapshot_SetData ("The OLE Clipboard does not implement this
    // method": E_NOTIMPL)
    #[win32_derive::dllexport]
    pub fn SetData(
        _ctx: &mut Context,
        _this: u32,
        _pformatetc: u32,
        _pmedium: u32,
        _fRelease: u32,
    ) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/ole32/clipboard.c snapshot_EnumFormatEtc (the out pointer NULL first; only
    // DATADIR_GET, else E_NOTIMPL; the clipboard opened around get_priv_data). A NULL out
    // pointer is E_INVALIDARG here (Wine writes through it).
    #[win32_derive::dllexport]
    pub fn EnumFormatEtc(
        ctx: &mut Context,
        _this: u32,
        dwDirection: u32,
        ppenumFormatEtc: u32,
    ) -> u32 {
        if ppenumFormatEtc == 0 {
            return E_INVALIDARG;
        }
        put32(ctx, ppenumFormatEtc, 0);
        if dwDirection != DATADIR_GET {
            return E_NOTIMPL;
        }
        if !open(ctx) {
            return CLIPBRD_E_CANT_OPEN;
        }
        let formats = std::sync::Arc::new(clipboard_formats(ctx));
        let mut hr = new_format_enum(ctx, formats, 0, ppenumFormatEtc);
        if !user32::CloseClipboard(ctx) {
            hr = CLIPBRD_E_CANT_CLOSE;
        }
        hr
    }

    // Wine: dlls/ole32/clipboard.c snapshot_DAdvise (E_NOTIMPL)
    #[win32_derive::dllexport]
    pub fn DAdvise(
        _ctx: &mut Context,
        _this: u32,
        _pformatetc: u32,
        _advf: u32,
        _pAdvSink: u32,
        _pdwConnection: u32,
    ) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/ole32/clipboard.c snapshot_DUnadvise (E_NOTIMPL)
    #[win32_derive::dllexport]
    pub fn DUnadvise(_ctx: &mut Context, _this: u32, _dwConnection: u32) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/ole32/clipboard.c snapshot_EnumDAdvise (E_NOTIMPL)
    #[win32_derive::dllexport]
    pub fn EnumDAdvise(_ctx: &mut Context, _this: u32, _ppenumAdvise: u32) -> u32 {
        E_NOTIMPL
    }
}

/// The IEnumFORMATETC of OleGetClipboard's IDataObject::EnumFormatEtc.
pub mod IEnumFORMATETC {
    use super::*;

    com_methods!(
        "IEnumFORMATETC",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Next",
            "Skip",
            "Reset",
            "Clone"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// The enumerator's formats and position.
    fn state(this: u32) -> Option<(std::sync::Arc<Vec<Listed>>, u32)> {
        clip(|c| c.enums.get(&this).map(|e| (e.formats.clone(), e.pos)))
    }

    fn set_pos(this: u32, pos: u32) {
        clip(|c| {
            if let Some(e) = c.enums.get_mut(&this) {
                e.pos = pos;
            }
        })
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_QueryInterface (the out pointer
    // NULL first; IUnknown and IEnumFORMATETC). A NULL out pointer is E_INVALIDARG here.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_INVALIDARG;
        }
        put32(ctx, ppv, 0);
        let iid =
            crate::guest::bytes(&ctx.memory, riid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok());
        match iid {
            Some(i) if i == IID_IUNKNOWN || i == IID_IENUMFORMATETC => {
                AddRef(ctx, this);
                put32(ctx, ppv, this);
                S_OK
            }
            _ => E_NOINTERFACE,
        }
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        clip(|c| {
            c.enums.get_mut(&this).map_or(0, |e| {
                e.refs = e.refs.saturating_add(1);
                e.refs
            })
        })
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_Release (the last one frees it)
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = clip(|c| {
            let Some(e) = c.enums.get_mut(&this) else {
                return (0, false);
            };
            e.refs = e.refs.saturating_sub(1);
            if e.refs > 0 {
                return (e.refs, false);
            }
            c.enums.remove(&this);
            (0, true)
        });
        if gone {
            free(ctx, this);
        }
        refs
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_Next (up to celt formats from the
    // position: S_OK when celt were left, else S_FALSE; each target device copied with
    // CoTaskMemAlloc; pceltFetched optional)
    #[win32_derive::dllexport]
    pub fn Next(ctx: &mut Context, this: u32, celt: u32, rgelt: u32, pceltFetched: u32) -> u32 {
        let Some((formats, mut pos)) = state(this) else {
            return E_INVALIDARG;
        };
        let wide = ctx.cpu.long_mode();
        let count = formats.len() as u32;
        let mut hr = S_FALSE;
        let mut fetched = 0u32;
        if pos < count {
            let mut n = count.saturating_sub(pos);
            if n >= celt {
                n = celt;
                hr = S_OK;
            }
            for i in 0..n {
                let Some(l) = formats.get(pos as usize) else {
                    break;
                };
                pos = pos.saturating_add(1);
                let mut f = l.fmt;
                if let Some(td) = &l.td {
                    f.ptd = crate::ole32::CoTaskMemAlloc(ctx, td.len() as u32);
                    if f.ptd == 0 {
                        set_pos(this, pos);
                        return E_OUTOFMEMORY;
                    }
                    crate::guest::write_user(&mut ctx.memory, f.ptd, td);
                }
                crate::guest::write_user(
                    &mut ctx.memory,
                    rgelt.wrapping_add(i.wrapping_mul(FormatEtc::size(wide))),
                    &f.bytes(wide),
                );
                fetched = i.wrapping_add(1);
            }
        }
        set_pos(this, pos);
        if pceltFetched != 0 {
            put32(ctx, pceltFetched, fetched);
        }
        hr
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_Skip (past the end: at the end,
    // S_FALSE)
    #[win32_derive::dllexport]
    pub fn Skip(_ctx: &mut Context, this: u32, celt: u32) -> u32 {
        let Some((formats, pos)) = state(this) else {
            return E_INVALIDARG;
        };
        let count = formats.len() as u32;
        match pos.checked_add(celt) {
            Some(p) if p <= count => {
                set_pos(this, p);
                S_OK
            }
            _ => {
                set_pos(this, count);
                S_FALSE
            }
        }
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_Reset
    #[win32_derive::dllexport]
    pub fn Reset(_ctx: &mut Context, this: u32) -> u32 {
        if state(this).is_none() {
            return E_INVALIDARG;
        }
        set_pos(this, 0);
        S_OK
    }

    // Wine: dlls/ole32/clipboard.c OLEClipbrd_IEnumFORMATETC_Clone (NULL out E_INVALIDARG; a
    // new enumerator over the same formats at the same position)
    #[win32_derive::dllexport]
    pub fn Clone(ctx: &mut Context, this: u32, ppenum: u32) -> u32 {
        if ppenum == 0 {
            return E_INVALIDARG;
        }
        let Some((formats, pos)) = state(this) else {
            return E_INVALIDARG;
        };
        new_format_enum(ctx, formats, pos, ppenum)
    }
}

#[cfg(all(test, feature = "x64"))]
#[path = "ole32_clip_x64_tests.rs"]
mod tests_x64;

#[cfg(test)]
#[path = "ole32_clip_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ole32_clip_enum_tests.rs"]
mod enum_tests;
