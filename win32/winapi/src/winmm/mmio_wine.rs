// SPDX-License-Identifier: LGPL-2.1-or-later
//! The mmio* API (multimedia file I/O: buffered reads and writes, RIFF chunks, I/O procedures),
//! ported from Wine 12's dlls/winmm/mmio.c (Copyright the Wine project authors; LGPL-2.1-or-later)
//! and kept in this file so it can be replaced as a unit.
//!
//! As in Wine, each open file is an MMIOINFO (here in guest memory, as I/O procedures the program
//! installs are handed a pointer to it), an I/O procedure and an optional buffer. The built-in
//! procedures are DOS (files, through kernel32) and MEM (a buffer the caller gives: reads and
//! writes go straight to it, so pointers mmioGetInfo hands out point into the caller's memory).
// provenance-file: wine-port dlls/winmm/mmio.c (LGPL-2.1-or-later)

use runtime::Context;

use crate::kernel32;

const MMSYSERR_NOERROR: u32 = 0;
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALPARAM: u32 = 11;
const MMIOERR_FILENOTFOUND: u32 = 257;
const MMIOERR_OUTOFMEMORY: u32 = 258;
const MMIOERR_CANNOTOPEN: u32 = 259;
const MMIOERR_CANNOTWRITE: u32 = 262;
const MMIOERR_CHUNKNOTFOUND: u32 = 265;
const MMIOERR_UNBUFFERED: u32 = 266;

const MMIO_WRITE: u32 = 1;
const MMIO_READ: u32 = 0;
const MMIO_CREATE: u32 = 0x1000;
const MMIO_PARSE: u32 = 0x100;
const MMIO_EXIST: u32 = 0x4000;
const MMIO_ALLOCBUF: u32 = 0x10000;
const MMIO_GETTEMP: u32 = 0x20000;
const MMIO_DIRTY: u32 = 0x1000_0000;
const MMIO_FHOPEN: u32 = 0x10;
const MMIO_EMPTYBUF: u32 = 0x10;
const MMIO_TOUPPER: u32 = 0x10;
const MMIO_INSTALLPROC: u32 = 0x10000;
const MMIO_REMOVEPROC: u32 = 0x20000;
const MMIO_FINDPROC: u32 = 0x40000;
const MMIO_FINDCHUNK: u32 = 0x10;
const MMIO_FINDRIFF: u32 = 0x20;
const MMIO_FINDLIST: u32 = 0x40;
const MMIO_CREATERIFF: u32 = 0x20;
const MMIO_CREATELIST: u32 = 0x40;
const MMIO_DEFAULTBUFFER: u32 = 8192;

const MMIOM_READ: u32 = 0;
const MMIOM_WRITE: u32 = 1;
const MMIOM_SEEK: u32 = 2;
const MMIOM_OPEN: u32 = 3;
const MMIOM_CLOSE: u32 = 4;
const MMIOM_WRITEFLUSH: u32 = 5;
const MMIOM_RENAME: u32 = 6;
const MMIOM_USER: u32 = 0x8000;

const SEEK_SET: i32 = 0;
const SEEK_CUR: i32 = 1;
const SEEK_END: i32 = 2;

const FOURCC_DOS: u32 = u32::from_le_bytes(*b"DOS ");
const FOURCC_MEM: u32 = u32::from_le_bytes(*b"MEM ");
const FOURCC_RIFF: u32 = u32::from_le_bytes(*b"RIFF");
const FOURCC_LIST: u32 = u32::from_le_bytes(*b"LIST");
const HFILE_ERROR: u32 = u32::MAX;

/// MMIOINFO's fields, by offset.
mod info {
    pub const FLAGS: u32 = 0;
    pub const FCC_IOPROC: u32 = 4;
    pub const IOPROC: u32 = 8;
    pub const ERROR_RET: u32 = 12;
    pub const CCH_BUFFER: u32 = 20;
    pub const PCH_BUFFER: u32 = 24;
    pub const PCH_NEXT: u32 = 28;
    pub const PCH_END_READ: u32 = 32;
    pub const PCH_END_WRITE: u32 = 36;
    pub const BUF_OFFSET: u32 = 40;
    pub const DISK_OFFSET: u32 = 44;
    pub const ADW_INFO: u32 = 48;
    pub const HMMIO: u32 = 68;
    pub const SIZE: u32 = 72;
}

/// An I/O procedure: one of the built-in two, or one the program installed (its address).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Proc {
    Dos,
    Mem,
    Guest(u32),
}

impl Proc {
    /// The address an MMIOINFO's pIOProc shows: the program's own, or 0 for a built-in one (they
    /// have no guest address here).
    fn addr(self) -> u32 {
        match self {
            Proc::Guest(a) => a,
            _ => 0,
        }
    }
}

/// An entry of Wine's IOProcList: the four-character code, the procedure and its open files.
struct IoProcEntry {
    fcc: u32,
    proc_: Proc,
    count: u32,
}

/// An open file (Wine's WINE_MMIO).
struct Mmio {
    handle: u32,
    /// Its MMIOINFO (dwords, by the offsets of `info`/4). Kept here; a program's I/O procedure
    /// is handed a guest copy (`guest_info`), copied back after the call.
    info: [u32; 18],
    /// The guest MMIOINFO a program's I/O procedure is given (allocated on its first call).
    guest_info: u32,
    proc_: Proc,
    /// The procedure was installed for this open only (pIOProc given to mmioOpen).
    tmp_proc: bool,
    buffer_loaded: bool,
    file_size: u32,
}

#[derive(Default)]
struct State {
    procs: Vec<IoProcEntry>,
    files: Vec<Mmio>,
    counter: u16,
    heap: Option<crate::heap::Heap>,
    /// Per-thread 8-byte guest scratch block (first 4 bytes for `dos_proc` transferred byte count,
    /// second 4 bytes for `mmioAscend` chunk-size fixup), keyed by `(memory base, ThreadId)` so
    /// hot reads/writes never allocate/free a guest heap block per call.
    scratch: Vec<((usize, std::thread::ThreadId), u32)>,
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "winmm::mmio::STATE");
    let mut guard = STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = guard.get_or_insert_with(|| State {
        // Wine's defaultProcs: DOS first, then MEM.
        procs: vec![
            IoProcEntry {
                fcc: FOURCC_MEM,
                proc_: Proc::Mem,
                count: 0,
            },
            IoProcEntry {
                fcc: FOURCC_DOS,
                proc_: Proc::Dos,
                count: 0,
            },
        ],
        ..Default::default()
    });
    f(state)
}

// ---- guest memory helpers

fn rd(ctx: &Context, addr: u32) -> u32 {
    crate::Ptr::<u32>::new(addr).read(&ctx.memory).unwrap_or(0)
}

fn wr(ctx: &mut Context, addr: u32, v: u32) {
    crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes());
}

/// A field of open file `h`'s MMIOINFO (0 for a handle that isn't open).
fn iget(h: u32, field: u32) -> u32 {
    with_state(|s| {
        s.files
            .iter()
            .find(|f| f.handle == h)
            .and_then(|f| f.info.get((field >> 2) as usize).copied())
            .unwrap_or(0)
    })
}

fn iset(h: u32, field: u32, v: u32) {
    with_state(|s| {
        if let Some(d) = s
            .files
            .iter_mut()
            .find(|f| f.handle == h)
            .and_then(|f| f.info.get_mut((field >> 2) as usize))
        {
            *d = v;
        }
    });
}

/// The MMIOINFO of open file `h` as guest bytes.
fn info_bytes(h: u32) -> Option<Vec<u8>> {
    with_state(|s| {
        let f = s.files.iter().find(|f| f.handle == h)?;
        Some(f.info.iter().flat_map(|d| d.to_le_bytes()).collect())
    })
}

/// The MMIOINFO of open file `h` replaced from guest memory at `addr`; false if it isn't there.
fn info_from_guest(ctx: &Context, h: u32, addr: u32) -> bool {
    let Some(b) = crate::guest::bytes(&ctx.memory, addr, info::SIZE as usize) else {
        return false;
    };
    let mut words = [0u32; 18];
    for (w, c) in words.iter_mut().zip(b.chunks_exact(4)) {
        *w = c.iter().rev().fold(0, |a, &x| (a << 8) | u32::from(x));
    }
    with_state(|s| {
        if let Some(f) = s.files.iter_mut().find(|f| f.handle == h) {
            f.info = words;
        }
    });
    true
}

fn get(ctx: &Context, mi: u32, field: u32) -> u32 {
    rd(ctx, mi.wrapping_add(field))
}

fn set(ctx: &mut Context, mi: u32, field: u32, v: u32) {
    wr(ctx, mi.wrapping_add(field), v);
}

/// memcpy within guest memory; false if either range isn't there.
fn copy(ctx: &mut Context, dst: u32, src: u32, n: u32) -> bool {
    if n == 0 {
        return true;
    }
    let Some(bytes) = crate::guest::bytes(&ctx.memory, src, n as usize).map(<[u8]>::to_vec) else {
        return false;
    };
    crate::guest::write_bytes(&mut ctx.memory, dst, &bytes)
}

/// mmio's own guest heap (in the state): MMIOINFOs (I/O procedures get a pointer to one) and the
/// buffers mmio allocates (MMIO_ALLOCBUF, mmioSetBuffer with no buffer).
fn alloc(ctx: &mut Context, n: u32) -> u32 {
    with_state(|s| {
        s.heap
            .get_or_insert_with(|| crate::heap::Heap::create("winmm mmio", 1 << 20, 1 << 20))
            .alloc(&mut ctx.memory, n.max(1))
    })
}

/// `bytes` and a NUL in a new block of at least `min` bytes (the caller frees it).
fn put_cstr(ctx: &mut Context, bytes: &[u8], min: u32) -> u32 {
    let len = bytes.len() as u32;
    let buf = alloc(ctx, len.saturating_add(1).max(min));
    // One NUL byte: a u32 ran 3 bytes past the block (review of 1381).
    crate::guest::write_bytes(&mut ctx.memory, buf, bytes);
    crate::guest::write_bytes(&mut ctx.memory, buf.wrapping_add(len), &[0]);
    buf
}

/// Per-thread 8-byte guest scratch block on mmio's heap, allocated lazily once per thread.
/// Returns `None` if mmio's heap is exhausted.
fn thread_scratch(ctx: &mut Context) -> Option<u32> {
    let key = (ctx.memory.as_ptr() as usize, std::thread::current().id());
    with_state(|s| {
        if let Some(&(_, addr)) = s.scratch.iter().find(|&&(k, _)| k == key) {
            return Some(addr);
        }
        let addr = s
            .heap
            .get_or_insert_with(|| crate::heap::Heap::create("winmm mmio", 1 << 20, 1 << 20))
            .try_alloc(&mut ctx.memory, 8)?;
        s.scratch.push((key, addr));
        Some(addr)
    })
}

fn free(ctx: &mut Context, addr: u32) {
    if addr != 0 {
        with_state(|s| {
            if let Some(h) = s.heap.as_ref() {
                h.free(&mut ctx.memory, addr);
            }
        });
    }
}

fn file_of(h: u32) -> Option<(u32, Proc, bool, u32)> {
    with_state(|s| {
        s.files
            .iter()
            .find(|f| f.handle == h)
            .map(|f| (f.handle, f.proc_, f.buffer_loaded, f.file_size))
    })
}

fn set_loaded(h: u32, loaded: bool) {
    with_state(|s| {
        if let Some(f) = s.files.iter_mut().find(|f| f.handle == h) {
            f.buffer_loaded = loaded;
        }
    });
}

fn set_file_size(h: u32, size: u32) {
    with_state(|s| {
        if let Some(f) = s.files.iter_mut().find(|f| f.handle == h) {
            f.file_size = size;
        }
    });
}

// ---- the built-in I/O procedures

/// create_file_OF: the file opened (or created) for mmio's open flags, or INVALID_HANDLE_VALUE.
fn create_file_of(ctx: &mut Context, path: u32, mode: u32) -> u32 {
    use kernel32::CreationDisposition::*;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    let (creation, access) = if mode & MMIO_CREATE != 0 {
        (CREATE_ALWAYS, GENERIC_READ | GENERIC_WRITE)
    } else {
        let access = match mode & 3 {
            0 => GENERIC_READ,
            1 => GENERIC_WRITE,
            2 => GENERIC_READ | GENERIC_WRITE,
            _ => 0,
        };
        (OPEN_EXISTING, access)
    };
    // Wine: an existing file is looked for along the search path (SearchPathA: the program's
    // directory, the current one, the system ones), as OpenFile does.
    // kernel32's search itself, not SearchPathA's ANSI result (a byte per UTF-16 unit, so a name
    // outside Latin-1 wouldn't open again); the found path goes to CreateFileA as UTF-8, as
    // mmioOpenW narrowed the name (review of 1381).
    let mut found = 0;
    if mode & MMIO_CREATE == 0 {
        const MAX_PATH: usize = 260;
        let name = ctx.memory.read_str(path);
        match kernel32::search_path(None, &name, None) {
            Some(full) if !name.trim_start_matches(' ').is_empty() && full.len() < MAX_PATH => {
                found = put_cstr(ctx, full.as_bytes(), 0);
            }
            _ => return HFILE_ERROR,
        }
    }
    let path = if found != 0 { found } else { path };
    let sharing = match mode & 0x70 {
        0x10 => 0,
        0x20 => 1,
        0x30 => 2,
        _ => 3,
    };
    let h = kernel32::CreateFileA(
        ctx,
        crate::Ptr::new(path),
        access,
        sharing,
        crate::Ptr::new(0),
        Ok(creation),
        0x80,
        0,
    )
    .to_raw();
    if found != 0 {
        free(ctx, found);
    }
    h
}

fn dos_proc(ctx: &mut Context, mi: u32, msg: u32, p1: u32, p2: u32) -> u32 {
    match msg {
        MMIOM_OPEN => {
            if iget(mi, info::FLAGS) & MMIO_GETTEMP != 0 {
                crate::faked::faked!("winmm", "mmioOpen MMIO_GETTEMP: not implemented (as Wine)");
                return MMIOERR_CANNOTOPEN;
            }
            // A NULL name: the file handle is in adwInfo[0] already.
            if p1 != 0 {
                let flags = iget(mi, info::FLAGS);
                let h = create_file_of(ctx, p1, flags);
                iset(mi, info::ADW_INFO, h);
            }
            if iget(mi, info::ADW_INFO) == HFILE_ERROR {
                MMIOERR_FILENOTFOUND
            } else {
                MMSYSERR_NOERROR
            }
        }
        MMIOM_CLOSE => {
            if p1 & MMIO_FHOPEN == 0 {
                let h = iget(mi, info::ADW_INFO);
                kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
            }
            MMSYSERR_NOERROR
        }
        MMIOM_READ | MMIOM_WRITE | MMIOM_WRITEFLUSH => {
            let h = crate::HANDLE::from_raw(iget(mi, info::ADW_INFO));
            // Per-thread out-parameter dword so concurrent nolock mmioRead/mmioWrite threads
            // cannot clobber each other's transferred byte count without per-call heap churn.
            let Some(done) = thread_scratch(ctx) else {
                return u32::MAX; // -1
            };
            wr(ctx, done, 0);
            let ok = if msg == MMIOM_READ {
                kernel32::ReadFile(
                    ctx,
                    h,
                    crate::Ptr::new(p1),
                    p2,
                    crate::Ptr::new(done),
                    crate::Ptr::new(0),
                )
            } else {
                kernel32::WriteFile(
                    ctx,
                    h.to_raw(),
                    crate::Ptr::new(p1),
                    p2,
                    crate::Ptr::new(done),
                    crate::Ptr::new(0),
                ) != 0
            };
            let n = if ok { rd(ctx, done) } else { 0 };
            if !ok {
                return u32::MAX; // -1
            }
            let off = iget(mi, info::DISK_OFFSET).wrapping_add(n);
            iset(mi, info::DISK_OFFSET, off);
            n
        }
        MMIOM_SEEK => {
            use kernel32::MoveMethod::*;
            let h = crate::HANDLE::from_raw(iget(mi, info::ADW_INFO));
            let (dist, how) = match p2 as i32 {
                SEEK_END => ((p1 as i32).wrapping_neg(), FILE_END),
                SEEK_CUR => (p1 as i32, FILE_CURRENT),
                _ => (p1 as i32, FILE_BEGIN),
            };
            let r = kernel32::SetFilePointer(ctx, h, dist, crate::Ptr::new(0), Ok(how));
            if r != u32::MAX {
                iset(mi, info::DISK_OFFSET, r);
            }
            r
        }
        MMIOM_RENAME => {
            if kernel32::MoveFileA(ctx, crate::Ptr::new(p1), crate::Ptr::new(p2)) {
                MMSYSERR_NOERROR
            } else {
                MMIOERR_FILENOTFOUND
            }
        }
        _ => 0,
    }
}

fn mem_proc(_ctx: &mut Context, mi: u32, msg: u32) -> u32 {
    match msg {
        MMIOM_OPEN => {
            // Wine: "FIXME: io proc shouldn't change it".
            if iget(mi, info::FLAGS) & MMIO_CREATE == 0 {
                let w = iget(mi, info::PCH_END_WRITE);
                iset(mi, info::PCH_END_READ, w);
            }
            iset(mi, info::ADW_INFO, HFILE_ERROR);
            0
        }
        MMIOM_CLOSE | MMIOM_READ | MMIOM_WRITE | MMIOM_WRITEFLUSH => 0,
        MMIOM_SEEK => u32::MAX,
        _ => 0,
    }
}

/// send_message: `msg` to the file's I/O procedure.
fn send(ctx: &mut Context, proc_: Proc, mi: u32, msg: u32, p1: u32, p2: u32) -> u32 {
    match proc_ {
        Proc::Dos => dos_proc(ctx, mi, msg, p1, p2),
        Proc::Mem => mem_proc(ctx, mi, msg),
        Proc::Guest(f) => {
            // The program's procedure gets a guest MMIOINFO (the same one each call, as Wine's
            // pointer to its own); what it changes there is copied back.
            let have = with_state(|s| {
                s.files
                    .iter()
                    .find(|x| x.handle == mi)
                    .map(|x| x.guest_info)
            });
            let Some(have) = have else {
                return MMSYSERR_INVALHANDLE;
            };
            let gi = if have != 0 {
                have
            } else {
                let a = alloc(ctx, info::SIZE);
                with_state(|s| {
                    if let Some(x) = s.files.iter_mut().find(|x| x.handle == mi) {
                        x.guest_info = a;
                    }
                });
                a
            };
            let bytes = info_bytes(mi).unwrap_or_default();
            crate::guest::write_bytes(&mut ctx.memory, gi, &bytes);
            let f = ctx.indirect32(f);
            let r = ctx.call_guest(f, &[gi, msg, p1, p2]);
            info_from_guest(ctx, mi, gi);
            r
        }
    }
}

// ---- I/O procedure list

fn find_proc(fcc: u32) -> Option<Proc> {
    with_state(|s| s.procs.iter().rev().find(|p| p.fcc == fcc).map(|p| p.proc_))
}

fn proc_count(proc_: Proc, delta: i32) {
    with_state(|s| {
        if let Some(p) = s.procs.iter_mut().rev().find(|p| p.proc_ == proc_) {
            p.count = p.count.saturating_add_signed(delta);
        }
    });
}

/// MMIO_InstallIOProc: install (as the newest for its code), remove (by code, or by address if
/// the code is 0; not while in use, never a built-in one) or find a procedure.
fn install_proc(fcc: u32, proc_addr: u32, flags: u32) -> u32 {
    if flags & 0x1000_0000 != 0 {
        crate::faked::faked!(
            "winmm",
            "mmioInstallIOProc MMIO_GLOBALPROC: installed for this program only (as Wine)"
        );
    }
    match flags & (MMIO_INSTALLPROC | MMIO_REMOVEPROC | MMIO_FINDPROC) {
        MMIO_INSTALLPROC => {
            with_state(|s| {
                s.procs.push(IoProcEntry {
                    fcc,
                    proc_: Proc::Guest(proc_addr),
                    count: 0,
                })
            });
            proc_addr
        }
        MMIO_REMOVEPROC => with_state(|s| {
            let at = s.procs.iter().rposition(|p| {
                if fcc != 0 {
                    p.fcc == fcc
                } else {
                    p.proc_ == Proc::Guest(proc_addr)
                }
            });
            match at.and_then(|i| s.procs.get(i).map(|p| (i, p.count, p.proc_))) {
                Some((i, 0, Proc::Guest(a))) => {
                    s.procs.remove(i);
                    a
                }
                _ => 0,
            }
        }),
        MMIO_FINDPROC => find_proc(fcc).map_or(0, Proc::addr),
        _ => 0,
    }
}

/// MMIO_ParseExtA: the code of a "name.ext+ABC" file's procedure, from the extension before the
/// last '+'; 0 without one.
fn parse_ext(name: &[u8]) -> u32 {
    let Some(plus) = name.iter().rposition(|&c| c == b'+') else {
        return 0;
    };
    let Some(dot) = name
        .get(..plus)
        .and_then(|b| b.iter().rposition(|&c| c == b'.'))
    else {
        return 0;
    };
    let ext = name.get(dot.saturating_add(1)..plus).unwrap_or_default();
    string_to_fourcc(ext, MMIO_TOUPPER)
}

/// mmioStringToFOURCCA's work: up to four characters, upper-cased with MMIO_TOUPPER, padded with
/// spaces.
fn string_to_fourcc(s: &[u8], flags: u32) -> u32 {
    let mut cc = [b' '; 4];
    for (d, &c) in cc.iter_mut().zip(s.iter().take_while(|&&c| c != 0)) {
        *d = if flags & MMIO_TOUPPER != 0 {
            c.to_ascii_uppercase()
        } else {
            c
        };
    }
    u32::from_le_bytes(cc)
}

// ---- buffers

/// MMIO_Flush: a dirty buffer written back (not for memory files); MMIO_EMPTYBUF empties it.
fn flush(ctx: &mut Context, h: u32, flags: u32) -> u32 {
    let Some((mi, proc_, ..)) = file_of(h) else {
        return MMSYSERR_INVALHANDLE;
    };
    if iget(mi, info::CCH_BUFFER) != 0 && iget(mi, info::FCC_IOPROC) != FOURCC_MEM {
        if iget(mi, info::FLAGS) & MMIO_DIRTY != 0 {
            let off = iget(mi, info::BUF_OFFSET);
            send(ctx, proc_, mi, MMIOM_SEEK, off, SEEK_SET as u32);
            let buf = iget(mi, info::PCH_BUFFER);
            let n = iget(mi, info::PCH_NEXT).wrapping_sub(buf);
            send(ctx, proc_, mi, MMIOM_WRITE, buf, n);
        }
        if flags & MMIO_EMPTYBUF != 0 {
            let buf = iget(mi, info::PCH_BUFFER);
            iset(mi, info::PCH_NEXT, buf);
            iset(mi, info::PCH_END_READ, buf);
        }
    }
    let f = iget(mi, info::FLAGS) & !MMIO_DIRTY;
    iset(mi, info::FLAGS, f);
    MMSYSERR_NOERROR
}

/// MMIO_GrabNextBuffer: the buffer moved to the disk position and (for reading) filled.
fn grab_next_buffer(ctx: &mut Context, h: u32, for_read: bool) -> i32 {
    let Some((mi, proc_, ..)) = file_of(h) else {
        return -1;
    };
    let size = iget(mi, info::CCH_BUFFER);
    let buf = iget(mi, info::PCH_BUFFER);
    let disk = iget(mi, info::DISK_OFFSET);
    iset(mi, info::BUF_OFFSET, disk);
    iset(mi, info::PCH_NEXT, buf);
    iset(mi, info::PCH_END_READ, buf);
    iset(mi, info::PCH_END_WRITE, buf.wrapping_add(size));
    set_loaded(h, true);
    let mut size = size as i32;
    if for_read {
        size = send(ctx, proc_, mi, MMIOM_READ, buf, size as u32) as i32;
        if size > 0 {
            iset(mi, info::PCH_END_READ, buf.wrapping_add(size as u32));
        } else {
            set_loaded(h, false);
        }
    }
    size
}

/// MMIO_SetBuffer: flush, free a buffer mmio allocated, then use `buffer` (or allocate `size`
/// bytes, or none).
fn set_buffer(ctx: &mut Context, h: u32, buffer: u32, size: u32) -> u32 {
    let Some((mi, ..)) = file_of(h) else {
        return MMSYSERR_INVALHANDLE;
    };
    if size > 0xffff {
        log::warn!("mmio: a buffer of {size} bytes (64 KB or more: untested in Wine too)");
    }
    if flush(ctx, h, 0) != MMSYSERR_NOERROR {
        return MMIOERR_CANNOTWRITE;
    }
    let flags = iget(mi, info::FLAGS);
    if flags & MMIO_ALLOCBUF != 0 {
        let old = iget(mi, info::PCH_BUFFER);
        free(ctx, old);
        iset(mi, info::PCH_BUFFER, 0);
        iset(mi, info::FLAGS, flags & !MMIO_ALLOCBUF);
    }
    let buf = if buffer != 0 {
        buffer
    } else if size != 0 {
        let b = alloc(ctx, size);
        if b == 0 {
            return MMIOERR_OUTOFMEMORY;
        }
        let f = iget(mi, info::FLAGS) | MMIO_ALLOCBUF;
        iset(mi, info::FLAGS, f);
        b
    } else {
        0
    };
    iset(mi, info::PCH_BUFFER, buf);
    iset(mi, info::CCH_BUFFER, size);
    iset(mi, info::PCH_NEXT, buf);
    iset(mi, info::PCH_END_READ, buf);
    iset(mi, info::PCH_END_WRITE, buf.wrapping_add(size));
    let disk = iget(mi, info::DISK_OFFSET);
    iset(mi, info::BUF_OFFSET, disk);
    let mem = iget(mi, info::FCC_IOPROC) == FOURCC_MEM;
    set_loaded(h, mem);
    MMSYSERR_NOERROR
}

fn destroy(ctx: &mut Context, h: u32) {
    let info = with_state(|s| {
        let at = s.files.iter().position(|f| f.handle == h)?;
        Some(s.files.remove(at).guest_info)
    });
    if let Some(gi) = info {
        free(ctx, gi);
    }
}

// ---- open

/// The longest full name MMIO_PARSE and MMIO_EXIST hand back (MMIOINFO's 128-byte name, NUL
/// included).
const PARSE_MAX: usize = 127;

/// MMIO_PARSE / MMIO_EXIST: whether `name` (ANSI) resolves, and its full path. Windows, where
/// Wine's tests mark Wine todo (dlls/winmm/tests/mmio.c test_mmioOpen_create): a full path past
/// 127 characters fails with MMIOERR_OUTOFMEMORY (the path comes back cut to 127 characters for
/// mmioOpenW), and MMIO_EXIST of a missing file sets MMIOERR_FILENOTFOUND; both in the
/// MMIOINFO's wErrorRet.
// Wine: dlls/winmm/mmio.c MMIO_Open (GetFullPathNameA, GetFileAttributesA)
fn parse(ctx: &mut Context, name: u32, refinfo: u32, flags: u32) -> (bool, Vec<u8>) {
    const MAX_PATH: u32 = 260;
    if name == 0 {
        return (false, Vec::new());
    }
    let buf = alloc(ctx, MAX_PATH);
    let n = kernel32::GetFullPathNameA(ctx, crate::Ptr::new(name), MAX_PATH, buf, 0);
    let mut ok = n != 0 && n < MAX_PATH;
    let full = if ok {
        crate::guest::bytes(&ctx.memory, buf, n as usize)
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut err = 0;
    if ok && full.len() > PARSE_MAX {
        ok = false;
        err = MMIOERR_OUTOFMEMORY;
    }
    if ok
        && flags & MMIO_EXIST != 0
        && kernel32::GetFileAttributesA(ctx, crate::Ptr::new(buf)) == u32::MAX
    {
        ok = false;
        err = MMIOERR_FILENOTFOUND;
    }
    free(ctx, buf);
    if err != 0 && refinfo != 0 {
        set(ctx, refinfo, info::ERROR_RET, err);
    }
    (ok, full)
}

/// MMIO_Open. `name` is the file name's guest address (ANSI), 0 for none.
fn open(ctx: &mut Context, name: u32, refinfo: u32, flags: u32) -> u32 {
    if flags & (MMIO_PARSE | MMIO_EXIST) != 0 {
        let (ok, full) = parse(ctx, name, refinfo, flags);
        if ok {
            let len = full.len() as u32;
            let buf = put_cstr(ctx, &full, 0);
            copy(ctx, name, buf, len.saturating_add(1));
            free(ctx, buf);
        }
        return u32::from(ok);
    }

    // The caller's MMIOINFO, or a zeroed one.
    let (ref_fcc, ref_proc, ref_buf, ref_cch, ref_adw) = if refinfo != 0 {
        (
            get(ctx, refinfo, info::FCC_IOPROC),
            get(ctx, refinfo, info::IOPROC),
            get(ctx, refinfo, info::PCH_BUFFER),
            get(ctx, refinfo, info::CCH_BUFFER),
            [
                get(ctx, refinfo, info::ADW_INFO),
                get(ctx, refinfo, info::ADW_INFO + 4),
                get(ctx, refinfo, info::ADW_INFO + 8),
            ],
        )
    } else {
        (0, 0, 0, 0, [0; 3])
    };

    // The procedure.
    let (fcc, proc_, tmp) = if ref_fcc == 0 && ref_proc == 0 {
        let name_bytes = if name == 0 {
            Vec::new()
        } else {
            ctx.memory.read_str(name).into_bytes()
        };
        let fcc = parse_ext(&name_bytes);
        if fcc == 0 {
            (FOURCC_DOS, Proc::Dos, false)
        } else {
            (fcc, find_proc(fcc).unwrap_or(Proc::Dos), false)
        }
    } else if ref_proc == 0 {
        match find_proc(ref_fcc) {
            Some(p) => (ref_fcc, p, false),
            None => return 0,
        }
    } else {
        install_proc(ref_fcc, ref_proc, MMIO_INSTALLPROC);
        (ref_fcc, Proc::Guest(ref_proc), true)
    };

    // MMIO_Create: the next free non-zero WORD handle.
    let h = with_state(|s| {
        loop {
            s.counter = s.counter.wrapping_add(1);
            let c = u32::from(s.counter);
            if c != 0 && !s.files.iter().any(|f| f.handle == c) {
                s.files.push(Mmio {
                    handle: c,
                    info: [0; 18],
                    guest_info: 0,
                    proc_,
                    tmp_proc: tmp,
                    buffer_loaded: false,
                    file_size: 0,
                });
                return c;
            }
        }
    });
    let mi = h;
    iset(mi, info::HMMIO, h);
    iset(mi, info::FCC_IOPROC, fcc);
    proc_count(proc_, 1);
    iset(mi, info::FLAGS, flags);
    iset(mi, info::IOPROC, proc_.addr());

    let size = if flags & MMIO_ALLOCBUF != 0 && ref_cch == 0 {
        MMIO_DEFAULTBUFFER
    } else {
        ref_cch
    };
    let err = set_buffer(ctx, h, ref_buf, size);
    if refinfo != 0 {
        set(ctx, refinfo, info::ERROR_RET, err);
    }
    if err != MMSYSERR_NOERROR {
        return fail_open(ctx, h, proc_, mi);
    }
    for (i, v) in ref_adw.iter().enumerate() {
        iset(mi, info::ADW_INFO.wrapping_add((i as u32) << 2), *v);
    }

    // The procedure opens the file.
    let err = send(ctx, proc_, mi, MMIOM_OPEN, name, 0);
    if refinfo != 0 {
        set(ctx, refinfo, info::ERROR_RET, err);
    }

    // The offsets and the file's size, when the procedure can seek.
    if fcc == FOURCC_DOS && send(ctx, proc_, mi, MMIOM_SEEK, 0, SEEK_CUR as u32) != u32::MAX {
        let pos = iget(mi, info::DISK_OFFSET);
        iset(mi, info::BUF_OFFSET, pos);
        send(ctx, proc_, mi, MMIOM_SEEK, 0, SEEK_END as u32);
        let size = iget(mi, info::DISK_OFFSET);
        set_file_size(h, size);
        send(ctx, proc_, mi, MMIOM_SEEK, pos, SEEK_SET as u32);
    }

    if err == 0 {
        return h;
    }
    fail_open(ctx, h, proc_, mi)
}

fn fail_open(ctx: &mut Context, h: u32, proc_: Proc, mi: u32) -> u32 {
    if iget(mi, info::FLAGS) & MMIO_ALLOCBUF != 0 {
        let b = iget(mi, info::PCH_BUFFER);
        free(ctx, b);
    }
    proc_count(proc_, -1);
    destroy(ctx, h);
    0
}

// ---- exports

/// mmioOpenA: open a file (DOS), a memory file (MEM: the buffer the MMIOINFO gives) or a file of
/// an installed procedure; MMIO_PARSE/MMIO_EXIST only resolve the name. 0 on failure, the
/// error in the MMIOINFO's wErrorRet.
// Wine: dlls/winmm/mmio.c mmioOpenA -> MMIO_Open
#[win32_derive::dllexport(nolock)]
pub fn mmioOpenA(ctx: &mut Context, szFilename: u32, lpmmioinfo: u32, dwOpenFlags: u32) -> u32 {
    open(ctx, szFilename, lpmmioinfo, dwOpenFlags)
}

/// mmioOpenW: mmioOpenA with the name converted (a MAX_PATH buffer at least, so MMIO_PARSE's
/// result is converted back).
// Wine: dlls/winmm/mmio.c mmioOpenW
#[win32_derive::dllexport(nolock)]
pub fn mmioOpenW(ctx: &mut Context, szFilename: u32, lpmmioinfo: u32, dwOpenFlags: u32) -> u32 {
    if szFilename == 0 {
        return open(ctx, 0, lpmmioinfo, dwOpenFlags);
    }
    let mut wide = Vec::new();
    let mut at = szFilename;
    loop {
        let c = crate::Ptr::<u16>::new(at).read(&ctx.memory).unwrap_or(0);
        if c == 0 || wide.len() >= 32768 {
            break;
        }
        wide.push(c);
        at = at.wrapping_add(2);
    }
    let narrow: Vec<u8> = String::from_utf16_lossy(&wide).into_bytes();
    let a = put_cstr(ctx, &narrow, 260);
    if dwOpenFlags & (MMIO_PARSE | MMIO_EXIST) == 0 {
        let r = open(ctx, a, lpmmioinfo, dwOpenFlags);
        free(ctx, a);
        return r;
    }
    // Windows converts the full name back into the caller's W buffer, also when it was too long
    // (cut to 127 characters); Wine doesn't (dlls/winmm/tests/mmio.c marks it todo_wine).
    let (ok, full) = parse(ctx, a, lpmmioinfo, dwOpenFlags);
    free(ctx, a);
    if ok || full.len() > PARSE_MAX {
        // kernel32's ANSI path is a byte per UTF-16 unit (GetFullPathNameA): widened back.
        let units = full.get(..PARSE_MAX.min(full.len())).unwrap_or(&[]);
        let mut at = szFilename;
        for c in units.iter().map(|&b| u16::from(b)).chain([0]) {
            if crate::Ptr::<u16>::new(at)
                .write(&mut ctx.memory, c)
                .is_none()
            {
                break;
            }
            at = at.wrapping_add(2);
        }
    }
    u32::from(ok)
}

/// mmioClose: flush, the procedure's close, the buffer released.
// Wine: dlls/winmm/mmio.c mmioClose
#[win32_derive::dllexport(nolock)]
pub fn mmioClose(ctx: &mut Context, hmmio: u32, wFlags: u32) -> u32 {
    let Some((mi, proc_, ..)) = file_of(hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    let r = flush(ctx, hmmio, 0);
    if r != MMSYSERR_NOERROR {
        return r;
    }
    let result = send(ctx, proc_, mi, MMIOM_CLOSE, wFlags, 0);
    set_buffer(ctx, hmmio, 0, 0);
    proc_count(proc_, -1);
    let tmp = with_state(|s| s.files.iter().any(|f| f.handle == hmmio && f.tmp_proc));
    if tmp {
        let fcc = iget(mi, info::FCC_IOPROC);
        install_proc(fcc, proc_.addr(), MMIO_REMOVEPROC);
    }
    destroy(ctx, hmmio);
    result
}

/// mmioRead: from the buffer, refilled as needed (unbuffered: the procedure directly); the
/// bytes read, -1 for a bad handle.
// Wine: dlls/winmm/mmio.c mmioRead
#[win32_derive::dllexport(nolock)]
pub fn mmioRead(ctx: &mut Context, hmmio: u32, pch: u32, cch: u32) -> i32 {
    let Some((mi, proc_, ..)) = file_of(hmmio) else {
        return -1;
    };
    if iget(mi, info::PCH_BUFFER) == 0 {
        return send(ctx, proc_, mi, MMIOM_READ, pch, cch) as i32;
    }
    let mem = iget(mi, info::FCC_IOPROC) == FOURCC_MEM;
    let (mut pch, mut cch) = (pch, cch as i32);
    if cch != 0 && !mem && iget(mi, info::PCH_NEXT) == iget(mi, info::PCH_END_READ) {
        grab_next_buffer(ctx, hmmio, true);
    }
    let next = iget(mi, info::PCH_NEXT);
    let end = iget(mi, info::PCH_END_READ);
    let mut count = if next != end {
        let mut count = end.wrapping_sub(next) as i32;
        if count > cch || count < 0 {
            count = cch;
        }
        if !copy(ctx, pch, next, count as u32) {
            // Wine's memcpy faults here; the program gets the read error instead.
            crate::guest::bad_pointer("mmioRead", pch);
            return -1;
        }
        iset(mi, info::PCH_NEXT, next.wrapping_add(count as u32));
        pch = pch.wrapping_add(count as u32);
        cch = cch.saturating_sub(count);
        count
    } else {
        0
    };
    if cch != 0 && !mem {
        while cch != 0 {
            let mut size = grab_next_buffer(ctx, hmmio, true);
            if size <= 0 {
                break;
            }
            if size > cch {
                size = cch;
            }
            let buf = iget(mi, info::PCH_BUFFER);
            copy(ctx, pch, buf, size as u32);
            let next = iget(mi, info::PCH_NEXT).wrapping_add(size as u32);
            iset(mi, info::PCH_NEXT, next);
            pch = pch.wrapping_add(size as u32);
            cch = cch.saturating_sub(size);
            count = count.saturating_add(size);
        }
        set_loaded(hmmio, false);
        mmioSeek(ctx, hmmio, 0, SEEK_CUR);
    }
    count
}

/// mmioWrite: into the buffer, flushed as it fills (a memory file can't grow); unbuffered, the
/// procedure directly. The bytes written, -1 for a bad handle.
// Wine: dlls/winmm/mmio.c mmioWrite
#[win32_derive::dllexport(nolock)]
pub fn mmioWrite(ctx: &mut Context, hmmio: u32, pch: u32, cch: u32) -> i32 {
    let Some((mi, proc_, ..)) = file_of(hmmio) else {
        return -1;
    };
    if iget(mi, info::CCH_BUFFER) == 0 {
        let count = send(ctx, proc_, mi, MMIOM_WRITE, pch, cch) as i32;
        let disk = iget(mi, info::DISK_OFFSET);
        iset(mi, info::BUF_OFFSET, disk);
        return count;
    }
    let (mut pch, mut cch) = (pch, cch as i32);
    let mut written = 0i32;
    while cch != 0 {
        let next = iget(mi, info::PCH_NEXT);
        let end = iget(mi, info::PCH_END_WRITE);
        if next != end {
            let mut count = end.wrapping_sub(next) as i32;
            if count > cch || count < 0 {
                count = cch;
            }
            copy(ctx, next, pch, count as u32);
            iset(mi, info::PCH_NEXT, next.wrapping_add(count as u32));
            pch = pch.wrapping_add(count as u32);
            cch = cch.saturating_sub(count);
            written = written.saturating_add(count);
            let f = iget(mi, info::FLAGS) | MMIO_DIRTY;
            iset(mi, info::FLAGS, f);
        } else if iget(mi, info::FCC_IOPROC) == FOURCC_MEM {
            if iget(mi, info::ADW_INFO) != 0 {
                crate::faked::faked!("winmm", "mmioWrite: a memory file isn't expanded (as Wine)");
            }
            break;
        }
        if iget(mi, info::PCH_NEXT) == iget(mi, info::PCH_END_WRITE) {
            flush(ctx, hmmio, MMIO_EMPTYBUF);
            grab_next_buffer(ctx, hmmio, false);
        } else {
            break;
        }
    }
    written
}

/// mmioSeek: within the buffer, or the buffer moved (not for memory files); the new offset, -1
/// for a bad origin or a failed move.
// Wine: dlls/winmm/mmio.c mmioSeek
#[win32_derive::dllexport(nolock)]
pub fn mmioSeek(ctx: &mut Context, hmmio: u32, lOffset: i32, iOrigin: i32) -> i32 {
    let Some((mi, proc_, loaded, file_size)) = file_of(hmmio) else {
        return MMSYSERR_INVALHANDLE as i32;
    };
    let fcc = iget(mi, info::FCC_IOPROC);
    if iget(mi, info::PCH_BUFFER) == 0 && fcc != FOURCC_MEM {
        let r = send(ctx, proc_, mi, MMIOM_SEEK, lOffset as u32, iOrigin as u32);
        if r != u32::MAX {
            let disk = iget(mi, info::DISK_OFFSET);
            iset(mi, info::BUF_OFFSET, disk);
        }
        return r as i32;
    }
    let buf_off = iget(mi, info::BUF_OFFSET) as i32;
    let buf = iget(mi, info::PCH_BUFFER);
    let cch = iget(mi, info::CCH_BUFFER) as i32;
    let offset = match iOrigin {
        SEEK_SET => lOffset,
        SEEK_CUR => buf_off
            .wrapping_add(iget(mi, info::PCH_NEXT).wrapping_sub(buf) as i32)
            .wrapping_add(lOffset),
        SEEK_END => match fcc {
            FOURCC_MEM => cch.wrapping_sub(lOffset),
            FOURCC_DOS => (file_size as i32).wrapping_sub(lOffset),
            _ => send(ctx, proc_, mi, MMIOM_SEEK, lOffset as u32, SEEK_END as u32) as i32,
        },
        _ => return -1,
    };
    if cch > 0
        && (offset < buf_off
            || offset > buf_off.wrapping_add(cch)
            || (offset as u32 > file_size && fcc == FOURCC_DOS)
            || !loaded)
    {
        if fcc == FOURCC_MEM
            || flush(ctx, hmmio, 0) != MMSYSERR_NOERROR
            || send(ctx, proc_, mi, MMIOM_SEEK, offset as u32, SEEK_SET as u32) == u32::MAX
        {
            return -1;
        }
        iset(mi, info::BUF_OFFSET, offset as u32);
        set_loaded(hmmio, false);
        iset(mi, info::PCH_NEXT, buf);
        iset(mi, info::PCH_END_READ, buf);
    } else {
        iset(
            mi,
            info::PCH_NEXT,
            buf.wrapping_add(offset.wrapping_sub(buf_off) as u32),
        );
    }
    offset
}

/// mmioGetInfo: a copy of the file's MMIOINFO.
// Wine: dlls/winmm/mmio.c mmioGetInfo
#[win32_derive::dllexport(nolock)]
pub fn mmioGetInfo(ctx: &mut Context, hmmio: u32, lpmmioinfo: u32, _wFlags: u32) -> u32 {
    let Some((mi, ..)) = file_of(hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    let bytes = info_bytes(mi).unwrap_or_default();
    if !crate::guest::write_bytes(&mut ctx.memory, lpmmioinfo, &bytes) {
        crate::guest::bad_pointer("mmioGetInfo", lpmmioinfo);
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_NOERROR
}

/// mmioSetInfo: the file's MMIOINFO replaced, if its buffer pointers lie within the buffer.
// Wine: dlls/winmm/mmio.c mmioSetInfo
#[win32_derive::dllexport(nolock)]
pub fn mmioSetInfo(ctx: &mut Context, hmmio: u32, lpmmioinfo: u32, _wFlags: u32) -> u32 {
    let Some((mi, ..)) = file_of(hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    let lo = iget(mi, info::PCH_BUFFER);
    let hi = lo.wrapping_add(iget(mi, info::CCH_BUFFER));
    let inside = |p: u32| p >= lo && p <= hi;
    let ok = [info::PCH_NEXT, info::PCH_END_READ, info::PCH_END_WRITE]
        .iter()
        .all(|&f| inside(get(ctx, lpmmioinfo, f)));
    if !ok {
        return MMSYSERR_INVALPARAM;
    }
    info_from_guest(ctx, mi, lpmmioinfo);
    MMSYSERR_NOERROR
}

/// mmioSetBuffer: the file's buffer changed (MMIO_SetBuffer).
// Wine: dlls/winmm/mmio.c mmioSetBuffer
#[win32_derive::dllexport(nolock)]
pub fn mmioSetBuffer(
    ctx: &mut Context,
    hmmio: u32,
    pchBuffer: u32,
    cchBuffer: u32,
    _wFlags: u32,
) -> u32 {
    if file_of(hmmio).is_none() {
        return MMSYSERR_INVALHANDLE;
    }
    set_buffer(ctx, hmmio, pchBuffer, cchBuffer)
}

/// mmioFlush: a dirty buffer written back (MMIO_Flush).
// Wine: dlls/winmm/mmio.c mmioFlush
#[win32_derive::dllexport(nolock)]
pub fn mmioFlush(ctx: &mut Context, hmmio: u32, wFlags: u32) -> u32 {
    flush(ctx, hmmio, wFlags)
}

/// mmioAdvance: the program's direct-access buffer written back (MMIO_WRITE, if dirty) and the
/// next buffer loaded; the caller's MMIOINFO updated.
// Wine: dlls/winmm/mmio.c mmioAdvance
#[win32_derive::dllexport(nolock)]
pub fn mmioAdvance(ctx: &mut Context, hmmio: u32, lpmmioinfo: u32, wFlags: u32) -> u32 {
    let Some((mi, proc_, _, file_size)) = file_of(hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    if iget(mi, info::CCH_BUFFER) == 0 {
        return MMIOERR_UNBUFFERED;
    }
    if wFlags != MMIO_READ && wFlags != MMIO_WRITE {
        return MMSYSERR_INVALPARAM;
    }
    if flush(ctx, hmmio, 0) != MMSYSERR_NOERROR {
        return MMIOERR_CANNOTWRITE;
    }
    if wFlags == MMIO_WRITE
        && lpmmioinfo != 0
        && get(ctx, lpmmioinfo, info::FLAGS) & MMIO_DIRTY != 0
    {
        let off = get(ctx, lpmmioinfo, info::BUF_OFFSET);
        send(ctx, proc_, mi, MMIOM_SEEK, off, SEEK_SET as u32);
        let buf = get(ctx, lpmmioinfo, info::PCH_BUFFER);
        let n = get(ctx, lpmmioinfo, info::PCH_NEXT).wrapping_sub(buf);
        send(ctx, proc_, mi, MMIOM_WRITE, buf, n);
        let f = get(ctx, lpmmioinfo, info::FLAGS) & !MMIO_DIRTY;
        set(ctx, lpmmioinfo, info::FLAGS, f);
    }
    if lpmmioinfo != 0 && get(ctx, lpmmioinfo, info::FCC_IOPROC) == FOURCC_DOS {
        let end = get(ctx, lpmmioinfo, info::BUF_OFFSET).wrapping_add(
            get(ctx, lpmmioinfo, info::PCH_NEXT).wrapping_sub(get(
                ctx,
                lpmmioinfo,
                info::PCH_BUFFER,
            )),
        );
        set_file_size(hmmio, file_size.max(end));
    }
    grab_next_buffer(ctx, hmmio, wFlags == MMIO_READ);
    if lpmmioinfo != 0 {
        let their = get(ctx, lpmmioinfo, info::PCH_BUFFER);
        let ours = iget(mi, info::PCH_BUFFER);
        set(ctx, lpmmioinfo, info::PCH_NEXT, their);
        let er = iget(mi, info::PCH_END_READ).wrapping_sub(ours);
        set(ctx, lpmmioinfo, info::PCH_END_READ, their.wrapping_add(er));
        let ew = iget(mi, info::PCH_END_WRITE).wrapping_sub(ours);
        set(ctx, lpmmioinfo, info::PCH_END_WRITE, their.wrapping_add(ew));
        let disk = iget(mi, info::DISK_OFFSET);
        set(ctx, lpmmioinfo, info::DISK_OFFSET, disk);
        let bo = iget(mi, info::BUF_OFFSET);
        set(ctx, lpmmioinfo, info::BUF_OFFSET, bo);
    }
    MMSYSERR_NOERROR
}

/// mmioStringToFOURCCA: up to four characters as a FOURCC, space-padded (MMIO_TOUPPER: upper
/// case).
// Wine: dlls/winmm/mmio.c mmioStringToFOURCCA
#[win32_derive::dllexport(nolock)]
pub fn mmioStringToFOURCCA(ctx: &mut Context, sz: u32, uFlags: u32) -> u32 {
    let bytes = crate::guest::bytes(&ctx.memory, sz, 4)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    string_to_fourcc(&bytes, uFlags)
}

/// mmioInstallIOProcA: install, remove or find an I/O procedure; the procedure, or NULL.
// Wine: dlls/winmm/mmio.c mmioInstallIOProcA -> MMIO_InstallIOProc
#[win32_derive::dllexport(nolock)]
pub fn mmioInstallIOProcA(_ctx: &mut Context, fccIOProc: u32, pIOProc: u32, dwFlags: u32) -> u32 {
    install_proc(fccIOProc, pIOProc, dwFlags)
}

/// mmioSendMessage: a user message (MMIOM_USER and up) to the file's procedure.
// Wine: dlls/winmm/mmio.c mmioSendMessage -> MMIO_SendMessage
#[win32_derive::dllexport(nolock)]
pub fn mmioSendMessage(
    ctx: &mut Context,
    hmmio: u32,
    uMsg: u32,
    lParam1: u32,
    lParam2: u32,
) -> u32 {
    if uMsg < MMIOM_USER {
        return MMSYSERR_INVALPARAM;
    }
    let Some((mi, proc_, ..)) = file_of(hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    send(ctx, proc_, mi, uMsg, lParam1, lParam2)
}

/// mmioDescend: the next chunk (with MMIO_FINDCHUNK/RIFF/LIST, the next of that id or type)
/// within the parent, its MMCKINFO filled and the position at its data (after the type for RIFF
/// and LIST).
// Wine: dlls/winmm/mmio.c mmioDescend
#[win32_derive::dllexport(nolock)]
pub fn mmioDescend(ctx: &mut Context, hmmio: u32, lpck: u32, lpckParent: u32, wFlags: u32) -> u32 {
    if lpck == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let mut old = mmioSeek(ctx, hmmio, 0, SEEK_CUR) as u32;
    if lpckParent != 0 {
        let size = rd(ctx, lpckParent.wrapping_add(4));
        let data = rd(ctx, lpckParent.wrapping_add(12));
        if old < data || old >= data.wrapping_add(size) {
            return MMIOERR_CHUNKNOTFOUND;
        }
    }
    let mut srch_id = 0;
    let mut srch_type = 0;
    if wFlags & MMIO_FINDCHUNK != 0 {
        srch_id = rd(ctx, lpck);
    }
    if wFlags & MMIO_FINDLIST != 0 {
        srch_id = FOURCC_LIST;
        srch_type = rd(ctx, lpck.wrapping_add(8));
    }
    if wFlags & MMIO_FINDRIFF != 0 {
        srch_id = FOURCC_RIFF;
        srch_type = rd(ctx, lpck.wrapping_add(8));
    }
    loop {
        let ix = mmioRead(ctx, hmmio, lpck, 12);
        if ix < 8 {
            mmioSeek(ctx, hmmio, old as i32, SEEK_SET);
            return MMIOERR_CHUNKNOTFOUND;
        }
        let data = old.wrapping_add(8);
        wr(ctx, lpck.wrapping_add(12), data);
        let (id, size, ty) = (
            rd(ctx, lpck),
            rd(ctx, lpck.wrapping_add(4)),
            rd(ctx, lpck.wrapping_add(8)),
        );
        if (srch_id == 0 || srch_id == id) && (srch_type == 0 || srch_type == ty) {
            break;
        }
        old = data.wrapping_add(size.wrapping_add(1) & !1);
        mmioSeek(ctx, hmmio, old as i32, SEEK_SET);
    }
    wr(ctx, lpck.wrapping_add(16), 0);
    let id = rd(ctx, lpck);
    let data = rd(ctx, lpck.wrapping_add(12));
    if id == FOURCC_RIFF || id == FOURCC_LIST {
        mmioSeek(ctx, hmmio, data.wrapping_add(4) as i32, SEEK_SET);
    } else {
        mmioSeek(ctx, hmmio, data as i32, SEEK_SET);
        wr(ctx, lpck.wrapping_add(8), 0);
    }
    MMSYSERR_NOERROR
}

/// mmioAscend: a chunk written to (MMIO_DIRTY) gets its size fixed up (odd sizes padded); the
/// position moves past the chunk.
// Wine: dlls/winmm/mmio.c mmioAscend
#[win32_derive::dllexport(nolock)]
pub fn mmioAscend(ctx: &mut Context, hmmio: u32, lpck: u32, _wFlags: u32) -> u32 {
    if file_of(hmmio).is_none() || lpck == 0 {
        return MMSYSERR_INVALHANDLE;
    }
    let data = rd(ctx, lpck.wrapping_add(12));
    if rd(ctx, lpck.wrapping_add(16)) & MMIO_DIRTY != 0 {
        let old = mmioSeek(ctx, hmmio, 0, SEEK_CUR) as u32;
        let new_size = old.wrapping_sub(data);
        if new_size != rd(ctx, lpck.wrapping_add(4)) {
            wr(ctx, lpck.wrapping_add(4), new_size);
            // Second 4 bytes of per-thread scratch (disjoint from dos_proc's first 4 bytes).
            if let Some(tmp) = thread_scratch(ctx).map(|a| a.wrapping_add(4)) {
                if new_size & 1 != 0 {
                    wr(ctx, tmp, 0);
                    mmioWrite(ctx, hmmio, tmp, 1);
                }
                mmioSeek(ctx, hmmio, data.wrapping_sub(4) as i32, SEEK_SET);
                wr(ctx, tmp, new_size);
                mmioWrite(ctx, hmmio, tmp, 4);
            }
        }
        wr(ctx, lpck.wrapping_add(16), 0);
    }
    let size = rd(ctx, lpck.wrapping_add(4));
    mmioSeek(
        ctx,
        hmmio,
        data.wrapping_add(size.wrapping_add(1) & !1) as i32,
        SEEK_SET,
    );
    MMSYSERR_NOERROR
}

/// mmioCreateChunk: a chunk header written at the position (MMIO_CREATERIFF/LIST: those, with
/// the type), the MMCKINFO marked dirty for mmioAscend.
// Wine: dlls/winmm/mmio.c mmioCreateChunk
#[win32_derive::dllexport(nolock)]
pub fn mmioCreateChunk(ctx: &mut Context, hmmio: u32, lpck: u32, wFlags: u32) -> u32 {
    let old = mmioSeek(ctx, hmmio, 0, SEEK_CUR) as u32;
    if wFlags == MMIO_CREATELIST {
        wr(ctx, lpck, FOURCC_LIST);
    } else if wFlags == MMIO_CREATERIFF {
        wr(ctx, lpck, FOURCC_RIFF);
    }
    wr(ctx, lpck.wrapping_add(12), old.wrapping_add(8));
    let id = rd(ctx, lpck);
    // The header: id and size, and the type for RIFF and LIST.
    let size: u32 = if id == FOURCC_RIFF || id == FOURCC_LIST {
        12
    } else {
        8
    };
    wr(ctx, lpck.wrapping_add(16), MMIO_DIRTY);
    let ix = mmioWrite(ctx, hmmio, lpck, size);
    if ix != size as i32 {
        mmioSeek(ctx, hmmio, old as i32, SEEK_SET);
        return MMIOERR_CANNOTWRITE;
    }
    MMSYSERR_NOERROR
}

/// mmioRenameA: the rename message to the procedure the MMIOINFO (or the name's extension)
/// names; DOS by default.
// Wine: dlls/winmm/mmio.c mmioRenameA
#[win32_derive::dllexport(nolock)]
pub fn mmioRenameA(
    ctx: &mut Context,
    szFileName: u32,
    szNewFileName: u32,
    lpmmioinfo: u32,
    _dwFlags: u32,
) -> u32 {
    let (fcc, pproc) = if lpmmioinfo != 0 {
        (
            get(ctx, lpmmioinfo, info::FCC_IOPROC),
            get(ctx, lpmmioinfo, info::IOPROC),
        )
    } else {
        (0, 0)
    };
    let mut proc_ = None;
    if lpmmioinfo != 0 && fcc == 0 && pproc == 0 {
        let name = ctx.memory.read_str(szFileName).into_bytes();
        let ext = parse_ext(&name);
        if ext != 0 {
            proc_ = find_proc(ext);
        }
    }
    let proc_ = if lpmmioinfo == 0 || (fcc == 0 && pproc == 0 && proc_.is_none()) {
        Some(Proc::Dos)
    } else if pproc == 0 {
        find_proc(fcc)
    } else {
        Some(Proc::Guest(pproc))
    };
    let Some(proc_) = proc_ else {
        return MMSYSERR_INVALPARAM;
    };
    match proc_ {
        // The program's procedure gets the caller's MMIOINFO, as in Wine.
        Proc::Guest(f) => {
            let f = ctx.indirect32(f);
            ctx.call_guest(f, &[lpmmioinfo, MMIOM_RENAME, szFileName, szNewFileName])
        }
        Proc::Dos => dos_proc(ctx, 0, MMIOM_RENAME, szFileName, szNewFileName),
        Proc::Mem => mem_proc(ctx, 0, MMIOM_RENAME),
    }
}

#[cfg(test)]
#[path = "mmio_tests.rs"]
mod mmio_tests;

#[cfg(test)]
#[path = "mmio_parse_tests.rs"]
mod mmio_parse_tests;

#[cfg(test)]
#[path = "mmio_review_tests.rs"]
mod mmio_review_tests;

#[cfg(test)]
mod h77_scratch_tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    #[test]
    fn h77_thread_scratch_reuses_per_thread_slot_and_isolates_threads() {
        in_own_process(
            concat!(
                module_path!(),
                "::h77_thread_scratch_reuses_per_thread_slot_and_isolates_threads"
            ),
            || {
                let mut mem = runtime::Memory::leak_new(8 << 20);
                crate::kernel32::init_state(0, 0..0);
                {
                    let mut m = crate::kernel32::mappings();
                    m.set_limit(8 << 20);
                    m.reserve(runtime::Mapping {
                        desc: "test low".into(),
                        addr: 0,
                        size: 0x20_0000,
                        section: false,
                    });
                }
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                let a1 = thread_scratch(&mut ctx).expect("first scratch alloc");
                let a2 = thread_scratch(&mut ctx).expect("cached scratch slot");
                assert_eq!(a1, a2, "same thread must reuse its scratch slot");

                let mem2 = mem.unsafe_clone();
                let b1 = std::thread::spawn(move || {
                    let mut ctx2 = context();
                    ctx2.memory = mem2;
                    let s1 = thread_scratch(&mut ctx2).expect("worker scratch alloc");
                    let s2 = thread_scratch(&mut ctx2).expect("worker cached scratch slot");
                    assert_eq!(s1, s2);
                    s1
                })
                .join()
                .unwrap();
                assert_ne!(
                    a1, b1,
                    "distinct threads must receive non-overlapping scratch slots"
                );
            },
        );
    }
}
