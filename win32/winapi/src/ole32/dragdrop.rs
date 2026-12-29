// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// find_registered_hwnd, DragSession (and its feedback/tracking methods), and DoDragDrop follow
// Wine's dlls/ole32/ole2.c; the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/ole32/ole2.c:
//   Copyright 1995 Martin von Loewis
//   Copyright 1999 Francis Beaudet
//   Copyright 1999 Noel Borthwick
//   Copyright 1999, 2000 Marcus Meissner
//   Copyright 1999-2000 Abey George
//   Copyright 2005 Juan Lang
//   Copyright 2011 Adam Martinson for CodeWeavers
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! OLE Drag and Drop: `RegisterDragDrop`, `RevokeDragDrop`, and `DoDragDrop`.
//!
//! Drop targets are stored on their registered window's `"OleDropTargetInterface"` property
//! (matching Windows/Wine, so `GetPropA(hwnd, "OleDropTargetInterface")` returns the registered
//! `IDropTarget*`). In-process `IDropTarget` pointers are invoked directly without cross-process
//! marshalling.
// provenance-default: wine-informed dlls/ole32/ole2.c RegisterDragDrop, RevokeDragDrop, DoDragDrop

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    POINT, Ptr,
    ole32::{
        CoTaskMemFree, com_process_initialized, guest_method, guest_method_args, ole_initialized,
        pointl_before_last,
    },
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
    let Some(atom) = crate::kernel32::find_global_atom(PROP_DROP_TARGET)
        .or_else(|| crate::kernel32::add_global_atom(PROP_DROP_TARGET))
    else {
        return E_OUTOFMEMORY;
    };
    guest_method(ctx, pDropTarget, SLOT_ADDREF, &[]);
    if !user32::SetPropW(ctx, h, u32::from(atom), pDropTarget) {
        guest_method(ctx, pDropTarget, SLOT_RELEASE, &[]);
        return DRAGDROP_E_INVALIDHWND;
    }
    S_OK
}

/// Run once, when RevokeDragDrop has found the window's target.
#[cfg(test)]
pub(super) static TEST_TARGET_FOUND: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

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
    // Whoever removes the property has its reference: of two threads, one.
    let target = user32::RemovePropW(ctx, h, u32::from(atom));
    if target == 0 {
        return DRAGDROP_E_NOTREGISTERED;
    }
    #[cfg(test)]
    {
        let hook = TEST_TARGET_FOUND
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
    guest_method(ctx, target, SLOT_RELEASE, &[]);
    S_OK
}

/// Find the deepest visible window containing screen point `(x, y)` in z-order, skipping
/// `skip_hwnd` (the hidden drag capture window).
fn hit_test_window(ctx: &mut Context, x: i32, y: i32, skip_hwnd: u32) -> u32 {
    fn walk_children(ctx: &mut Context, parent: u32, x: i32, y: i32, skip: u32, depth: u32) -> u32 {
        if depth > 64 {
            crate::faked::faked!(
                "ole32",
                "DoDragDrop hit_test_window: window tree deeper than 64 levels truncated"
            );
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
            if child != skip
                && user32::IsWindowVisible(ctx, HWND::from_raw(child))
                && user32::IsWindowEnabled(ctx, HWND::from_raw(child))
                && let Some(r) = user32::fullscreen::window_rect(child)
                && x >= r.left
                && x < r.right
                && y >= r.top
                && y < r.bottom
            {
                crate::faked::faked!(
                    "ole32",
                    "DoDragDrop hit_test_window: WM_NCHITTEST (HTTRANSPARENT) and window regions not checked"
                );
                let inner = walk_children(ctx, child, x, y, skip, depth.saturating_add(1));
                return if inner != 0 { inner } else { child };
            }
            child = user32::GetWindow(ctx, child, GW_HWNDNEXT);
        }
        if child != 0 && steps >= 1024 {
            crate::faked::faked!(
                "ole32",
                "DoDragDrop hit_test_window: more than 1024 sibling windows truncated"
            );
        }
        0
    }
    walk_children(ctx, 0, x, y, skip_hwnd, 0)
}

/// Read the current mouse button and modifier mask (`MK_*`) from keyboard state.
// provenance: wine-port dlls/ole32/ole2.c OLEDD_GetButtonState (LGPL-2.1-or-later)
fn query_key_state(ctx: &mut Context, key_buf: u32) -> u32 {
    if !user32::GetKeyboardState(ctx, key_buf) {
        return 0;
    }
    let Some(keys) = crate::guest::bytes(&ctx.memory, key_buf, 256) else {
        return 0;
    };
    const MAPPING: [(usize, u32); 6] = [
        (VK_SHIFT, MK_SHIFT),
        (VK_CONTROL, MK_CONTROL),
        (VK_MENU, MK_ALT),
        (VK_LBUTTON, MK_LBUTTON),
        (VK_RBUTTON, MK_RBUTTON),
        (VK_MBUTTON, MK_MBUTTON),
    ];
    let mut mask = 0u32;
    for (vk, bit) in MAPPING {
        if keys.get(vk).is_some_and(|&b| b & 0x80 != 0) {
            mask |= bit;
        }
    }
    mask
}

fn query_cursor_pos(ctx: &mut Context, pt_buf: u32) -> Option<(i32, i32)> {
    if !user32::GetCursorPos(ctx, Ptr::<POINT>::new(pt_buf)) {
        return None;
    }
    let x = read_u32(ctx, pt_buf)? as i32;
    let y = read_u32(ctx, pt_buf.checked_add(4)?)? as i32;
    Some((x, y))
}

/// Walk `hwnd` and its ancestors for a window with a registered `IDropTarget` property,
/// returning that registered window handle (so each callback re-looks up the live property,
/// matching Wine `get_target_from_wrapper`).
// provenance: wine-port dlls/ole32/ole2.c get_target_from_wrapper (LGPL-2.1-or-later)
fn find_registered_hwnd(ctx: &mut Context, mut hwnd: u32) -> Option<u32> {
    for _ in 0..64 {
        if hwnd == 0 {
            break;
        }
        if get_drop_target_prop(ctx, hwnd) != 0 {
            return Some(hwnd);
        }
        let parent = user32::GetParent(ctx, HWND::from_raw(hwnd)).to_raw();
        if parent == hwnd {
            break;
        }
        hwnd = parent;
    }
    None
}

// provenance: wine-port dlls/ole32/ole2.c TrackerWindowInfo (LGPL-2.1-or-later)
struct DragSession {
    data_object: u32,
    drop_source: u32,
    allowed_effects: u32,
    effect_out: u32,
    capture_hwnd: u32,
    hovered_hwnd: u32,
    /// Registered window holding the active `OleDropTargetInterface` property; re-looked up
    /// before each DragEnter/DragOver/DragLeave/Drop call so RevokeDragDrop takes effect
    /// immediately (Wine: dlls/ole32/ole2.c get_target_from_wrapper).
    active_target_hwnd: Option<u32>,
    escape_pressed: bool,
}

impl DragSession {
    fn invoke_effect_callback(
        &self,
        ctx: &mut Context,
        target: u32,
        slot: u32,
        args: &[u32],
    ) -> u32 {
        write_u32(ctx, self.effect_out, self.allowed_effects);
        let args = pointl_before_last(args);
        let hr = guest_method_args(ctx, target, slot, &args).unwrap_or(E_FAIL);
        let clamped = read_u32(ctx, self.effect_out).unwrap_or(0) & self.allowed_effects;
        write_u32(ctx, self.effect_out, clamped);
        hr
    }

    /// Invoke a drop target callback (`DragEnter`, `DragOver`, or `Drop`). Returns `None` if
    /// the target was revoked from `target_hwnd`, or `Some(hr)` with the target's own HRESULT.
    fn invoke_target_effect(
        &self,
        ctx: &mut Context,
        target_hwnd: u32,
        slot: u32,
        args: &[u32],
    ) -> Option<u32> {
        let target = get_drop_target_prop(ctx, target_hwnd);
        if target == 0 {
            return None;
        }
        guest_method(ctx, target, SLOT_ADDREF, &[]);
        let hr = self.invoke_effect_callback(ctx, target, slot, args);
        guest_method(ctx, target, SLOT_RELEASE, &[]);
        Some(hr)
    }

    fn invoke_target_leave(&self, ctx: &mut Context, target_hwnd: u32) -> Option<u32> {
        let target = get_drop_target_prop(ctx, target_hwnd);
        if target == 0 {
            return None;
        }
        guest_method(ctx, target, SLOT_ADDREF, &[]);
        let hr = guest_method(ctx, target, SLOT_DT_DRAGLEAVE, &[]).unwrap_or(E_FAIL);
        guest_method(ctx, target, SLOT_RELEASE, &[]);
        Some(hr)
    }

    // provenance: wine-port dlls/ole32/ole2.c give_feedback (LGPL-2.1-or-later)
    fn notify_feedback(&self, ctx: &mut Context) {
        if self.active_target_hwnd.is_none() {
            write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
        }
        let eff = read_u32(ctx, self.effect_out).unwrap_or(DROPEFFECT_NONE);
        let hr =
            guest_method(ctx, self.drop_source, SLOT_DS_GIVEFEEDBACK, &[eff]).unwrap_or(E_FAIL);
        if hr == DRAGDROP_S_USEDEFAULTCURSORS {
            crate::faked::faked!(
                "ole32",
                "DoDragDrop: DRAGDROP_S_USEDEFAULTCURSORS keeps the current cursor (no OLE drag cursor resources)"
            );
        }
    }

    // provenance: wine-port dlls/ole32/ole2.c drag_end (LGPL-2.1-or-later)
    fn leave_active_target(&mut self, ctx: &mut Context) {
        if let Some(target_hwnd) = self.active_target_hwnd.take() {
            self.invoke_target_leave(ctx, target_hwnd);
        }
        self.hovered_hwnd = 0;
    }

    // provenance: wine-port dlls/ole32/ole2.c drag_enter (LGPL-2.1-or-later)
    fn switch_target(&mut self, ctx: &mut Context, new_hwnd: u32, pos: (i32, i32), key_state: u32) {
        self.leave_active_target(ctx);
        self.hovered_hwnd = new_hwnd;
        if let Some(target_hwnd) = find_registered_hwnd(ctx, new_hwnd) {
            let hr = self.invoke_target_effect(
                ctx,
                target_hwnd,
                SLOT_DT_DRAGENTER,
                &[
                    self.data_object,
                    key_state,
                    pos.0 as u32,
                    pos.1 as u32,
                    self.effect_out,
                ],
            );
            if hr == Some(S_OK) {
                self.active_target_hwnd = Some(target_hwnd);
            } else {
                self.hovered_hwnd = 0;
            }
        }
        self.notify_feedback(ctx);
    }

    /// Process one input or timer event. Returns `Some(hresult)` once the drag concludes.
    // provenance: wine-port dlls/ole32/ole2.c OLEDD_TrackStateChange (LGPL-2.1-or-later)
    fn step(&mut self, ctx: &mut Context, pos: (i32, i32), key_state: u32) -> Option<u32> {
        let hovered = hit_test_window(ctx, pos.0, pos.1, self.capture_hwnd);
        let status = guest_method(
            ctx,
            self.drop_source,
            SLOT_DS_QUERYCONTINUEDRAG,
            &[u32::from(self.escape_pressed), key_state],
        )
        .unwrap_or(E_FAIL);

        if hovered != self.hovered_hwnd && (status == S_OK || status == DRAGDROP_S_DROP) {
            self.switch_target(ctx, hovered, pos, key_state);
        }

        if status == S_OK {
            if let Some(target_hwnd) = self.active_target_hwnd
                && self
                    .invoke_target_effect(
                        ctx,
                        target_hwnd,
                        SLOT_DT_DRAGOVER,
                        &[key_state, pos.0 as u32, pos.1 as u32, self.effect_out],
                    )
                    .is_none()
            {
                write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
            }
            self.notify_feedback(ctx);
            None
        } else {
            Some(self.finish(ctx, status, pos, key_state))
        }
    }

    // provenance: wine-port dlls/ole32/ole2.c drag_end (LGPL-2.1-or-later)
    fn finish(&mut self, ctx: &mut Context, status: u32, pos: (i32, i32), key_state: u32) -> u32 {
        user32::ReleaseCapture(ctx);
        let mut final_hr = status;
        if let Some(target_hwnd) = self.active_target_hwnd.take() {
            let cur_eff = read_u32(ctx, self.effect_out).unwrap_or(DROPEFFECT_NONE);
            if status == DRAGDROP_S_DROP {
                if get_drop_target_prop(ctx, target_hwnd) == 0 {
                    write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
                    final_hr = DRAGDROP_E_NOTREGISTERED;
                } else if cur_eff != DROPEFFECT_NONE {
                    match self.invoke_target_effect(
                        ctx,
                        target_hwnd,
                        SLOT_DT_DROP,
                        &[
                            self.data_object,
                            key_state,
                            pos.0 as u32,
                            pos.1 as u32,
                            self.effect_out,
                        ],
                    ) {
                        None => {
                            write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
                            final_hr = DRAGDROP_E_NOTREGISTERED;
                        }
                        Some(drop_hr) if drop_hr & 0x8000_0000 != 0 => {
                            final_hr = drop_hr;
                        }
                        Some(_) => {}
                    }
                } else {
                    self.invoke_target_leave(ctx, target_hwnd);
                    write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
                }
            } else {
                self.invoke_target_leave(ctx, target_hwnd);
                write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
            }
        } else {
            write_u32(ctx, self.effect_out, DROPEFFECT_NONE);
        }
        self.hovered_hwnd = 0;
        final_hr
    }
}

fn free_formatetc_ptd(ctx: &mut Context, fmt_addr: u32) {
    if let Some(ptd) = read_u32(ctx, fmt_addr.wrapping_add(4))
        && ptd != 0
    {
        CoTaskMemFree(ctx, ptd);
    }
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

    // Pass 1: probe available formats (mirrors Windows DoDragDrop's initial count pass).
    for _ in 0..MAX_ENUM_FORMATS {
        crate::guest::fill(&mut ctx.memory, fmt_buf, SIZEOF_FORMATETC as usize, 0);
        let next_hr = guest_method(ctx, penum, SLOT_ENUMFMT_NEXT, &[1, fmt_buf, 0]).unwrap_or(1);
        if next_hr != S_OK {
            break;
        }
        free_formatetc_ptd(ctx, fmt_buf);
    }

    // Pass 2: reset and collect formats, remembering the first one for QueryGetData.
    let reset_hr = guest_method(ctx, penum, SLOT_ENUMFMT_RESET, &[]).unwrap_or(E_FAIL);
    let mut have_first = false;
    if reset_hr == S_OK {
        for _ in 0..MAX_ENUM_FORMATS {
            crate::guest::fill(&mut ctx.memory, fmt_buf, SIZEOF_FORMATETC as usize, 0);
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
                if !have_first {
                    free_formatetc_ptd(ctx, fmt_buf);
                }
            } else {
                free_formatetc_ptd(ctx, fmt_buf);
            }
        }
    }

    guest_method(ctx, penum, SLOT_RELEASE, &[]);

    if have_first {
        guest_method(ctx, data_object, SLOT_DO_QUERYGETDATA, &[first_fmt_buf]);
        free_formatetc_ptd(ctx, first_fmt_buf);
    }
}

/// DoDragDrop: runs an OLE drag-and-drop tracking loop, dispatching `IDropSource` and
/// `IDropTarget` callbacks until the source drops, cancels, or returns an error.
// provenance: wine-port dlls/ole32/ole2.c DoDragDrop (LGPL-2.1-or-later)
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
    // The interfaces' tables and the MSG below are read in their 32-bit layout.
    if ctx.cpu.long_mode() {
        crate::faked::faked!(
            "ole32",
            "DoDragDrop: no drag and drop for a 64-bit program (E_FAIL)"
        );
        ctx.memory.write::<u32>(pdwEffect, 0);
        return E_FAIL;
    }

    // Scratch guest memory: [0..16] class "STATIC\0", [16..48] empty title,
    // [48..76] MSG (28B), [76..84] POINT (8B), [84..340] keyboardState (256B),
    // [340..344] penum, [344..364] FORMATETC, [364..384] first FORMATETC.
    const SCRATCH_SIZE: u32 = 416;
    let Some(scratch) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, SCRATCH_SIZE)
    else {
        return E_OUTOFMEMORY;
    };
    let class_buf = scratch;
    let title_buf = scratch.wrapping_add(16);
    let msg_buf = scratch.wrapping_add(48);
    let pt_buf = scratch.wrapping_add(76);
    let key_buf = scratch.wrapping_add(84);

    if !write_wstr(ctx, class_buf, "STATIC") || !write_wstr(ctx, title_buf, "") {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, scratch);
        return E_FAIL;
    }

    let capture_hwnd = user32::create_window_ex(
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

    if capture_hwnd.is_null() {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, scratch);
        return E_FAIL;
    }

    probe_data_object_formats(ctx, pDataObject, scratch);

    user32::SetTimer(
        ctx,
        capture_hwnd,
        crate::Uptr::from(DRAG_TIMER_ID),
        DRAG_TIMER_MS,
        Ptr::new(0),
    );
    user32::SetCapture(ctx, capture_hwnd);
    let saved_cursor = user32::GetCursor(ctx);

    let mut session = DragSession {
        data_object: pDataObject,
        drop_source: pDropSource,
        allowed_effects: dwOKEffect,
        effect_out: pdwEffect,
        capture_hwnd: capture_hwnd.to_raw(),
        hovered_hwnd: 0,
        active_target_hwnd: None,
        escape_pressed: false,
    };

    let mut result = None;
    let mut last_pos = (0, 0);
    let mut last_keys = 0u32;

    while result.is_none() {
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
        last_pos = if msg_id == WM_TIMER || (msg_pt_x == 0 && msg_pt_y == 0) {
            query_cursor_pos(ctx, pt_buf).unwrap_or((msg_pt_x, msg_pt_y))
        } else {
            (msg_pt_x, msg_pt_y)
        };
        last_keys = query_key_state(ctx, key_buf);

        if (WM_KEYFIRST..=WM_KEYLAST).contains(&msg_id) {
            if msg_id == WM_KEYDOWN && msg_wparam == VK_ESCAPE {
                session.escape_pressed = true;
            }
            result = session.step(ctx, last_pos, last_keys);
        } else if msg_hwnd == session.capture_hwnd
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
            result = session.step(ctx, last_pos, last_keys);
        } else {
            user32::DispatchMessageW(ctx, Ptr::<MSG>::new(msg_buf));
        }
    }

    let final_hr =
        result.unwrap_or_else(|| session.finish(ctx, DRAGDROP_S_CANCEL, last_pos, last_keys));

    user32::KillTimer(ctx, capture_hwnd, crate::Uptr::from(DRAG_TIMER_ID));
    user32::DestroyWindow(ctx, capture_hwnd);
    if user32::GetCursor(ctx) != saved_cursor {
        user32::SetCursor(ctx, saved_cursor);
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch);

    final_hr
}
