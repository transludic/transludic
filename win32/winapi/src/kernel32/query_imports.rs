// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! K32EnumProcesses, QueryActCtxW and RtlPcToFileHeader (ntdll's too).

#![allow(non_snake_case)]

use runtime::Context;

use crate::Uptr;
use crate::guest::{ptr_size, write_bytes, write_ptr, write_user};
use crate::kernel32::{self, Object, lock, set_last_error};

const ERROR_INVALID_FUNCTION: u32 = 1;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_NOACCESS: u32 = 998;

/// The processes we know of: this one, its parent, and the running children it holds a
/// process handle to.
fn known_processes(ctx: &mut Context) -> Vec<u32> {
    let mut ids = vec![kernel32::GetCurrentProcessId(ctx)];
    let parent = super::child::parent_process_id();
    if parent != 0 {
        ids.push(parent);
    }
    let children: Vec<_> = lock()
        .objects
        .iter()
        .filter_map(|(_, object)| match object {
            Object::Process(p) if !p.thread => Some(p.state.clone()),
            _ => None,
        })
        .collect();
    for child in children {
        let mut state = child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.exit_code().is_none() && !ids.contains(&state.pid) {
            ids.push(state.pid);
        }
    }
    ids
}

/// As many process ids as fit in `cb` bytes, and in *lpcbNeeded the bytes written.
///
/// Wine: the recorded rows "K32EnumProcesses ...". faked!: Windows lists every process of the
/// system.
#[win32_derive::dllexport]
pub fn K32EnumProcesses(ctx: &mut Context, lpidProcess: u32, cb: u32, lpcbNeeded: u32) -> bool {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "K32EnumProcesses: only this process, its parent and the children it holds handles to are listed"
    );
    let room = usize::try_from(cb >> 2).unwrap_or(usize::MAX);
    let bytes: Vec<u8> = known_processes(ctx)
        .into_iter()
        .take(room)
        .flat_map(u32::to_le_bytes)
        .collect();
    let written = u32::try_from(bytes.len()).unwrap_or(0);
    let bad = if !bytes.is_empty() && !write_user(&mut ctx.memory, lpidProcess, &bytes) {
        Some(lpidProcess)
    } else if !write_user(&mut ctx.memory, lpcbNeeded, &written.to_le_bytes()) {
        Some(lpcbNeeded)
    } else {
        None
    };
    if let Some(pointer) = bad {
        crate::guest::bad_pointer("K32EnumProcesses", pointer);
        set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

/// The information classes about the default context that QueryActCtxW answers.
const BASIC: u32 = 1;
const DETAILED: u32 = 2;
const IN_ASSEMBLY: u32 = 3;
const FILE_IN_ASSEMBLY: u32 = 4;
const RUNLEVEL: u32 = 5;
const COMPATIBILITY: u32 = 6;

const ERROR_MOD_NOT_FOUND: u32 = 126;
const USE_ACTIVE_ACTCTX: u32 = 4;
const ACTCTX_IS_HMODULE: u32 = 8;
const ACTCTX_IS_ADDRESS: u32 = 0x10;

/// Whether `handle` is a module's handle or, with `inside`, an address in a module.
fn names_a_module(ctx: &Context, handle: u64, inside: bool) -> bool {
    let Ok(h) = u32::try_from(handle) else {
        return false;
    };
    if crate::program::module_of(h).is_some_and(|m| m.base == h) {
        return true;
    }
    if lock().dlls.module_name(h).is_some() {
        return true;
    }
    if h == lock().image_base {
        return true;
    }
    inside && super::vista::module_holding(&ctx.memory, h).is_some()
}

/// Information about an activation context. We create none, so there is only the default one:
/// empty, with no assemblies and so nothing to say by assembly or file.
///
/// With ACTCTX_IS_HMODULE or IS_ADDRESS (and without USE_ACTIVE_ACTCTX) the handle names a
/// module, or an address in one: NULL is ERROR_INVALID_PARAMETER, anything else that names
/// none ERROR_MOD_NOT_FOUND.
///
/// Wine: the recorded rows "QueryActCtxW ..." of both widths. Only the members of a structure
/// are written, not the padding between or after them.
#[win32_derive::dllexport]
pub fn QueryActCtxW(
    ctx: &mut Context,
    dwFlags: u32,
    hActCtx: Uptr,
    pvSubInstance: u32,
    ulInfoClass: u32,
    pvBuffer: u32,
    cbBuffer: Uptr,
    pcbWrittenOrRequired: u32,
) -> bool {
    let _ = pvSubInstance;
    let size_at = pcbWrittenOrRequired;
    if size_at != 0 && !write_ptr(ctx, size_at, 0) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let from_address = dwFlags & (ACTCTX_IS_HMODULE | ACTCTX_IS_ADDRESS) != 0;
    // Without one of those flags the handle must be NULL: we hand out no context handles.
    if dwFlags & USE_ACTIVE_ACTCTX != 0 || !from_address {
        if hActCtx.0 != 0 {
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
    } else if hActCtx.0 == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    } else if !names_a_module(ctx, hActCtx.0, dwFlags & ACTCTX_IS_ADDRESS != 0) {
        set_last_error(ERROR_MOD_NOT_FOUND);
        return false;
    }
    let ptr = ptr_size(ctx);
    // (The size reported, and the members as (offset, length): all of them zero.)
    let (size, members): (u32, &[(u32, u32)]) = match (ulInfoClass, ptr) {
        (BASIC, 8) => (16, &[(0, 12)]),
        (BASIC, _) => (8, &[(0, 8)]),
        (DETAILED, 8) => (64, &[(0, 36), (40, 24)]),
        (DETAILED, _) => (48, &[(0, 48)]),
        (RUNLEVEL, _) => (12, &[(0, 12)]),
        (COMPATIBILITY, _) => (8, &[(0, 4)]),
        (IN_ASSEMBLY | FILE_IN_ASSEMBLY, _) => {
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        _ => {
            set_last_error(ERROR_INVALID_FUNCTION);
            return false;
        }
    };
    if size_at != 0 && !write_ptr(ctx, size_at, u64::from(size)) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if cbBuffer.0 < u64::from(size) {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let zeros = [0u8; 48];
    for &(offset, length) in members {
        let bytes = zeros.get(..length as usize).unwrap_or(&zeros);
        let at = pvBuffer.checked_add(offset).filter(|_| pvBuffer != 0);
        if !at.is_some_and(|at| write_bytes(&mut ctx.memory, at, bytes)) {
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
    }
    true
}

/// The base of the module whose image holds `PcValue` (also stored in *BaseOfImage), NULL for
/// an address in none.
///
/// Wine: the recorded rows "RtlPcToFileHeader ...".
#[win32_derive::dllexport]
pub fn RtlPcToFileHeader(ctx: &mut Context, PcValue: Uptr, BaseOfImage: u32) -> u32 {
    let base = u32::try_from(PcValue.0)
        .ok()
        .and_then(|pc| {
            // (A builtin DLL's handle isn't one of its exports' addresses.)
            super::vista::module_holding(&ctx.memory, pc)
                .or_else(|| lock().dlls.module_name(pc).map(|_| pc))
        })
        .unwrap_or(0);
    if !write_ptr(ctx, BaseOfImage, u64::from(base)) {
        crate::guest::bad_pointer("RtlPcToFileHeader", BaseOfImage);
    }
    base
}
