//! Unit tests for `ole32!RegisterDragDrop`, `RevokeDragDrop`, and `DoDragDrop`.

use std::cell::RefCell;
use std::rc::Rc;

use crate::{
    ole32::{
        CoInitializeEx, CoUninitialize, DoDragDrop, OleInitialize, OleUninitialize,
        RegisterDragDrop, RevokeDragDrop,
    },
    test_util::{
        CALLBACK_1, CALLBACK_2, CALLBACK_3, CALLBACK_4, CALLBACK_5, CALLBACK_6, ON_CALLBACK,
        context_with, in_own_process,
    },
    user32::{self, HWND},
};

const S_OK: u32 = 0;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
const DRAGDROP_S_DROP: u32 = 0x0004_0100;
const DRAGDROP_S_CANCEL: u32 = 0x0004_0101;
const DRAGDROP_S_USEDEFAULTCURSORS: u32 = 0x0004_0102;
const DRAGDROP_E_NOTREGISTERED: u32 = 0x8004_0100;
const DRAGDROP_E_ALREADYREGISTERED: u32 = 0x8004_0101;
const DRAGDROP_E_INVALIDHWND: u32 = 0x8004_0102;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;

fn write_wstr(ctx: &mut runtime::Context, addr: u32, s: &str) {
    let mut off = 0u32;
    for unit in s.encode_utf16().chain(std::iter::once(0)) {
        ctx.memory.write::<u16>(addr.wrapping_add(off), unit);
        off = off.wrapping_add(2);
    }
}

fn write_astr(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), b);
    }
}

fn make_test_window(
    ctx: &mut runtime::Context,
    scratch: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
    write_wstr(ctx, scratch, "STATIC");
    write_wstr(ctx, scratch.wrapping_add(32), "DragTargetTest");
    user32::create_window_ex(
        ctx,
        0,
        scratch,
        scratch.wrapping_add(32),
        0,
        [x, y, w, h],
        0,
        0,
        0,
        0,
        true,
    )
    .expect("create_window_ex")
}

#[test]
fn register_and_revoke_drag_drop_checks() {
    in_own_process(
        concat!(module_path!(), "::register_and_revoke_drag_drop_checks"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);

            let hwnd = make_test_window(&mut ctx, 0x32000, 10, 10, 100, 100);
            assert!(user32::IsWindow(&mut ctx, hwnd));

            let refs = Rc::new(RefCell::new(0i32));
            let qi_called = Rc::new(RefCell::new(false));
            let refs_cb = Rc::clone(&refs);
            let qi_cb = Rc::clone(&qi_called);

            let target = 0x3000u32;
            let vtbl = 0x3100u32;
            ctx.memory.write::<u32>(target, vtbl);
            ctx.memory.write::<u32>(vtbl, CALLBACK_3); // QueryInterface (must not be called)
            ctx.memory.write::<u32>(vtbl.wrapping_add(4), CALLBACK_1); // AddRef
            ctx.memory.write::<u32>(vtbl.wrapping_add(8), CALLBACK_2); // Release

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    if addr == CALLBACK_3 {
                        *qi_cb.borrow_mut() = true;
                        ctx.cpu.regs.eax = 0x8000_4002;
                    } else if addr == CALLBACK_1 {
                        let mut r = refs_cb.borrow_mut();
                        *r = r.wrapping_add(1);
                        ctx.cpu.regs.eax = *r as u32;
                    } else if addr == CALLBACK_2 {
                        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(4);
                        let mut r = refs_cb.borrow_mut();
                        *r = r.wrapping_sub(1);
                        ctx.cpu.regs.eax = *r as u32;
                    }
                }));
            });

            // Before OleInitialize -> E_OUTOFMEMORY.
            assert_eq!(
                RegisterDragDrop(&mut ctx, hwnd.to_raw(), target),
                E_OUTOFMEMORY
            );

            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            assert_eq!(RegisterDragDrop(&mut ctx, hwnd.to_raw(), 0), E_INVALIDARG);
            assert_eq!(
                RegisterDragDrop(&mut ctx, 0, target),
                DRAGDROP_E_INVALIDHWND
            );
            assert_eq!(
                RegisterDragDrop(&mut ctx, 0xdead_beef, target),
                DRAGDROP_E_INVALIDHWND
            );

            // Successful registration AddRefs target, does NOT call QueryInterface, sets prop.
            assert_eq!(RegisterDragDrop(&mut ctx, hwnd.to_raw(), target), S_OK);
            assert!(!*qi_called.borrow());
            assert_eq!(*refs.borrow(), 1);

            let prop_name = 0x32200u32;
            write_astr(&mut ctx, prop_name, "OleDropTargetInterface");
            assert_eq!(user32::GetPropA(&mut ctx, hwnd, prop_name), target);

            // Duplicate registration -> DRAGDROP_E_ALREADYREGISTERED.
            assert_eq!(
                RegisterDragDrop(&mut ctx, hwnd.to_raw(), target),
                DRAGDROP_E_ALREADYREGISTERED
            );
            assert_eq!(*refs.borrow(), 1);

            // Revoke succeeds even after OleUninitialize, releasing the reference.
            OleUninitialize(&mut ctx);
            assert_eq!(RevokeDragDrop(&mut ctx, hwnd.to_raw()), S_OK);
            assert_eq!(*refs.borrow(), 0);
            assert_eq!(user32::GetPropA(&mut ctx, hwnd, prop_name), 0);

            // Second revoke -> DRAGDROP_E_NOTREGISTERED; NULL -> DRAGDROP_E_INVALIDHWND.
            assert_eq!(
                RevokeDragDrop(&mut ctx, hwnd.to_raw()),
                DRAGDROP_E_NOTREGISTERED
            );
            assert_eq!(RevokeDragDrop(&mut ctx, 0), DRAGDROP_E_INVALIDHWND);

            // Destroyed window -> RevokeDragDrop returns DRAGDROP_E_INVALIDHWND.
            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            assert_eq!(RegisterDragDrop(&mut ctx, hwnd.to_raw(), target), S_OK);
            user32::DestroyWindow(&mut ctx, hwnd);
            assert_eq!(
                RevokeDragDrop(&mut ctx, hwnd.to_raw()),
                DRAGDROP_E_INVALIDHWND
            );
            OleUninitialize(&mut ctx);
        },
    );
}

#[test]
fn register_drag_drop_mismatched_cleanup_and_mta() {
    in_own_process(
        concat!(
            module_path!(),
            "::register_drag_drop_mismatched_cleanup_and_mta"
        ),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);

            let target = 0x33000u32;
            let vtbl = 0x33100u32;
            ctx.memory.write::<u32>(target, vtbl);
            ctx.memory.write::<u32>(vtbl.wrapping_add(4), CALLBACK_1);
            ctx.memory.write::<u32>(vtbl.wrapping_add(8), CALLBACK_1);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx, _, _| {
                    ctx.cpu.regs.eax = 1;
                }));
            });

            // OleInitialize then mismatched CoUninitialize leaves ole_inits > 0 but no COM apt.
            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            CoUninitialize(&mut ctx);

            let hwnd = make_test_window(&mut ctx, 0x32000, 0, 0, 80, 80);
            assert_eq!(
                RegisterDragDrop(&mut ctx, hwnd.to_raw(), target),
                CO_E_NOTINITIALIZED
            );

            // Entering MTA restores COM process initialization so RegisterDragDrop succeeds.
            assert_eq!(CoInitializeEx(&mut ctx, 0, 0), S_OK);
            assert_eq!(RegisterDragDrop(&mut ctx, hwnd.to_raw(), target), S_OK);
            user32::DestroyWindow(&mut ctx, hwnd);
            CoUninitialize(&mut ctx);
        },
    );
}

#[test]
fn do_drag_drop_validation_and_cancel_drop_sequences() {
    in_own_process(
        concat!(
            module_path!(),
            "::do_drag_drop_validation_and_cancel_drop_sequences"
        ),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);

            // Before OleInitialize -> CO_E_NOTINITIALIZED.
            assert_eq!(DoDragDrop(&mut ctx, 0, 0, 0, 0), CO_E_NOTINITIALIZED);

            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            let effect_ptr = 0x32400u32;
            let data_obj = 0x33200u32;
            let data_vtbl = 0x33220u32;
            let enum_obj = 0x33280u32;
            let enum_vtbl = 0x332a0u32;
            let drop_src = 0x33300u32;
            let src_vtbl = 0x33400u32;
            let target = 0x33500u32;
            let tgt_vtbl = 0x33600u32;

            // Missing arguments -> E_INVALIDARG.
            assert_eq!(DoDragDrop(&mut ctx, 0, 0, 0, 0), E_INVALIDARG);
            assert_eq!(
                DoDragDrop(&mut ctx, 0, drop_src, 0, effect_ptr),
                E_INVALIDARG
            );
            assert_eq!(
                DoDragDrop(&mut ctx, data_obj, 0, 0, effect_ptr),
                E_INVALIDARG
            );
            assert_eq!(DoDragDrop(&mut ctx, data_obj, drop_src, 0, 0), E_INVALIDARG);

            // Set up visible window under cursor and register target.
            let hwnd = make_test_window(&mut ctx, 0x32000, 20, 20, 100, 100);
            user32::ShowWindow(&mut ctx, hwnd, 5); // SW_SHOW
            assert!(user32::SetCursorPos(&mut ctx, 70, 70));

            // Wire callbacks (distinguished by `this` when sharing stdcall arg counts):
            // CALLBACK_1 (1 arg): AddRef / Release / DragLeave / EnumFMT::Reset
            // CALLBACK_2 (2 args): GiveFeedback (this=drop_src) / QueryGetData (this=data_obj)
            // CALLBACK_3 (3 args): QueryContinueDrag (this=drop_src) / EnumFormatEtc (this=data_obj)
            // CALLBACK_4 (4 args): EnumFMT::Next (this=enum_obj)
            // CALLBACK_5 (5 args): DragOver
            // CALLBACK_6 (6 args): DragEnter / Drop
            ctx.memory.write::<u32>(data_obj, data_vtbl);
            ctx.memory
                .write::<u32>(data_vtbl.wrapping_add(20), CALLBACK_2); // QueryGetData
            ctx.memory
                .write::<u32>(data_vtbl.wrapping_add(32), CALLBACK_3); // EnumFormatEtc

            ctx.memory.write::<u32>(enum_obj, enum_vtbl);
            ctx.memory
                .write::<u32>(enum_vtbl.wrapping_add(8), CALLBACK_1); // Release
            ctx.memory
                .write::<u32>(enum_vtbl.wrapping_add(12), CALLBACK_4); // Next
            ctx.memory
                .write::<u32>(enum_vtbl.wrapping_add(20), CALLBACK_1); // Reset

            ctx.memory.write::<u32>(drop_src, src_vtbl);
            ctx.memory
                .write::<u32>(src_vtbl.wrapping_add(12), CALLBACK_3); // QueryContinueDrag
            ctx.memory
                .write::<u32>(src_vtbl.wrapping_add(16), CALLBACK_2); // GiveFeedback

            ctx.memory.write::<u32>(target, tgt_vtbl);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(4), CALLBACK_1); // AddRef
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(8), CALLBACK_1); // Release
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(12), CALLBACK_6); // DragEnter
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(16), CALLBACK_5); // DragOver
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(20), CALLBACK_1); // DragLeave
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(24), CALLBACK_6); // Drop

            let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
            let qcd_ret = Rc::new(RefCell::new(DRAGDROP_S_CANCEL));
            let enum_pos = Rc::new(RefCell::new(0u32));
            let log_cb = Rc::clone(&log);
            let qcd_cb = Rc::clone(&qcd_ret);
            let enum_pos_cb = Rc::clone(&enum_pos);

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    let this = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(4));
                    if addr == CALLBACK_3 && this == data_obj {
                        let ppenum = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(12));
                        *enum_pos_cb.borrow_mut() = 0;
                        ctx.memory.write::<u32>(ppenum, enum_obj);
                        log_cb.borrow_mut().push("EnumFormatEtc");
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_4 && this == enum_obj {
                        let mut pos = enum_pos_cb.borrow_mut();
                        if *pos == 0 {
                            *pos = 1;
                            let rgelt = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(12));
                            ctx.memory.write::<u16>(rgelt, 1); // CF_TEXT
                            ctx.cpu.regs.eax = S_OK;
                        } else {
                            ctx.cpu.regs.eax = 1; // S_FALSE
                        }
                    } else if addr == CALLBACK_1 && this == enum_obj {
                        *enum_pos_cb.borrow_mut() = 0;
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_2 && this == data_obj {
                        log_cb.borrow_mut().push("QueryGetData");
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_3 {
                        log_cb.borrow_mut().push("QueryContinueDrag");
                        ctx.cpu.regs.eax = *qcd_cb.borrow();
                    } else if addr == CALLBACK_2 {
                        log_cb.borrow_mut().push("GiveFeedback");
                        ctx.cpu.regs.eax = DRAGDROP_S_USEDEFAULTCURSORS;
                    } else if addr == CALLBACK_5 {
                        let pdw_eff = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(20));
                        log_cb.borrow_mut().push("DragOver");
                        ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_6 {
                        let pdw_eff = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(24));
                        log_cb.borrow_mut().push("DragEnterOrDrop");
                        ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                        ctx.cpu.regs.eax = S_OK;
                    } else {
                        ctx.cpu.regs.eax = 1;
                    }
                }));
            });

            assert_eq!(RegisterDragDrop(&mut ctx, hwnd.to_raw(), target), S_OK);

            // Immediate cancel: EnumFormatEtc -> QueryGetData -> QueryContinueDrag(CANCEL).
            ctx.memory.write::<u32>(effect_ptr, 0x1234);
            let cursor_before = user32::GetCursor(&mut ctx);
            assert_eq!(
                DoDragDrop(&mut ctx, data_obj, drop_src, DROPEFFECT_COPY, effect_ptr),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(ctx.memory.read::<u32>(effect_ptr), 0);
            assert_eq!(user32::GetCursor(&mut ctx), cursor_before);
            assert_eq!(
                *log.borrow(),
                vec!["EnumFormatEtc", "QueryGetData", "QueryContinueDrag"]
            );

            // Immediate drop: EnumFormatEtc -> QueryGetData -> QueryContinueDrag -> DragEnter -> GiveFeedback -> Drop.
            log.borrow_mut().clear();
            *qcd_ret.borrow_mut() = DRAGDROP_S_DROP;
            assert_eq!(
                DoDragDrop(
                    &mut ctx,
                    data_obj,
                    drop_src,
                    DROPEFFECT_COPY | DROPEFFECT_MOVE,
                    effect_ptr
                ),
                DRAGDROP_S_DROP
            );
            assert_eq!(ctx.memory.read::<u32>(effect_ptr), DROPEFFECT_COPY);
            assert_eq!(
                *log.borrow(),
                vec![
                    "EnumFormatEtc",
                    "QueryGetData",
                    "QueryContinueDrag",
                    "DragEnterOrDrop",
                    "GiveFeedback",
                    "DragEnterOrDrop"
                ]
            );

            assert_eq!(RevokeDragDrop(&mut ctx, hwnd.to_raw()), S_OK);
            user32::DestroyWindow(&mut ctx, hwnd);
            OleUninitialize(&mut ctx);
        },
    );
}

#[test]
fn m6_revoke_drag_drop_inside_drag_over_prevents_drop() {
    in_own_process(
        concat!(
            module_path!(),
            "::m6_revoke_drag_drop_inside_drag_over_prevents_drop"
        ),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);

            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            let effect_ptr = 0x32400u32;
            let data_obj = 0x33200u32;
            let data_vtbl = 0x33220u32;
            let drop_src = 0x33300u32;
            let src_vtbl = 0x33400u32;
            let target = 0x33500u32;
            let tgt_vtbl = 0x33600u32;

            let hwnd = make_test_window(&mut ctx, 0x32000, 20, 20, 100, 100);
            user32::ShowWindow(&mut ctx, hwnd, 5);
            assert!(user32::SetCursorPos(&mut ctx, 70, 70));

            ctx.memory.write::<u32>(data_obj, data_vtbl);
            ctx.memory
                .write::<u32>(data_vtbl.wrapping_add(32), CALLBACK_3); // EnumFormatEtc (fails -> skipped)

            ctx.memory.write::<u32>(drop_src, src_vtbl);
            ctx.memory
                .write::<u32>(src_vtbl.wrapping_add(12), CALLBACK_3); // QueryContinueDrag
            ctx.memory
                .write::<u32>(src_vtbl.wrapping_add(16), CALLBACK_2); // GiveFeedback

            ctx.memory.write::<u32>(target, tgt_vtbl);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(4), CALLBACK_1); // AddRef
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(8), CALLBACK_1); // Release
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(12), CALLBACK_6); // DragEnter
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(16), CALLBACK_5); // DragOver
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(20), CALLBACK_1); // DragLeave
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(24), CALLBACK_6); // Drop

            let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
            let qcd_calls = Rc::new(RefCell::new(0u32));
            let drag_enter_seen = Rc::new(RefCell::new(false));
            let log_cb = Rc::clone(&log);
            let qcd_cb = Rc::clone(&qcd_calls);
            let enter_cb = Rc::clone(&drag_enter_seen);
            let raw_hwnd = hwnd.to_raw();

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    let this = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(4));
                    if addr == CALLBACK_3 && this == data_obj {
                        ctx.cpu.regs.eax = 0x8000_4001; // E_NOTIMPL
                    } else if addr == CALLBACK_3 && this == drop_src {
                        let mut n = qcd_cb.borrow_mut();
                        *n = n.wrapping_add(1);
                        // Tick 1: S_OK (triggers DragEnter + DragOver -> RevokeDragDrop).
                        // Tick 2: DRAGDROP_S_DROP (must re-lookup and NOT call Drop).
                        ctx.cpu.regs.eax = if *n == 1 { S_OK } else { DRAGDROP_S_DROP };
                    } else if addr == CALLBACK_2 && this == drop_src {
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_6 && this == target {
                        let pdw_eff = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(24));
                        let mut entered = enter_cb.borrow_mut();
                        if !*entered {
                            *entered = true;
                            log_cb.borrow_mut().push("DragEnter");
                            ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                        } else {
                            log_cb.borrow_mut().push("Drop");
                        }
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_5 && this == target {
                        let pdw_eff = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(20));
                        log_cb.borrow_mut().push("DragOver");
                        ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                        // Revoke inside DragOver: Drop must NOT be called on the next tick.
                        assert_eq!(RevokeDragDrop(ctx, raw_hwnd), S_OK);
                        ctx.cpu.regs.eax = S_OK;
                    } else {
                        ctx.cpu.regs.eax = 1;
                    }
                }));
            });

            assert_eq!(RegisterDragDrop(&mut ctx, raw_hwnd, target), S_OK);
            assert_eq!(
                DoDragDrop(&mut ctx, data_obj, drop_src, DROPEFFECT_COPY, effect_ptr),
                DRAGDROP_E_NOTREGISTERED
            );
            assert_eq!(ctx.memory.read::<u32>(effect_ptr), 0);
            assert_eq!(*log.borrow(), vec!["DragEnter", "DragOver"]);
            assert!(!log.borrow().contains(&"Drop"));

            user32::DestroyWindow(&mut ctx, hwnd);
            OleUninitialize(&mut ctx);
        },
    );
}

#[test]
fn x11_revoked_drop_after_extra_dragover_and_target_notreg_hr_and_disabled_skip() {
    in_own_process(
        concat!(
            module_path!(),
            "::x11_revoked_drop_after_extra_dragover_and_target_notreg_hr_and_disabled_skip"
        ),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);

            assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
            let effect_ptr = 0x32400u32;
            let data_obj = 0x33200u32;
            let data_vtbl = 0x33220u32;
            let drop_src = 0x33300u32;
            let src_vtbl = 0x33400u32;
            let target = 0x33500u32;
            let tgt_vtbl = 0x33600u32;

            // Enabled parent window under cursor, plus a disabled top-level window on top of it
            // that hit_test_window must skip.
            let hwnd = make_test_window(&mut ctx, 0x32000, 20, 20, 100, 100);
            user32::ShowWindow(&mut ctx, hwnd, 5);
            let disabled = make_test_window(&mut ctx, 0x32100, 20, 20, 100, 100);
            user32::ShowWindow(&mut ctx, disabled, 5);
            user32::EnableWindow(&mut ctx, disabled, false);
            assert!(user32::SetCursorPos(&mut ctx, 70, 70));

            ctx.memory.write::<u32>(data_obj, data_vtbl);
            ctx.memory
                .write::<u32>(data_vtbl.wrapping_add(32), CALLBACK_3);
            ctx.memory.write::<u32>(drop_src, src_vtbl);
            ctx.memory
                .write::<u32>(src_vtbl.wrapping_add(12), CALLBACK_3);
            ctx.memory
                .write::<u32>(src_vtbl.wrapping_add(16), CALLBACK_2);
            ctx.memory.write::<u32>(target, tgt_vtbl);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(4), CALLBACK_1);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(8), CALLBACK_1);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(12), CALLBACK_6);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(16), CALLBACK_5);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(20), CALLBACK_1);
            ctx.memory
                .write::<u32>(tgt_vtbl.wrapping_add(24), CALLBACK_6);

            // Case 1: Target revokes on tick 1 DragOver, tick 2 is another S_OK (DragOver sees
            // revoked target and zeroes effect), tick 3 releases with DRAGDROP_S_DROP.
            // Must still return DRAGDROP_E_NOTREGISTERED (not DRAGDROP_S_DROP).
            let mode = Rc::new(RefCell::new(0u32));
            let qcd_calls = Rc::new(RefCell::new(0u32));
            let entered = Rc::new(RefCell::new(false));
            let drop_called = Rc::new(RefCell::new(false));
            let mode_cb = Rc::clone(&mode);
            let qcd_cb = Rc::clone(&qcd_calls);
            let enter_cb = Rc::clone(&entered);
            let drop_cb = Rc::clone(&drop_called);
            let raw_hwnd = hwnd.to_raw();

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    let this = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(4));
                    if addr == CALLBACK_3 && this == data_obj {
                        ctx.cpu.regs.eax = 0x8000_4001;
                    } else if addr == CALLBACK_3 && this == drop_src {
                        let mut n = qcd_cb.borrow_mut();
                        *n = n.wrapping_add(1);
                        let m = *mode_cb.borrow();
                        if m == 0 {
                            // 2 S_OK ticks then drop.
                            ctx.cpu.regs.eax = if *n <= 2 { S_OK } else { DRAGDROP_S_DROP };
                        } else {
                            // 1 S_OK tick then drop.
                            ctx.cpu.regs.eax = if *n == 1 { S_OK } else { DRAGDROP_S_DROP };
                        }
                    } else if addr == CALLBACK_2 && this == drop_src {
                        ctx.cpu.regs.eax = S_OK;
                    } else if addr == CALLBACK_6 && this == target {
                        let pdw_eff = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(24));
                        let mut e = enter_cb.borrow_mut();
                        if !*e {
                            *e = true;
                            ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                            ctx.cpu.regs.eax = S_OK;
                        } else {
                            *drop_cb.borrow_mut() = true;
                            ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                            ctx.cpu.regs.eax = DRAGDROP_E_NOTREGISTERED;
                        }
                    } else if addr == CALLBACK_5 && this == target {
                        let pdw_eff = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(20));
                        ctx.memory.write::<u32>(pdw_eff, DROPEFFECT_COPY);
                        if *mode_cb.borrow() == 0 {
                            assert_eq!(RevokeDragDrop(ctx, raw_hwnd), S_OK);
                            ctx.cpu.regs.eax = S_OK;
                        } else {
                            // Target itself returns DRAGDROP_E_NOTREGISTERED without revoking.
                            ctx.cpu.regs.eax = DRAGDROP_E_NOTREGISTERED;
                        }
                    } else {
                        ctx.cpu.regs.eax = 1;
                    }
                }));
            });

            assert_eq!(RegisterDragDrop(&mut ctx, raw_hwnd, target), S_OK);
            assert_eq!(
                DoDragDrop(&mut ctx, data_obj, drop_src, DROPEFFECT_COPY, effect_ptr),
                DRAGDROP_E_NOTREGISTERED
            );
            assert_eq!(ctx.memory.read::<u32>(effect_ptr), 0);
            assert!(!*drop_called.borrow());

            // Case 2: Target is NOT revoked, but its DragOver and Drop return 0x80040100.
            // Because "no target" uses Option rather than overloading the HRESULT, effect_out
            // stays DROPEFFECT_COPY and Drop IS called (and preserves its effect_out).
            *mode.borrow_mut() = 1;
            *qcd_calls.borrow_mut() = 0;
            *entered.borrow_mut() = false;
            *drop_called.borrow_mut() = false;
            assert_eq!(RegisterDragDrop(&mut ctx, raw_hwnd, target), S_OK);
            assert_eq!(
                DoDragDrop(&mut ctx, data_obj, drop_src, DROPEFFECT_COPY, effect_ptr),
                DRAGDROP_E_NOTREGISTERED
            );
            assert!(*drop_called.borrow(), "target's Drop must still be invoked");
            assert_eq!(
                ctx.memory.read::<u32>(effect_ptr),
                DROPEFFECT_COPY,
                "target's own 0x80040100 must not be mistaken for a revoked target"
            );

            // X15/M20: RegisterDragDrop reuses the existing global atom instead of adding
            // another reference on each registration.
            assert_eq!(RevokeDragDrop(&mut ctx, raw_hwnd), S_OK);
            assert_eq!(RegisterDragDrop(&mut ctx, raw_hwnd, target), S_OK);
            assert_eq!(RevokeDragDrop(&mut ctx, raw_hwnd), S_OK);
            let atom = crate::kernel32::find_global_atom("OleDropTargetInterface")
                .expect("global atom present after registration");
            assert_eq!(crate::kernel32::GlobalDeleteAtom(&mut ctx, atom), 0);
            assert_eq!(
                crate::kernel32::find_global_atom("OleDropTargetInterface"),
                None,
                "atom refcount must have stayed 1 across multiple RegisterDragDrop calls"
            );

            user32::DestroyWindow(&mut ctx, disabled);
            user32::DestroyWindow(&mut ctx, hwnd);
            OleUninitialize(&mut ctx);
        },
    );
}

/// Two threads revoke a window's target, the second when the first has found it: one of them
/// releases the one reference that RegisterDragDrop took.
#[test]
fn revoke_drag_drop_from_two_threads_releases_once() {
    use crate::test_util::in_own_process_with_env;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    fn count_calls(released: &Arc<AtomicU32>) {
        let released = released.clone();
        ON_CALLBACK.with(|callback| {
            *callback.borrow_mut() = Some(Box::new(move |ctx, address, _| {
                if address == CALLBACK_2 {
                    released.fetch_add(1, Ordering::SeqCst);
                    // (CALLBACK_2 pops two arguments, Release has one.)
                    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(4);
                }
                ctx.cpu.regs.eax = 1;
            }));
        });
    }
    let test = concat!(
        module_path!(),
        "::revoke_drag_drop_from_two_threads_releases_once"
    );
    in_own_process_with_env(test, &[("THESEUS_THREADS", "parallel")], || {
        const TARGET: u32 = 0x3000;
        const VTABLE: u32 = 0x3100;
        let mut ctx = context_with(0x40000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);
        let window = make_test_window(&mut ctx, 0x32000, 10, 10, 100, 100).to_raw();
        ctx.memory.write::<u32>(TARGET, VTABLE);
        ctx.memory
            .write::<[u32; 3]>(VTABLE, [CALLBACK_3, CALLBACK_1, CALLBACK_2]);
        let released = Arc::new(AtomicU32::new(0));
        count_calls(&released);
        assert_eq!(OleInitialize(&mut ctx, 0), S_OK);
        assert_eq!(RegisterDragDrop(&mut ctx, window, TARGET), S_OK);

        let mut other = context_with(0x1000);
        other.memory = ctx.memory.unsafe_clone();
        other.thread_id = 2;
        // Below the first thread's stack.
        other.cpu.regs.esp = 0x6000;
        let second = Arc::new(Mutex::new(None));
        let (result, releases) = (second.clone(), released.clone());
        *crate::ole32::dragdrop::TEST_TARGET_FOUND.lock().unwrap() = Some(Box::new(move || {
            std::thread::spawn(move || {
                count_calls(&releases);
                *result.lock().unwrap() = Some(RevokeDragDrop(&mut other, window));
            })
            .join()
            .unwrap();
        }));
        assert_eq!(RevokeDragDrop(&mut ctx, window), S_OK);
        assert_eq!(*second.lock().unwrap(), Some(DRAGDROP_E_NOTREGISTERED));
        assert_eq!(released.load(Ordering::SeqCst), 1);
        OleUninitialize(&mut ctx);
    });
}
