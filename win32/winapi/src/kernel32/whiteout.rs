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

/// Whited-out paths (keys: see `key`), loaded from FILE on first use.
static LIST: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// Their number (resolve_path's check while there are none is one load). usize::MAX: not
/// loaded yet.
static COUNT: AtomicUsize = AtomicUsize::new(usize::MAX);

fn list_path(root: &Path) -> PathBuf {
    root.join(FILE)
}

/// `real` (a path under `root`) as a key: relative to the C: root, lowercased, '/'-separated.
fn key(root: &Path, real: &Path) -> Option<String> {
    let rel = real.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn with_list<T>(root: &Path, f: impl FnOnce(&mut Vec<String>) -> T) -> T {
    let mut guard = LIST.lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.get_or_insert_with(|| {
        host::fs::read(list_path(root))
            .map(|b| {
                String::from_utf8_lossy(&b)
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    });
    let r = f(list);
    COUNT.store(list.len(), Ordering::Release);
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
    with_list(root, |l| l.contains(&k))
}

/// White `real` (under `root`) out, saving the list.
pub(super) fn add(root: &Path, real: &Path) {
    let Some(k) = key(root, real) else {
        return;
    };
    let text = with_list(root, |l| {
        if l.contains(&k) {
            return None;
        }
        l.push(k);
        Some(l.join("\n") + "\n")
    });
    if let Some(text) = text {
        let saved = host::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(list_path(root))
            .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
        if let Err(e) = saved {
            log::warn!("whiteouts: {}: {e}", list_path(root).display());
        }
    }
}

/// Tests: forget the loaded list (as a new process would).
#[cfg(test)]
pub(super) fn reload() {
    *LIST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    COUNT.store(usize::MAX, Ordering::Release);
}
