// provenance-default: wine-informed (behaviour and error codes from Wine's dlls/combase/hglobalstream.c and dlls/coml2/memlockbytes.c; own structure)
//! IStream and ILockBytes over an HGLOBAL: the objects of ole32's CreateStreamOnHGlobal and
//! CreateILockBytesOnHGlobal (the exports are in ole32.rs). The interfaces are a pseudo-DLL of
//! their own, "ole32_stg", so a layout opts in with "dynamic ole32_stg" and no ole32 importer's
//! builtins renumber; without it the creating call is refused (REGDB_E_CLASSNOTREG, logged).
//!
//! An object is the 4-byte block com::new_object makes; its state is kept here by address.
//! Streams cloned from one another share their HGLOBAL (Wine's handle_wrapper).

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    com::{self, com_methods},
    fxhash::FxHashMap as HashMap,
    kernel32,
};

pub const DLL: &str = "ole32_stg";

// IStorage, its IStream and IEnumSTATSTG over a compound file (StgCreateDocfile and the rest).
pub mod storage;
pub use storage::{IEnumSTATSTG, IStorage, StgStream};

pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_OUTOFMEMORY: u32 = 0x8007_000e;
pub const E_FAIL: u32 = 0x8000_4005;
pub const STG_E_INVALIDFUNCTION: u32 = 0x8003_0001;
pub const STG_E_INVALIDPOINTER: u32 = 0x8003_0009;
pub const STG_E_SEEKERROR: u32 = 0x8003_0019;
pub const STG_E_READFAULT: u32 = 0x8003_001e;
pub const STG_E_MEDIUMFULL: u32 = 0x8003_0070;

const IID_IUNKNOWN: [u8; 16] = guid(0x0000_0000, 0, 0);
const IID_ISTREAM: [u8; 16] = guid(0x0000_000c, 0, 0);
const IID_ILOCKBYTES: [u8; 16] = guid(0x0000_000a, 0, 0);
/// IID_ISequentialStream {0c733a30-2a1c-11ce-ade5-00aa0044773d}, as stored.
const IID_ISEQUENTIALSTREAM: [u8; 16] = [
    0x30, 0x3a, 0x73, 0x0c, 0x1c, 0x2a, 0xce, 0x11, 0xad, 0xe5, 0x00, 0xaa, 0x00, 0x44, 0x77, 0x3d,
];

/// An OLE GUID {d1-d2-d3-C000-000000000046} as stored.
const fn guid(d1: u32, d2: u16, d3: u16) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
    ]
}

/// STGTY_STREAM / STGTY_LOCKBYTES (objidl.h).
const STGTY_STREAM: u32 = 2;
const STGTY_LOCKBYTES: u32 = 3;

/// An HGLOBAL and its size as the object sees it (Wine: hglobalstream.c handle_wrapper).
struct Global {
    hglobal: u32,
    size: u32,
    delete_on_release: bool,
    refs: u32,
    /// The handle was a moveable block when wrapped: once GlobalFree forgets it, the caller freed
    /// it under us, and the block is no longer ours to touch (Wine: GlobalLock returns NULL).
    moveable: bool,
}

struct Stream {
    refs: u32,
    global: u32,
    pos: u32,
}

struct LockBytes {
    refs: u32,
    global: u32,
}

#[derive(Default)]
struct State {
    globals: HashMap<u32, Global>,
    next_global: u32,
    streams: HashMap<u32, Stream>,
    lockbytes: HashMap<u32, LockBytes>,
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

/// Write `v` at `addr` when it isn't NULL.
fn put32(ctx: &mut Context, addr: u32, v: u32) {
    if addr != 0 {
        crate::guest::write_user(&mut ctx.memory, addr, &v.to_le_bytes());
    }
}

fn put64(ctx: &mut Context, addr: u32, v: u64) {
    if addr != 0 {
        crate::guest::write_user(&mut ctx.memory, addr, &v.to_le_bytes());
    }
}

fn iid_at(ctx: &Context, riid: u32) -> Option<[u8; 16]> {
    crate::guest::bytes(&ctx.memory, riid, 16).and_then(|b| b.try_into().ok())
}

/// A shared HGLOBAL record for `hglobal`, allocating one when it's NULL (Wine: handle_create,
/// GlobalAlloc(GMEM_MOVEABLE | GMEM_NODISCARD | GMEM_SHARE, 0)); None when that fails.
fn new_global(ctx: &mut Context, hglobal: u32, delete_on_release: bool) -> Option<u32> {
    let hglobal = if hglobal == 0 {
        kernel32::GlobalAlloc(ctx, kernel32::GMEM::MOVEABLE, 0)
    } else {
        hglobal
    };
    if hglobal == 0 {
        return None;
    }
    let size = kernel32::GlobalSize(ctx, hglobal);
    let moveable = kernel32::is_moveable(hglobal);
    Some(state(|s| {
        s.next_global = s.next_global.wrapping_add(1);
        let id = s.next_global;
        s.globals.insert(
            id,
            Global {
                hglobal,
                size,
                delete_on_release,
                refs: 1,
                moveable,
            },
        );
        id
    }))
}

/// Undo new_global after a refused creation: the record goes, and the HGLOBAL too when
/// new_global allocated it (the caller passed NULL), never the caller's own.
fn drop_new_global(ctx: &mut Context, id: u32, callers: u32) {
    let made = state(|s| s.globals.remove(&id)).map(|g| g.hglobal);
    if let (Some(h), 0) = (made, callers) {
        kernel32::GlobalFree(ctx, crate::Ptr::new(h));
    }
}

fn global_info(id: u32) -> Option<(u32, u32)> {
    state(|s| s.globals.get(&id).map(|g| (g.hglobal, g.size)))
}

/// The HGLOBAL, unless the caller freed it (a moveable handle GlobalFree has forgotten): where
/// Wine's GlobalLock of the stale handle returns NULL.
fn live_hglobal(id: u32) -> Option<u32> {
    let (h, moveable) = state(|s| s.globals.get(&id).map(|g| (g.hglobal, g.moveable)))?;
    (!moveable || kernel32::is_moveable(h)).then_some(h)
}

/// Drop a reference to the HGLOBAL record; the last frees the HGLOBAL when asked to.
fn release_global(ctx: &mut Context, id: u32) {
    let free = state(|s| {
        let g = s.globals.get_mut(&id)?;
        g.refs = g.refs.saturating_sub(1);
        if g.refs > 0 {
            return None;
        }
        let g = s.globals.remove(&id)?;
        g.delete_on_release.then_some(g.hglobal)
    });
    if let Some(h) = free {
        kernel32::GlobalFree(ctx, crate::Ptr::new(h));
    }
}

/// Resize the HGLOBAL (GlobalReAlloc(.., GMEM_MOVEABLE)); false when that fails.
fn resize_global(ctx: &mut Context, id: u32, size: u32) -> bool {
    let Some((h, old)) = global_info(id) else {
        return false;
    };
    if old == size {
        return true;
    }
    if live_hglobal(id).is_none() {
        return false;
    }
    let nh = kernel32::GlobalReAlloc(ctx, h, size, kernel32::GMEM::MOVEABLE);
    if nh == 0 {
        return false;
    }
    state(|s| {
        if let Some(g) = s.globals.get_mut(&id) {
            g.hglobal = nh;
            g.size = size;
        }
    });
    true
}

/// Copy `len` bytes at `off` of the HGLOBAL to guest `dst`; false (nothing copied) when the
/// caller freed the HGLOBAL.
fn read_global(ctx: &mut Context, id: u32, off: u32, dst: u32, len: u32) -> bool {
    let Some(h) = live_hglobal(id) else {
        return false;
    };
    let p = kernel32::GlobalLock(ctx, h);
    if len > 0 {
        crate::guest::copy(&mut ctx.memory, dst, p.wrapping_add(off), len as usize);
    }
    kernel32::GlobalUnlock(ctx, h);
    true
}

/// Copy `len` bytes of guest `src` to `off` of the HGLOBAL; false (nothing copied) when the
/// caller freed the HGLOBAL.
fn write_global(ctx: &mut Context, id: u32, off: u32, src: u32, len: u32) -> bool {
    let Some(h) = live_hglobal(id) else {
        return false;
    };
    let p = kernel32::GlobalLock(ctx, h);
    if len > 0 {
        crate::guest::copy(&mut ctx.memory, p.wrapping_add(off), src, len as usize);
    }
    kernel32::GlobalUnlock(ctx, h);
    true
}

/// A STATSTG's size and where its fields are in the running program's layout (objidl.h):
/// pwcsName at 0 is a pointer, so what follows it is 8 bytes further on in a 64-bit program,
/// which has 80 bytes (a 32-bit one 72).
pub(crate) struct Statstg {
    pub size: u32,
    pub kind: u32,
    pub cb_size: u32,
    pub mode: u32,
    pub clsid: u32,
    pub state_bits: u32,
}

pub(crate) fn statstg(ctx: &Context) -> Statstg {
    if ctx.cpu.long_mode() {
        Statstg {
            size: 80,
            kind: 8,
            cb_size: 16,
            mode: 48,
            clsid: 56,
            state_bits: 72,
        }
    } else {
        Statstg {
            size: 72,
            kind: 4,
            cb_size: 8,
            mode: 40,
            clsid: 48,
            state_bits: 64,
        }
    }
}

/// Zero the STATSTG at `p`.
fn clear_statstg(ctx: &mut Context, p: u32) {
    let zeros = [0u8; 80];
    if let Some(zeros) = zeros.get(..statstg(ctx).size as usize) {
        crate::guest::write_user(&mut ctx.memory, p, zeros);
    }
}

/// Zero a STATSTG and fill its type and size (Wine: stream_Stat, HGLOBALLockBytesImpl_Stat).
fn write_statstg(ctx: &mut Context, p: u32, ty: u32, size: u32) {
    clear_statstg(ctx, p);
    let at = statstg(ctx);
    put32(ctx, p.wrapping_add(at.kind), ty);
    put64(ctx, p.wrapping_add(at.cb_size), size as u64);
}

// ---- the creating calls (ole32's exports call these) ----

/// A new stream object on the record `global`, at position `pos`.
fn new_stream(ctx: &mut Context, global: u32, pos: u32) -> Result<u32, u32> {
    let obj = com::try_new_object_ptr(
        ctx,
        DLL,
        std::ptr::addr_of_mut!(IStream::VTABLE),
        IStream::EXPORTS,
    )?;
    state(|s| {
        s.streams.insert(
            obj,
            Stream {
                refs: 1,
                global,
                pos,
            },
        )
    });
    Ok(obj)
}

// Wine: dlls/combase/hglobalstream.c CreateStreamOnHGlobal (NULL out E_INVALIDARG; a NULL
// hGlobal is allocated moveable and empty; the size is GlobalSize's)
pub fn create_stream_on_hglobal(ctx: &mut Context, hglobal: u32, delete: bool, ppstm: u32) -> u32 {
    if ppstm == 0 {
        return E_INVALIDARG;
    }
    let Some(global) = new_global(ctx, hglobal, delete) else {
        return E_OUTOFMEMORY;
    };
    match new_stream(ctx, global, 0) {
        Ok(obj) => {
            put32(ctx, ppstm, obj);
            0
        }
        Err(hr) => {
            drop_new_global(ctx, global, hglobal);
            put32(ctx, ppstm, 0);
            hr
        }
    }
}

// Wine: dlls/combase/hglobalstream.c GetHGlobalFromStream (NULL arguments E_INVALIDARG; a stream
// that isn't an HGLOBAL one: *phglobal = 0, E_INVALIDARG)
pub fn get_hglobal_from_stream(_ctx: &mut Context, pstm: u32, phglobal: u32) -> Result<u32, u32> {
    if pstm == 0 || phglobal == 0 {
        return Err(E_INVALIDARG);
    }
    state(|s| {
        s.streams
            .get(&pstm)
            .and_then(|st| s.globals.get(&st.global))
            .map(|g| g.hglobal)
    })
    .ok_or(E_INVALIDARG)
}

// Wine: dlls/coml2/memlockbytes.c CreateILockBytesOnHGlobal (a NULL global is allocated
// GMEM_MOVEABLE | GMEM_NODISCARD, empty; the size is GlobalSize's). Wine doesn't check the out
// pointer (it would fault on NULL): E_INVALIDARG here.
pub fn create_ilockbytes_on_hglobal(
    ctx: &mut Context,
    hglobal: u32,
    delete: bool,
    pplkbyt: u32,
) -> u32 {
    if pplkbyt == 0 {
        return E_INVALIDARG;
    }
    let Some(global) = new_global(ctx, hglobal, delete) else {
        return E_OUTOFMEMORY;
    };
    match com::try_new_object_ptr(
        ctx,
        DLL,
        std::ptr::addr_of_mut!(ILockBytes::VTABLE),
        ILockBytes::EXPORTS,
    ) {
        Ok(obj) => {
            state(|s| s.lockbytes.insert(obj, LockBytes { refs: 1, global }));
            put32(ctx, pplkbyt, obj);
            0
        }
        Err(hr) => {
            drop_new_global(ctx, global, hglobal);
            put32(ctx, pplkbyt, 0);
            hr
        }
    }
}

/// The HGLOBAL of one of our ILockBytes, None for any other object.
pub fn hglobal_of_lockbytes(obj: u32) -> Option<u32> {
    state(|s| {
        s.lockbytes
            .get(&obj)
            .and_then(|l| s.globals.get(&l.global))
            .map(|g| g.hglobal)
    })
}

/// IStream::Write on any stream: ours directly, a program's through its vtable (slot 4).
pub fn stream_write(ctx: &mut Context, stm: u32, pv: u32, cb: u32, pcb: u32) -> u32 {
    if state(|s| s.streams.contains_key(&stm)) {
        IStream::Write(ctx, stm, pv, cb, pcb)
    } else if storage::is_stream(stm) {
        StgStream::Write(ctx, stm, pv, cb, pcb)
    } else {
        crate::ole32::guest_method(ctx, stm, 4, &[pv, cb, pcb]).unwrap_or(E_FAIL)
    }
}

/// IStream::Read on any stream (slot 3).
pub fn stream_read(ctx: &mut Context, stm: u32, pv: u32, cb: u32, pcb: u32) -> u32 {
    if state(|s| s.streams.contains_key(&stm)) {
        IStream::Read(ctx, stm, pv, cb, pcb)
    } else if storage::is_stream(stm) {
        StgStream::Read(ctx, stm, pv, cb, pcb)
    } else {
        crate::ole32::guest_method(ctx, stm, 3, &[pv, cb, pcb]).unwrap_or(E_FAIL)
    }
}

pub mod IStream {
    use super::*;

    com_methods!(
        "IStream",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Read",
            "Write",
            "Seek",
            "SetSize",
            "CopyTo",
            "Commit",
            "Revert",
            "LockRegion",
            "UnlockRegion",
            "Stat",
            "Clone"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    fn get(this: u32) -> Option<(u32, u32)> {
        state(|s| s.streams.get(&this).map(|st| (st.global, st.pos)))
    }

    fn set_pos(this: u32, pos: u32) {
        state(|s| {
            if let Some(st) = s.streams.get_mut(&this) {
                st.pos = pos;
            }
        })
    }

    // Wine: dlls/combase/hglobalstream.c stream_QueryInterface (NULL out E_INVALIDARG; IUnknown,
    // ISequentialStream, IStream)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_INVALIDARG;
        }
        match iid_at(ctx, riid) {
            Some(i) if i == IID_IUNKNOWN || i == IID_ISTREAM || i == IID_ISEQUENTIALSTREAM => {
                AddRef(ctx, this);
                put32(ctx, ppv, this);
                0
            }
            _ => {
                put32(ctx, ppv, 0);
                E_NOINTERFACE
            }
        }
    }

    // Wine: dlls/combase/hglobalstream.c stream_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            s.streams.get_mut(&this).map_or(0, |st| {
                st.refs = st.refs.saturating_add(1);
                st.refs
            })
        })
    }

    // Wine: dlls/combase/hglobalstream.c stream_Release (the last reference releases the HGLOBAL
    // record, which frees the HGLOBAL when asked to)
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = state(|s| {
            let Some(st) = s.streams.get_mut(&this) else {
                return (0, None);
            };
            st.refs = st.refs.saturating_sub(1);
            if st.refs > 0 {
                return (st.refs, None);
            }
            (0, s.streams.remove(&this).map(|st| st.global))
        });
        if let Some(g) = gone {
            release_global(ctx, g);
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        refs
    }

    // Wine: dlls/combase/hglobalstream.c stream_Read (what's left from the position, up to cb;
    // S_OK even when short)
    #[win32_derive::dllexport]
    pub fn Read(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbRead: u32) -> u32 {
        let Some((g, pos)) = get(this) else {
            return E_INVALIDARG;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        let len = size.saturating_sub(pos).min(cb);
        // A freed HGLOBAL: S_OK, nothing read (Wine: GlobalLock NULL).
        let len = if read_global(ctx, g, pos, pv, len) {
            len
        } else {
            0
        };
        set_pos(this, pos.wrapping_add(len));
        put32(ctx, pcbRead, len);
        0
    }

    // Wine: dlls/combase/hglobalstream.c stream_Write (grows the HGLOBAL past the end; a failed
    // grow is its error)
    #[win32_derive::dllexport]
    pub fn Write(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbWritten: u32) -> u32 {
        let Some((g, pos)) = get(this) else {
            return E_INVALIDARG;
        };
        if cb == 0 {
            put32(ctx, pcbWritten, 0);
            return 0;
        }
        put32(ctx, pcbWritten, 0);
        // An end past 4 GB can't be grown to (Wine's 32-bit sum wraps and writes below the
        // block; GlobalReAlloc of that size fails on Windows): E_OUTOFMEMORY, nothing written.
        let Some(end) = pos.checked_add(cb) else {
            return E_OUTOFMEMORY;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        if end > size && !resize_global(ctx, g, end) {
            return E_OUTOFMEMORY;
        }
        // A freed HGLOBAL that needed no growth: S_OK, nothing written (Wine: GlobalLock NULL).
        if !write_global(ctx, g, pos, pv, cb) {
            return 0;
        }
        set_pos(this, end);
        put32(ctx, pcbWritten, cb);
        0
    }

    // Wine: dlls/combase/hglobalstream.c stream_Seek (32-bit positions; an unknown origin, or a
    // backward move past the start, STG_E_SEEKERROR with the position unchanged, written out
    // either way)
    #[win32_derive::dllexport]
    pub fn Seek(
        ctx: &mut Context,
        this: u32,
        dlibMove: u64,
        dwOrigin: u32,
        plibNewPosition: u32,
    ) -> u32 {
        let Some((g, pos)) = get(this) else {
            return E_INVALIDARG;
        };
        let base = match dwOrigin {
            0 => Some(0),
            1 => Some(pos),
            2 => Some(global_info(g).map_or(0, |i| i.1)),
            _ => None,
        };
        // A global memory stream's positions are 32 bits: the high part is ignored.
        let move_lo = dlibMove as u32;
        let mut hr = STG_E_SEEKERROR;
        if let Some(base) = base {
            let new = base.wrapping_add(move_lo);
            if !(move_lo >= 0x8000_0000 && new >= move_lo) {
                set_pos(this, new);
                hr = 0;
            }
        }
        let now = get(this).map_or(0, |v| v.1);
        put64(ctx, plibNewPosition, now as u64);
        hr
    }

    // Wine: dlls/combase/hglobalstream.c stream_SetSize (GlobalReAlloc; failure E_OUTOFMEMORY;
    // the high part is ignored)
    #[win32_derive::dllexport]
    pub fn SetSize(ctx: &mut Context, this: u32, libNewSize: u64) -> u32 {
        let Some((g, _)) = get(this) else {
            return E_INVALIDARG;
        };
        if resize_global(ctx, g, libNewSize as u32) {
            0
        } else {
            E_OUTOFMEMORY
        }
    }

    // Wine: dlls/combase/hglobalstream.c stream_CopyTo (NULL destination STG_E_INVALIDPOINTER;
    // reads from this stream and writes to the destination through its IStream::Write)
    #[win32_derive::dllexport]
    pub fn CopyTo(
        ctx: &mut Context,
        this: u32,
        pstm: u32,
        cb: u64,
        pcbRead: u32,
        pcbWritten: u32,
    ) -> u32 {
        if pstm == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let Some((g, pos)) = get(this) else {
            return E_INVALIDARG;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        let want = u32::try_from(cb).unwrap_or(u32::MAX);
        let mut len = size.saturating_sub(pos).min(want);
        let mut hr = 0;
        let mut written = 0u32;
        if len > 0 {
            // The bytes go through a scratch block, so the destination may be any IStream (one
            // of ours sharing this HGLOBAL included).
            let tmp = kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, len);
            let Some(tmp) = tmp else {
                return E_OUTOFMEMORY;
            };
            if read_global(ctx, g, pos, tmp, len) {
                set_pos(this, pos.wrapping_add(len));
                let pw = kernel32::lock().process_heap.alloc(&mut ctx.memory, 4);
                hr = stream_write(ctx, pstm, tmp, len, pw);
                if hr & 0x8000_0000 == 0 {
                    written = ctx.memory.read::<u32>(pw);
                }
                kernel32::lock().process_heap.free(&mut ctx.memory, pw);
            } else {
                // A freed HGLOBAL reads nothing (Wine: its Read loop ends at once).
                len = 0;
            }
            kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
        }
        put64(ctx, pcbRead, len as u64);
        put64(ctx, pcbWritten, written as u64);
        hr
    }

    // Wine: dlls/combase/hglobalstream.c stream_Commit (direct: nothing to do)
    #[win32_derive::dllexport]
    pub fn Commit(_ctx: &mut Context, _this: u32, _grfCommitFlags: u32) -> u32 {
        0
    }

    // Wine: dlls/combase/hglobalstream.c stream_Revert (direct: nothing to do)
    #[win32_derive::dllexport]
    pub fn Revert(_ctx: &mut Context, _this: u32) -> u32 {
        0
    }

    // Wine: dlls/combase/hglobalstream.c stream_LockRegion (STG_E_INVALIDFUNCTION, as Windows)
    #[win32_derive::dllexport]
    pub fn LockRegion(
        _ctx: &mut Context,
        _this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        STG_E_INVALIDFUNCTION
    }

    // Wine: dlls/combase/hglobalstream.c stream_UnlockRegion (S_OK)
    #[win32_derive::dllexport]
    pub fn UnlockRegion(
        _ctx: &mut Context,
        _this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        0
    }

    // Wine: dlls/combase/hglobalstream.c stream_Stat (zeroed, STGTY_STREAM, the size)
    #[win32_derive::dllexport]
    pub fn Stat(ctx: &mut Context, this: u32, pstatstg: u32, _grfStatFlag: u32) -> u32 {
        let Some((g, _)) = get(this) else {
            return E_INVALIDARG;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        write_statstg(ctx, pstatstg, STGTY_STREAM, size);
        0
    }

    // Wine: dlls/combase/hglobalstream.c stream_Clone (shares the HGLOBAL, same position)
    #[win32_derive::dllexport]
    pub fn Clone(ctx: &mut Context, this: u32, ppstm: u32) -> u32 {
        put32(ctx, ppstm, 0);
        let Some((g, pos)) = get(this) else {
            return E_INVALIDARG;
        };
        match new_stream(ctx, g, pos) {
            Ok(obj) => {
                state(|s| {
                    if let Some(gl) = s.globals.get_mut(&g) {
                        gl.refs = gl.refs.saturating_add(1);
                    }
                });
                put32(ctx, ppstm, obj);
                0
            }
            Err(_) => E_OUTOFMEMORY,
        }
    }
}

pub mod ILockBytes {
    use super::*;

    com_methods!(
        "ILockBytes",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "ReadAt",
            "WriteAt",
            "Flush",
            "SetSize",
            "LockRegion",
            "UnlockRegion",
            "Stat"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    fn global(this: u32) -> Option<u32> {
        state(|s| s.lockbytes.get(&this).map(|l| l.global))
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_QueryInterface (NULL out E_INVALIDARG;
    // IUnknown, ILockBytes)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_INVALIDARG;
        }
        match iid_at(ctx, riid) {
            Some(i) if i == IID_IUNKNOWN || i == IID_ILOCKBYTES => {
                AddRef(ctx, this);
                put32(ctx, ppv, this);
                0
            }
            _ => {
                put32(ctx, ppv, 0);
                E_NOINTERFACE
            }
        }
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            s.lockbytes.get_mut(&this).map_or(0, |l| {
                l.refs = l.refs.saturating_add(1);
                l.refs
            })
        })
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_Release (the last frees the HGLOBAL
    // when asked to)
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = state(|s| {
            let Some(l) = s.lockbytes.get_mut(&this) else {
                return (0, None);
            };
            l.refs = l.refs.saturating_sub(1);
            if l.refs > 0 {
                return (l.refs, None);
            }
            (0, s.lockbytes.remove(&this).map(|l| l.global))
        });
        if let Some(g) = gone {
            release_global(ctx, g);
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        refs
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_ReadAt (an offset past the end E_FAIL;
    // a short read STG_E_READFAULT with the count read)
    #[win32_derive::dllexport]
    pub fn ReadAt(
        ctx: &mut Context,
        this: u32,
        ulOffset: u64,
        pv: u32,
        cb: u32,
        pcbRead: u32,
    ) -> u32 {
        // Offsets in global memory are 32 bits: the high part is ignored.
        let off_lo = ulOffset as u32;
        let Some(g) = global(this) else {
            return E_INVALIDARG;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        if off_lo > size {
            return E_FAIL;
        }
        let len = size.saturating_sub(off_lo).min(cb);
        let len = if read_global(ctx, g, off_lo, pv, len) {
            len
        } else {
            0
        };
        put32(ctx, pcbRead, len);
        if len == cb { 0 } else { STG_E_READFAULT }
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_WriteAt (grows past the end; a failed
    // grow STG_E_MEDIUMFULL)
    #[win32_derive::dllexport]
    pub fn WriteAt(
        ctx: &mut Context,
        this: u32,
        ulOffset: u64,
        pv: u32,
        cb: u32,
        pcbWritten: u32,
    ) -> u32 {
        let off_lo = ulOffset as u32;
        let Some(g) = global(this) else {
            return E_INVALIDARG;
        };
        if cb == 0 {
            return 0;
        }
        // An end past 4 GB can't be grown to: STG_E_MEDIUMFULL, nothing written (as a failed
        // grow; Wine's 32-bit sum wraps).
        let Some(end) = off_lo.checked_add(cb) else {
            return STG_E_MEDIUMFULL;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        if end > size && !resize_global(ctx, g, end) {
            return STG_E_MEDIUMFULL;
        }
        if !write_global(ctx, g, off_lo, pv, cb) {
            return STG_E_MEDIUMFULL;
        }
        put32(ctx, pcbWritten, cb);
        0
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_Flush (S_OK)
    #[win32_derive::dllexport]
    pub fn Flush(_ctx: &mut Context, _this: u32) -> u32 {
        0
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_SetSize (a high part
    // STG_E_INVALIDFUNCTION; a failed GlobalReAlloc STG_E_MEDIUMFULL)
    #[win32_derive::dllexport]
    pub fn SetSize(ctx: &mut Context, this: u32, cb: u64) -> u32 {
        let Some(g) = global(this) else {
            return E_INVALIDARG;
        };
        let Ok(size_lo) = u32::try_from(cb) else {
            return STG_E_INVALIDFUNCTION;
        };
        if resize_global(ctx, g, size_lo) {
            0
        } else {
            STG_E_MEDIUMFULL
        }
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_LockRegion (STG_E_INVALIDFUNCTION)
    #[win32_derive::dllexport]
    pub fn LockRegion(
        _ctx: &mut Context,
        _this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        STG_E_INVALIDFUNCTION
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_UnlockRegion (STG_E_INVALIDFUNCTION)
    #[win32_derive::dllexport]
    pub fn UnlockRegion(
        _ctx: &mut Context,
        _this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        STG_E_INVALIDFUNCTION
    }

    // Wine: dlls/coml2/memlockbytes.c HGLOBALLockBytesImpl_Stat (zeroed, STGTY_LOCKBYTES, size)
    #[win32_derive::dllexport]
    pub fn Stat(ctx: &mut Context, this: u32, pstatstg: u32, _grfStatFlag: u32) -> u32 {
        let Some(g) = global(this) else {
            return E_INVALIDARG;
        };
        let size = global_info(g).map_or(0, |i| i.1);
        write_statstg(ctx, pstatstg, STGTY_LOCKBYTES, size);
        0
    }
}

#[cfg(test)]
#[path = "ole32_stg_tests.rs"]
mod tests;
