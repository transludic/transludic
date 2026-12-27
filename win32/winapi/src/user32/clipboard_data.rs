//! What is on the clipboard: the formats the program set, and those the system makes of them.
//!
//! Microsoft's "Clipboard Formats" (which formats are made of which; the set ones enumerate
//! first), "Standard Clipboard Formats" (CF_LOCALE) and "Clipboard Operations" (delayed
//! rendering). The order of the made formats is that of Wine's dlls/user32/tests/clipboard.c
//! test_synthesized. Everything here works on a list; the program isn't called, except that
//! `made_text` and `locale_data` allocate its global memory.

use runtime::Context;

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_ENHMETAFILE: u32 = 14;
pub(super) const CF_LOCALE: u32 = 16;
const CF_DIBV5: u32 = 17;

/// One format on the clipboard.
#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub format: u32,
    /// The data. 0: a promise of the program's (`from` None), or a made format not asked for yet.
    pub handle: u32,
    /// None: the program set it. Some: the system makes it of that format (CF_LOCALE: of no
    /// format, it names itself).
    pub from: Option<u32>,
}

impl Entry {
    /// The program's, with no data: to be rendered.
    pub fn is_promise(&self) -> bool {
        self.from.is_none() && self.handle == 0
    }
}

fn has(list: &[Entry], format: u32) -> bool {
    list.iter().any(|e| e.format == format)
}

/// The first of `formats` that the program set.
fn set_one(list: &[Entry], formats: &[u32]) -> Option<u32> {
    formats
        .iter()
        .copied()
        .find(|&f| list.iter().any(|e| e.format == f && e.from.is_none()))
}

/// Add the formats the system makes of those on `list`; returns how many were added.
pub(super) fn add_made(list: &mut Vec<Entry>) -> u32 {
    let mut add = Vec::new();
    // (The source preferred: Unicode text, as CF_OEMTEXT asked for beside a CF_TEXT asks the
    // owner for CF_UNICODETEXT in clipboard.c's test_messages.)
    if let Some(source) = set_one(list, &[CF_UNICODETEXT, CF_TEXT, CF_OEMTEXT]) {
        add.push((CF_LOCALE, CF_LOCALE));
        add.extend([CF_TEXT, CF_OEMTEXT, CF_UNICODETEXT].map(|f| (f, source)));
    }
    if let Some(source) = set_one(list, &[CF_ENHMETAFILE, CF_METAFILEPICT]) {
        add.extend([CF_ENHMETAFILE, CF_METAFILEPICT].map(|f| (f, source)));
    }
    if let Some(source) = set_one(list, &[CF_DIB, CF_DIBV5, CF_BITMAP]) {
        add.extend([CF_BITMAP, CF_DIB, CF_DIBV5].map(|f| (f, source)));
    }
    let mut added = 0u32;
    for (format, from) in add {
        if !has(list, format) {
            list.push(Entry {
                format,
                handle: 0,
                from: Some(from),
            });
            added = added.saturating_add(1);
        }
    }
    added
}

/// The owner is gone: its promises go, and what was to be made of them. True if any did.
pub(super) fn drop_promises(list: &mut Vec<Entry>) -> bool {
    let before = list.len();
    list.retain(|e| !e.is_promise());
    let set: Vec<u32> = list
        .iter()
        .filter(|e| e.from.is_none())
        .map(|e| e.format)
        .collect();
    // (A format already made keeps its data: nothing more is needed of its source.)
    list.retain(|e| match e.from {
        Some(source) => e.handle != 0 || e.format == CF_LOCALE || set.contains(&source),
        None => true,
    });
    list.len() != before
}

/// Put the program's data for `format` on `list`. Returns whether the format was there, and the
/// handles of made data that no longer stand for anything (to be freed).
pub(super) fn set_data(list: &mut Vec<Entry>, format: u32, handle: u32) -> (bool, Vec<u32>) {
    let mut stale = Vec::new();
    let new = Entry {
        format,
        handle,
        from: None,
    };
    let replaced = match list.iter().position(|e| e.format == format) {
        Some(i) => {
            let old = list.remove(i);
            if old.from.is_none() {
                list.insert(i, new);
            } else {
                // The program's own now: it takes its place after those.
                stale.push(old.handle);
                list.push(new);
            }
            true
        }
        None => {
            list.push(new);
            false
        }
    };
    for e in list.iter_mut() {
        if e.from == Some(format) && e.format != format {
            stale.push(e.handle);
            e.handle = 0;
        }
    }
    stale.retain(|&h| h != 0 && h != handle);
    (replaced, stale)
}

/// The data the system made, to be freed when the clipboard is emptied.
pub(super) fn made_handles(list: &[Entry]) -> Vec<u32> {
    list.iter()
        .filter(|e| e.from.is_some() && e.handle != 0)
        .map(|e| e.handle)
        .collect()
}

/// A moveable global block with `bytes` in it, 0 without memory.
fn global_with(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let Ok(size) = u32::try_from(bytes.len()) else {
        return 0;
    };
    let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, size);
    if h != 0 {
        let p = crate::kernel32::GlobalLock(ctx, h);
        crate::guest::write_bytes(&mut ctx.memory, p, bytes);
        crate::kernel32::GlobalUnlock(ctx, h);
    }
    h
}

/// A global block's bytes.
fn global_bytes(ctx: &mut Context, h: u32) -> Option<Vec<u8>> {
    let size = crate::kernel32::GlobalSize(ctx, h);
    if size == 0 {
        return None;
    }
    let p = crate::kernel32::GlobalLock(ctx, h);
    if p == 0 {
        return None;
    }
    let bytes = crate::guest::bytes(&ctx.memory, p, size as usize).map(<[u8]>::to_vec);
    crate::kernel32::GlobalUnlock(ctx, h);
    bytes
}

/// CF_LOCALE's data: the input language's locale identifier.
pub(super) fn locale_data(ctx: &mut Context) -> u32 {
    let locale = super::GetKeyboardLayout(ctx, 0) & 0xffff;
    global_with(ctx, &locale.to_le_bytes())
}

/// New data in `format`, made of `source`'s data in the block `h`. 0 where there is none to make:
/// bitmaps and metafiles aren't converted.
pub(super) fn made_data(ctx: &mut Context, source: u32, h: u32, format: u32) -> u32 {
    let text = [CF_TEXT, CF_OEMTEXT, CF_UNICODETEXT];
    if !text.contains(&source) || !text.contains(&format) {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "GetClipboardData: bitmaps and metafiles aren't converted into each other (NULL)"
        );
        return 0;
    }
    let Some(bytes) = global_bytes(ctx, h) else {
        return 0;
    };
    let made = convert_text(&bytes, source, format);
    global_with(ctx, &made)
}

/// Text of format `from` as `to`, the whole block, its NULs and what follows them included: the
/// ANSI code page is 1252, the OEM one 437.
fn convert_text(bytes: &[u8], from: u32, to: u32) -> Vec<u8> {
    let units: Vec<u16> = match from {
        CF_UNICODETEXT => bytes
            .chunks_exact(2)
            .filter_map(|c| <[u8; 2]>::try_from(c).ok())
            .map(u16::from_le_bytes)
            .collect(),
        CF_TEXT => bytes
            .iter()
            .map(|&b| crate::kernel32::cp1252_to_unicode(b))
            .collect(),
        _ => bytes
            .iter()
            .map(|&b| crate::kernel32::oem_to_unicode(b))
            .collect(),
    };
    match to {
        CF_UNICODETEXT => units.iter().flat_map(|u| u.to_le_bytes()).collect(),
        CF_TEXT => units
            .iter()
            .map(|&u| crate::kernel32::unicode_to_cp1252_best_fit(u))
            .collect(),
        _ => units
            .iter()
            .map(|&u| crate::kernel32::unicode_to_oem(u, b'?'))
            .collect(),
    }
}
