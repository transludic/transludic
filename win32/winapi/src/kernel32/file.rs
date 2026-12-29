// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// fixup_mask, is_wildcard, match_filename_part, dos_match follow Wine's dlls/kernelbase/file.c, dlls/ntdll/unix/file.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/file.c:
//   Copyright 1993 John Burton
//   Copyright 1996, 2004 Alexandre Julliard
//   Copyright 2008 Jeff Zaroyko
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::io::{Read, Seek, SeekFrom, Write};

use runtime::Context;

use crate::{
    Ptr,
    kernel32::{Object, lock, overlapped::Overlapped},
};

pub type HANDLE = u32;

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum CreationDisposition {
    CREATE_NEW = 1,
    CREATE_ALWAYS = 2,
    OPEN_EXISTING = 3,
    OPEN_ALWAYS = 4,
    TRUNCATE_EXISTING = 5,
}

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum MoveMethod {
    FILE_BEGIN = 0,
    FILE_CURRENT = 1,
    FILE_END = 2,
}

const STDIN_HFILE: HANDLE = 0xF11E_0001;
const STDOUT_HFILE: HANDLE = 0xF11E_0002;
const STDERR_HFILE: HANDLE = 0xF11E_0003;

const INVALID_SET_FILE_POINTER: u32 = 0xFFFF_FFFF;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// The host directory that maps to the root of the C: drive: the process's
/// initial current directory. Captured on first use, before any chdir.
pub(crate) fn initial_cwd() -> &'static std::path::Path {
    static CWD: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    CWD.get_or_init(|| host::fs::current_dir().unwrap_or_else(|_| ".".into()))
}

pub(crate) use super::cwd::current_dir_win;
pub use super::cwd::{change_dir, set_current_dir};

/// THESEUS_CWD=<Windows path>: the program's current directory at start (a launcher's working
/// directory, e.g. C:\WC2R\x86), instead of C:\ (the host's cwd).
pub fn set_startup_dir() {
    let Some(dir) = host::env_var("THESEUS_CWD") else {
        return;
    };
    if let Err(err) = set_current_dir(&dir) {
        log::warn!("THESEUS_CWD={dir}: {err}");
    }
}

/// A CD-ROM drive, for programs that look for their disc: THESEUS_CDROM=<letter>,<label>,<dir>
/// makes drive <letter>: a CD-ROM with volume label <label>, whose root is the directory <dir>
/// of C:\ (e.g. "D,CD1,CD1"). Every other drive letter is the C: drive.
pub struct CdRom {
    pub letter: u8,
    pub label: String,
    dir: String,
}

pub fn cdrom() -> Option<&'static CdRom> {
    static CDROM: std::sync::OnceLock<Option<CdRom>> = std::sync::OnceLock::new();
    CDROM
        .get_or_init(|| {
            let spec = host::env_var("THESEUS_CDROM")?;
            let mut parts = spec.splitn(3, ',');
            let letter = parts.next()?.bytes().next()?.to_ascii_uppercase();
            let label = parts.next()?.to_string();
            let dir = parts
                .next()?
                .trim_matches(|c| c == '\\' || c == '/')
                .to_string();
            Some(CdRom { letter, label, dir })
        })
        .as_ref()
}

/// The drive letter (uppercase) a path or root ("D:\\", "d:") names, if it names one.
pub fn drive_letter(path: &str) -> Option<u8> {
    let b = path.as_bytes();
    (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()).then(|| b[0].to_ascii_uppercase())
}

/// Resolve a Windows-style path against the host filesystem, ignoring case
/// (game data files and the paths that reference them often disagree on it).
/// A file THESEUS_OVERLAY shadows resolves to the overlay's copy (see `overlay`); failing
/// that, to where a registered redirect sends it (see `add_path_redirect`).
pub fn resolve_path(path: &str) -> std::path::PathBuf {
    let site = resolve_site(path);
    match site.overlay {
        Some(shadowed) => shadowed,
        // A deleted (whited-out) file is the real tree's: no redirect brings it back.
        None if site.whited_out => site.real,
        None => redirect(&site.real).unwrap_or(site.real),
    }
}

/// Where a guest file is: `real`, its path in the real (writable) tree, and `overlay`, the
/// THESEUS_OVERLAY copy that shadows it, if any (none for a whited-out path: whiteout.rs).
/// Writers that must not touch the shared overlay (delete, rename) decide by this, never by
/// where a host path happens to lie: a guest path can name the overlay's directory itself
/// (review of a6a0f567).
pub(crate) struct FileSite {
    pub real: std::path::PathBuf,
    pub overlay: Option<std::path::PathBuf>,
    /// The path is whited out (deleted while the overlay supplied it).
    pub whited_out: bool,
}

/// The host path to open guest file `path` at to change it (write, truncate, replace): never
/// the shared THESEUS_OVERLAY's copy, which every user of the overlay reads (copy-up on write,
/// as a union filesystem does). A file the overlay supplies gets a real copy first: the
/// overlay's contents when `keep` (an open that keeps them: OPEN_EXISTING/OPEN_ALWAYS for
/// writing, fopen "a" or "r+"), else an empty file (it is about to be truncated or replaced);
/// its real directories are made, and a whiteout masks the overlay's copy from then on.
/// Err(5), ERROR_ACCESS_DENIED: `path` is a directory only the overlay has (see
/// overlay_only_dir), never a real file made to mask it.
pub(crate) fn resolve_for_write(path: &str, keep: bool) -> Result<std::path::PathBuf, u32> {
    resolve_for_write_undo(path, keep).map(|(p, _)| p)
}

/// What resolve_for_write made for a write open (a real copy, its real directories, a whiteout),
/// so an open that then fails can take it back (issue 1274): `undo` removes only what this call
/// made, never a file, directory or whiteout that was there before.
#[must_use]
pub(crate) struct CopyUp {
    root: std::path::PathBuf,
    dirs: Vec<std::path::PathBuf>,
    /// The real copy, when this call made it (no real file was there).
    file: Option<std::path::PathBuf>,
    /// The whiteout this call added.
    whiteout: Option<std::path::PathBuf>,
}

impl CopyUp {
    pub(crate) fn undo(self) {
        if let Some(f) = &self.file
            && let Err(e) = host::fs::remove_file(f)
        {
            log::warn!("copy-up undo: {}: {e}", f.display());
        }
        if let Some(w) = &self.whiteout {
            super::whiteout::remove(&self.root, w);
        }
        for d in self.dirs.iter().rev() {
            if let Err(e) = host::fs::remove_dir(d) {
                log::warn!("copy-up undo: {}: {e}", d.display());
            }
        }
    }
}

/// resolve_for_write, with what it made (see CopyUp).
pub(crate) fn resolve_for_write_undo(
    path: &str,
    keep: bool,
) -> Result<(std::path::PathBuf, CopyUp), u32> {
    if overlay_only_dir(path) {
        return Err(5);
    }
    let site = resolve_site(path);
    let root = initial_cwd();
    let mut made = CopyUp {
        root: root.to_path_buf(),
        dirs: Vec::new(),
        file: None,
        whiteout: None,
    };
    let Some(ov) = site.overlay else {
        // (A file made in a directory only the overlay has: its real directories first.)
        made.dirs = make_real_parents_made(root, &site.real);
        return Ok((redirect(&site.real).unwrap_or(site.real), made));
    };
    made.dirs = make_real_parents_made(root, &site.real);
    let had_real = host::fs::exists(&site.real);
    // A handle opened earlier still reads the overlay's copy, so it won't see this change
    // (on Windows every handle sees one file): reported.
    if FILE_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|m| m.values().any(|p| *p == ov))
    {
        // (A soft kind: a strict run must not abort on a game rewriting a save it reads.)
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "THESEUS_OVERLAY copy-up of a file another CreateFile handle has open: that handle keeps the overlay's contents (CRT descriptors aren't seen)"
        );
    }
    let copied = if keep {
        super::wide::copy_writable(&ov, &site.real)
    } else {
        host::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&site.real)
            .map(|_| ())
    };
    match copied {
        Ok(()) => {
            if !had_real {
                made.file = Some(site.real.clone());
            }
            if !super::whiteout::is(root, &site.real) {
                made.whiteout = Some(site.real.clone());
            }
            super::whiteout::add(root, &site.real);
        }
        // The real path is still returned: the write never reaches the overlay (the overlay's
        // copy keeps shadowing it, so the program won't see its change: reported).
        Err(e) => {
            log::error!("copy-up {} -> {}: {e}", ov.display(), site.real.display());
            crate::faked::faked!(
                "kernel32",
                "THESEUS_OVERLAY copy-up failed: a write to an overlaid file isn't seen"
            );
        }
    }
    Ok((site.real, made))
}

/// Whether guest `path` names a directory only THESEUS_OVERLAY has (no real file or directory
/// there): opening, writing or creating it as a file is ERROR_ACCESS_DENIED, as for any
/// directory without FILE_FLAG_BACKUP_SEMANTICS (Wine's kernel32 tests file.c test_CreateFile,
/// the directory loop 4572-4601: 5 for every disposition, but TRUNCATE_EXISTING|GENERIC_READ's
/// 87), never a real file masking it (issue 1268).
pub(crate) fn overlay_only_dir(path: &str) -> bool {
    if overlay().is_none() {
        return false;
    }
    let real = resolve_real(path);
    !host::fs::exists(&real) && overlay_dir_of(&real).is_some()
}

/// The host path to create guest file `path` at when it doesn't exist (CREATE_NEW, OPEN_ALWAYS,
/// C _O_CREAT): its real directories are made first if only the overlay has them; an existing
/// file (overlaid or real) resolves as resolve_path does and isn't copied up, so a create that
/// then fails on it (CREATE_NEW, _O_EXCL) changes nothing. Err(5): a directory only the overlay
/// has (see overlay_only_dir).
pub(crate) fn resolve_for_create(path: &str) -> Result<std::path::PathBuf, u32> {
    if overlay_only_dir(path) {
        return Err(5);
    }
    let seen = resolve_path(path);
    if host::fs::exists(&seen) {
        return Ok(seen);
    }
    make_real_parents(initial_cwd(), &resolve_real(path));
    Ok(resolve_path(path))
}

/// Make the real tree's directories above `real` (under `root`) that exist only in the
/// overlay, so a file or directory can be made there (a directory missing from both layers
/// stays missing: ERROR_PATH_NOT_FOUND as on Windows).
pub(crate) fn make_real_parents(root: &std::path::Path, real: &std::path::Path) {
    make_real_parents_made(root, real);
}

/// make_real_parents, answering the directories it made, outermost first.
fn make_real_parents_made(
    root: &std::path::Path,
    real: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let mut made = Vec::new();
    let Some(ov) = overlay() else {
        return made;
    };
    let Some(parent) = real.parent() else {
        return made;
    };
    let Ok(rel) = parent.strip_prefix(root) else {
        return made;
    };
    let mut dir = root.to_path_buf();
    for comp in rel.components() {
        dir.push(comp);
        if host::fs::is_dir(&dir) {
            continue;
        }
        if overlay_dir(ov, root, &dir).is_none() || host::fs::create_dir(&dir).is_err() {
            return made;
        }
        made.push(dir.clone());
    }
    made
}

/// The `FileSite` of guest path `path`.
pub(crate) fn resolve_site(path: &str) -> FileSite {
    let real = resolve_real(path);
    let whited_out = overlay().is_some() && super::whiteout::is(initial_cwd(), &real);
    let overlay = overlay()
        .filter(|_| !whited_out)
        .and_then(|ov| shadow(ov, initial_cwd(), &real));
    FileSite {
        real,
        overlay,
        whited_out,
    }
}

/// A path redirect (see `add_path_redirect`): the host path to use in place of the resolved
/// one, or None to leave it.
pub type PathRedirect = fn(&std::path::Path) -> Option<std::path::PathBuf>;

/// The registered redirects, in registration order.
static PATH_REDIRECTS: std::sync::Mutex<Vec<PathRedirect>> = std::sync::Mutex::new(Vec::new());
/// Their number: resolve_path's check when there are none is one load.
static PATH_REDIRECT_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Register a redirect for file paths: a function `resolve_path` calls with each path it has
/// resolved in the real tree (a host path, case already matched), which answers with another
/// host path to open instead, or None. For code outside winapi that serves some of a
/// program's files from elsewhere by a rule of its own, e.g. a game layer substituting
/// smaller copies of a program's largest assets kept in a directory of their own.
///
/// A registry, like `host_texture` and `user32::add_pump_hook`: winapi knows nothing of the
/// rule. Where THESEUS_OVERLAY mirrors the C: tree and shadows a file by its path, a redirect
/// decides by any rule and may send a file anywhere; a file the overlay shadows isn't offered
/// to the redirects. They are asked in registration order and the first to answer wins; one
/// registered twice is asked once. Like the overlay, they apply to files (`resolve_path`), not
/// to the current directory or to directory listings (`resolve_real`). A redirect is called
/// often (every file a program opens or probes) and from any thread, possibly with
/// kernel32's lock held: it must not call back into kernel32's state.
pub fn add_path_redirect(redirect: PathRedirect) {
    let mut redirects = PATH_REDIRECTS.lock().unwrap();
    if !redirects.iter().any(|r| *r as usize == redirect as usize) {
        redirects.push(redirect);
        PATH_REDIRECT_COUNT.store(redirects.len(), std::sync::atomic::Ordering::Release);
    }
}

/// Where the registered redirects send `real`, if one of them answers.
fn redirect(real: &std::path::Path) -> Option<std::path::PathBuf> {
    let count = PATH_REDIRECT_COUNT.load(std::sync::atomic::Ordering::Acquire);
    (0..count).find_map(|i| {
        // The registry's lock isn't held during the call.
        let redirect = PATH_REDIRECTS.lock().unwrap()[i];
        redirect(real)
    })
}

/// resolve_path in the real tree only, without THESEUS_OVERLAY: for directories, which the
/// overlay never replaces (the current directory, a directory to list).
///
/// The name is parsed as a guest path first (kernel32/cwd.rs): its drive, then its components
/// with "." and ".." applied as text, ".." at a drive's root staying there as on Windows. Only
/// then is it matched on the host, from that drive's host root, so no name reaches a host path
/// above it (issue 1090; reviews of 4a2e02bb and 7093c47e).
pub fn resolve_real(path: &str) -> std::path::PathBuf {
    super::cwd::guest_path(path).host()
}

/// `comps` (no "." or "..") from `result`, matching names case-insensitively.
pub(crate) fn walk(mut result: std::path::PathBuf, comps: &[String]) -> std::path::PathBuf {
    'component: for comp in comps {
        let direct = result.join(comp);
        if host::fs::exists(&direct) {
            result = direct;
            continue;
        }
        if let Ok(entries) = host::fs::read_dir(&result) {
            for entry in entries {
                if entry.name.eq_ignore_ascii_case(comp) {
                    result = result.join(&entry.name);
                    continue 'component;
                }
            }
        }
        // A short name (LONGDI~1) names the entry it is generated for, numbered over the merged
        // view (overlay-only entries too), as GetShortPathName and FindFirstFile number them.
        if let Some(long) = super::shortname::long_in_dir(&result, comp) {
            result = result.join(long);
            continue;
        }
        result = direct; // may not exist, e.g. a file about to be created
    }
    result
}

/// The CD-ROM's root on the host (THESEUS_CDROM's directory of C:), if there is a CD-ROM. Cached
/// once it exists (a directory made later is found then).
pub(crate) fn cd_root_real() -> Option<std::path::PathBuf> {
    static ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let cd = cdrom()?;
    if let Some(root) = ROOT.get() {
        return Some(root.clone());
    }
    let comps: Vec<String> = cd
        .dir
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .map(str::to_string)
        .collect();
    let root = walk(initial_cwd().to_path_buf(), &comps);
    if host::fs::is_dir(&root) {
        let _ = ROOT.set(root.clone());
    }
    Some(root)
}

/// Whether a guest path is on the CD-ROM's drive: named with its letter, or without one while
/// the current drive is the CD-ROM's (the drive the program named, never a host-path guess).
pub(crate) fn on_cd_drive(path: &str) -> bool {
    cdrom().is_some_and(|cd| super::cwd::guest_path(path).letter == cd.letter)
}

/// The overlay's file standing in for `real` (a path under the C: root `root`), if the overlay
/// `ov` has a regular file at the same relative path. Directories are never shadowed: one
/// overlaid file mustn't hide the rest of its real directory.
fn shadow(
    ov: &std::path::Path,
    root: &std::path::Path,
    real: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let path = in_overlay(ov, real.strip_prefix(root).ok()?)?;
    (!host::fs::is_dir(&path)).then_some(path)
}

/// The existing path in the overlay `ov` at `rel`, ignoring case as resolve_path does (the real
/// tree's spelling of a name needn't be the overlay's).
fn in_overlay(ov: &std::path::Path, rel: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut path = ov.to_path_buf();
    for comp in rel.components() {
        let comp = comp.as_os_str().to_str()?;
        let direct = path.join(comp);
        path = if host::fs::exists(&direct) {
            direct
        } else {
            let entries = host::fs::read_dir(&path).ok()?;
            let entry = entries.iter().find(|e| e.name.eq_ignore_ascii_case(comp))?;
            path.join(&entry.name)
        };
    }
    Some(path)
}

/// The entries of the real directory `dir`, merged with those of the overlay's directory at the
/// same path (`overlay`: the overlay and the C: root) when it has one: an overlay file replaces
/// the real entry of the same name (ignoring case), and names only the overlay has are added.
fn list_dir(
    dir: &std::path::Path,
    overlay: Option<(&std::path::Path, &std::path::Path)>,
) -> Vec<host::fs::DirEntry> {
    let mut entries = host::fs::read_dir(dir).unwrap_or_default();
    // The whiteout list isn't the program's file.
    if dir == initial_cwd() {
        entries.retain(|e| !e.name.starts_with(super::whiteout::FILE));
    }
    let ov_dir = overlay.and_then(|(ov, root)| overlay_dir(ov, root, dir));
    for o in ov_dir
        .and_then(|d| host::fs::read_dir(&d).ok())
        .unwrap_or_default()
    {
        // A file or directory the program deleted (whiteout.rs): not listed from the overlay.
        if super::whiteout::is(initial_cwd(), &dir.join(&o.name)) {
            continue;
        }
        match entries
            .iter_mut()
            .find(|e| e.name.eq_ignore_ascii_case(&o.name))
        {
            Some(e) if !o.is_dir => *e = o,
            Some(_) => {} // a directory in both: the real one
            None => entries.push(o),
        }
    }
    entries
}

/// The C: root (the directory the program started in), for whiteout.rs.
pub(super) fn c_root() -> &'static std::path::Path {
    initial_cwd()
}

/// THESEUS_OVERLAY=<host dir>: a directory that shadows the guest filesystem. A path that
/// resolves under the C: root is served from `<overlay>/<path relative to C:>` when a regular
/// file exists there, so substitute files (e.g. smaller or patched assets) can be supplied
/// without touching the program's own data. None (unset, or the directory missing) disables it.
/// Only files are shadowed: directories, and so the current directory, stay in the real tree,
/// and a directory listing shows the real entries merged with the overlay's (`list_dir`).
fn overlay() -> Option<&'static std::path::Path> {
    static OVERLAY: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    OVERLAY
        .get_or_init(|| {
            let ov = overlay_from(host::env_var("THESEUS_OVERLAY"), initial_cwd());
            if let (None, Some(var)) = (&ov, host::env_var("THESEUS_OVERLAY")) {
                log::warn!("THESEUS_OVERLAY={var}: no such directory; overlay disabled");
            }
            ov
        })
        .as_deref()
}

/// THESEUS_OVERLAY's directory: a relative path is relative to the directory the program was
/// started in (the C: root), not to wherever THESEUS_CWD or SetCurrentDirectory moved the
/// host's current directory before the overlay was first used (Jedi Knight's run: a relative
/// overlay vanished after THESEUS_CWD, so its Resource\*.gob weren't found).
fn overlay_from(var: Option<String>, launch: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = launch.join(var?);
    host::fs::is_dir(&path).then_some(path)
}

/// The overlay's directory at the same place as `real` (a path under the C: root `root`), if it
/// has one there: a directory that may exist only in the overlay.
fn overlay_dir(
    ov: &std::path::Path,
    root: &std::path::Path,
    real: &std::path::Path,
) -> Option<std::path::PathBuf> {
    // A directory the program removed (or removed and made again) has no overlay part.
    if super::whiteout::is(root, real) {
        return None;
    }
    let path = in_overlay(ov, real.strip_prefix(root).ok()?)?;
    host::fs::is_dir(&path).then_some(path)
}

/// The merged view's entries of the directory `real` (see `list_dir`).
pub(super) fn merged_entries(real: &std::path::Path) -> Vec<host::fs::DirEntry> {
    list_dir(real, overlay().map(|ov| (ov, initial_cwd())))
}

/// The overlay's directory at `real`'s path, if the merged view has one (see `overlay_dir`).
pub(super) fn overlay_dir_of(real: &std::path::Path) -> Option<std::path::PathBuf> {
    overlay_dir(overlay()?, initial_cwd(), real)
}

/// Whether `real` (a path resolve_real gave) is a directory in the merged view: in the real
/// tree, or only in THESEUS_OVERLAY.
pub(super) fn is_merged_dir(real: &std::path::Path) -> bool {
    host::fs::is_dir(real)
        || overlay().is_some_and(|ov| overlay_dir(ov, initial_cwd(), real).is_some())
}

/// The process's standard handles (Wine: the PEB's ProcessParameters hStdInput/Output/Error),
/// as SetStdHandle left them.
static STD_HANDLES: std::sync::Mutex<[HANDLE; 3]> =
    std::sync::Mutex::new([STDIN_HFILE, STDOUT_HFILE, STDERR_HFILE]);

const ERROR_INVALID_HANDLE_STD: u32 = 6;

/// STD_INPUT_HANDLE (-10), STD_OUTPUT_HANDLE (-11), STD_ERROR_HANDLE (-12): the slot.
fn std_slot(n: u32) -> Option<usize> {
    match n as i32 {
        -10 => Some(0),
        -11 => Some(1),
        -12 => Some(2),
        _ => None,
    }
}

/// `handle`, or the standard handle STD_INPUT_HANDLE, STD_OUTPUT_HANDLE or STD_ERROR_HANDLE
/// stands for (the waits take those: Wine: kernel32 tests sync.c 1420-1438).
pub(super) fn standard_handle(handle: crate::HANDLE) -> crate::HANDLE {
    let Some(i) = std_slot(handle.to_raw()) else {
        return handle;
    };
    let std = STD_HANDLES.lock().unwrap_or_else(|e| e.into_inner());
    crate::HANDLE::from_raw(std.get(i).copied().unwrap_or(0))
}

/// Whether `raw` is one of the process's own standard streams (STDIN/STDOUT/STDERR_HFILE), which
/// have no object in the handle table.
pub(super) fn is_standard_stream(raw: u32) -> bool {
    matches!(raw, STDIN_HFILE | STDOUT_HFILE | STDERR_HFILE)
}

/// CreateFile of the console's device names: "CONIN$" opens its input, "CONOUT$" its screen
/// buffer, "CON" the input when opened for reading and the screen buffer for writing. The
/// console's handles are the standard ones here (console.rs), so those are returned. Without a
/// console, or "CON" for both reading and writing, ERROR_INVALID_HANDLE (kernel32 tests console.c
/// 4645-4662). None for any other name.
// provenance: wine-informed dlls/ntdll/path.c RtlIsDosDeviceName_U (the device names)
fn console_device(name: &str, access: u32) -> Option<crate::HANDLE> {
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    // The console's own input and screen buffer, whatever SetStdHandle put in the standard
    // slots since (console.rs takes these as the console's handles too).
    let handle = if name.eq_ignore_ascii_case("CONIN$") {
        Some(STDIN_HFILE)
    } else if name.eq_ignore_ascii_case("CONOUT$") {
        Some(STDOUT_HFILE)
    } else if name.eq_ignore_ascii_case("CON") {
        match (access & GENERIC_READ != 0, access & GENERIC_WRITE != 0) {
            (true, false) => Some(STDIN_HFILE),
            (false, true) => Some(STDOUT_HFILE),
            _ => None,
        }
    } else {
        return None;
    };
    if !super::console::exists() {
        // A console program has a console on Windows; a process starts without one here (see
        // console.rs), so the names fail as they do after FreeConsole. A GUI program gets this
        // answer on Windows too (the MS CRT's _cputs/_getch probe CONOUT$/CONIN$ lazily), so
        // the mark is soft: never a strict-mode stop.
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateFile(CONIN$/CONOUT$/CON) before AllocConsole: ERROR_INVALID_HANDLE (a console program's inherited console isn't modelled)"
        );
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return Some(crate::HANDLE::invalid());
    }
    Some(match handle {
        Some(h) => crate::HANDLE::from_raw(h),
        None => {
            // CON for both reading and writing: Microsoft's CreateFile docs (Consoles):
            // ERROR_FILE_NOT_FOUND.
            super::set_last_error(2);
            crate::HANDLE::invalid()
        }
    })
}

/// The console's own handles: input, screen buffer, and the error stream's (console.rs).
pub(super) const CONSOLE_HANDLES: [HANDLE; 3] = [STDIN_HFILE, STDOUT_HFILE, STDERR_HFILE];

/// GetStdHandle. Wine: dlls/kernelbase/process.c GetStdHandle: another number is
/// ERROR_INVALID_HANDLE and INVALID_HANDLE_VALUE.
#[win32_derive::dllexport]
pub fn GetStdHandle(_ctx: &mut Context, nStdHandle: u32) -> u32 {
    match std_slot(nStdHandle) {
        Some(i) => STD_HANDLES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(i)
            .copied()
            .unwrap_or(u32::MAX),
        None => {
            super::set_last_error(ERROR_INVALID_HANDLE_STD);
            u32::MAX // INVALID_HANDLE_VALUE
        }
    }
}

/// SetStdHandle. Wine: dlls/kernelbase/process.c SetStdHandle: stores the handle as is (no
/// check of it); another number is ERROR_INVALID_HANDLE.
#[win32_derive::dllexport]
pub fn SetStdHandle(_ctx: &mut Context, nStdHandle: u32, hHandle: u32) -> bool {
    match std_slot(nStdHandle) {
        Some(i) => {
            if let Some(slot) = STD_HANDLES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(i)
            {
                *slot = hHandle;
            }
            true
        }
        None => {
            super::set_last_error(ERROR_INVALID_HANDLE_STD);
            false
        }
    }
}

// Wine: dlls/kernelbase/file.c CreateFileA (-> CreateFileW: the attributes on a created file; a
// read-only file refuses write access: ERROR_ACCESS_DENIED)
#[win32_derive::dllexport(nolock)]
pub fn CreateFileA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    dwDesiredAccess: u32,
    dwShareMode: u32,
    _lpSecurityAttributes: Ptr<()>,
    dwCreationDisposition: Result<CreationDisposition, u32>,
    dwFlagsAndAttributes: u32,
    _hTemplateFile: u32,
) -> crate::HANDLE {
    let Ok(dwCreationDisposition) = dwCreationDisposition else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return crate::HANDLE::invalid();
    };
    if super::wide::null_path(lpFileName.addr) {
        return crate::HANDLE::invalid();
    }
    let name = ctx.memory.read_str(lpFileName.addr);
    let h = create_file_with_attributes(
        &name,
        dwDesiredAccess,
        dwShareMode,
        dwCreationDisposition,
        dwFlagsAndAttributes,
    );
    super::dirchanges::deliver(ctx);
    h
}

/// create_file, keeping FILE_ATTRIBUTE_READONLY (see wide.rs READ_ONLY):
/// - a file it creates, or CREATE_ALWAYS replaces, is read-only exactly when `attrs` has
///   FILE_ATTRIBUTE_READONLY (Wine: dlls/kernelbase/file.c CreateFileW passes the attributes
///   to NtCreateFile, which sets them on creation); the others (hidden, system) aren't kept;
/// - an existing read-only file doesn't open for writing and isn't truncated or replaced:
///   ERROR_ACCESS_DENIED (kernel32 tests file.c test_file_readonly_access 6319-6324), except
///   that CREATE_NEW reports the collision first, ERROR_FILE_EXISTS.
/// While no file is read-only and `attrs` doesn't ask for it, this is create_file itself (whose
/// missing-file fast path a program retrying a missing file every frame relies on).
///
/// `share` is the open's share mode, checked in create_file (share.rs, issue 1387).
pub(super) fn create_file_with_attributes(
    name: &str,
    access: u32,
    share: u32,
    disposition: CreationDisposition,
    attrs: u32,
) -> crate::HANDLE {
    let h = {
        let _opening = super::share::begin_open(name);
        const FILE_ATTRIBUTE_READONLY: u32 = 1;
        // GENERIC_WRITE, GENERIC_ALL, FILE_WRITE_DATA, FILE_APPEND_DATA.
        const WRITE_ACCESS: u32 = 0x4000_0000 | 0x1000_0000 | 2 | 4;
        let read_only = attrs & FILE_ATTRIBUTE_READONLY != 0;
        // TRUNCATE_EXISTING without GENERIC_WRITE: create_file's ERROR_INVALID_PARAMETER comes
        // before the read-only check's ERROR_ACCESS_DENIED (a parameter error is found first).
        let bad_truncate = matches!(disposition, CreationDisposition::TRUNCATE_EXISTING)
            && access & 0x4000_0000 == 0;
        if bad_truncate || !read_only && !super::wide::any_read_only() {
            open_reserved(name, access, disposition, attrs, Some(share))
        } else {
            let path = resolve_path(name);
            let marked = super::wide::read_only_attr(&path) != 0;
            if marked
                && !matches!(disposition, CreationDisposition::CREATE_NEW)
                && (access & WRITE_ACCESS != 0
                    || matches!(
                        disposition,
                        CreationDisposition::CREATE_ALWAYS | CreationDisposition::TRUNCATE_EXISTING
                    ))
            {
                super::set_last_error(5); // ERROR_ACCESS_DENIED
                crate::HANDLE::invalid()
            } else {
                let existed = host::fs::exists(&path);
                let replaces = matches!(disposition, CreationDisposition::CREATE_ALWAYS);
                let h = open_reserved(name, access, disposition, attrs, Some(share));
                if !h.is_invalid()
                    && (!existed || replaces)
                    && let Some(opened) = handle_path(h.to_raw())
                {
                    // The actual path after copy-up, even if another thread changed the cwd.
                    super::wide::set_read_only(&opened, read_only);
                }
                h
            }
        }
    };
    finish_nolock_io();
    h
}

/// NTSTATUS of the Win32 errors create_file sets (the inverse of RtlNtStatusToDosError for
/// those: values from Wine's include/ntstatus.h and dlls/ntdll/error.c's table).
fn error_to_status(error: u32) -> u32 {
    match error {
        2 => 0xc000_0034,        // ERROR_FILE_NOT_FOUND: STATUS_OBJECT_NAME_NOT_FOUND
        3 => 0xc000_003a,        // ERROR_PATH_NOT_FOUND: STATUS_OBJECT_PATH_NOT_FOUND
        5 => 0xc000_0022,        // ERROR_ACCESS_DENIED: STATUS_ACCESS_DENIED
        6 => 0xc000_0008,        // ERROR_INVALID_HANDLE: STATUS_INVALID_HANDLE
        32 => 0xc000_0043,       // ERROR_SHARING_VIOLATION: STATUS_SHARING_VIOLATION
        80 | 183 => 0xc000_0035, // ERROR_FILE_EXISTS/ALREADY_EXISTS: STATUS_OBJECT_NAME_COLLISION
        87 => 0xc000_000d,       // ERROR_INVALID_PARAMETER: STATUS_INVALID_PARAMETER
        123 => 0xc000_0033,      // ERROR_INVALID_NAME: STATUS_OBJECT_NAME_INVALID
        1224 => 0xc000_0243,     // ERROR_USER_MAPPED_FILE: STATUS_USER_MAPPED_FILE
        _ => 0xc000_0001,        // STATUS_UNSUCCESSFUL
    }
}

/// NtCreateFile's open of a DOS path (`name`: its "\??\" NT name with the prefix taken off),
/// through create_file as CreateFileW opens it, with NtCreateFile's own checks first. Returns
/// (NTSTATUS, handle, IO_STATUS_BLOCK.Information). The caller's last error is kept.
///
/// - `disposition` FILE_SUPERSEDE..FILE_OVERWRITE_IF maps to the CreateFile one; past it
///   STATUS_INVALID_PARAMETER. `options`: FILE_DELETE_ON_CLOSE, the cache hints and no
///   FILE_SYNCHRONOUS_IO_* (overlapped) map to the FILE_FLAG_* ones as kernelbase's CreateFileW
///   maps them the other way; FILE_DIRECTORY_FILE / FILE_OPEN_FOR_BACKUP_INTENT to
///   FILE_FLAG_BACKUP_SEMANTICS (a directory opens).
/// - Order (Wine: server/fd.c open_fd): an existing read-only file opened for writing is
///   STATUS_ACCESS_DENIED (the host open's EACCES); FILE_DIRECTORY_FILE on a file
///   STATUS_NOT_A_DIRECTORY, FILE_NON_DIRECTORY_FILE on a directory STATUS_FILE_IS_A_DIRECTORY;
///   then the share check; then FILE_DELETE_ON_CLOSE on an existing read-only file
///   STATUS_CANNOT_DELETE. Wine gives that only for FILE_OPEN and FILE_OVERWRITE; Windows for
///   FILE_OPEN_IF too (kernel32 tests file.c 384-386, todo_wine), followed here.
/// - FILE_DELETE_ON_CLOSE without DELETE access, and FILE_DIRECTORY_FILE with FILE_SUPERSEDE or
///   FILE_OVERWRITE(_IF), are STATUS_INVALID_PARAMETER; a directory opens without
///   FILE_DIRECTORY_FILE; FILE_OVERWRITE truncates without write access.
/// - Not modelled (faked!): FILE_DIRECTORY_FILE creating a directory (STATUS_NOT_IMPLEMENTED).
// provenance: wine-informed server/fd.c open_fd, dlls/kernelbase/file.c CreateFileW
// Wine: server/fd.c open_fd; dlls/kernelbase/file.c CreateFileW (flag and disposition mapping)
pub(crate) fn nt_create_file(
    name: &str,
    access: u32,
    attributes: u32,
    sharing: u32,
    disposition: u32,
    options: u32,
) -> (u32, u32, u32) {
    const FILE_DIRECTORY_FILE: u32 = 0x1;
    const FILE_WRITE_THROUGH: u32 = 0x2;
    const FILE_SEQUENTIAL_ONLY: u32 = 0x4;
    const FILE_NO_INTERMEDIATE_BUFFERING: u32 = 0x8;
    const FILE_SYNCHRONOUS_IO: u32 = 0x10 | 0x20; // _ALERT, _NONALERT
    const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
    const FILE_RANDOM_ACCESS: u32 = 0x800;
    const FILE_DELETE_ON_CLOSE: u32 = 0x1000;
    const FILE_OPEN_FOR_BACKUP_INTENT: u32 = 0x4000;
    // GENERIC_WRITE, GENERIC_ALL, FILE_WRITE_DATA, FILE_APPEND_DATA.
    const WRITE_ACCESS: u32 = 0x4000_0000 | 0x1000_0000 | 2 | 4;
    const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
    const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
    const STATUS_ACCESS_DENIED: u32 = 0xc000_0022;
    const STATUS_SHARING_VIOLATION: u32 = 0xc000_0043;
    const STATUS_FILE_IS_A_DIRECTORY: u32 = 0xc000_00ba;
    const STATUS_NOT_A_DIRECTORY: u32 = 0xc000_0103;
    const STATUS_CANNOT_DELETE: u32 = 0xc000_0121;
    // FILE_SUPERSEDED, FILE_OPENED, FILE_CREATED, FILE_OVERWRITTEN.
    const SUPERSEDED: u32 = 0;
    const OPENED: u32 = 1;
    const CREATED: u32 = 2;
    const OVERWRITTEN: u32 = 3;
    use CreationDisposition as D;
    let disp = match disposition {
        0 | 5 => D::CREATE_ALWAYS, // FILE_SUPERSEDE, FILE_OVERWRITE_IF
        1 => D::OPEN_EXISTING,     // FILE_OPEN
        2 => D::CREATE_NEW,        // FILE_CREATE
        3 => D::OPEN_ALWAYS,       // FILE_OPEN_IF
        4 => D::TRUNCATE_EXISTING, // FILE_OVERWRITE
        _ => return (STATUS_INVALID_PARAMETER, 0, 0),
    };
    let real = resolve_real(name);
    let is_dir = is_merged_dir(&real);
    let path = resolve_path(name);
    let exists = is_dir || host::fs::exists(&path);
    let read_only = exists && !is_dir && super::wide::read_only_attr(&path) != 0;
    // FILE_DELETE_ON_CLOSE needs DELETE access (GENERIC_ALL includes it): open_fd's first check,
    // after NtCreateFile's name lookup has failed a missing FILE_OPEN / FILE_OVERWRITE target.
    if options & FILE_DELETE_ON_CLOSE != 0
        && access & (0x1_0000 | 0x1000_0000) == 0
        && (exists || !matches!(disposition, 1 | 4))
    {
        return (STATUS_INVALID_PARAMETER, 0, 0);
    }
    // (FILE_OVERWRITE and FILE_OVERWRITE_IF open for writing whatever the access asked:
    // open_fd adds FILE_WRITE_DATA to the host open.)
    if read_only && (access & WRITE_ACCESS != 0 || matches!(disposition, 4 | 5)) && disposition != 2
    {
        return (STATUS_ACCESS_DENIED, 0, 0);
    }
    // FILE_DIRECTORY_FILE can't supersede or overwrite (open_fd: STATUS_INVALID_PARAMETER); a
    // missing name for FILE_OVERWRITE is not found before that (NtCreateFile's name lookup).
    if options & FILE_DIRECTORY_FILE != 0
        && matches!(disposition, 0 | 4 | 5)
        && (exists || disposition != 4)
    {
        return (STATUS_INVALID_PARAMETER, 0, 0);
    }
    if exists && disposition != 2 {
        if options & FILE_DIRECTORY_FILE != 0 && !is_dir {
            return (STATUS_NOT_A_DIRECTORY, 0, 0);
        }
        if options & FILE_NON_DIRECTORY_FILE != 0 && is_dir {
            return (STATUS_FILE_IS_A_DIRECTORY, 0, 0);
        }
    }
    if options & FILE_DIRECTORY_FILE != 0 && !exists && !matches!(disposition, 1 | 4) {
        crate::faked::faked!(
            "ntdll",
            "NtCreateFile(FILE_DIRECTORY_FILE) creating a directory: STATUS_NOT_IMPLEMENTED"
        );
        return (STATUS_NOT_IMPLEMENTED, 0, 0);
    }
    if exists && !is_dir && disposition != 2 {
        let share_access = if options & FILE_DELETE_ON_CLOSE != 0 {
            access | 0x1_0000 // DELETE
        } else {
            access
        };
        if super::share::conflicts(&super::share::key_of(&real), share_access, sharing) {
            return (STATUS_SHARING_VIOLATION, 0, 0);
        }
        if options & FILE_DELETE_ON_CLOSE != 0 && read_only && matches!(disposition, 1 | 3 | 4) {
            return (STATUS_CANNOT_DELETE, 0, 0);
        }
    }
    let mut flags = attributes & 0xffff;
    for (option, flag) in [
        (FILE_DELETE_ON_CLOSE, 0x0400_0000), // FILE_FLAG_DELETE_ON_CLOSE
        (FILE_WRITE_THROUGH, 0x8000_0000),   // FILE_FLAG_WRITE_THROUGH
        (FILE_NO_INTERMEDIATE_BUFFERING, 0x2000_0000), // FILE_FLAG_NO_BUFFERING
        (FILE_RANDOM_ACCESS, 0x1000_0000),   // FILE_FLAG_RANDOM_ACCESS
        (FILE_SEQUENTIAL_ONLY, 0x0800_0000), // FILE_FLAG_SEQUENTIAL_SCAN
        (
            FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
            0x0200_0000,
        ), // BACKUP_SEMANTICS
    ] {
        if options & option != 0 {
            flags |= flag;
        }
    }
    // A directory opens without FILE_DIRECTORY_FILE too (open_fd's open_file_or_dir).
    if is_dir {
        flags |= 0x0200_0000; // FILE_FLAG_BACKUP_SEMANTICS
    }
    if options & FILE_SYNCHRONOUS_IO == 0 {
        flags |= 0x4000_0000; // FILE_FLAG_OVERLAPPED
    }
    // FILE_OVERWRITE truncates whatever the access (open_fd opens the host file with
    // FILE_WRITE_DATA added; CreateFile's TRUNCATE_EXISTING wants GENERIC_WRITE itself). The
    // handle keeps only the access asked for there; here it can write too.
    let asked = access;
    let access = if matches!(disp, D::TRUNCATE_EXISTING) {
        if access & WRITE_ACCESS == 0 {
            crate::faked::faked!(
                kind: "differs",
                "ntdll",
                "NtCreateFile(FILE_OVERWRITE) without write access: the handle can write too"
            );
        }
        access | 0x4000_0000
    } else {
        access
    };
    let saved = super::last_error();
    let h = create_file_with_attributes(name, access, sharing, disp, flags);
    let error = super::last_error();
    super::set_last_error(saved);
    if h.is_invalid() {
        return (error_to_status(error), 0, 0);
    }
    // The handle's access and mode are the NT open's (NtQueryInformationFile).
    super::ntquery_file::note_nt_open(h.to_raw(), asked, options);
    let info = match (disposition, exists) {
        (0, true) => SUPERSEDED,
        (4 | 5, true) => OVERWRITTEN,
        (_, true) => OPENED,
        (_, false) => CREATED,
    };
    (0, h.to_raw(), info)
}

/// THESEUS_ECHO_FILE=<file name>: what the program writes to files of that name (in any
/// directory, any case) is also written to the host's console (stdout natively, the page's log
/// in a browser). For a game's own log file, e.g. Unreal's "UnrealTournament.log".
fn echoed(name: &str) -> bool {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(want) = NAME.get_or_init(|| host::env_var("THESEUS_ECHO_FILE")) else {
        return false;
    };
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    base.eq_ignore_ascii_case(want)
}

/// Files a plain open (read, OPEN_EXISTING) found missing, by the name the program gave, with
/// the error it got: `Some(code)` records one, `None` looks one up. Some programs retry the same
/// missing file every frame (the Deus Ex demo's engine, its map's localization file); resolving
/// the name again lists its directory each time (case-insensitive matching). The entries hold
/// while no file is created, removed or renamed and the current directory stays
/// (host::fs::generation).
///
/// A record is `(code, generation)`: host::fs::generation as it was before the open that failed.
/// If a file was created since (by another thread, between that open and the record), the
/// failure may be stale: it isn't recorded.
fn missing(name: &str, record: Option<(u32, u64)>) -> Option<u32> {
    use std::collections::HashMap;
    static MISSING: std::sync::Mutex<Option<(u64, HashMap<String, u32>)>> =
        std::sync::Mutex::new(None);
    let generation = host::fs::generation();
    let mut m = MISSING.lock().unwrap();
    let (at, names) = m.get_or_insert_with(|| (generation, HashMap::new()));
    if *at != generation || names.len() >= 1024 {
        *at = generation;
        names.clear();
    }
    match record {
        Some((code, before)) => {
            if before == generation {
                names.insert(name.to_string(), code);
            }
            None
        }
        None => names.get(name).copied(),
    }
}

#[cfg(test)]
mod missing_tests {
    /// A failed open recorded after a file was created (the generation moved since the open
    /// began) isn't cached: the next open looks again instead of failing for good.
    #[test]
    fn stale_failure_not_cached() {
        // Its own process: other tests' file creations move the generation too.
        crate::test_util::in_own_process(
            concat!(module_path!(), "::stale_failure_not_cached"),
            || {
                let name = "missing_tests_stale.txt";
                let before = host::fs::generation();
                // Another thread creates a file meanwhile.
                let dir =
                    std::env::temp_dir().join(format!("theseus-missing-{}", std::process::id()));
                host::fs::create_dir(&dir).unwrap();
                assert_ne!(host::fs::generation(), before);
                super::missing(name, Some((2, before)));
                assert_eq!(super::missing(name, None), None);
                // Recorded as of the current generation, it is cached.
                super::missing(name, Some((2, host::fs::generation())));
                assert_eq!(super::missing(name, None), Some(2));
                host::fs::remove_dir(&dir).unwrap();
            },
        );
    }
}

/// Whether this is the first failed open of `path` (it is then logged as a warning, later ones at
/// debug level). Some programs retry the same missing file every frame: the Deus Ex demo's engine
/// looks for the current map's localization file (01_NYC_UNATCOIsland.int, which doesn't exist)
/// once a frame, and in a browser every warning is a console message from the worker.
fn first_failure(path: &std::path::Path) -> bool {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<std::path::PathBuf>>> =
        std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_with(Default::default);
    if seen.contains(path) {
        return false;
    }
    // Bounded: a program probing many different names keeps warning about each new one until
    // the set is full, then about none.
    if seen.len() < 4096 {
        seen.insert(path.to_path_buf());
        true
    } else {
        false
    }
}

/// Handles of files whose writes are echoed (see echoed).
static ECHO: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

// provenance: wine-informed dlls/kernelbase/file.c ReadFile, WriteFile (NtReadFile/NtWriteFile access check)
/// The access each CreateFile handle was granted (its dwDesiredAccess), by raw handle (handle
/// values aren't reused). The host file can be open for more than that: CREATE_NEW and a
/// creating OPEN_ALWAYS open it writable even for GENERIC_READ (the host needs write access to
/// create), and access 0 opens it readable. Wine checks the handle's access in the server
/// (NtReadFile/NtWriteFile get the fd for FILE_READ_DATA / FILE_WRITE_DATA): ERROR_ACCESS_DENIED.
static FILE_ACCESS: std::sync::Mutex<Option<std::collections::HashMap<u32, u32>>> =
    std::sync::Mutex::new(None);

/// The host path of each CreateFile handle, for the change notifications of writes through it
/// (change.rs).
static FILE_PATHS: std::sync::Mutex<Option<std::collections::HashMap<u32, std::path::PathBuf>>> =
    std::sync::Mutex::new(None);

/// Handles opened with FILE_FLAG_DELETE_ON_CLOSE: (real host path, opened host path).
/// Unlinked when the last handle to the file closes.
static DELETE_ON_CLOSE: std::sync::Mutex<
    Option<std::collections::HashMap<u32, (std::path::PathBuf, std::path::PathBuf)>>,
> = std::sync::Mutex::new(None);

/// Whether `name` names the NUL DOS device ("NUL", "NUL:", "\\.\NUL", "//./NUL", "C:\NUL", etc.).
// Wine: dlls/ntdll/path.c RtlIsDosDeviceName_U / server/file.c
fn is_nul_device(name: &str) -> bool {
    let b = name.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 4
        && b.first().copied().is_some_and(sep)
        && b.get(1).copied().is_some_and(sep)
        && matches!(b.get(2), Some(b'.' | b'?'))
        && b.get(3).copied().is_some_and(sep)
    {
        let rest = name.get(4..).unwrap_or("").trim_end_matches([':', ' ']);
        return rest.eq_ignore_ascii_case("NUL");
    }
    if let Some((start, len)) = super::k32file3::dos_device(name)
        && let Some(dev) = name.get(start..start.saturating_add(len))
    {
        return dev.eq_ignore_ascii_case("NUL");
    }
    false
}

/// The host path a CreateFile handle was opened on.
pub(super) fn handle_path(handle: u32) -> Option<std::path::PathBuf> {
    let handle = crate::handle::key_of(handle);
    FILE_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&handle).cloned())
}

/// Tell change notifications that the file behind `handle` changed (`kind`).
fn notify_handle(handle: u32, kind: u32) {
    if let Some(path) = handle_path(handle) {
        super::change::notify(&path, kind);
    }
}

/// Whether a file handle may read (or write) data (see file_access_error, which also sets the
/// last error for a refusal). Handles CreateFile didn't make (none recorded) may. (A refusal
/// is logged.) A duplicate has an access of its own (copy_access).
pub(super) fn file_access_allows(handle: u32, write: bool) -> bool {
    match file_access_error(handle, write) {
        None => true,
        Some(error) => {
            super::set_last_error(error);
            false
        }
    }
}

/// The error a read (or write) through `handle` fails with, if its access refuses it. Wine 12
/// (tools/wineprobe/kernel32_access.c): GENERIC_ALL reads and writes; GENERIC_READ and
/// FILE_READ_DATA read; GENERIC_WRITE, FILE_WRITE_DATA and FILE_APPEND_DATA write; the others are
/// ERROR_ACCESS_DENIED, except that a MAXIMUM_ALLOWED handle reads and its write is
/// ERROR_INVALID_HANDLE.
fn file_access_error(handle: u32, write: bool) -> Option<u32> {
    let guard = FILE_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    let access = guard.as_ref().and_then(|m| m.get(&handle)).copied()?;
    drop(guard);
    if access_grants(access, write) {
        return None;
    }
    let error = if write && access & MAXIMUM_ALLOWED != 0 {
        6
    } else {
        5
    };
    log::warn!(
        "{} on file handle {handle:#x} opened with access {access:#x}: error {error}",
        if write { "write" } else { "read" }
    );
    Some(error)
}

const GENERIC_ALL: u32 = 0x1000_0000;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;

/// Whether an access mask grants reading (or writing) file data (see file_access_error).
pub(super) fn access_grants(access: u32, write: bool) -> bool {
    let rights = if write {
        GENERIC_WRITE | 0x2 | 0x4 // FILE_WRITE_DATA, FILE_APPEND_DATA
    } else {
        GENERIC_READ | 0x1 | MAXIMUM_ALLOWED // FILE_READ_DATA
    };
    access & (rights | GENERIC_ALL) != 0
}

/// The desired access mask a file handle was opened with (None if not recorded).
pub(crate) fn file_handle_access(handle: u32) -> Option<u32> {
    let guard = FILE_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|m| m.get(&handle)).copied()
}

/// Whether a file handle's access mask allows CreateFileMapping with `protect`.
// Wine: dlls/ntdll/unix/sync.c NtCreateSection; kernel32 tests virtual.c test_mapping
// (4183-4191): PAGE_READWRITE / PAGE_EXECUTE_READWRITE without SEC_IMAGE need write access;
// execute protections need FILE_EXECUTE; all valid mapping protections need read access.
pub(super) fn file_access_allows_mapping(handle: u32, protect: u32) -> bool {
    let guard = FILE_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(access) = guard.as_ref().and_then(|m| m.get(&handle)).copied() else {
        return true;
    };
    drop(guard);
    const SEC_IMAGE: u32 = 0x0100_0000;
    const GENERIC_EXECUTE: u32 = 0x2000_0000;
    const FILE_EXECUTE: u32 = 0x20;
    let base = protect & 0xff;
    let needs_read = matches!(base, 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80);
    let needs_write = matches!(base, 0x04 | 0x40) && protect & SEC_IMAGE == 0;
    let needs_exec = matches!(base, 0x20 | 0x40 | 0x80);
    if needs_read && !access_grants(access, false) {
        return false;
    }
    if needs_write && !access_grants(access, true) {
        return false;
    }
    if needs_exec && access & (GENERIC_EXECUTE | GENERIC_ALL | FILE_EXECUTE | MAXIMUM_ALLOWED) == 0
    {
        return false;
    }
    true
}

/// With other threads to run, wait for the download an open of `path` would wait for (the web
/// reads a small file whole when it's opened) with the turn handed over, as ReadFile does (issue
/// 1880). Before CreateFile's share check, so the check and the open stay one step with the turn
/// held: no other thread's open comes between them. The probe opens to read only (no create, no
/// truncate) and keeps nothing. No lock is held here.
fn prefetch_open(path: &std::path::Path) {
    if !crate::gil::threaded() {
        return;
    }
    let probe = host::fs::local_only(|| host::fs::OpenOptions::new().read(true).open(path));
    if let Err(e) = probe
        && host::fs::would_wait(&e)
    {
        let fetch = host::fs::Fetch::whole(path);
        crate::gil::blocking(|| host::fs::fetch(&fetch));
    }
}

///
/// `share`: CreateFileA/W's share mode, checked against the file's open handles and recorded
/// with the new one (share.rs, issue 1387); None for kernel32's own opens (GetTempFileName's).
pub(super) fn create_file(
    name: &str,
    dwDesiredAccess: u32,
    dwCreationDisposition: CreationDisposition,
    dwFlagsAndAttributes: u32,
    share: Option<u32>,
) -> crate::HANDLE {
    let h = {
        let _opening = super::share::begin_open(name);
        open_reserved(
            name,
            dwDesiredAccess,
            dwCreationDisposition,
            dwFlagsAndAttributes,
            share,
        )
    };
    finish_nolock_io();
    h
}

fn open_reserved(
    name: &str,
    dwDesiredAccess: u32,
    dwCreationDisposition: CreationDisposition,
    dwFlagsAndAttributes: u32,
    share: Option<u32>,
) -> crate::HANDLE {
    crate::d3d9::trace_on::opened(name); // THESEUS_D3D9_TRACE_ON (issue 2170); a no-op unset.
    // An empty name isn't a file (it would resolve to the current directory, whose reads fail
    // forever): the Dark Engine opens "" for an unset path and reads until it gets data.
    if name.is_empty() {
        super::set_last_error(3); // ERROR_PATH_NOT_FOUND
        return crate::HANDLE::invalid();
    }
    // Wine: a \\.\mailslot\ name opens a client of that mailslot (server/mailslot.c).
    if let Some(h) = super::mailslot::open_client(name, dwDesiredAccess) {
        return h;
    }
    if let Some(h) = console_device(name, dwDesiredAccess) {
        return h;
    }
    // Wine: server/file.c / dlls/ntdll/path.c — NUL device is a character bit-bucket.
    if is_nul_device(name) {
        let handle = lock().objects.add(Object::Nul(1));
        super::set_last_error(0);
        return handle;
    }
    if let Some(code) = super::k32file3::name_refusal(name) {
        super::set_last_error(code);
        return crate::HANDLE::invalid();
    }
    // The host file is opened for what the access mask grants (issue 0745: GENERIC_ALL and
    // FILE_WRITE_DATA/FILE_APPEND_DATA write too).
    let write = access_grants(dwDesiredAccess, true);
    // TRUNCATE_EXISTING without GENERIC_WRITE is refused before anything is opened, made or
    // copied up: ERROR_INVALID_PARAMETER, FILE_WRITE_DATA alone too (Wine's kernel32 tests
    // file.c test_CreateFile rows 22, 23, 26, Windows' results; Wine itself is todo_wine there).
    // It runs before the copy-up below, so a refused call leaves an overlaid file as it was.
    if matches!(
        dwCreationDisposition,
        CreationDisposition::TRUNCATE_EXISTING
    ) && dwDesiredAccess & 0x4000_0000 == 0
    {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return crate::HANDLE::invalid();
    }
    // A read of a file known to be missing fails at once (see `missing`).
    let plain_open = !write && matches!(dwCreationDisposition, CreationDisposition::OPEN_EXISTING);
    if plain_open && let Some(code) = missing(name, None) {
        super::set_last_error(code);
        return crate::HANDLE::invalid();
    }
    // Before resolving the name and opening: a missing file recorded below was missing as of
    // this generation (see `missing`).
    let generation = host::fs::generation();
    // A change to a file THESEUS_OVERLAY supplies goes to a real copy (copy-up), never the
    // shared overlay: writing, CREATE_ALWAYS or TRUNCATE_EXISTING (CREATE_NEW fails on it).
    let replaces = matches!(
        dwCreationDisposition,
        CreationDisposition::CREATE_ALWAYS | CreationDisposition::TRUNCATE_EXISTING
    );
    let creates = !matches!(dwCreationDisposition, CreationDisposition::OPEN_EXISTING);
    // A directory at the name, a real one or one only the overlay has, is never opened, made
    // or copied up as a file (issues 1268, 1275, 1276; TRUNCATE_EXISTING without GENERIC_WRITE
    // was refused above, 87, as Windows orders them).
    let real = resolve_real(name);
    if let Some(code) = super::k32file3::trailing_separator_refusal(
        name,
        is_merged_dir(&real),
        creates,
        dwFlagsAndAttributes & FILE_FLAG_BACKUP_SEMANTICS != 0,
    ) {
        super::set_last_error(code);
        return crate::HANDLE::invalid();
    }
    if is_merged_dir(&real) {
        let h = open_directory(
            &real,
            dwDesiredAccess,
            dwCreationDisposition,
            dwFlagsAndAttributes,
        );
        if !h.is_invalid() && dwFlagsAndAttributes & 0x4000_0000 != 0 {
            // FILE_FLAG_OVERLAPPED: a directory handle takes a completion port or a
            // BindIoCompletionCallback too, for its ReadDirectoryChangesW requests (Wine:
            // server/fd.c set_completion_info checks only the fd's overlapped option).
            super::iocb::note_overlapped(h.to_raw());
        }
        return h;
    }
    // Share modes (share.rs, issue 1387): after the parameter checks, the missing-file fast
    // path and the directory case, before anything is copied up, created or truncated (Wine:
    // the server's check_sharing, inside NtCreateFile). CREATE_NEW reports an existing file
    // first (ERROR_FILE_EXISTS, the name collision). FILE_FLAG_DELETE_ON_CLOSE asks for DELETE
    // too (Wine: dlls/kernelbase/file.c CreateFileW `access |= DELETE`).
    let share_access = if dwFlagsAndAttributes & 0x0400_0000 != 0 {
        dwDesiredAccess | 0x1_0000 // FILE_FLAG_DELETE_ON_CLOSE: DELETE
    } else {
        dwDesiredAccess
    };
    if !crate::gil::parallel() {
        prefetch_open(&resolve_path(name));
    }
    let share_key = share.map(|_| super::share::key_of(&real));
    if let (Some(share), Some(key)) = (share, &share_key)
        && !matches!(dwCreationDisposition, CreationDisposition::CREATE_NEW)
        && super::share::conflicts(key, share_access, share)
        && host::fs::exists(&resolve_path(name))
    {
        super::set_last_error(32); // ERROR_SHARING_VIOLATION
        return crate::HANDLE::invalid();
    }
    // What the file's mappings and views keep from an open, and delete-on-close of a read-only
    // file, before anything is copied up or truncated.
    if let Some(key) = &share_key
        && !matches!(dwCreationDisposition, CreationDisposition::CREATE_NEW)
    {
        let refusal = super::k32file3::open_refusal(
            key,
            super::share::writes_data(share_access),
            share.is_some_and(|s| s & 2 != 0), // FILE_SHARE_WRITE
            replaces,
            dwFlagsAndAttributes & 0x0400_0000 != 0, // FILE_FLAG_DELETE_ON_CLOSE
        )
        .or_else(|| {
            // Wine's tests: dlls/kernel32/tests/file.c test_file_readonly_access 6325-6332.
            let read_only = dwFlagsAndAttributes & 0x0400_0000 != 0
                && super::wide::read_only_attr(&resolve_path(name)) != 0;
            read_only.then_some((5, "delete-on-close of a read-only file"))
        });
        if let Some((code, why)) = refusal
            && host::fs::exists(&resolve_path(name))
        {
            super::share::log_refusal(name, code, why);
            super::set_last_error(code);
            return crate::HANDLE::invalid();
        }
    }
    // (A copy-up is taken back if the open then fails: issue 1274.)
    let mut copy_up = None;
    let resolved = if (write || replaces)
        && !matches!(dwCreationDisposition, CreationDisposition::CREATE_NEW)
    {
        resolve_for_write_undo(name, !replaces).map(|(p, made)| {
            copy_up = Some(made);
            p
        })
    } else if creates {
        // A file made in a directory only the overlay has: its real directories first.
        resolve_for_create(name)
    } else {
        Ok(resolve_path(name))
    };
    let path = match resolved {
        Ok(p) => p,
        Err(code) => {
            super::set_last_error(code);
            return crate::HANDLE::invalid();
        }
    };
    let read = access_grants(dwDesiredAccess, false);
    let mut opts = host::fs::OpenOptions::new();
    opts.read(read || !write);
    if write {
        opts.write(true);
    }
    match dwCreationDisposition {
        CreationDisposition::CREATE_NEW => {
            // Windows creates the file even for read-only access (Wine's file.c
            // test_CreateFileA opens its temp file GENERIC_READ, CREATE_NEW); the host's
            // create_new needs write access.
            opts.write(true).create_new(true);
        }
        CreationDisposition::CREATE_ALWAYS => {
            // As CREATE_NEW: Windows creates (or truncates) the file for any access, 0 and
            // GENERIC_READ too (file.c test_CreateFile rows 8, 9, 13); the host needs write
            // access to create or truncate. The handle's own access (FILE_ACCESS) still
            // refuses writes.
            opts.write(true).create(true).truncate(true);
        }
        CreationDisposition::OPEN_EXISTING => {}
        CreationDisposition::OPEN_ALWAYS => {
            // Windows creates a missing file even for read-only access (Halo opens its maps
            // with GENERIC_READ and OPEN_ALWAYS); the host only creates with write access, so
            // an existing file opens as asked and a missing one is created writable.
            // Decide together with the existence check inside host_io below.
        }
        CreationDisposition::TRUNCATE_EXISTING => {
            opts.truncate(true);
        }
    }
    let opens_or_creates = matches!(
        dwCreationDisposition,
        CreationDisposition::OPEN_ALWAYS | CreationDisposition::CREATE_ALWAYS
    );
    let (existed, opened) = host_io(|| {
        let existed = opens_or_creates && host::fs::exists(&path);
        if matches!(dwCreationDisposition, CreationDisposition::OPEN_ALWAYS) && (write || !existed)
        {
            opts.write(true).create(true);
        }
        let opened = opts.open(&path);
        (existed, opened)
    });
    #[cfg(test)]
    let opened = if FAIL_NEXT_OPEN.swap(false, std::sync::atomic::Ordering::Relaxed) {
        Err(std::io::Error::other("injected (fail_next_open)"))
    } else {
        opened
    };
    match opened {
        Ok(file) => {
            // provenance: wine-informed dlls/kernelbase/file.c CreateFileW
            // Success sets the last error: ERROR_ALREADY_EXISTS when OPEN_ALWAYS or
            // CREATE_ALWAYS found the file, else 0 (issue 0633).
            super::set_last_error(if opens_or_creates && existed { 183 } else { 0 });
            let handle = add_file_handle(file, &path, dwDesiredAccess, dwFlagsAndAttributes);
            if dwFlagsAndAttributes & 0x0400_0000 != 0 {
                // FILE_FLAG_DELETE_ON_CLOSE: unlink when the last handle closes.
                DELETE_ON_CLOSE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_or_insert_with(Default::default)
                    .insert(handle.to_raw(), (real.clone(), path.clone()));
            }
            if dwFlagsAndAttributes & 0x4000_0000 != 0 {
                // FILE_FLAG_OVERLAPPED: BindIoCompletionCallback takes only these (issue 1571).
                super::iocb::note_overlapped(handle.to_raw());
            }
            if let (Some(share), Some(key)) = (share, share_key) {
                super::share::add(handle.to_raw(), key, share_access, share);
            }
            {
                use super::change::*;
                let truncated = matches!(
                    dwCreationDisposition,
                    CreationDisposition::CREATE_ALWAYS | CreationDisposition::TRUNCATE_EXISTING
                );
                if !existed && opens_or_creates
                    || matches!(dwCreationDisposition, CreationDisposition::CREATE_NEW)
                {
                    notify(&path, FILE_NOTIFY_CHANGE_FILE_NAME);
                } else if truncated {
                    notify(
                        &path,
                        FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE,
                    );
                }
            }
            log::debug!("CreateFile({name:?}) = {handle:?}");
            if write && echoed(name) {
                ECHO.lock().unwrap().push(handle.to_raw());
            }
            handle
        }
        Err(err) => {
            if let Some(made) = copy_up {
                made.undo();
            }
            if first_failure(&path) {
                log::warn!("CreateFile({name:?} => {path:?}): {err}");
            } else {
                log::debug!("CreateFile({name:?} => {path:?}): {err} (again)");
            }
            // Wine: dlls/kernelbase/file.c CreateFileW: a CREATE_NEW refused because the file
            // exists (STATUS_OBJECT_NAME_COLLISION) is ERROR_FILE_EXISTS, not
            // ERROR_ALREADY_EXISTS (issue 494: GetTempFileName's loop retries only on 80).
            let code = if err.kind() == std::io::ErrorKind::AlreadyExists {
                80 // ERROR_FILE_EXISTS
            } else if err.kind() == std::io::ErrorKind::NotFound
                && resolve_real(name)
                    .parent()
                    .is_some_and(|d| !d.as_os_str().is_empty() && !is_merged_dir(d))
            {
                // A directory on the way is missing from both layers: ERROR_PATH_NOT_FOUND
                // (Wine: ntdll/unix/file.c lookup_unix_name, a missing directory component
                // is STATUS_OBJECT_PATH_NOT_FOUND; ntdll tests file.c create_file_test).
                3
            } else {
                super::io_error_code(&err)
            };
            super::set_last_error(code);
            if plain_open && err.kind() == std::io::ErrorKind::NotFound {
                missing(name, Some((code, generation)));
            }
            crate::HANDLE::invalid()
        }
    }
}

/// A handle to host file `file`, opened at `path` with `access` and `flags` (handle_path,
/// FILE_ACCESS; the access and mode NtQueryInformationFile reports: ntquery_file.rs).
fn add_file_handle(
    file: host::fs::File,
    path: &std::path::Path,
    access: u32,
    flags: u32,
) -> crate::HANDLE {
    let handle = lock().objects.add(Object::File(file.into()));
    FILE_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(handle.to_raw(), path.to_path_buf());
    FILE_ACCESS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(handle.to_raw(), access);
    super::ntquery_file::note_create_file(handle.to_raw(), access, flags);
    handle
}

const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// Tests: create_file's next host open fails (after its copy-up), as a host error would.
#[cfg(test)]
static FAIL_NEXT_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(super) fn fail_next_open() {
    FAIL_NEXT_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
}

// provenance: wine-informed dlls/kernelbase/file.c CreateFileW
/// CreateFile of a directory (`real`, resolve_real's path; a directory in the real tree or only
/// in THESEUS_OVERLAY). Without FILE_FLAG_BACKUP_SEMANTICS it is ERROR_ACCESS_DENIED for every
/// disposition (Wine's kernel32 tests file.c test_CreateFile, the directory loop 4572-4601,
/// Windows' results: CREATE_NEW too, never ERROR_FILE_EXISTS). With it, OPEN_EXISTING and
/// OPEN_ALWAYS open the directory for any access (test_CreateFileA 1423-1445,
/// test_CreateFileW 1706-1710), the last error 0, or ERROR_ALREADY_EXISTS for OPEN_ALWAYS as
/// kernelbase's CreateFileW sets it for an opened file; nothing is made or copied up.
fn open_directory(
    real: &std::path::Path,
    access: u32,
    disposition: CreationDisposition,
    flags: u32,
) -> crate::HANDLE {
    if flags & FILE_FLAG_BACKUP_SEMANTICS == 0 {
        super::set_last_error(5); // ERROR_ACCESS_DENIED
        return crate::HANDLE::invalid();
    }
    match disposition {
        CreationDisposition::OPEN_EXISTING | CreationDisposition::OPEN_ALWAYS => {}
        // ntdll's tests file.c 222-246 accept a name collision or access denied for these on
        // a directory (FILE_CREATE, FILE_OVERWRITE(_IF)): the collision, ERROR_FILE_EXISTS,
        // for CREATE_NEW; ERROR_ACCESS_DENIED for the others. Which Windows gives is unchecked.
        CreationDisposition::CREATE_NEW => {
            crate::faked::faked!(
                "kernel32",
                "CreateFile(FILE_FLAG_BACKUP_SEMANTICS, CREATE_NEW) of a directory: ERROR_FILE_EXISTS unverified"
            );
            super::set_last_error(80); // ERROR_FILE_EXISTS
            return crate::HANDLE::invalid();
        }
        CreationDisposition::CREATE_ALWAYS | CreationDisposition::TRUNCATE_EXISTING => {
            crate::faked::faked!(
                "kernel32",
                "CreateFile(FILE_FLAG_BACKUP_SEMANTICS, CREATE_ALWAYS/TRUNCATE_EXISTING) of a directory: ERROR_ACCESS_DENIED unverified"
            );
            super::set_last_error(5); // ERROR_ACCESS_DENIED
            return crate::HANDLE::invalid();
        }
    }
    // The host directory: the real one, else the overlay's.
    let dir = if host::fs::is_dir(real) {
        Some(real.to_path_buf())
    } else {
        overlay_dir_of(real)
    };
    let opened = dir
        .as_ref()
        .map(|d| (d, host::fs::OpenOptions::new().read(true).open(d)));
    match opened {
        Some((dir, Ok(file))) => {
            let opened_always = matches!(disposition, CreationDisposition::OPEN_ALWAYS);
            super::set_last_error(if opened_always { 183 } else { 0 });
            add_file_handle(file, dir, access, flags)
        }
        other => {
            if let Some((dir, Err(e))) = other {
                log::warn!("CreateFile of directory {}: {e}", dir.display());
            }
            // (The browser's file store has no directories to open.)
            crate::faked::faked!(
                "kernel32",
                "CreateFile(FILE_FLAG_BACKUP_SEMANTICS) of a directory the host can't open: ERROR_ACCESS_DENIED"
            );
            super::set_last_error(5); // ERROR_ACCESS_DENIED
            crate::HANDLE::invalid()
        }
    }
}

const STATUS_END_OF_FILE: u32 = 0xc000_0011;
const STATUS_PENDING: u32 = 0x103;

/// Where an OVERLAPPED (at `ov`, if not 0) puts the I/O: Offset | OffsetHigh << 32 as a signed
/// LARGE_INTEGER. FILE_USE_FILE_POINTER_POSITION (-2) is the file pointer; for a write,
/// FILE_WRITE_TO_END_OF_FILE (-1) is the end of the file; any other negative offset is
/// ERROR_INVALID_PARAMETER (STATUS_INVALID_PARAMETER: a write's check, or pread's EINVAL).
// provenance: wine-informed dlls/ntdll/unix/file.c NtReadFile, NtWriteFile
pub(super) fn overlapped_pos(ctx: &Context, ov: u32, write: bool) -> Option<Result<SeekFrom, u32>> {
    const FILE_WRITE_TO_END_OF_FILE: i64 = -1;
    const FILE_USE_FILE_POINTER_POSITION: i64 = -2;
    (ov != 0).then(|| {
        let raw = Overlapped::new(ctx, ov).offset(ctx) as i64;
        match raw {
            FILE_USE_FILE_POINTER_POSITION => Ok(SeekFrom::Current(0)),
            FILE_WRITE_TO_END_OF_FILE if write => Ok(SeekFrom::End(0)),
            r if r < 0 => Err(87), // ERROR_INVALID_PARAMETER
            r => Ok(SeekFrom::Start(r as u64)),
        }
    })
}

/// Move `file` to where an OVERLAPPED put the I/O (see overlapped_pos): false with the last error
/// set when the offset is invalid or the seek fails.
fn seek_overlapped(
    file: &mut impl Seek,
    pos: Option<Result<SeekFrom, u32>>,
    what: &str,
    h: u32,
) -> bool {
    match pos {
        None => true,
        Some(Err(e)) => {
            super::set_last_error(e);
            false
        }
        Some(Ok(at)) => match file.seek(at) {
            Ok(_) => true,
            Err(err) => {
                log::warn!("{what}({h:#x}) at {at:?}: {err}");
                super::set_last_error(super::io_error_code(&err));
                false
            }
        },
    }
}

/// Complete an overlapped operation: its IO_STATUS_BLOCK (Internal = status, InternalHigh =
/// bytes) and its hEvent signaled, at the end of the file too (Wine 12: NtReadFile/NtWriteFile
/// complete synchronous I/O in the call and set the event; kernel32_push_missing.c).
fn overlapped_done(ctx: &mut Context, handle: u32, ov: u32, status: u32, bytes: u32) {
    let overlapped = Overlapped::new(ctx, ov);
    overlapped.set_result(ctx, status, bytes);
    let event = overlapped.event(ctx);
    // A set low bit of hEvent is the program's "no completion packet" (iocp.rs `completed`);
    // the event, found without the bit, is signaled all the same.
    if event != 0 {
        super::event::signal_event(crate::HANDLE::from_raw(event));
    }
    // A success queues a completion packet: BindIoCompletionCallback's callback (issue 1571).
    // A failure reported by the call itself (end of file) queues none.
    if status == 0 {
        super::iocb::completed(ctx, handle, ov, status, bytes);
    }
}

/// RtlNtStatusToDosError for the statuses kernel32's overlapped I/O completes with. Values from
/// Wine's dlls/ntdll/error.h table; anything else is ERROR_GEN_FAILURE.
pub(crate) fn status_to_error(status: u32) -> u32 {
    match status {
        0 => 0,
        STATUS_PENDING => 997,    // ERROR_IO_PENDING
        0x10b => 745,             // STATUS_NOTIFY_CLEANUP: ERROR_NOTIFY_CLEANUP
        0x10c => 1022,            // STATUS_NOTIFY_ENUM_DIR: ERROR_NOTIFY_ENUM_DIR
        STATUS_END_OF_FILE => 38, // ERROR_HANDLE_EOF
        0xc000_0120 => 995,       // STATUS_CANCELLED: ERROR_OPERATION_ABORTED
        _ => 31,                  // ERROR_GEN_FAILURE
    }
}

/// GetOverlappedResult. File reads and writes here finish inside the call that starts them; a
/// ReadDirectoryChangesW request stays pending until a change, its handle's close or CancelIo,
/// and bWait waits for it: on hEvent, or (hEvent NULL) until its IO_STATUS_BLOCK is written,
/// where Windows waits on the file handle.
// provenance: wine-informed dlls/kernelbase/file.c GetOverlappedResult, GetOverlappedResultEx
#[win32_derive::dllexport]
pub fn GetOverlappedResult(
    ctx: &mut Context,
    hFile: u32,
    lpOverlapped: u32,
    lpNumberOfBytesTransferred: u32,
    bWait: bool,
) -> bool {
    let _ = hFile;
    let overlapped = Overlapped::new(ctx, lpOverlapped);
    let mut status = overlapped.status(ctx);
    if status == STATUS_PENDING {
        if !bWait {
            super::set_last_error(996); // ERROR_IO_INCOMPLETE
            return false;
        }
        // (In this order: a lock request that stops waiting is among the completing ones first.)
        let pending = || lock_waits(lpOverlapped) || super::dirchanges::is_pending(lpOverlapped);
        if pending() {
            let event = overlapped.event(ctx);
            if event != 0 {
                // Wine: GetOverlappedResultEx: WAIT_FAILED is FALSE as the wait left it; any
                // other result but WAIT_OBJECT_0 is FALSE with that result as the last error.
                let ret = super::WaitForSingleObjectEx(
                    ctx,
                    crate::HANDLE::from_raw(event),
                    u32::MAX,
                    false,
                );
                if ret == u32::MAX {
                    return false;
                }
                if ret != 0 {
                    super::set_last_error(ret);
                    return false;
                }
            } else {
                while pending() {
                    super::SleepEx(ctx, 1, false);
                }
            }
            status = overlapped.status(ctx);
        } else if overlapped.status(ctx) != STATUS_PENDING {
            // Another thread completed it since the first look.
            status = overlapped.status(ctx);
        } else {
            // Nothing here completes later: waiting would never end.
            log::warn!("GetOverlappedResult: waiting on an operation left pending");
            crate::faked::faked!(
                "kernel32",
                "GetOverlappedResult(bWait) on a STATUS_PENDING OVERLAPPED: returns at once"
            );
        }
    }
    let bytes = overlapped.transferred(ctx);
    ctx.memory.write::<u32>(lpNumberOfBytesTransferred, bytes);
    // Wine: SetLastError(RtlNtStatusToDosError(status)); !status || status == STATUS_PENDING.
    super::set_last_error(status_to_error(status));
    status == 0 || status == STATUS_PENDING
}

/// Handles currently executing host I/O outside `kernel32::STATE` (and outside `WINAPI_GIL`).
/// Synchronous I/O on the same handle serializes via `lock_io` / `lock_io_for`, while different
/// handles execute concurrently without blocking each other or `WINAPI_GIL`.
struct IoWaitTable {
    handles: std::sync::Mutex<Vec<(u32, bool)>>,
    cv: std::sync::Condvar,
}

static IO_WAITING: IoWaitTable = IoWaitTable {
    handles: std::sync::Mutex::new(Vec::new()),
    cv: std::sync::Condvar::new(),
};
static IO_WAITING_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Reservation of a handle executing host I/O outside `kernel32::STATE` (taken while holding
/// `kernel32::STATE`, dropped before `finish_nolock_io()` parks a suspended caller).
pub(super) struct IoWaiting(u32);

impl IoWaiting {
    pub(super) fn start(h: u32) -> Self {
        IO_WAITING_COUNT.fetch_add(1, std::sync::atomic::Ordering::Release);
        IO_WAITING
            .handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((h, false));
        IoWaiting(h)
    }
}

impl Drop for IoWaiting {
    fn drop(&mut self) {
        let mut wake = false;
        {
            let mut g = IO_WAITING.handles.lock().unwrap_or_else(|e| e.into_inner());
            g.retain(|&(h, waiting)| {
                if h == self.0 {
                    wake |= waiting;
                    false
                } else {
                    true
                }
            });
        }
        IO_WAITING_COUNT.fetch_sub(1, std::sync::atomic::Ordering::Release);
        if wake {
            IO_WAITING.cv.notify_all();
            if !crate::gil::parallel() || crate::gil::has_signal_waiters() {
                crate::gil::signal();
            }
        }
    }
}

/// Reserve handle `h` across a host I/O call when running in multi-threaded parallel mode.
#[inline]
pub(super) fn start_io_wait(h: u32) -> Option<IoWaiting> {
    let h = crate::handle::key_of(h);
    (crate::gil::parallel() && crate::gil::threaded()).then(|| IoWaiting::start(h))
}

#[cfg(test)]
thread_local! {
    static ON_HOST_IO: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_on_host_io(f: impl FnOnce() + 'static) {
    ON_HOST_IO.set(Some(Box::new(f)));
}

#[cfg(test)]
#[inline]
fn run_on_host_io() {
    if let Some(f) = ON_HOST_IO.take() {
        f();
    }
}

/// Run a host file operation with no `kernel32::STATE` lock held. If the caller holds
/// `WINAPI_GIL` (e.g. Turn mode or a GIL-protected builtin such as `ReadFileEx`), release
/// `WINAPI_GIL` uninterruptibly via `gil::blocking_io`; if the caller is `nolock`, run directly.
#[inline]
pub(super) fn host_io<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(test)]
    run_on_host_io();
    if crate::gil::holding_gil() {
        if crate::gil::parallel() {
            crate::gil::blocking_io(f)
        } else {
            f()
        }
    } else {
        f()
    }
}

/// Complete a `nolock` file I/O operation after dropping any `IoWaiting` / `Opening` reservation:
/// if another thread called `SuspendThread` while host I/O was in flight, park now instead of
/// returning to guest code while suspended (par4-astra 772b00ff7).
#[inline]
pub(super) fn finish_nolock_io() {
    if !crate::gil::holding_gil() {
        crate::gil::park_if_suspended();
    }
}

#[cfg(test)]
pub(super) static TEST_WAIT_IO_HOOK: std::sync::Mutex<Option<Box<dyn FnMut() + Send>>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
pub(super) static TEST_CLOSE_AFTER_DUP_HOOK: std::sync::Mutex<Option<Box<dyn FnMut() + Send>>> =
    std::sync::Mutex::new(None);

pub(super) fn wait_io_clear(h: u32) {
    let mut g = IO_WAITING.handles.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let mut found = false;
        for (x, waiting) in g.iter_mut() {
            if *x == h {
                *waiting = true;
                found = true;
            }
        }
        if !found {
            break;
        }
        #[cfg(test)]
        if let Some(cb) = TEST_WAIT_IO_HOOK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            cb();
        }
        g = IO_WAITING.cv.wait(g).unwrap_or_else(|e| e.into_inner());
    }
}

/// The kernel32 lock, once no I/O on handle `h` is in flight: synchronous handle I/O is
/// serialized per handle while other handles proceed concurrently.
pub(crate) fn lock_io(h: u32) -> super::Lock {
    lock_io_for(|_| Some(h))
}

/// Resolve the backing handle again after each wait. A mapping may have been closed or its file
/// moved to a private handle while waiting (par4-astra 5e62ebab2).
pub(super) fn lock_io_for(file: impl Fn(&super::State) -> Option<u32>) -> super::Lock {
    // (I/O is in flight on a file, whichever of its handles started it.)
    let file = |k: &super::State| file(k).map(crate::handle::key_of);
    loop {
        let kernel32 = lock();
        if IO_WAITING_COUNT.load(std::sync::atomic::Ordering::Acquire) == 0 {
            return kernel32;
        }
        let Some(h) = file(&kernel32) else {
            return kernel32;
        };
        let busy = {
            let mut g = IO_WAITING.handles.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, waiting)) = g.iter_mut().find(|(x, _)| *x == h) {
                *waiting = true;
                true
            } else {
                false
            }
        };
        if !busy {
            return kernel32;
        }
        drop(kernel32);
        if crate::gil::holding_gil() {
            crate::gil::blocking(|| wait_io_clear(h));
        } else {
            wait_io_clear(h);
        }
    }
}

/// Read `buf` from `file` outside `kernel32::STATE` (and outside `WINAPI_GIL` in parallel mode),
/// holding an `IoWaiting` reservation for `handle` so same-handle operations serialize while
/// independent handles execute concurrently.
pub(super) fn read_host(
    file: super::event::SharedFile,
    mut kernel32: super::Lock,
    handle: crate::HANDLE,
    buf: &mut [u8],
    allow_fetch: bool,
) -> (usize, Option<std::io::Error>) {
    fn fill(file: &mut host::fs::File, buf: &mut [u8], total: &mut usize) -> std::io::Result<()> {
        while let Some(rest) = buf.get_mut(*total..).filter(|r| !r.is_empty()) {
            match file.read(rest)? {
                0 => break,
                n => *total += n,
            }
        }
        Ok(())
    }

    let mut total = 0;
    if crate::gil::parallel() {
        let waiting = start_io_wait(handle.to_raw());
        drop(kernel32);
        let result = host_io(|| fill(&mut file.get(), buf, &mut total));
        drop(waiting);
        finish_nolock_io();
        return (total, result.err());
    }
    if allow_fetch && crate::gil::threaded() {
        while let Some(rest) = buf.get_mut(total..).filter(|r| !r.is_empty()) {
            let want = rest.len();
            match host::fs::local_only(|| file.get().read(rest)) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(err) if host::fs::would_wait(&err) => {
                    let fetch = file.get().fetch_for(want);
                    let waiting = IoWaiting::start(crate::handle::key_of(handle.to_raw()));
                    drop(kernel32);
                    crate::gil::blocking_io(|| host::fs::fetch(&fetch));
                    kernel32 = lock();
                    drop(waiting);
                    if !matches!(kernel32.objects.get(handle), Some(Object::File(_))) {
                        crate::faked::faked!(
                            "kernel32",
                            "ReadFile: the handle went while the read waited for a download; returns what was read"
                        );
                        break;
                    }
                    let result = fill(&mut file.get(), buf, &mut total);
                    drop(kernel32);
                    return (total, result.err());
                }
                Err(err) => {
                    drop(kernel32);
                    return (total, Some(err));
                }
            }
        }
        drop(kernel32);
        return (total, None);
    }
    let result = fill(&mut file.get(), buf, &mut total);
    drop(kernel32);
    (total, result.err())
}

// provenance: wine-informed dlls/kernelbase/file.c ReadFile
#[win32_derive::dllexport(nolock)]
pub fn ReadFile(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lpBuffer: Ptr<u8>,
    nNumberOfBytesToRead: u32,
    lpNumberOfBytesRead: Ptr<u32>,
    lpOverlapped: Ptr<()>,
) -> bool {
    // provenance: wine-informed dlls/kernelbase/file.c ReadFile
    // Wine: *result is 0 first; with an OVERLAPPED the read is at its Offset/OffsetHigh and its
    // Internal/InternalHigh are the IO_STATUS_BLOCK (handles here are synchronous, so the read
    // completes in the call: see overlapped_done).
    if lpNumberOfBytesRead.addr != 0 {
        let _ = lpNumberOfBytesRead.write(&mut ctx.memory, 0);
    }
    if let Some(r) = super::pipe::pipe_read(
        ctx,
        hFile,
        lpBuffer.addr,
        nNumberOfBytesToRead,
        lpNumberOfBytesRead.addr,
    ) {
        return r;
    }
    if let Some(r) = super::mailslot::mailslot_read(
        ctx,
        hFile,
        lpBuffer.addr,
        nNumberOfBytesToRead,
        lpNumberOfBytesRead.addr,
    ) {
        // Completed in the call: an overlapped read's OVERLAPPED and event say so.
        if let (Some(n), true) = (r, lpOverlapped.addr != 0) {
            overlapped_done(ctx, hFile.to_raw(), lpOverlapped.addr, 0, n);
        }
        return r.is_some();
    }
    let offset = overlapped_pos(ctx, lpOverlapped.addr, false);
    let mut kernel32 = lock_io(hFile.to_raw());
    if matches!(kernel32.objects.get(hFile), Some(Object::Nul(_))) {
        drop(kernel32);
        if !super::vprot::range_allows(lpBuffer.addr, nNumberOfBytesToRead, true) {
            super::set_last_error(998); // ERROR_NOACCESS
            return false;
        }
        if crate::guest::bytes_mut(
            &mut ctx.memory,
            lpBuffer.addr,
            nNumberOfBytesToRead as usize,
        )
        .is_none()
        {
            crate::guest::bad_pointer("ReadFile", lpBuffer.addr);
            return false;
        }
        if lpOverlapped.addr != 0 {
            let eof = nNumberOfBytesToRead != 0;
            overlapped_done(
                ctx,
                hFile.to_raw(),
                lpOverlapped.addr,
                if eof { STATUS_END_OF_FILE } else { 0 },
                0,
            );
            if eof {
                super::set_last_error(38); // ERROR_HANDLE_EOF
                return false;
            }
        }
        return true;
    }
    let Some(Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if matches!(kernel32.objects.get(hFile), Some(Object::Socket(_))) {
            drop(kernel32);
            crate::faked::faked!(
                "kernel32",
                "ReadFile on a socket: fails, ERROR_NOT_SUPPORTED (Windows reads from the socket)"
            );
            super::set_last_error(50); // ERROR_NOT_SUPPORTED
            return false;
        }
        log::warn!("ReadFile({hFile:?}): unknown handle");
        drop(kernel32);
        // Wine: Nt*File on a handle that isn't a file: STATUS_INVALID_HANDLE.
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    if !file_access_allows(hFile.to_raw(), false) {
        return false; // (its error set)
    }
    let file = file.clone();
    // Wine: dlls/kernelbase/file.c ReadFile -> NtReadFile, whose check of the user buffer fails
    // the call with STATUS_ACCESS_VIOLATION (ERROR_NOACCESS) for memory the process can't write.
    if !super::vprot::range_allows(lpBuffer.addr, nNumberOfBytesToRead, true) {
        drop(kernel32);
        super::set_last_error(998); // ERROR_NOACCESS (kernel32 tests file.c 3538-3584)
        return false;
    }
    let Some(buf) = crate::guest::bytes_mut(
        &mut ctx.memory,
        lpBuffer.addr,
        nNumberOfBytesToRead as usize,
    ) else {
        drop(kernel32);
        crate::guest::bad_pointer("ReadFile", lpBuffer.addr);
        return false;
    };
    if offset.is_some() && !seek_overlapped(&mut *file.get(), offset, "ReadFile", hFile.to_raw()) {
        return false;
    }
    if nNumberOfBytesToRead != 0 {
        runtime::tso_bulk_release();
    }
    let (total, err) = read_host(file, kernel32, hFile, buf, true);
    if let Some(err) = err {
        log::warn!("ReadFile({hFile:?}): {err}");
        return false;
    }
    if total != 0 {
        // Order the bulk guest-buffer writes before completion stores (*lpNumberOfBytesRead,
        // overlapped event, or subsequent guest flags).
        runtime::tso_bulk_release();
    }
    crate::idle::progress(crate::idle::Progress::Read);
    if lpOverlapped.addr != 0 {
        // Wine: reading nothing at the end of the file is STATUS_END_OF_FILE, which an
        // overlapped read reports (ERROR_HANDLE_EOF) and a plain one doesn't.
        let eof = total == 0 && nNumberOfBytesToRead != 0;
        overlapped_done(
            ctx,
            hFile.to_raw(),
            lpOverlapped.addr,
            if eof { STATUS_END_OF_FILE } else { 0 },
            total as u32,
        );
        if eof {
            super::set_last_error(38); // ERROR_HANDLE_EOF
            return false;
        }
    }
    // Wine: ReadFile stores *result when result isn't NULL (a bad one faults: guest::bad_pointer).
    if lpNumberOfBytesRead.addr != 0
        && lpNumberOfBytesRead
            .write(&mut ctx.memory, total as u32)
            .is_none()
    {
        crate::guest::bad_pointer("ReadFile", lpNumberOfBytesRead.addr);
        return false;
    }
    true
}

// provenance: wine-informed dlls/kernelbase/file.c WriteFile
#[win32_derive::dllexport(nolock)]
pub fn WriteFile(
    ctx: &mut Context,
    hFile: u32,
    lpBuffer: Ptr<u8>,
    nNumberOfBytesToWrite: u32,
    lpNumberOfBytesWritten: Ptr<u32>,
    lpOverlapped: Ptr<()>,
) -> u32 {
    // provenance: wine-informed dlls/kernelbase/file.c WriteFile
    // Wine: with an OVERLAPPED the write is at its Offset/OffsetHigh, and Internal/InternalHigh
    // receive the status and the count (see ReadFile).
    let offset = overlapped_pos(ctx, lpOverlapped.addr, true);
    // Wine: dlls/kernelbase/file.c WriteFile: `if (result) *result = 0;` before NtWriteFile, so
    // a failed write reports 0 bytes (kernel32 tests file.c 3519-3536).
    if lpNumberOfBytesWritten.addr != 0 {
        let _ = lpNumberOfBytesWritten.write(&mut ctx.memory, 0);
    }
    // Wine: dlls/kernelbase/file.c WriteFile -> NtWriteFile: a buffer the process can't read
    // fails the call with STATUS_ACCESS_VIOLATION (ERROR_NOACCESS); *result is stored when
    // result isn't NULL (a bad one faults: guest::bad_pointer).
    let written = |ctx: &mut Context| -> u32 {
        if lpNumberOfBytesWritten.addr != 0
            && lpNumberOfBytesWritten
                .write(&mut ctx.memory, nNumberOfBytesToWrite)
                .is_none()
        {
            crate::guest::bad_pointer("WriteFile", lpNumberOfBytesWritten.addr);
            return 0;
        }
        1
    };
    if crate::guest::bytes(&ctx.memory, lpBuffer.addr, nNumberOfBytesToWrite as usize).is_none() {
        crate::guest::bad_pointer("WriteFile", lpBuffer.addr);
        return 0;
    }
    if hFile == STDOUT_HFILE || hFile == STDERR_HFILE {
        if let Some(buf) =
            crate::guest::bytes(&ctx.memory, lpBuffer.addr, nNumberOfBytesToWrite as usize)
        {
            host::host().console_write(buf);
            // With a console, its screen buffer gets the bytes too (Wine: WriteFile on a
            // console handle is WriteConsoleA, kernelbase/file.c WriteFile -> console.c).
            let buf = buf.to_vec();
            if nNumberOfBytesToWrite != 0 {
                runtime::tso_bulk_acquire();
            }
            super::console::write_file(hFile, &buf);
        }
        return written(ctx);
    }
    if super::console::is_created_buffer(hFile) {
        if let Some(buf) =
            crate::guest::bytes(&ctx.memory, lpBuffer.addr, nNumberOfBytesToWrite as usize)
        {
            let buf = buf.to_vec();
            if nNumberOfBytesToWrite != 0 {
                runtime::tso_bulk_acquire();
            }
            super::console::write_file(hFile, &buf);
        }
        return written(ctx);
    }

    if let Some(r) = super::pipe::pipe_write(
        ctx,
        crate::HANDLE::from_raw(hFile),
        lpBuffer.addr,
        nNumberOfBytesToWrite,
        lpNumberOfBytesWritten.addr,
    ) {
        return r as u32;
    }
    if let Some(r) = super::mailslot::mailslot_write(
        ctx,
        crate::HANDLE::from_raw(hFile),
        lpBuffer.addr,
        nNumberOfBytesToWrite,
        lpNumberOfBytesWritten.addr,
    ) {
        // Completed in the call: an overlapped write's OVERLAPPED and event say so.
        if let (Some(n), true) = (r, lpOverlapped.addr != 0) {
            overlapped_done(ctx, hFile, lpOverlapped.addr, 0, n);
        }
        return r.is_some() as u32;
    }
    if !write_file_at(ctx, hFile, lpBuffer.addr, nNumberOfBytesToWrite, offset) {
        return 0; // (its error set)
    }
    if lpOverlapped.addr != 0 {
        overlapped_done(ctx, hFile, lpOverlapped.addr, 0, nNumberOfBytesToWrite);
    }
    written(ctx)
}

/// The write to a file (or NUL) handle that WriteFile and WriteFileEx make: the `len` bytes at
/// `buffer` (checked readable by the caller), at `offset` (overlapped_pos), with the file's
/// views and change notification. False with the last error set.
pub(super) fn write_file_at(
    ctx: &mut Context,
    hFile: u32,
    buffer: u32,
    len: u32,
    offset: Option<Result<SeekFrom, u32>>,
) -> bool {
    let kernel32 = lock_io(hFile);
    if matches!(
        kernel32.objects.get(crate::HANDLE::from_raw(hFile)),
        Some(Object::Nul(_))
    ) {
        drop(kernel32);
        if !super::vprot::range_allows(buffer, len, false) {
            super::set_last_error(1784); // ERROR_INVALID_USER_BUFFER
            return false;
        }
        return true;
    }
    let Some(Object::File(file)) = kernel32.objects.get(crate::HANDLE::from_raw(hFile)) else {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if matches!(
            kernel32.objects.get(crate::HANDLE::from_raw(hFile)),
            Some(Object::Socket(_))
        ) {
            drop(kernel32);
            crate::faked::faked!(
                "kernel32",
                "WriteFile on a socket: fails, ERROR_NOT_SUPPORTED (Windows writes to the socket)"
            );
            super::set_last_error(50); // ERROR_NOT_SUPPORTED
            return false;
        }
        log::warn!("WriteFile({hFile:x}): unknown handle");
        drop(kernel32);
        // Wine: Nt*File on a handle that isn't a file: STATUS_INVALID_HANDLE.
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    if !file_access_allows(hFile, true) {
        return false; // (its error set)
    }
    // Wine: dlls/ntdll/unix/file.c NtWriteFile: virtual_check_buffer_for_read fails,
    // STATUS_INVALID_USER_BUFFER (kernel32 tests file.c 3512-3536).
    if !super::vprot::range_allows(buffer, len, false) {
        drop(kernel32);
        super::set_last_error(1784); // ERROR_INVALID_USER_BUFFER
        return false;
    }
    let Some(buf) = crate::guest::bytes(&ctx.memory, buffer, len as usize) else {
        return false; // (checked above)
    };
    let echo = ECHO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&crate::handle::key_of(hFile));
    let file = file.clone();
    let waiting = start_io_wait(hFile);
    drop(kernel32);
    if echo {
        host::host().console_write(buf);
    }
    let mut end = None;
    let res = host_io(|| {
        let mut f = file.get();
        if offset.is_some() && !seek_overlapped(&mut *f, offset, "WriteFile", hFile) {
            return Err(None);
        }
        f.write_all(buf).map_err(Some)?;
        // (After the write: a view that is made meanwhile read the file before it, or is known.)
        if super::vista::has_writable_views() {
            end = f.stream_position().ok();
        }
        Ok::<(), Option<std::io::Error>>(())
    });
    // The file's views show what was written (Wine run kernel32_view_set_back.c,
    // kernel32/testdata/view_set_back.wine.txt), before another write to the handle can start: the
    // later one's bytes are then in both.
    if res.is_ok()
        && let Some(end) = end
        && let Some(path) = handle_path(hFile)
    {
        let start = end.saturating_sub(u64::from(len));
        let written = (buffer, len);
        super::vista::show_in_views(&mut ctx.memory, &path, start, written);
    }
    drop(waiting);
    finish_nolock_io();
    match res {
        Ok(()) => {
            if len != 0 {
                runtime::tso_bulk_acquire();
            }
            if len != 0 {
                use super::change::*;
                notify_handle(
                    hFile,
                    FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE,
                );
                super::dirchanges::deliver(ctx);
            }
            true
        }
        Err(Some(err)) => {
            log::warn!("WriteFile({hFile:x}): {err}");
            false
        }
        Err(None) => false,
    }
}

// provenance: wine-informed dlls/kernelbase/file.c SetFilePointer
#[win32_derive::dllexport(nolock)]
pub fn SetFilePointer(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lDistanceToMove: i32,
    lpDistanceToMoveHigh: Ptr<i32>,
    dwMoveMethod: Result<MoveMethod, u32>,
) -> u32 {
    let Ok(dwMoveMethod) = dwMoveMethod else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return INVALID_SET_FILE_POINTER;
    };
    // Wine: dlls/kernelbase/file.c SetFilePointer reads and stores *highword when highword
    // isn't NULL (a bad one faults: guest::bad_pointer).
    let distance = if lpDistanceToMoveHigh.addr != 0 {
        let Some(high) = lpDistanceToMoveHigh.read(&ctx.memory) else {
            crate::guest::bad_pointer("SetFilePointer", lpDistanceToMoveHigh.addr);
            return INVALID_SET_FILE_POINTER;
        };
        ((high as i64) << 32) | (lDistanceToMove as u32 as i64)
    } else {
        lDistanceToMove as i64
    };
    let kernel32 = lock_io(hFile.to_raw());
    if matches!(kernel32.objects.get(hFile), Some(Object::Nul(_))) {
        drop(kernel32);
        if lpDistanceToMoveHigh.addr != 0
            && lpDistanceToMoveHigh.write(&mut ctx.memory, 0).is_none()
        {
            crate::guest::bad_pointer("SetFilePointer", lpDistanceToMoveHigh.addr);
            return INVALID_SET_FILE_POINTER;
        }
        return 0;
    }
    let Some(Object::File(file)) = kernel32.objects.get(hFile) else {
        log::warn!("SetFilePointer({hFile:?}): unknown handle");
        drop(kernel32);
        // Wine: Nt*File on a handle that isn't a file: STATUS_INVALID_HANDLE.
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return INVALID_SET_FILE_POINTER;
    };
    let file = file.clone();
    let waiting = start_io_wait(hFile.to_raw());
    drop(kernel32);
    // Wine: SetFilePointerEx works out the new position itself (FILE_CURRENT from the current
    // one, FILE_END from the end of file); one before the start of the file is
    // ERROR_NEGATIVE_SEEK, and the position is left as it was.
    let seek_res = host_io(|| -> Result<u64, Option<std::io::Error>> {
        let mut f = file.get();
        let base = match dwMoveMethod {
            MoveMethod::FILE_BEGIN => Ok(0i64),
            MoveMethod::FILE_CURRENT => f.stream_position().map(|p| p as i64),
            MoveMethod::FILE_END => f.stream_position().and_then(|cur| {
                let len = f.seek(SeekFrom::End(0))?;
                f.seek(SeekFrom::Start(cur))?;
                Ok(len as i64)
            }),
        };
        let target = match base {
            Ok(b) => b.checked_add(distance),
            Err(err) => return Err(Some(err)),
        };
        let Some(target) = target.filter(|&t| t >= 0) else {
            return Err(None);
        };
        f.seek(SeekFrom::Start(target as u64)).map_err(Some)
    });
    drop(waiting);
    finish_nolock_io();
    match seek_res {
        Ok(pos) => {
            // Wine: a position whose low DWORD is INVALID_SET_FILE_POINTER sets the last error
            // to 0, so the caller can tell it from a failure.
            if pos as u32 == INVALID_SET_FILE_POINTER {
                super::set_last_error(0);
            }
            if lpDistanceToMoveHigh.addr != 0
                && lpDistanceToMoveHigh
                    .write(&mut ctx.memory, (pos >> 32) as i32)
                    .is_none()
            {
                crate::guest::bad_pointer("SetFilePointer", lpDistanceToMoveHigh.addr);
                return INVALID_SET_FILE_POINTER;
            }
            pos as u32
        }
        Err(None) => {
            super::set_last_error(131); // ERROR_NEGATIVE_SEEK
            INVALID_SET_FILE_POINTER
        }
        Err(Some(err)) => {
            log::warn!("SetFilePointer({hFile:?}): {err}");
            INVALID_SET_FILE_POINTER
        }
    }
}

// provenance: wine-informed dlls/kernelbase/file.c SetEndOfFile
#[win32_derive::dllexport]
pub fn SetEndOfFile(ctx: &mut Context, hFile: crate::HANDLE) -> bool {
    let mut kernel32 = lock_io(hFile.to_raw());
    let Some(Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        log::warn!("SetEndOfFile({hFile:?}): unknown handle");
        drop(kernel32);
        // Wine: Nt*File on a handle that isn't a file: STATUS_INVALID_HANDLE.
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    let Ok(pos) = file.stream_position() else {
        return false;
    };
    let len = file.seek(std::io::SeekFrom::End(0)).unwrap_or(pos);
    let _ = file.seek(std::io::SeekFrom::Start(pos));
    if let Some(code) = super::k32file3::shrink_refusal(hFile.to_raw(), len, pos) {
        drop(kernel32);
        super::set_last_error(code);
        return false;
    }
    let ok = file.set_len(pos).is_ok();
    drop(kernel32);
    if ok {
        notify_handle(hFile.to_raw(), super::change::FILE_NOTIFY_CHANGE_SIZE);
        super::dirchanges::deliver(ctx);
    }
    ok
}

/// FlushFileBuffers (issue 2250):
/// - a file: its host file flushed;
/// - the console's input: its pending input dropped, as FlushConsoleInputBuffer (kernel32 tests
///   console.c 2692-2697);
/// - a pipe's write end: TRUE at once (faked!: Windows waits until the reader has read what is
///   buffered); its read end: FALSE, ERROR_ACCESS_DENIED (the flush needs FILE_WRITE_DATA or
///   FILE_APPEND_DATA access, which a read end hasn't: Wine ntdll/unix/file.c
///   NtFlushBuffersFileEx's server_get_unix_fd calls);
/// - anything else, a console screen buffer included: FALSE, ERROR_INVALID_HANDLE (console.c
///   2703-2705).
// Wine: dlls/kernelbase/file.c FlushFileBuffers (NtFlushBuffersFile; I/O on a synchronous handle
// is serialized: lock_io); dlls/ntdll/unix/file.c NtFlushBuffersFileEx (non-file handles: the
// server's flush, condrv's IOCTL_CONDRV_FLUSH for console input, server/named_pipe.c
// pipe_end_flush waits for the reader)
#[win32_derive::dllexport(nolock)]
pub fn FlushFileBuffers(ctx: &mut Context, hFile: crate::HANDLE) -> bool {
    if super::console::kind(hFile.to_raw()) == super::console::Kind::Input {
        return super::FlushConsoleInputBuffer(ctx, hFile.to_raw());
    }
    let kernel32 = lock_io(hFile.to_raw());
    match kernel32.objects.get(hFile) {
        Some(Object::File(file)) => {
            let file = file.clone();
            let waiting = start_io_wait(hFile.to_raw());
            drop(kernel32);
            let ok = host_io(|| file.get().flush().is_ok());
            drop(waiting);
            finish_nolock_io();
            ok
        }
        Some(Object::Nul(_)) => true,
        Some(Object::Pipe(p)) if !p.is_write_end() => {
            drop(kernel32);
            super::set_last_error(5); // ERROR_ACCESS_DENIED
            false
        }
        Some(Object::Pipe(_)) => {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "FlushFileBuffers on a pipe: TRUE without waiting for the reader to drain it"
            );
            true
        }
        _ => {
            drop(kernel32);
            super::set_last_error(6); // ERROR_INVALID_HANDLE
            false
        }
    }
}

/// Handles that are open without an object in the handle table: the pseudo-handles -1 to -6
/// (the current process and thread among them; NtClose succeeds for them), the standard handles
/// (STDIN/STDOUT/STDERR_HFILE) and advapi32's process token (OpenProcessToken; Halo closes it).
/// CloseHandle closes them without effect; GetHandleInformation and NtQueryObject find them open.
// Wine: server/handle.c get_handle_obj / close_handle (pseudo-handles), dlls/kernelbase/console.c
pub(crate) fn always_open(raw: u32) -> bool {
    raw >= !5 || std_or_token(raw)
}

/// The standard handles (STDIN/STDOUT/STDERR_HFILE) and advapi32's process token: open, with no
/// object in the handle table.
pub(crate) fn std_or_token(raw: u32) -> bool {
    matches!(raw, STDIN_HFILE | STDOUT_HFILE | STDERR_HFILE) || raw == crate::advapi32::TOKEN_HANDLE
}

// provenance: wine-informed dlls/kernelbase/process.c CloseHandle
// Wine: dlls/kernelbase/process.c CloseHandle (NtClose)
#[win32_derive::dllexport(nolock)]
pub fn CloseHandle(ctx: &mut Context, hObject: crate::HANDLE) -> bool {
    // Wine: CloseHandle turns STD_INPUT/OUTPUT/ERROR_HANDLE (-10, -11, -12) into the standard
    // handle, which it clears; NtClose succeeds for the pseudo-handles -1 to -6 (the current
    // process and thread among them) and fails anything that isn't a handle with
    // STATUS_INVALID_HANDLE, ERROR_INVALID_HANDLE (issue 1145; kernel32 tests actctx.c
    // 2333-2335). The standard handles here have no object and are always open.
    let mut hObject = hObject;
    if let Some(i) = std_slot(hObject.to_raw()) {
        let mut std = STD_HANDLES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = std.get_mut(i) {
            hObject = crate::HANDLE::from_raw(std::mem::take(slot));
        }
    }
    // A handle with its tag bits set closes as the handle without them (the tables below are
    // kept by that value).
    if hObject.to_raw() & 3 != 0 {
        hObject = super::lock().objects.slot(hObject);
    }
    let raw = hObject.to_raw();
    // Wine: server/handle.c close_handle refuses handles with HANDLE_FLAG_PROTECT_FROM_CLOSE.
    if super::handleinfo::get_flags(raw) & 2 != 0 {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if always_open(raw) {
        return true;
    }
    if super::console::close_buffer(raw)
        || super::selfproc::close(raw)
        || crate::advapi32::close_token(raw)
    {
        super::handleinfo::forget_flags(raw);
        return true; // a CreateConsoleScreenBuffer handle, OpenProcess of this process, or advapi32 token
    }
    // Serialize with any in-flight I/O and hold the `kernel32::State` lock from the look at the
    // object's other handles to its removal, so a concurrent `DuplicateHandle` cannot slip in
    // between (H29).
    let k = lock_io(raw);
    // What belongs to the object is kept under its key, what belongs to the handle under `raw`.
    let key = k.objects.resolve(hObject);
    #[cfg(test)]
    if let Some(cb) = TEST_CLOSE_AFTER_DUP_HOOK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        cb();
    }
    // A pending LockFileEx goes with its file's last handle. No source for how it completes: as
    // a cancelled request, so that a wait for it ends. (Under `k`, as while_open adds one.)
    let pending_locks = if k.objects.has_handle(key, Some(hObject)) {
        Vec::new()
    } else {
        take_waiting(key.to_raw())
    };
    let mut deferred = None;
    if !super::event::close_deferred_with(k, hObject, &mut deferred) {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    for request in pending_locks {
        finish_lock(ctx, key.to_raw(), request, 0xc000_0120); // STATUS_CANCELLED
    }
    super::handleinfo::forget_flags(raw);
    if let Some(m) = FILE_ACCESS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        m.remove(&raw);
    }
    // The object's own tables go with the object.
    if lock().objects.object(key).is_none() {
        let key = key.to_raw();
        ECHO.lock().unwrap().retain(|&h| h != key);
        if let Some(m) = FILE_PATHS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            m.remove(&key);
        }
        let del = DELETE_ON_CLOSE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .and_then(|m| m.remove(&key));
        if let Some((real, path)) = del {
            run_delete_on_close(&real, &path);
        }
        super::share::forget(key);
        super::ntquery_file::forget(key);
        // Outstanding directory change requests complete first: their completion packet or
        // BindIoCompletionCallback call needs the port/callback binding iocb::forget drops.
        super::dirchanges::forget(ctx, key);
        super::iocb::forget(key);
    }
    if let Some(file) = deferred {
        host_io(|| drop(file));
        finish_nolock_io();
    }
    true
}

/// Unlink a FILE_FLAG_DELETE_ON_CLOSE file once its last file and mapping references are closed,
/// using wide::delete_file's overlay removal path so any underlying real copy is removed too.
// Wine: server/fd.c inode_destroy, unlink_closed_fd
fn run_delete_on_close(real: &std::path::Path, path: &std::path::Path) {
    let ov_shadow = overlay().and_then(|ov| shadow(ov, initial_cwd(), real));
    if super::wide::unlink_resolved(real, ov_shadow.as_deref(), path).is_ok() {
        super::share::moved(real, None);
    }
    super::change::notify(path, super::change::FILE_NOTIFY_CHANGE_FILE_NAME);
}

/// A mapped file's handle was closed while mappings still hold it: transfer its deferred close
/// state (`DELETE_ON_CLOSE`, `FILE_PATHS`) to the internal kept handle so cleanup runs when the
/// last mapping closes (`finish_mapped_file_close`).
// Wine: server/mapping.c mapping_destroy, server/fd.c inode_destroy
pub(super) fn defer_close_for_mapping(from: u32, to: u32) {
    if let Some(m) = FILE_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        && let Some(path) = m.remove(&from)
    {
        m.insert(to, path);
    }
    if let Some(m) = DELETE_ON_CLOSE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        && let Some(entry) = m.remove(&from)
    {
        m.insert(to, entry);
    }
}

/// Finish close cleanup for a deferred-close file whose last mapping just closed.
// Wine: server/mapping.c mapping_destroy, server/fd.c inode_destroy
pub(super) fn finish_mapped_file_close(kept: u32) {
    if let Some(m) = FILE_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        m.remove(&kept);
    }
    let del = DELETE_ON_CLOSE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|m| m.remove(&kept));
    if let Some((real, path)) = del {
        run_delete_on_close(&real, &path);
    }
    super::share::forget(kept);
}

/// Delete any remaining FILE_FLAG_DELETE_ON_CLOSE files when the process exits.
// Wine: server/process.c process_destroy -> close_handle -> inode_destroy
pub(super) fn flush_delete_on_close() {
    let entries: Vec<_> = DELETE_ON_CLOSE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map(|m| m.drain().map(|(_, v)| v).collect())
        .unwrap_or_default();
    for (real, path) in entries {
        run_delete_on_close(&real, &path);
    }
}

/// Whether DuplicateHandle may give a duplicate of the file handle `src` the access `desired`:
/// not to read or write where the source can't.
// Microsoft: "DuplicateHandle function (handleapi.h)": a file handle made with GENERIC_READ can't
// be duplicated to have both GENERIC_READ and GENERIC_WRITE. (Wine 12 gives such a duplicate:
// testdata/dup_review.wine.txt.)
pub(super) fn may_copy_access(src: u32, desired: u32) -> bool {
    let Some(source) = file_handle_access(src) else {
        return true;
    };
    desired & MAXIMUM_ALLOWED != 0
        || [false, true]
            .iter()
            .all(|&write| access_grants(source, write) || !access_grants(desired, write))
}

/// DuplicateHandle's handle `dup` of the file handle `src`: its access is `desired`, or the
/// source's (DUPLICATE_SAME_ACCESS, None).
pub(super) fn copy_access(src: u32, dup: u32, desired: Option<u32>) {
    let mut guard = FILE_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    let access = desired.or_else(|| guard.as_ref().and_then(|m| m.get(&src)).copied());
    if let Some(access) = access {
        guard
            .get_or_insert_with(Default::default)
            .insert(dup, access);
    }
}

// Wine: dlls/kernelbase/file.c DeleteFileA -> DeleteFileW: FALSE with the last error set
// (ERROR_FILE_NOT_FOUND for a missing file; kernel32 path.c test_GetTempFileNameA checks it).
#[win32_derive::dllexport]
pub fn DeleteFileA(ctx: &mut Context, lpFileName: Ptr<u8>) -> bool {
    if super::wide::null_path(lpFileName.addr) {
        return false;
    }
    let name = ctx.memory.read_str(lpFileName.addr);
    match super::wide::delete_file(&name) {
        Ok(path) => {
            super::change::notify(&path, super::change::FILE_NOTIFY_CHANGE_FILE_NAME);
            super::dirchanges::deliver(ctx);
            true
        }
        Err(err) => {
            super::set_last_error(super::io_error_code(&err));
            false
        }
    }
}

// provenance: wine-informed dlls/kernelbase/file.c GetFileType
/// GetFileType. STD_INPUT/OUTPUT/ERROR_HANDLE (-10, -11, -12) stand for the standard handle
/// they name. The console's handles (the standard ones and CreateConsoleScreenBuffer's) are
/// FILE_TYPE_CHAR, a file FILE_TYPE_DISK, a pipe end FILE_TYPE_PIPE. A mailslot is
/// FILE_TYPE_UNKNOWN with last error NO_ERROR. Any other handle (a mapping, mutex, thread or
/// process, the -1/-2 pseudo-handles, NULL, a closed or never-opened number) is
/// FILE_TYPE_UNKNOWN with ERROR_INVALID_HANDLE (issue 2735).
// Wine: dlls/kernelbase/file.c GetFileType (3324-3327: the STD_* values through GetStdHandle;
// NtQueryVolumeInformationFile(FileFsDeviceInformation) fails for a handle that isn't a file's,
// STATUS_INVALID_HANDLE or STATUS_OBJECT_TYPE_MISMATCH, both ERROR_INVALID_HANDLE; console
// devices FILE_TYPE_CHAR, named pipes FILE_TYPE_PIPE, the rest FILE_TYPE_DISK). Windows'
// answers from kernel32 tests file.c test_GetFileType 3285-3372: a file mapping is UNKNOWN with
// ERROR_INVALID_HANDLE (3323-3345, todo_wine) and a mailslot UNKNOWN with NO_ERROR (3347-3353,
// todo_wine): Microsoft's behaviour is followed where Wine's differs.
#[win32_derive::dllexport]
pub fn GetFileType(_ctx: &mut Context, hFile: u32) -> u32 /* FILE_TYPE */ {
    const FILE_TYPE_UNKNOWN: u32 = 0x0;
    const FILE_TYPE_DISK: u32 = 0x1;
    const FILE_TYPE_CHAR: u32 = 0x2;
    const FILE_TYPE_PIPE: u32 = 0x3;
    let hFile = match std_slot(hFile) {
        Some(i) => STD_HANDLES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(i)
            .copied()
            .unwrap_or(0),
        None => hFile,
    };
    if matches!(hFile, STDIN_HFILE | STDOUT_HFILE | STDERR_HFILE)
        || super::console::is_created_buffer(hFile)
    {
        return FILE_TYPE_CHAR;
    }
    match lock().objects.get(crate::HANDLE::from_raw(hFile)) {
        Some(Object::File(_)) => return FILE_TYPE_DISK,
        Some(Object::Nul(_)) => return FILE_TYPE_CHAR,
        Some(Object::Pipe(_)) => return FILE_TYPE_PIPE,
        #[cfg(all(unix, not(target_family = "wasm")))]
        Some(Object::Socket(_)) => return FILE_TYPE_PIPE,
        Some(Object::Mailslot(_)) => {
            super::set_last_error(0); // NO_ERROR
            return FILE_TYPE_UNKNOWN;
        }
        _ => {}
    }
    log::warn!("GetFileType({hFile:#x}): not a file, pipe or console handle");
    super::set_last_error(6); // ERROR_INVALID_HANDLE
    FILE_TYPE_UNKNOWN
}

#[win32_derive::dllexport]
pub fn SetHandleCount(_ctx: &mut Context, uNumber: u32) -> u32 {
    // "For Windows Win32 systems, this API has no effect."
    uNumber
}

#[win32_derive::dllexport]
pub fn GetCurrentDirectoryA(ctx: &mut Context, nBufferLength: u32, lpBuffer: Ptr<u8>) -> u32 {
    let path = current_dir_win();
    let bytes = path.as_bytes();
    if (nBufferLength as usize) < bytes.len() + 1 {
        return bytes.len() as u32 + 1;
    }
    // Wine: dlls/kernelbase/file.c GetCurrentDirectoryA stores the string (a bad pointer faults: guest::bad_pointer).
    if !crate::guest::write_cstr(&mut ctx.memory, lpBuffer.addr, bytes) {
        crate::guest::bad_pointer("GetCurrentDirectoryA", lpBuffer.addr);
        return 0;
    }
    bytes.len() as u32
}

// Wine: dlls/kernelbase/file.c SetCurrentDirectoryA
#[win32_derive::dllexport]
pub fn SetCurrentDirectoryA(ctx: &mut Context, lpPathName: Ptr<u8>) -> bool {
    if super::wide::null_directory(lpPathName.addr) {
        return false;
    }
    let name = ctx.memory.read_str(lpPathName.addr);
    super::wide::set_current_directory(&name, "SetCurrentDirectoryA")
}

/// State of an in-progress FindFirstFile/FindNextFile iteration.
pub struct FindHandle {
    pub entries: Vec<FindEntry>,
    pub index: usize,
}

pub struct FindEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    /// Creation, last access and last write, as GetFileTime reports them (ftime.rs).
    pub times: [u64; 3],
    /// The 8.3 short name (cAlternateFileName, shortname.rs); empty for a name that is a legal
    /// 8.3 name already, and for "." and "..".
    pub alt: String,
}

/// A FILETIME as WIN32_FIND_DATA's two DWORDs (low, high).
pub(super) fn filetime_words(t: u64) -> [u32; 2] {
    [t as u32, (t >> 32) as u32]
}

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct WIN32_FIND_DATAA {
    dwFileAttributes: u32,
    ftCreationTime: [u32; 2],
    ftLastAccessTime: [u32; 2],
    ftLastWriteTime: [u32; 2],
    nFileSizeHigh: u32,
    nFileSizeLow: u32,
    dwReserved0: u32,
    dwReserved1: u32,
    cFileName: [u8; 260],
    cAlternateFileName: [u8; 14],
    _pad: [u8; 2],
}

fn find_data(entry: &FindEntry) -> WIN32_FIND_DATAA {
    let mut cFileName = [0u8; 260];
    let name = entry.name.as_bytes();
    let len = name.len().min(259);
    cFileName[..len].copy_from_slice(&name[..len]);
    WIN32_FIND_DATAA {
        // provenance: wine-informed dlls/ntdll/unix/file.c get_file_info
        // A regular file is FILE_ATTRIBUTE_ARCHIVE, as GetFileAttributes reports it (issue 0634).
        dwFileAttributes: if entry.is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_ARCHIVE
        },
        ftCreationTime: filetime_words(entry.times[0]),
        ftLastAccessTime: filetime_words(entry.times[1]),
        ftLastWriteTime: filetime_words(entry.times[2]),
        nFileSizeHigh: (entry.size >> 32) as u32,
        nFileSizeLow: entry.size as u32,
        dwReserved0: 0,
        dwReserved1: 0,
        cFileName,
        cAlternateFileName: alt_name(&entry.alt),
        _pad: [0; 2],
    }
}

/// WIN32_FIND_DATAA's cAlternateFileName: the short name (ASCII, at most 12 characters), NUL
/// terminated. Wine: dlls/kernelbase/file.c FindNextFileW copies the directory entry's ShortName
/// (FindFirstFileA converts it, FILE_name_WtoA).
fn alt_name(alt: &str) -> [u8; 14] {
    let mut out = [0u8; 14];
    for (slot, b) in out.iter_mut().zip(alt.bytes().take(13)) {
        *slot = b;
    }
    out
}

// provenance: wine-informed dlls/kernelbase/file.c FindFirstFileExA
/// Store a WIN32_FIND_DATAA as Wine's A functions do: the fixed fields, then cFileName and
/// cAlternateFileName each converted with its terminator only (FILE_name_WtoA), so the
/// caller's bytes after each NUL stay (issue 0634). False if the memory faults.
fn write_find_data(ctx: &mut Context, addr: u32, data: &WIN32_FIND_DATAA) -> bool {
    use zerocopy::IntoBytes;
    let bytes = data.as_bytes();
    let name_at = std::mem::offset_of!(WIN32_FIND_DATAA, cFileName);
    let alt_at = std::mem::offset_of!(WIN32_FIND_DATAA, cAlternateFileName);
    let upto_nul = |field: &[u8]| -> Vec<u8> {
        let n = field
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(field.len().saturating_sub(1));
        field.get(..=n).unwrap_or(field).to_vec()
    };
    let head = bytes.get(..name_at).unwrap_or(bytes);
    let name = upto_nul(&data.cFileName);
    let alt = upto_nul(&data.cAlternateFileName);
    crate::guest::write_bytes(&mut ctx.memory, addr, head)
        && crate::guest::write_bytes(&mut ctx.memory, addr.wrapping_add(name_at as u32), &name)
        && crate::guest::write_bytes(&mut ctx.memory, addr.wrapping_add(alt_at as u32), &alt)
}

/// Match a DOS wildcard pattern (* and ?) against a name, ignoring case.
/// Iterative rather than recursive: on a mismatch we only ever back up to the
/// most recent `*`, which keeps a pattern like `*a*a*a*b` linear instead of
/// exponential in the length of the name.
fn wildcard_match(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    // Where to resume from if the current guess for how much `*` ate fails.
    let mut star: Option<(usize, usize)> = None;
    loop {
        match (pattern.get(p), name.get(n)) {
            (Some(b'*'), _) => {
                p += 1;
                star = Some((p, n));
            }
            (Some(b'?'), Some(_)) => {
                p += 1;
                n += 1;
            }
            (Some(&pc), Some(&nc)) if pc.eq_ignore_ascii_case(&nc) => {
                p += 1;
                n += 1;
            }
            (None, None) => return true,
            _ => match star {
                // Let the last `*` eat one more character and try again.
                Some((star_p, star_n)) if star_n < name.len() => {
                    p = star_p;
                    n = star_n + 1;
                    star = Some((star_p, n));
                }
                _ => return false,
            },
        }
    }
}

// Wine: dlls/kernel32/tests/file.c test_FindFirstFileA
#[win32_derive::dllexport]
pub fn FindFirstFileA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    lpFindFileData: Ptr<WIN32_FIND_DATAA>,
) -> crate::HANDLE {
    find_first_a(ctx, lpFileName, lpFindFileData, false)
}

/// FindFirstFileA, and FindFirstFileExA at `basic` FindExInfoBasic (find_first_w has the W
/// pair): no entry of that search has a cAlternateFileName.
pub(super) fn find_first_a(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    lpFindFileData: Ptr<WIN32_FIND_DATAA>,
    basic: bool,
) -> crate::HANDLE {
    if super::wide::null_path(lpFileName.addr) {
        return crate::HANDLE::invalid();
    }
    let pattern = ctx.memory.read_str(lpFileName.addr);
    let mut entries = find_entries(&pattern);
    if basic {
        for e in &mut entries {
            e.alt.clear();
        }
    }
    log::debug!("FindFirstFile({pattern:?}): {} entries", entries.len());
    let Some(first) = entries.first() else {
        return crate::HANDLE::invalid();
    };
    // Wine: dlls/kernelbase/file.c FindFirstFileExW stores *data (a bad pointer faults:
    // guest::bad_pointer).
    if !write_find_data(ctx, lpFindFileData.addr, &find_data(first)) {
        crate::guest::bad_pointer("FindFirstFileA", lpFindFileData.addr);
        return crate::HANDLE::invalid();
    }
    lock()
        .objects
        .add(Object::FindHandle(FindHandle { entries, index: 1 }))
}

// provenance: wine-informed dlls/kernelbase/file.c fixup_mask (lines 1261-1280)
/// A FindFirstFile pattern made into NtQueryDirectoryFile's mask, as Wine does: trailing dots
/// and spaces are dropped; a "." before "*" or "?" becomes DOS_DOT ('"'), every other "?"
/// DOS_QM ('>'); a pattern that ended in "." with a last "*" makes it DOS_STAR ('<').
// provenance: wine-port dlls/kernelbase/file.c fixup_mask (LGPL-2.1-or-later)
// Wine: dlls/kernelbase/file.c:1261-1280 fixup_mask
fn fixup_mask(pattern: &str) -> Vec<char> {
    let mut m: Vec<char> = pattern.chars().collect();
    let no_ext = m.last() == Some(&'.');
    while matches!(m.last(), Some('.' | ' ')) {
        m.pop();
    }
    for i in 0..m.len() {
        let next = m.get(i.wrapping_add(1)).copied();
        match m.get_mut(i) {
            Some(c @ '.') if matches!(next, Some('*' | '?')) => *c = '"',
            Some(c @ '?') => *c = '>',
            _ => {}
        }
    }
    if no_ext && let Some(c @ '*') = m.last_mut() {
        *c = '<';
    }
    m
}

// provenance: wine-port dlls/ntdll/unix/file.c is_wildcard (LGPL-2.1-or-later)
fn is_wildcard(c: char) -> bool {
    matches!(c, '*' | '?' | '>' | '<' | '"')
}

fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}

/// A name part against a fixed-up mask, case-insensitively (Windows' default).
// provenance: wine-port dlls/ntdll/unix/file.c match_filename_part (LGPL-2.1-or-later)
// Wine: dlls/ntdll/unix/file.c:1135-1225 match_filename_part, line by line.
fn match_filename_part(name: &[char], mask: &[char]) -> bool {
    let (mut n, mut m) = (0, 0);
    while let (Some(&nc), Some(&mc)) = (name.get(n), mask.get(m)) {
        match mc {
            '*' => {
                m = m.saturating_add(1);
                while mask.get(m) == Some(&'*') {
                    m = m.saturating_add(1);
                }
                let Some(&next) = mask.get(m) else {
                    return true; // the rest of the mask is all '*'
                };
                let c = if next == '"' { '.' } else { next };
                while n < name.len() {
                    if !is_wildcard(c) {
                        while name.get(n).is_some_and(|&x| upper(x) != upper(c)) {
                            n = n.saturating_add(1);
                        }
                    }
                    if match_filename_part(
                        name.get(n..).unwrap_or(&[]),
                        mask.get(m..).unwrap_or(&[]),
                    ) {
                        return true;
                    }
                    n = n.saturating_add(1);
                }
            }
            '<' => {
                m = m.saturating_add(1);
                let mut had_dot = false;
                while n < name.len() {
                    let mut next_dot = n;
                    while name.get(next_dot).is_some_and(|&x| x != '.') {
                        next_dot = next_dot.saturating_add(1);
                    }
                    if next_dot == name.len() && had_dot {
                        break;
                    }
                    if next_dot < name.len() {
                        had_dot = true;
                        next_dot = next_dot.saturating_add(1);
                    }
                    if let Some(&next) = mask.get(m) {
                        let c = if next == '"' { '.' } else { next };
                        while n < next_dot {
                            if !is_wildcard(c) {
                                while n < next_dot
                                    && name.get(n).is_some_and(|&x| upper(x) != upper(c))
                                {
                                    n = n.saturating_add(1);
                                }
                            }
                            if match_filename_part(
                                name.get(n..).unwrap_or(&[]),
                                mask.get(m..).unwrap_or(&[]),
                            ) {
                                return true;
                            }
                            n = n.saturating_add(1);
                        }
                    }
                    n = next_dot;
                }
                // Wine's `break` here leaves the switch, not the outer loop: the name's last
                // part is then matched against the rest of the mask ("<<" finds "a.a").
            }
            '?' => {
                m = m.saturating_add(1);
                n = n.saturating_add(1);
            }
            '>' => {
                m = m.saturating_add(1);
                if nc == '.' {
                    while mask.get(m) == Some(&'>') {
                        m = m.saturating_add(1);
                    }
                    if m == mask.len() {
                        n = n.saturating_add(1);
                    }
                } else {
                    n = n.saturating_add(1);
                }
            }
            _ => {
                let c = if mc == '"' { '.' } else { mc };
                if upper(c) != upper(nc) {
                    return false;
                }
                m = m.saturating_add(1);
                n = n.saturating_add(1);
            }
        }
    }
    while matches!(mask.get(m), Some('*' | '<' | '"' | '>')) {
        m = m.saturating_add(1);
    }
    n == name.len() && m == mask.len()
}

/// A name against a FindFirstFile pattern, as Windows matches it (Wine's fixup_mask, then
/// NtQueryDirectoryFile's match_filename): "*.*" and "name.*" find names without an extension
/// (Halo lists its profiles with "savegames\*.*": the profile directory "New001" has no dot),
/// "*." finds only those, "ab??" finds "ab", and a trailing dot is dropped ("New001." finds
/// "New001").
// provenance: wine-port dlls/ntdll/unix/file.c match_filename (LGPL-2.1-or-later)
// Wine: dlls/ntdll/unix/file.c:1233-1240 match_filename (".." is matched as ".")
pub(super) fn dos_match(pattern: &str, name: &str) -> bool {
    let mask = fixup_mask(pattern);
    let mut name: Vec<char> = name.chars().collect();
    if name == ['.', '.'] {
        name.truncate(1);
    }
    match_filename_part(&name, &mask)
}

/// The directory entries a FindFirstFile pattern matches, sorted by name.
pub(crate) fn find_entries(pattern: &str) -> Vec<FindEntry> {
    if let Some(device) = super::k32file3::device_entries(pattern) {
        return device;
    }
    let pattern = pattern.replace('\\', "/");
    let (dir, file_pattern) = match pattern.rfind('/') {
        // "C:\name": the root's entries ("C:" alone is the drive's current directory).
        Some(2) if pattern.as_bytes()[1] == b':' => (&pattern[..3], &pattern[3..]),
        // "\name": the current drive's root ("" would be the current directory).
        Some(0) => ("/", pattern.get(1..).unwrap_or("")),
        Some(pos) => (&pattern[..pos], &pattern[pos + 1..]),
        // "D:*.*": the drive's current directory, "*.*" (issues 1245, 1249).
        None if drive_letter(&pattern).is_some() => (
            pattern.get(..2).unwrap_or(""),
            pattern.get(2..).unwrap_or(""),
        ),
        None => (".", &pattern[..]),
    };
    // A directory other than a drive's root lists "." and ".." first, as Windows (and Wine:
    // dlls/ntdll/unix/file.c read_directory_data, which passes them on from the host's
    // directory, and dlls/kernelbase/file.c FindFirstFileExW, which keeps them).
    let dir_name = dir.to_string();
    // C:'s root only when named as one ("C:\", "\"): C:\ is the program's install directory,
    // never a drive's root on Windows, so a listing of it through a relative pattern ("*" with
    // the current directory there, "..\*") keeps "." and ".." as Windows would give them for
    // that directory (programs skip the first two entries) (issue 1090, review). "C:a\*" is
    // C:'s current directory's "a", not a root. The CD-ROM's root is one however it is reached
    // ("D:\*", or "*.*" with the current directory there, or "..\*" from D:\DATA) (review of
    // 4cb25af6).
    let named_root = dir == "/"
        || (dir.len() == 3 && dir.as_bytes().get(1) == Some(&b':') && dir.ends_with('/'));
    let guest = super::cwd::guest_path(dir);
    let on_cd = cdrom().is_some_and(|cd| guest.letter == cd.letter);
    let root = named_root || (on_cd && guest.comps.is_empty());
    let dir = guest.host();
    let mut entries = Vec::new();
    let listing = list_dir(&dir, overlay().map(|ov| (ov, initial_cwd())));
    // A pattern that is a short name (LONGDI~1) finds the entry it names.
    let alias = super::shortname::long_for_pattern(file_pattern, &listing);
    let matched: Vec<&host::fs::DirEntry> = listing
        .iter()
        .filter(|e| {
            let long = dos_match(file_pattern, &e.name);
            // Wine: dlls/ntdll/unix/file.c append_entry, the short name when the long misses.
            long || super::find_short_wine::matches_short(file_pattern, &e.name, long)
                || alias.as_deref() == Some(e.name.as_str())
        })
        .collect();
    // The short names (cAlternateFileName), numbered over the whole listing as GetShortPathName
    // and opens number them (shortname.rs; Wine: dlls/ntdll/unix/file.c get_dir_data_entry's
    // ShortName for a name that isn't 8.3), when a listed entry needs one.
    let short = if matched.iter().any(|e| !super::lfile::is_8dot3(&e.name)) {
        let names: Vec<&str> = listing.iter().map(|e| e.name.as_str()).collect();
        super::shortname::short_names(&names)
    } else {
        Default::default()
    };
    for entry in matched {
        // provenance: wine-informed dlls/ntdll/unix/file.c fill_file_info
        // A directory's size is 0 (Wine: dlls/ntdll/unix/file.c fill_file_info sets
        // EndOfFile/AllocationSize to 0 for directories); the host's (4096 on Linux) isn't.
        // The times GetFileTime gives the same file or directory (ftime.rs), so FileTimeToDosDateTime
        // succeeds on every FindFirstFile entry.
        let times = super::ftime::get(&resolve_path(&format!("{dir_name}/{}", entry.name)));
        entries.push(FindEntry {
            alt: short.get(&entry.name).cloned().unwrap_or_default(),
            name: entry.name.clone(),
            size: if entry.is_dir { 0 } else { entry.len },
            is_dir: entry.is_dir,
            times,
        });
    }
    // In NTFS's order: by name, case-insensitively (a program may take the first entry that is a
    // directory: Halo's profile list, 0x54cb11).
    entries.sort_by(|a, b| {
        (a.name.to_ascii_uppercase(), &a.name).cmp(&(b.name.to_ascii_uppercase(), &b.name))
    });
    // (A directory only THESEUS_OVERLAY has lists them too: the merged view.)
    if !root && is_merged_dir(&dir) {
        for d in ["..", "."] {
            if dos_match(file_pattern, d) {
                entries.insert(
                    0,
                    FindEntry {
                        name: d.into(),
                        size: 0,
                        is_dir: true,
                        times: super::ftime::get(&resolve_path(&format!("{dir_name}/{d}"))),
                        alt: String::new(),
                    },
                );
            }
        }
    }
    if entries.is_empty() {
        super::set_last_error(super::k32file3::empty_find_error(&dir));
    }
    entries
}

#[win32_derive::dllexport]
pub fn FindNextFileA(
    ctx: &mut Context,
    hFindFile: crate::HANDLE,
    lpFindFileData: Ptr<WIN32_FIND_DATAA>,
) -> bool {
    let mut kernel32 = lock();
    // Wine: dlls/kernelbase/file.c FindNextFileW: a handle that isn't a search is
    // ERROR_INVALID_HANDLE.
    let Some(Object::FindHandle(find)) = kernel32.objects.get_mut(hFindFile) else {
        drop(kernel32);
        log::warn!("FindNextFileA({hFindFile:?}): unknown handle");
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    let Some(entry) = find.entries.get(find.index) else {
        drop(kernel32);
        super::set_last_error(18); // ERROR_NO_MORE_FILES
        return false;
    };
    let data = find_data(entry);
    find.index += 1;
    drop(kernel32);
    // Wine: dlls/kernelbase/file.c FindNextFileW stores *data (a bad pointer faults).
    if !write_find_data(ctx, lpFindFileData.addr, &data) {
        crate::guest::bad_pointer("FindNextFileA", lpFindFileData.addr);
        return false;
    }
    true
}

/// FindClose. Wine: dlls/kernelbase/file.c FindClose: frees the search; NULL,
/// INVALID_HANDLE_VALUE or an address that faults is ERROR_INVALID_HANDLE (another object's
/// handle is never closed by it).
#[win32_derive::dllexport]
pub fn FindClose(_ctx: &mut Context, hFindFile: crate::HANDLE) -> bool {
    let mut kernel32 = lock();
    if let Some(Object::FindHandle(_)) = kernel32.objects.get(hFindFile) {
        // (A search handle is never duplicated: DuplicateHandle refuses it, as Wine's isn't a
        // kernel handle.)
        kernel32.objects.remove(hFindFile);
        return true;
    }
    drop(kernel32);
    super::set_last_error(6); // ERROR_INVALID_HANDLE
    false
}

#[cfg(test)]
mod tests {
    use super::{
        add_path_redirect, list_dir, overlay_dir, overlay_from, redirect, shadow, wildcard_match,
    };
    use std::path::{Path, PathBuf};

    /// Redirects are asked in registration order, the first answer wins, and a path none of
    /// them wants is left alone.
    #[test]
    fn path_redirects() {
        fn pngs(p: &Path) -> Option<PathBuf> {
            (p.extension()? == "png").then(|| Path::new("/small").join(p.file_name().unwrap()))
        }
        fn everything_under_big(p: &Path) -> Option<PathBuf> {
            p.starts_with("/c/big").then(|| PathBuf::from("/other"))
        }
        assert_eq!(redirect(Path::new("/c/big/a.png")), None);
        add_path_redirect(pngs);
        add_path_redirect(everything_under_big);
        add_path_redirect(pngs); // again: asked once
        assert_eq!(
            redirect(Path::new("/c/big/a.png")),
            Some(PathBuf::from("/small/a.png"))
        );
        assert_eq!(
            redirect(Path::new("/c/big/a.txt")),
            Some(PathBuf::from("/other"))
        );
        assert_eq!(redirect(Path::new("/c/a.txt")), None);
    }

    /// THESEUS_OVERLAY shadows files only: a directory holding one overlaid file still resolves
    /// to the real one, and listing it shows the real files, the overlay's copy in place of the
    /// real one it shadows, and the files only the overlay has.
    #[test]
    fn overlay_shadows_files_not_directories() {
        let base = std::env::temp_dir().join(format!("theseus-overlay-{}", std::process::id()));
        let (root, ov) = (base.join("c"), base.join("ov"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(root.join("Data/Maps")).unwrap();
        std::fs::create_dir_all(ov.join("Data/Maps")).unwrap();
        std::fs::write(root.join("Data/a.txt"), b"real a").unwrap();
        std::fs::write(root.join("Data/b.txt"), b"real b").unwrap();
        std::fs::write(ov.join("Data/B.TXT"), b"overlay b, longer").unwrap();
        std::fs::write(ov.join("Data/c.txt"), b"c").unwrap();

        assert_eq!(shadow(&ov, &root, &root.join("Data")), None);
        assert_eq!(shadow(&ov, &root, &root.join("Data/Maps")), None);
        assert_eq!(shadow(&ov, &root, &root.join("Data/a.txt")), None);
        assert_eq!(
            shadow(&ov, &root, &root.join("Data/B.TXT")),
            Some(ov.join("Data/B.TXT"))
        );
        // The real tree's spelling (what resolve_real gives) finds the overlay's, as the listing
        // does.
        assert_eq!(
            shadow(&ov, &root, &root.join("Data/b.txt")),
            Some(ov.join("Data/B.TXT"))
        );
        assert_eq!(
            shadow(&ov, &root, &root.join("DATA/b.txt")),
            Some(ov.join("Data/B.TXT"))
        );
        // Outside the C: root: nothing to shadow.
        assert_eq!(shadow(&ov, &root, &base.join("elsewhere")), None);

        let mut got: Vec<_> = list_dir(&root.join("Data"), Some((&ov, &root)))
            .into_iter()
            .map(|e| (e.name.to_ascii_lowercase(), e.is_dir, e.len))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("a.txt".into(), false, 6),
                ("b.txt".into(), false, 17),
                ("c.txt".into(), false, 1),
                ("maps".into(), true, got[3].2),
            ]
        );
        // Without an overlay, only the real entries.
        assert_eq!(list_dir(&root.join("Data"), None).len(), 3);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A directory only THESEUS_OVERLAY has (Jedi Knight's jedidemo\resource, holding its
    /// .gob files) is part of the merged view: it lists its entries, is a directory to
    /// is_merged_dir, and doesn't shadow a real directory of the same name. A relative overlay
    /// path is relative to the launch directory, whatever the current directory is later.
    #[test]
    fn overlay_only_directories() {
        let base = std::env::temp_dir().join(format!("theseus-ovdir-{}", std::process::id()));
        let (root, ov) = (base.join("c"), base.join("ov"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(root.join("jedidemo")).unwrap();
        std::fs::create_dir_all(ov.join("jedidemo/resource")).unwrap();
        std::fs::write(root.join("jedidemo/jk.exe"), b"x").unwrap();
        std::fs::write(ov.join("jedidemo/resource/Res1demo.gob"), b"gob").unwrap();

        // The real tree's spelling of a missing directory finds the overlay's, ignoring case.
        let dir = root.join("jedidemo/Resource");
        assert_eq!(
            overlay_dir(&ov, &root, &dir),
            Some(ov.join("jedidemo/resource"))
        );
        let names: Vec<_> = list_dir(&dir, Some((&ov, &root)))
            .into_iter()
            .map(|e| (e.name, e.is_dir, e.len))
            .collect();
        assert_eq!(names, vec![("Res1demo.gob".to_string(), false, 3)]);
        // The parent lists the overlay-only directory beside the real file.
        let mut names: Vec<_> = list_dir(&root.join("jedidemo"), Some((&ov, &root)))
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                ("jk.exe".to_string(), false),
                ("resource".to_string(), true)
            ]
        );
        // Not a directory: a file, or a path neither tree has.
        assert_eq!(
            overlay_dir(&ov, &root, &root.join("jedidemo/resource/Res1demo.gob")),
            None
        );
        assert_eq!(
            overlay_dir(&ov, &root, &root.join("jedidemo/episode")),
            None
        );
        assert_eq!(overlay_dir(&ov, &root, &base.join("elsewhere")), None);

        // THESEUS_OVERLAY: absolute, relative to the launch directory, missing, unset.
        assert_eq!(
            overlay_from(Some(ov.to_str().unwrap().into()), &root.join("jedidemo")),
            Some(ov.clone())
        );
        assert_eq!(
            overlay_from(Some("../ov".into()), &root),
            Some(root.join("../ov"))
        );
        assert_eq!(overlay_from(Some("ov".into()), &root), None);
        assert_eq!(overlay_from(None, &root), None);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn wildcards() {
        let cases: &[(&str, &str, bool)] = &[
            ("*", "anything", true),
            ("*.txt", "notes.txt", true),
            ("*.txt", "notes.txtx", false),
            ("*.*", "a.b", true),
            ("*.*", "noext", false),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("ABC", "abc", true), // case insensitive
            ("a*b*c", "axxbyyc", true),
            ("a*b*c", "axxbyy", false),
            ("**", "x", true),
            ("", "", true),
            ("", "x", false),
            ("x", "", false),
            ("*x", "x", true),
            // Pathological for a backtracking matcher.
            (
                "*a*a*a*a*a*a*a*b",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                false,
            ),
        ];
        for &(pattern, name, want) in cases {
            let got = wildcard_match(pattern.as_bytes(), name.as_bytes());
            assert_eq!(got, want, "{pattern:?} vs {name:?}");
        }
    }
}

/// One program: no other process to keep out of a file's byte range.
/// Byte-range locks, by file handle: (handle, start, end) as Wine's server keeps them (end =
/// start + count; an end of 0 reaches the end of any file). Wine keeps them per file (inode),
/// so a second handle to the same file sees the first one's locks; winapi keeps them per handle
/// (counted as faked when a lock is taken). A handle's locks go when it is closed
/// (`drop_file_locks`).
///
/// Shared and exclusive locks are one kind of entry: a new exclusive one may overlap none, and a
/// shared one may overlap the shared ones and its own handle's exclusive ones (Microsoft's
/// "LockFileEx function (fileapi.h)"), which per handle is all of them.
///
/// `waiting`: the exclusive locks an overlapped handle's LockFileEx left pending; an unlock
/// that frees the range grants them (`grant_waiting`).
struct FileLocks {
    held: Vec<(u32, u64, u64)>,
    waiting: Vec<WaitingLock>,
}

struct WaitingLock {
    handle: u32,
    start: u64,
    end: u64,
    /// The request's OVERLAPPED.
    ov: u32,
    /// Its event (event.rs `event_object`), 0 for none.
    event: u32,
}

static FILE_LOCKS: std::sync::Mutex<FileLocks> = std::sync::Mutex::new(FileLocks {
    held: Vec::new(),
    waiting: Vec::new(),
});

fn file_locks() -> std::sync::MutexGuard<'static, FileLocks> {
    FILE_LOCKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether no byte-range lock is held or awaited.
#[cfg(test)]
pub(super) fn no_file_locks() -> bool {
    let locks = file_locks();
    locks.held.is_empty() && locks.waiting.is_empty()
}

pub(crate) fn drop_file_locks(handle: u32) {
    let mut locks = file_locks();
    locks.held.retain(|&(h, _, _)| h != handle);
    locks.waiting.retain(|w| w.handle != handle);
}

/// Take the pending requests of a handle that is closing: each one's OVERLAPPED and event.
fn take_waiting(handle: u32) -> Vec<(u32, u32)> {
    let mut locks = file_locks();
    let mine = locks.waiting.iter().filter(|w| w.handle == handle);
    let ovs: Vec<(u32, u32)> = mine.map(|w| (w.ov, w.event)).collect();
    ovs.iter()
        .for_each(|&(ov, _)| super::dirchanges::result_comes(ov));
    locks.waiting.retain(|w| w.handle != handle);
    ovs
}

/// Whether a LockFileEx with OVERLAPPED `ov` is pending.
fn lock_waits(ov: u32) -> bool {
    file_locks().waiting.iter().any(|w| w.ov == ov)
}

/// Grant the pending locks of `handle` whose range is free now, and complete their requests.
fn grant_waiting(ctx: &mut Context, handle: u32) {
    loop {
        let granted = {
            let mut locks = file_locks();
            let FileLocks { held, waiting } = &mut *locks;
            let free = waiting.iter().position(|w| {
                w.handle == handle
                    && !held
                        .iter()
                        .any(|&(h, s, e)| h == handle && lock_overlaps((s, e), w.start, w.end))
            });
            free.map(|i| {
                let w = waiting.remove(i);
                held.push((w.handle, w.start, w.end));
                super::dirchanges::result_comes(w.ov);
                (w.ov, w.event)
            })
        };
        let Some(request) = granted else {
            return;
        };
        finish_lock(ctx, handle, request, 0);
    }
}

/// Complete the pending lock with OVERLAPPED `ov` and event `event`, which left `waiting` with a
/// `result_comes`.
fn finish_lock(ctx: &mut Context, handle: u32, (ov, event): (u32, u32), status: u32) {
    Overlapped::new(ctx, ov).set_result(ctx, status, 0);
    if event != 0 {
        super::event::signal_event_object(event);
    }
    if status == 0 {
        super::iocb::completed(ctx, handle, ov, status, 0);
    }
    super::dirchanges::result_written(ov);
}

/// Wine: server/fd.c lock_overlaps.
fn lock_overlaps(lock: (u64, u64), start: u64, end: u64) -> bool {
    !((lock.1 != 0 && start >= lock.1) || (end != 0 && lock.0 >= end))
}

fn is_disk_file(h: u32) -> bool {
    matches!(
        lock().objects.get(crate::HANDLE::from_raw(h)),
        Some(Object::File(_))
    )
}

/// The range of `count` bytes at `start` as the table keeps it, or None with the last error for
/// one that wraps.
fn lock_range(start: u64, count: u64) -> Option<(u64, u64)> {
    let end = start.wrapping_add(count);
    if end != 0 && end < start {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return None;
    }
    Some((start, end))
}

/// Run `add` on the table if `handle` still names a file, else ERROR_INVALID_HANDLE. Under the
/// kernel32 lock, which closing the handle takes to remove the object before it drops the
/// handle's locks: none is left behind for a handle closed meanwhile.
fn while_open<R>(handle: u32, add: impl FnOnce(&mut FileLocks) -> R) -> Result<R, u32> {
    let kernel32 = lock();
    let object = kernel32.objects.get(crate::HANDLE::from_raw(handle));
    if !matches!(object, Some(Object::File(_))) {
        return Err(6); // ERROR_INVALID_HANDLE
    }
    Ok(add(&mut file_locks()))
}

/// Add a lock of `handle` to the table. An exclusive one is refused (ERROR_LOCK_VIOLATION)
/// where the handle holds any lock over the range.
fn take_lock(handle: u32, (start, end): (u64, u64), exclusive: bool) -> Result<(), u32> {
    let key = crate::handle::key_of(handle);
    let taken = while_open(handle, |locks| {
        let refused = exclusive
            && locks
                .held
                .iter()
                .any(|&(h, s, e)| h == key && lock_overlaps((s, e), start, end));
        if !refused {
            locks.held.push((key, start, end));
        }
        !refused
    })?;
    if !taken {
        return Err(33); // ERROR_LOCK_VIOLATION
    }
    crate::faked::faked!(
        "kernel32",
        "LockFile: byte-range locks are per handle (Wine's are per file: another handle isn't blocked); ReadFile and WriteFile don't look at them"
    );
    Ok(())
}

/// Remove one lock of exactly that range, else false with ERROR_NOT_LOCKED.
fn release_lock(handle: u32, (start, end): (u64, u64)) -> bool {
    let key = crate::handle::key_of(handle);
    let mut locks = file_locks();
    match locks
        .held
        .iter()
        .position(|&(h, s, e)| h == key && s == start && e == end)
    {
        Some(i) => {
            locks.held.remove(i);
            true
        }
        None => {
            drop(locks);
            super::set_last_error(158); // ERROR_NOT_LOCKED
            false
        }
    }
}

/// True for a handle of a disk file; else false with the last error.
fn check_lockable(handle: u32) -> bool {
    let disk = is_disk_file(handle);
    if !disk {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
    }
    disk
}

/// LockFile. Wine: dlls/kernelbase/file.c LockFile (NtLockFile, exclusive, fail immediately)
/// and server/fd.c lock_fd: a range that wraps is ERROR_INVALID_PARAMETER; one overlapping a
/// lock is ERROR_LOCK_VIOLATION (STATUS_FILE_LOCK_CONFLICT); a handle that isn't a disk file is
/// ERROR_INVALID_HANDLE (a console or pipe: ERROR_INVALID_FUNCTION in Wine).
#[win32_derive::dllexport]
pub fn LockFile(
    _ctx: &mut Context,
    hFile: u32,
    dwFileOffsetLow: u32,
    dwFileOffsetHigh: u32,
    nNumberOfBytesToLockLow: u32,
    nNumberOfBytesToLockHigh: u32,
) -> bool {
    if hFile == STDIN_HFILE || hFile == STDOUT_HFILE || hFile == STDERR_HFILE {
        super::set_last_error(1); // ERROR_INVALID_FUNCTION
        return false;
    }
    if !check_lockable(hFile) {
        return false;
    }
    let start = (dwFileOffsetHigh as u64) << 32 | dwFileOffsetLow as u64;
    let count = (nNumberOfBytesToLockHigh as u64) << 32 | nNumberOfBytesToLockLow as u64;
    let Some(range) = lock_range(start, count) else {
        return false;
    };
    if let Err(error) = take_lock(hFile, range, true) {
        super::set_last_error(error);
        return false;
    }
    true
}

/// UnlockFile. Wine: dlls/kernelbase/file.c UnlockFile (NtUnlockFile) and server/fd.c
/// unlock_fd: removes the lock of exactly that range, else ERROR_NOT_LOCKED
/// (STATUS_RANGE_NOT_LOCKED).
#[win32_derive::dllexport]
pub fn UnlockFile(
    ctx: &mut Context,
    hFile: u32,
    dwFileOffsetLow: u32,
    dwFileOffsetHigh: u32,
    nNumberOfBytesToUnlockLow: u32,
    nNumberOfBytesToUnlockHigh: u32,
) -> bool {
    if !check_lockable(hFile) {
        return false;
    }
    let start = (dwFileOffsetHigh as u64) << 32 | dwFileOffsetLow as u64;
    let count = (nNumberOfBytesToUnlockHigh as u64) << 32 | nNumberOfBytesToUnlockLow as u64;
    unlock_range(ctx, hFile, (start, start.wrapping_add(count)))
}

/// release_lock, then the pending locks it lets through.
fn unlock_range(ctx: &mut Context, handle: u32, range: (u64, u64)) -> bool {
    let released = release_lock(handle, range);
    if released {
        grant_waiting(ctx, crate::handle::key_of(handle));
    }
    released
}

/// "The handle must have been created with the GENERIC_READ or GENERIC_WRITE access right"
/// (Microsoft's "LockFileEx function (fileapi.h)").
fn may_lock(handle: u32) -> bool {
    let guard = FILE_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    let access = guard.as_ref().and_then(|m| m.get(&handle)).copied();
    access.is_none_or(|a| access_grants(a, false) || access_grants(a, true))
}

const LOCKFILE_FAIL_IMMEDIATELY: u32 = 1;
const LOCKFILE_EXCLUSIVE_LOCK: u32 = 2;

/// LockFileEx (Microsoft's "LockFileEx function (fileapi.h)"): the range starts at the
/// OVERLAPPED's Offset. A conflicting request fails with ERROR_LOCK_VIOLATION under
/// LOCKFILE_FAIL_IMMEDIATELY; else an overlapped handle's gets ERROR_IO_PENDING and is granted
/// by the unlock that frees the range, and another handle's call waits for that. A granted one
/// signals the OVERLAPPED's event. probe/lockfileex2.c and probe/k32_review.c have the errors
/// of bad arguments.
// Wine: dlls/kernel32/tests/file.c test_LockFile
#[win32_derive::dllexport]
pub fn LockFileEx(
    ctx: &mut Context,
    hFile: u32,
    dwFlags: u32,
    dwReserved: u32,
    nNumberOfBytesToLockLow: u32,
    nNumberOfBytesToLockHigh: u32,
    lpOverlapped: u32,
) -> bool {
    // Before the handle is looked at (probe/k32_review.c).
    if dwReserved != 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    if !check_lockable(hFile) {
        return false;
    }
    if !may_lock(hFile) {
        super::set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    if lpOverlapped == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let start = Overlapped::new(ctx, lpOverlapped).offset(ctx);
    let count = (nNumberOfBytesToLockHigh as u64) << 32 | nNumberOfBytesToLockLow as u64;
    let Some(range) = lock_range(start, count) else {
        return false;
    };
    let exclusive = dwFlags & LOCKFILE_EXCLUSIVE_LOCK != 0;
    let mut waiting = false;
    loop {
        match take_lock(hFile, range, exclusive) {
            Ok(()) => break,
            Err(33) if dwFlags & LOCKFILE_FAIL_IMMEDIATELY == 0 => {}
            Err(error) => {
                super::set_last_error(error);
                return false;
            }
        }
        if super::iocb::is_overlapped(hFile) {
            return pend_lock(ctx, hFile, range, lpOverlapped);
        }
        if !waiting {
            waiting = true;
            log::warn!("LockFileEx({hFile:#x}): waiting for a lock over {range:#x?} to go");
        }
        // No lock of ours is held here (GetOverlappedResult's wait).
        super::SleepEx(ctx, 1, false);
        if !check_lockable(hFile) {
            return false; // closed while waiting
        }
    }
    // The event and a completion packet, Internal and InternalHigh unwritten.
    let event = Overlapped::new(ctx, lpOverlapped).event(ctx);
    if event != 0 {
        super::event::signal_event(crate::HANDLE::from_raw(event));
    }
    super::iocb::completed(ctx, hFile, lpOverlapped, 0, 0);
    true
}

/// A LockFileEx that has to wait, on an overlapped handle: FALSE with ERROR_IO_PENDING, the
/// OVERLAPPED pending and its event reset until `grant_waiting` completes it.
fn pend_lock(ctx: &mut Context, handle: u32, (start, end): (u64, u64), ov: u32) -> bool {
    crate::faked::faked!(
        "kernel32",
        "a pending LockFileEx: CancelIo and CancelIoEx don't cancel it"
    );
    let overlapped = Overlapped::new(ctx, ov);
    overlapped.set_result(ctx, STATUS_PENDING, 0);
    let event = overlapped.event(ctx);
    if event != 0 {
        super::ResetEvent(ctx, crate::HANDLE::from_raw(event));
    }
    let event = super::event::event_object(event);
    let key = crate::handle::key_of(handle);
    let request = WaitingLock {
        handle: key,
        start,
        end,
        ov,
        event,
    };
    if let Err(error) = while_open(handle, |locks| locks.waiting.push(request)) {
        super::set_last_error(error);
        return false;
    }
    // (The range may have been freed since the request was refused.)
    grant_waiting(ctx, key);
    super::set_last_error(997); // ERROR_IO_PENDING
    false
}

/// UnlockFileEx (Microsoft's "UnlockFileEx function (fileapi.h)"): removes the lock of exactly
/// that range from the OVERLAPPED's Offset.
// Wine: dlls/kernel32/tests/file.c test_LockFile
#[win32_derive::dllexport]
pub fn UnlockFileEx(
    ctx: &mut Context,
    hFile: u32,
    dwReserved: u32,
    nNumberOfBytesToUnlockLow: u32,
    nNumberOfBytesToUnlockHigh: u32,
    lpOverlapped: u32,
) -> bool {
    if dwReserved != 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    if !check_lockable(hFile) {
        return false;
    }
    if lpOverlapped == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let start = Overlapped::new(ctx, lpOverlapped).offset(ctx);
    let count = (nNumberOfBytesToUnlockHigh as u64) << 32 | nNumberOfBytesToUnlockLow as u64;
    unlock_range(ctx, hFile, (start, start.wrapping_add(count)))
}

#[cfg(test)]
#[path = "file_fetch_tests.rs"]
mod file_fetch_tests;

#[cfg(test)]
#[path = "file_edge_tests.rs"]
mod edge_tests;
