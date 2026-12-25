//! Filesystem access, as the emulated program sees it.
//!
//! Natively this is a thin wrapper over `std::fs`. In the browser there is no
//! filesystem at all, so the wasm build serves an in-memory tree that the page
//! fills in before starting the program (see [`mount`]).

use std::{
    io::{Read, Result, Seek, Write},
    path::{Path, PathBuf},
};

/// How to open a file, mirroring the subset of `std::fs::OpenOptions` that
/// CreateFile needs.
#[derive(Default, Clone, Copy)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    /// Fail if the file already exists.
    pub create_new: bool,
    pub truncate: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Default::default()
    }

    pub fn read(&mut self, read: bool) -> &mut Self {
        self.read = read;
        self
    }
    pub fn write(&mut self, write: bool) -> &mut Self {
        self.write = write;
        self
    }
    pub fn create(&mut self, create: bool) -> &mut Self {
        self.create = create;
        self
    }
    pub fn create_new(&mut self, create_new: bool) -> &mut Self {
        self.create_new = create_new;
        self
    }
    pub fn truncate(&mut self, truncate: bool) -> &mut Self {
        self.truncate = truncate;
        self
    }

    pub fn open(&self, path: impl AsRef<Path>) -> Result<File> {
        open(path.as_ref(), *self)
    }
}

/// A count of the changes to which files exist (creating, removing, renaming, copying, mounting
/// a file or directory, or changing the current directory). A caller that remembers a lookup
/// that failed can trust it while this is unchanged (kernel32's cache of missing files).
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

/// After a change to which files exist (see `generation`).
fn changed() {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// `imp::open`; one that creates a file counts as a change once it's done. Opening a file that
/// exists (to write, append or truncate it) changes nothing about which files exist: a log
/// appended every frame would otherwise invalidate kernel32's missing-file cache every frame.
pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
    let creates = (options.create || options.create_new) && !imp::exists(path);
    let r = imp::open(path, options);
    if creates {
        changed();
    }
    r
}

std::thread_local! {
    static LOCAL_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` (reads, an open) so that one that would wait for the page to download bytes (the
/// web, files not here yet) fails at once with `ErrorKind::WouldBlock` (`would_wait`) instead,
/// having read nothing more. The caller then waits for them (`fetch`) holding nothing another
/// thread needs, and reads again: winapi hands its thread's turn over meanwhile, as a blocking
/// read on Windows blocks only its own thread, so the program's audio and timer threads run on
/// (issue 1880).
pub fn local_only<R>(f: impl FnOnce() -> R) -> R {
    /// Puts the flag back however `f` ends (a panic unwinding through it too).
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            LOCAL_ONLY.with(|l| l.set(self.0));
        }
    }
    let _restore = Restore(LOCAL_ONLY.with(|l| l.replace(true)));
    f()
}

fn is_local_only() -> bool {
    LOCAL_ONLY.with(|l| l.get())
}

fn would_block() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        "waits for a download (local_only)",
    )
}

/// The error of a read or open that `local_only` stopped before it waited for a download.
pub fn would_wait(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
}

/// What a read (`File::fetch_for`) or an open (`Fetch::whole`) waits for the page to download.
/// (Natively nothing is downloaded: only the web reads it.)
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub struct Fetch {
    path: String,
    offset: u64,
    /// None: the whole file.
    len: Option<u64>,
}

impl Fetch {
    /// The whole file at `path` (an open, which reads a small file whole).
    pub fn whole(path: &Path) -> Self {
        Fetch {
            path: imp::fetch_path(path),
            offset: 0,
            len: None,
        }
    }
}

/// Wait until the page has what `f` names (downloaded, nothing copied): the read or open that
/// `local_only` stopped then finds it. Takes no lock that a reader holds (nor the host's
/// channel), so other threads read, play audio and run meanwhile. False if the page couldn't
/// get it (the read that follows says what's wrong).
pub fn fetch(f: &Fetch) -> bool {
    imp::fetch(f)
}

/// Natively: the next read in `local_only` waits for a download of `ms` (it fails with
/// WouldBlock, and `fetch` takes `ms`); one outside `local_only` takes `ms` itself, as the web's
/// reads did while their thread held its turn. Tests of the hand-over (winapi kernel32
/// file_fetch_tests.rs); 0: off.
#[cfg(not(target_family = "wasm"))]
pub fn simulate_slow_fetch(ms: u32) {
    imp::SLOW_FETCH_MS.store(ms, std::sync::atomic::Ordering::SeqCst);
}

/// As `simulate_slow_fetch`, for the next open (the web's open of a small file reads it whole).
#[cfg(not(target_family = "wasm"))]
pub fn simulate_slow_open(ms: u32) {
    imp::SLOW_OPEN_MS.store(ms, std::sync::atomic::Ordering::SeqCst);
}

pub fn remove_file(path: &Path) -> Result<()> {
    let r = imp::remove_file(path);
    changed();
    r
}

pub fn create_dir(path: &Path) -> Result<()> {
    let r = imp::create_dir(path);
    changed();
    r
}

pub fn remove_dir(path: &Path) -> Result<()> {
    let r = imp::remove_dir(path);
    changed();
    r
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    let r = imp::rename(from, to);
    changed();
    r
}

pub fn copy(from: &Path, to: &Path) -> Result<()> {
    let r = imp::copy(from, to);
    changed();
    r
}

/// A second name `to` for the file `from` (a hard link: one file, so what is written through
/// either name is read through the other). Err(Unsupported) where the store can't give a file
/// two names: the browser's (`mem`: the page keeps one copy per path) and THESEUS_FS_OVERLAY's
/// in-memory files; the caller reports the refusal (kernel32 CreateHardLink).
pub fn hard_link(from: &Path, to: &Path) -> Result<()> {
    let r = imp::hard_link(from, to);
    changed();
    r
}

/// Whether `a` and `b` are two names of one existing file (a hard link's, `hard_link`), by the
/// host's file identity. False when either is missing, and where the store has no second names
/// (the browser's, THESEUS_FS_OVERLAY's in-memory files): there a file is its path.
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        imp::same_file(a, b)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (a, b);
        false
    }
}

static OPEN_STORES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The program ends without closing its files: the page gets what it wrote to them (issue
/// 3072). The native hosts' files have it already.
pub fn store_open_files() {
    OPEN_STORES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_family = "wasm")]
    imp::store_open("/");
}

/// How many times `store_open_files` ran (for tests on native hosts where files are already on
/// disk).
pub fn open_stores_counted() -> u64 {
    OPEN_STORES.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_current_dir(path: &Path) -> Result<()> {
    let r = imp::set_current_dir(path);
    changed();
    r
}

/// One entry of a directory listing.
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub len: u64,
}

pub fn read(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    OpenOptions::new()
        .read(true)
        .open(path)?
        .read_to_end(&mut buf)?;
    Ok(buf)
}

/// The largest in-memory file (the browser's files, the native overlay): 4 GiB, what a FAT32
/// volume holds and more than wasm32 memory. A write past it fails as a full disk would.
const MEM_FILE_MAX: u64 = 1 << 32;

fn disk_full() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::StorageFull,
        "write past what an in-memory file can hold",
    )
}

/// Write `buf` at `pos` into an in-memory file's bytes, growing them with zeros as needed. A
/// position the guest chose (SetFilePointerEx) past what memory holds is an error, as a full disk
/// is: never a wrapped `pos + len` and a panic, a position cut to 32 bits, or an allocation abort
/// (issue 958).
fn mem_write_at(data: &mut Vec<u8>, pos: u64, buf: &[u8]) -> Result<usize> {
    let end = pos
        .checked_add(buf.len() as u64)
        .filter(|&end| end <= MEM_FILE_MAX)
        .and_then(|end| usize::try_from(end).ok())
        .ok_or_else(disk_full)?;
    let start = end - buf.len();
    if data.len() < end {
        data.try_reserve(end - data.len())
            .map_err(|_| disk_full())?;
        data.resize(end, 0);
    }
    data.get_mut(start..end)
        .ok_or_else(disk_full)?
        .copy_from_slice(buf);
    Ok(buf.len())
}

/// Read from an in-memory file's bytes at `pos` into `buf`: how many bytes there were (0 at or
/// past the end, whatever `pos` is).
/// Set an in-memory file's length (SetEndOfFile), growing it with zeros: past what memory holds,
/// an error as a full disk (issue 958), not a length cut to 32 bits or an allocation abort.
fn mem_set_len(data: &mut Vec<u8>, len: u64) -> Result<()> {
    let len = Some(len)
        .filter(|&len| len <= MEM_FILE_MAX)
        .and_then(|len| usize::try_from(len).ok())
        .ok_or_else(disk_full)?;
    if len > data.len() {
        data.try_reserve(len - data.len())
            .map_err(|_| disk_full())?;
    }
    data.resize(len, 0);
    Ok(())
}

fn mem_read_at(data: &[u8], pos: u64, buf: &mut [u8]) -> usize {
    let start = usize::try_from(pos).unwrap_or(usize::MAX).min(data.len());
    let src = data.get(start..).unwrap_or_default();
    let n = buf.len().min(src.len());
    if let (Some(dst), Some(src)) = (buf.get_mut(..n), src.get(..n)) {
        dst.copy_from_slice(src);
    }
    n
}

#[cfg(test)]
#[path = "fs_tests_pos.rs"]
mod tests_pos;

#[cfg(test)]
#[path = "fs_tests_versions.rs"]
mod tests_versions;

#[cfg(test)]
#[path = "fs_tests_link.rs"]
mod tests_link;

#[cfg(test)]
#[path = "fs_tests_same_file.rs"]
mod tests_same_file;

#[cfg(test)]
#[path = "fs_tests_create_visible.rs"]
mod tests_create_visible;

#[cfg(test)]
#[path = "tests_perf_fix1_fs.rs"]
mod tests_perf_fix1_fs;

#[cfg(not(target_family = "wasm"))]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// `THESEUS_FS_OVERLAY=1` (the test bots): what the program writes stays in this process's
    /// memory. A file opened to write is copied up from the disk, a deletion only hides it, and
    /// reads see the overlay first. Forked copies of the process (winapi tfork.rs) inherit the
    /// overlay, so each has its own files; a new process starts again from the disk, so a run's
    /// input trace replays to the same files.
    fn overlay_on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| envvar::var("THESEUS_FS_OVERLAY").is_ok_and(|v| v == "1"))
    }

    #[derive(Clone)]
    enum Entry {
        File(Arc<Mutex<Vec<u8>>>),
        Dir,
        Deleted,
    }

    static OVERLAY: Mutex<Option<HashMap<PathBuf, Entry>>> = Mutex::new(None);

    /// The overlay's key for `path`: absolute, `.` and `..` resolved.
    fn key(path: &Path) -> PathBuf {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(path)
        };
        let mut out = PathBuf::new();
        for c in abs.components() {
            match c {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                c => out.push(c),
            }
        }
        out
    }

    fn lookup(path: &Path) -> Option<Entry> {
        if !overlay_on() {
            return None;
        }
        OVERLAY.lock().unwrap().as_ref()?.get(&key(path)).cloned()
    }

    fn set(path: &Path, e: Entry) {
        OVERLAY
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(key(path), e);
    }

    fn not_found() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::NotFound, "not found")
    }

    /// The file and its position, kept here rather than in the kernel (reads and writes are
    /// positioned): a forked process (the test bots' snapshots, winapi tfork.rs) shares the
    /// kernel's file offsets with its parent, so each process keeps its own. With the overlay,
    /// a file opened to write is in memory.
    pub enum File {
        Disk(std::fs::File, u64),
        Mem(Arc<Mutex<Vec<u8>>>, u64),
    }

    impl File {
        pub fn set_len(&mut self, len: u64) -> Result<()> {
            match self {
                File::Disk(f, _) => f.set_len(len),
                File::Mem(m, _) => mem_set_len(&mut m.lock().unwrap(), len),
            }
        }
    }

    /// `super::simulate_slow_fetch`: a download the next read waits for (ms; 0: none).
    pub static SLOW_FETCH_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// `super::simulate_slow_open`: a download the next open waits for (ms; 0: none).
    pub static SLOW_OPEN_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Native files are all here: only `simulate_slow_fetch` and `simulate_slow_open` wait.
    pub fn fetch(_: &Fetch) -> bool {
        let ms = SLOW_FETCH_MS.swap(0, std::sync::atomic::Ordering::SeqCst)
            + SLOW_OPEN_MS.swap(0, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
        true
    }

    pub fn fetch_path(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    impl File {
        /// What reading `n` bytes from here would download (see super::Fetch).
        pub fn fetch_for(&self, n: usize) -> Fetch {
            let pos = match self {
                File::Disk(_, pos) | File::Mem(_, pos) => *pos,
            };
            Fetch {
                path: String::new(),
                offset: pos,
                len: Some(n as u64),
            }
        }
    }

    impl Read for File {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            // (simulate_slow_fetch: the download this read waits for.)
            if SLOW_FETCH_MS.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                if is_local_only() {
                    return Err(would_block());
                }
                fetch(&self.fetch_for(buf.len()));
            }
            match self {
                File::Disk(f, pos) => {
                    let n = read_at(f, buf, *pos)?;
                    *pos += n as u64;
                    Ok(n)
                }
                File::Mem(m, pos) => {
                    let n = mem_read_at(&m.lock().unwrap(), *pos, buf);
                    *pos += n as u64;
                    Ok(n)
                }
            }
        }
    }

    impl Write for File {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            match self {
                File::Disk(f, pos) => {
                    let n = write_at(f, buf, *pos)?;
                    *pos += n as u64;
                    Ok(n)
                }
                File::Mem(m, pos) => {
                    let n = mem_write_at(&mut m.lock().unwrap(), *pos, buf)?;
                    *pos += n as u64;
                    Ok(n)
                }
            }
        }
        fn flush(&mut self) -> Result<()> {
            match self {
                File::Disk(f, _) => f.flush(),
                File::Mem(..) => Ok(()),
            }
        }
    }

    impl Seek for File {
        fn seek(&mut self, pos: std::io::SeekFrom) -> Result<u64> {
            let (len, cur) = match self {
                File::Disk(f, p) => (f.metadata()?.len(), p),
                File::Mem(m, p) => (m.lock().unwrap().len() as u64, p),
            };
            let new = match pos {
                std::io::SeekFrom::Start(n) => Some(n),
                std::io::SeekFrom::Current(d) => cur.checked_add_signed(d),
                std::io::SeekFrom::End(d) => len.checked_add_signed(d),
            };
            let Some(new) = new else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "seek before start",
                ));
            };
            *cur = new;
            Ok(new)
        }
    }

    #[cfg(unix)]
    fn read_at(f: &std::fs::File, buf: &mut [u8], pos: u64) -> Result<usize> {
        std::os::unix::fs::FileExt::read_at(f, buf, pos)
    }
    #[cfg(unix)]
    fn write_at(f: &std::fs::File, buf: &[u8], pos: u64) -> Result<usize> {
        std::os::unix::fs::FileExt::write_at(f, buf, pos)
    }
    #[cfg(windows)]
    fn read_at(f: &std::fs::File, buf: &mut [u8], pos: u64) -> Result<usize> {
        std::os::windows::fs::FileExt::seek_read(f, buf, pos)
    }
    #[cfg(windows)]
    fn write_at(f: &std::fs::File, buf: &[u8], pos: u64) -> Result<usize> {
        std::os::windows::fs::FileExt::seek_write(f, buf, pos)
    }

    pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
        // (simulate_slow_open: the download this open waits for.)
        if SLOW_OPEN_MS.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            if is_local_only() {
                return Err(would_block());
            }
            fetch(&Fetch::whole(path));
        }
        if overlay_on() {
            let writes = options.write || options.create || options.create_new || options.truncate;
            match lookup(path) {
                Some(Entry::File(m)) => {
                    if options.create_new {
                        return Err(std::io::ErrorKind::AlreadyExists.into());
                    }
                    if options.truncate {
                        m.lock().unwrap().clear();
                    }
                    return Ok(File::Mem(m, 0));
                }
                Some(Entry::Dir) => return Err(std::io::ErrorKind::IsADirectory.into()),
                Some(Entry::Deleted) => {
                    if !(options.create || options.create_new) {
                        return Err(not_found());
                    }
                    let m = Arc::new(Mutex::new(Vec::new()));
                    set(path, Entry::File(m.clone()));
                    return Ok(File::Mem(m, 0));
                }
                None if writes => {
                    let on_disk = path.is_file();
                    if on_disk && options.create_new {
                        return Err(std::io::ErrorKind::AlreadyExists.into());
                    }
                    if !on_disk && !(options.create || options.create_new) {
                        return Err(not_found());
                    }
                    if !on_disk && !path.parent().is_some_and(is_dir) {
                        return Err(not_found());
                    }
                    let data = if on_disk && !options.truncate {
                        std::fs::read(path)?
                    } else {
                        Vec::new()
                    };
                    let m = Arc::new(Mutex::new(data));
                    set(path, Entry::File(m.clone()));
                    return Ok(File::Mem(m, 0));
                }
                None => {}
            }
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.read(options.read)
            .write(options.write)
            .create(options.create)
            .create_new(options.create_new)
            .truncate(options.truncate);
        opts.open(path).map(|f| File::Disk(f, 0))
    }

    pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        let disk = std::fs::read_dir(path);
        if disk.is_err() && !(overlay_on() && matches!(lookup(path), Some(Entry::Dir))) {
            return Err(disk.err().unwrap());
        }
        if let Ok(rd) = disk {
            for entry in rd {
                let entry = entry?;
                let meta = entry.metadata().ok();
                entries.push(DirEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    is_dir: meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                    len: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                });
            }
        }
        if overlay_on() {
            let dir = key(path);
            if let Some(ov) = OVERLAY.lock().unwrap().as_ref() {
                for (p, e) in ov {
                    if p.parent() != Some(dir.as_path()) {
                        continue;
                    }
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    entries.retain(|d| d.name != name);
                    match e {
                        Entry::File(m) => entries.push(DirEntry {
                            name,
                            is_dir: false,
                            len: m.lock().unwrap().len() as u64,
                        }),
                        Entry::Dir => entries.push(DirEntry {
                            name,
                            is_dir: true,
                            len: 0,
                        }),
                        Entry::Deleted => {}
                    }
                }
            }
        }
        Ok(entries)
    }

    pub fn remove_file(path: &Path) -> Result<()> {
        if overlay_on() {
            if !exists(path) {
                return Err(not_found());
            }
            set(path, Entry::Deleted);
            return Ok(());
        }
        std::fs::remove_file(path)
    }

    pub fn exists(path: &Path) -> bool {
        match lookup(path) {
            Some(Entry::Deleted) => false,
            Some(_) => true,
            None => path.exists(),
        }
    }

    pub fn current_dir() -> Result<PathBuf> {
        std::env::current_dir()
    }

    pub fn set_current_dir(path: &Path) -> Result<()> {
        std::env::set_current_dir(path)
    }

    pub fn is_dir(path: &Path) -> bool {
        match lookup(path) {
            Some(Entry::Dir) => true,
            Some(_) => false,
            None => path.is_dir(),
        }
    }

    pub fn create_dir(path: &Path) -> Result<()> {
        if overlay_on() {
            if exists(path) {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            set(path, Entry::Dir);
            return Ok(());
        }
        std::fs::create_dir(path)
    }

    pub fn remove_dir(path: &Path) -> Result<()> {
        if overlay_on() {
            if !is_dir(path) {
                return Err(not_found());
            }
            set(path, Entry::Deleted);
            return Ok(());
        }
        std::fs::remove_dir(path)
    }

    /// The contents of `path` for a copy or rename in the overlay.
    fn contents(path: &Path) -> Result<Vec<u8>> {
        match lookup(path) {
            Some(Entry::File(m)) => Ok(m.lock().unwrap().clone()),
            Some(_) => Err(not_found()),
            None => std::fs::read(path),
        }
    }

    pub fn rename(from: &Path, to: &Path) -> Result<()> {
        if overlay_on() {
            if is_dir(from) {
                return Err(std::io::Error::other("overlay: renaming a directory"));
            }
            let data = contents(from)?;
            set(to, Entry::File(Arc::new(Mutex::new(data))));
            set(from, Entry::Deleted);
            return Ok(());
        }
        std::fs::rename(from, to)
    }

    pub fn copy(from: &Path, to: &Path) -> Result<()> {
        if overlay_on() {
            let data = contents(from)?;
            set(to, Entry::File(Arc::new(Mutex::new(data))));
            return Ok(());
        }
        std::fs::copy(from, to).map(|_| ())
    }

    pub fn hard_link(from: &Path, to: &Path) -> Result<()> {
        if overlay_on() {
            // The overlay's files are per-path buffers, copied up from the disk on a write: a
            // disk link would bypass it, a shared buffer would miss handles opened before.
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "THESEUS_FS_OVERLAY: no hard links",
            ));
        }
        std::fs::hard_link(from, to)
    }

    /// `same_file`: the host's device and inode numbers (unix); never on the overlay, whose
    /// files are per path and can't be linked (`hard_link`), nor on a host without them.
    pub fn same_file(a: &Path, b: &Path) -> bool {
        if overlay_on() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            match (std::fs::metadata(a), std::fs::metadata(b)) {
                (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
                _ => false,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (a, b);
            false
        }
    }
}

/// The browser's filesystem: in memory, with the program's files held by the page. Also built
/// natively for its unit tests, with a stand-in for the page (`page`).
#[cfg(any(target_family = "wasm", test))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod mem {
    use std::{
        collections::{BTreeMap, HashMap},
        sync::{
            Arc, Mutex, MutexGuard, Weak,
            atomic::{AtomicU32, Ordering},
        },
    };

    use super::*;

    /// The page's side of the files: the host's file calls.
    #[cfg(target_family = "wasm")]
    mod page {
        pub fn read_file(path: &str, offset: Option<u64>, buf: &mut [u8]) -> bool {
            crate::host().read_file(path, offset, buf, false) == 1
        }
        /// As read_file, but 3 instead of waiting for a download (super::super::local_only).
        pub fn read_file_local(path: &str, offset: Option<u64>, buf: &mut [u8]) -> i32 {
            crate::host().read_file(path, offset, buf, true)
        }
        pub fn fetch_file(path: &str, offset: u64, len: Option<u64>) -> bool {
            crate::host().fetch_file(path, offset, len)
        }
        pub fn persist_file(path: &str, data: &[u8]) -> bool {
            crate::host().persist_file(path, data)
        }
        pub fn forget_file(path: &str) {
            crate::host().forget_file(path)
        }
    }

    /// A stand-in for the page in unit tests: the files it keeps, by path.
    #[cfg(not(target_family = "wasm"))]
    pub(super) mod page {
        use std::{
            collections::{BTreeMap, BTreeSet},
            sync::Mutex,
        };

        pub static FILES: Mutex<BTreeMap<String, Vec<u8>>> = Mutex::new(BTreeMap::new());

        pub fn read_file(path: &str, offset: Option<u64>, buf: &mut [u8]) -> bool {
            let files = FILES.lock().unwrap();
            let Some(data) = files.get(path) else {
                return false;
            };
            let at = offset.unwrap_or(0) as usize;
            if at + buf.len() > data.len() {
                return false;
            }
            buf.copy_from_slice(&data[at..at + buf.len()]);
            true
        }
        /// Paths whose local reads would wait for a download (3) until fetched (tests).
        pub static NOT_HERE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

        /// 1 read, 2 not, 3 it would wait (NOT_HERE).
        pub fn read_file_local(path: &str, offset: Option<u64>, buf: &mut [u8]) -> i32 {
            if NOT_HERE.lock().unwrap().contains(path) {
                return 3;
            }
            if read_file(path, offset, buf) { 1 } else { 2 }
        }
        pub fn fetch_file(path: &str, _offset: u64, _len: Option<u64>) -> bool {
            NOT_HERE.lock().unwrap().remove(path);
            true
        }
        /// A test's hook, run as the page is given a new version of the path it names, before
        /// it replaces the old one.
        pub type PersistHook = (String, Box<dyn FnOnce() + Send>);
        pub static ON_PERSIST: Mutex<Option<PersistHook>> = Mutex::new(None);

        pub fn persist_file(path: &str, data: &[u8]) -> bool {
            let hook = {
                let mut hook = ON_PERSIST.lock().unwrap();
                match hook.as_ref() {
                    Some((p, _)) if p == path => hook.take(),
                    _ => None,
                }
            };
            if let Some((_, f)) = hook {
                f();
            }
            FILES
                .lock()
                .unwrap()
                .insert(path.to_string(), data.to_vec());
            true
        }
        pub fn forget_file(path: &str) {
            FILES.lock().unwrap().remove(path);
        }
    }

    /// A file's contents: in memory (mounted, or written where the page couldn't keep it), or
    /// held by the page (the program's files, and what it wrote), which reads them into wasm
    /// memory when the program does (host read_file): a large file is never all in memory.
    enum Content {
        Data(Vec<u8>),
        /// The length, and an id naming this version of the file in the block cache.
        Remote(u64, u32),
    }

    impl Content {
        fn len(&self) -> u64 {
            match self {
                Content::Data(d) => d.len() as u64,
                Content::Remote(n, _) => *n,
            }
        }

        fn remote(len: u64) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(1);
            Content::Remote(len, NEXT.fetch_add(1, Ordering::Relaxed))
        }
    }

    /// The contents of `path`: what its open handles have written (see Live), else what is
    /// stored, fetched from the page if remote. The fs lock isn't held while the page is asked.
    fn contents(path: &str) -> Option<Result<Vec<u8>>> {
        if let Some(live) = live_of(path) {
            return Some(Ok(lock(&live).data.clone()));
        }
        let len = match fs().as_ref().unwrap().files.get(path)? {
            Content::Data(d) => return Some(Ok(d.clone())),
            Content::Remote(n, _) => *n,
        };
        let mut data = vec![0; len as usize];
        Some(page_read(path, None, &mut data).map(|()| data))
    }

    /// page::read_file; under local_only, WouldBlock (and nothing read) instead of waiting for a
    /// download.
    fn page_read(path: &str, offset: Option<u64>, buf: &mut [u8]) -> Result<()> {
        if is_local_only() {
            return match page::read_file_local(path, offset, buf) {
                1 => Ok(()),
                3 => Err(would_block()),
                _ => Err(not_found()),
            };
        }
        if page::read_file(path, offset, buf) {
            Ok(())
        } else {
            Err(not_found())
        }
    }

    pub fn fetch(f: &Fetch) -> bool {
        page::fetch_file(&f.path, f.offset, f.len)
    }

    pub fn fetch_path(path: &Path) -> String {
        normalize(path)
    }

    /// Held while a file's contents change (its readers' version kept, the page given the new
    /// one, the new version recorded: retire, persist, files.insert) and while open takes a
    /// version. The fs lock isn't held across the page's calls, so without this a reader could
    /// open the old version between retire, which found no readers, and persist, and then read
    /// the new bytes, by path, into it (issue 974). Taken before the fs lock, never inside it.
    static CHANGING: Mutex<()> = Mutex::new(());

    fn changing() -> MutexGuard<'static, ()> {
        CHANGING.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `path` now holds `data`: given to the page to keep, and then read back from it like the
    /// program's other files, or kept here if the page couldn't.
    fn persist(path: &str, data: &[u8]) -> Content {
        if page::persist_file(path, data) {
            Content::remote(data.len() as u64)
        } else {
            Content::Data(data.to_vec())
        }
    }

    /// `path` is about to be rewritten, renamed or deleted. Its remote readers fetch what they
    /// haven't cached from the page by path, and the page keeps one copy per path: if readers
    /// have the current version open, keep its contents here for them until they close, so they
    /// go on reading what they opened (not the new contents mixed with their cached blocks, or
    /// nothing). Rare: a program that replaces a large file it still has open for reading.
    fn retire(path: &str) {
        let (len, id) = {
            let fs = fs();
            let fs = fs.as_ref().unwrap();
            match fs.files.get(path) {
                Some(&Content::Remote(len, id))
                    if fs.readers.contains_key(&id) && !fs.retired.contains_key(&id) =>
                {
                    (len, id)
                }
                _ => return,
            }
        };
        let mut data = vec![0; len as usize];
        if !page::read_file(path, None, &mut data) {
            log::warn!("{path}: couldn't keep the version its readers have open");
            return;
        }
        let mut fs = fs();
        let fs = fs.as_mut().unwrap();
        if fs.readers.contains_key(&id) {
            fs.retired.insert(id, data);
        }
    }

    /// How many retired versions are kept (for tests).
    #[cfg(test)]
    pub fn retired_versions() -> usize {
        fs().as_ref().unwrap().retired.len()
    }

    /// `buf.len()` bytes from `offset` of version `id` of the file at `path`: kept here if it
    /// was retired, else from the page.
    fn read_version(path: &str, id: u32, offset: u64, buf: &mut [u8]) -> Result<()> {
        // (Not while the file is being rewritten: the page's copy could be the new version by
        // the time it's read, cached as this one, issue 974. See CHANGING.)
        let _changing = changing();
        if let Some(data) = fs().as_ref().unwrap().retired.get(&id) {
            let at = offset as usize;
            let Some(part) = data.get(at..at + buf.len()) else {
                return Err(not_found());
            };
            buf.copy_from_slice(part);
            return Ok(());
        }
        page_read(path, Some(offset), buf)
    }

    /// An in-memory filesystem, keyed by absolute '/'-separated path.
    /// Directories are implied by the paths of the files inside them, or created empty.
    #[derive(Default)]
    struct MemFs {
        files: BTreeMap<String, Content>,
        /// Directories made with create_dir (they may have no files yet).
        dirs: std::collections::BTreeSet<String>,
        cwd: String,
        /// Remote readers open (File::remote), by the id of the version they read.
        readers: HashMap<u32, usize>,
        /// Versions rewritten, renamed or deleted while readers had them open: their contents,
        /// until the last of those readers closes (see retire).
        retired: HashMap<u32, Vec<u8>>,
        /// The files that handles which can change them have open, by path (see Live).
        live: HashMap<String, Weak<Mutex<Live>>>,
    }

    /// A file's bytes while a handle that can change it is open: the one copy that such a
    /// handle and every handle opened after it read and write, as handles to one file do on
    /// Windows (issue 3002: a program that opens by name the file it is still writing).
    /// Wine: recorded in deusex-web tools/wineprobe/kernel32_open_file_shared.wine.txt.
    /// The page gets them when a handle that changed them closes or flushes (File::store).
    ///
    /// A difference from Windows and the native hosts: a handle that was open to read before
    /// the first writer opened the file keeps the bytes it opened (its own copy, or the page's
    /// version: see File::remote), as it always did here; it doesn't see what the writer writes
    /// (Wine's record: "reader opened first").
    ///
    /// The open file goes with its name as a file does on the native hosts: renamed, its
    /// handles write the new name's file; deleted, they keep reading and writing bytes that are
    /// stored nowhere, and the name's next file is a new one (so also for a file open under a
    /// name another file is renamed to). Windows keeps a deleted file's name taken until the last
    /// handle closes, and refuses to replace an open file or to delete or rename one whose
    /// handles don't share FILE_SHARE_DELETE (Wine: dlls/ntdll/tests/file.c
    /// test_file_disposition_information, test_file_rename_information): kernel32 logs each
    /// (share.rs, wide.rs delete_file, move_guest).
    ///
    /// Locks: CHANGING, then the fs lock or a Live, never one inside the other. A handle
    /// that only reads a file nobody has open for writing holds its own copy and takes no lock.
    struct Live {
        /// The file's name now (changed only under CHANGING); None once it is deleted or
        /// another file took its name.
        path: Option<String>,
        data: Vec<u8>,
        /// Written since the page last got it.
        dirty: bool,
    }

    fn lock(live: &Mutex<Live>) -> MutexGuard<'_, Live> {
        live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The open file at `path`, if handles that can change it are open.
    fn live_of(path: &str) -> Option<Arc<Mutex<Live>>> {
        fs().as_ref().unwrap().live.get(path)?.upgrade()
    }

    static FS: Mutex<Option<MemFs>> = Mutex::new(None);

    fn fs() -> MutexGuard<'static, Option<MemFs>> {
        let mut fs = FS.lock().unwrap();
        if fs.is_none() {
            *fs = Some(MemFs {
                cwd: "/".into(),
                ..Default::default()
            });
        }
        fs
    }

    fn normalize(path: &Path) -> String {
        let path = path.to_string_lossy().replace('\\', "/");
        let mut parts: Vec<String> = Vec::new();
        if !path.starts_with('/') {
            let cwd = fs().as_ref().unwrap().cwd.clone();
            parts.extend(cwd.split('/').filter(|p| !p.is_empty()).map(String::from));
        }
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part.to_string()),
            }
        }
        format!("/{}", parts.join("/"))
    }

    fn not_found() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::NotFound, "no such file")
    }

    fn not_writable() -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "file not open for writing",
        )
    }

    /// Add a file to the in-memory filesystem. The page calls this for each
    /// file of the program's data before starting it.
    pub fn mount(path: &str, data: Vec<u8>) {
        let path = normalize(Path::new(path));
        fs().as_mut()
            .unwrap()
            .files
            .insert(path, Content::Data(data));
    }

    /// Add a file of `len` bytes whose contents the page supplies when it's opened.
    pub fn mount_remote(path: &str, len: u64) {
        let path = normalize(Path::new(path));
        fs().as_mut()
            .unwrap()
            .files
            .insert(path, Content::remote(len));
    }

    /// Blocks of the remote files the program reads in parts (File::remote), all files sharing
    /// up to MAX_BLOCKS of them, least recently used replaced first. Unreal games keep every package
    /// they load open (158 MB in Unreal Tournament) and read them in pieces of 1-64 KB, seeking
    /// all over; Deus Ex reads 64 KB again after every seek, 2 GB of reads to reach Liberty
    /// Island. Whole files in memory took 120-180 MB of wasm memory (which never shrinks), and
    /// a read-ahead window per file missed on most reads; this misses on few, nearly all while
    /// a level loads (each miss is a trip to the page).
    ///
    /// It holds host memory that wasm never gives back, so it starts at MIN_BLOCKS (8 MB) and
    /// grows only when a larger cache would have hit: a miss on a block it evicted lately (one
    /// of the last MAX_BLOCKS - size evicted, which a cache of MAX_BLOCKS would still hold) adds
    /// GROW blocks. Unreal's packages grow it to 32 MB within the first level load; Hitman: Blood
    /// Money reads its scenes and sound banks in long reads (DIRECT) and streams the rest front
    /// to back, every block found again within 2 MB of reads: it stays at 8 MB.
    /// THESEUS_FS_CACHE_MB=<n> fixes the size instead.
    const BLOCK: u64 = 256 << 10;
    const MIN_BLOCKS: usize = 32;
    const MAX_BLOCKS: usize = 128;
    const GROW: usize = 4;

    /// THESEUS_FS_CACHE_MB in blocks (at least two), if set.
    fn fixed_blocks() -> Option<usize> {
        static N: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        *N.get_or_init(|| {
            crate::env_var("THESEUS_FS_CACHE_MB")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|mb| ((mb << 20) / BLOCK).max(2) as usize)
        })
    }
    /// Reads at least this long go straight into the caller's buffer.
    const DIRECT: u64 = 1 << 20;

    #[derive(Default)]
    struct BlockCache {
        /// (file id, block number) -> index into `blocks`.
        index: HashMap<(u32, u64), usize>,
        blocks: Vec<Block>,
        clock: u64,
        /// The size, in blocks (0 until the first read).
        size: usize,
        /// Keys of the blocks evicted last, oldest first, while the cache may grow.
        ghosts: std::collections::VecDeque<(u32, u64)>,
        /// Blocks found here and fetched from the page (THESEUS_MEMSTAT).
        hits: u64,
        misses: u64,
    }

    struct Block {
        key: (u32, u64),
        data: Vec<u8>,
        used: u64,
    }

    static CACHE: Mutex<Option<BlockCache>> = Mutex::new(None);

    /// The block cache: bytes held, its size, and blocks found and fetched (THESEUS_MEMSTAT).
    pub fn cache_stats() -> (usize, usize, u64, u64) {
        let cache = CACHE.lock().unwrap();
        let (held, hits, misses) = cache.as_ref().map_or((0, 0, 0), |c| {
            (
                c.blocks.iter().map(|b| b.data.capacity()).sum(),
                c.hits,
                c.misses,
            )
        });
        let size = cache.as_ref().map_or(0, |c| c.size);
        (held, size * BLOCK as usize, hits, misses)
    }

    impl BlockCache {
        /// `buf.len()` bytes of the file (`id`, `len` bytes, at `path`) from `pos`.
        fn read(&mut self, path: &str, id: u32, len: u64, pos: u64, buf: &mut [u8]) -> Result<()> {
            let mut done = 0;
            while done < buf.len() {
                let at = pos + done as u64;
                let block = self.block(path, id, len, at / BLOCK)?;
                let off = (at % BLOCK) as usize;
                let take = (block.len() - off).min(buf.len() - done);
                buf[done..done + take].copy_from_slice(&block[off..off + take]);
                done += take;
            }
            Ok(())
        }

        /// Block `n` of the file, from the page if it isn't here.
        fn block(&mut self, path: &str, id: u32, len: u64, n: u64) -> Result<&[u8]> {
            self.clock += 1;
            let i = match self.index.get(&(id, n)) {
                Some(&i) => {
                    self.hits += 1;
                    i
                }
                None => {
                    // A read that would wait for a download (local_only) changes nothing here:
                    // no block evicted for it, no ghost, no growth. It's read before a victim is
                    // chosen (into a buffer of its own: a refused page read may have written part).
                    let size = BLOCK.min(len - n * BLOCK) as usize;
                    let fresh = if is_local_only() {
                        let mut data = vec![0; size];
                        read_version(path, id, n * BLOCK, &mut data)?;
                        Some(data)
                    } else {
                        None
                    };
                    self.misses += 1;
                    if self.size == 0 {
                        self.size = fixed_blocks().unwrap_or(MIN_BLOCKS);
                    }
                    if let Some(g) = self.ghosts.iter().position(|&k| k == (id, n)) {
                        // A larger cache would have had it.
                        self.ghosts.remove(g);
                        self.size = (self.size + GROW).min(MAX_BLOCKS);
                        if self.size == MAX_BLOCKS {
                            // Full size: no more growth to look out for.
                            self.ghosts.clear();
                        }
                        if self.size % MIN_BLOCKS == 0 {
                            log::info!("file block cache: grew to {} MB", self.size / 4);
                        }
                    }
                    let i = if self.blocks.len() < self.size {
                        self.blocks.push(Block {
                            key: (id, n),
                            data: Vec::new(),
                            used: 0,
                        });
                        self.blocks.len() - 1
                    } else {
                        let (i, old) = self
                            .blocks
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, b)| b.used)
                            .unwrap();
                        self.index.remove(&old.key);
                        if fixed_blocks().is_none() && self.size < MAX_BLOCKS {
                            self.ghosts.push_back(old.key);
                            while self.ghosts.len() > MAX_BLOCKS - self.size {
                                self.ghosts.pop_front();
                            }
                        }
                        i
                    };
                    let block = &mut self.blocks[i];
                    block.key = (id, n);
                    if let Some(data) = fresh {
                        block.data = data;
                    } else {
                        block.data.resize(size, 0);
                        if let Err(e) = read_version(path, id, n * BLOCK, &mut block.data) {
                            block.used = 0;
                            block.key = (0, 0);
                            return Err(e);
                        }
                    }
                    self.index.insert((id, n), i);
                    i
                }
            };
            let block = &mut self.blocks[i];
            block.used = self.clock;
            Ok(&block.data)
        }
    }

    /// A handle's bytes: its own copy of a file it only reads, or the open file it shares.
    enum Bytes {
        Own(Vec<u8>),
        Live(Arc<Mutex<Live>>),
    }

    pub struct File {
        path: String,
        data: Bytes,
        pos: u64,
        writable: bool,
        /// This handle changed the file (wrote, set its length, truncated or created it) since
        /// it last stored it. Only such a handle gives the page the file: programs open by name
        /// to look (a file's attributes, its length) while they write a save, and closing such
        /// a look must not replace the page's old save with half of the new one (issue 3070).
        changed: bool,
        /// A remote file larger than a block, opened for reading: its length and id. Reads go
        /// through the block cache (or, if long, straight into the caller's buffer) instead of
        /// the file being held whole. Smaller files are read whole when opened: one trip to the
        /// page either way, and a reader keeps what it opened if the program rewrites the file
        /// (as a remote reader does too, see retire).
        remote: Option<(u64, u32)>,
    }

    impl File {
        pub fn set_len(&mut self, len: u64) -> Result<()> {
            // (A remote reader, never writable, holds none of the file: it would store a hole.)
            // (A handle that can write always shares the open file: see open.)
            let Bytes::Live(live) = &self.data else {
                return Err(not_writable());
            };
            if !self.writable {
                return Err(not_writable());
            }
            let mut live = lock(live);
            mem_set_len(&mut live.data, len)?;
            live.dirty = true;
            self.changed = true;
            Ok(())
        }

        /// How long the file is now.
        fn len(&self) -> u64 {
            match (&self.remote, &self.data) {
                (Some((len, _)), _) => *len,
                (None, Bytes::Own(data)) => data.len() as u64,
                (None, Bytes::Live(live)) => lock(live).data.len() as u64,
            }
        }

        /// Give the page the file as it is now, if this handle changed it and the page hasn't
        /// got it since (another handle that changed it may have stored it: `dirty`). Whatever
        /// is dirty was made so by a handle that is still open and stores it at its close at
        /// the latest. A handle with its own copy has nothing to store: it can't write, and a
        /// remote reader holds none of the file.
        fn store(&mut self) {
            if !std::mem::take(&mut self.changed) {
                return;
            }
            let Bytes::Live(live) = &self.data else {
                return;
            };
            store(live);
        }
    }

    /// Give the page an open file as it is now, if it was written since the page last got it.
    fn store(live: &Mutex<Live>) {
        if !lock(live).dirty {
            return;
        }
        let _changing = changing();
        // (A deleted file's bytes go nowhere.)
        let Some(path) = lock(live).path.clone() else {
            return;
        };
        retire(&path);
        let content = {
            let mut live = lock(live);
            if !live.dirty {
                return;
            }
            live.dirty = false;
            persist(&path, &live.data)
        };
        fs().as_mut().unwrap().files.insert(path, content);
    }

    /// The program ends: store every file a handle changed and nobody closed, as Windows closes
    /// a process's handles (Microsoft: ExitProcess, "All of the object handles opened by the
    /// process are closed"). `std::process::exit` drops no File (issue 3072). `under`: the
    /// directory whose files are stored, "/" for all (the unit tests share one file system).
    pub fn store_open(under: &str) {
        let prefix = dir_prefix(under);
        let open: Vec<_> = fs()
            .as_ref()
            .unwrap()
            .live
            .iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .filter_map(|(_, live)| live.upgrade())
            .collect();
        for live in &open {
            store(live);
        }
    }

    impl File {
        /// What reading `n` bytes from here would download (see super::Fetch).
        pub fn fetch_for(&self, n: usize) -> Fetch {
            let len = self.remote.map_or(0, |(len, _)| len);
            Fetch {
                path: self.path.clone(),
                offset: self.pos,
                len: Some((n as u64).min(len.saturating_sub(self.pos))),
            }
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            self.store();
            let path = match &self.data {
                Bytes::Live(live) => lock(live).path.clone(),
                Bytes::Own(_) => None,
            };
            if let (Bytes::Live(live), Some(path)) = (&self.data, path) {
                // The last handle: the path's next open reads what is stored. (Handles are
                // added under the fs lock, so none can appear here.)
                let mut fs = fs();
                let fs = fs.as_mut().unwrap();
                if Arc::strong_count(live) == 1
                    && let Some(known) = fs.live.get(&path)
                    && std::ptr::eq(known.as_ptr(), Arc::as_ptr(live))
                {
                    fs.live.remove(&path);
                }
            }
            if let Some((_, id)) = self.remote {
                let mut fs = fs();
                let fs = fs.as_mut().unwrap();
                if let Some(n) = fs.readers.get_mut(&id) {
                    *n -= 1;
                    if *n == 0 {
                        fs.readers.remove(&id);
                        fs.retired.remove(&id);
                    }
                }
            }
        }
    }

    impl Read for File {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            if let Some((len, id)) = self.remote {
                let n = (buf.len() as u64).min(len.saturating_sub(self.pos));
                if n == 0 {
                    return Ok(0);
                }
                let buf = &mut buf[..n as usize];
                if n >= DIRECT {
                    // Straight into the caller's buffer (for ReadFile, the guest's).
                    read_version(&self.path, id, self.pos, buf)?;
                } else {
                    CACHE
                        .lock()
                        .unwrap()
                        .get_or_insert_with(Default::default)
                        .read(&self.path, id, len, self.pos, buf)?;
                }
                self.pos += n;
                return Ok(n as usize);
            }
            let n = match &self.data {
                Bytes::Own(data) => mem_read_at(data, self.pos, buf),
                Bytes::Live(live) => mem_read_at(&lock(live).data, self.pos, buf),
            };
            self.pos += n as u64;
            Ok(n)
        }
    }

    impl Write for File {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            let Bytes::Live(live) = &self.data else {
                return Err(not_writable());
            };
            if !self.writable {
                return Err(not_writable());
            }
            let n = {
                let mut live = lock(live);
                let n = mem_write_at(&mut live.data, self.pos, buf)?;
                live.dirty = true;
                self.changed = true;
                n
            };
            self.pos += n as u64;
            Ok(n)
        }

        fn flush(&mut self) -> Result<()> {
            self.store();
            Ok(())
        }
    }

    impl Seek for File {
        fn seek(&mut self, pos: std::io::SeekFrom) -> Result<u64> {
            use std::io::SeekFrom::*;
            // (Checked: positions are the guest's, issue 958.)
            let base = match pos {
                Start(n) => Some(n),
                Current(n) => self.pos.checked_add_signed(n),
                End(n) => self.len().checked_add_signed(n),
            };
            let Some(base) = base else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "seek before start",
                ));
            };
            self.pos = base;
            Ok(self.pos)
        }
    }

    pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
        let path = normalize(path);
        // (Not while the file is being rewritten: see CHANGING.)
        let _changing = changing();
        let (exists, live) = {
            let mut fs = fs();
            let fs = fs.as_mut().unwrap();
            let live = fs.live.get(&path).and_then(Weak::upgrade);
            if live.is_none() {
                // (Left by a handle that closed while a reader of the path held the file.)
                fs.live.remove(&path);
            }
            (fs.files.contains_key(&path), live)
        };
        if exists && options.create_new {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "file exists",
            ));
        }
        // Open already, by a handle that can change it: this one shares its bytes, whatever
        // is stored (an older version, or nothing yet for a file just created).
        if let Some(live) = live {
            if options.truncate {
                let mut live = lock(&live);
                live.data.clear();
                live.dirty = true;
            }
            return Ok(File {
                path,
                data: Bytes::Live(live),
                pos: 0,
                writable: options.write,
                changed: options.truncate,
                remote: None,
            });
        }
        // Read in parts: a large remote file the program only reads (OPEN_ALWAYS without write
        // access opens it with create, but leaves it as it is).
        // Counted as a reader of its version (see retire).
        let remote = {
            let mut fs = fs();
            let fs = fs.as_mut().unwrap();
            match fs.files.get(&path) {
                Some(&Content::Remote(n, id))
                    if n > BLOCK && !options.write && !options.truncate =>
                {
                    *fs.readers.entry(id).or_default() += 1;
                    Some((n, id))
                }
                _ => None,
            }
        };
        let data = match exists {
            _ if remote.is_some() => Vec::new(),
            true if !options.truncate => contents(&path).ok_or_else(not_found)??,
            true => Vec::new(),
            false if options.create || options.create_new => Vec::new(),
            false => return Err(not_found()),
        };
        // A newly created file is stored even if nothing is written to it, and a truncated one
        // is empty; an existing file opened as it is changes only when written.
        let changed = options.truncate || !exists;
        // A handle that can change the file (it writes, truncates or creates it) holds the
        // open file, which later opens of the path find; one that only reads holds its own copy
        // (and keeps it when a writer opens the file later: see Live).
        let data = if options.write || options.truncate || !exists {
            let live = Arc::new(Mutex::new(Live {
                path: Some(path.clone()),
                data,
                dirty: changed,
            }));
            let mut fs = fs();
            let fs = fs.as_mut().unwrap();
            fs.live.insert(path.clone(), Arc::downgrade(&live));
            if !exists {
                // It exists from here on, empty until a handle stores it: the name is taken,
                // directories list it, and a second open finds it.
                fs.files.insert(path.clone(), Content::Data(Vec::new()));
                super::changed();
            }
            Bytes::Live(live)
        } else {
            Bytes::Own(data)
        };
        Ok(File {
            path,
            data,
            pos: 0,
            writable: options.write,
            changed,
            remote,
        })
    }

    impl MemFs {
        /// The files' and created directories' paths inside the directory with `prefix`
        /// (dir_prefix), each file with its contents.
        fn under<'a>(
            &'a self,
            prefix: &'a str,
        ) -> impl Iterator<Item = (&'a str, Option<&'a Content>)> + 'a {
            use std::ops::Bound::{Included, Unbounded};
            let from = (Included(prefix), Unbounded);
            let files = (self.files.range::<str, _>(from))
                .take_while(move |(k, _)| k.starts_with(prefix))
                .map(|(k, c)| (k.as_str(), Some(c)));
            let dirs = (self.dirs.range::<str, _>(from))
                .take_while(move |k| k.starts_with(prefix))
                .map(|k| (k.as_str(), None));
            files.chain(dirs)
        }

        /// Whether `dir` (normalized) is a directory: the root, created, or holding something.
        fn is_dir(&self, dir: &str) -> bool {
            dir == "/" || self.dirs.contains(dir) || self.under(&dir_prefix(dir)).next().is_some()
        }

        /// `path` (normalized) went away: its directory stays, as it would on a disk, though no
        /// file is left in it to imply it.
        fn keep_parent(&mut self, path: &str) {
            if let Some((parent, _)) = path.rsplit_once('/') {
                if !parent.is_empty() {
                    self.dirs.insert(parent.to_string());
                }
            }
        }
    }

    pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
        let dir = normalize(path);
        let prefix = dir_prefix(&dir);
        let fs_guard = fs();
        let fs = fs_guard.as_ref().unwrap();
        if !fs.is_dir(&dir) || fs.files.contains_key(&dir) {
            return Err(not_found());
        }
        let mut entries: BTreeMap<String, DirEntry> = BTreeMap::new();
        // The files here that are open for writing: as long as what was written (see Live).
        let mut open = Vec::new();
        for (path, content) in fs.under(&prefix) {
            let rest = &path[prefix.len()..];
            match (rest.split_once('/'), content) {
                // A file directly in this directory.
                (None, Some(data)) => {
                    if let Some(live) = fs.live.get(path).and_then(Weak::upgrade) {
                        open.push((rest.to_string(), live));
                    }
                    entries.insert(
                        rest.to_string(),
                        DirEntry {
                            name: rest.to_string(),
                            is_dir: false,
                            len: data.len(),
                        },
                    );
                }
                // A created directory directly in this one, or something deeper: the first
                // component is a subdirectory.
                _ => {
                    let name = rest.split('/').next().unwrap();
                    entries.entry(name.to_string()).or_insert_with(|| DirEntry {
                        name: name.to_string(),
                        is_dir: true,
                        len: 0,
                    });
                }
            }
        }
        // (Their lengths without the fs lock: see Live's lock order.)
        drop(fs_guard);
        for (name, live) in open {
            if let Some(entry) = entries.get_mut(&name) {
                entry.len = lock(&live).data.len() as u64;
            }
        }
        // (An empty directory lists nothing.)
        Ok(entries.into_values().collect())
    }

    pub fn remove_file(path: &Path) -> Result<()> {
        let path = normalize(path);
        let _changing = changing();
        retire(&path);
        let (removed, open) = {
            let mut fs = fs();
            let fs = fs.as_mut().unwrap();
            let removed = fs.files.remove(&path);
            if removed.is_some() {
                fs.keep_parent(&path);
            }
            (removed, fs.live.remove(&path).and_then(|l| l.upgrade()))
        };
        // Handles still open on it keep its bytes, which are stored no more (see Live).
        if let Some(open) = open {
            lock(&open).path = None;
        }
        match removed {
            Some(_) => {
                page::forget_file(&path);
                Ok(())
            }
            None => Err(not_found()),
        }
    }

    /// The prefix every path inside `dir` starts with, without doubling the
    /// slash at the root.
    fn dir_prefix(dir: &str) -> String {
        if dir.ends_with('/') {
            dir.to_string()
        } else {
            format!("{dir}/")
        }
    }

    pub fn exists(path: &Path) -> bool {
        let path = normalize(path);
        let fs = fs();
        let fs = fs.as_ref().unwrap();
        // A file, or a directory (the root is always there, even before anything is mounted).
        fs.files.contains_key(&path) || fs.is_dir(&path)
    }

    pub fn is_dir(path: &Path) -> bool {
        let p = normalize(path);
        let fs = fs();
        let fs = fs.as_ref().unwrap();
        fs.is_dir(&p) && !fs.files.contains_key(&p)
    }

    pub fn create_dir(path: &Path) -> Result<()> {
        if exists(path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "exists",
            ));
        }
        let p = normalize(path);
        fs().as_mut().unwrap().dirs.insert(p);
        Ok(())
    }

    pub fn remove_dir(path: &Path) -> Result<()> {
        let p = normalize(path);
        let mut fs = fs();
        let fs = fs.as_mut().unwrap();
        // (A directory known only by its files is in `dirs` once they are gone, see keep_parent.)
        if p == "/" || fs.files.contains_key(&p) || !fs.is_dir(&p) {
            return Err(not_found());
        }
        if fs.under(&dir_prefix(&p)).next().is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "directory not empty",
            ));
        }
        fs.dirs.remove(&p);
        Ok(())
    }

    pub fn rename(from: &Path, to: &Path) -> Result<()> {
        let (from, to) = (normalize(from), normalize(to));
        let _changing = changing();
        // An open file moves with its handles (see Live): what they wrote so far is stored
        // under the new name, where they go on writing.
        let open = live_of(&from);
        let data = match open {
            Some(_) => None,
            None => Some(contents(&from).ok_or_else(not_found)??),
        };
        retire(&from);
        retire(&to);
        let content = match (&open, &data) {
            (Some(open), _) => {
                let mut open = lock(open);
                open.dirty = false;
                open.path = Some(to.clone());
                persist(&to, &open.data)
            }
            (None, data) => persist(&to, data.as_deref().unwrap_or_default()),
        };
        if from != to {
            page::forget_file(&from);
        }
        let replaced = {
            let mut fs = fs();
            let fs = fs.as_mut().unwrap();
            if fs.files.remove(&from).is_some() {
                fs.keep_parent(&from);
            }
            fs.live.remove(&from);
            let replaced = match &open {
                Some(open) => fs.live.insert(to.clone(), Arc::downgrade(open)),
                None => fs.live.remove(&to),
            };
            fs.files.insert(to, content);
            replaced.and_then(|l| l.upgrade())
        };
        // A file open under the new name is gone with its name, as in remove_file.
        if let Some(replaced) = replaced
            && !open.as_ref().is_some_and(|o| Arc::ptr_eq(o, &replaced))
        {
            lock(&replaced).path = None;
        }
        Ok(())
    }

    pub fn copy(from: &Path, to: &Path) -> Result<()> {
        let (from, to) = (normalize(from), normalize(to));
        let _changing = changing();
        let data = contents(&from).ok_or_else(not_found)??;
        retire(&to);
        let content = persist(&to, &data);
        // (Written into the target, as the native hosts' copy does: handles open on it read
        // the copy.)
        if let Some(open) = live_of(&to) {
            let mut open = lock(&open);
            open.data = data;
            open.dirty = false;
        }
        fs().as_mut().unwrap().files.insert(to, content);
        Ok(())
    }

    /// No second names: the page keeps one copy of a file per path (`persist`).
    pub fn hard_link(_from: &Path, _to: &Path) -> Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the browser's file store has no hard links",
        ))
    }

    pub fn current_dir() -> Result<PathBuf> {
        Ok(PathBuf::from(&fs().as_ref().unwrap().cwd))
    }

    pub fn set_current_dir(path: &Path) -> Result<()> {
        let path = normalize(path);
        if !exists(Path::new(&path)) {
            return Err(not_found());
        }
        fs().as_mut().unwrap().cwd = path;
        Ok(())
    }

    /// Issue 1880 review: a read refused because it would wait for a download (local_only) took
    /// a block for itself first: it evicted a live block and recorded a ghost of it.
    #[cfg(test)]
    #[test]
    fn a_refused_block_read_evicts_nothing() {
        let (a, b) = ("/t_probe_evict/a.u", "/t_probe_evict/b.u");
        for path in [a, b] {
            page::FILES
                .lock()
                .unwrap()
                .insert(path.into(), vec![7; 2 * BLOCK as usize]);
            mount_remote(path, 2 * BLOCK);
        }
        let mut cache = BlockCache {
            size: 2,
            ..Default::default()
        };
        let len = 2 * BLOCK;
        cache.block(a, 901, len, 0).unwrap();
        cache.block(a, 901, len, 1).unwrap();
        page::NOT_HERE.lock().unwrap().insert(b.into());
        let e = super::local_only(|| cache.block(b, 902, len, 0).map(|_| ())).unwrap_err();
        assert!(super::would_wait(&e), "{e}");
        assert!(
            cache.index.contains_key(&(901, 0)) && cache.index.contains_key(&(901, 1)),
            "the cached blocks stay"
        );
        assert!(cache.ghosts.is_empty(), "no ghost: {:?}", cache.ghosts);
        assert_eq!(
            (cache.size, cache.misses),
            (2, 2),
            "no growth, no miss counted"
        );
        // Once fetched, the read takes the least recently used block.
        page::fetch_file(b, 0, None);
        assert_eq!(cache.block(b, 902, len, 0).unwrap()[0], 7);
        assert!(!cache.index.contains_key(&(901, 0)) && cache.index.contains_key(&(902, 0)));
    }
}

#[cfg(target_family = "wasm")]
use mem as imp;

#[cfg(target_family = "wasm")]
pub use imp::cache_stats;
pub use imp::{File, current_dir, exists, is_dir, read_dir};

/// `imp::mount`: a file the page adds (a change, see `generation`).
#[cfg(target_family = "wasm")]
pub fn mount(path: &str, data: Vec<u8>) {
    imp::mount(path, data);
    changed();
}

/// `imp::mount_remote` (a change, see `generation`).
#[cfg(target_family = "wasm")]
pub fn mount_remote(path: &str, len: u64) {
    imp::mount_remote(path, len);
    changed();
}

/// The browser's filesystem (`mem`), with a stand-in for the page. The filesystem is global, so
/// each test works in a directory of its own.
#[cfg(test)]
mod tests {
    use super::mem::{self, page};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::Path;

    /// A file the page holds, `len` bytes of a pattern starting at `seed`, mounted as remote.
    fn mount_page_file(path: &str, len: usize, seed: u8) -> Vec<u8> {
        let data: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_add(seed)).collect();
        page::FILES
            .lock()
            .unwrap()
            .insert(path.to_string(), data.clone());
        mem::mount_remote(path, len as u64);
        data
    }

    fn page_len(path: &str) -> Option<usize> {
        page::FILES.lock().unwrap().get(path).map(|d| d.len())
    }

    fn open(
        path: &str,
        f: impl FnOnce(&mut super::OpenOptions) -> &mut super::OpenOptions,
    ) -> std::io::Result<mem::File> {
        f(&mut super::OpenOptions::new()).open_mem(path)
    }

    impl super::OpenOptions {
        fn open_mem(&self, path: &str) -> std::io::Result<mem::File> {
            mem::open(Path::new(path), *self)
        }
    }

    /// Whether `f` leaves the generation as it was, in one of a few tries (other tests change
    /// files at the same time).
    fn keeps_generation(mut f: impl FnMut()) -> bool {
        (0..50).any(|_| {
            let before = super::generation();
            f();
            super::generation() == before
        })
    }

    /// Rewriting or appending to a file that exists isn't a change to which files exist: the
    /// generation (kernel32's missing-file cache) stays. Creating one is a change.
    #[test]
    fn rewrite_keeps_generation() {
        let path = "/t_rewrite_gen/log.txt";
        let before = super::generation();
        open(path, |o| o.write(true).create(true))
            .unwrap()
            .write_all(b"a")
            .unwrap();
        assert_ne!(super::generation(), before, "a new file is a change");
        assert!(keeps_generation(|| {
            let mut f = open(path, |o| o.write(true).create(true)).unwrap();
            f.seek(SeekFrom::End(0)).unwrap();
            f.write_all(b"more").unwrap();
        }));

        // Natively too: opening an existing file to write with create (OPEN_ALWAYS).
        let dir = std::env::temp_dir().join(format!("theseus-gen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("log.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(keeps_generation(|| {
            super::OpenOptions::new()
                .write(true)
                .create(true)
                .open(&file)
                .unwrap();
        }));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A large remote file opened to read with create (CreateFile OPEN_ALWAYS without write
    /// access) is read in parts, and closing it leaves the page's copy alone.
    #[test]
    fn remote_reader_with_create_keeps_file() {
        let path = "/t_reader_create/big.u";
        let data = mount_page_file(path, 600 << 10, 7);
        {
            let mut f = open(path, |o| o.read(true).create(true)).unwrap();
            let mut buf = vec![0; 1000];
            f.seek(SeekFrom::Start(300 << 10)).unwrap();
            f.read_exact(&mut buf).unwrap();
            assert_eq!(buf, data[300 << 10..(300 << 10) + 1000]);
            assert!(f.flush().is_ok());
        }
        assert_eq!(page_len(path), Some(600 << 10));
        // It can't be cut short either: it isn't open for writing.
        {
            let mut f = open(path, |o| o.read(true).create(true)).unwrap();
            assert!(f.set_len(0).is_err());
        }
        assert_eq!(page_len(path), Some(600 << 10));
        assert!(mem::exists(Path::new(path)));
        let mut f = open(path, |o| o.read(true)).unwrap();
        let mut all = Vec::new();
        f.read_to_end(&mut all).unwrap();
        assert_eq!(all, data);
    }

    /// Opening an existing file with create and without writing to it doesn't rewrite it.
    #[test]
    fn open_always_unwritten_isnt_stored() {
        let path = "/t_open_always/small.ini";
        mem::mount(path, vec![1; 100]); // in memory: a store would give it to the page
        drop(open(path, |o| o.read(true).write(true).create(true)).unwrap());
        assert_eq!(page_len(path), None);
        // A new file is created even if nothing is written.
        let new = "/t_open_always/new.ini";
        drop(open(new, |o| o.read(true).create(true)).unwrap());
        assert_eq!(page_len(new), Some(0));
    }

    fn names(dir: &str) -> Vec<(String, bool)> {
        let mut v: Vec<_> = mem::read_dir(Path::new(dir))
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        v.sort();
        v
    }

    /// Listings include created directories, and an empty directory lists nothing.
    #[test]
    fn read_dir_lists_created_dirs() {
        let d = "/t_read_dir";
        mem::mount(&format!("{d}/a.txt"), vec![1, 2, 3]);
        mem::create_dir(Path::new(&format!("{d}/Save"))).unwrap();
        mem::create_dir(Path::new(&format!("{d}/Save/Current"))).unwrap();
        assert_eq!(
            names(d),
            [("Save".to_string(), true), ("a.txt".to_string(), false)]
        );
        assert_eq!(names(&format!("{d}/Save")), [("Current".to_string(), true)]);
        assert!(names(&format!("{d}/Save/Current")).is_empty());
        assert!(mem::read_dir(Path::new(&format!("{d}/missing"))).is_err());
        assert!(mem::read_dir(Path::new(&format!("{d}/a.txt"))).is_err());
        // A directory with created directories in it, but no files, exists.
        let deep = "/t_read_dir_deep";
        mem::create_dir(Path::new(&format!("{deep}/x"))).unwrap();
        assert!(mem::is_dir(Path::new(deep)));
        assert_eq!(names(deep), [("x".to_string(), true)]);
    }

    /// A directory known only by its files (as every one is after a reload) stays when they are
    /// deleted, and can then be removed; created directories in it count against removing it.
    #[test]
    fn remove_dir_after_its_files() {
        let d = "/t_remove_dir/Save";
        mem::mount(&format!("{d}/one.sav"), vec![1]);
        mount_page_file(&format!("{d}/two.sav"), 10, 0);
        assert!(mem::remove_dir(Path::new(d)).is_err()); // not empty
        mem::remove_file(Path::new(&format!("{d}/one.sav"))).unwrap();
        mem::rename(
            Path::new(&format!("{d}/two.sav")),
            Path::new("/t_remove_dir/two.sav"),
        )
        .unwrap();
        assert!(mem::is_dir(Path::new(d)));
        assert!(names(d).is_empty());
        mem::create_dir(Path::new(&format!("{d}/sub"))).unwrap();
        assert!(mem::remove_dir(Path::new(d)).is_err()); // not empty
        mem::remove_dir(Path::new(&format!("{d}/sub"))).unwrap();
        mem::remove_dir(Path::new(d)).unwrap();
        assert!(!mem::exists(Path::new(d)));
        assert!(mem::remove_dir(Path::new(d)).is_err());
        assert!(mem::is_dir(Path::new("/t_remove_dir")));
    }

    fn read_at(f: &mut mem::File, at: usize, len: usize) -> Vec<u8> {
        let mut buf = vec![0; len];
        f.seek(SeekFrom::Start(at as u64)).unwrap();
        f.read_exact(&mut buf).unwrap();
        buf
    }

    /// A large file read in parts goes on reading the version it opened when the program
    /// rewrites, renames or deletes it: no blocks of the new contents among those it cached,
    /// and no NotFound.
    #[test]
    fn remote_reader_keeps_its_version() {
        let path = "/t_versions/pkg.u";
        let old = mount_page_file(path, 1536 << 10, 3);
        let mut r = open(path, |o| o.read(true)).unwrap();
        assert_eq!(read_at(&mut r, 0, 100), old[..100]); // block 0 cached
        {
            let mut w = open(path, |o| o.write(true).create(true).truncate(true)).unwrap();
            w.write_all(&vec![0xee; 1600 << 10]).unwrap();
        }
        assert_eq!(page_len(path), Some(1600 << 10));
        // A block it hadn't read, and a read long enough to bypass the cache.
        assert_eq!(
            read_at(&mut r, 400 << 10, 1000),
            old[400 << 10..(400 << 10) + 1000]
        );
        assert_eq!(read_at(&mut r, 100, 1 << 20), old[100..100 + (1 << 20)]);
        // A new reader reads the new version.
        let mut r2 = open(path, |o| o.read(true)).unwrap();
        assert_eq!(read_at(&mut r2, 300 << 10, 10), [0xee; 10]);
        // Renamed, then deleted.
        let moved = "/t_versions/moved.u";
        mem::rename(Path::new(path), Path::new(moved)).unwrap();
        assert_eq!(read_at(&mut r2, 700 << 10, 10), [0xee; 10]);
        assert_eq!(
            read_at(&mut r, 1500 << 10, 10),
            old[1500 << 10..(1500 << 10) + 10]
        );
        mem::remove_file(Path::new(moved)).unwrap();
        assert_eq!(page_len(moved), None);
        assert_eq!(read_at(&mut r2, 1200 << 10, 10), [0xee; 10]);
        drop(r);
        drop(r2);
        assert_eq!(mem::retired_versions(), 0);
    }

    /// The block cache starts small and grows when a program keeps going back to blocks it
    /// evicted: reading 48 blocks over and over, it grows past them.
    #[test]
    fn block_cache_grows_on_rereads() {
        let path = "/t_cache_grow/big.u";
        let data = mount_page_file(path, 48 << 18, 3);
        let mut f = open(path, |o| o.read(true)).unwrap();
        for _ in 0..8 {
            for b in 0..48 {
                assert_eq!(read_at(&mut f, b << 18, 16), data[b << 18..(b << 18) + 16]);
            }
        }
        let (_, size, ..) = mem::cache_stats();
        assert!(size >= 48 << 18, "{size}");
    }
}
