// provenance: clean (the recorded rows of ticket 3625, probes doom30.c and more.c)
use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use super::*;
use crate::kernel32::{self, GMEM, GetLastError, SetLastError};
use crate::recorded3625::{DOOM, DOOM64, MORE, row};
use crate::test_util::{CALLBACK_0, CALLBACK_1, CALLBACK_3, ON_CALLBACK, in_own_process};

const OBJ: u32 = 0x1_0000;
const VTBL: u32 = 0x1_0100;
const DATA: u32 = 0x1_0200;
const MSG: u32 = 0x1_0300;
const OUT: u32 = 0x1_0400;

fn process() -> Context {
    let ctx = crate::test_util::context_of(0x4_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x1_0000);
    ctx
}

/// An ACCEL table as the probe makes it: Ctrl+C 100, F5 101, the character 'x' 102.
fn table(ctx: &mut Context) -> u32 {
    let entries = [(0x09u8, 0x43u16, 100u16), (0x01, 0x74, 101), (0, 0x78, 102)];
    for (i, (flags, key, command)) in (0u32..).zip(entries) {
        ctx.memory.write::<u8>(DATA + 6 * i, flags);
        ctx.memory.write::<u8>(DATA + 6 * i + 1, 0);
        ctx.memory.write::<u16>(DATA + 6 * i + 2, key);
        ctx.memory.write::<u16>(DATA + 6 * i + 4, command);
    }
    crate::user32::CreateAcceleratorTableA(ctx, DATA, 3)
}

/// A 32-bit MSG.
fn message(ctx: &mut Context, message: u32, wparam: u32) {
    ctx.memory.write::<[u8; 48]>(MSG, [0; 48]);
    ctx.memory.write::<u32>(MSG + 4, message);
    ctx.memory.write::<u32>(MSG + 8, wparam);
}

#[test]
fn is_accelerator_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::is_accelerator_as_recorded"),
        || {
            let mut ctx = process();
            let h = table(&mut ctx);
            let check = |ctx: &mut Context, label: &str, table, count, msg, wparam, out: u32| {
                message(ctx, msg, wparam);
                ctx.memory.write::<u16>(OUT, 7);
                let found = IsAccelerator(ctx, table, count, MSG, out);
                let got = format!("{}, cmd {}", u32::from(found), ctx.memory.read::<u16>(OUT));
                assert_eq!(got, row(DOOM, &format!("IsAccelerator {label}")), "{label}");
            };
            #[rustfmt::skip]
            let calls = [
                ("F5", h, 3, 0x100, 0x74, OUT),
                ("F5 without cmd", h, 3, 0x100, 0x74, 0),
                ("F5, one entry", h, 1, 0x100, 0x74, OUT),
                ("C without ctrl", h, 3, 0x100, 0x43, OUT),
                ("char x", h, 3, 0x102, 0x78, OUT),
                ("char X", h, 3, 0x102, 0x58, OUT),
                ("WM_SYSKEYDOWN F5", h, 3, 0x104, 0x74, OUT),
                ("WM_KEYUP F5", h, 3, 0x101, 0x74, OUT),
                ("no entries", h, 0, 0x100, 0x74, OUT),
                ("5 entries", h, 5, 0x100, 0x74, OUT),
                ("NULL table", 0, 3, 0x100, 0x74, OUT),
                ("WM_COMMAND", h, 3, 0x111, 0x74, OUT),
            ];
            for (label, table, count, msg, wparam, out) in calls {
                // (The row without a cmd pointer shows the untouched 7.)
                check(&mut ctx, label, table, count, msg, wparam, out);
            }
            ctx.memory.write::<[u8; 256]>(DATA + 0x400, [0; 256]);
            ctx.memory.write::<u8>(DATA + 0x400 + 0x11, 0x80);
            crate::user32::SetKeyboardState(&mut ctx, DATA + 0x400);
            check(&mut ctx, "ctrl C", h, 3, 0x100, 0x43, OUT);
            check(&mut ctx, "ctrl F5", h, 3, 0x100, 0x74, OUT);
        },
    );
}

#[test]
fn ole_translate_accelerator_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::ole_translate_accelerator_as_recorded"),
        || {
            let mut ctx = process();
            let h = table(&mut ctx);
            // The frame: IOleInPlaceFrame's 15 methods, TranslateAccelerator the last.
            ctx.memory.write::<u32>(OBJ, VTBL);
            for slot in 0..15 {
                let f = if slot == 14 { CALLBACK_3 } else { CALLBACK_0 };
                ctx.memory.write::<u32>(VTBL + 4 * slot, f);
            }
            let seen = Rc::new(RefCell::new(Vec::new()));
            let answer = Rc::new(RefCell::new(0u32));
            let (s, a) = (seen.clone(), answer.clone());
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
                    assert_eq!((addr, args[0], args[1]), (CALLBACK_3, OBJ, MSG));
                    s.borrow_mut().push(args[2]);
                    ctx.cpu.regs.eax = *a.borrow();
                }))
            });
            let info = DATA + 0x100;
            #[rustfmt::skip]
            let calls = [
                ("F5", 20, 2, 0x100, 0x74, 0),
                ("F6, the frame says S_FALSE", 20, 2, 0x100, 0x75, 1),
                ("F7", 20, 2, 0x100, 0x76, 0),
                ("WM_KEYUP F5", 20, 2, 0x101, 0x74, 0),
                ("WM_SYSKEYDOWN F5", 20, 2, 0x104, 0x74, 0),
                ("no entries", 20, 0, 0x100, 0x74, 0),
                ("cb 4", 4, 2, 0x100, 0x74, 0),
            ];
            // more.c's table: F5 101, F6 102.
            for (i, (key, command)) in (0u32..).zip([(0x74u16, 101u16), (0x75, 102)]) {
                ctx.memory.write::<u16>(DATA + 6 * i, 1);
                ctx.memory.write::<u16>(DATA + 6 * i + 2, key);
                ctx.memory.write::<u16>(DATA + 6 * i + 4, command);
            }
            crate::user32::DestroyAcceleratorTable(&mut ctx, h);
            let h = crate::user32::CreateAcceleratorTableA(&mut ctx, DATA, 2);
            for (label, cb, count, msg, wparam, says) in calls {
                for (at, value) in [(0, cb), (12, h), (16, count)] {
                    ctx.memory.write::<u32>(info + at, value);
                }
                message(&mut ctx, msg, wparam);
                *answer.borrow_mut() = says;
                let hr = OleTranslateAccelerator(&mut ctx, OBJ, info, MSG);
                assert_eq!(format!("{hr:x}"), row(MORE, label), "{label}");
            }
            assert_eq!(*seen.borrow(), [101, 102, 101, 101]);
        },
    );
}

#[test]
fn ole_duplicate_data_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::ole_duplicate_data_as_recorded"),
        || {
            let mut ctx = process();
            let source = kernel32::GlobalAlloc(&mut ctx, GMEM::MOVEABLE, 40);
            let at = kernel32::GlobalLock(&mut ctx, source);
            crate::guest::write_bytes(&mut ctx.memory, at, b"hello\0");
            kernel32::GlobalUnlock(&mut ctx, source);
            // (label, the source, format, flags)
            let duplicate = |ctx: &mut Context, label: &str, source, format, flags| {
                SetLastError(ctx, 0xdead_beef);
                let copy = OleDuplicateData(ctx, source, format, flags);
                let got = format!(
                    "{}, same handle {}, error {:x}",
                    u32::from(copy != 0),
                    u32::from(copy == source),
                    GetLastError(ctx)
                );
                let want = row(DOOM, &format!("OleDuplicateData {label}"));
                assert!(want.starts_with(&got), "{label}: {got:?} against {want:?}");
                copy
            };
            let copy = duplicate(&mut ctx, "text", source, 1, 0);
            let at = kernel32::GlobalLock(&mut ctx, copy);
            let text = crate::guest::cstr(&ctx.memory, at).unwrap_or_default();
            assert_eq!(text, b"hello");
            assert_eq!(kernel32::GlobalSize(&mut ctx, copy), 40);
            assert_eq!(kernel32::GlobalFlags(&mut ctx, copy), 1);
            duplicate(&mut ctx, "text, GMEM_FIXED", source, 1, 0);
            let zeroed = duplicate(&mut ctx, "text, GMEM_ZEROINIT|MOVEABLE", source, 1, 0x42);
            assert_eq!(kernel32::GlobalFlags(&mut ctx, zeroed), 0);
            duplicate(&mut ctx, "format 0", source, 0, 0);
            duplicate(&mut ctx, "NULL", 0, 1, 0);

            let bitmap = crate::gdi32::CreateBitmap(&mut ctx, 5, 3, 1, 32, 0).to_raw();
            let copy = duplicate(&mut ctx, "bitmap", bitmap, 2, 0);
            assert_eq!(
                crate::gdi32::GetObjectA(&mut ctx, crate::gdi32::HGDIOBJ::from_raw(copy), 24, OUT),
                24
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(OUT + 4), [5, 3]);
            assert_eq!(ctx.memory.read::<u16>(OUT + 18), 32);

            // LOGPALETTE: version 0x300, 2 entries.
            ctx.memory
                .write::<[u8; 12]>(DATA, [0, 3, 2, 0, 1, 2, 3, 0, 4, 5, 6, 0]);
            let palette = crate::gdi32::CreatePalette(&mut ctx, DATA).to_raw();
            let copy = duplicate(&mut ctx, "palette", palette, 9, 0);
            let copy = crate::gdi32::HGDIOBJ::from_raw(copy);
            assert_eq!(
                crate::gdi32::GetPaletteEntries(&mut ctx, copy, 0, 2, OUT),
                2
            );
            assert_eq!(ctx.memory.read::<u8>(OUT), 1);
            assert_eq!(ctx.memory.read::<u8>(OUT + 6), 6);
        },
    );
}

/// An object with IUnknown only, whose QueryInterface (CALLBACK_3) notes the IID's first DWORD.
fn plain_object(ctx: &mut Context) -> Rc<RefCell<Vec<u32>>> {
    ctx.memory.write::<u32>(OBJ, VTBL);
    for (slot, f) in (0u32..).zip([CALLBACK_3, CALLBACK_1, CALLBACK_1]) {
        ctx.memory.write::<u32>(VTBL + 4 * slot, f);
    }
    let asked = Rc::new(RefCell::new(Vec::new()));
    let a = asked.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
            ctx.cpu.regs.eax = 0;
            if addr == CALLBACK_3 {
                let iid = ctx.memory.read::<u32>(args[1]);
                a.borrow_mut().push(iid);
                let found = if iid == 0 { args[0] } else { 0 };
                ctx.memory.write::<u32>(args[2], found);
                ctx.cpu.regs.eax = if iid == 0 { 0 } else { 0x8000_4002 };
            }
        }))
    });
    asked
}

#[test]
fn lock_running_and_disconnect_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::lock_running_and_disconnect_as_recorded"),
        || {
            let mut ctx = process();
            let esp = ctx.cpu.regs.esp;
            let asked = plain_object(&mut ctx);
            let hr = OleLockRunning(&mut ctx, OBJ, 1, 0);
            assert_eq!(
                format!("{hr:x}"),
                row(DOOM, "OleLockRunning, no IRunnableObject")
            );
            let hr = OleLockRunning(&mut ctx, OBJ, 0, 1);
            assert_eq!(format!("{hr:x}"), row(DOOM, "OleLockRunning unlock"));
            let hr = CoDisconnectObject(&mut ctx, OBJ, 0);
            assert_eq!(
                format!("{hr:x}"),
                row(DOOM, "CoDisconnectObject, a plain object")
            );
            assert_eq!(*asked.borrow(), [0x126, 0x126, 3, 0]);
            assert_eq!(ctx.cpu.regs.esp, esp);
            let hr = CoDisconnectObject(&mut ctx, 0, 0);
            assert_eq!(format!("{hr:x}"), row(DOOM, "CoDisconnectObject NULL"));
        },
    );
}

#[test]
fn menu_descriptors_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::menu_descriptors_as_recorded"),
        || {
            let mut ctx = process();
            ctx.memory.write::<[u32; 6]>(DATA, [1, 1, 1, 0, 1, 1]);
            let made = OleCreateMenuDescriptor(&mut ctx, 0x1234, DATA);
            let got = format!(
                "{}, size {}",
                u32::from(made != 0),
                kernel32::GlobalSize(&mut ctx, made)
            );
            assert_eq!(got, row(DOOM, "OleCreateMenuDescriptor"));
            let hr = OleDestroyMenuDescriptor(&mut ctx, made);
            assert_eq!(format!("{hr:x}"), row(DOOM, "OleDestroyMenuDescriptor"));
            let none = OleCreateMenuDescriptor(&mut ctx, 0, DATA);
            assert_eq!(
                none.to_string(),
                row(DOOM, "OleCreateMenuDescriptor NULL menu")
            );
            let none = OleCreateMenuDescriptor(&mut ctx, 0x1234, 0);
            assert_eq!(
                none.to_string(),
                row(DOOM, "OleCreateMenuDescriptor NULL widths")
            );
            let hr = OleDestroyMenuDescriptor(&mut ctx, 0);
            assert_eq!(
                format!("{hr:x}"),
                row(DOOM, "OleDestroyMenuDescriptor NULL")
            );
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_objects_vtable_has_8_byte_slots() {
    use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
    in_own_process(
        concat!(module_path!(), "::a_64_bit_objects_vtable_has_8_byte_slots"),
        || {
            let mut ctx = process();
            ctx.memory.write::<u64>(OBJ, VTBL.into());
            for slot in 0..3 {
                ctx.memory.write::<u64>(VTBL + 8 * slot, CALLBACK_64.into());
            }
            let asked = Rc::new(RefCell::new(Vec::new()));
            let a = asked.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _, _| {
                    // QueryInterface(this, iid, out): no interface but IUnknown's none.
                    let iid = ctx.memory.read::<u64>(SEEN_64 + 8) as u32;
                    if ctx.memory.read::<u64>(SEEN_64) == u64::from(OBJ) && iid > 0x100 {
                        a.borrow_mut().push(ctx.memory.read::<u32>(iid));
                    }
                    ctx.cpu64.regs.rax = 0x8000_4002;
                }))
            });
            // (The stack pointer a 64-bit program has.)
            ctx.cpu64.regs.rsp = 0x8000;
            let hr = call_win64(&mut ctx, CoDisconnectObject_win64, &[OBJ.into(), 0]);
            assert_eq!(hr, 0);
            assert_eq!(*asked.borrow(), [3, 0]);

            let made = call_win64(
                &mut ctx,
                OleCreateMenuDescriptor_win64,
                &[0x1234, DATA.into()],
            );
            let size = kernel32::GlobalSize(&mut ctx, made as u32);
            let want = row(DOOM64, "OleCreateMenuDescriptor");
            assert_eq!(format!("1, size {size}"), want);
        },
    );
}
