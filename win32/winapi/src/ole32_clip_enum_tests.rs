//! OleGetClipboard's IDataObject::EnumFormatEtc and its IEnumFORMATETC, and user32's
//! EnumClipboardFormats. Expected values ported from Wine's dlls/ole32/tests/clipboard.c:
//! test_nonole_clipboard (the empty clipboard's enumerator; each non-OLE format with its
//! media), test_enum_fmtetc (DATADIR_SET E_NOTIMPL; the source isn't asked; Next, Reset, Skip
//! and Clone) and Wine's get_priv_data for the "Ole Private Data" path; and
//! dlls/user32/tests/clipboard.c for EnumClipboardFormats (not open: ERROR_CLIPBOARD_NOT_OPEN).

use super::*;
use crate::ole32::{OleGetClipboard, OleInitialize, OleSetClipboard, OleUninitialize};
use crate::test_util::{CALLBACK_1, CALLBACK_3, CALLBACK_4, ON_CALLBACK, in_own_process};

const OUT: u32 = 0x3800;
const FMT: u32 = 0x3900;
const FETCHED: u32 = 0x3980;
const CLONE: u32 = 0x3990;
const DATA: u32 = 0x3000;
const DATA_VTBL: u32 = 0x3100;
const SRC_ENUM: u32 = 0x3200;
const SRC_ENUM_VTBL: u32 = 0x3300;

fn setup() -> Context {
    let ctx = crate::test_util::context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
    unsafe {
        *std::ptr::addr_of_mut!(IDataObject::VTABLE) = 0x5000;
        *std::ptr::addr_of_mut!(IEnumFORMATETC::VTABLE) = 0x5200;
        *std::ptr::addr_of_mut!(crate::ole32_stg::IStream::VTABLE) = 0x5100;
    }
    ctx
}

fn global(ctx: &mut Context) -> u32 {
    crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, 8)
}

fn snapshot(ctx: &mut Context) -> u32 {
    assert_eq!(OleGetClipboard(ctx, OUT), S_OK);
    ctx.memory.read::<u32>(OUT)
}

fn enumerator(ctx: &mut Context, snap: u32) -> u32 {
    ctx.memory.write::<u32>(OUT, 0xdead_beef);
    assert_eq!(
        IDataObject::EnumFormatEtc(ctx, snap, DATADIR_GET, OUT),
        S_OK
    );
    let e = ctx.memory.read::<u32>(OUT);
    assert!(e != 0 && e != 0xdead_beef);
    e
}

/// One Next: (hr, the FORMATETC as words, fetched).
fn next(ctx: &mut Context, e: u32) -> (u32, [u32; 5], u32) {
    ctx.memory.write::<[u32; 5]>(FMT, [0xcccc_cccc; 5]);
    ctx.memory.write::<u32>(FETCHED, 0xcccc_cccc);
    let hr = IEnumFORMATETC::Next(ctx, e, 1, FMT, FETCHED);
    (
        hr,
        ctx.memory.read::<[u32; 5]>(FMT),
        ctx.memory.read::<u32>(FETCHED),
    )
}

#[test]
fn enum_clipboard_formats_as_wine() {
    in_own_process(
        concat!(module_path!(), "::enum_clipboard_formats_as_wine"),
        || {
            let mut ctx = setup();
            crate::kernel32::set_last_error(0xdead);
            assert_eq!(crate::user32::EnumClipboardFormats(&mut ctx, 0), 0);
            assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1418);
            assert!(crate::user32::OpenClipboard(&mut ctx, HWND::from_raw(0)));
            assert!(crate::user32::EmptyClipboard(&mut ctx));
            crate::kernel32::set_last_error(0xdead);
            assert_eq!(crate::user32::EnumClipboardFormats(&mut ctx, 0), 0);
            assert_eq!(
                crate::kernel32::GetLastError(&mut ctx),
                0,
                "empty: ERROR_SUCCESS"
            );
            let custom = u32::from(crate::user32::user_atom("enum test format").unwrap());
            for cf in [CF_TEXT, custom, CF_HDROP] {
                let h = global(&mut ctx);
                assert_eq!(crate::user32::SetClipboardData(&mut ctx, cf, h), h);
            }
            let mut seen = Vec::new();
            let mut cf = 0;
            loop {
                cf = crate::user32::EnumClipboardFormats(&mut ctx, cf);
                if cf == 0 {
                    break;
                }
                seen.push(cf);
            }
            assert_eq!(
                seen,
                [CF_TEXT, custom, CF_HDROP],
                "in the order they were set"
            );
            assert_eq!(crate::user32::EnumClipboardFormats(&mut ctx, 0x1234), 0);
            assert!(crate::user32::CloseClipboard(&mut ctx));
        },
    );
}

#[test]
fn non_ole_formats_as_wine() {
    in_own_process(concat!(module_path!(), "::non_ole_formats_as_wine"), || {
        let mut ctx = setup();
        assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
        // The empty clipboard: an enumerator with nothing (test_nonole_clipboard 1581-1588).
        assert!(crate::user32::OpenClipboard(&mut ctx, HWND::from_raw(0)));
        assert!(crate::user32::EmptyClipboard(&mut ctx));
        assert!(crate::user32::CloseClipboard(&mut ctx));
        let s = snapshot(&mut ctx);
        let e = enumerator(&mut ctx, s);
        assert_eq!(next(&mut ctx, e).0, S_FALSE);
        assert_eq!(IEnumFORMATETC::Release(&mut ctx, e), 0);
        assert_eq!(IDataObject::Release(&mut ctx, s), 0);

        let custom = u32::from(crate::user32::user_atom("my format").unwrap());
        assert!(crate::user32::OpenClipboard(&mut ctx, HWND::from_raw(0)));
        for cf in [CF_TEXT, custom, CF_ENHMETAFILE, CF_HDROP] {
            let h = global(&mut ctx);
            crate::user32::SetClipboardData(&mut ctx, cf, h);
        }
        assert!(crate::user32::CloseClipboard(&mut ctx));
        let s = snapshot(&mut ctx);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(
            IDataObject::EnumFormatEtc(&mut ctx, s, 2, OUT),
            E_NOTIMPL,
            "DATADIR_SET"
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        let e = enumerator(&mut ctx, s);
        let stream_or_global = TYMED_ISTREAM | TYMED_HGLOBAL;
        // (The last three are user32's: CF_LOCALE, CF_OEMTEXT and CF_UNICODETEXT, made of those
        // set; CF_LOCALE's media are Windows', a todo_wine. Windows lists CF_METAFILEPICT too;
        // user32 doesn't make it of the CF_ENHMETAFILE, and says so.)
        for (cf, tymed) in [
            (CF_TEXT, stream_or_global),
            (custom, stream_or_global),
            (CF_ENHMETAFILE, TYMED_ENHMF),
            (CF_HDROP, stream_or_global),
            (16, stream_or_global),
            (7, stream_or_global),
            (13, stream_or_global),
        ] {
            assert_eq!(next(&mut ctx, e), (S_OK, [cf, 0, 1, u32::MAX, tymed], 1));
        }
        let (hr, _, fetched) = next(&mut ctx, e);
        assert_eq!((hr, fetched), (S_FALSE, 0));
        // The clipboard isn't left open.
        assert!(crate::user32::OpenClipboard(&mut ctx, HWND::from_raw(0)));
        assert!(crate::user32::CloseClipboard(&mut ctx));

        // Reset, Skip and Clone (test_enum_fmtetc).
        assert_eq!(IEnumFORMATETC::Reset(&mut ctx, e), S_OK);
        assert_eq!(IEnumFORMATETC::Skip(&mut ctx, e, 2), S_OK);
        ctx.memory.write::<u32>(CLONE, 0);
        assert_eq!(IEnumFORMATETC::Clone(&mut ctx, e, CLONE), S_OK);
        let c = ctx.memory.read::<u32>(CLONE);
        assert!(c != 0 && c != e);
        assert_eq!(next(&mut ctx, e).1[0], CF_ENHMETAFILE);
        assert_eq!(
            next(&mut ctx, c).1[0],
            CF_ENHMETAFILE,
            "the clone keeps the position"
        );
        assert_eq!(IEnumFORMATETC::Clone(&mut ctx, e, 0), E_INVALIDARG);
        assert_eq!(
            IEnumFORMATETC::Skip(&mut ctx, e, 8),
            S_FALSE,
            "past the end"
        );
        assert_eq!(next(&mut ctx, e).0, S_FALSE);
        // Several at once: fewer left than asked is S_FALSE with the count.
        assert_eq!(IEnumFORMATETC::Reset(&mut ctx, e), S_OK);
        assert_eq!(IEnumFORMATETC::Skip(&mut ctx, e, 1), S_OK);
        assert_eq!(
            IEnumFORMATETC::Next(&mut ctx, e, 8, 0x3a00, FETCHED),
            S_FALSE
        );
        assert_eq!(ctx.memory.read::<u32>(FETCHED), 6);
        assert_eq!(ctx.memory.read::<u32>(0x3a00 + 2 * 20), CF_HDROP);
        assert_eq!(IEnumFORMATETC::Reset(&mut ctx, e), S_OK);
        assert_eq!(
            IEnumFORMATETC::Next(&mut ctx, e, 2, 0x3a00, 0),
            S_OK,
            "no count wanted"
        );
        assert_eq!(IEnumFORMATETC::Next(&mut ctx, e, 0, 0x3a00, FETCHED), S_OK);
        assert_eq!(ctx.memory.read::<u32>(FETCHED), 0);
        // QueryInterface: IUnknown and IEnumFORMATETC.
        ctx.memory.write::<[u8; 16]>(0x3b00, IID_IENUMFORMATETC);
        assert_eq!(
            IEnumFORMATETC::QueryInterface(&mut ctx, e, 0x3b00, OUT),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), e);
        ctx.memory.write::<[u8; 16]>(0x3b00, IID_IDATAOBJECT);
        assert_eq!(
            IEnumFORMATETC::QueryInterface(&mut ctx, e, 0x3b00, OUT),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(IEnumFORMATETC::Release(&mut ctx, e), 1);
        assert_eq!(IEnumFORMATETC::Release(&mut ctx, e), 0);
        assert_eq!(IEnumFORMATETC::Release(&mut ctx, c), 0);
        assert_eq!(IDataObject::Release(&mut ctx, s), 0);
        OleUninitialize(&mut ctx);
    });
}

/// After OleSetClipboard, the formats come from "Ole Private Data" (the source's own
/// FORMATETCs, its aspects and media), and the source isn't asked again.
#[test]
fn ole_private_data_formats() {
    in_own_process(
        concat!(module_path!(), "::ole_private_data_formats"),
        || {
            let mut ctx = setup();
            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            ctx.memory.write::<u32>(DATA, DATA_VTBL);
            let slots = [
                CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_3, CALLBACK_3, 0, 0, 0, CALLBACK_3,
            ];
            for (i, f) in slots.iter().enumerate() {
                ctx.memory.write::<u32>(DATA_VTBL + 4 * i as u32, *f);
            }
            ctx.memory.write::<u32>(SRC_ENUM, SRC_ENUM_VTBL);
            for (i, f) in [CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_4]
                .iter()
                .enumerate()
            {
                ctx.memory.write::<u32>(SRC_ENUM_VTBL + 4 * i as u32, *f);
            }
            let custom = u32::from(crate::user32::user_atom("priv format").unwrap());
            let offered = [(CF_TEXT, 1u32, TYMED_HGLOBAL), (custom, 4, TYMED_ISTREAM)];
            let calls = std::rc::Rc::new(std::cell::Cell::new((0usize, 0usize)));
            let c = calls.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    ctx.cpu.regs.eax = 0;
                    let (mut enums, mut next) = c.get();
                    match addr {
                        CALLBACK_1 => {}
                        CALLBACK_3 if a[1] < 0x100 => {
                            enums += 1;
                            next = 0;
                            ctx.memory.write::<u32>(a[2], SRC_ENUM);
                        }
                        // GetData: nothing rendered (fails).
                        CALLBACK_3 => ctx.cpu.regs.eax = DV_E_FORMATETC,
                        CALLBACK_4 => match offered.get(next) {
                            Some(&(cf, aspect, tymed)) => {
                                ctx.memory
                                    .write::<[u32; 5]>(a[2], [cf, 0, aspect, u32::MAX, tymed]);
                                next += 1;
                            }
                            None => ctx.cpu.regs.eax = S_FALSE,
                        },
                        _ => panic!("unexpected callback {addr:#x}"),
                    }
                    c.set((enums, next));
                }))
            });
            assert_eq!(OleSetClipboard(&mut ctx, DATA), S_OK);
            let enums_before = calls.get().0;
            let s = snapshot(&mut ctx);
            let e = enumerator(&mut ctx, s);
            assert_eq!(
                calls.get().0,
                enums_before,
                "the source's EnumFormatEtc isn't called"
            );
            assert_eq!(
                next(&mut ctx, e),
                (S_OK, [CF_TEXT, 0, 1, u32::MAX, TYMED_HGLOBAL], 1)
            );
            assert_eq!(
                next(&mut ctx, e),
                (S_OK, [custom, 0, 4, u32::MAX, TYMED_ISTREAM], 1)
            );
            assert_eq!(next(&mut ctx, e).0, S_FALSE);
            assert_eq!(IEnumFORMATETC::Release(&mut ctx, e), 0);
            assert_eq!(IDataObject::Release(&mut ctx, s), 0);
            assert_eq!(OleSetClipboard(&mut ctx, 0), S_OK);
            OleUninitialize(&mut ctx);
        },
    );
}

/// A target device in "Ole Private Data" (an offset into the block) is copied to a new
/// CoTaskMemAlloc block for each Next (Wine: get_priv_data's td_offs_to_ptr, copy_formatetc).
#[test]
fn ole_private_data_target_device_copied() {
    in_own_process(
        concat!(module_path!(), "::ole_private_data_target_device_copied"),
        || {
            let mut ctx = setup();
            // Header (unk, size, unk, count, 2 x unk), one entry, then a 12-byte target device.
            let size = PRIV_HEADER + PRIV_ENTRY + 12;
            let h = crate::kernel32::GlobalAlloc(&mut ctx, crate::kernel32::GMEM::MOVEABLE, size);
            let p = crate::kernel32::GlobalLock(&mut ctx, h);
            let td_off = PRIV_HEADER + PRIV_ENTRY;
            ctx.memory.write::<[u32; 6]>(p, [0, size, 0, 1, 0, 0]);
            ctx.memory
                .write::<[u32; 8]>(p + PRIV_HEADER, [CF_TEXT, td_off, 1, u32::MAX, 1, 1, 0, 0]);
            ctx.memory
                .write::<[u32; 3]>(p + td_off, [12, 0x1111, 0x2222]);
            crate::kernel32::GlobalUnlock(&mut ctx, h);
            assert!(crate::user32::OpenClipboard(&mut ctx, HWND::from_raw(0)));
            assert!(crate::user32::EmptyClipboard(&mut ctx));
            crate::user32::SetClipboardData(&mut ctx, cf_ole_private_data(), h);
            assert!(crate::user32::CloseClipboard(&mut ctx));
            let s = snapshot(&mut ctx);
            let e = enumerator(&mut ctx, s);
            let (hr, f, n) = next(&mut ctx, e);
            assert_eq!((hr, n), (S_OK, 1));
            assert_eq!(f[0], CF_TEXT);
            let td = f[1];
            assert!(td != 0 && td != p + td_off, "a copy");
            assert_eq!(ctx.memory.read::<[u32; 3]>(td), [12, 0x1111, 0x2222]);
            assert_eq!(IEnumFORMATETC::Reset(&mut ctx, e), S_OK);
            let td2 = next(&mut ctx, e).1[1];
            assert!(td2 != 0 && td2 != td, "a new copy each time");
            crate::ole32::CoTaskMemFree(&mut ctx, td);
            crate::ole32::CoTaskMemFree(&mut ctx, td2);
            assert_eq!(IEnumFORMATETC::Release(&mut ctx, e), 0);
            assert_eq!(IDataObject::Release(&mut ctx, s), 0);
        },
    );
}
