//! The OLE clipboard: OleSetClipboard, OleGetClipboard's IDataObject, OleFlushClipboard and
//! OleIsCurrentClipboard.
//!
//! - ole_set_clipboard and get_clipboard_uninitialized are ported from Wine's
//!   dlls/ole32/tests/clipboard.c test_set_clipboard and test_get_clipboard_uninitialized
//!   (test_cf_dataobject's "Ole Private Data" and "DataObject" checks included). The data
//!   objects are guest objects whose methods are the test callbacks.
//! - snapshot_get_data follows test_get_clipboard and Wine's snapshot_GetData,
//!   snapshot_QueryGetData and the other snapshot methods (dlls/ole32/clipboard.c).
//! - A data object's AddRef and Release are both CALLBACK_1, so the tests count its CALLBACK_1
//!   calls at each step: every AddRef and every Release is one, in the order Wine makes them.
//! - Where we differ from Wine (no clipboard window, eager rendering), the tests check our
//!   behaviour and the faked! line that says so.

use super::*;
use crate::ole32::{
    CoInitialize, CoUninitialize, OleFlushClipboard, OleGetClipboard, OleInitialize,
    OleIsCurrentClipboard, OleSetClipboard, OleUninitialize,
};
use crate::test_util::{CALLBACK_1, CALLBACK_3, CALLBACK_4, ON_CALLBACK, in_own_process};
use std::{cell::RefCell, rc::Rc};

const DATA1: u32 = 0x3000;
const DATA2: u32 = 0x3010;
const DATA_VTBL: u32 = 0x3100;
const ENUM: u32 = 0x3200;
const ENUM_VTBL: u32 = 0x3300;
const OUT: u32 = 0x3800;
const FMT: u32 = 0x3900;
const FMT2: u32 = 0x3920;
const MED: u32 = 0x3a00;
const IIDS: u32 = 0x3b00;
const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const LINDEX_ALL: u32 = u32::MAX;

#[derive(Default)]
struct Log {
    /// CALLBACK_1 calls (AddRef or Release) per data object.
    refs: Vec<u32>,
    /// GetData calls: (object, cf, tymed).
    get_data: Vec<(u32, u32, u32)>,
    /// The formats the data objects offer: (cf, ptd, tymed).
    formats: Vec<(u32, u32, u32)>,
    next: usize,
}

impl Log {
    fn refs(&self, obj: u32) -> usize {
        self.refs.iter().filter(|&&o| o == obj).count()
    }
}

fn setup() -> Context {
    let ctx = crate::test_util::context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
    // A vtable address stands for the registered methods (a translated program's).
    unsafe {
        *std::ptr::addr_of_mut!(IDataObject::VTABLE) = 0x5000;
        *std::ptr::addr_of_mut!(crate::ole32_stg::IStream::VTABLE) = 0x5100;
    }
    ctx
}

fn cf(name: &str) -> u32 {
    u32::from(crate::user32::user_atom(name).unwrap())
}

/// DATA1 and DATA2: data objects offering `formats`, whose GetData gives "data1" or "data2"
/// for CF_TEXT on TYMED_HGLOBAL (Wine's DataObjectImpl_CreateText).
fn sources(ctx: &mut Context, formats: Vec<(u32, u32, u32)>) -> Rc<RefCell<Log>> {
    for obj in [DATA1, DATA2] {
        ctx.memory.write::<u32>(obj, DATA_VTBL);
    }
    // QueryInterface, AddRef, Release, GetData, GetDataHere, QueryGetData,
    // GetCanonicalFormatEtc, SetData, EnumFormatEtc.
    let slots = [
        CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_3, CALLBACK_3, 0, 0, 0, CALLBACK_3,
    ];
    for (i, f) in slots.iter().enumerate() {
        ctx.memory.write::<u32>(DATA_VTBL + 4 * i as u32, *f);
    }
    ctx.memory.write::<u32>(ENUM, ENUM_VTBL);
    for (i, f) in [CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_4]
        .iter()
        .enumerate()
    {
        ctx.memory.write::<u32>(ENUM_VTBL + 4 * i as u32, *f);
    }
    let log = Rc::new(RefCell::new(Log {
        formats,
        ..Log::default()
    }));
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
            let mut l = l.borrow_mut();
            ctx.cpu.regs.eax = 0;
            match addr {
                CALLBACK_1 if a[0] == ENUM => {}
                CALLBACK_1 => l.refs.push(a[0]),
                // EnumFormatEtc(this, DATADIR_GET, ppenum)
                CALLBACK_3 if a[1] < 0x100 => {
                    assert_eq!(a[1], 1, "DATADIR_GET");
                    l.next = 0;
                    ctx.memory.write::<u32>(a[2], ENUM);
                }
                // GetData(this, fmt, med)
                CALLBACK_3 => {
                    let (cf, tymed) = (
                        ctx.memory.read::<u32>(a[1]) & 0xffff,
                        ctx.memory.read::<u32>(a[1] + 16),
                    );
                    l.get_data.push((a[0], cf, tymed));
                    if cf == 1 && tymed & TYMED_HGLOBAL != 0 {
                        let text: &[u8] = if a[0] == DATA1 {
                            b"data1\0"
                        } else {
                            b"data2\0"
                        };
                        let h = crate::kernel32::GlobalAlloc(
                            ctx,
                            crate::kernel32::GMEM::MOVEABLE,
                            text.len() as u32,
                        );
                        let p = crate::kernel32::GlobalLock(ctx, h);
                        crate::guest::write_user(&mut ctx.memory, p, text);
                        crate::kernel32::GlobalUnlock(ctx, h);
                        ctx.memory.write::<[u32; 3]>(a[2], [TYMED_HGLOBAL, h, 0]);
                    } else {
                        // A failing GetData may leave junk in pUnkForRelease.
                        ctx.memory.write::<u32>(a[2] + 8, 0xbad0_0bad);
                        ctx.cpu.regs.eax = DV_E_FORMATETC;
                    }
                }
                // IEnumFORMATETC::Next(this, 1, rgelt, NULL)
                CALLBACK_4 => {
                    assert_eq!(a[1], 1);
                    match l.formats.get(l.next).copied() {
                        Some((cf, ptd, tymed)) => {
                            ctx.memory
                                .write::<[u32; 5]>(a[2], [cf, ptd, 1, LINDEX_ALL, tymed]);
                            l.next += 1;
                        }
                        None => ctx.cpu.regs.eax = S_FALSE,
                    }
                }
                _ => panic!("unexpected callback {addr:#x}"),
            }
        }))
    });
    log
}

fn open(ctx: &mut Context) {
    assert!(crate::user32::OpenClipboard(ctx, HWND::from_raw(0)));
}

fn close(ctx: &mut Context) {
    assert!(crate::user32::CloseClipboard(ctx));
}

fn global_bytes(ctx: &mut Context, h: u32) -> Vec<u8> {
    let size = crate::kernel32::GlobalSize(ctx, h);
    let p = crate::kernel32::GlobalLock(ctx, h);
    let b = crate::guest::bytes(&ctx.memory, p, size as usize)
        .unwrap()
        .to_vec();
    crate::kernel32::GlobalUnlock(ctx, h);
    b
}

fn global_words(ctx: &mut Context, h: u32) -> Vec<u32> {
    global_bytes(ctx, h)
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn faked_hit(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, w, n)| *area == "ole32" && w.contains(what) && *n > 0)
}

fn fmt(ctx: &mut Context, at: u32, cf: u32, aspect: u32, lindex: u32, tymed: u32) -> u32 {
    ctx.memory
        .write::<[u32; 5]>(at, [cf, 0, aspect, lindex, tymed]);
    at
}

fn snapshot(ctx: &mut Context) -> u32 {
    ctx.memory.write::<u32>(OUT, 0xdead_beef);
    assert_eq!(OleGetClipboard(ctx, OUT), S_OK);
    let s = ctx.memory.read::<u32>(OUT);
    assert!(s != 0 && s != 0xdead_beef);
    s
}

#[test]
fn ole_set_clipboard() {
    in_own_process(concat!(module_path!(), "::ole_set_clipboard"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let cf_stream = cf("stream format");
        let cf_onemore = cf("one more format");
        // CF_TEXT twice: Ole Private Data lists both, only the first is first_use.
        let log = sources(
            ctx,
            vec![
                (1, 0, TYMED_HGLOBAL),
                (cf_stream, 0, TYMED_ISTREAM),
                (1, 0, TYMED_ISTREAM),
            ],
        );

        // Not without OleInitialize, CoInitialize or not.
        assert_eq!(OleSetClipboard(ctx, DATA1), CO_E_NOTINITIALIZED);
        assert_eq!(CoInitialize(ctx, 0), S_OK);
        assert_eq!(OleSetClipboard(ctx, DATA1), CO_E_NOTINITIALIZED);
        CoUninitialize(ctx);
        assert_eq!(OleInitialize(ctx, 0), S_OK);
        assert_eq!(log.borrow().refs(DATA1), 0);

        assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
        assert_eq!(log.borrow().refs(DATA1), 1, "AddRef'd");
        assert_eq!(OleIsCurrentClipboard(ctx, DATA1), S_OK);
        assert_eq!(OleIsCurrentClipboard(ctx, DATA2), S_FALSE);
        assert_eq!(OleIsCurrentClipboard(ctx, 0), S_FALSE);

        // test_cf_dataobject: Ole Private Data's layout and DataObject's window.
        open(ctx);
        let p = crate::user32::GetClipboardData(ctx, cf_ole_private_data());
        let words = global_words(ctx, p);
        // Wine sizes it sizeof(ole_priv_data) (which has one entry) + an entry per format + a
        // pad entry: 24 + 32 * (count + 2).
        let size = 24 + 32 * 5;
        assert_eq!(words.len(), size / 4);
        assert_eq!(words[..6], [0, size as u32, 1, 3, 0, 0]);
        assert_eq!(words[6..14], [1, 0, 1, LINDEX_ALL, TYMED_HGLOBAL, 1, 0, 0]);
        assert_eq!(
            words[14..22],
            [cf_stream, 0, 1, LINDEX_ALL, TYMED_ISTREAM, 1, 0, 0]
        );
        assert_eq!(words[22..30], [1, 0, 1, LINDEX_ALL, TYMED_ISTREAM, 0, 0, 0]);
        assert!(words[30..].iter().all(|&w| w == 0), "the two pad entries");
        let d = crate::user32::GetClipboardData(ctx, cf_dataobject());
        assert!(crate::kernel32::GlobalSize(ctx, d) >= 4);
        let owner = crate::user32::GetClipboardOwner(ctx).to_raw();
        assert_eq!(global_words(ctx, d)[0], owner);
        // Faked: no clipboard window, so the owner is NULL.
        assert_eq!(owner, 0);

        // Faked: CF_TEXT was rendered at once from the source's GetData on TYMED_HGLOBAL; the
        // stream-only format stays a promise.
        let t = crate::user32::GetClipboardData(ctx, 1);
        assert_eq!(global_bytes(ctx, t), b"data1\0");
        assert_eq!(*log.borrow().get_data, [(DATA1, 1, TYMED_HGLOBAL)]);
        assert!(crate::user32::IsClipboardFormatAvailable(ctx, cf_stream));
        assert_eq!(crate::user32::GetClipboardData(ctx, cf_stream), 0);
        close(ctx);
        assert!(faked_hit("formats are rendered at once"));
        assert!(faked_hit("other than TYMED_HGLOBAL isn't rendered"));

        // data2 replaces data1, which is Released.
        assert_eq!(OleSetClipboard(ctx, DATA2), S_OK);
        assert_eq!(log.borrow().refs(DATA1), 2, "Released");
        assert_eq!(log.borrow().refs(DATA2), 1);
        assert_eq!(OleIsCurrentClipboard(ctx, DATA1), S_FALSE);
        assert_eq!(OleIsCurrentClipboard(ctx, DATA2), S_OK);

        // A format put on directly survives OleFlushClipboard.
        let hblob = crate::kernel32::GlobalAlloc(
            ctx,
            crate::kernel32::GMEM::MOVEABLE | crate::kernel32::GMEM::ZEROINIT,
            10,
        );
        open(ctx);
        assert_eq!(
            crate::user32::SetClipboardData(ctx, cf_onemore, hblob),
            hblob
        );
        close(ctx);
        assert_eq!(OleFlushClipboard(ctx), S_OK);
        assert_eq!(log.borrow().refs(DATA2), 2, "Released");
        assert_eq!(OleIsCurrentClipboard(ctx, DATA1), S_FALSE);
        assert_eq!(OleIsCurrentClipboard(ctx, DATA2), S_FALSE);
        assert_eq!(OleIsCurrentClipboard(ctx, 0), S_FALSE);
        // Flushed: nothing more to do.
        assert_eq!(OleFlushClipboard(ctx), S_OK);
        open(ctx);
        assert_eq!(crate::user32::GetClipboardData(ctx, cf_onemore), hblob);
        let t = crate::user32::GetClipboardData(ctx, 1);
        assert_eq!(global_bytes(ctx, t), b"data2\0");
        let d = crate::user32::GetClipboardData(ctx, cf_dataobject());
        assert_eq!(global_words(ctx, d), [0], "flushed: NULL");
        close(ctx);

        // OleSetClipboard(NULL) empties the clipboard.
        assert_eq!(OleSetClipboard(ctx, 0), S_OK);
        open(ctx);
        assert_eq!(crate::user32::GetClipboardData(ctx, cf_onemore), 0);
        assert!(!crate::user32::IsClipboardFormatAvailable(ctx, 1));
        close(ctx);
        assert_eq!(log.borrow().refs(DATA1), 2);
        assert_eq!(log.borrow().refs(DATA2), 2);
        OleUninitialize(ctx);
    });
}

#[test]
fn get_clipboard_uninitialized() {
    in_own_process(
        concat!(module_path!(), "::get_clipboard_uninitialized"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(OleGetClipboard(ctx, 0), E_INVALIDARG);
            let s = snapshot(ctx);
            assert_eq!(OleFlushClipboard(ctx), E_FAIL);
            assert_eq!(OleIsCurrentClipboard(ctx, s), S_FALSE);
            assert_eq!(IDataObject::Release(ctx, s), 0);
        },
    );
}

#[test]
fn snapshot_get_data() {
    in_own_process(concat!(module_path!(), "::snapshot_get_data"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let cf_stream = cf("stream format");
        let log = sources(
            ctx,
            vec![(1, 0, TYMED_HGLOBAL), (cf_stream, 0, TYMED_ISTREAM)],
        );
        assert_eq!(OleInitialize(ctx, 0), S_OK);
        assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
        let s = snapshot(ctx);
        assert_eq!(
            snapshot(ctx),
            s,
            "the latest snapshot while the clipboard is unchanged"
        );
        assert_eq!(IDataObject::Release(ctx, s), 1);

        // QueryInterface: IUnknown and IDataObject.
        let unk = IIDS;
        let dobj = IIDS + 16;
        let other = IIDS + 32;
        ctx.memory.write::<[u8; 16]>(unk, IID_IUNKNOWN);
        ctx.memory.write::<[u8; 16]>(dobj, IID_IDATAOBJECT);
        ctx.memory.write::<[u8; 16]>(other, guid(0x0000_010c));
        assert_eq!(IDataObject::QueryInterface(ctx, s, dobj, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), s);
        assert_eq!(IDataObject::QueryInterface(ctx, s, unk, OUT), S_OK);
        assert_eq!(
            IDataObject::QueryInterface(ctx, s, other, OUT),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(IDataObject::QueryInterface(ctx, s, dobj, 0), E_INVALIDARG);
        assert_eq!(IDataObject::Release(ctx, s), 2);
        assert_eq!(IDataObject::Release(ctx, s), 1);

        // QueryGetData: DVASPECT_CONTENT, lindex -1, a format the clipboard has.
        let f = fmt(ctx, FMT, 1, 1, LINDEX_ALL, TYMED_HGLOBAL);
        assert_eq!(IDataObject::QueryGetData(ctx, s, f), S_OK);
        assert_eq!(IDataObject::QueryGetData(ctx, s, 0), E_INVALIDARG);
        let f2 = fmt(ctx, FMT2, 1, 2, LINDEX_ALL, TYMED_HGLOBAL);
        assert_eq!(IDataObject::QueryGetData(ctx, s, f2), DV_E_FORMATETC);
        let f2 = fmt(ctx, FMT2, 1, 1, 0, TYMED_HGLOBAL);
        assert_eq!(IDataObject::QueryGetData(ctx, s, f2), DV_E_FORMATETC);
        let f2 = fmt(ctx, FMT2, 0x7fff, 1, LINDEX_ALL, TYMED_HGLOBAL);
        assert_eq!(IDataObject::QueryGetData(ctx, s, f2), DV_E_CLIPFORMAT);

        // GetData goes to the source, which the snapshot then holds.
        assert_eq!(IDataObject::GetData(ctx, s, 0, MED), E_INVALIDARG);
        assert_eq!(IDataObject::GetData(ctx, s, f, 0), E_INVALIDARG);
        let before = log.borrow().get_data.len();
        assert_eq!(IDataObject::GetData(ctx, s, f, MED), S_OK);
        assert_eq!(
            log.borrow().get_data.len(),
            before + 1,
            "the source's GetData"
        );
        let [tymed, h, unk_rel] = ctx.memory.read::<[u32; 3]>(MED);
        assert_eq!((tymed, unk_rel), (TYMED_HGLOBAL, 0));
        assert_eq!(global_bytes(ctx, h), b"data1\0");
        assert_eq!(log.borrow().refs(DATA1), 2, "AddRef'd by the snapshot");

        // The other methods, as Wine's.
        assert_eq!(
            IDataObject::GetCanonicalFormatEtc(ctx, s, f, FMT2),
            DATA_S_SAMEFORMATETC
        );
        assert_eq!(
            ctx.memory.read::<[u32; 5]>(FMT2),
            [1, 0, 1, LINDEX_ALL, TYMED_HGLOBAL]
        );
        assert_eq!(
            IDataObject::GetCanonicalFormatEtc(ctx, s, 0, FMT2),
            E_INVALIDARG
        );
        assert_eq!(IDataObject::SetData(ctx, s, f, MED, 0), E_NOTIMPL);
        assert_eq!(IDataObject::DAdvise(ctx, s, f, 0, 0, OUT), E_NOTIMPL);
        assert_eq!(IDataObject::DUnadvise(ctx, s, 1), E_NOTIMPL);
        assert_eq!(IDataObject::EnumDAdvise(ctx, s, OUT), E_NOTIMPL);
        // Refused for now: EnumFormatEtc and GetDataHere.
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(IDataObject::EnumFormatEtc(ctx, s, 1, OUT), E_NOTIMPL);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert!(faked_hit("IDataObject::EnumFormatEtc: not implemented yet"));
        assert_eq!(IDataObject::GetDataHere(ctx, s, f, MED), E_NOTIMPL);
        assert!(faked_hit("IDataObject::GetDataHere: not implemented yet"));

        // A new source: a new snapshot.
        assert_eq!(OleSetClipboard(ctx, DATA2), S_OK);
        let s2 = snapshot(ctx);
        assert_ne!(s2, s);
        // Releasing the old snapshot releases the source it held.
        assert_eq!(IDataObject::Release(ctx, s), 0);
        assert_eq!(log.borrow().refs(DATA1), 4);

        // Flushed: GetData comes from the clipboard itself.
        assert_eq!(OleFlushClipboard(ctx), S_OK);
        let before = log.borrow().get_data.len();
        assert_eq!(IDataObject::GetData(ctx, s2, f, MED), S_OK);
        assert_eq!(log.borrow().get_data.len(), before, "not the source's");
        let [tymed, h, unk_rel] = ctx.memory.read::<[u32; 3]>(MED);
        assert_eq!((tymed, unk_rel), (TYMED_HGLOBAL, 0));
        assert_eq!(global_bytes(ctx, h), b"data2\0");
        // On a stream: Ole Private Data's entry has HGLOBAL, so any of the memory media do.
        let fs = fmt(ctx, FMT2, 1, 1, LINDEX_ALL, TYMED_ISTREAM);
        assert_eq!(IDataObject::GetData(ctx, s2, fs, MED), S_OK);
        let [tymed, stm, _] = ctx.memory.read::<[u32; 3]>(MED);
        assert_eq!(tymed, TYMED_ISTREAM);
        assert_ne!(stm, 0);
        // A medium neither offered: DV_E_TYMED.
        let fg = fmt(ctx, FMT2, 1, 1, LINDEX_ALL, TYMED_GDI);
        assert_eq!(IDataObject::GetData(ctx, s2, fg, MED), DV_E_TYMED);
        // lindex other than -1, a format it doesn't have, or a promise with no data.
        let fl = fmt(ctx, FMT2, 1, 1, 0, TYMED_HGLOBAL);
        assert_eq!(IDataObject::GetData(ctx, s2, fl, MED), DV_E_FORMATETC);
        let fu = fmt(ctx, FMT2, 0x7fff, 1, LINDEX_ALL, TYMED_HGLOBAL);
        assert_eq!(IDataObject::GetData(ctx, s2, fu, MED), DV_E_FORMATETC);
        let fp = fmt(ctx, FMT2, cf_stream, 1, LINDEX_ALL, TYMED_ISTREAM);
        assert_eq!(IDataObject::GetData(ctx, s2, fp, MED), DV_E_FORMATETC);

        assert_eq!(IDataObject::Release(ctx, s2), 0);
        // Every AddRef was matched by a Release.
        assert_eq!(log.borrow().refs(DATA1), 4);
        assert_eq!(log.borrow().refs(DATA2), 2);
        OleUninitialize(ctx);
    });
}

/// A format offered on TYMED_HGLOBAL and a stream is rendered through its HGLOBAL (Wine renders
/// such a format on WM_RENDERFORMAT, so it survives the flush).
#[test]
fn hglobal_or_stream_rendered() {
    in_own_process(
        concat!(module_path!(), "::hglobal_or_stream_rendered"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let log = sources(ctx, vec![(1, 0, TYMED_HGLOBAL | TYMED_ISTREAM)]);
            assert_eq!(OleInitialize(ctx, 0), S_OK);
            assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
            assert_eq!(*log.borrow().get_data, [(DATA1, 1, TYMED_HGLOBAL)]);
            assert_eq!(OleFlushClipboard(ctx), S_OK);
            open(ctx);
            let t = crate::user32::GetClipboardData(ctx, 1);
            assert_eq!(global_bytes(ctx, t), b"data1\0");
            close(ctx);
            assert!(faked_hit("rendered through GetData(TYMED_HGLOBAL)"));
            OleUninitialize(ctx);
        },
    );
}

/// The snapshot's GetData falling back to the clipboard for a stream writes the whole STGMEDIUM:
/// pUnkForRelease is NULL whatever the source's failed GetData left there.
// Wine: dlls/ole32/clipboard.c get_stgmed_for_stream
#[test]
fn stream_fallback_clears_unk_for_release() {
    in_own_process(
        concat!(module_path!(), "::stream_fallback_clears_unk_for_release"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            sources(ctx, vec![(1, 0, TYMED_HGLOBAL)]);
            assert_eq!(OleInitialize(ctx, 0), S_OK);
            assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
            let s = snapshot(ctx);
            // The source only serves HGLOBAL; the clipboard's CF_TEXT comes as a stream.
            let f = fmt(ctx, FMT, 1, 1, LINDEX_ALL, TYMED_ISTREAM);
            assert_eq!(IDataObject::GetData(ctx, s, f, MED), S_OK);
            let [tymed, stm, unk_rel] = ctx.memory.read::<[u32; 3]>(MED);
            assert_eq!(tymed, TYMED_ISTREAM);
            assert_ne!(stm, 0);
            assert_eq!(unk_rel, 0);
            assert_eq!(IDataObject::Release(ctx, s), 0);
            OleUninitialize(ctx);
        },
    );
}

/// A program emptying the clipboard takes OLE's source off it (Wine: WM_DESTROYCLIPBOARD); here
/// the next OLE call notices.
#[test]
fn emptied_by_program() {
    in_own_process(concat!(module_path!(), "::emptied_by_program"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let log = sources(ctx, vec![(1, 0, TYMED_HGLOBAL)]);
        assert_eq!(OleInitialize(ctx, 0), S_OK);
        assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
        open(ctx);
        assert!(crate::user32::EmptyClipboard(ctx));
        close(ctx);
        assert_eq!(OleIsCurrentClipboard(ctx, DATA1), S_FALSE);
        assert_eq!(log.borrow().refs(DATA1), 2, "Released");
        assert!(faked_hit("a program emptying the clipboard is noticed"));
        assert_eq!(OleFlushClipboard(ctx), S_OK);
        assert_eq!(log.borrow().refs(DATA1), 2);
        OleUninitialize(ctx);
    });
}

/// The process's last OleUninitialize lets the source go without its Release.
// Wine: dlls/ole32/clipboard.c clipbrd_uninitialize ("This reference is then leaked")
#[test]
fn uninitialize_leaks_source() {
    in_own_process(
        concat!(module_path!(), "::uninitialize_leaks_source"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let log = sources(ctx, vec![(1, 0, TYMED_HGLOBAL)]);
            assert_eq!(OleInitialize(ctx, 0), S_OK);
            assert_eq!(OleInitialize(ctx, 0), S_FALSE);
            assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
            OleUninitialize(ctx);
            assert_eq!(OleIsCurrentClipboard(ctx, DATA1), S_OK, "not the last");
            OleUninitialize(ctx);
            assert_eq!(OleIsCurrentClipboard(ctx, DATA1), S_FALSE);
            assert_eq!(log.borrow().refs(DATA1), 1, "not Released");
            // The rendered formats stay.
            open(ctx);
            assert_ne!(crate::user32::GetClipboardData(ctx, 1), 0);
            close(ctx);
        },
    );
}

/// A format's target device is freed and not kept (faked).
#[test]
fn target_device_not_kept() {
    in_own_process(concat!(module_path!(), "::target_device_not_kept"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let ptd = crate::ole32::CoTaskMemAlloc(ctx, 16);
        assert_ne!(ptd, 0);
        sources(ctx, vec![(1, ptd, TYMED_ISTREAM)]);
        assert_eq!(OleInitialize(ctx, 0), S_OK);
        assert_eq!(OleSetClipboard(ctx, DATA1), S_OK);
        assert!(faked_hit("target device isn't kept"));
        open(ctx);
        let p = crate::user32::GetClipboardData(ctx, cf_ole_private_data());
        assert_eq!(
            global_words(ctx, p)[6..11],
            [1, 0, 1, LINDEX_ALL, TYMED_ISTREAM]
        );
        close(ctx);
        OleUninitialize(ctx);
    });
}

/// A program translated without "dynamic ole32_clip": OleGetClipboard is refused, logged.
#[test]
fn get_clipboard_refused_without_layout() {
    in_own_process(
        concat!(module_path!(), "::get_clipboard_refused_without_layout"),
        || {
            let mut ctx = crate::test_util::context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
            let ctx = &mut ctx;
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(OleGetClipboard(ctx, OUT), REGDB_E_CLASSNOTREG);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        },
    );
}
