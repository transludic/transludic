// provenance-default: wine-informed (dlls/ntdll/path.c get_full_path_helper's path types and
// RtlSetCurrentDirectory_U; plans/PROVENANCE.md in deusex-web)
//! The guest's drives and current directory (review 4 of k32retro 7093c47e: the drive is the one
//! the program named, never inferred from a host path).
//!
//! A guest path is parsed into a drive letter and its components below that drive's root, with
//! "." and ".." applied as text first (".." at a root stays at the root, as on Windows). Only
//! then is it matched against the host tree, from the drive's host root: no host path above a
//! drive's root can come out of a guest name (issue 1090).
//!
//! The current directory is one drive and directory, as Windows keeps it
//! (PEB ProcessParameters->CurrentDirectory). A drive-relative name for another drive ("D:x" from
//! C:) is relative to that drive's "=D:" environment variable, else its root (Wine:
//! dlls/ntdll/path.c get_full_path_helper, RtlPathTypeDriveRelative); SetCurrentDirectory sets
//! no "=X:" variable (Wine: RtlSetCurrentDirectory_U; msvcrt _wchdir only calls
//! SetCurrentDirectoryW).

use std::path::{Path, PathBuf};

/// The current directory.
#[derive(Clone)]
enum Cwd {
    /// On a drive: its letter, its components below the drive's root (as the host spells them)
    /// and the host directory they name (the drive's host root joined with them).
    Drive {
        letter: u8,
        comps: Vec<String>,
        host: PathBuf,
    },
    /// A host directory outside the C: root: only a host caller (tests, the wtrace harness) sets
    /// one (`change_dir`). It reads as C:\, and ".." from it walks the host tree as before.
    Host(PathBuf),
}

impl Cwd {
    fn letter(&self) -> u8 {
        match self {
            Cwd::Drive { letter, .. } => *letter,
            Cwd::Host(_) => b'C',
        }
    }
}

/// The current directory as the program set it (see `Cwd`). None until the first change: the
/// host's current directory then (the C: root at start).
static CURRENT: std::sync::Mutex<Option<Cwd>> = std::sync::Mutex::new(None);

fn current() -> Cwd {
    if let Some(cwd) = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return cwd;
    }
    from_host(host::fs::current_dir().unwrap_or_else(|_| ".".into()))
}

/// The guest current directory a host directory is: a C: directory under the C: root, else a
/// `Cwd::Host`.
fn from_host(dir: PathBuf) -> Cwd {
    let root = super::file::initial_cwd();
    match dir.strip_prefix(root) {
        Ok(rel) => {
            let comps: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            Cwd::Drive {
                letter: b'C',
                comps,
                host: dir,
            }
        }
        Err(_) => Cwd::Host(dir),
    }
}

/// The current drive's letter.
pub(crate) fn current_drive() -> u8 {
    current().letter()
}

/// The host directory that is drive `letter`'s root: the CD-ROM's directory for its letter,
/// else the C: root (every other letter is the C: drive).
pub(crate) fn drive_root(letter: u8) -> PathBuf {
    if let Some(cd) = super::file::cdrom()
        && cd.letter == letter
        && let Some(root) = super::file::cd_root_real()
    {
        return root;
    }
    super::file::initial_cwd().to_path_buf()
}

/// A guest path parsed against the current directory (see the module doc).
pub(crate) struct GuestPath {
    /// The drive's letter, uppercase (drive roots and comparisons).
    pub letter: u8,
    /// The letter as the full path spells it: the caller's own for "x:\..." (and "x:..." on
    /// another drive without "=X:"), the current directory's or "=X:"'s otherwise (Wine:
    /// ntdll/path.c get_full_path_helper copies name[0], cd->Buffer or the variable's text).
    shown: u8,
    /// Its components below the drive's root, "." and ".." applied.
    pub comps: Vec<String>,
    /// The host directory `comps[..base.0]` names, when the path starts from the current
    /// directory and keeps that much of it (its host spelling needn't be matched again).
    base: Option<(usize, PathBuf)>,
    /// The name ended in a separator.
    pub trailing: bool,
}

impl GuestPath {
    /// The host path: the drive's root (or the kept part of the current directory) and the
    /// remaining components, each matched case-insensitively.
    pub fn host(&self) -> PathBuf {
        let (n, start) = match &self.base {
            Some((n, host)) => (*n, host.clone()),
            None => (0, drive_root(self.letter)),
        };
        super::file::walk(start, self.comps.get(n..).unwrap_or(&[]))
    }

    /// The Windows path: "X:\a\b" (a trailing separator kept, as GetFullPathName keeps it).
    pub fn text(&self) -> String {
        let mut out = format!("{}:\\{}", self.shown as char, self.comps.join("\\"));
        if self.trailing && !self.comps.is_empty() {
            out.push('\\');
        }
        out
    }
}

/// "\\?\X:..." and "\\.\X:..." (separators already '/'): the "X:..." after the prefix. Other
/// device names and UNC names keep their text: they parse as rooted names on the current drive
/// (contained in it; no such host files exist).
fn strip_device_prefix(s: &str) -> &str {
    match s.get(..4) {
        Some("//?/" | "//./")
            if s.get(4..)
                .is_some_and(|r| super::file::drive_letter(r).is_some()) =>
        {
            s.get(4..).unwrap_or(s)
        }
        _ => s,
    }
}

/// Parse `name` (a guest path) against the current directory.
pub(crate) fn guest_path(name: &str) -> GuestPath {
    parse(name, &current())
}

fn parse(name: &str, cwd: &Cwd) -> GuestPath {
    let s = name.replace('\\', "/");
    // A "\\?\" name is taken literally: its trailing dots and spaces stay (issue 1484).
    let literal = s.starts_with("//?/");
    let s = strip_device_prefix(&s);
    let (letter, rest, named) = match super::file::drive_letter(s) {
        Some(l) => (l, s.get(2..).unwrap_or(""), true),
        None => (cwd.letter(), s, false),
    };
    let shown = if named {
        s.as_bytes().first().copied().unwrap_or(letter)
    } else {
        letter
    };
    let mut g = GuestPath {
        letter,
        shown,
        comps: Vec::new(),
        base: None,
        trailing: rest.ends_with('/'),
    };
    // A legacy host current directory: ".." may leave it (only host callers set one).
    let mut host_cwd = false;
    if !rest.starts_with('/') {
        if !named || letter == cwd.letter() {
            match cwd {
                Cwd::Drive { comps, host, .. } => {
                    g.shown = cwd.letter();
                    g.comps = comps.clone();
                    g.base = Some((comps.len(), host.clone()));
                }
                Cwd::Host(host) => {
                    g.base = Some((0, host.clone()));
                    host_cwd = true;
                }
            }
        } else if let Some(dir) = super::env_get(&format!("={}:", letter as char)) {
            // Wine: get_full_path_helper's "=X:" lookup for a drive-relative name on another
            // drive (an absolute path on that drive; anything else: the drive's root).
            let dir = dir.replace('\\', "/");
            if super::file::drive_letter(&dir) == Some(letter)
                && dir.get(2..).is_some_and(|r| r.starts_with('/'))
            {
                g.shown = dir.as_bytes().first().copied().unwrap_or(letter);
                push_comps(&mut g, dir.get(2..).unwrap_or(""), false, false);
            }
        }
    }
    push_comps(&mut g, rest, host_cwd, literal);
    g
}

// provenance: wine-informed dlls/ntdll/path.c collapse_path
/// Component `comp` as Windows names it: a component a separator follows loses one trailing
/// '.', the last one every trailing '.' and ' ' ("." and ".." stay). Wine: dlls/ntdll/path.c
/// collapse_path; kernel32 tests directory.c 252-345 (issue 1484).
fn trim_component(comp: &str, last: bool) -> &str {
    match comp {
        "." | ".." => comp,
        _ if last => comp.trim_end_matches(['.', ' ']),
        _ => comp.strip_suffix('.').unwrap_or(comp),
    }
}

/// Apply `rest`'s components to `g`: ".." drops the last one (at the root it stays there; from a
/// legacy host current directory, `host_cwd`, it pops that host directory). Trailing dots and
/// spaces go as on Windows (trim_component), unless the name is `literal` ("\\?\").
fn push_comps(g: &mut GuestPath, rest: &str, host_cwd: bool, literal: bool) {
    let last = rest.split('/').count().saturating_sub(1);
    for (i, raw) in rest.split('/').enumerate() {
        let comp = if literal {
            raw
        } else {
            trim_component(raw, i == last)
        };
        if comp.is_empty() && !raw.is_empty() {
            // Only dots and spaces: the name ends at the directory before it ("x\ " is "x\").
            g.trailing = true;
        }
        match comp {
            "" | "." => {}
            ".." => {
                if g.comps.pop().is_none() {
                    if host_cwd && let Some((_, host)) = g.base.as_mut() {
                        host.pop();
                    }
                } else if let Some((n, host)) = g.base.as_mut()
                    && g.comps.len() < *n
                {
                    // Keep the base the host directory of comps[..n].
                    *n = g.comps.len();
                    host.pop();
                }
            }
            c => g.comps.push(c.to_string()),
        }
    }
}

/// Make the guest directory `name` the current directory (SetCurrentDirectory, msvcrt's _chdir,
/// THESEUS_CWD), on the host too.
pub fn set_current_dir(name: &str) -> std::io::Result<()> {
    super::file::initial_cwd();
    let g = guest_path(name);
    let host = g.host();
    host::fs::set_current_dir(&host)?;
    // The components as the host spells them (walk matched each name).
    let root = drive_root(g.letter);
    let comps = match host.strip_prefix(&root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect(),
        Err(_) => g.comps.clone(),
    };
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Cwd::Drive {
        letter: g.letter,
        comps,
        host,
    });
    Ok(())
}

/// Make the host directory `path` the current directory: for host callers (the wtrace harness).
/// A directory under the C: root is that C: directory; any other is a `Cwd::Host`.
pub fn change_dir(path: &Path) -> std::io::Result<()> {
    super::file::initial_cwd();
    host::fs::set_current_dir(path)?;
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(from_host(path.to_path_buf()));
    Ok(())
}

/// The current directory as a Windows path ("C:\" for a host directory outside the C: root).
pub(crate) fn current_dir_win() -> String {
    match current() {
        Cwd::Drive { letter, comps, .. } => format!("{}:\\{}", letter as char, comps.join("\\")),
        Cwd::Host(_) => "C:\\".to_string(),
    }
}
