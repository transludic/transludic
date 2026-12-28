// provenance: clean (recorded rows of a review probe, user32/testdata/doom_rev_gui.wine.txt)
//! IsAccelerator, CoDisconnectObject and OleDuplicateData against further recorded rows:
//! "# ole32: build_module Loaded L"C:\\windows\\system32\\ole32.dll" ...: builtin".

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use super::*;
use crate::recorded3625::row;
use crate::test_util::{
    CALLBACK_0, CALLBACK_1, CALLBACK_2, CALLBACK_3, ON_CALLBACK, in_own_process,
};

const REV: &str = include_str!("../user32/testdata/doom_rev_gui.wine.txt");

const OBJ: u32 = 0x1_0000;
const VTBL: u32 = 0x1_0100;
const DATA: u32 = 0x1_0200;
const MSG: u32 = 0x1_0300;
const OUT: u32 = 0x1_0400;
const KEYS: u32 = 0x1_0600;

fn process() -> Context {
    let ctx = crate::test_util::context_of(0x4_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x1_0000);
    ctx
}

/// The probe's messages: (name, message, wParam, lParam, whether Alt is down in the key state).
#[rustfmt::skip]
const MESSAGES: [(&str, u32, u32, u32, bool); 12] = [
    ("WM_CHAR a", 0x102, 0x61, 1, false),
    ("WM_CHAR a, Alt down", 0x102, 0x61, 1, true),
    ("WM_SYSCHAR a", 0x106, 0x61, 1, false),
    ("WM_SYSCHAR a, bit 29", 0x106, 0x61, 0x2000_0001, false),
    ("WM_SYSCHAR a, bit 29, Alt down", 0x106, 0x61, 0x2000_0001, true),
    ("WM_KEYDOWN a", 0x100, 0x61, 1, false),
    ("WM_SYSKEYDOWN a, bit 29", 0x104, 0x61, 0x2000_0001, false),
    ("WM_KEYDOWN F5", 0x100, 0x74, 1, false),
    ("WM_SYSKEYDOWN F5, bit 29", 0x104, 0x74, 0x2000_0001, false),
    ("WM_SYSKEYDOWN F5, bit 29, Alt down", 0x104, 0x74, 0x2000_0001, true),
    ("WM_SYSCHAR F5", 0x106, 0x74, 0x2000_0001, false),
    ("WM_CHAR A", 0x102, 0x41, 1, false),
];

#[test]
fn character_accelerators_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::character_accelerators_as_recorded"),
        || {
            let ctx = &mut process();
            let mut wrong = Vec::new();
            // The character 'a', without and with FALT.
            for (entry, flags) in [("'a'", 0u8), ("'a' FALT", 0x10)] {
                ctx.memory.write::<[u8; 6]>(DATA, [flags, 0, 0x61, 0, 7, 0]);
                let table = crate::user32::CreateAcceleratorTableA(ctx, DATA, 1);
                assert_ne!(table, 0, "setup: the table");
                for (message, number, wparam, lparam, alt) in MESSAGES {
                    ctx.memory.write::<[u8; 256]>(KEYS, [0; 256]);
                    ctx.memory
                        .write::<u8>(KEYS + 0x12, if alt { 0x80 } else { 0 });
                    crate::user32::SetKeyboardState(ctx, KEYS);
                    ctx.memory
                        .write::<[u32; 7]>(MSG, [0, number, wparam, lparam, 0, 0, 0]);
                    ctx.memory.write::<u16>(OUT, 0x5555);
                    let found = IsAccelerator(ctx, table, 1, MSG, OUT);
                    let command = ctx.memory.read::<u16>(OUT);
                    let got = format!("{} cmd {command:x}", u32::from(found));
                    let label = format!("IsAccelerator {entry}, {message}");
                    let want = row(REV, &label);
                    if got != want {
                        wrong.push(format!("{label}: {got}, recorded {want}"));
                    }
                }
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}

/// Virtual key entries take Alt from the key state, character entries from the message's lParam.
#[test]
fn where_accelerators_take_alt_from_as_recorded() {
    const REV2: &str = include_str!("../user32/testdata/doom_rev2.wine.txt");
    const MESSAGES: [(&str, u32, u32); 5] = [
        ("WM_KEYDOWN", 0x100, 1),
        ("WM_SYSKEYDOWN", 0x104, 1),
        ("WM_SYSKEYDOWN bit 29", 0x104, 0x2000_0001),
        ("WM_SYSCHAR bit 29", 0x106, 0x2000_0001),
        ("WM_SYSKEYDOWN bits 29 and 24", 0x104, 0x2100_0001),
    ];
    in_own_process(
        concat!(
            module_path!(),
            "::where_accelerators_take_alt_from_as_recorded"
        ),
        || {
            let ctx = &mut process();
            let mut wrong = Vec::new();
            for (entry, flags) in [
                ("'A'", 0u8),
                ("'A' FALT", 0x10),
                ("VK A", 1),
                ("VK A FALT", 0x11),
            ] {
                ctx.memory.write::<[u8; 6]>(DATA, [flags, 0, 0x41, 0, 7, 0]);
                let table = crate::user32::CreateAcceleratorTableA(ctx, DATA, 1);
                assert_ne!(table, 0, "setup: the table");
                for (state, alt) in [("up", 0u8), ("down", 0x80)] {
                    ctx.memory.write::<[u8; 256]>(KEYS, [0; 256]);
                    ctx.memory.write::<u8>(KEYS + 0x12, alt);
                    crate::user32::SetKeyboardState(ctx, KEYS);
                    for (message, number, lparam) in MESSAGES {
                        ctx.memory
                            .write::<[u32; 7]>(MSG, [0, number, 0x41, lparam, 0, 0, 0]);
                        let got = u32::from(IsAccelerator(ctx, table, 1, MSG, OUT)).to_string();
                        let label = format!("IsAccelerator {entry}, {message}, Alt key {state}");
                        let want = row(REV2, &label);
                        if got != want {
                            wrong.push(format!("{label}: {got}, recorded {want}"));
                        }
                    }
                }
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}

#[test]
fn an_objects_own_marshalers_result_is_returned() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_objects_own_marshalers_result_is_returned"
        ),
        || {
            let ctx = &mut process();
            // IMarshal's nine methods; QueryInterface (3 arguments) gives the object itself.
            ctx.memory.write::<u32>(OBJ, VTBL);
            for (slot, f) in (0u32..).zip([
                CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_0, CALLBACK_0, CALLBACK_0, CALLBACK_0,
                CALLBACK_0, CALLBACK_2,
            ]) {
                ctx.memory.write::<u32>(VTBL + 4 * slot, f);
            }
            for (label, says) in [("S_OK", 0u32), ("E_FAIL", 0x8000_4005)] {
                let told = Rc::new(RefCell::new(0));
                let t = told.clone();
                ON_CALLBACK.with(|slot| {
                    *slot.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
                        ctx.cpu.regs.eax = 0;
                        if addr == CALLBACK_3 {
                            ctx.memory.write::<u32>(args[2], args[0]);
                        } else if addr == CALLBACK_2 {
                            *t.borrow_mut() += 1;
                            ctx.cpu.regs.eax = says;
                        }
                    }))
                });
                let hr = CoDisconnectObject(ctx, OBJ, 0);
                assert_eq!(*told.borrow(), 1, "setup: DisconnectObject was called");
                let label = format!("CoDisconnectObject, IMarshal says {label}");
                assert_eq!(format!("{hr:x}"), row(REV, &label), "{label}");
            }
        },
    );
}

#[test]
fn an_enhanced_metafile_is_copied() {
    use crate::gdi32::{
        CloseEnhMetaFile, CreateEnhMetaFileA, GetObjectType, HDC, HGDIOBJ, Rectangle,
    };
    const CF_ENHMETAFILE: u32 = 14;
    in_own_process(
        concat!(module_path!(), "::an_enhanced_metafile_is_copied"),
        || {
            let ctx = &mut process();
            let dc = CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
            Rectangle(ctx, dc, 0, 0, 5, 5);
            let source = CloseEnhMetaFile(ctx, dc).to_raw();
            assert_ne!(source, 0, "setup: the metafile");
            let copy = OleDuplicateData(ctx, source, CF_ENHMETAFILE, 0);
            let kind = GetObjectType(ctx, HGDIOBJ::from_raw(copy));
            let got = format!(
                "copied {}, another handle {}, type {kind}",
                u32::from(copy != 0),
                u32::from(copy != source),
            );
            assert_eq!(got, row(REV, "OleDuplicateData CF_ENHMETAFILE"));
        },
    );
}
