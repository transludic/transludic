//! Whiteouts (tombstones) for THESEUS_OVERLAY, as a union filesystem keeps them: a file the
//! program deleted while the overlay supplied it stays deleted. The overlay is a shared,
//! read-only directory of substitute files, so its copy isn't removed: the path is recorded
//! here instead, and every lookup honours it (resolve_path skips the overlay for it, so opens,
//! attributes and creates see the real tree, and listings leave the overlay's entry out).
//!
//! The list lives in the writable tree, `.theseus-whiteouts` at the C: root (one path relative
//! to C:\ per line, lowercased, '/' separated), so a restart doesn't bring the file back; the
//! listing of C:\ doesn't show it. A file later created at a whited-out path is a real file:
//! the whiteout stays as the mask that keeps the overlay's copy from shadowing it (the deleted
//! state ends because the real file exists).
// provenance: clean (the union-filesystem whiteout idea; no Wine counterpart)

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The list's file name at the C: root.
pub(super) const FILE: &str = ".theseus-whiteouts";

/// The list as loaded from FILE on first use: whited-out paths (keys: see `key`), and whether
/// the file couldn't be read (anything but missing): then it is never overwritten.
struct List {
    keys: Vec<String>,
    unreadable: bool,
}

static LIST: Mutex<Option<List>> = Mutex::new(None);
/// Their number (resolve_path's check while there are none is one load). usize::MAX: not
/// loaded yet.
static COUNT: AtomicUsize = AtomicUsize::new(usize::MAX);

fn list_path(root: &Path) -> PathBuf {
    root.join(FILE)
}

/// A name as a key: lowercased in ASCII only, as resolve_real matches names
/// (eq_ignore_ascii_case), so two names it tells apart stay apart here.
fn fold(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// `real` (a path under `root`) as a key: relative to the C: root, folded, '/'-separated.
fn key(root: &Path, real: &Path) -> Option<String> {
    let rel = real.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| fold(&c.as_os_str().to_string_lossy()))
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A line of the saved list as a key (an edited or older file: separators and case
/// normalised).
fn line_key(line: &str) -> Option<String> {
    let parts: Vec<String> = line
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .map(fold)
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn with_list<T>(root: &Path, f: impl FnOnce(&mut List) -> T) -> T {
    let mut guard = LIST.lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.get_or_insert_with(|| match host::fs::read(list_path(root)) {
        Ok(b) => List {
            keys: String::from_utf8_lossy(&b).lines().filter_map(line_key).collect(),
            unreadable: false,
        },
        // (The web host reports a failed read of an existing file as NotFound: existence
        // decides.)
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !host::fs::exists(&list_path(root)) => {
            List {
                keys: Vec::new(),
                unreadable: false,
            }
        }
        Err(e) => {
            log::error!("whiteouts: {}: {e}; not saved this run", list_path(root).display());
            crate::faked::faked!(
                "kernel32",
                "whiteouts: the list couldn't be read, so deletions of overlay files last only this run"
            );
            List {
                keys: Vec::new(),
                unreadable: true,
            }
        }
    });
    let r = f(list);
    COUNT.store(list.keys.len(), Ordering::Release);
    r
}

/// Whether `real` (under `root`) is whited out.
pub(super) fn is(root: &Path, real: &Path) -> bool {
    if COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let Some(k) = key(root, real) else {
        return false;
    };
    // It, or a directory above it, whited out (a removed directory hides all it had).
    with_list(root, |l| {
        l.keys.iter().any(|w| {
            k == *w
                || k.strip_prefix(w.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        })
    })
}

/// White `real` (under `root`) out, saving the list: under the list's lock (two threads'
/// saves can't interleave), to a temporary file renamed over the list (a failed write never
/// leaves it truncated).
pub(super) fn add(root: &Path, real: &Path) {
    let Some(k) = key(root, real) else {
        return;
    };
    with_list(root, |l| {
        if l.keys.contains(&k) {
            return;
        }
        l.keys.push(k);
        save(root, l);
    })
}

/// Take `real`'s whiteout (under `root`) back, saving the list as `add` does: for a copy-up
/// whose open failed (issue 1274), never to undelete a file.
pub(super) fn remove(root: &Path, real: &Path) {
    let Some(k) = key(root, real) else {
        return;
    };
    with_list(root, |l| {
        let before = l.keys.len();
        l.keys.retain(|w| *w != k);
        if l.keys.len() != before {
            save(root, l);
        }
    })
}

/// Save the list (under its lock): to a temporary file renamed over it.
fn save(root: &Path, l: &List) {
    if l.unreadable {
        return; // (reported at load)
    }
    let text = l.keys.join("\n") + "\n";
    let tmp = root.join(format!("{FILE}.tmp"));
    let saved = host::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
        .and_then(|()| host::fs::rename(&tmp, &list_path(root)));
    if let Err(e) = saved {
        log::error!("whiteouts: {}: {e}", list_path(root).display());
        crate::faked::faked!(
            "kernel32",
            "whiteouts: the list couldn't be saved, so deletions of overlay files last only this run"
        );
    }
}

/// Tests: forget the loaded list (as a new process would).
#[cfg(test)]
pub(super) fn reload() {
    *LIST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    COUNT.store(usize::MAX, Ordering::Release);
}
