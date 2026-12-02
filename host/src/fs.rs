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

#[cfg(not(target_family = "wasm"))]
mod imp {
    use super::*;

    pub struct File(std::fs::File);

    impl File {
        pub fn set_len(&mut self, len: u64) -> Result<()> {
            self.0.set_len(len)
        }
    }

    impl Read for File {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for File {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> Result<()> {
            self.0.flush()
        }
    }

    impl Seek for File {
        fn seek(&mut self, pos: std::io::SeekFrom) -> Result<u64> {
            self.0.seek(pos)
        }
    }

    pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(options.read)
            .write(options.write)
            .create(options.create)
            .create_new(options.create_new)
            .truncate(options.truncate);
        opts.open(path).map(File)
    }

    pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let meta = entry.metadata().ok();
            entries.push(DirEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                len: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            });
        }
        Ok(entries)
    }

    pub fn remove_file(path: &Path) -> Result<()> {
        std::fs::remove_file(path)
    }

    pub fn exists(path: &Path) -> bool {
        path.exists()
    }

    pub fn current_dir() -> Result<PathBuf> {
        std::env::current_dir()
    }

    pub fn set_current_dir(path: &Path) -> Result<()> {
        std::env::set_current_dir(path)
    }

    pub fn is_dir(path: &Path) -> bool {
        path.is_dir()
    }

    pub fn create_dir(path: &Path) -> Result<()> {
        std::fs::create_dir(path)
    }

    pub fn remove_dir(path: &Path) -> Result<()> {
        std::fs::remove_dir(path)
    }

    pub fn rename(from: &Path, to: &Path) -> Result<()> {
        std::fs::rename(from, to)
    }

    pub fn copy(from: &Path, to: &Path) -> Result<()> {
        std::fs::copy(from, to).map(|_| ())
    }
}

#[cfg(target_family = "wasm")]
mod imp {
    use std::{
        collections::BTreeMap,
        sync::{Mutex, MutexGuard},
    };

    use super::*;

    /// A file's contents: in memory (mounted or written), or held by the page and read on
    /// each open (host read_file), so only open files take memory.
    enum Content {
        Data(Vec<u8>),
        Remote(u64),
    }

    impl Content {
        fn len(&self) -> u64 {
            match self {
                Content::Data(d) => d.len() as u64,
                Content::Remote(n) => *n,
            }
        }
    }

    /// The contents of `path`, fetched from the page if remote. The fs lock isn't held
    /// while the page is asked.
    fn contents(path: &str) -> Option<Result<Vec<u8>>> {
        let len = match fs().as_ref().unwrap().files.get(path)? {
            Content::Data(d) => return Some(Ok(d.clone())),
            Content::Remote(n) => *n,
        };
        Some(crate::host().read_file(path, len).ok_or_else(not_found))
    }

    /// An in-memory filesystem, keyed by absolute '/'-separated path.
    /// Directories are implied by the paths of the files inside them, or created empty.
    #[derive(Default)]
    struct MemFs {
        files: BTreeMap<String, Content>,
        /// Directories made with create_dir (they may have no files yet).
        dirs: std::collections::BTreeSet<String>,
        cwd: String,
    }

    static FS: Mutex<Option<MemFs>> = Mutex::new(None);

    fn fs() -> MutexGuard<'static, Option<MemFs>> {
        let mut fs = FS.lock().unwrap();
        if fs.is_none() {
            *fs = Some(MemFs {
                files: Default::default(),
                dirs: Default::default(),
                cwd: "/".into(),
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
            .insert(path, Content::Remote(len));
    }

    pub struct File {
        path: String,
        data: Vec<u8>,
        pos: u64,
        writable: bool,
        dirty: bool,
        /// A large remote file opened for reading: its length; reads fetch the bytes they need
        /// from the page (into `data`, a read-ahead window starting at `window`) instead of
        /// holding the whole file.
        remote: Option<u64>,
        window: u64,
    }

    /// Remote files at least this big are read on demand (see File::remote), e.g. a game's
    /// 450 MB archive of which a session reads a fraction.
    const ON_DEMAND: u64 = 32 << 20;
    /// Bytes fetched per read of an on-demand file, at least.
    const READ_AHEAD: u64 = 256 << 10;

    impl File {
        pub fn set_len(&mut self, len: u64) -> Result<()> {
            self.data.resize(len as usize, 0);
            self.dirty = true;
            Ok(())
        }

        fn store(&mut self) {
            if !self.dirty {
                return;
            }
            self.dirty = false;
            fs().as_mut()
                .unwrap()
                .files
                .insert(self.path.clone(), Content::Data(self.data.clone()));
            crate::host().persist_file(&self.path, &self.data);
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            self.store();
        }
    }

    impl Read for File {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            if let Some(len) = self.remote {
                let n = (buf.len() as u64).min(len.saturating_sub(self.pos));
                if n == 0 {
                    return Ok(0);
                }
                let in_window =
                    self.pos >= self.window && self.pos + n <= self.window + self.data.len() as u64;
                if !in_window {
                    let want = n.max(READ_AHEAD).min(len - self.pos);
                    self.data = crate::host()
                        .read_file_range(&self.path, self.pos, want)
                        .ok_or_else(not_found)?;
                    self.window = self.pos;
                }
                let start = (self.pos - self.window) as usize;
                buf[..n as usize].copy_from_slice(&self.data[start..start + n as usize]);
                self.pos += n;
                return Ok(n as usize);
            }
            let start = (self.pos as usize).min(self.data.len());
            let n = buf.len().min(self.data.len() - start);
            buf[..n].copy_from_slice(&self.data[start..start + n]);
            self.pos += n as u64;
            Ok(n)
        }
    }

    impl Write for File {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            if !self.writable {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "file not open for writing",
                ));
            }
            let start = self.pos as usize;
            if self.data.len() < start + buf.len() {
                self.data.resize(start + buf.len(), 0);
            }
            self.data[start..start + buf.len()].copy_from_slice(buf);
            self.pos += buf.len() as u64;
            self.dirty = true;
            Ok(buf.len())
        }

        fn flush(&mut self) -> Result<()> {
            self.store();
            Ok(())
        }
    }

    impl Seek for File {
        fn seek(&mut self, pos: std::io::SeekFrom) -> Result<u64> {
            use std::io::SeekFrom::*;
            let base = match pos {
                Start(n) => n as i64,
                Current(n) => self.pos as i64 + n,
                End(n) => self.remote.unwrap_or(self.data.len() as u64) as i64 + n,
            };
            if base < 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "seek before start",
                ));
            }
            self.pos = base as u64;
            Ok(self.pos)
        }
    }

    pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
        let path = normalize(path);
        let exists = fs().as_ref().unwrap().files.contains_key(&path);
        if exists && options.create_new {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "file exists",
            ));
        }
        let remote = match fs().as_ref().unwrap().files.get(&path) {
            Some(Content::Remote(n)) if *n >= ON_DEMAND && !options.write => Some(*n),
            _ => None,
        };
        let data = match exists {
            _ if remote.is_some() => Vec::new(),
            true if !options.truncate => contents(&path).ok_or_else(not_found)??,
            true => Vec::new(),
            false if options.create || options.create_new => Vec::new(),
            false => return Err(not_found()),
        };
        Ok(File {
            path,
            data,
            pos: 0,
            writable: options.write,
            // A newly created file exists even if nothing is written to it.
            dirty: options.create || options.create_new || options.truncate,
            remote,
            window: 0,
        })
    }

    pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
        let dir = normalize(path);
        let prefix = dir_prefix(&dir);
        let mut entries: BTreeMap<String, DirEntry> = BTreeMap::new();
        for (path, data) in &fs().as_ref().unwrap().files {
            let Some(rest) = path.strip_prefix(&prefix) else {
                continue;
            };
            match rest.split_once('/') {
                // A file directly in this directory.
                None => {
                    entries.insert(
                        rest.to_string(),
                        DirEntry {
                            name: rest.to_string(),
                            is_dir: false,
                            len: data.len(),
                        },
                    );
                }
                // Something deeper: the first component is a subdirectory.
                Some((name, _)) => {
                    entries.entry(name.to_string()).or_insert_with(|| DirEntry {
                        name: name.to_string(),
                        is_dir: true,
                        len: 0,
                    });
                }
            }
        }
        if entries.is_empty() {
            return Err(not_found());
        }
        Ok(entries.into_values().collect())
    }

    pub fn remove_file(path: &Path) -> Result<()> {
        let path = normalize(path);
        let removed = fs().as_mut().unwrap().files.remove(&path);
        match removed {
            Some(_) => {
                crate::host().forget_file(&path);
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
        // The root is always there, even before anything is mounted.
        if path == "/" {
            return true;
        }
        let fs = fs();
        let files = &fs.as_ref().unwrap().files;
        // Either a file, or a directory that has something in it or was created.
        let prefix = dir_prefix(&path);
        files.contains_key(&path)
            || fs.as_ref().unwrap().dirs.contains(&path)
            || files.keys().any(|key| key.starts_with(&prefix))
    }

    pub fn is_dir(path: &Path) -> bool {
        let p = normalize(path);
        exists(path) && !fs().as_ref().unwrap().files.contains_key(&p)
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
        let prefix = dir_prefix(&p);
        let mut fs = fs();
        let fs = fs.as_mut().unwrap();
        if fs.files.keys().any(|k| k.starts_with(&prefix)) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "directory not empty",
            ));
        }
        if fs.dirs.remove(&p) {
            Ok(())
        } else {
            Err(not_found())
        }
    }

    pub fn rename(from: &Path, to: &Path) -> Result<()> {
        let (from, to) = (normalize(from), normalize(to));
        let data = contents(&from).ok_or_else(not_found)??;
        crate::host().persist_file(&to, &data);
        if from != to {
            crate::host().forget_file(&from);
        }
        let mut fs = fs();
        let fs = fs.as_mut().unwrap();
        fs.files.remove(&from);
        fs.files.insert(to, Content::Data(data));
        Ok(())
    }

    pub fn copy(from: &Path, to: &Path) -> Result<()> {
        let (from, to) = (normalize(from), normalize(to));
        let data = contents(&from).ok_or_else(not_found)??;
        crate::host().persist_file(&to, &data);
        fs().as_mut().unwrap().files.insert(to, Content::Data(data));
        Ok(())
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
}

pub use imp::{
    File, copy, create_dir, current_dir, exists, is_dir, open, read_dir, remove_dir, remove_file,
    rename, set_current_dir,
};
#[cfg(target_family = "wasm")]
pub use imp::{mount, mount_remote};
