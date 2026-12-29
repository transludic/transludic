//! A 64-bit program's FORMATETC (32 bytes), STGMEDIUM (24) and STATSTG (80, cbSize at 16, clsid
//! at 56): the layouts of objidl.h with 8-byte pointers (STATSTG's also recorded,
//! user32/testdata/doom_layouts.w64.wine.txt). The program's object writes the whole
//! structure into the block it is given, which has to have room for it.

use std::{cell::Cell, rc::Rc, sync::Arc};

use super::*;
use crate::{
    kernel32, ole32,
    ole32_stg::IStream,
    test_util::{CALLBACK_64, ON_CALLBACK, context_of, in_own_process},
};

/// A COM object of the program's and its table.
const OBJECT: u32 = 0x1_0400;
const TABLE: u32 = 0x1_0500;
const OUT: u32 = 0x1_0100;
const COUNT: u32 = 0x1_0140;
const BUF: u32 = 0x1_0800;
const JUNK: u32 = 0xeeee_eeee;

fn setup() -> Context {
    let mut ctx = context_of(0x40_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    ctx
}

fn long(ctx: &mut Context) {
    ctx.cpu.long_mode = true;
    ctx.cpu64.regs.rsp = 0x7000;
}

/// Every method of the object at OBJECT is `answer`, given the call's number and arguments.
fn program_object(
    ctx: &mut Context,
    mut answer: impl FnMut(&mut Context, u32, [u64; 3]) -> u32 + 'static,
) -> Rc<Cell<u32>> {
    ctx.memory.write::<u64>(OBJECT, TABLE.into());
    for slot in 0..24 {
        ctx.memory
            .write::<u64>(TABLE + 8 * slot, CALLBACK_64.into());
    }
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
            let r = &ctx.cpu64.regs;
            let args = [r.rcx, r.rdx, r.r8];
            let call = seen.get();
            seen.set(call + 1);
            let result = answer(ctx, call, args);
            ctx.cpu64.regs.rax = result.into();
        }));
    });
    calls
}

/// The bytes left in the process-heap block at `block` from `at` on.
fn room(ctx: &mut Context, block: u32, at: u32) -> u32 {
    let size = kernel32::lock().process_heap.size(&mut ctx.memory, block);
    size.saturating_sub(at - block)
}

#[test]
fn a_programs_enumerator_writes_a_whole_formatetc() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_programs_enumerator_writes_a_whole_formatetc"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            program_object(ctx, |ctx, call, args| match call {
                // EnumFormatEtc: the enumerator is the same object.
                0 => {
                    ctx.memory.write::<u64>(args[2] as u32, OBJECT.into());
                    0
                }
                // Next: one format, every byte of it written.
                1 => {
                    let fe = args[2] as u32;
                    assert!(room(ctx, fe - 8, fe) >= 32);
                    let words = [0xabcd_000d, JUNK, 0, 0, 1, u32::MAX, 1, JUNK];
                    ctx.memory.write::<[u32; 8]>(fe, words);
                    0
                }
                _ => 1,
            });
            long(ctx);
            let want = FormatEtc {
                cf: 13,
                ptd: 0,
                aspect: 1,
                lindex: u32::MAX,
                tymed: 1,
            };
            assert_eq!(enum_formats(ctx, OBJECT), Ok(vec![want]));
        },
    );
}

#[test]
fn a_programs_get_data_writes_a_whole_stgmedium() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_programs_get_data_writes_a_whole_stgmedium"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let data = kernel32::GlobalAlloc(ctx, kernel32::GMEM::MOVEABLE, 16);
            assert_ne!(data, 0);
            let calls = program_object(ctx, move |ctx, _, args| {
                let (fe, med) = (args[1] as u32, args[2] as u32);
                assert!(room(ctx, fe, med) >= 24);
                assert_eq!(ctx.memory.read::<u32>(fe + 20), u32::MAX, "lindex");
                assert_eq!(ctx.memory.read::<u32>(fe + 24), 1, "tymed");
                assert_eq!(ctx.memory.read::<[u64; 3]>(med), [0; 3]);
                // TYMED_HGLOBAL, the handle at 8, no pUnkForRelease.
                ctx.memory.write::<[u32; 2]>(med, [1, JUNK]);
                ctx.memory.write::<[u64; 2]>(med + 8, [data.into(), 0]);
                0
            });
            let format = FormatEtc {
                cf: 13,
                ptd: 0,
                aspect: 1,
                lindex: u32::MAX,
                tymed: 1,
            };
            clip(|c| c.formats = vec![(format, true)]);
            long(ctx);
            render_formats(ctx, OBJECT);
            assert_eq!(calls.get(), 1);
            // The medium was released by the handle at 8.
            assert_eq!(kernel32::GlobalSize(ctx, data), 0);
        },
    );
}

#[test]
fn a_programs_storage_writes_a_whole_statstg() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_programs_storage_writes_a_whole_statstg"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            program_object(ctx, |ctx, _, args| {
                let stat = args[1] as u32;
                assert!(room(ctx, stat, stat) >= 80);
                ctx.memory.write::<[u32; 20]>(stat, [JUNK; 20]);
                ctx.memory.write::<[u8; 16]>(stat + 56, [0x11; 16]);
                0
            });
            ctx.memory.write::<[u8; 32]>(OUT, [0xcc; 32]);
            long(ctx);
            assert_eq!(ole32::ReadClassStg(ctx, OBJECT, OUT), 0);
            assert_eq!(ctx.memory.read::<[u8; 16]>(OUT), [0x11; 16]);
            assert_eq!(ctx.memory.read::<[u8; 16]>(OUT + 16), [0xcc; 16]);
        },
    );
}

#[test]
fn our_objects_write_the_callers_layouts() {
    in_own_process(
        concat!(module_path!(), "::our_objects_write_the_callers_layouts"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // The objects are made as a 32-bit program's and called as a 64-bit one's.
            unsafe {
                *std::ptr::addr_of_mut!(IStream::VTABLE) = 0x5000;
                *std::ptr::addr_of_mut!(IEnumFORMATETC::VTABLE) = 0x5200;
            }
            assert_eq!(ole32::CreateStreamOnHGlobal(ctx, 0, true, OUT), 0);
            let stream = ctx.memory.read::<u32>(OUT);
            assert_eq!(IStream::SetSize(ctx, stream, 5), 0);
            let listed = |cf| Listed {
                fmt: FormatEtc {
                    cf,
                    ptd: 0,
                    aspect: 1,
                    lindex: u32::MAX,
                    tymed: 1,
                },
                td: None,
            };
            let formats = Arc::new(vec![listed(13), listed(1)]);
            assert_eq!(new_format_enum(ctx, formats, 0, OUT), 0);
            let formats = ctx.memory.read::<u32>(OUT);
            long(ctx);

            ctx.memory.write::<[u8; 96]>(BUF, [0xcc; 96]);
            assert_eq!(IStream::Stat(ctx, stream, BUF, 1), 0);
            assert_eq!(ctx.memory.read::<u32>(BUF + 8), 2, "STGTY_STREAM");
            assert_eq!(ctx.memory.read::<u64>(BUF + 16), 5, "cbSize");
            assert_eq!(ctx.memory.read::<[u8; 16]>(BUF + 80), [0xcc; 16]);

            ctx.memory.write::<[u8; 96]>(BUF, [0xcc; 96]);
            assert_eq!(IEnumFORMATETC::Next(ctx, formats, 2, BUF, COUNT), 0);
            let second = [1, 0, 0, 0, 1, u32::MAX, 1, 0];
            assert_eq!(ctx.memory.read::<[u32; 8]>(BUF + 32), second);
            assert_eq!(ctx.memory.read::<[u8; 16]>(BUF + 64), [0xcc; 16]);

            let copy = BUF + 0x100;
            ctx.memory.write::<[u8; 48]>(copy, [0xcc; 48]);
            assert_eq!(
                IDataObject::GetCanonicalFormatEtc(ctx, 0, BUF + 32, copy),
                DATA_S_SAMEFORMATETC
            );
            assert_eq!(ctx.memory.read::<[u32; 8]>(copy), second);
            assert_eq!(ctx.memory.read::<[u8; 16]>(copy + 32), [0xcc; 16]);
        },
    );
}
