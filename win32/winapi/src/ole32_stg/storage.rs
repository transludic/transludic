// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// stg_open_storage_ex follows Wine's dlls/ole32/storage32.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/ole32/storage32.c:
//   Copyright 1999 Francis Beaudet
//   Copyright 1999 Sylvain St-Germain
//   Copyright 1999 Thuy Nguyen
//   Copyright 2005 Mike McCormack
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (behaviour and error codes from Wine's dlls/ole32/storage32.c and dlls/ole32/stg_stream.c; own structure; the file format is ole32_cfb.rs, written from [MS-CFB])
//! Structured storage: the IStorage, IStream and IEnumSTATSTG objects of StgCreateDocfile,
//! StgOpenStorage and their ILockBytes forms (the exports are in ole32.rs), over the compound
//! file codec in ole32_cfb.rs. Part of the opt-in pseudo-DLL ole32_stg (see the parent module):
//! without "dynamic ole32_stg" the creating calls are refused (REGDB_E_CLASSNOTREG, faked!).
//!
//! A docfile is read whole when it's opened and kept as a tree (one `Doc`, shared by the root
//! storage and everything opened under it). It's written whole: when the file is created, on
//! Commit, and on the root's last Release in direct mode. Transacted mode (MFC's COleDocument
//! uses it) writes only on the root's Commit; the root's Revert re-reads the backing, and the
//! objects opened under it become reverted (STG_E_REVERTED), as in Wine.
//!
//! Where this does less than Wine (direct mode isn't written per call, share modes aren't
//! enforced, a transacted substorage isn't isolated from its parent) it says so through faked!.

#![allow(non_snake_case)]

use runtime::Context;

use super::{
    E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_OUTOFMEMORY, IID_ISEQUENTIALSTREAM, IID_ISTREAM,
    IID_IUNKNOWN, STG_E_INVALIDFUNCTION, STG_E_INVALIDPOINTER, STG_E_MEDIUMFULL, guid, iid_at,
    put32, put64,
};
use crate::{
    Ptr,
    com::{self, com_methods},
    fxhash::FxHashMap as HashMap,
    kernel32,
    ole32::Arg,
    ole32_cfb::{self as cfb, Compound, Entry, Kind},
};

pub const S_FALSE: u32 = 1;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const STG_E_FILENOTFOUND: u32 = 0x8003_0002;
pub const STG_E_PATHNOTFOUND: u32 = 0x8003_0003;
pub const STG_E_ACCESSDENIED: u32 = 0x8003_0005;
pub const STG_E_INSUFFICIENTMEMORY: u32 = 0x8003_0008;
pub const STG_E_WRITEFAULT: u32 = 0x8003_001d;
pub const STG_E_SHAREVIOLATION: u32 = 0x8003_0020;
pub const STG_E_FILEALREADYEXISTS: u32 = 0x8003_0050;
pub const STG_E_INVALIDPARAMETER: u32 = 0x8003_0057;
pub const STG_E_INVALIDHEADER: u32 = 0x8003_00fb;
pub const STG_E_INVALIDNAME: u32 = 0x8003_00fc;
pub const STG_E_INVALIDFLAG: u32 = 0x8003_00ff;
pub const STG_E_REVERTED: u32 = 0x8003_0102;
pub const STG_E_DOCFILECORRUPT: u32 = 0x8003_0109;

const IID_ISTORAGE: [u8; 16] = guid(0x0000_000b, 0, 0);
const IID_IENUMSTATSTG: [u8; 16] = guid(0x0000_000d, 0, 0);

// STGM (objbase.h)
pub const STGM_READ: u32 = 0;
pub const STGM_WRITE: u32 = 1;
pub const STGM_READWRITE: u32 = 2;
pub const STGM_SHARE_DENY_NONE: u32 = 0x40;
pub const STGM_SHARE_DENY_READ: u32 = 0x30;
pub const STGM_SHARE_DENY_WRITE: u32 = 0x20;
pub const STGM_SHARE_EXCLUSIVE: u32 = 0x10;
pub const STGM_PRIORITY: u32 = 0x4_0000;
pub const STGM_CREATE: u32 = 0x1000;
pub const STGM_CONVERT: u32 = 0x2_0000;
pub const STGM_FAILIFTHERE: u32 = 0;
pub const STGM_TRANSACTED: u32 = 0x1_0000;
pub const STGM_NOSCRATCH: u32 = 0x10_0000;
pub const STGM_NOSNAPSHOT: u32 = 0x20_0000;
pub const STGM_DIRECT_SWMR: u32 = 0x40_0000;
pub const STGM_DELETEONRELEASE: u32 = 0x400_0000;
pub const STGM_SIMPLE: u32 = 0x800_0000;

const fn access(m: u32) -> u32 {
    m & 0xf
}
const fn share(m: u32) -> u32 {
    m & 0xf0
}
const fn create(m: u32) -> u32 {
    m & 0xf000
}

const STGTY_STORAGE: u32 = 1;
const STGTY_STREAM: u32 = 2;
const STATFLAG_NONAME: u32 = 1;
const STGMOVE_COPY: u32 = 1;

/// The largest stream or file kept in memory; past it a write is STG_E_MEDIUMFULL.
const MAX_SIZE: u64 = 0x1000_0000;

// Wine: dlls/ole32/storage32.c validateSTGM (unknown flags, access, share (0 only when
// transacted), create; TRANSACTED+SIMPLE, CREATE+CONVERT, NOSCRATCH without TRANSACTED, and
// NOSNAPSHOT outside transacted non-EXCLUSIVE/DENY_WRITE fail)
pub fn valid_stgm(m: u32) -> bool {
    const KNOWN: u32 = 0xf0ff
        | STGM_TRANSACTED
        | STGM_CONVERT
        | STGM_PRIORITY
        | STGM_NOSCRATCH
        | STGM_NOSNAPSHOT
        | STGM_DIRECT_SWMR
        | STGM_DELETEONRELEASE
        | STGM_SIMPLE;
    if m & !KNOWN != 0 {
        return false;
    }
    if !matches!(access(m), STGM_READ | STGM_WRITE | STGM_READWRITE) {
        return false;
    }
    match share(m) {
        STGM_SHARE_DENY_NONE
        | STGM_SHARE_DENY_READ
        | STGM_SHARE_DENY_WRITE
        | STGM_SHARE_EXCLUSIVE => {}
        0 if m & STGM_TRANSACTED != 0 => {}
        _ => return false,
    }
    if !matches!(create(m), STGM_CREATE | STGM_FAILIFTHERE) {
        return false;
    }
    if m & STGM_TRANSACTED != 0 && m & STGM_SIMPLE != 0 {
        return false;
    }
    if create(m) == STGM_CREATE && m & STGM_CONVERT != 0 {
        return false;
    }
    if m & STGM_NOSCRATCH != 0 && m & STGM_TRANSACTED == 0 {
        return false;
    }
    if m & STGM_NOSNAPSHOT != 0
        && (m & STGM_TRANSACTED == 0
            || share(m) == STGM_SHARE_EXCLUSIVE
            || share(m) == STGM_SHARE_DENY_WRITE)
    {
        return false;
    }
    true
}

// ---- state ----

enum Backing {
    /// A kernel32 file handle; the name as the caller gave it (the root's Stat name), and
    /// whether to delete the file on the root's release (STGM_DELETEONRELEASE).
    File {
        handle: u32,
        name: Vec<u16>,
        delete: bool,
    },
    /// An ILockBytes (ours or a program's), AddRef'd while the docfile is open.
    Lock(u32),
}

struct Doc {
    backing: Backing,
    cfb: Compound,
    transacted: bool,
    dirty: bool,
    /// Bumped by the root's Revert: objects of an older generation are reverted.
    generation: u32,
}

#[derive(Clone, Copy)]
struct Stg {
    doc: u32,
    generation: u32,
    entry: usize,
    mode: u32,
    root: bool,
    refs: u32,
}

#[derive(Clone, Copy)]
struct Stm {
    doc: u32,
    generation: u32,
    entry: usize,
    mode: u32,
    pos: u64,
    refs: u32,
}

#[derive(Clone, Copy)]
struct Enm {
    doc: u32,
    generation: u32,
    entry: usize,
    pos: usize,
    refs: u32,
}

#[derive(Default)]
struct State {
    docs: HashMap<u32, Doc>,
    next_doc: u32,
    stgs: HashMap<u32, Stg>,
    stms: HashMap<u32, Stm>,
    enms: HashMap<u32, Enm>,
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

/// Never held across a kernel32 call or a program's method: those may come back here.
fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

impl State {
    /// The docfile of an object of generation `generation`, None when it's been reverted or closed.
    fn doc(&mut self, doc: u32, generation: u32) -> Option<&mut Doc> {
        self.docs
            .get_mut(&doc)
            .filter(|d| d.generation == generation)
    }
}

pub fn is_storage(obj: u32) -> bool {
    state(|s| s.stgs.contains_key(&obj))
}

pub fn is_stream(obj: u32) -> bool {
    state(|s| s.stms.contains_key(&obj))
}

// ---- guest helpers ----

fn get32(ctx: &Context, addr: u32) -> Option<u32> {
    crate::guest::bytes(&ctx.memory, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn get64(ctx: &Context, addr: u32) -> Option<u64> {
    crate::guest::bytes(&ctx.memory, addr, 8)
        .and_then(|b| <[u8; 8]>::try_from(b).ok())
        .map(u64::from_le_bytes)
}

/// A NUL-terminated UTF-16 string (at most 1024 units; None when unreadable or longer).
fn wstr(ctx: &Context, p: u32) -> Option<Vec<u16>> {
    let mut v = Vec::new();
    for i in 0..1024u32 {
        let b = crate::guest::bytes(&ctx.memory, p.checked_add(i.checked_mul(2)?)?, 2)?;
        let c = u16::from_le_bytes(<[u8; 2]>::try_from(b).ok()?);
        if c == 0 {
            return Some(v);
        }
        v.push(c);
    }
    None
}

/// A guest scratch block of `len` bytes holding `data` (or zeroed), freed with `free`.
fn alloc(ctx: &mut Context, len: usize, data: Option<&[u8]>) -> Option<u32> {
    let n = u32::try_from(len.max(1)).ok()?;
    let p = kernel32::lock().process_heap.alloc(&mut ctx.memory, n);
    if p == 0 {
        return None;
    }
    if let Some(d) = data {
        crate::guest::write_bytes(&mut ctx.memory, p, d);
    }
    Some(p)
}

fn free(ctx: &mut Context, p: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, p);
}

/// A copy of `name` in CoTaskMem (NUL-terminated), 0 when that fails.
fn task_wstr(ctx: &mut Context, name: &[u16]) -> u32 {
    let bytes: Vec<u8> = name
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|c| c.to_le_bytes())
        .collect();
    let Ok(n) = u32::try_from(bytes.len()) else {
        return 0;
    };
    let p = crate::ole32::CoTaskMemAlloc(ctx, n);
    if p != 0 {
        crate::guest::write_bytes(&mut ctx.memory, p, &bytes);
    }
    p
}

// Wine: dlls/ole32/storage32.c StorageUtl_CopyDirEntryToSTATSTG (the name in CoTaskMem unless
// STATFLAG_NONAME or empty; root and storage STGTY_STORAGE; times, grfMode and state bits 0)
fn write_statstg(ctx: &mut Context, p: u32, e: &Entry, name: Option<&[u16]>, flag: u32) {
    super::clear_statstg(ctx, p);
    let at = super::statstg(ctx);
    let name = name.unwrap_or(&e.name);
    let pname = if flag & STATFLAG_NONAME != 0 || name.is_empty() {
        0
    } else {
        task_wstr(ctx, name)
    };
    put32(ctx, p, pname);
    let ty = if e.kind == Kind::Stream {
        STGTY_STREAM
    } else {
        STGTY_STORAGE
    };
    put32(ctx, p.wrapping_add(at.kind), ty);
    put64(ctx, p.wrapping_add(at.cb_size), e.data.len() as u64);
    crate::guest::write_user(&mut ctx.memory, p.wrapping_add(at.clsid), &e.clsid);
}

// ---- the backing ----

/// ILockBytes methods: ours directly, a program's through its vtable (ReadAt 3, WriteAt 4,
/// SetSize 6, Stat 9).
fn lb_call(ctx: &mut Context, lb: u32, slot: u32, a: &[Arg]) -> u32 {
    let ours = super::state(|s| s.lockbytes.contains_key(&lb));
    if ours {
        let arg = |i: usize| a.get(i).copied().unwrap_or(Arg::Word(0));
        let word = |i: usize| arg(i).word();
        use super::ILockBytes as L;
        match slot {
            1 => L::AddRef(ctx, lb),
            2 => L::Release(ctx, lb),
            3 => L::ReadAt(ctx, lb, arg(0).quad(), word(1), word(2), word(3)),
            4 => L::WriteAt(ctx, lb, arg(0).quad(), word(1), word(2), word(3)),
            5 => L::Flush(ctx, lb),
            6 => L::SetSize(ctx, lb, arg(0).quad()),
            9 => L::Stat(ctx, lb, word(0), word(1)),
            _ => E_NOTIMPL,
        }
    } else {
        crate::ole32::guest_method_args(ctx, lb, slot, a).unwrap_or(E_FAIL)
    }
}

/// The ILockBytes' size (Stat's cbSize).
fn lb_size(ctx: &mut Context, lb: u32) -> Result<u64, u32> {
    let super::Statstg {
        cb_size, size: len, ..
    } = super::statstg(ctx);
    let p = alloc(ctx, len as usize, None).ok_or(STG_E_INSUFFICIENTMEMORY)?;
    let hr = lb_call(ctx, lb, 9, &[Arg::Word(p), Arg::Word(STATFLAG_NONAME)]);
    let size = get64(ctx, p.wrapping_add(cb_size)).unwrap_or(0);
    free(ctx, p);
    if hr & 0x8000_0000 != 0 {
        return Err(hr);
    }
    Ok(size)
}

/// Up to `len` bytes at offset 0 of an ILockBytes (fewer when it's shorter).
fn lb_read(ctx: &mut Context, lb: u32, len: u64) -> Result<Vec<u8>, u32> {
    if len > MAX_SIZE {
        return Err(STG_E_INSUFFICIENTMEMORY);
    }
    let n = len as usize;
    let p = alloc(ctx, n.saturating_add(4), None).ok_or(STG_E_INSUFFICIENTMEMORY)?;
    let pcb = p.wrapping_add(n as u32);
    put32(ctx, pcb, 0);
    let args = [
        Arg::Quad(0),
        Arg::Word(p),
        Arg::Word(n as u32),
        Arg::Word(pcb),
    ];
    let hr = lb_call(ctx, lb, 3, &args);
    let got = get32(ctx, pcb).unwrap_or(0).min(n as u32) as usize;
    let data = crate::guest::bytes(&ctx.memory, p, got)
        .map(|b| b.to_vec())
        .unwrap_or_default();
    free(ctx, p);
    // A short read is STG_E_READFAULT from ours; what was read still counts.
    if hr & 0x8000_0000 != 0 && got == 0 && n != 0 {
        return Err(hr);
    }
    Ok(data)
}

/// An ILockBytes docfile's bytes. Shorter than a header: Wine's StorageImpl_LoadFileHeader reads
/// the 512 header bytes with ReadAt, so the ILockBytes's own failure is the error (ours, short:
/// STG_E_READFAULT), and a short read it calls a success STG_E_FILEALREADYEXISTS.
fn lb_read_doc(ctx: &mut Context, lb: u32) -> Result<Vec<u8>, u32> {
    let n = lb_size(ctx, lb)?;
    if n >= 512 {
        return lb_read(ctx, lb, n);
    }
    let p = alloc(ctx, 516, None).ok_or(STG_E_INSUFFICIENTMEMORY)?;
    put32(ctx, p.wrapping_add(512), 0);
    let count = Arg::Word(p.wrapping_add(512));
    let hr = lb_call(
        ctx,
        lb,
        3,
        &[Arg::Quad(0), Arg::Word(p), Arg::Word(512), count],
    );
    free(ctx, p);
    Err(if hr & 0x8000_0000 != 0 {
        hr
    } else {
        STG_E_FILEALREADYEXISTS
    })
}

fn file_read(ctx: &mut Context, h: u32) -> Result<Vec<u8>, u32> {
    let handle = crate::HANDLE::from_raw(h);
    let size = kernel32::GetFileSize(ctx, handle, Ptr::new(0));
    if size == 0xffff_ffff {
        return Err(STG_E_INVALIDHEADER);
    }
    if u64::from(size) > MAX_SIZE {
        return Err(STG_E_INSUFFICIENTMEMORY);
    }
    let n = size as usize;
    let p = alloc(ctx, n.saturating_add(4), None).ok_or(STG_E_INSUFFICIENTMEMORY)?;
    let pcb = p.wrapping_add(size);
    kernel32::SetFilePointer(
        ctx,
        handle,
        0,
        Ptr::new(0),
        Ok(kernel32::MoveMethod::FILE_BEGIN),
    );
    let ok = kernel32::ReadFile(ctx, handle, Ptr::new(p), size, Ptr::new(pcb), Ptr::new(0));
    let got = get32(ctx, pcb).unwrap_or(0).min(size) as usize;
    let data = crate::guest::bytes(&ctx.memory, p, got)
        .map(|b| b.to_vec())
        .unwrap_or_default();
    free(ctx, p);
    if !ok {
        return Err(E_FAIL);
    }
    Ok(data)
}

fn file_write(ctx: &mut Context, h: u32, data: &[u8]) -> Result<(), u32> {
    let handle = crate::HANDLE::from_raw(h);
    let n = u32::try_from(data.len()).map_err(|_| STG_E_MEDIUMFULL)?;
    let p = alloc(ctx, data.len().saturating_add(4), Some(data)).ok_or(STG_E_MEDIUMFULL)?;
    let pcb = p.wrapping_add(n);
    kernel32::SetFilePointer(
        ctx,
        handle,
        0,
        Ptr::new(0),
        Ok(kernel32::MoveMethod::FILE_BEGIN),
    );
    let ok = kernel32::WriteFile(ctx, h, Ptr::new(p), n, Ptr::new(pcb), Ptr::new(0)) != 0;
    let ok = ok && get32(ctx, pcb) == Some(n) && kernel32::SetEndOfFile(ctx, handle);
    free(ctx, p);
    if ok { Ok(()) } else { Err(STG_E_WRITEFAULT) }
}

fn lb_write(ctx: &mut Context, lb: u32, data: &[u8]) -> Result<(), u32> {
    let n = u32::try_from(data.len()).map_err(|_| STG_E_MEDIUMFULL)?;
    let p = alloc(ctx, data.len().saturating_add(4), Some(data)).ok_or(STG_E_MEDIUMFULL)?;
    let pcb = p.wrapping_add(n);
    let hr = lb_call(ctx, lb, 6, &[Arg::Quad(n.into())]);
    let hr2 = if hr & 0x8000_0000 == 0 {
        let args = [Arg::Quad(0), Arg::Word(p), Arg::Word(n), Arg::Word(pcb)];
        lb_call(ctx, lb, 4, &args)
    } else {
        hr
    };
    free(ctx, p);
    if hr2 & 0x8000_0000 != 0 {
        Err(hr2)
    } else {
        Ok(())
    }
}

/// Parse a docfile's bytes (Wine: StorageImpl_LoadFileHeader: short STG_E_FILEALREADYEXISTS,
/// no signature STG_E_INVALIDHEADER; a broken structure STG_E_DOCFILECORRUPT).
fn parse(b: &[u8]) -> Result<Compound, u32> {
    if b.len() < 512 {
        return Err(STG_E_FILEALREADYEXISTS);
    }
    match cfb::parse(b) {
        Ok(c) => Ok(c),
        Err(cfb::Bad::NotCompound) => Err(STG_E_INVALIDHEADER),
        Err(cfb::Bad::Corrupt) => Err(STG_E_DOCFILECORRUPT),
    }
}

enum Io {
    File(u32),
    Lock(u32),
}

fn io_of(s: &mut State, doc: u32) -> Option<Io> {
    s.docs.get(&doc).map(|d| match &d.backing {
        Backing::File { handle, .. } => Io::File(*handle),
        Backing::Lock(lb) => Io::Lock(*lb),
    })
}

/// Write the docfile whole to its backing (outside the state lock), and clear dirty.
fn flush(ctx: &mut Context, doc: u32) -> u32 {
    let Some((io, bytes)) = state(|s| {
        let io = io_of(s, doc)?;
        let d = s.docs.get_mut(&doc)?;
        d.dirty = false;
        Some((io, d.cfb.serialize()))
    }) else {
        return STG_E_REVERTED;
    };
    let r = match io {
        Io::File(h) => file_write(ctx, h, &bytes),
        Io::Lock(lb) => lb_write(ctx, lb, &bytes),
    };
    match r {
        Ok(()) => 0,
        Err(hr) => {
            state(|s| {
                if let Some(d) = s.docs.get_mut(&doc) {
                    d.dirty = true;
                }
            });
            hr
        }
    }
}

/// Re-read the backing (the root's Revert in transacted mode).
fn reload(ctx: &mut Context, doc: u32) -> u32 {
    let Some(io) = state(|s| io_of(s, doc)) else {
        return STG_E_REVERTED;
    };
    let bytes = match io {
        Io::File(h) => file_read(ctx, h),
        Io::Lock(lb) => lb_read_doc(ctx, lb),
    };
    match bytes.and_then(|b| parse(&b)) {
        Ok(c) => state(|s| {
            if let Some(d) = s.docs.get_mut(&doc) {
                d.cfb = c;
                d.dirty = false;
                d.generation = d.generation.wrapping_add(1);
            }
            0
        }),
        Err(hr) => hr,
    }
}

/// A change to the docfile: written later (Commit or the root's Release).
fn touch(s: &mut State, doc: u32) {
    if let Some(d) = s.docs.get_mut(&doc) {
        d.dirty = true;
    }
}

// ---- making objects ----

fn new_storage_obj(ctx: &mut Context, st: Stg) -> Result<u32, u32> {
    let obj = com::try_new_object_ptr(
        ctx,
        super::DLL,
        std::ptr::addr_of_mut!(IStorage::VTABLE),
        IStorage::EXPORTS,
    )?;
    state(|s| s.stgs.insert(obj, st));
    Ok(obj)
}

fn new_stream_obj(ctx: &mut Context, st: Stm) -> Result<u32, u32> {
    let obj = com::try_new_object_ptr(
        ctx,
        super::DLL,
        std::ptr::addr_of_mut!(StgStream::VTABLE),
        StgStream::EXPORTS,
    )?;
    state(|s| s.stms.insert(obj, st));
    Ok(obj)
}

fn new_enum_obj(ctx: &mut Context, en: Enm) -> Result<u32, u32> {
    let obj = com::try_new_object_ptr(
        ctx,
        super::DLL,
        std::ptr::addr_of_mut!(IEnumSTATSTG::VTABLE),
        IEnumSTATSTG::EXPORTS,
    )?;
    state(|s| s.enms.insert(obj, en));
    Ok(obj)
}

/// Close a docfile's backing (the root's last release).
fn close_doc(ctx: &mut Context, doc: u32) {
    let Some(d) = state(|s| s.docs.remove(&doc)) else {
        return;
    };
    match d.backing {
        Backing::File {
            handle,
            name,
            delete,
        } => {
            kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(handle));
            if delete {
                // kernel32's CreateFileW has no FILE_FLAG_DELETE_ON_CLOSE (Wine passes it):
                // the file is deleted here instead.
                let mut b: Vec<u8> = name.iter().flat_map(|c| c.to_le_bytes()).collect();
                b.extend_from_slice(&[0, 0]);
                if let Some(p) = alloc(ctx, b.len(), Some(&b)) {
                    kernel32::DeleteFileW(ctx, Ptr::new(p));
                    free(ctx, p);
                }
            }
        }
        Backing::Lock(lb) => {
            lb_call(ctx, lb, 2, &[]);
        }
    }
}

/// A new root storage over `backing` holding `cfb`; on refusal the backing is closed.
fn open_root(
    ctx: &mut Context,
    backing: Backing,
    cfb: Compound,
    mode: u32,
    write_now: bool,
    ppstg: u32,
) -> u32 {
    let transacted = mode & STGM_TRANSACTED != 0;
    if !transacted {
        crate::faked::faked!(
            kind: "flag",
            "ole32",
            "IStorage direct mode: the docfile is written at Commit and the root's Release, not per call"
        );
    }
    if share(mode) != STGM_SHARE_EXCLUSIVE && share(mode) != 0 {
        crate::faked::faked!(
            kind: "flag",
            "ole32",
            "StgOpenStorage/StgCreateDocfile: STGM share modes aren't enforced between opens"
        );
    }
    if mode & STGM_SIMPLE != 0 {
        crate::faked::faked!(
            kind: "flag",
            "ole32",
            "StgCreateDocfile STGM_SIMPLE: a full storage (no simple-mode limits)"
        );
    }
    let doc = state(|s| {
        s.next_doc = s.next_doc.wrapping_add(1);
        let id = s.next_doc;
        s.docs.insert(
            id,
            Doc {
                backing,
                cfb,
                transacted,
                dirty: false,
                generation: 0,
            },
        );
        id
    });
    if write_now {
        let hr = flush(ctx, doc);
        if hr != 0 {
            close_doc(ctx, doc);
            put32(ctx, ppstg, 0);
            return hr;
        }
    }
    match new_storage_obj(
        ctx,
        Stg {
            doc,
            generation: 0,
            entry: 0,
            // Wine: StorageImpl_Construct keeps openFlags & ~STGM_CREATE (Stat's grfMode).
            mode: mode & !STGM_CREATE,
            root: true,
            refs: 1,
        },
    ) {
        Ok(obj) => {
            put32(ctx, ppstg, obj);
            0
        }
        Err(hr) => {
            close_doc(ctx, doc);
            put32(ctx, ppstg, 0);
            hr
        }
    }
}

// ---- the creating calls (ole32's exports call these) ----

/// Whether this program can have storage objects ("dynamic ole32_stg"); checked before any file
/// or ILockBytes is touched, so a refusal leaves nothing behind. The ole32 export counts it
/// (faked!).
fn opted_in(ctx: &Context) -> bool {
    com::can_make(
        super::DLL,
        com::built(
            ctx,
            std::ptr::addr_of!(IStorage::VTABLE),
            super::DLL,
            IStorage::EXPORTS,
        ),
        IStorage::EXPORTS,
    )
}

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_FLAG_RANDOM_ACCESS: u32 = 0x1000_0000;

// Wine: dlls/ole32/storage32.c GetAccessModeFromSTGM (READ: GENERIC_READ; WRITE and READWRITE:
// both) and GetShareModeFromSTGM (DENY_NONE and 0: read|write; DENY_READ: write; DENY_WRITE and
// EXCLUSIVE: read)
fn file_modes(mode: u32) -> (u32, u32) {
    let acc = if access(mode) == STGM_READ {
        GENERIC_READ
    } else {
        GENERIC_READ | GENERIC_WRITE
    };
    let shr = match share(mode) {
        STGM_SHARE_DENY_READ => 2,
        STGM_SHARE_DENY_WRITE | STGM_SHARE_EXCLUSIVE => 1,
        _ => 3,
    };
    (acc, shr)
}

/// The full path of a file name (Wine: FileLockBytesImpl_Construct keeps GetFullPathNameW's), so
/// Stat's name, a priority reopen and STGM_DELETEONRELEASE don't depend on a later directory.
fn full_name(name: &[u16]) -> Vec<u16> {
    kernel32::full_path(&String::from_utf16_lossy(name))
        .encode_utf16()
        .collect()
}

/// GetTempPathW + GetTempFileNameW(path, "STO", 0): the new (created, empty) file's name.
fn temp_name(ctx: &mut Context) -> Option<Vec<u16>> {
    let p = alloc(ctx, 2 * 260 * 2 + 8, None)?;
    let path = p;
    let file = p.wrapping_add(520);
    let prefix = p.wrapping_add(1040);
    crate::guest::write_bytes(&mut ctx.memory, prefix, &[b'S', 0, b'T', 0, b'O', 0, 0, 0]);
    if kernel32::GetTempPathW(ctx, 260, Ptr::new(path)) == 0 {
        crate::guest::write_bytes(&mut ctx.memory, path, &[b'.', 0, 0, 0]);
    }
    let n = kernel32::GetTempFileNameW(ctx, Ptr::new(path), Ptr::new(prefix), 0, Ptr::new(file));
    let name = if n != 0 { wstr(ctx, file) } else { None };
    free(ctx, p);
    name
}

/// CreateFileW on a guest copy of `name`: the handle or the last error.
fn create_file(
    ctx: &mut Context,
    name: &[u16],
    acc: u32,
    shr: u32,
    disp: kernel32::CreationDisposition,
) -> Result<u32, u32> {
    let mut b: Vec<u8> = name.iter().flat_map(|c| c.to_le_bytes()).collect();
    b.extend_from_slice(&[0, 0]);
    let p = alloc(ctx, b.len(), Some(&b)).ok_or(0u32)?;
    let h = kernel32::CreateFileW(
        ctx,
        Ptr::new(p),
        acc,
        shr,
        Ptr::new(0),
        Ok(disp),
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_RANDOM_ACCESS,
        0,
    );
    free(ctx, p);
    if h.is_invalid() || h.is_null() {
        return Err(kernel32::GetLastError(ctx));
    }
    Ok(h.to_raw())
}

// Wine: dlls/ole32/storage32.c StgCreateDocfile -> create_storagefile (NULL out
// STG_E_INVALIDPOINTER, reserved STG_E_INVALIDPARAMETER; no share mode is DENY_NONE; bad STGM,
// READ access, or direct without SHARE_EXCLUSIVE STG_E_INVALIDFLAG; a NULL name is a new temp
// file (GetTempFileNameW "STO"), opened TRUNCATE_EXISTING; STGM_CREATE CREATE_ALWAYS, else
// CREATE_NEW: ERROR_FILE_EXISTS STG_E_FILEALREADYEXISTS, other errors E_FAIL; the new empty
// docfile is written at once)
pub fn stg_create_docfile(
    ctx: &mut Context,
    pwcsName: u32,
    grfMode: u32,
    reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    if ppstgOpen == 0 {
        return STG_E_INVALIDPOINTER;
    }
    if reserved != 0 {
        return STG_E_INVALIDPARAMETER;
    }
    put32(ctx, ppstgOpen, 0);
    let mut mode = grfMode;
    if share(mode) == 0 {
        mode |= STGM_SHARE_DENY_NONE;
    }
    if !valid_stgm(mode) || access(mode) == STGM_READ {
        return STG_E_INVALIDFLAG;
    }
    if mode & STGM_TRANSACTED == 0 && share(mode) != STGM_SHARE_EXCLUSIVE {
        return STG_E_INVALIDFLAG;
    }
    if !opted_in(ctx) {
        put32(ctx, ppstgOpen, 0);
        return com::REGDB_E_CLASSNOTREG;
    }
    let (name, disp) = if pwcsName == 0 {
        match temp_name(ctx) {
            Some(n) => (n, kernel32::CreationDisposition::TRUNCATE_EXISTING),
            None => return STG_E_INSUFFICIENTMEMORY,
        }
    } else {
        let Some(n) = wstr(ctx, pwcsName) else {
            return STG_E_INVALIDNAME;
        };
        let d = if create(mode) == STGM_CREATE {
            kernel32::CreationDisposition::CREATE_ALWAYS
        } else {
            kernel32::CreationDisposition::CREATE_NEW
        };
        (n, d)
    };
    let (acc, shr) = file_modes(mode);
    let h = match create_file(ctx, &name, acc, shr, disp) {
        Ok(h) => h,
        Err(80) => return STG_E_FILEALREADYEXISTS, // ERROR_FILE_EXISTS
        Err(_) => return E_FAIL,
    };
    let backing = Backing::File {
        handle: h,
        name: full_name(&name),
        delete: mode & STGM_DELETEONRELEASE != 0,
    };
    open_root(ctx, backing, Compound::new(), mode, true, ppstgOpen)
}

/// StgCreateStorageEx: creates a compound-file storage (`STGFMT_STORAGE` or `STGFMT_DOCFILE`),
/// validating `stgfmt`, `grfAttrs`, `pStgOptions->ulSectorSize` (512 or 4096), `reserved`, and
/// `riid` (`IID_IStorage` or `IID_IUnknown`), then delegating to `stg_create_docfile`.
// provenance: wine-informed dlls/ole32/storage32.c StgCreateStorageEx, create_storagefile
// Wine: dlls/ole32/storage32.c StgCreateStorageEx
#[allow(clippy::too_many_arguments)]
pub fn stg_create_storage_ex(
    ctx: &mut Context,
    pwcsName: u32,
    grfMode: u32,
    stgfmt: u32,
    grfAttrs: u32,
    pStgOptions: u32,
    reserved: u32,
    riid: u32,
    ppObjectOpen: u32,
) -> u32 {
    const STGFMT_STORAGE: u32 = 0;
    const STGFMT_DOCFILE: u32 = 5;

    if (stgfmt != STGFMT_STORAGE && stgfmt != STGFMT_DOCFILE) || grfAttrs != 0 {
        return STG_E_INVALIDPARAMETER;
    }
    if ppObjectOpen == 0 {
        return STG_E_INVALIDPOINTER;
    }
    if reserved != 0 {
        return STG_E_INVALIDPARAMETER;
    }
    if pStgOptions != 0 {
        let sector_size = pStgOptions
            .checked_add(4)
            .and_then(|addr| crate::guest::user_bytes(&ctx.memory, addr, 4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes);
        match sector_size {
            Some(512) => {}
            Some(4096) => {
                crate::faked::faked!(
                    "ole32",
                    "StgCreateStorageEx: ulSectorSize=4096 accepted but v3 512-byte sectors are used"
                );
            }
            _ => return STG_E_INVALIDPARAMETER,
        }
    }
    if riid == 0 {
        return STG_E_INVALIDPOINTER;
    }
    let Some(iid) = iid_at(ctx, riid) else {
        return STG_E_INVALIDPOINTER;
    };
    if iid != IID_ISTORAGE && iid != IID_IUNKNOWN {
        crate::faked::qi_refused(&ctx.memory, "ole32", "StgCreateStorageEx", riid);
        put32(ctx, ppObjectOpen, 0);
        return E_NOINTERFACE;
    }
    stg_create_docfile(ctx, pwcsName, grfMode, 0, ppObjectOpen)
}

/// StgOpenStorageEx: opens an existing compound-file storage (`STGFMT_STORAGE`, `STGFMT_DOCFILE`,
/// or `STGFMT_ANY`), validating `stgfmt`, `grfAttrs`, `reserved`, and `riid`, then delegating to
/// `stg_open_storage`.
// provenance: wine-port dlls/ole32/storage32.c StgOpenStorageEx (LGPL-2.1-or-later)
// Wine: dlls/ole32/storage32.c StgOpenStorageEx
#[allow(clippy::too_many_arguments)]
pub fn stg_open_storage_ex(
    ctx: &mut Context,
    pwcsName: u32,
    grfMode: u32,
    stgfmt: u32,
    grfAttrs: u32,
    _pStgOptions: u32,
    reserved: u32,
    riid: u32,
    ppObjectOpen: u32,
) -> u32 {
    const STGFMT_STORAGE: u32 = 0;
    const STGFMT_FILE: u32 = 3;
    const STGFMT_ANY: u32 = 4;
    const STGFMT_DOCFILE: u32 = 5;
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;

    if stgfmt != STGFMT_DOCFILE && grfAttrs != 0 {
        return STG_E_INVALIDPARAMETER;
    }
    match stgfmt {
        STGFMT_STORAGE | STGFMT_ANY => {}
        STGFMT_DOCFILE => {
            if grfAttrs != 0 && grfAttrs != FILE_FLAG_NO_BUFFERING {
                return STG_E_INVALIDPARAMETER;
            }
        }
        STGFMT_FILE | _ => return STG_E_INVALIDPARAMETER,
    }
    if ppObjectOpen == 0 {
        return STG_E_INVALIDPOINTER;
    }
    if reserved != 0 {
        return STG_E_INVALIDPARAMETER;
    }
    if riid == 0 {
        return STG_E_INVALIDPOINTER;
    }
    let Some(iid) = iid_at(ctx, riid) else {
        return STG_E_INVALIDPOINTER;
    };
    if iid != IID_ISTORAGE && iid != IID_IUNKNOWN {
        crate::faked::qi_refused(&ctx.memory, "ole32", "StgOpenStorageEx", riid);
        put32(ctx, ppObjectOpen, 0);
        return E_NOINTERFACE;
    }
    stg_open_storage(ctx, pwcsName, 0, grfMode, 0, 0, ppObjectOpen)
}

// Wine: dlls/ole32/storage32.c StgOpenStorage (pstgPriority: its file name; NULL name
// STG_E_INVALIDNAME, NULL out STG_E_INVALIDPOINTER, reserved STG_E_INVALIDPARAMETER; PRIORITY
// with TRANSACTED/SIMPLE/NOSCRATCH/NOSNAPSHOT or non-READ STG_E_INVALIDFLAG, with
// DELETEONRELEASE STG_E_INVALIDFUNCTION, then DENY_NONE; DIRECT_SWMR needs DENY_WRITE/DENY_NONE,
// direct needs EXCLUSIVE/DENY_WRITE; bad STGM or STGM_CREATE STG_E_INVALIDFLAG, as is direct
// DENY_WRITE+READWRITE; file errors as STG_E_*; under 512 bytes or no signature
// STG_E_FILEALREADYEXISTS)
pub fn stg_open_storage(
    ctx: &mut Context,
    pwcsName: u32,
    pstgPriority: u32,
    grfMode: u32,
    snbExclude: u32,
    reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    let mut name = if pwcsName != 0 {
        wstr(ctx, pwcsName)
    } else {
        None
    };
    if pstgPriority != 0 {
        let prio = state(|s| {
            let st = s.stgs.get(&pstgPriority).copied()?;
            match &s.docs.get(&st.doc)?.backing {
                Backing::File { name, .. } => Some(name.clone()),
                Backing::Lock(_) => None,
            }
        });
        match prio {
            Some(n) => name = Some(n),
            None => return STG_E_INVALIDNAME,
        }
    }
    let Some(name) = name else {
        return STG_E_INVALIDNAME;
    };
    if ppstgOpen == 0 {
        return STG_E_INVALIDPOINTER;
    }
    if reserved != 0 {
        return STG_E_INVALIDPARAMETER;
    }
    let mut mode = grfMode;
    if mode & STGM_PRIORITY != 0 {
        if mode & (STGM_TRANSACTED | STGM_SIMPLE | STGM_NOSCRATCH | STGM_NOSNAPSHOT) != 0 {
            return STG_E_INVALIDFLAG;
        }
        if mode & STGM_DELETEONRELEASE != 0 {
            return STG_E_INVALIDFUNCTION;
        }
        if access(mode) != STGM_READ {
            return STG_E_INVALIDFLAG;
        }
        mode = (mode & !0xf0) | STGM_SHARE_DENY_NONE;
    }
    if mode & STGM_DIRECT_SWMR != 0 {
        if share(mode) != STGM_SHARE_DENY_WRITE && share(mode) != STGM_SHARE_DENY_NONE {
            return STG_E_INVALIDFLAG;
        }
    } else if mode & (STGM_TRANSACTED | STGM_PRIORITY) == 0
        && !matches!(share(mode), STGM_SHARE_EXCLUSIVE | STGM_SHARE_DENY_WRITE)
    {
        return STG_E_INVALIDFLAG;
    }
    if !valid_stgm(mode) || mode & STGM_CREATE != 0 {
        return STG_E_INVALIDFLAG;
    }
    if share(mode) == STGM_SHARE_DENY_WRITE
        && access(mode) == STGM_READWRITE
        && mode & (STGM_TRANSACTED | STGM_DIRECT_SWMR) == 0
    {
        return STG_E_INVALIDFLAG;
    }
    if snbExclude != 0 {
        crate::faked::faked!(
            kind: "flag",
            "ole32",
            "StgOpenStorage snbExclude: the excluded elements are kept"
        );
    }
    if !opted_in(ctx) {
        put32(ctx, ppstgOpen, 0);
        return com::REGDB_E_CLASSNOTREG;
    }
    put32(ctx, ppstgOpen, 0);
    let (acc, shr) = file_modes(mode);
    let h = match create_file(
        ctx,
        &name,
        acc,
        shr,
        kernel32::CreationDisposition::OPEN_EXISTING,
    ) {
        Ok(h) => h,
        Err(2) => return STG_E_FILENOTFOUND,
        Err(3) => return STG_E_PATHNOTFOUND,
        Err(5) | Err(19) => return STG_E_ACCESSDENIED,
        Err(32) => return STG_E_SHAREVIOLATION,
        Err(_) => return E_FAIL,
    };
    let parsed = file_read(ctx, h).and_then(|b| parse(&b));
    let cfb = match parsed {
        Ok(c) => c,
        Err(hr) => {
            kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
            return if hr == STG_E_INVALIDHEADER {
                STG_E_FILEALREADYEXISTS
            } else {
                hr
            };
        }
    };
    let backing = Backing::File {
        handle: h,
        name: full_name(&name),
        delete: false,
    };
    open_root(ctx, backing, cfb, mode, false, ppstgOpen)
}

// Wine: dlls/ole32/storage32.c StgCreateDocfileOnILockBytes (NULL either
// STG_E_INVALIDPOINTER; Storage_Construct with create: the new empty docfile written at once;
// the ILockBytes AddRef'd)
pub fn stg_create_docfile_on_ilockbytes(
    ctx: &mut Context,
    plkbyt: u32,
    grfMode: u32,
    _reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    if ppstgOpen == 0 || plkbyt == 0 {
        return STG_E_INVALIDPOINTER;
    }
    if !opted_in(ctx) {
        put32(ctx, ppstgOpen, 0);
        return com::REGDB_E_CLASSNOTREG;
    }
    put32(ctx, ppstgOpen, 0);
    lb_call(ctx, plkbyt, 1, &[]);
    open_root(
        ctx,
        Backing::Lock(plkbyt),
        Compound::new(),
        grfMode,
        true,
        ppstgOpen,
    )
}

// Wine: dlls/ole32/storage32.c StgOpenStorageOnILockBytes (NULL either STG_E_INVALIDPOINTER;
// bad STGM STG_E_INVALIDFLAG; StorageImpl_LoadFileHeader's errors as they are)
pub fn stg_open_storage_on_ilockbytes(
    ctx: &mut Context,
    plkbyt: u32,
    _pstgPriority: u32,
    grfMode: u32,
    _snbExclude: u32,
    _reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    if plkbyt == 0 || ppstgOpen == 0 {
        return STG_E_INVALIDPOINTER;
    }
    if !valid_stgm(grfMode) {
        return STG_E_INVALIDFLAG;
    }
    if !opted_in(ctx) {
        put32(ctx, ppstgOpen, 0);
        return com::REGDB_E_CLASSNOTREG;
    }
    put32(ctx, ppstgOpen, 0);
    let cfb = match lb_read_doc(ctx, plkbyt).and_then(|b| parse(&b)) {
        Ok(c) => c,
        Err(hr) => return hr,
    };
    lb_call(ctx, plkbyt, 1, &[]);
    open_root(ctx, Backing::Lock(plkbyt), cfb, grfMode, false, ppstgOpen)
}

const SIGNATURE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

// Wine: dlls/coml2/storage32.c StgIsStorageFile (open for reading, share read|write; not opened
// STG_E_FILENOTFOUND; the 8 signature bytes S_OK, else S_FALSE)
pub fn stg_is_storage_file(ctx: &mut Context, fn_: u32) -> u32 {
    let Some(name) = (if fn_ != 0 { wstr(ctx, fn_) } else { None }) else {
        return STG_E_FILENOTFOUND;
    };
    let Ok(h) = create_file(
        ctx,
        &name,
        GENERIC_READ,
        3,
        kernel32::CreationDisposition::OPEN_EXISTING,
    ) else {
        return STG_E_FILENOTFOUND;
    };
    let mut head = None;
    if let Some(p) = alloc(ctx, 12, None) {
        let handle = crate::HANDLE::from_raw(h);
        let ok = kernel32::ReadFile(
            ctx,
            handle,
            Ptr::new(p),
            8,
            Ptr::new(p.wrapping_add(8)),
            Ptr::new(0),
        );
        if ok && get32(ctx, p.wrapping_add(8)) == Some(8) {
            head = crate::guest::bytes(&ctx.memory, p, 8).map(|b| b.to_vec());
        }
        free(ctx, p);
    }
    kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
    if head.as_deref() == Some(&SIGNATURE[..]) {
        0
    } else {
        S_FALSE
    }
}

// Wine: dlls/ole32/storage32.c StgIsStorageILockBytes (ReadAt(0, 8), its HRESULT ignored: 8 bytes
// read and the signature S_OK, else S_FALSE)
pub fn stg_is_storage_ilockbytes(ctx: &mut Context, plkbyt: u32) -> u32 {
    let Some(p) = alloc(ctx, 12, None) else {
        return E_OUTOFMEMORY;
    };
    put32(ctx, p.wrapping_add(8), 0);
    let count = Arg::Word(p.wrapping_add(8));
    lb_call(
        ctx,
        plkbyt,
        3,
        &[Arg::Quad(0), Arg::Word(p), Arg::Word(8), count],
    );
    let read = ctx.memory.read::<u32>(p.wrapping_add(8));
    let head = crate::guest::bytes(&ctx.memory, p, 8).map(|b| b.to_vec());
    free(ctx, p);
    if read == 8 && head.as_deref() == Some(&SIGNATURE[..]) {
        0
    } else {
        S_FALSE
    }
}

/// IStorage::SetClass on any storage: ours directly, a program's through its vtable (slot 15).
pub fn storage_set_class(ctx: &mut Context, stg: u32, rclsid: u32) -> u32 {
    if is_storage(stg) {
        IStorage::SetClass(ctx, stg, rclsid)
    } else {
        crate::ole32::guest_method(ctx, stg, 15, &[rclsid]).unwrap_or(E_FAIL)
    }
}

/// IStorage::Stat on any storage (slot 17).
pub fn storage_stat(ctx: &mut Context, stg: u32, pstatstg: u32, flag: u32) -> u32 {
    if is_storage(stg) {
        IStorage::Stat(ctx, stg, pstatstg, flag)
    } else {
        crate::ole32::guest_method(ctx, stg, 17, &[pstatstg, flag]).unwrap_or(E_FAIL)
    }
}

// ---- the CompObj and Ole streams ----

const COMPOBJ: &str = "\u{1}CompObj";
const OLE: &str = "\u{1}Ole";

/// A string as STREAM_WriteString stores it: its length with the NUL, then the ANSI bytes
/// (Wine converts with CP_ACP; here a unit above 0xff is '?', faked!); none: length 0.
fn put_ansi(out: &mut Vec<u8>, s: Option<&[u16]>) {
    let Some(s) = s else {
        out.extend_from_slice(&0u32.to_le_bytes());
        return;
    };
    if s.iter().any(|&c| c > 0xff) {
        crate::faked::faked!(
            kind: "flag",
            "ole32",
            "WriteFmtUserTypeStg: a character outside Latin-1 is stored as '?' (Wine: CP_ACP)"
        );
    }
    let b: Vec<u8> = s
        .iter()
        .map(|&c| u8::try_from(c).unwrap_or(b'?'))
        .chain(std::iter::once(0))
        .collect();
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(&b);
}

/// Replace (or create) the stream `name` of one of our storages with `data`. A direct read-only
/// storage refuses (Wine's IStorage_CreateStream with STGM_WRITE: STG_E_ACCESSDENIED).
fn put_stream(stg: u32, name: &str, data: Vec<u8>) -> u32 {
    let name: Vec<u16> = name.encode_utf16().collect();
    state(|s| {
        let st = stg_of(s, stg)?;
        if !st.own_tx() && access(st.mode) == STGM_READ {
            return Err(STG_E_ACCESSDENIED);
        }
        let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
        if let Some(x) = d.cfb.find(st.entry, &name) {
            d.cfb.remove(st.entry, x);
        }
        let mut e = Entry::new(name, Kind::Stream);
        e.data = data;
        d.cfb.add(st.entry, e).ok_or(STG_E_REVERTED)?;
        touch(s, st.doc);
        Ok(())
    })
    .err()
    .unwrap_or(0)
}

/// The data of stream `name` of one of our storages (STG_E_FILENOTFOUND when there's none).
fn get_stream(stg: u32, name: &str) -> Result<Vec<u8>, u32> {
    let name: Vec<u16> = name.encode_utf16().collect();
    state(|s| {
        let st = stg_of(s, stg)?;
        let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
        d.cfb
            .find(st.entry, &name)
            .and_then(|i| d.cfb.get(i))
            .filter(|e| e.kind == Kind::Stream)
            .map(|e| e.data.clone())
            .ok_or(STG_E_FILENOTFOUND)
    })
}

fn foreign_storage() -> u32 {
    crate::faked::faked!(
        kind: "refused",
        "ole32",
        "WriteFmtUserTypeStg/ReadFmtUserTypeStg/SetConvertStg on a program's own IStorage: STG_E_INVALIDFUNCTION"
    );
    STG_E_INVALIDFUNCTION
}

// Wine: dlls/ole32/storage32.c WriteFmtUserTypeStg -> STORAGE_WriteCompObj ("\1CompObj",
// STGM_CREATE: 12 fixed bytes, the storage's CLSID (Stat), the user type, the clipboard format's
// name (cf 0: none), the ProgID (ProgIDFromCLSID), 16 fixed bytes)
pub fn write_fmt_user_type_stg(ctx: &mut Context, pstg: u32, cf: u32, user_type: u32) -> u32 {
    if !is_storage(pstg) {
        return foreign_storage();
    }
    let clsid = state(|s| {
        let st = stg_of(s, pstg).ok()?;
        s.docs.get(&st.doc)?.cfb.get(st.entry).map(|e| e.clsid)
    })
    .unwrap_or([0; 16]);
    let user = if user_type != 0 {
        wstr(ctx, user_type)
    } else {
        None
    };
    // GetClipboardFormatNameW: a predefined format (below 0xc000) has no name (an empty
    // string); a registered one's name isn't known here.
    let clip: Option<Vec<u16>> = if cf == 0 {
        None
    } else {
        if cf >= 0xc000 {
            crate::faked::faked!(
                kind: "flag",
                "ole32",
                "WriteFmtUserTypeStg: a registered clipboard format's name isn't known (stored empty)"
            );
        }
        Some(Vec::new())
    };
    if clsid != [0; 16] {
        crate::faked::faked!(
            kind: "flag",
            "ole32",
            "WriteFmtUserTypeStg: no ProgIDFromCLSID (the ProgID is stored empty)"
        );
    }
    let mut out = vec![
        0x01, 0x00, 0xfe, 0xff, 0x03, 0x0a, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff,
    ];
    out.extend_from_slice(&clsid);
    put_ansi(&mut out, user.as_deref());
    put_ansi(&mut out, clip.as_deref());
    put_ansi(&mut out, None);
    out.extend_from_slice(&[0xf4, 0x39, 0xb2, 0x71]);
    out.extend_from_slice(&[0; 12]);
    put_stream(pstg, COMPOBJ, out)
}

// Wine: dlls/ole32/storage32.c ReadFmtUserTypeStg (open "\1CompObj" (its error); 12 bytes and
// the CLSID (a short read: S_OK, nothing returned; ReadClassStm STG_E_READFAULT), three strings
// (a short one E_OUTOFMEMORY), 16 bytes; *pcf RegisterClipboardFormatW(the format name),
// *lplpszUserType the user type in CoTaskMem)
pub fn read_fmt_user_type_stg(ctx: &mut Context, pstg: u32, pcf: u32, pp_user: u32) -> u32 {
    if !is_storage(pstg) {
        return foreign_storage();
    }
    let data = match get_stream(pstg, COMPOBJ) {
        Ok(d) => d,
        Err(hr) => return hr,
    };
    if data.len() < 12 {
        return 0;
    }
    if data.len() < 28 {
        return super::STG_E_READFAULT;
    }
    let mut at = 28usize;
    let mut strings: Vec<Vec<u8>> = Vec::new();
    for _ in 0..3 {
        let Some(len) = data
            .get(at..at.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
        else {
            return E_OUTOFMEMORY;
        };
        at = at.saturating_add(4);
        let end = at.saturating_add(len as usize);
        let Some(s) = data.get(at..end) else {
            return E_OUTOFMEMORY;
        };
        strings.push(s.to_vec());
        at = end;
    }
    if data.len() < at.saturating_add(16) {
        return 0;
    }
    let to_w = |b: &[u8]| -> Vec<u16> {
        b.iter()
            .take_while(|&&c| c != 0)
            .map(|&c| u16::from(c))
            .collect()
    };
    if pcf != 0 {
        // RegisterClipboardFormatW of an empty name is 0; a named format isn't registered here.
        let name = strings.get(1).map(|b| to_w(b)).unwrap_or_default();
        if !name.is_empty() {
            crate::faked::faked!(
                kind: "flag",
                "ole32",
                "ReadFmtUserTypeStg: a named clipboard format isn't registered (*pcf = 0)"
            );
        }
        crate::guest::write_user(&mut ctx.memory, pcf, &0u16.to_le_bytes());
    }
    if pp_user != 0 {
        let user = strings.first().map(|b| to_w(b)).unwrap_or_default();
        let p = task_wstr(ctx, &user);
        if ctx.cpu.long_mode() {
            crate::guest::write_ptr(ctx, pp_user, p.into());
        } else {
            put32(ctx, pp_user, p);
        }
    }
    0
}

// Wine: dlls/ole32/storage32.c SetConvertStg ("\1Ole" opened READWRITE (an error other than
// STG_E_FILENOTFOUND is returned); missing: STORAGE_CreateOleStream, 20 bytes {0x02000001,
// flags, 0, 0, 0}; present: OleStream_Convert (4) in its flags set or cleared)
pub fn set_convert_stg(_ctx: &mut Context, pstg: u32, convert: bool) -> u32 {
    if !is_storage(pstg) {
        return foreign_storage();
    }
    const OLESTREAM_CONVERT: u32 = 4;
    let flags = if convert { OLESTREAM_CONVERT } else { 0 };
    // OpenStream(READWRITE) on a direct read-only storage: STG_E_INVALIDFLAG.
    let read_only =
        state(|s| stg_of(s, pstg).map(|st| !st.own_tx() && access(st.mode) == STGM_READ));
    match read_only {
        Ok(true) => return STG_E_INVALIDFLAG,
        Err(hr) => return hr,
        Ok(false) => {}
    }
    match get_stream(pstg, OLE) {
        Err(STG_E_FILENOTFOUND) => {
            let mut d = Vec::with_capacity(20);
            for v in [0x0200_0001u32, flags, 0, 0, 0] {
                d.extend_from_slice(&v.to_le_bytes());
            }
            put_stream(pstg, OLE, d)
        }
        Err(hr) => hr,
        Ok(mut d) => {
            let old = d
                .get(4..8)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map_or(0, u32::from_le_bytes);
            if (old ^ flags) & OLESTREAM_CONVERT == 0 {
                return 0;
            }
            let new = old ^ OLESTREAM_CONVERT;
            if d.len() < 8 {
                d.resize(8, 0);
            }
            if let Some(b) = d.get_mut(4..8) {
                for (a, v) in b.iter_mut().zip(new.to_le_bytes()) {
                    *a = v;
                }
            }
            put_stream(pstg, OLE, d)
        }
    }
}

// ---- tree helpers ----

/// Copy entry `src` of `from` (and everything under it) into storage `dst_parent` of `to` as
/// `name`: a stream replaces one of that name, a storage merges into one (Wine:
/// StorageBaseImpl_CopyChildEntryTo creates streams STGM_CREATE, opens an existing storage).
fn copy_entry(
    from: &Compound,
    src: usize,
    to: &mut Compound,
    dst_parent: usize,
    name: &[u16],
    skip_streams: bool,
) -> Option<()> {
    let e = from.get(src)?.clone();
    let existing = to.find(dst_parent, name);
    if e.kind == Kind::Stream {
        if let Some(x) = existing {
            to.remove(dst_parent, x);
        }
        let mut n = Entry::new(name.to_vec(), Kind::Stream);
        n.data = e.data;
        n.clsid = e.clsid;
        n.state_bits = e.state_bits;
        to.add(dst_parent, n)?;
        return Some(());
    }
    let dst = match existing {
        Some(x) if to.get(x)?.kind != Kind::Stream => x,
        Some(x) => {
            to.remove(dst_parent, x);
            to.add(dst_parent, Entry::new(name.to_vec(), Kind::Storage))?
        }
        None => to.add(dst_parent, Entry::new(name.to_vec(), Kind::Storage))?,
    };
    if let Some(d) = to.get_mut(dst) {
        d.clsid = e.clsid;
        d.state_bits = e.state_bits;
    }
    for c in e.children {
        let ce = from.get(c)?;
        // IID_IStream excluded: at every depth (Wine passes skip_stream down).
        if skip_streams && ce.kind == Kind::Stream {
            continue;
        }
        let cname = ce.name.clone();
        copy_entry(from, c, to, dst, &cname, skip_streams)?;
    }
    Some(())
}

/// The children of storage `entry`, in [MS-CFB] name order (as Wine enumerates its tree).
fn sorted_children(c: &Compound, entry: usize) -> Vec<usize> {
    let mut v: Vec<usize> = c.get(entry).map(|e| e.children.clone()).unwrap_or_default();
    v.sort_by(|&a, &b| match (c.get(a), c.get(b)) {
        (Some(x), Some(y)) => cfb::name_cmp(&x.name, &y.name),
        _ => std::cmp::Ordering::Equal,
    });
    v
}

/// Whether entry `x` is `top` or lies under it.
fn within(c: &Compound, top: usize, x: usize) -> bool {
    let mut stack = vec![top];
    let mut seen = std::collections::HashSet::new();
    while let Some(e) = stack.pop() {
        if e == x {
            return true;
        }
        if !seen.insert(e) {
            continue; // (a tree has no cycles; guarded anyway)
        }
        if let Some(en) = c.get(e) {
            stack.extend_from_slice(&en.children);
        }
    }
    false
}

/// A storage object's state, or STG_E_REVERTED when its docfile was reverted or closed or its
/// entry destroyed.
fn stg_of(s: &mut State, this: u32) -> Result<Stg, u32> {
    let st = s.stgs.get(&this).copied().ok_or(E_INVALIDARG)?;
    let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
    d.cfb.get(st.entry).ok_or(STG_E_REVERTED)?;
    Ok(st)
}

fn transacted(s: &State, doc: u32) -> bool {
    s.docs.get(&doc).is_some_and(|d| d.transacted)
}

fn name_too_long(n: &[u16]) -> bool {
    n.len() > 31
}

pub mod IStorage {
    use super::*;

    com_methods!(
        "IStorage",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "CreateStream",
            "OpenStream",
            "CreateStorage",
            "OpenStorage",
            "CopyTo",
            "MoveElementTo",
            "Commit",
            "Revert",
            "EnumElements",
            "DestroyElement",
            "RenameElement",
            "SetElementTimes",
            "SetClass",
            "SetStateBits",
            "Stat"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_QueryInterface (NULL out E_INVALIDARG;
    // IUnknown, IStorage; the others E_NOINTERFACE here: IPropertySetStorage and
    // IDirectWriterLock aren't made)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_INVALIDARG;
        }
        match iid_at(ctx, riid) {
            Some(i) if i == IID_IUNKNOWN || i == IID_ISTORAGE => {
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

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            s.stgs.get_mut(&this).map_or(0, |st| {
                st.refs = st.refs.saturating_add(1);
                st.refs
            })
        })
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_Release (the root's last release: a direct
    // docfile is written, a transacted one's uncommitted changes dropped, the backing closed)
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = state(|s| {
            let Some(st) = s.stgs.get_mut(&this) else {
                return (0, None);
            };
            st.refs = st.refs.saturating_sub(1);
            if st.refs > 0 {
                return (st.refs, None);
            }
            (0, s.stgs.remove(&this))
        });
        if let Some(st) = gone {
            if st.root {
                let write = state(|s| {
                    s.doc(st.doc, st.generation)
                        .is_some_and(|d| !d.transacted && d.dirty)
                });
                if write {
                    flush(ctx, st.doc);
                }
                close_doc(ctx, st.doc);
            } else {
                // Wine reverts what's open under a released substorage (test_parent_free:
                // STG_E_REVERTED, and the name reopens); here it stays usable.
                let orphans = state(|s| {
                    let Some(d) = s.docs.get(&st.doc) else {
                        return false;
                    };
                    let under = |doc: u32, e: usize| doc == st.doc && within(&d.cfb, st.entry, e);
                    s.stms.values().any(|m| under(m.doc, m.entry))
                        || s.stgs.values().any(|g| under(g.doc, g.entry))
                });
                if orphans {
                    crate::faked::faked!(
                        kind: "differs",
                        "ole32",
                        "IStorage::Release of a substorage: what's open under it stays usable (Wine: STG_E_REVERTED)"
                    );
                }
            }
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        refs
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_CreateStream (NULL out STG_E_INVALIDPOINTER,
    // NULL name STG_E_INVALIDNAME, reserved STG_E_INVALIDPARAMETER, bad STGM or not
    // SHARE_EXCLUSIVE STG_E_INVALIDFLAG, reverted, DELETEONRELEASE/TRANSACTED
    // STG_E_INVALIDFUNCTION; a direct parent: READ or a wider access STG_E_ACCESSDENIED;
    // existing: STGM_CREATE replaces it, else STG_E_FILEALREADYEXISTS; over 31 chars
    // STG_E_INVALIDNAME)
    #[win32_derive::dllexport]
    pub fn CreateStream(
        ctx: &mut Context,
        this: u32,
        pwcsName: u32,
        grfMode: u32,
        reserved1: u32,
        reserved2: u32,
        ppstm: u32,
    ) -> u32 {
        if ppstm == 0 {
            return STG_E_INVALIDPOINTER;
        }
        put32(ctx, ppstm, 0);
        let Some(name) = (if pwcsName != 0 {
            wstr(ctx, pwcsName)
        } else {
            None
        }) else {
            return STG_E_INVALIDNAME;
        };
        if reserved1 != 0 || reserved2 != 0 {
            return STG_E_INVALIDPARAMETER;
        }
        if !valid_stgm(grfMode) || share(grfMode) != STGM_SHARE_EXCLUSIVE {
            return STG_E_INVALIDFLAG;
        }
        let made = state(|s| {
            let st = stg_of(s, this)?;
            if grfMode & (STGM_DELETEONRELEASE | STGM_TRANSACTED) != 0 {
                return Err(STG_E_INVALIDFUNCTION);
            }
            if !st.own_tx() && st.entry_mode_denies(grfMode) {
                return Err(STG_E_ACCESSDENIED);
            }
            if st.mode & STGM_SIMPLE != 0 && create(grfMode) == STGM_CREATE {
                return Err(STG_E_INVALIDFLAG);
            }
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            if let Some(x) = d.cfb.find(st.entry, &name) {
                if create(grfMode) != STGM_CREATE {
                    return Err(STG_E_FILEALREADYEXISTS);
                }
                d.cfb.remove(st.entry, x);
            }
            if name_too_long(&name) {
                return Err(STG_E_INVALIDNAME);
            }
            let i = d
                .cfb
                .add(st.entry, Entry::new(name, Kind::Stream))
                .ok_or(STG_E_REVERTED)?;
            touch(s, st.doc);
            Ok((st, i))
        });
        let (st, i) = match made {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        open_stream_obj(ctx, st, i, grfMode, ppstm)
    }

    fn open_stream_obj(ctx: &mut Context, st: Stg, entry: usize, mode: u32, ppstm: u32) -> u32 {
        match new_stream_obj(
            ctx,
            Stm {
                doc: st.doc,
                generation: st.generation,
                entry,
                mode,
                pos: 0,
                refs: 1,
            },
        ) {
            Ok(obj) => {
                put32(ctx, ppstm, obj);
                0
            }
            Err(hr) => hr,
        }
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_OpenStream (NULL name or out E_INVALIDARG;
    // bad STGM or not SHARE_EXCLUSIVE STG_E_INVALIDFLAG; DELETEONRELEASE/TRANSACTED
    // STG_E_INVALIDFUNCTION; reverted; a direct parent: a wider access STG_E_INVALIDFLAG; a
    // stream already open STG_E_ACCESSDENIED; not found (or a storage) STG_E_FILENOTFOUND)
    #[win32_derive::dllexport]
    pub fn OpenStream(
        ctx: &mut Context,
        this: u32,
        pwcsName: u32,
        _reserved1: u32,
        grfMode: u32,
        _reserved2: u32,
        ppstm: u32,
    ) -> u32 {
        if pwcsName == 0 || ppstm == 0 {
            return E_INVALIDARG;
        }
        put32(ctx, ppstm, 0);
        if !valid_stgm(grfMode) || share(grfMode) != STGM_SHARE_EXCLUSIVE {
            return STG_E_INVALIDFLAG;
        }
        if grfMode & (STGM_DELETEONRELEASE | STGM_TRANSACTED) != 0 {
            return STG_E_INVALIDFUNCTION;
        }
        let Some(name) = wstr(ctx, pwcsName) else {
            return STG_E_FILENOTFOUND;
        };
        let found = state(|s| {
            let st = stg_of(s, this)?;
            if !st.own_tx() && access(grfMode) > access(st.mode) {
                return Err(STG_E_INVALIDFLAG);
            }
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            let i = d
                .cfb
                .find(st.entry, &name)
                .filter(|&i| d.cfb.get(i).is_some_and(|e| e.kind == Kind::Stream))
                .ok_or(STG_E_FILENOTFOUND)?;
            let open = s
                .stms
                .values()
                .any(|m| m.doc == st.doc && m.generation == st.generation && m.entry == i);
            if open {
                return Err(STG_E_ACCESSDENIED);
            }
            Ok((st, i))
        });
        match found {
            Ok((st, i)) => open_stream_obj(ctx, st, i, grfMode, ppstm),
            Err(hr) => hr,
        }
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_CreateStorage (NULL out
    // STG_E_INVALIDPOINTER, a SIMPLE parent STG_E_INVALIDFUNCTION, NULL name STG_E_INVALIDNAME,
    // bad STGM or DELETEONRELEASE STG_E_INVALIDFLAG, reverted, a direct parent: wider access
    // STG_E_ACCESSDENIED; existing: STGM_CREATE (not on a direct READ parent) replaces it, else
    // STG_E_FILEALREADYEXISTS; a direct READ parent STG_E_ACCESSDENIED; over 31 chars
    // STG_E_INVALIDNAME; then OpenStorage)
    #[win32_derive::dllexport]
    pub fn CreateStorage(
        ctx: &mut Context,
        this: u32,
        pwcsName: u32,
        grfMode: u32,
        _reserved1: u32,
        _reserved2: u32,
        ppstg: u32,
    ) -> u32 {
        if ppstg == 0 {
            return STG_E_INVALIDPOINTER;
        }
        put32(ctx, ppstg, 0);
        let simple = state(|s| {
            s.stgs
                .get(&this)
                .is_some_and(|st| st.mode & STGM_SIMPLE != 0)
        });
        if simple {
            return STG_E_INVALIDFUNCTION;
        }
        let Some(name) = (if pwcsName != 0 {
            wstr(ctx, pwcsName)
        } else {
            None
        }) else {
            return STG_E_INVALIDNAME;
        };
        if !valid_stgm(grfMode) || grfMode & STGM_DELETEONRELEASE != 0 {
            return STG_E_INVALIDFLAG;
        }
        let made = state(|s| {
            let st = stg_of(s, this)?;
            let tx = st.own_tx();
            if !tx && access(grfMode) > access(st.mode) {
                return Err(STG_E_ACCESSDENIED);
            }
            let read_only = !tx && access(st.mode) == STGM_READ;
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            match d.cfb.find(st.entry, &name) {
                Some(x) if create(grfMode) == STGM_CREATE && !read_only => {
                    d.cfb.remove(st.entry, x);
                }
                Some(_) => return Err(STG_E_FILEALREADYEXISTS),
                None if read_only => return Err(STG_E_ACCESSDENIED),
                None => {}
            }
            if name_too_long(&name) {
                return Err(STG_E_INVALIDNAME);
            }
            d.cfb
                .add(st.entry, Entry::new(name, Kind::Storage))
                .ok_or(STG_E_REVERTED)?;
            touch(s, st.doc);
            Ok(())
        });
        if let Err(hr) = made {
            return hr;
        }
        OpenStorage(ctx, this, pwcsName, 0, grfMode, 0, 0, ppstg)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_OpenStorage (NULL name or out E_INVALIDARG,
    // a SIMPLE parent STG_E_INVALIDFUNCTION, snbExclude STG_E_INVALIDPARAMETER, bad STGM
    // STG_E_INVALIDFLAG; not SHARE_EXCLUSIVE, DELETEONRELEASE or PRIORITY STG_E_INVALIDFUNCTION;
    // reverted; a direct parent: wider access STG_E_ACCESSDENIED; open already
    // STG_E_ACCESSDENIED; not found (or a stream) STG_E_FILENOTFOUND)
    #[win32_derive::dllexport]
    pub fn OpenStorage(
        ctx: &mut Context,
        this: u32,
        pwcsName: u32,
        _pstgPriority: u32,
        grfMode: u32,
        snbExclude: u32,
        _reserved: u32,
        ppstg: u32,
    ) -> u32 {
        if pwcsName == 0 || ppstg == 0 {
            return E_INVALIDARG;
        }
        put32(ctx, ppstg, 0);
        let simple = state(|s| {
            s.stgs
                .get(&this)
                .is_some_and(|st| st.mode & STGM_SIMPLE != 0)
        });
        if simple {
            return STG_E_INVALIDFUNCTION;
        }
        if snbExclude != 0 {
            return STG_E_INVALIDPARAMETER;
        }
        if !valid_stgm(grfMode) {
            return STG_E_INVALIDFLAG;
        }
        if share(grfMode) != STGM_SHARE_EXCLUSIVE
            || grfMode & (STGM_DELETEONRELEASE | STGM_PRIORITY) != 0
        {
            return STG_E_INVALIDFUNCTION;
        }
        let Some(name) = wstr(ctx, pwcsName) else {
            return STG_E_FILENOTFOUND;
        };
        let found = state(|s| {
            let st = stg_of(s, this)?;
            if !st.own_tx() && access(grfMode) > access(st.mode) {
                return Err(STG_E_ACCESSDENIED);
            }
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            let i = d
                .cfb
                .find(st.entry, &name)
                .filter(|&i| d.cfb.get(i).is_some_and(|e| e.kind != Kind::Stream))
                .ok_or(STG_E_FILENOTFOUND)?;
            let open = s
                .stgs
                .values()
                .any(|o| o.doc == st.doc && o.generation == st.generation && o.entry == i);
            if open {
                return Err(STG_E_ACCESSDENIED);
            }
            Ok((st, i))
        });
        let (st, i) = match found {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        if grfMode & STGM_TRANSACTED != 0 {
            crate::faked::faked!(
                kind: "flag",
                "ole32",
                "IStorage::OpenStorage STGM_TRANSACTED: the substorage isn't isolated (its changes are the parent's at once)"
            );
        }
        match new_storage_obj(
            ctx,
            Stg {
                doc: st.doc,
                generation: st.generation,
                entry: i,
                mode: grfMode,
                root: false,
                refs: 1,
            },
        ) {
            Ok(obj) => {
                put32(ctx, ppstg, obj);
                0
            }
            Err(hr) => hr,
        }
    }

    /// The names in an SNB (a NULL-terminated array of LPOLESTR).
    fn snb_names(ctx: &Context, snb: u32) -> Vec<Vec<u16>> {
        let mut v = Vec::new();
        if snb == 0 {
            return v;
        }
        for i in 0..256u32 {
            let Some(p) = get32(ctx, snb.wrapping_add(i.wrapping_mul(4))) else {
                break;
            };
            if p == 0 {
                break;
            }
            if let Some(n) = wstr(ctx, p) {
                v.push(n);
            }
        }
        v
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_CopyTo (NULL destination
    // STG_E_INVALIDPOINTER; IID_IStorage/IID_IStream in rgiidExclude leave out storages/streams,
    // snbExclude names; the class too; streams replace, storages merge)
    #[win32_derive::dllexport]
    pub fn CopyTo(
        ctx: &mut Context,
        this: u32,
        ciidExclude: u32,
        rgiidExclude: u32,
        snbExclude: u32,
        pstgDest: u32,
    ) -> u32 {
        if pstgDest == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let mut skip_storages = false;
        let mut skip_streams = false;
        for i in 0..ciidExclude.min(64) {
            match iid_at(ctx, rgiidExclude.wrapping_add(i.wrapping_mul(16))) {
                Some(g) if g == IID_ISTORAGE => skip_storages = true,
                Some(g) if g == IID_ISTREAM => skip_streams = true,
                _ => {}
            }
        }
        let excluded = snb_names(ctx, snbExclude);
        if !is_storage(pstgDest) {
            crate::faked::faked!(
                kind: "refused",
                "ole32",
                "IStorage::CopyTo into a program's own IStorage: STG_E_INVALIDFUNCTION"
            );
            return STG_E_INVALIDFUNCTION;
        }
        state(|s| {
            let src = stg_of(s, this)?;
            let dst = stg_of(s, pstgDest)?;
            let from = s
                .doc(src.doc, src.generation)
                .ok_or(STG_E_REVERTED)?
                .cfb
                .clone();
            let skipped = |e: &Entry| {
                (e.kind == Kind::Stream && skip_streams)
                    || (e.kind != Kind::Stream && skip_storages)
                    || excluded
                        .iter()
                        .any(|n| cfb::name_cmp(n, &e.name) == std::cmp::Ordering::Equal)
            };
            // Into itself or its own subtree: STG_E_ACCESSDENIED, unless the child holding the
            // destination is excluded (Wine: test_copyto_recursive).
            if src.doc == dst.doc
                && (dst.entry == src.entry
                    || sorted_children(&from, src.entry).into_iter().any(|c| {
                        within(&from, c, dst.entry) && from.get(c).is_some_and(|e| !skipped(e))
                    }))
            {
                return Err(STG_E_ACCESSDENIED);
            }
            // A direct read-only destination: STG_E_ACCESSDENIED, nothing copied (Wine: its
            // SetClass fails, then the first copy).
            if !dst.own_tx() && access(dst.mode) == STGM_READ {
                return Err(STG_E_ACCESSDENIED);
            }
            let to = &mut s.doc(dst.doc, dst.generation).ok_or(STG_E_REVERTED)?.cfb;
            let root = from.get(src.entry).ok_or(STG_E_REVERTED)?;
            if let Some(d) = to.get_mut(dst.entry) {
                d.clsid = root.clsid;
            }
            for c in sorted_children(&from, src.entry) {
                let Some(e) = from.get(c) else { continue };
                if skipped(e) {
                    continue;
                }
                let name = e.name.clone();
                copy_entry(&from, c, to, dst.entry, &name, skip_streams)
                    .ok_or(STG_E_INSUFFICIENTMEMORY)?;
            }
            touch(s, dst.doc);
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_MoveElementTo (NULL name or destination
    // STG_E_INVALIDPOINTER; STGMOVE_COPY copies, STGMOVE_MOVE copies then destroys the source;
    // not found STG_E_FILENOTFOUND)
    #[win32_derive::dllexport]
    pub fn MoveElementTo(
        ctx: &mut Context,
        this: u32,
        pwcsName: u32,
        pstgDest: u32,
        pwcsNewName: u32,
        grfFlags: u32,
    ) -> u32 {
        if pwcsName == 0 || pstgDest == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let (Some(name), Some(new_name)) = (wstr(ctx, pwcsName), wstr(ctx, pwcsNewName)) else {
            return STG_E_INVALIDNAME;
        };
        if !is_storage(pstgDest) {
            crate::faked::faked!(
                kind: "refused",
                "ole32",
                "IStorage::MoveElementTo into a program's own IStorage: STG_E_INVALIDFUNCTION"
            );
            return STG_E_INVALIDFUNCTION;
        }
        if name_too_long(&new_name) {
            return STG_E_INVALIDNAME;
        }
        state(|s| {
            let src = stg_of(s, this)?;
            let dst = stg_of(s, pstgDest)?;
            let from = s
                .doc(src.doc, src.generation)
                .ok_or(STG_E_REVERTED)?
                .cfb
                .clone();
            let i = from.find(src.entry, &name).ok_or(STG_E_FILENOTFOUND)?;
            // The destination is the element itself, or lies under it: copying would replace
            // (or nest into) the source, and the move would then destroy it.
            if src.doc == dst.doc
                && (within(&from, i, dst.entry) || from.find(dst.entry, &new_name) == Some(i))
            {
                return Err(STG_E_ACCESSDENIED);
            }
            {
                let to = &mut s.doc(dst.doc, dst.generation).ok_or(STG_E_REVERTED)?.cfb;
                copy_entry(&from, i, to, dst.entry, &new_name, false)
                    .ok_or(STG_E_INSUFFICIENTMEMORY)?;
            }
            touch(s, dst.doc);
            if grfFlags & STGMOVE_COPY == 0 {
                let d = s.doc(src.doc, src.generation).ok_or(STG_E_REVERTED)?;
                if let Some(j) = d.cfb.find(src.entry, &name) {
                    d.cfb.remove(src.entry, j);
                }
                touch(s, src.doc);
            }
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_Commit / TransactedSnapshotImpl_Commit (the
    // root writes the docfile; a substorage's commit is its parent's at once here)
    #[win32_derive::dllexport]
    pub fn Commit(ctx: &mut Context, this: u32, _grfCommitFlags: u32) -> u32 {
        let st = match state(|s| stg_of(s, this)) {
            Ok(st) => st,
            Err(hr) => return hr,
        };
        let (tx, dirty) = state(|s| {
            s.doc(st.doc, st.generation)
                .map_or((false, false), |d| (d.transacted, d.dirty))
        });
        if (st.root || !tx) && dirty {
            return flush(ctx, st.doc);
        }
        0
    }

    // Wine: dlls/ole32/storage32.c TransactedSnapshotImpl_Revert (the root of a transacted
    // docfile re-reads it: what's open under it is reverted); direct mode: nothing to undo (S_OK)
    #[win32_derive::dllexport]
    pub fn Revert(ctx: &mut Context, this: u32) -> u32 {
        let st = match state(|s| stg_of(s, this)) {
            Ok(st) => st,
            Err(hr) => return hr,
        };
        let tx = state(|s| transacted(s, st.doc));
        if !tx {
            return 0;
        }
        if !st.root {
            crate::faked::faked!(
                kind: "faked",
                "ole32",
                "IStorage::Revert on a substorage of a transacted docfile: S_OK, nothing undone (revert the root)"
            );
            return 0;
        }
        let hr = reload(ctx, st.doc);
        if hr == 0 {
            // The root itself stays usable at the new generation.
            state(|s| {
                let generation = s.docs.get(&st.doc).map(|d| d.generation);
                if let (Some(g), Some(me)) = (generation, s.stgs.get_mut(&this)) {
                    me.generation = g;
                }
            });
        }
        hr
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_EnumElements (NULL out E_INVALIDARG,
    // reverted)
    #[win32_derive::dllexport]
    pub fn EnumElements(
        ctx: &mut Context,
        this: u32,
        _reserved1: u32,
        _reserved2: u32,
        _reserved3: u32,
        ppenum: u32,
    ) -> u32 {
        if ppenum == 0 {
            return E_INVALIDARG;
        }
        let st = match state(|s| stg_of(s, this)) {
            Ok(st) => st,
            Err(hr) => return hr,
        };
        match new_enum_obj(
            ctx,
            Enm {
                doc: st.doc,
                generation: st.generation,
                entry: st.entry,
                pos: 0,
                refs: 1,
            },
        ) {
            Ok(obj) => {
                put32(ctx, ppenum, obj);
                0
            }
            Err(hr) => {
                put32(ctx, ppenum, 0);
                hr
            }
        }
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_DestroyElement (NULL name
    // STG_E_INVALIDPOINTER, reverted, a direct READ storage STG_E_ACCESSDENIED, not found
    // STG_E_FILENOTFOUND)
    #[win32_derive::dllexport]
    pub fn DestroyElement(ctx: &mut Context, this: u32, pwcsName: u32) -> u32 {
        if pwcsName == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let name = wstr(ctx, pwcsName).unwrap_or_default();
        state(|s| {
            let st = stg_of(s, this)?;
            if !st.own_tx() && access(st.mode) == STGM_READ {
                return Err(STG_E_ACCESSDENIED);
            }
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            let i = d.cfb.find(st.entry, &name).ok_or(STG_E_FILENOTFOUND)?;
            d.cfb.remove(st.entry, i);
            touch(s, st.doc);
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_RenameElement (reverted; over 31 chars
    // STG_E_INVALIDNAME; the new name taken STG_E_FILEALREADYEXISTS; the element open
    // STG_E_ACCESSDENIED; not found STG_E_FILENOTFOUND)
    #[win32_derive::dllexport]
    pub fn RenameElement(ctx: &mut Context, this: u32, pwcsOldName: u32, pwcsNewName: u32) -> u32 {
        let old = wstr(ctx, pwcsOldName).unwrap_or_default();
        let new = wstr(ctx, pwcsNewName).unwrap_or_default();
        state(|s| {
            let st = stg_of(s, this)?;
            if name_too_long(&new) {
                return Err(STG_E_INVALIDNAME);
            }
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            if d.cfb.find(st.entry, &new).is_some() {
                return Err(STG_E_FILEALREADYEXISTS);
            }
            let i = d.cfb.find(st.entry, &old).ok_or(STG_E_FILENOTFOUND)?;
            let open = s
                .stms
                .values()
                .any(|m| m.doc == st.doc && m.generation == st.generation && m.entry == i)
                || s.stgs
                    .values()
                    .any(|o| o.doc == st.doc && o.generation == st.generation && o.entry == i);
            if open {
                return Err(STG_E_ACCESSDENIED);
            }
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            if let Some(e) = d.cfb.get_mut(i) {
                e.name = new;
            }
            touch(s, st.doc);
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_SetElementTimes (a FIXME there: S_OK, nothing
    // set), as here.
    #[win32_derive::dllexport]
    pub fn SetElementTimes(
        _ctx: &mut Context,
        _this: u32,
        _pwcsName: u32,
        _pctime: u32,
        _patime: u32,
        _pmtime: u32,
    ) -> u32 {
        crate::faked::faked!(
            kind: "stub",
            "ole32",
            "IStorage::SetElementTimes: S_OK, no time set (as Wine)"
        );
        0
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_SetClass (reverted; the entry's CLSID)
    #[win32_derive::dllexport]
    pub fn SetClass(ctx: &mut Context, this: u32, clsid: u32) -> u32 {
        let Some(id) = iid_at(ctx, clsid) else {
            return STG_E_INVALIDPOINTER;
        };
        state(|s| {
            let st = stg_of(s, this)?;
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            if let Some(e) = d.cfb.get_mut(st.entry) {
                e.clsid = id;
            }
            touch(s, st.doc);
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_SetStateBits (reverted; the bits under the
    // mask replaced)
    #[win32_derive::dllexport]
    pub fn SetStateBits(_ctx: &mut Context, this: u32, grfStateBits: u32, grfMask: u32) -> u32 {
        state(|s| {
            let st = stg_of(s, this)?;
            let d = s.doc(st.doc, st.generation).ok_or(STG_E_REVERTED)?;
            if let Some(e) = d.cfb.get_mut(st.entry) {
                e.state_bits = (e.state_bits & !grfMask) | (grfStateBits & grfMask);
            }
            touch(s, st.doc);
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/storage32.c StorageBaseImpl_Stat (NULL E_INVALIDARG, reverted; the
    // entry's STATSTG (the root's name is the file's), grfMode the open mode, the state bits)
    #[win32_derive::dllexport]
    pub fn Stat(ctx: &mut Context, this: u32, pstatstg: u32, grfStatFlag: u32) -> u32 {
        if pstatstg == 0 {
            return E_INVALIDARG;
        }
        let got = state(|s| {
            let st = stg_of(s, this)?;
            let d = s.docs.get(&st.doc).ok_or(STG_E_REVERTED)?;
            let e = d.cfb.get(st.entry).ok_or(STG_E_REVERTED)?.clone();
            let root_name = match (&d.backing, st.root) {
                (Backing::File { name, .. }, true) => Some(name.clone()),
                (Backing::Lock(_), true) => Some(Vec::new()),
                _ => None,
            };
            Ok((st, e, root_name))
        });
        let (st, e, root_name) = match got {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        write_statstg(ctx, pstatstg, &e, root_name.as_deref(), grfStatFlag);
        let at = super::super::statstg(ctx);
        put32(ctx, pstatstg.wrapping_add(at.mode), st.mode);
        put32(ctx, pstatstg.wrapping_add(at.state_bits), e.state_bits);
        0
    }
}

impl Stg {
    /// A direct parent refuses a stream: it's read-only, or the stream wants more access.
    /// Opened STGM_TRANSACTED itself: its access checks are skipped (Wine checks the storage's own
    /// openFlags, not its docfile's: test_readonly's READ substorage under a transacted root).
    fn own_tx(&self) -> bool {
        self.mode & STGM_TRANSACTED != 0
    }

    fn entry_mode_denies(&self, grfMode: u32) -> bool {
        access(self.mode) == STGM_READ || access(grfMode) > access(self.mode)
    }
}

/// A stream object's state and its entry's data length, or STG_E_REVERTED.
fn stm_of(s: &mut State, this: u32) -> Result<(Stm, u64), u32> {
    let m = s.stms.get(&this).copied().ok_or(E_INVALIDARG)?;
    let d = s.doc(m.doc, m.generation).ok_or(STG_E_REVERTED)?;
    let e = d.cfb.get(m.entry).ok_or(STG_E_REVERTED)?;
    Ok((m, e.data.len() as u64))
}

/// A storage's stream (Wine's StgStreamImpl): the interface is IStream, registered under its own
/// name so its builtins don't clash with the HGLOBAL stream's.
pub mod StgStream {
    use super::*;

    com_methods!(
        "StgStream",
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

    fn set_pos(this: u32, pos: u64) {
        state(|s| {
            if let Some(m) = s.stms.get_mut(&this) {
                m.pos = pos;
            }
        })
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_QueryInterface (NULL out E_INVALIDARG;
    // IUnknown, ISequentialStream, IStream)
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

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            s.stms.get_mut(&this).map_or(0, |m| {
                m.refs = m.refs.saturating_add(1);
                m.refs
            })
        })
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = state(|s| {
            let Some(m) = s.stms.get_mut(&this) else {
                return (0, false);
            };
            m.refs = m.refs.saturating_sub(1);
            if m.refs > 0 {
                return (m.refs, false);
            }
            s.stms.remove(&this);
            (0, true)
        });
        if gone {
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        refs
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Read (reverted; what's left from the position,
    // up to cb; S_OK even when short)
    #[win32_derive::dllexport]
    pub fn Read(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbRead: u32) -> u32 {
        let got = state(|s| {
            let (m, size) = stm_of(s, this)?;
            let len = size.saturating_sub(m.pos).min(u64::from(cb));
            let d = s.doc(m.doc, m.generation).ok_or(STG_E_REVERTED)?;
            let e = d.cfb.get(m.entry).ok_or(STG_E_REVERTED)?;
            let start = usize::try_from(m.pos).unwrap_or(usize::MAX);
            let end = start.saturating_add(len as usize);
            Ok((
                m.pos,
                e.data
                    .get(start..end)
                    .map(|b| b.to_vec())
                    .unwrap_or_default(),
            ))
        });
        let (pos, bytes) = match got {
            Ok(v) => v,
            Err(hr) => {
                put32(ctx, pcbRead, 0);
                return hr;
            }
        };
        if !bytes.is_empty() && !crate::guest::write_user(&mut ctx.memory, pv, &bytes) {
            put32(ctx, pcbRead, 0);
            return STG_E_INVALIDPOINTER;
        }
        let n = bytes.len() as u32;
        set_pos(this, pos.wrapping_add(u64::from(n)));
        put32(ctx, pcbRead, n);
        0
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Write (READ access STG_E_ACCESSDENIED, NULL
    // pv STG_E_INVALIDPOINTER, reverted; cb 0 S_OK; grows the stream past its end)
    #[win32_derive::dllexport]
    pub fn Write(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbWritten: u32) -> u32 {
        put32(ctx, pcbWritten, 0);
        let mode = state(|s| s.stms.get(&this).map(|m| m.mode));
        let Some(mode) = mode else {
            return E_INVALIDARG;
        };
        if !matches!(access(mode), STGM_WRITE | STGM_READWRITE) {
            return STG_E_ACCESSDENIED;
        }
        if pv == 0 {
            return STG_E_INVALIDPOINTER;
        }
        if let Err(hr) = state(|s| stm_of(s, this)) {
            return hr;
        }
        if cb == 0 {
            return 0;
        }
        let Some(src) = crate::guest::bytes(&ctx.memory, pv, cb as usize).map(|b| b.to_vec())
        else {
            return STG_E_INVALIDPOINTER;
        };
        let r = state(|s| {
            let (m, _) = stm_of(s, this)?;
            let end = m.pos.saturating_add(u64::from(cb));
            if end > MAX_SIZE {
                return Err(STG_E_MEDIUMFULL);
            }
            let d = s.doc(m.doc, m.generation).ok_or(STG_E_REVERTED)?;
            let e = d.cfb.get_mut(m.entry).ok_or(STG_E_REVERTED)?;
            let start = m.pos as usize;
            let end = end as usize;
            if e.data.len() < end {
                e.data.resize(end, 0);
            }
            if let Some(dst) = e.data.get_mut(start..end) {
                for (a, b) in dst.iter_mut().zip(&src) {
                    *a = *b;
                }
            }
            touch(s, m.doc);
            Ok(end as u64)
        });
        match r {
            Ok(end) => {
                set_pos(this, end);
                put32(ctx, pcbWritten, cb);
                0
            }
            Err(hr) => hr,
        }
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Seek (reverted; SET from 0, CUR from the
    // position, END from the size, other origins STG_E_INVALIDFUNCTION; the new position
    // written when asked for)
    #[win32_derive::dllexport]
    pub fn Seek(
        ctx: &mut Context,
        this: u32,
        dlibMove: u64,
        dwOrigin: u32,
        plibNewPosition: u32,
    ) -> u32 {
        let (m, size) = match state(|s| stm_of(s, this)) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let base = match dwOrigin {
            0 => 0,
            1 => m.pos,
            2 => size,
            _ => return STG_E_INVALIDFUNCTION,
        };
        let pos = base.wrapping_add(dlibMove);
        set_pos(this, pos);
        put64(ctx, plibNewPosition, pos);
        0
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_SetSize (reverted; a high part
    // STG_E_INVALIDFUNCTION; no write access STG_E_ACCESSDENIED)
    #[win32_derive::dllexport]
    pub fn SetSize(_ctx: &mut Context, this: u32, libNewSize: u64) -> u32 {
        state(|s| {
            let (m, _) = stm_of(s, this)?;
            let Ok(size_lo) = u32::try_from(libNewSize) else {
                return Err(STG_E_INVALIDFUNCTION);
            };
            if m.mode & (STGM_WRITE | STGM_READWRITE) == 0 {
                return Err(STG_E_ACCESSDENIED);
            }
            if u64::from(size_lo) > MAX_SIZE {
                return Err(STG_E_MEDIUMFULL);
            }
            let d = s.doc(m.doc, m.generation).ok_or(STG_E_REVERTED)?;
            let e = d.cfb.get_mut(m.entry).ok_or(STG_E_REVERTED)?;
            e.data.resize(size_lo as usize, 0);
            touch(s, m.doc);
            Ok(())
        })
        .err()
        .unwrap_or(0)
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_CopyTo (reverted; NULL destination
    // STG_E_INVALIDPOINTER; Read then the destination's Write, up to cb; a short write
    // STG_E_MEDIUMFULL; the counts written when asked for)
    #[win32_derive::dllexport]
    pub fn CopyTo(
        ctx: &mut Context,
        this: u32,
        pstm: u32,
        cb: u64,
        pcbRead: u32,
        pcbWritten: u32,
    ) -> u32 {
        let (m, size) = match state(|s| stm_of(s, this)) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        if pstm == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let n = size.saturating_sub(m.pos).min(cb).min(MAX_SIZE) as u32;
        let Some(buf) = alloc(ctx, (n as usize).saturating_add(8), None) else {
            return STG_E_INSUFFICIENTMEMORY;
        };
        let pr = buf.wrapping_add(n);
        let pw = pr.wrapping_add(4);
        let mut hr = Read(ctx, this, buf, n, pr);
        let read = get32(ctx, pr).unwrap_or(0);
        let mut written = 0;
        if hr == 0 {
            hr = if is_stream(pstm) {
                Write(ctx, pstm, buf, read, pw)
            } else {
                super::super::stream_write(ctx, pstm, buf, read, pw)
            };
            written = get32(ctx, pw).unwrap_or(0);
            if hr == 0 && written != read {
                hr = STG_E_MEDIUMFULL;
            }
        }
        free(ctx, buf);
        put64(ctx, pcbRead, u64::from(read));
        put64(ctx, pcbWritten, u64::from(written));
        hr
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Commit (reverted; the parent's flush: written
    // with the docfile here)
    #[win32_derive::dllexport]
    pub fn Commit(_ctx: &mut Context, this: u32, _grfCommitFlags: u32) -> u32 {
        state(|s| stm_of(s, this)).err().unwrap_or(0)
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Revert (S_OK)
    #[win32_derive::dllexport]
    pub fn Revert(_ctx: &mut Context, _this: u32) -> u32 {
        0
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_LockRegion (reverted; E_NOTIMPL)
    #[win32_derive::dllexport]
    pub fn LockRegion(
        _ctx: &mut Context,
        this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        state(|s| stm_of(s, this)).err().unwrap_or(E_NOTIMPL)
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_UnlockRegion (reverted; E_NOTIMPL)
    #[win32_derive::dllexport]
    pub fn UnlockRegion(
        _ctx: &mut Context,
        this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        state(|s| stm_of(s, this)).err().unwrap_or(E_NOTIMPL)
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Stat (NULL STG_E_INVALIDPOINTER, reverted;
    // the entry's STATSTG, grfMode the stream's open mode)
    #[win32_derive::dllexport]
    pub fn Stat(ctx: &mut Context, this: u32, pstatstg: u32, grfStatFlag: u32) -> u32 {
        if pstatstg == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let got = state(|s| {
            let (m, _) = stm_of(s, this)?;
            let d = s.doc(m.doc, m.generation).ok_or(STG_E_REVERTED)?;
            Ok((m, d.cfb.get(m.entry).ok_or(STG_E_REVERTED)?.clone()))
        });
        let (m, e) = match got {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        write_statstg(ctx, pstatstg, &e, None, grfStatFlag);
        let at = super::super::statstg(ctx).mode;
        put32(ctx, pstatstg.wrapping_add(at), m.mode);
        0
    }

    // Wine: dlls/ole32/stg_stream.c StgStreamImpl_Clone (reverted; NULL out
    // STG_E_INVALIDPOINTER; the same entry at the same position)
    #[win32_derive::dllexport]
    pub fn Clone(ctx: &mut Context, this: u32, ppstm: u32) -> u32 {
        let (m, _) = match state(|s| stm_of(s, this)) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        if ppstm == 0 {
            return STG_E_INVALIDPOINTER;
        }
        match new_stream_obj(ctx, Stm { refs: 1, ..m }) {
            Ok(obj) => {
                put32(ctx, ppstm, obj);
                0
            }
            Err(hr) => {
                put32(ctx, ppstm, 0);
                hr
            }
        }
    }
}

pub mod IEnumSTATSTG {
    use super::*;

    com_methods!(
        "IEnumSTATSTG",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Next",
            "Skip",
            "Reset",
            "Clone"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// The enumerator, and the sorted children of its storage, or STG_E_REVERTED.
    fn list(this: u32) -> Result<(Enm, Vec<Entry>), u32> {
        state(|s| {
            let en = s.enms.get(&this).copied().ok_or(E_INVALIDARG)?;
            let d = s.doc(en.doc, en.generation).ok_or(STG_E_REVERTED)?;
            // Its storage destroyed: reverted (Wine: test_substorage_enum).
            d.cfb.get(en.entry).ok_or(STG_E_REVERTED)?;
            let v = sorted_children(&d.cfb, en.entry)
                .into_iter()
                .filter_map(|i| d.cfb.get(i).cloned())
                .collect();
            Ok((en, v))
        })
    }

    fn set_pos(this: u32, pos: usize) {
        state(|s| {
            if let Some(e) = s.enms.get_mut(&this) {
                e.pos = pos;
            }
        })
    }

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_QueryInterface (NULL out E_INVALIDARG;
    // IUnknown, IEnumSTATSTG)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_INVALIDARG;
        }
        match iid_at(ctx, riid) {
            Some(i) if i == IID_IUNKNOWN || i == IID_IENUMSTATSTG => {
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

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            s.enms.get_mut(&this).map_or(0, |e| {
                e.refs = e.refs.saturating_add(1);
                e.refs
            })
        })
    }

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (refs, gone) = state(|s| {
            let Some(e) = s.enms.get_mut(&this) else {
                return (0, false);
            };
            e.refs = e.refs.saturating_sub(1);
            if e.refs > 0 {
                return (e.refs, false);
            }
            s.enms.remove(&this);
            (0, true)
        });
        if gone {
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        refs
    }

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_Next (NULL rgelt, or NULL pceltFetched with
    // celt != 1, E_INVALIDARG; reverted; fewer than celt S_FALSE)
    #[win32_derive::dllexport]
    pub fn Next(ctx: &mut Context, this: u32, celt: u32, rgelt: u32, pceltFetched: u32) -> u32 {
        if rgelt == 0 || (celt != 1 && pceltFetched == 0) {
            return E_INVALIDARG;
        }
        let (en, v) = match list(this) {
            Ok(x) => x,
            Err(hr) => return hr,
        };
        let stride = super::super::statstg(ctx).size;
        let mut n = 0u32;
        let mut pos = en.pos;
        while n < celt {
            let p = rgelt.wrapping_add(n.wrapping_mul(stride));
            let Some(e) = v.get(pos) else {
                // Wine zeroes the STATSTG it found nothing for.
                super::super::clear_statstg(ctx, p);
                break;
            };
            write_statstg(ctx, p, e, None, 0);
            n = n.wrapping_add(1);
            pos = pos.saturating_add(1);
        }
        set_pos(this, pos);
        put32(ctx, pceltFetched, n);
        if n == celt { 0 } else { S_FALSE }
    }

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_Skip (reverted; fewer than celt S_FALSE)
    #[win32_derive::dllexport]
    pub fn Skip(_ctx: &mut Context, this: u32, celt: u32) -> u32 {
        let (en, v) = match list(this) {
            Ok(x) => x,
            Err(hr) => return hr,
        };
        let left = v.len().saturating_sub(en.pos);
        let n = left.min(celt as usize);
        set_pos(this, en.pos.saturating_add(n));
        if n == celt as usize { 0 } else { S_FALSE }
    }

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_Reset (reverted; back to the start)
    #[win32_derive::dllexport]
    pub fn Reset(_ctx: &mut Context, this: u32) -> u32 {
        match list(this) {
            Ok(_) => {
                set_pos(this, 0);
                0
            }
            Err(hr) => hr,
        }
    }

    // Wine: dlls/ole32/storage32.c IEnumSTATSTGImpl_Clone (NULL out E_INVALIDARG, reverted;
    // a new enumerator at the same position)
    #[win32_derive::dllexport]
    pub fn Clone(ctx: &mut Context, this: u32, ppenum: u32) -> u32 {
        if ppenum == 0 {
            return E_INVALIDARG;
        }
        let (en, _) = match list(this) {
            Ok(x) => x,
            Err(hr) => return hr,
        };
        match new_enum_obj(ctx, Enm { refs: 1, ..en }) {
            Ok(obj) => {
                put32(ctx, ppenum, obj);
                0
            }
            Err(hr) => {
                put32(ctx, ppenum, 0);
                hr
            }
        }
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests_storage_ex.rs"]
mod tests_storage_ex;
