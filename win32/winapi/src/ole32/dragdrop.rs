//! OLE Drag and Drop: `RegisterDragDrop`, `RevokeDragDrop`, and `DoDragDrop`.
//!
//! Drop targets are stored on their registered window's `"OleDropTargetInterface"` property
//! (matching Windows/Wine, so `GetPropA(hwnd, "OleDropTargetInterface")` returns the registered
//! `IDropTarget*`). In-process `IDropTarget` pointers are invoked directly without cross-process
//! marshalling.
// provenance-default: wine-informed (dlls/ole32/ole2.c RegisterDragDrop, RevokeDragDrop, DoDragDrop; own structure)

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    POINT, Ptr,
    ole32::{com_process_initialized, guest_method, ole_initialized},
    user32::{self, HWND, MSG},
};

const S_OK: u32 = 0;
const E_FAIL: u32 = 0x8000_4005;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;

const DRAGDROP_S_DROP: u32 = 0x0004_0100;
const DRAGDROP_S_CANCEL: u32 = 0x0004_0101;
const DRAGDROP_S_USEDEFAULTCURSORS: u32 = 0x0004_0102;

const DRAGDROP_E_NOTREGISTERED: u32 = 0x8004_0100;
const DRAGDROP_E_ALREADYREGISTERED: u32 = 0x8004_0101;
const DRAGDROP_E_INVALIDHWND: u32 = 0x8004_0102;

const DROPEFFECT_NONE: u32 = 0;

/// COM vtable slot indices for `IUnknown`, `IDataObject`, `IEnumFORMATETC`, `IDropTarget`,
/// and `IDropSource`.
const SLOT_ADDREF: u32 = 1;
const SLOT_RELEASE: u32 = 2;
const SLOT_DO_QUERYGETDATA: u32 = 5;
const SLOT_DO_ENUMFORMATETC: u32 = 8;
const SLOT_ENUMFMT_NEXT: u32 = 3;
const SLOT_ENUMFMT_RESET: u32 = 5;
const SLOT_DT_DRAGENTER: u32 = 3;
const SLOT_DT_DRAGOVER: u32 = 4;
const SLOT_DT_DRAGLEAVE: u32 = 5;
const SLOT_DT_DROP: u32 = 6;
const SLOT_DS_QUERYCONTINUEDRAG: u32 = 3;
const SLOT_DS_GIVEFEEDBACK: u32 = 4;

const DATADIR_GET: u32 = 1;
const SIZEOF_FORMATETC: u32 = 20;
const MAX_ENUM_FORMATS: u32 = 256;

const PROP_DROP_TARGET: &str = "OleDropTargetInterface";

const GW_HWNDNEXT: u32 = 2;
const GW_CHILD: u32 = 5;

const WS_POPUP: u32 = 0x8000_0000;
const CW_USEDEFAULT_I32: i32 = i32::MIN;
const DRAG_TIMER_ID: u32 = 1;
const DRAG_TIMER_MS: u32 = 50;

const WM_KEYFIRST: u32 = 0x0100;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYLAST: u32 = 0x0109;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;

const VK_LBUTTON: usize = 0x01;
const VK_RBUTTON: usize = 0x02;
const VK_MBUTTON: usize = 0x04;
const VK_SHIFT: usize = 0x10;
const VK_CONTROL: usize = 0x11;
const VK_MENU: usize = 0x12;
const VK_ESCAPE: u32 = 0x1b;

const MK_LBUTTON: u32 = 0x0001;
const MK_RBUTTON: u32 = 0x0002;
const MK_SHIFT: u32 = 0x0004;
const MK_CONTROL: u32 = 0x0008;
const MK_MBUTTON: u32 = 0x0010;
const MK_ALT: u32 = 0x0020;

fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    crate::guest::bytes(&ctx.memory, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn write_u32(ctx: &mut Context, addr: u32, val: u32) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

fn write_wstr(ctx: &mut Context, addr: u32, s: &str) -> bool {
    let mut off = 0u32;
    for unit in s.encode_utf16().chain(std::iter::once(0)) {
        let Some(dst) = addr.checked_add(off) else {
            return false;
        };
        if !crate::guest::write_user(&mut ctx.memory, dst, &unit.to_le_bytes()) {
            return false;
        }
        off = off.saturating_add(2);
    }
    true
}

/// Look up the `IDropTarget*` stored on `hwnd`'s `"OleDropTargetInterface"` property, or 0.
fn get_drop_target_prop(ctx: &mut Context, hwnd: u32) -> u32 {
    if hwnd == 0 {
        return 0;
    }
    let Some(atom) = crate::kernel32::find_global_atom(PROP_DROP_TARGET) else {
        return 0;
    };
    user32::GetPropW(ctx, HWND::from_raw(hwnd), u32::from(atom))
}

/// RegisterDragDrop: registers `pDropTarget` as the drop target for `hwnd`, storing it on the
/// window's `"OleDropTargetInterface"` property and adding a reference (without calling
/// `IDropTarget::QueryInterface`).
// provenance: wine-informed dlls/ole32/ole2.c RegisterDragDrop
// Wine: dlls/ole32/ole2.c RegisterDragDrop
#[win32_derive::dllexport]
pub fn RegisterDragDrop(ctx: &mut Context, hwnd: u32, pDropTarget: u32) -> u32 {
    if !ole_initialized(ctx) {
        return E_OUTOFMEMORY;
    }
    if pDropTarget == 0 {
        return E_INVALIDARG;
    }
    let h = HWND::from_raw(hwnd);
    if !user32::IsWindow(ctx, h) {
        return DRAGDROP_E_INVALIDHWND;
    }
    if !com_process_initialized() {
        return CO_E_NOTINITIALIZED;
    }
    // Reject desktop / foreign-process windows (user32::GetWindowThreadProcessId returns 0 for
    // desktop or non-process windows).
    if user32::GetWindowThreadProcessId(ctx, h, 0) == 0 {
        return DRAGDROP_E_INVALIDHWND;
    }
    if get_drop_target_prop(ctx, hwnd) != 0 {
        return DRAGDROP_E_ALREADYREGISTERED;
    }
    let Some(atom) = crate::kernel32::add_global_atom(PROP_DROP_TARGET) else {
        return E_OUTOFMEMORY;
    };
    guest_method(ctx, pDropTarget, SLOT_ADDREF, &[]);
    if !user32::SetPropW(ctx, h, u32::from(atom), pDropTarget) {
        guest_method(ctx, pDropTarget, SLOT_RELEASE, &[]);
        return DRAGDROP_E_INVALIDHWND;
    }
    S_OK
}

/// RevokeDragDrop: removes the registered `IDropTarget` from `hwnd` and releases its reference.
// provenance: wine-informed dlls/ole32/ole2.c RevokeDragDrop
// Wine: dlls/ole32/ole2.c RevokeDragDrop
#[win32_derive::dllexport]
pub fn RevokeDragDrop(ctx: &mut Context, hwnd: u32) -> u32 {
    let h = HWND::from_raw(hwnd);
    if !user32::IsWindow(ctx, h) {
        return DRAGDROP_E_INVALIDHWND;
    }
    let Some(atom) = crate::kernel32::find_global_atom(PROP_DROP_TARGET) else {
        return DRAGDROP_E_NOTREGISTERED;
    };
    let target = user32::GetPropW(ctx, h, u32::from(atom));
    if target == 0 {
        return DRAGDROP_E_NOTREGISTERED;
    }
    user32::RemovePropW(ctx, h, u32::from(atom));
    guest_method(ctx, target, SLOT_RELEASE, &[]);
    S_OK
}

struct TrackerInfo {
    data_object: u32,
    drop_source: u32,
    ok_effect: u32,
    pdw_effect: u32,
    tracking_done: bool,
    in_track_call: bool,
    return_value: u32,
    esc_pressed: bool,
    cur_target_hwnd: u32,
    cur_drag_target: u32,
    cur_mouse_x: i32,
    cur_mouse_y: i32,
    key_state: u32,
    tracker_hwnd: u32,
}

/// Find the deepest visible window containing screen point `(x, y)` in z-order, skipping
/// `skip_hwnd` (the hidden drag-tracker capture window).
// Wine: dlls/win32u/window.c WindowFromPoint (used by OLEDD_TrackStateChange)
fn window_from_point(ctx: &mut Context, x: i32, y: i32, skip_hwnd: u32) -> u32 {
    fn walk_children(ctx: &mut Context, parent: u32, x: i32, y: i32, skip: u32, depth: u32) -> u32 {
        if depth > 64 {
            return 0;
        }
        let mut child = if parent == 0 {
            user32::GetTopWindow(ctx, 0)
        } else {
            user32::GetWindow(ctx, parent, GW_CHILD)
        };
        let mut steps = 0u32;
        while child != 0 && steps < 1024 {
            steps = steps.saturating_add(1);
            if child != skip && user32::IsWindowVisible(ctx, HWND::from_raw(child)) {
                if let Some(r) = user32::fullscreen::window_rect(child)
                    && x >= r.left
                    && x < r.right
                    && y >= r.top
                    && y < r.bottom
                {
                    let inner = walk_children(ctx, child, x, y, skip, depth.saturating_add(1));
                    return if inner != 0 { inner } else { child };
                }
            }
            child = user32::GetWindow(ctx, child, GW_HWNDNEXT);
        }
        0
    }
    walk_children(ctx, 0, x, y, skip_hwnd, 0)
}

/// Build the `MK_*` modifier/button mask from `GetKeyboardState`.
// Wine: dlls/ole32/ole2.c OLEDD_GetButtonState
fn get_button_state(ctx: &mut Context, key_buf: u32) -> u32 {
    if !user32::GetKeyboardState(ctx, key_buf) {
        return 0;
    }
    let Some(keys) = crate::guest::bytes(&ctx.memory, key_buf, 256) else {
        return 0;
    };
    let pressed = |vk: usize| keys.get(vk).is_some_and(|&b| b & 0x80 != 0);
    let mut mask = 0u32;
    if pressed(VK_SHIFT) {
        mask |= MK_SHIFT;
    }
    if pressed(VK_CONTROL) {
        mask |= MK_CONTROL;
    }
    if pressed(VK_MENU) {
        mask |= MK_ALT;
    }
    if pressed(VK_LBUTTON) {
        mask |= MK_LBUTTON;
    }
    if pressed(VK_RBUTTON) {
        mask |= MK_RBUTTON;
    }
    if pressed(VK_MBUTTON) {
        mask |= MK_MBUTTON;
    }
    mask
}

fn get_cursor_pos(ctx: &mut Context, pt_buf: u32) -> Option<(i32, i32)> {
    if !user32::GetCursorPos(ctx, Ptr::<POINT>::new(pt_buf)) {
        return None;
    }
    let x = read_u32(ctx, pt_buf)? as i32;
    let y = read_u32(ctx, pt_buf.checked_add(4)?)? as i32;
    Some((x, y))
}

/// Enter a new target window: walk ancestors for a registered `IDropTarget`, AddRef it, and
/// invoke `IDropTarget::DragEnter`.
// Wine: dlls/ole32/ole2.c drag_enter
fn drag_enter(ctx: &mut Context, info: &mut TrackerInfo, new_target: u32) {
    info.cur_target_hwnd = new_target;
    let mut walk = new_target;
    let mut target = 0u32;
    let mut depth = 0u32;
    while walk != 0 && depth < 64 {
        depth = depth.saturating_add(1);
        let prop = get_drop_target_prop(ctx, walk);
        if prop != 0 {
            target = prop;
            break;
        }
        let parent = user32::GetParent(ctx, HWND::from_raw(walk)).to_raw();
        if parent == walk {
            break;
        }
        walk = parent;
    }
    if target != 0 {
        guest_method(ctx, target, SLOT_ADDREF, &[]);
        info.cur_drag_target = target;
        write_u32(ctx, info.pdw_effect, info.ok_effect);
        let hr = guest_method(
            ctx,
            target,
            SLOT_DT_DRAGENTER,
            &[
                info.data_object,
                info.key_state,
                info.cur_mouse_x as u32,
                info.cur_mouse_y as u32,
                info.pdw_effect,
            ],
        )
        .unwrap_or(E_FAIL);
        let eff = read_u32(ctx, info.pdw_effect).unwrap_or(0) & info.ok_effect;
        write_u32(ctx, info.pdw_effect, eff);
        if hr != S_OK {
            guest_method(ctx, target, SLOT_RELEASE, &[]);
            info.cur_drag_target = 0;
            info.cur_target_hwnd = 0;
        }
    } else {
        info.cur_drag_target = 0;
    }
}

/// Notify `IDropSource::GiveFeedback` with the current drop effect.
// Wine: dlls/ole32/ole2.c give_feedback
fn give_feedback(ctx: &mut Context, info: &mut TrackerInfo) -> u32 {
    if info.cur_drag_target == 0 {
        write_u32(ctx, info.pdw_effect, DROPEFFECT_NONE);
    }
    let eff = read_u32(ctx, info.pdw_effect).unwrap_or(DROPEFFECT_NONE);
    let hr = guest_method(ctx, info.drop_source, SLOT_DS_GIVEFEEDBACK, &[eff]).unwrap_or(E_FAIL);
    if hr == DRAGDROP_S_USEDEFAULTCURSORS {
        crate::faked::faked!(
            "ole32",
            "DoDragDrop: DRAGDROP_S_USEDEFAULTCURSORS keeps the current cursor (no OLE drag cursor resources)"
        );
    }
    hr
}

/// End tracking: release mouse capture, invoke `Drop` or `DragLeave`, and release the target.
// Wine: dlls/ole32/ole2.c drag_end
fn drag_end(ctx: &mut Context, info: &mut TrackerInfo) {
    info.tracking_done = true;
    user32::ReleaseCapture(ctx);
    if info.cur_drag_target != 0 {
        let cur_eff = read_u32(ctx, info.pdw_effect).unwrap_or(DROPEFFECT_NONE);
        if info.return_value == DRAGDROP_S_DROP && cur_eff != DROPEFFECT_NONE {
            write_u32(ctx, info.pdw_effect, info.ok_effect);
            let hr = guest_method(
                ctx,
                info.cur_drag_target,
                SLOT_DT_DROP,
                &[
                    info.data_object,
                    info.key_state,
                    info.cur_mouse_x as u32,
                    info.cur_mouse_y as u32,
                    info.pdw_effect,
                ],
            )
            .unwrap_or(E_FAIL);
            let eff = read_u32(ctx, info.pdw_effect).unwrap_or(0) & info.ok_effect;
            write_u32(ctx, info.pdw_effect, eff);
            if hr & 0x8000_0000 != 0 {
                info.return_value = hr;
            }
        } else {
            guest_method(ctx, info.cur_drag_target, SLOT_DT_DRAGLEAVE, &[]);
            write_u32(ctx, info.pdw_effect, DROPEFFECT_NONE);
        }
        guest_method(ctx, info.cur_drag_target, SLOT_RELEASE, &[]);
        info.cur_drag_target = 0;
    } else {
        write_u32(ctx, info.pdw_effect, DROPEFFECT_NONE);
    }
}

/// Advance the drag-and-drop state machine on a timer/mouse/keyboard event.
// Wine: dlls/ole32/ole2.c OLEDD_TrackStateChange
fn track_state_change(ctx: &mut Context, info: &mut TrackerInfo) {
    if info.in_track_call {
        return;
    }
    info.in_track_call = true;

    let hwnd_new_target =
        window_from_point(ctx, info.cur_mouse_x, info.cur_mouse_y, info.tracker_hwnd);
    info.return_value = guest_method(
        ctx,
        info.drop_source,
        SLOT_DS_QUERYCONTINUEDRAG,
        &[u32::from(info.esc_pressed), info.key_state],
    )
    .unwrap_or(E_FAIL);

    if info.cur_target_hwnd != hwnd_new_target
        && (info.return_value == S_OK || info.return_value == DRAGDROP_S_DROP)
    {
        if info.cur_drag_target != 0 {
            guest_method(ctx, info.cur_drag_target, SLOT_DT_DRAGLEAVE, &[]);
            guest_method(ctx, info.cur_drag_target, SLOT_RELEASE, &[]);
            info.cur_drag_target = 0;
            info.cur_target_hwnd = 0;
        }
        if hwnd_new_target != 0 {
            drag_enter(ctx, info, hwnd_new_target);
        }
        give_feedback(ctx, info);
    }

    if info.return_value == S_OK {
        if info.cur_drag_target != 0 {
            write_u32(ctx, info.pdw_effect, info.ok_effect);
            guest_method(
                ctx,
                info.cur_drag_target,
                SLOT_DT_DRAGOVER,
                &[
                    info.key_state,
                    info.cur_mouse_x as u32,
                    info.cur_mouse_y as u32,
                    info.pdw_effect,
                ],
            );
            let eff = read_u32(ctx, info.pdw_effect).unwrap_or(0) & info.ok_effect;
            write_u32(ctx, info.pdw_effect, eff);
        }
        give_feedback(ctx, info);
    } else {
        drag_end(ctx, info);
    }

    info.in_track_call = false;
}

/// Enumerate `IDataObject` formats before entering the drag loop, matching Windows OLE's
/// drag-operation format cache setup (`EnumFormatEtc` -> count via `Next` -> `Reset` ->
/// collect via `Next` -> `Release` -> `QueryGetData` on the first enumerated format).
// Wine: dlls/ole32/tests/dragdrop.c call_lists (Windows DoDragDrop startup sequence)
fn probe_data_object_formats(ctx: &mut Context, data_object: u32, scratch: u32) {
    let penum_buf = scratch.wrapping_add(340);
    let fmt_buf = scratch.wrapping_add(344);
    let first_fmt_buf = scratch.wrapping_add(364);

    write_u32(ctx, penum_buf, 0);
    crate::guest::fill(&mut ctx.memory, fmt_buf, SIZEOF_FORMATETC as usize, 0);

    let hr = guest_method(
        ctx,
        data_object,
        SLOT_DO_ENUMFORMATETC,
        &[DATADIR_GET, penum_buf],
    )
    .unwrap_or(E_FAIL);
    if hr != S_OK {
        return;
    }
    let penum = read_u32(ctx, penum_buf).unwrap_or(0);
    if penum == 0 {
        return;
    }

    // Pass 1: count available formats.
    let mut count = 0u32;
    while count < MAX_ENUM_FORMATS {
        let next_hr = guest_method(ctx, penum, SLOT_ENUMFMT_NEXT, &[1, fmt_buf, 0]).unwrap_or(1);
        if next_hr != S_OK {
            break;
        }
        count = count.saturating_add(1);
    }

    // Pass 2: reset and collect formats, remembering the first one for QueryGetData.
    let reset_hr = guest_method(ctx, penum, SLOT_ENUMFMT_RESET, &[]).unwrap_or(E_FAIL);
    let mut have_first = false;
    if reset_hr == S_OK {
        let mut collected = 0u32;
        while collected < MAX_ENUM_FORMATS {
            let next_hr =
                guest_method(ctx, penum, SLOT_ENUMFMT_NEXT, &[1, fmt_buf, 0]).unwrap_or(1);
            if next_hr != S_OK {
                break;
            }
            if !have_first {
                have_first = crate::guest::copy(
                    &mut ctx.memory,
                    first_fmt_buf,
                    fmt_buf,
                    SIZEOF_FORMATETC as usize,
                );
            }
            collected = collected.saturating_add(1);
        }
    }

    guest_method(ctx, penum, SLOT_RELEASE, &[]);

    if have_first {
        guest_method(ctx, data_object, SLOT_DO_QUERYGETDATA, &[first_fmt_buf]);
    }
}

/// DoDragDrop: runs an OLE drag-and-drop tracking loop, dispatching `IDropSource` and
/// `IDropTarget` callbacks until the source drops, cancels, or returns an error.
// provenance: wine-informed dlls/ole32/ole2.c DoDragDrop
// Wine: dlls/ole32/ole2.c DoDragDrop
#[win32_derive::dllexport]
pub fn DoDragDrop(
    ctx: &mut Context,
    pDataObject: u32,
    pDropSource: u32,
    dwOKEffect: u32,
    pdwEffect: u32,
) -> u32 {
    if !ole_initialized(ctx) {
        return CO_E_NOTINITIALIZED;
    }
    if pDataObject == 0 || pDropSource == 0 || pdwEffect == 0 {
        return E_INVALIDARG;
    }
    if crate::guest::user_bytes(&ctx.memory, pdwEffect, 4).is_none() {
        crate::guest::bad_pointer("DoDragDrop", pdwEffect);
        return E_INVALIDARG;
    }

    // Scratch guest memory: [0..16] class "STATIC\0", [16..48] title "TrackerWindow\0",
    // [48..76] MSG (28B), [76..84] POINT (8B), [84..340] keyboardState (256B),
    // [340..344] penum, [344..364] FORMATETC, [364..384] first FORMATETC.
    const SCRATCH_SIZE: u32 = 416;
    let scratch = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, SCRATCH_SIZE);
    if scratch == 0 {
        return E_OUTOFMEMORY;
    }
    let class_buf = scratch;
    let title_buf = scratch.wrapping_add(16);
    let msg_buf = scratch.wrapping_add(48);
    let pt_buf = scratch.wrapping_add(76);
    let key_buf = scratch.wrapping_add(84);

    if !write_wstr(ctx, class_buf, "STATIC") || !write_wstr(ctx, title_buf, "TrackerWindow") {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, scratch);
        return E_FAIL;
    }

    let tracker_hwnd = user32::create_window_ex(
        ctx,
        0,
        class_buf,
        title_buf,
        WS_POPUP,
        [CW_USEDEFAULT_I32; 4],
        0,
        0,
        0,
        0,
        true,
    )
    .unwrap_or_else(HWND::null);

    if tracker_hwnd.is_null() {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, scratch);
        return E_FAIL;
    }

    probe_data_object_formats(ctx, pDataObject, scratch);

    user32::SetTimer(ctx, tracker_hwnd, DRAG_TIMER_ID, DRAG_TIMER_MS, Ptr::new(0));
    user32::SetCapture(ctx, tracker_hwnd);
    let saved_cursor = user32::GetCursor(ctx);

    let mut info = TrackerInfo {
        data_object: pDataObject,
        drop_source: pDropSource,
        ok_effect: dwOKEffect,
        pdw_effect: pdwEffect,
        tracking_done: false,
        in_track_call: false,
        return_value: DRAGDROP_S_CANCEL,
        esc_pressed: false,
        cur_target_hwnd: 0,
        cur_drag_target: 0,
        cur_mouse_x: 0,
        cur_mouse_y: 0,
        key_state: 0,
        tracker_hwnd: tracker_hwnd.to_raw(),
    };

    while !info.tracking_done {
        let ret = user32::GetMessageW(ctx, Ptr::<MSG>::new(msg_buf), HWND::null(), 0, 0);
        if ret <= 0 {
            if ret == 0 {
                let exit_code = read_u32(ctx, msg_buf.wrapping_add(8)).unwrap_or(0) as i32;
                user32::PostQuitMessage(ctx, exit_code);
            }
            break;
        }
        let msg_hwnd = read_u32(ctx, msg_buf).unwrap_or(0);
        let msg_id = read_u32(ctx, msg_buf.wrapping_add(4)).unwrap_or(0);
        let msg_wparam = read_u32(ctx, msg_buf.wrapping_add(8)).unwrap_or(0);
        let msg_pt_x = read_u32(ctx, msg_buf.wrapping_add(20)).unwrap_or(0) as i32;
        let msg_pt_y = read_u32(ctx, msg_buf.wrapping_add(24)).unwrap_or(0) as i32;

        // user32's timer synthesis sets MSG.pt to (0, 0), so query GetCursorPos on WM_TIMER
        // (or zero point) to obtain the current screen cursor position.
        let (mx, my) = if msg_id == WM_TIMER || (msg_pt_x == 0 && msg_pt_y == 0) {
            get_cursor_pos(ctx, pt_buf).unwrap_or((msg_pt_x, msg_pt_y))
        } else {
            (msg_pt_x, msg_pt_y)
        };
        info.cur_mouse_x = mx;
        info.cur_mouse_y = my;
        info.key_state = get_button_state(ctx, key_buf);

        if (WM_KEYFIRST..=WM_KEYLAST).contains(&msg_id) {
            if msg_id == WM_KEYDOWN && msg_wparam == VK_ESCAPE {
                info.esc_pressed = true;
            }
            track_state_change(ctx, &mut info);
        } else if msg_hwnd == info.tracker_hwnd
            && matches!(
                msg_id,
                WM_TIMER
                    | WM_MOUSEMOVE
                    | WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MBUTTONDOWN
                    | WM_MBUTTONUP
            )
        {
            track_state_change(ctx, &mut info);
        } else {
            user32::DispatchMessageW(ctx, Ptr::<MSG>::new(msg_buf));
        }
    }

    if !info.tracking_done {
        drag_end(ctx, &mut info);
    }

    user32::KillTimer(ctx, tracker_hwnd, DRAG_TIMER_ID);
    user32::DestroyWindow(ctx, tracker_hwnd);
    if user32::GetCursor(ctx) != saved_cursor {
        user32::SetCursor(ctx, saved_cursor);
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch);

    info.return_value
}
