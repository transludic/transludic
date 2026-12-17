//! DOS files on the host: handles, paths and directory searches. The host's current directory
//! is the root of drive C:, which is also DOS's current directory at start; names match the
//! host's case-insensitively, and files the program creates get upper-case names.

use std::io::{Read, Seek, SeekFrom, Write};

pub struct Files {
    handles: Vec<Option<Handle>>,
    /// DOS's current directory on C:, without the drive or leading backslash ("" = root).
    pub cwd: String,
    /// find first/next: the remaining matches of the last search.
    pub search: Vec<host::fs::DirEntry>,
    /// The host directory that is C:\ (the host's current directory; unit tests use their own).
    pub root: std::path::PathBuf,
    /// The program's files supplied by whoever embeds it (crate::set_read_file: a page or a
    /// program crate that carries them), by name; when set, they are all the files there are,
    /// read-only: a missing one is 02h, opening one to write or create 05h (access denied, as
    /// on a read-only medium; logged).
    pub provider: Option<Provider>,
}

pub type Provider = Box<dyn FnMut(&str) -> Option<Vec<u8>>>;

pub struct Handle {
    file: Backing,
    pub name: String,
}

/// A handle's file: the host's, or one the provider supplied (in memory, read-only).
enum Backing {
    Host(host::fs::File),
    Mem(std::io::Cursor<Vec<u8>>),
}

impl Backing {
    fn rw(&mut self) -> &mut dyn ReadSeek {
        match self {
            Backing::Host(f) => f,
            Backing::Mem(c) => c,
        }
    }
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

pub const STDIN: u16 = 0;
pub const STDOUT: u16 = 1;
pub const STDERR: u16 = 2;

impl Files {
    pub fn new() -> Self {
        let mut handles = Vec::new();
        handles.resize_with(5, || None); // stdin, stdout, stderr, stdaux, stdprn
        Files {
            handles,
            cwd: String::new(),
            search: Vec::new(),
            root: std::path::PathBuf::from("."),
            provider: None,
        }
    }

    /// A whole file by DOS name (the provider's when there is one, else the host's): None if
    /// there is no such file.
    pub fn read_whole(&mut self, path: &str) -> Option<Vec<u8>> {
        if let Some(p) = self.provider.as_mut() {
            return p(path);
        }
        let host = self.host_path(path);
        if host::fs::is_dir(&host) {
            return None;
        }
        host::fs::read(&host).ok()
    }

    /// A DOS path relative to the host's current directory (C:\), as DOS components.
    fn components(&self, path: &str) -> Vec<String> {
        let path = path.replace('/', "\\");
        let (path, absolute) = match path.as_bytes() {
            [d, b':', rest @ ..] if d.is_ascii_alphabetic() => {
                let rest = std::str::from_utf8(rest).unwrap_or("").to_string();
                let abs = rest.starts_with('\\');
                (rest, abs)
            }
            _ => {
                let abs = path.starts_with('\\');
                (path.clone(), abs)
            }
        };
        let mut parts: Vec<String> = if absolute {
            Vec::new()
        } else {
            self.cwd
                .split('\\')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        };
        for p in path.split('\\') {
            match p {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p.to_string()),
            }
        }
        parts
    }

    /// The host path for a DOS path: each component matched case-insensitively against what
    /// exists, else upper-cased (for files about to be created).
    pub fn host_path(&self, path: &str) -> std::path::PathBuf {
        let mut at = self.root.clone();
        for comp in self.components(path) {
            let found = host::fs::read_dir(&at).ok().and_then(|entries| {
                entries
                    .into_iter()
                    .find(|e| e.name.eq_ignore_ascii_case(&comp))
                    .map(|e| e.name)
            });
            at.push(found.unwrap_or_else(|| comp.to_ascii_uppercase()));
        }
        at
    }

    fn add(&mut self, h: Handle) -> u16 {
        let i = match self.handles.iter().skip(5).position(|h| h.is_none()) {
            Some(i) => i + 5,
            None => {
                self.handles.push(None);
                self.handles.len() - 1
            }
        };
        self.handles[i] = Some(h);
        i as u16
    }

    /// Open (mode: 0 read, 1 write, 2 both) or create (truncating) a file: the handle, or a
    /// DOS error code.
    pub fn open(&mut self, path: &str, mode: u8, create: bool) -> Result<u16, u16> {
        // Access modes 3-7 (bits 0-2) are reserved: invalid access code, 0Ch (RBIL INT
        // 21/AH=3Dh; issue 902).
        if !create && mode & 7 >= 3 {
            log::warn!("dos: open {path:?}: access mode {} is invalid", mode & 7);
            return Err(0x0c);
        }
        if let Some(p) = self.provider.as_mut() {
            let Some(data) = p(path) else {
                log::info!("dos: open {path:?}: not among the supplied files");
                return Err(2);
            };
            if create || mode & 3 != 0 {
                log::warn!("dos: open {path:?} for writing: the supplied files are read-only");
                return Err(5);
            }
            let h = self.add(Handle {
                file: Backing::Mem(std::io::Cursor::new(data)),
                name: path.to_string(),
            });
            log::info!("dos: open {path:?} (supplied) -> {h}");
            return Ok(h);
        }
        let host_path = self.host_path(path);
        // A directory (or an empty name, which is the current one) isn't a file.
        if path.trim().is_empty() || host::fs::is_dir(&host_path) {
            return Err(if create { 5 } else { 2 });
        }
        let mut opts = host::fs::OpenOptions::new();
        if create {
            opts.read(true).write(true).create(true).truncate(true);
        } else {
            match mode & 3 {
                0 => opts.read(true),
                1 => opts.write(true),
                _ => opts.read(true).write(true),
            };
        }
        match opts.open(&host_path) {
            Ok(file) => {
                let h = self.add(Handle {
                    file: Backing::Host(file),
                    name: path.to_string(),
                });
                log::info!("dos: open {path:?} ({}) -> {h}", host_path.display());
                Ok(h)
            }
            Err(e) => {
                log::info!("dos: open {path:?} ({}): {e}", host_path.display());
                Err(match e.kind() {
                    std::io::ErrorKind::NotFound => 2,
                    std::io::ErrorKind::PermissionDenied => 5,
                    _ => 2,
                })
            }
        }
    }

    pub fn get(&mut self, h: u16) -> Option<&mut Handle> {
        self.handles.get_mut(h as usize).and_then(|h| h.as_mut())
    }

    pub fn close(&mut self, h: u16) -> bool {
        if h < 5 {
            return true;
        }
        match self.handles.get_mut(h as usize) {
            Some(slot @ Some(_)) => {
                *slot = None;
                true
            }
            _ => false,
        }
    }

    pub fn is_open(&self, h: u16) -> bool {
        h < 5 || self.handles.get(h as usize).is_some_and(|h| h.is_some())
    }
}

impl Handle {
    pub fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut total = 0;
        while total < buf.len() {
            let n = self.file.rw().read(&mut buf[total..])?;
            if n == 0 {
                break;
            }
            total += n;
        }
        Ok(total)
    }

    pub fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let Backing::Host(file) = &mut self.file else {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        };
        if buf.is_empty() {
            // DOS: writing 0 bytes truncates at the current position.
            let pos = file.stream_position()?;
            file.set_len(pos)?;
            return Ok(0);
        }
        file.write_all(buf)?;
        Ok(buf.len())
    }

    pub fn seek(&mut self, origin: u8, offset: i32) -> std::io::Result<u64> {
        let pos = match origin {
            0 => SeekFrom::Start(offset as u32 as u64),
            1 => SeekFrom::Current(offset as i64),
            _ => SeekFrom::End(offset as i64),
        };
        self.file.rw().seek(pos)
    }

    pub fn len(&mut self) -> std::io::Result<u64> {
        let f = self.file.rw();
        let pos = f.stream_position()?;
        let len = f.seek(SeekFrom::End(0))?;
        f.seek(SeekFrom::Start(pos))?;
        Ok(len)
    }
}

/// DOS wildcard match ("*.MAP", "DUKE*.*", "GAME?.SAV"), case-insensitive.
/// Split a find-first pattern into its directory, keeping the trailing separator (`\*.*` is
/// the root, `C:\*.SAV` too, `C:*.SAV` the current directory), and the name pattern.
pub fn split_search(pattern: &str) -> (&str, &str) {
    match pattern.rfind(['\\', '/', ':']) {
        Some(i) => pattern.split_at(i + 1),
        None => ("", pattern),
    }
}

pub fn wildcard(pattern: &str, name: &str) -> bool {
    let split = |s: &str| -> (String, String) {
        let s = s.to_ascii_uppercase();
        match s.rsplit_once('.') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (s, String::new()),
        }
    };
    fn part(p: &str, n: &str) -> bool {
        let (p, n) = (p.as_bytes(), n.as_bytes());
        let mut i = 0;
        for (k, &c) in p.iter().enumerate() {
            match c {
                b'*' => return true,
                b'?' => {
                    if i < n.len() {
                        i += 1;
                    }
                }
                c => {
                    if n.get(i) != Some(&c) {
                        return false;
                    }
                    i += 1;
                }
            }
            let _ = k;
        }
        i == n.len()
    }
    let (pn, pe) = split(pattern);
    let (nn, ne) = split(name);
    if pattern == "*.*" || pattern == "*" {
        return true;
    }
    part(&pn, &nn) && part(&pe, &ne)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_first_split() {
        let mut f = Files::new();
        f.cwd = "DUKE3D".into();
        let dir = |p: &str| f.components(split_search(p).0);
        assert_eq!(split_search("*.CFG"), ("", "*.CFG"));
        assert_eq!(dir("*.CFG"), ["DUKE3D"]);
        assert_eq!(split_search("\\*.*"), ("\\", "*.*"));
        assert!(dir("\\*.*").is_empty());
        assert_eq!(split_search("C:\\*.SAV"), ("C:\\", "*.SAV"));
        assert!(dir("C:\\*.SAV").is_empty());
        assert_eq!(split_search("C:*.SAV"), ("C:", "*.SAV"));
        assert_eq!(dir("C:*.SAV"), ["DUKE3D"]);
        assert_eq!(split_search("C:\\GAMES\\*.SAV"), ("C:\\GAMES\\", "*.SAV"));
        assert_eq!(dir("C:\\GAMES\\*.SAV"), ["GAMES"]);
        assert_eq!(dir("SUB/*.DMO"), ["DUKE3D", "SUB"]);
        assert_eq!(dir("..\\*.*"), Vec::<String>::new());
    }
}
