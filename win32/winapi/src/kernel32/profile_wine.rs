// SPDX-License-Identifier: LGPL-2.1-or-later
//! Private profiles (.ini files) as Wine's dlls/kernel32/profile.c keeps them, ported and kept
//! here so they can be replaced as a unit: the file parsed into sections and keys
//! (PROFILE_Load), written back whole (PROFILE_Save), and the Get/WritePrivateProfile*,
//! Get/WriteProfile* exports over that tree. Copyright the Wine project authors;
//! LGPL-2.1-or-later.
//!
//! Differences from Wine, on purpose:
//! - No cache (Wine's MRUProfile, N_CACHED_PROFILES): every call reads the file, as Wine does
//!   for a file younger than 2.1 seconds or changed since it was cached; a change is written
//!   at once, as Wine's PROFILE_FlushFile after each write.
//! - No IniFileMapping registry redirection (open_file_mapping_key, get_mapped_section_key):
//!   win.ini and system.ini, which Windows maps by default, report it with faked!; a game's
//!   own .ini is a file on Windows too (tests_ini_mapping.rs).
//! - A missing win.ini reads as an empty one with the last error cleared (faked!): Windows
//!   always has one.
//! - Files go through the overlay rules of file.rs (a profile only THESEUS_OVERLAY supplies is
//!   copied up before it is written; a directory only the overlay has is ERROR_ACCESS_DENIED,
//!   issue 1268), and the share modes of share.rs stand in for CreateFileW's.
// provenance-file: wine-port dlls/kernel32/profile.c (LGPL-2.1-or-later)

use runtime::Context;

use super::set_last_error;

/// A string of UTF-16 units without its terminator.
type WStr = Vec<u16>;

const CP_ACP: u32 = 0;
const CP_UTF8: u32 = 65001;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_DATA: u32 = 13;
const ERROR_BAD_LENGTH: u32 = 24;
const ERROR_SHARING_VIOLATION: u32 = 32;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_ALREADY_EXISTS: u32 = 183;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_SHARE_DELETE: u32 = 4;

// provenance: wine-port dlls/kernel32/profile.c ENCODING (LGPL-2.1-or-later)
#[derive(Clone, Copy, PartialEq, Debug)]
enum Encoding {
    Ansi,
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// PROFILEKEY: a line of a section. `value` is None for a line without '='.
struct Key {
    name: WStr,
    value: Option<WStr>,
}

/// PROFILESECTION. The first is the nameless one holding the lines before any header.
struct Section {
    name: WStr,
    keys: Vec<Key>,
}

/// PROFILE: one opened file.
struct Profile {
    sections: Vec<Section>,
    encoding: Encoding,
    changed: bool,
    /// The guest path PROFILE_Open made of the name.
    guest: String,
    /// Whether the name was bare (a file in the Windows directory).
    bare: bool,
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_isspaceW (LGPL-2.1-or-later)
/// PROFILE_isspaceW: ^Z (DOS EOF) is a space too.
fn is_space(c: u16) -> bool {
    (0x09..=0x0d).contains(&c) || c == 0x1a || c == 0x20
}

fn lower(c: u16) -> u16 {
    super::nls::case_map(c, true)
}

/// wcsicmp(a, b) == 0.
fn eq_icase(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| lower(x) == lower(y))
}

/// `s` up to its first NUL (lstrlenW).
fn until_nul(s: &[u16]) -> &[u16] {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    s.get(..n).unwrap_or(s)
}

// provenance: wine-port dlls/kernel32/profile.c profile_trim_spaces (LGPL-2.1-or-later)
/// `s` without leading and trailing PROFILE_isspaceW (profile_trim_spaces).
fn trim(s: &[u16]) -> &[u16] {
    let start = s.iter().position(|&c| !is_space(c)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|&c| !is_space(c))
        .map_or(start, |e| e.saturating_add(1));
    s.get(start..end.max(start)).unwrap_or(&[])
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_DetectTextEncoding, PROFILE_Load (LGPL-2.1-or-later)
/// The sections of a file's bytes and its encoding; an empty file has none.
fn load(data: &[u8]) -> (Vec<Section>, Encoding) {
    if data.is_empty() {
        return (Vec::new(), Encoding::Ansi);
    }
    // PROFILE_DetectTextEncoding: a UTF-8 BOM, else RtlIsTextUnicode's signature tests (the
    // first unit read little-endian).
    let first = match data {
        [a, b, ..] => Some(u16::from_le_bytes([*a, *b])),
        _ => None,
    };
    let units_of = |b: &[u8], be: bool| -> WStr {
        b.chunks(2)
            .filter_map(|c| match c {
                [x, y] if be => Some(u16::from_be_bytes([*x, *y])),
                [x, y] => Some(u16::from_le_bytes([*x, *y])),
                _ => None,
            })
            .collect()
    };
    let (encoding, text): (Encoding, WStr) = if let Some(rest) = data.strip_prefix(b"\xef\xbb\xbf")
    {
        (Encoding::Utf8, super::nls::mb_to_unicode(CP_UTF8, 0, rest))
    } else if first == Some(0xfeff) {
        (
            Encoding::Utf16Le,
            units_of(data.get(2..).unwrap_or(&[]), false),
        )
    } else if first == Some(0xfffe) {
        (
            Encoding::Utf16Be,
            units_of(data.get(2..).unwrap_or(&[]), true),
        )
    } else {
        (Encoding::Ansi, super::nls::mb_to_unicode(CP_ACP, 0, data))
    };

    let mut sections = vec![Section {
        name: Vec::new(),
        keys: Vec::new(),
    }];
    let is_eol = |c: &u16| *c == u16::from(b'\n') || *c == u16::from(b'\r');
    let mut rest: &[u16] = &text;
    while !rest.is_empty() {
        let end = rest.iter().position(is_eol).unwrap_or(rest.len());
        let line = rest.get(..end).unwrap_or(&[]);
        let after = rest.get(end..).unwrap_or(&[]);
        let skip = after.iter().position(|c| !is_eol(c)).unwrap_or(after.len());
        rest = after.get(skip..).unwrap_or(&[]);

        let line = trim(line);
        if line.is_empty() {
            continue;
        }
        if line.first() == Some(&u16::from(b'[')) {
            // The last ']' of the line closes the name; a line without one is a key line.
            if let Some(close) = line.iter().rposition(|&c| c == u16::from(b']')) {
                let name = trim(line.get(1..close.max(1)).unwrap_or(&[]));
                // (Names and values are C strings in Wine's tree: a NUL ends them.)
                sections.push(Section {
                    name: until_nul(name).to_vec(),
                    keys: Vec::new(),
                });
                continue;
            }
            log::warn!(
                "profile: invalid section header {:?}",
                String::from_utf16_lossy(line)
            );
        }
        let (name, value) = match line.iter().position(|&c| c == u16::from(b'=')) {
            Some(eq) => {
                let name = line.get(..eq).unwrap_or(&[]);
                let name_end = name
                    .iter()
                    .rposition(|&c| !is_space(c))
                    .map_or(0, |e| e.saturating_add(1));
                let value = line.get(eq.saturating_add(1)..).unwrap_or(&[]);
                let vstart = value
                    .iter()
                    .position(|&c| !is_space(c))
                    .unwrap_or(value.len());
                (
                    name.get(..name_end).unwrap_or(&[]),
                    Some(value.get(vstart..).unwrap_or(&[]).to_vec()),
                )
            }
            None => (line, None),
        };
        let Some(section) = sections.last_mut() else {
            continue;
        };
        // Consecutive nameless lines ("=value") keep only the first.
        let prev_nameless = section.keys.last().is_some_and(|k| k.name.is_empty());
        if !name.is_empty() || !prev_nameless {
            section.keys.push(Key {
                name: until_nul(name).to_vec(),
                value: value.map(|v| until_nul(&v).to_vec()),
            });
        }
    }
    (sections, encoding)
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_Save, PROFILE_WriteMarker, PROFILE_WriteLine (LGPL-2.1-or-later)
/// The file's bytes for `sections`, in `encoding` with its byte order mark.
fn save(sections: &[Section], encoding: Encoding) -> Vec<u8> {
    let mut text: WStr = Vec::new();
    let crlf = [u16::from(b'\r'), u16::from(b'\n')];
    for s in sections {
        if !s.name.is_empty() {
            text.push(u16::from(b'['));
            text.extend_from_slice(&s.name);
            text.push(u16::from(b']'));
            text.extend_from_slice(&crlf);
        }
        for k in &s.keys {
            text.extend_from_slice(&k.name);
            if let Some(v) = &k.value {
                text.push(u16::from(b'='));
                text.extend_from_slice(v);
            }
            text.extend_from_slice(&crlf);
        }
    }
    match encoding {
        Encoding::Ansi => super::nls::unicode_to_mb(CP_ACP, &text),
        Encoding::Utf8 => {
            let mut out = b"\xef\xbb\xbf".to_vec();
            out.extend(super::nls::unicode_to_mb(CP_UTF8, &text));
            out
        }
        Encoding::Utf16Le => std::iter::once(0xfeffu16)
            .chain(text)
            .flat_map(u16::to_le_bytes)
            .collect(),
        Encoding::Utf16Be => std::iter::once(0xfeffu16)
            .chain(text)
            .flat_map(u16::to_be_bytes)
            .collect(),
    }
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_Open (LGPL-2.1-or-later)
/// PROFILE_Open: the file `filename` (NULL: win.ini) names, read; a missing file in an
/// existing directory is an empty profile (last error ERROR_FILE_NOT_FOUND). None, with the
/// last error set, when it can't be opened.
fn open(filename: Option<&[u16]>, write: bool) -> Option<Profile> {
    let name = filename.map_or_else(|| "win.ini".to_string(), String::from_utf16_lossy);
    if super::ini_file_mapped(&name) {
        crate::faked::faked!(
            "kernel32",
            "Get/WritePrivateProfile*: no IniFileMapping registry redirection (Wine's get_mapped_section_key)"
        );
    }
    // A bare name is in the Windows directory; "" opens nothing.
    let Some(guest) = super::profile_file(&name) else {
        set_last_error(ERROR_ACCESS_DENIED);
        return None;
    };
    let bare = guest != name;
    if write && super::file::overlay_only_dir(&guest) {
        set_last_error(ERROR_ACCESS_DENIED);
        return None;
    }
    // CreateFileW(GENERIC_READ [| GENERIC_WRITE], FILE_SHARE_READ | FILE_SHARE_WRITE |
    // FILE_SHARE_DELETE, OPEN_EXISTING).
    let access = GENERIC_READ | if write { GENERIC_WRITE } else { 0 };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let path = super::resolve_path(&guest);
    if super::share::conflicts(&super::share::key(&guest), access, share) {
        set_last_error(ERROR_SHARING_VIOLATION);
        return None;
    }
    let empty = |guest: String| Profile {
        sections: Vec::new(),
        encoding: Encoding::Ansi,
        changed: false,
        guest,
        bare,
    };
    match host::fs::read(&path) {
        Ok(data) => {
            set_last_error(0);
            let (sections, encoding) = load(&data);
            Some(Profile {
                sections,
                encoding,
                changed: false,
                guest,
                bare,
            })
        }
        Err(_) if host::fs::is_dir(&path) => {
            set_last_error(ERROR_ACCESS_DENIED);
            None
        }
        Err(_) if name.eq_ignore_ascii_case("win.ini") => {
            crate::faked::faked!(
                "kernel32",
                "GetProfile*/GetPrivateProfile*(win.ini): there is no win.ini, read as an empty one"
            );
            set_last_error(0);
            Some(empty(guest))
        }
        Err(_) => {
            // ERROR_PATH_NOT_FOUND when the directory is missing too. The Windows directory a
            // bare name is in always exists on Windows (made here when written); a directory
            // only the overlay has counts as one.
            let dir_ok = bare
                || path
                    .parent()
                    .is_none_or(|d| d.as_os_str().is_empty() || host::fs::is_dir(d))
                || super::file::resolve_real(&guest)
                    .parent()
                    .is_some_and(super::file::is_merged_dir);
            if dir_ok {
                set_last_error(ERROR_FILE_NOT_FOUND);
                Some(empty(guest))
            } else {
                set_last_error(ERROR_PATH_NOT_FOUND);
                None
            }
        }
    }
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_FlushFile (LGPL-2.1-or-later)
/// PROFILE_FlushFile: the profile written back if it changed.
fn flush(p: &mut Profile) -> bool {
    if !p.changed {
        return true;
    }
    // CreateFileW(GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, CREATE_ALWAYS).
    if super::share::conflicts(
        &super::share::key(&p.guest),
        GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    ) {
        set_last_error(ERROR_SHARING_VIOLATION);
        return false;
    }
    let existed = host::fs::read(super::resolve_path(&p.guest)).is_ok();
    // Windows always has its Windows directory: made here the first time a program writes a
    // bare-named profile into it.
    if p.bare
        && let Some(dir) = super::resolve_path(&p.guest).parent()
        && !host::fs::is_dir(dir)
    {
        log::info!("profile {}: making {}", p.guest, super::WINDOWS_DIR);
        if let Err(e) = host::fs::create_dir(dir) {
            log::warn!("profile {}: {}: {e}", p.guest, dir.display());
        }
    }
    // Never into the shared THESEUS_OVERLAY: a profile it supplies is written to a real copy.
    let path = match super::resolve_for_write(&p.guest, false) {
        Ok(path) => path,
        Err(code) => {
            set_last_error(code);
            return false;
        }
    };
    let bytes = save(&p.sections, p.encoding);
    let written = host::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes));
    match written {
        Ok(()) => {
            super::change::notify(&path, super::change::FILE_NOTIFY_CHANGE_LAST_WRITE);
            // CreateFileW(CREATE_ALWAYS)'s last error.
            set_last_error(if existed { ERROR_ALREADY_EXISTS } else { 0 });
            p.changed = false;
            true
        }
        Err(e) => {
            log::warn!("profile {}: {e}", p.guest);
            set_last_error(ERROR_ACCESS_DENIED);
            false
        }
    }
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_Find (LGPL-2.1-or-later)
/// PROFILE_Find: the key (section, key index) of `section_name`/`key_name`, compared without
/// surrounding spaces; with `create`, made (the names from their first non-space) when
/// missing, and with `create_always` added even when one exists.
fn find(
    sections: &mut Vec<Section>,
    section_name: &[u16],
    key_name: &[u16],
    create: bool,
    create_always: bool,
) -> Option<(usize, usize)> {
    let sec_from = section_name
        .iter()
        .position(|&c| !is_space(c))
        .unwrap_or(section_name.len());
    let section_name = section_name.get(sec_from..).unwrap_or(&[]);
    let key_from = key_name
        .iter()
        .position(|&c| !is_space(c))
        .unwrap_or(key_name.len());
    let key_name = key_name.get(key_from..).unwrap_or(&[]);
    let (sec_cmp, key_cmp) = (trim(section_name), trim(key_name));
    if let Some(si) = sections.iter().position(|s| eq_icase(&s.name, sec_cmp)) {
        let section = sections.get_mut(si)?;
        if !create_always
            && let Some(ki) = section.keys.iter().position(|k| eq_icase(&k.name, key_cmp))
        {
            return Some((si, ki));
        }
        if !create {
            return None;
        }
        section.keys.push(Key {
            name: key_name.to_vec(),
            value: None,
        });
        return Some((si, section.keys.len().saturating_sub(1)));
    }
    if !create {
        return None;
    }
    sections.push(Section {
        name: section_name.to_vec(),
        keys: vec![Key {
            name: key_name.to_vec(),
            value: None,
        }],
    });
    Some((sections.len().saturating_sub(1), 0))
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_SetString, PROFILE_DeleteKey (LGPL-2.1-or-later)
/// PROFILE_SetString: `value` (its leading spaces dropped) set, or with None the key deleted
/// (names compared exactly, without trimming).
fn set_string(
    p: &mut Profile,
    section_name: &[u16],
    key_name: &[u16],
    value: Option<&[u16]>,
    create_always: bool,
) -> bool {
    let Some(value) = value else {
        // (Every section of that name, as PROFILE_DeleteKey walks them: the first key found.)
        for s in p
            .sections
            .iter_mut()
            .filter(|s| eq_icase(&s.name, section_name))
        {
            if let Some(ki) = s.keys.iter().position(|k| eq_icase(&k.name, key_name)) {
                s.keys.remove(ki);
                p.changed = true;
                break;
            }
        }
        return true;
    };
    let Some((si, ki)) = find(&mut p.sections, section_name, key_name, true, create_always) else {
        return false;
    };
    let from = value
        .iter()
        .position(|&c| !is_space(c))
        .unwrap_or(value.len());
    let value = value.get(from..).unwrap_or(&[]);
    let Some(key) = p.sections.get_mut(si).and_then(|s| s.keys.get_mut(ki)) else {
        return false;
    };
    if key.value.as_deref() == Some(value) {
        return true;
    }
    key.value = Some(value.to_vec());
    p.changed = true;
    true
}

/// A caller's buffer of `cap` units as Wine's code writes it: the units written so far, from
/// the start; the guest's memory past them is left as it was.
struct Buf {
    v: WStr,
}

impl Buf {
    fn new() -> Self {
        Buf { v: Vec::new() }
    }

    fn set(&mut self, i: usize, u: u16) {
        if self.v.len() <= i {
            self.v.resize(i.saturating_add(1), 0);
        }
        if let Some(slot) = self.v.get_mut(i) {
            *slot = u;
        }
    }

    fn get(&self, i: usize) -> u16 {
        self.v.get(i).copied().unwrap_or(0)
    }

    /// lstrlenW at `at`.
    fn strlen(&self, at: usize) -> usize {
        until_nul(self.v.get(at..).unwrap_or(&[])).len()
    }

    /// lstrcpynW(buffer + at, src, n): at most n - 1 units and a NUL (n 0: nothing).
    fn cpyn(&mut self, at: usize, src: &[u16], n: usize) {
        if n == 0 {
            return;
        }
        let src = until_nul(src);
        let m = src.len().min(n.saturating_sub(1));
        for (i, &c) in src.iter().take(m).enumerate() {
            self.set(at.saturating_add(i), c);
        }
        self.set(at.saturating_add(m), 0);
    }
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_CopyEntry (LGPL-2.1-or-later)
/// PROFILE_CopyEntry: `value` into `buf` (at most len - 1 units), without a pair of
/// surrounding quotes.
fn copy_entry(buf: &mut Buf, value: &[u16], len: usize) {
    let value = until_nul(value);
    let mut v = value;
    let mut quote = false;
    if let [q @ (0x27 | 0x22), _, ..] = value
        && value.last() == Some(q)
    {
        quote = true;
        v = value.get(1..).unwrap_or(&[]);
    }
    buf.cpyn(0, v, len);
    if quote && len >= v.len() {
        let n = buf.strlen(0);
        if n > 0 {
            buf.set(n.saturating_sub(1), 0);
        }
    }
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_GetSection (LGPL-2.1-or-later)
/// PROFILE_GetSection: the keys of `section_name` (with `return_values`, "key=value"), each
/// NUL-terminated, then a NUL; cut to `len` units.
fn get_section(
    filename: Option<&[u16]>,
    section_name: &[u16],
    buf: &mut Buf,
    len: u32,
    return_values: bool,
) -> u32 {
    let Some(p) = open(filename, false) else {
        buf.set(0, 0);
        return 0;
    };
    let Some(section) = p.sections.iter().find(|s| eq_icase(&s.name, section_name)) else {
        buf.set(0, 0);
        buf.set(1, 0);
        return 0;
    };
    let oldlen = len;
    let mut len = len;
    let mut at = 0usize;
    for key in &section.keys {
        if len <= 2 {
            break;
        }
        if key.name.is_empty() && key.value.is_none() {
            continue;
        }
        if key.name.first() == Some(&u16::from(b';')) {
            continue; // a comment
        }
        if !return_values && key.value.is_none() {
            continue; // a line without '='
        }
        buf.cpyn(at, &key.name, len.saturating_sub(1) as usize);
        let n = buf.strlen(at);
        len = len.saturating_sub(n as u32).saturating_sub(1);
        at = at.saturating_add(n).saturating_add(1);
        if len < 2 {
            break;
        }
        if return_values && let Some(v) = &key.value {
            buf.set(at.saturating_sub(1), u16::from(b'='));
            buf.cpyn(at, v, len.saturating_sub(1) as usize);
            let n = buf.strlen(at);
            len = len.saturating_sub(n as u32).saturating_sub(1);
            at = at.saturating_add(n).saturating_add(1);
        }
    }
    buf.set(at, 0);
    if len <= 1 {
        // The last string cut short and followed by two NULs: cchReturnBuffer - 2. (A len
        // under 2: 0, where Wine wraps to 0xFFFFFFFF/0xFFFFFFFE after writing buffer[-1]; the
        // stores keep to nSize.)
        buf.set(at.saturating_sub(1), 0);
        return oldlen.saturating_sub(2);
    }
    oldlen.saturating_sub(len)
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_GetSectionNames (LGPL-2.1-or-later)
/// PROFILE_GetSectionNames: the named sections, each NUL-terminated, then a NUL; cut to `len`.
fn get_section_names(p: &Profile, buf: &mut Buf, len: u32) -> u32 {
    if len == 0 {
        return 0;
    }
    if len == 1 {
        buf.set(0, 0);
        return 0;
    }
    let mut buflen = len.saturating_sub(1) as usize;
    let mut at = 0usize;
    for s in p.sections.iter().filter(|s| !s.name.is_empty()) {
        let tmplen = s.name.len().saturating_add(1);
        if tmplen >= buflen {
            if buflen > 0 {
                for (i, &c) in s.name.iter().take(buflen.saturating_sub(1)).enumerate() {
                    buf.set(at.saturating_add(i), c);
                }
                at = at.saturating_add(buflen.saturating_sub(1));
                buf.set(at, 0);
                at = at.saturating_add(1);
            }
            buf.set(at, 0);
            return len.saturating_sub(2);
        }
        for (i, &c) in s.name.iter().enumerate() {
            buf.set(at.saturating_add(i), c);
        }
        buf.set(at.saturating_add(s.name.len()), 0);
        at = at.saturating_add(tmplen);
        buflen = buflen.saturating_sub(tmplen);
    }
    buf.set(at, 0);
    at as u32
}

// provenance: wine-port dlls/kernel32/profile.c PROFILE_DeleteSection (LGPL-2.1-or-later)
/// delete_section (without the registry mapping) and PROFILE_DeleteSection.
fn delete_section(filename: Option<&[u16]>, name: Option<&[u16]>) -> bool {
    let Some(mut p) = open(filename, true) else {
        return false;
    };
    // (Wine compares a NULL name, which faults; here it is ERROR_FILE_NOT_FOUND, as a NULL
    // section with a key is.)
    let Some(name) = name else {
        set_last_error(ERROR_FILE_NOT_FOUND);
        return false;
    };
    if let Some(i) = p.sections.iter().position(|s| eq_icase(&s.name, name)) {
        p.sections.remove(i);
        p.changed = true;
        flush(&mut p);
    }
    true
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileSectionNamesW (LGPL-2.1-or-later)
fn section_names_w(buf: &mut Buf, size: u32, filename: Option<&[u16]>) -> u32 {
    match open(filename, false) {
        Some(p) => get_section_names(&p, buf, size),
        None => 0,
    }
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileStringW (LGPL-2.1-or-later)
/// GetPrivateProfileStringW into `buf` (the caller has one: `len` > 0).
fn string_w(
    section: Option<&[u16]>,
    entry: Option<&[u16]>,
    def_val: Option<&[u16]>,
    buf: &mut Buf,
    len: u32,
    filename: Option<&[u16]>,
) -> u32 {
    let def_val = def_val.unwrap_or(&[]);
    let Some(section) = section else {
        return section_names_w(buf, len, filename);
    };
    let Some(entry) = entry else {
        let ret = get_section(filename, section, buf, len, false);
        if buf.get(0) == 0 {
            copy_entry(buf, def_val, len as usize);
            return buf.strlen(0) as u32;
        }
        return ret;
    };
    // The default without trailing ' ' (its first character stays).
    let mut def = def_val;
    while def.len() > 1 && def.last() == Some(&u16::from(b' ')) {
        def = def.get(..def.len().saturating_sub(1)).unwrap_or(&[]);
    }
    match open(filename, false) {
        Some(mut p) => {
            let found = find(&mut p.sections, section, entry, false, false)
                .and_then(|(si, ki)| p.sections.get(si)?.keys.get(ki)?.value.clone());
            copy_entry(buf, found.as_deref().unwrap_or(def), len as usize);
        }
        None => buf.cpyn(0, def, len as usize),
    }
    buf.strlen(0) as u32
}

// provenance: wine-port dlls/kernel32/profile.c WritePrivateProfileStringW (LGPL-2.1-or-later)
fn write_string_w(
    section: Option<&[u16]>,
    entry: Option<&[u16]>,
    string: Option<&[u16]>,
    filename: Option<&[u16]>,
) -> bool {
    if section.is_none() && entry.is_none() && string.is_none() {
        // The documented flush: nothing is cached here.
        return false;
    }
    let Some(entry) = entry else {
        return delete_section(filename, section);
    };
    let Some(mut p) = open(filename, true) else {
        return false;
    };
    let Some(section) = section else {
        set_last_error(ERROR_FILE_NOT_FOUND);
        return false;
    };
    set_string(&mut p, section, entry, string, false) && flush(&mut p)
}

// provenance: wine-port dlls/kernel32/profile.c WritePrivateProfileSectionW, PROFILE_DeleteAllKeys (LGPL-2.1-or-later)
/// WritePrivateProfileSectionW of `string`'s "key=value" entries (a list ending in an empty
/// one).
fn write_section_w(
    section: Option<&[u16]>,
    string: Option<&[WStr]>,
    filename: Option<&[u16]>,
) -> bool {
    if section.is_none() && string.is_none() {
        return false;
    }
    let Some(entries) = string else {
        return delete_section(filename, section);
    };
    let Some(mut p) = open(filename, true) else {
        return false;
    };
    // (Wine passes a NULL section on, which faults.)
    let Some(section) = section else {
        set_last_error(ERROR_FILE_NOT_FOUND);
        return false;
    };
    for s in p.sections.iter_mut().filter(|s| eq_icase(&s.name, section)) {
        if !s.keys.is_empty() {
            s.keys.clear();
            p.changed = true;
        }
    }
    let mut ret = true;
    for e in entries {
        if !ret {
            break;
        }
        if let Some(eq) = e.iter().position(|&c| c == u16::from(b'=')) {
            let key = e.get(..eq).unwrap_or(&[]);
            let value = e.get(eq.saturating_add(1)..).unwrap_or(&[]);
            ret = set_string(&mut p, section, key, Some(value), true);
        }
    }
    ret && flush(&mut p)
}

// provenance: wine-port dlls/kernel32/profile.c get_hex_byte (LGPL-2.1-or-later)
/// get_hex_byte: two hex digits (either case), or None.
fn hex_byte(p: &[u16]) -> Option<u8> {
    let digit = |c: u16| -> Option<u8> {
        let c = u8::try_from(c).ok()?;
        match c {
            b'0'..=b'9' => Some(c.wrapping_sub(b'0')),
            b'A'..=b'Z' => Some(c.wrapping_sub(b'A').wrapping_add(10)),
            b'a'..=b'z' => Some(c.wrapping_sub(b'a').wrapping_add(10)),
            _ => None,
        }
    };
    let hi = digit(*p.first()?)?;
    let lo = digit(*p.get(1)?)?;
    Some(hi.wrapping_shl(4).wrapping_add(lo))
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileStructW (LGPL-2.1-or-later)
/// GetPrivateProfileStructW's bytes: `len` bytes as hex and a checksum byte (the bytes' sum).
/// The bytes read (Wine stores each before it compares the checksum) and whether all were
/// there and the checksum matched. Failures set Windows' last errors, which Wine doesn't
/// (its tests' todo_wine, dlls/kernel32/tests/profile.c test_profile_struct):
/// ERROR_BAD_LENGTH for a value of another length, ERROR_INVALID_DATA for a character that
/// isn't hex or a wrong checksum.
fn struct_w(
    section: Option<&[u16]>,
    key: Option<&[u16]>,
    len: u32,
    filename: Option<&[u16]>,
) -> (Vec<u8>, bool) {
    // Wine reads into 2 * len + 3 units, so a value one character too long is cut to the right
    // length and fails only its checksum; Windows says ERROR_BAD_LENGTH there (test_profile_struct
    // "16361637475730083", todo_wine): one unit more makes it a length mismatch.
    let cap = len.saturating_mul(2).saturating_add(4);
    let mut buf = Buf::new();
    if string_w(section, key, None, &mut buf, cap, filename)
        != len.saturating_mul(2).saturating_add(2)
    {
        set_last_error(ERROR_BAD_LENGTH);
        return (Vec::new(), false);
    }
    let text = buf.v;
    let mut data = Vec::new();
    let mut sum: u8 = 0;
    let mut at = 0usize;
    for _ in 0..len {
        let Some(v) = hex_byte(text.get(at..).unwrap_or(&[])) else {
            set_last_error(ERROR_INVALID_DATA);
            return (data, false);
        };
        data.push(v);
        sum = sum.wrapping_add(v);
        at = at.saturating_add(2);
    }
    let ok = hex_byte(text.get(at..).unwrap_or(&[])) == Some(sum);
    if !ok {
        set_last_error(ERROR_INVALID_DATA);
    }
    (data, ok)
}

// provenance: wine-port dlls/kernel32/profile.c WritePrivateProfileStructW (LGPL-2.1-or-later)
fn write_struct_w(
    section: Option<&[u16]>,
    key: Option<&[u16]>,
    data: Option<&[u8]>,
    filename: Option<&[u16]>,
) -> bool {
    let Some(data) = data else {
        // With all three NULL, the flush; else the key deleted.
        return write_string_w(section, key, None, filename);
    };
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let hex = |n: u8| u16::from(*HEX.get(usize::from(n & 0xf)).unwrap_or(&b'0'));
    let mut s: WStr = Vec::with_capacity(data.len().saturating_mul(2).saturating_add(2));
    let mut sum: u32 = 0;
    for &b in data {
        s.push(hex(b >> 4));
        s.push(hex(b));
        sum = sum.wrapping_add(u32::from(b));
    }
    s.push(hex((sum >> 4) as u8));
    s.push(hex(sum as u8));
    write_string_w(section, key, Some(&s), filename)
}

// ---- Guest strings and buffers.

/// A NUL-terminated ANSI string at `addr` in UTF-16 (RtlCreateUnicodeStringFromAsciiz); None
/// for NULL.
fn a_arg(ctx: &Context, addr: u32) -> Option<WStr> {
    (addr != 0).then(|| {
        let bytes = crate::guest::cstr(&ctx.memory, addr).unwrap_or(&[]);
        super::nls::mb_to_unicode(CP_ACP, 0, bytes)
    })
}

/// A NUL-terminated UTF-16 string at `addr`; None for NULL.
fn w_arg(ctx: &Context, addr: u32) -> Option<WStr> {
    if addr == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = addr;
    while let Some(&[a, b]) = crate::guest::bytes(&ctx.memory, at, 2) {
        let u = u16::from_le_bytes([a, b]);
        if u == 0 {
            break;
        }
        out.push(u);
        at = at.wrapping_add(2);
    }
    Some(out)
}

/// The units `buf` wrote, stored at guest `addr`, at most `cap` (the caller's nSize) of them:
/// Wine's PROFILE_GetSection writes buffer[0] and buffer[1] for any len, and buffer[-1] for a len
/// under 2; Windows writes nothing past nSize, nor here. False for a bad pointer (Wine and
/// Windows fault: guest::bad_pointer, ERROR_NOACCESS).
fn store_w(ctx: &mut Context, call: &str, addr: u32, buf: &Buf, cap: u32) -> bool {
    let bytes: Vec<u8> = buf
        .v
        .iter()
        .take(cap as usize)
        .flat_map(|u| u.to_le_bytes())
        .collect();
    store_a(ctx, call, addr, &bytes, bytes.len() as u32)
}

/// `bytes` stored at guest `addr`, at most `cap` (the caller's nSize) of them; false for a bad
/// pointer (guest::bad_pointer).
fn store_a(ctx: &mut Context, call: &str, addr: u32, bytes: &[u8], cap: u32) -> bool {
    let bytes = bytes.get(..cap as usize).unwrap_or(bytes);
    if bytes.is_empty() {
        return true;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, addr, bytes) {
        crate::guest::bad_pointer(call, addr);
        return false;
    }
    true
}

/// WideCharToMultiByte(CP_ACP) of `units` into `cap` bytes: the bytes that fit, and whether
/// all did (Wine's conversion fills the buffer, then fails with ERROR_INSUFFICIENT_BUFFER).
fn to_ansi(units: &[u16], cap: usize) -> (Vec<u8>, bool) {
    let mut bytes = super::nls::unicode_to_mb(CP_ACP, units);
    let fits = bytes.len() <= cap;
    bytes.truncate(cap);
    (bytes, fits)
}

/// A list of NUL-terminated strings ending in an empty one, at `addr`, as `read` reads one.
fn list_arg(ctx: &Context, addr: u32, wide: bool) -> Option<Vec<WStr>> {
    if addr == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = addr;
    loop {
        let s = if wide {
            w_arg(ctx, at).unwrap_or_default()
        } else {
            a_arg(ctx, at).unwrap_or_default()
        };
        if s.is_empty() {
            return Some(out);
        }
        // (The next string: past this one's units, or its bytes in the ANSI code page.)
        let size = if wide {
            s.len().saturating_add(1).saturating_mul(2)
        } else {
            crate::guest::cstr(&ctx.memory, at)
                .map_or(0, <[u8]>::len)
                .saturating_add(1)
        };
        out.push(s);
        at = at.wrapping_add(size as u32);
    }
}

// ---- Exports.

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileStringA (LGPL-2.1-or-later)
// Wine: dlls/kernel32/profile.c GetPrivateProfileStringA
#[win32_derive::dllexport]
pub fn GetPrivateProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    let (section, entry) = (a_arg(ctx, lpAppName), a_arg(ctx, lpKeyName));
    let (def, file) = (a_arg(ctx, lpDefault), a_arg(ctx, lpFileName));
    if lpReturnedString == 0 || nSize == 0 {
        return 0;
    }
    let mut buf = Buf::new();
    let retw = string_w(
        section.as_deref(),
        entry.as_deref(),
        def.as_deref(),
        &mut buf,
        nSize,
        file.as_deref(),
    );
    let cap = nSize.saturating_sub(1) as usize;
    let mut out = Vec::new();
    if retw > 0 {
        let units = buf.v.get(..retw as usize).unwrap_or(&buf.v);
        // (Too long: the bytes that fit, len - 1.)
        out = to_ansi(units, cap).0;
    }
    let ret = out.len() as u32;
    out.push(0);
    // A section or key list ends in two NULs on Windows also when it was cut short (Wine's
    // tests' todo_wine at dlls/kernel32/tests/profile.c 806-819: "section1\0secti\0\0" in 16
    // bytes; Wine converts only the list's first terminator): the list's units with both NULs,
    // within nSize.
    if (section.is_none() || entry.is_none()) && retw > 0 {
        let end = (retw as usize).saturating_add(2).min(buf.v.len());
        let all = to_ansi(buf.v.get(..end).unwrap_or(&buf.v), nSize as usize).0;
        if all.len() > out.len() && all.get(..ret as usize) == out.get(..ret as usize) {
            out = all;
        }
    }
    if !store_a(
        ctx,
        "GetPrivateProfileStringA",
        lpReturnedString,
        &out,
        nSize,
    ) {
        return 0;
    }
    ret
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileStringW (LGPL-2.1-or-later)
// Wine: dlls/kernel32/profile.c GetPrivateProfileStringW
#[win32_derive::dllexport]
pub fn GetPrivateProfileStringW(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    if lpReturnedString == 0 || nSize == 0 {
        return 0;
    }
    let (section, entry) = (w_arg(ctx, lpAppName), w_arg(ctx, lpKeyName));
    let (def, file) = (w_arg(ctx, lpDefault), w_arg(ctx, lpFileName));
    let mut buf = Buf::new();
    let ret = string_w(
        section.as_deref(),
        entry.as_deref(),
        def.as_deref(),
        &mut buf,
        nSize,
        file.as_deref(),
    );
    if !store_w(
        ctx,
        "GetPrivateProfileStringW",
        lpReturnedString,
        &buf,
        nSize,
    ) {
        return 0;
    }
    ret
}

// Wine: dlls/kernel32/profile.c GetProfileStringA
#[win32_derive::dllexport]
pub fn GetProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
) -> u32 {
    // (A NULL file name is win.ini.)
    GetPrivateProfileStringA(
        ctx,
        lpAppName,
        lpKeyName,
        lpDefault,
        lpReturnedString,
        nSize,
        0,
    )
}

// Wine: dlls/kernel32/profile.c GetProfileStringW
#[win32_derive::dllexport]
pub fn GetProfileStringW(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
) -> u32 {
    if lpReturnedString == 0 || nSize == 0 {
        return 0;
    }
    let (section, entry, def) = (
        w_arg(ctx, lpAppName),
        w_arg(ctx, lpKeyName),
        w_arg(ctx, lpDefault),
    );
    let mut buf = Buf::new();
    let ret = string_w(
        section.as_deref(),
        entry.as_deref(),
        def.as_deref(),
        &mut buf,
        nSize,
        Some(&win_ini()),
    );
    if !store_w(ctx, "GetProfileStringW", lpReturnedString, &buf, nSize) {
        return 0;
    }
    ret
}

/// "win.ini" in UTF-16.
fn win_ini() -> WStr {
    "win.ini".encode_utf16().collect()
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileIntW (LGPL-2.1-or-later)
/// GetPrivateProfileIntW: the value read into 30 units, empty or missing the default, else
/// RtlUnicodeStringToInteger of it (up to its first NUL: a section or key list's first name).
fn int_w(
    section: Option<&[u16]>,
    entry: Option<&[u16]>,
    def_val: i32,
    filename: Option<&[u16]>,
) -> i32 {
    let mut buf = Buf::new();
    let empty: WStr = Vec::new();
    if string_w(section, entry, Some(&empty), &mut buf, 30, filename) == 0 {
        return def_val;
    }
    let text = until_nul(&buf.v);
    if text.is_empty() {
        return def_val;
    }
    super::rtl_unicode_string_to_integer(&String::from_utf16_lossy(text))
}

// Wine: dlls/kernel32/profile.c GetPrivateProfileIntA
#[win32_derive::dllexport]
pub fn GetPrivateProfileIntA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    nDefault: i32,
    lpFileName: u32,
) -> i32 {
    let (section, entry, file) = (
        a_arg(ctx, lpAppName),
        a_arg(ctx, lpKeyName),
        a_arg(ctx, lpFileName),
    );
    int_w(
        section.as_deref(),
        entry.as_deref(),
        nDefault,
        file.as_deref(),
    )
}

// Wine: dlls/kernel32/profile.c GetPrivateProfileIntW
#[win32_derive::dllexport]
pub fn GetPrivateProfileIntW(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    nDefault: i32,
    lpFileName: u32,
) -> i32 {
    let (section, entry, file) = (
        w_arg(ctx, lpAppName),
        w_arg(ctx, lpKeyName),
        w_arg(ctx, lpFileName),
    );
    int_w(
        section.as_deref(),
        entry.as_deref(),
        nDefault,
        file.as_deref(),
    )
}

// Wine: dlls/kernel32/profile.c GetProfileIntA
#[win32_derive::dllexport]
pub fn GetProfileIntA(ctx: &mut Context, lpAppName: u32, lpKeyName: u32, nDefault: i32) -> i32 {
    GetPrivateProfileIntA(ctx, lpAppName, lpKeyName, nDefault, 0)
}

// Wine: dlls/kernel32/profile.c GetProfileIntW
#[win32_derive::dllexport]
pub fn GetProfileIntW(ctx: &mut Context, lpAppName: u32, lpKeyName: u32, nDefault: i32) -> i32 {
    GetPrivateProfileIntW(ctx, lpAppName, lpKeyName, nDefault, 0)
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileSectionW (LGPL-2.1-or-later)
fn section_w(section: Option<&[u16]>, buf: &mut Buf, len: u32, filename: Option<&[u16]>) -> u32 {
    let Some(section) = section else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    get_section(filename, section, buf, len, true)
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileSectionA (LGPL-2.1-or-later)
// Wine: dlls/kernel32/profile.c GetPrivateProfileSectionA
#[win32_derive::dllexport]
pub fn GetPrivateProfileSectionA(
    ctx: &mut Context,
    lpAppName: u32,
    lpReturnedString: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    if lpAppName == 0 || lpReturnedString == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let (section, file) = (a_arg(ctx, lpAppName), a_arg(ctx, lpFileName));
    let len2 = nSize.saturating_mul(2);
    let mut buf = Buf::new();
    let mut retw = section_w(section.as_deref(), &mut buf, len2, file.as_deref());
    let mut out: Vec<u8>;
    let ret;
    if retw != 0 {
        if retw == len2.wrapping_sub(2) {
            retw = retw.wrapping_add(1); // overflow
        }
        let units = buf
            .v
            .get(..retw.saturating_add(1) as usize)
            .unwrap_or(&buf.v);
        let (bytes, fits) = to_ansi(units, nSize as usize);
        out = bytes;
        if !fits || out.len() == nSize as usize {
            // Overflow: cut, two NULs at the end (nSize under 2: 0, where Wine's wraps).
            ret = nSize.saturating_sub(2);
            if let Some(b) = out.get_mut(nSize.wrapping_sub(2) as usize) {
                *b = 0;
            }
            if let Some(b) = out.get_mut(nSize.wrapping_sub(1) as usize) {
                *b = 0;
            }
        } else {
            ret = (out.len() as u32).saturating_sub(1);
        }
    } else {
        out = vec![0, 0];
        ret = 0;
    }
    if !store_a(
        ctx,
        "GetPrivateProfileSectionA",
        lpReturnedString,
        &out,
        nSize,
    ) {
        return 0;
    }
    ret
}

// Wine: dlls/kernel32/profile.c GetPrivateProfileSectionW
#[win32_derive::dllexport]
pub fn GetPrivateProfileSectionW(
    ctx: &mut Context,
    lpAppName: u32,
    lpReturnedString: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    if lpAppName == 0 || lpReturnedString == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let (section, file) = (w_arg(ctx, lpAppName), w_arg(ctx, lpFileName));
    let mut buf = Buf::new();
    let ret = section_w(section.as_deref(), &mut buf, nSize, file.as_deref());
    if !store_w(
        ctx,
        "GetPrivateProfileSectionW",
        lpReturnedString,
        &buf,
        nSize,
    ) {
        return 0;
    }
    ret
}

// Wine: dlls/kernel32/profile.c GetProfileSectionA
#[win32_derive::dllexport]
pub fn GetProfileSectionA(
    ctx: &mut Context,
    lpAppName: u32,
    lpReturnedString: u32,
    nSize: u32,
) -> u32 {
    GetPrivateProfileSectionA(ctx, lpAppName, lpReturnedString, nSize, 0)
}

// Wine: dlls/kernel32/profile.c GetProfileSectionW
#[win32_derive::dllexport]
pub fn GetProfileSectionW(
    ctx: &mut Context,
    lpAppName: u32,
    lpReturnedString: u32,
    nSize: u32,
) -> u32 {
    GetPrivateProfileSectionW(ctx, lpAppName, lpReturnedString, nSize, 0)
}

// provenance: wine-port dlls/kernel32/profile.c GetPrivateProfileSectionNamesA (LGPL-2.1-or-later)
// Wine: dlls/kernel32/profile.c GetPrivateProfileSectionNamesA
#[win32_derive::dllexport]
pub fn GetPrivateProfileSectionNamesA(
    ctx: &mut Context,
    lpszReturnBuffer: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    let file = a_arg(ctx, lpFileName);
    let mut buf = Buf::new();
    let retw = if lpszReturnBuffer == 0 {
        0
    } else {
        section_names_w(&mut buf, nSize, file.as_deref())
    };
    if nSize == 0 || lpszReturnBuffer == 0 {
        return 0;
    }
    if retw == 0 {
        store_a(
            ctx,
            "GetPrivateProfileSectionNamesA",
            lpszReturnBuffer,
            &[0],
            nSize,
        );
        return 0;
    }
    let units = buf
        .v
        .get(..retw.saturating_add(1) as usize)
        .unwrap_or(&buf.v);
    let cap = nSize.saturating_sub(1) as usize;
    let (bytes, fits) = to_ansi(units, cap);
    if fits && !bytes.is_empty() {
        let ret = (bytes.len() as u32).saturating_sub(1);
        // Windows also writes the list's second NUL, within nSize (Wine's tests' todo_wine at
        // dlls/kernel32/tests/profile.c 302-315: 28 and 27 bytes; Wine converts only the first).
        let end = (retw as usize).saturating_add(2).min(buf.v.len());
        let all = to_ansi(buf.v.get(..end).unwrap_or(&buf.v), nSize as usize).0;
        let out = if all.len() > bytes.len() && all.get(..bytes.len()) == Some(bytes.as_slice()) {
            all
        } else {
            bytes
        };
        if !store_a(
            ctx,
            "GetPrivateProfileSectionNamesA",
            lpszReturnBuffer,
            &out,
            nSize,
        ) {
            return 0;
        }
        ret
    } else {
        let mut out = bytes;
        out.push(0); // buffer[size - 1]
        if !store_a(
            ctx,
            "GetPrivateProfileSectionNamesA",
            lpszReturnBuffer,
            &out,
            nSize,
        ) {
            return 0;
        }
        nSize.saturating_sub(2)
    }
}

// Wine: dlls/kernel32/profile.c GetPrivateProfileSectionNamesW
#[win32_derive::dllexport]
pub fn GetPrivateProfileSectionNamesW(
    ctx: &mut Context,
    lpszReturnBuffer: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    if lpszReturnBuffer == 0 {
        return 0;
    }
    let file = w_arg(ctx, lpFileName);
    let mut buf = Buf::new();
    let ret = section_names_w(&mut buf, nSize, file.as_deref());
    if !store_w(
        ctx,
        "GetPrivateProfileSectionNamesW",
        lpszReturnBuffer,
        &buf,
        nSize,
    ) {
        return 0;
    }
    ret
}

// Wine: dlls/kernel32/profile.c WritePrivateProfileStringA
#[win32_derive::dllexport]
pub fn WritePrivateProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpString: u32,
    lpFileName: u32,
) -> bool {
    let (section, entry) = (a_arg(ctx, lpAppName), a_arg(ctx, lpKeyName));
    let (string, file) = (a_arg(ctx, lpString), a_arg(ctx, lpFileName));
    let ok = write_string_w(
        section.as_deref(),
        entry.as_deref(),
        string.as_deref(),
        file.as_deref(),
    );
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernel32/profile.c WritePrivateProfileStringW
#[win32_derive::dllexport]
pub fn WritePrivateProfileStringW(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpString: u32,
    lpFileName: u32,
) -> bool {
    let (section, entry) = (w_arg(ctx, lpAppName), w_arg(ctx, lpKeyName));
    let (string, file) = (w_arg(ctx, lpString), w_arg(ctx, lpFileName));
    let ok = write_string_w(
        section.as_deref(),
        entry.as_deref(),
        string.as_deref(),
        file.as_deref(),
    );
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernel32/profile.c WriteProfileStringA
#[win32_derive::dllexport]
pub fn WriteProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpString: u32,
) -> bool {
    WritePrivateProfileStringA(ctx, lpAppName, lpKeyName, lpString, 0)
}

// Wine: dlls/kernel32/profile.c WriteProfileStringW
#[win32_derive::dllexport]
pub fn WriteProfileStringW(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpString: u32,
) -> bool {
    let (section, entry, string) = (
        w_arg(ctx, lpAppName),
        w_arg(ctx, lpKeyName),
        w_arg(ctx, lpString),
    );
    let ok = write_string_w(
        section.as_deref(),
        entry.as_deref(),
        string.as_deref(),
        Some(&win_ini()),
    );
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernel32/profile.c WritePrivateProfileSectionA
#[win32_derive::dllexport]
pub fn WritePrivateProfileSectionA(
    ctx: &mut Context,
    lpAppName: u32,
    lpString: u32,
    lpFileName: u32,
) -> bool {
    let (section, file) = (a_arg(ctx, lpAppName), a_arg(ctx, lpFileName));
    let list = list_arg(ctx, lpString, false);
    let ok = write_section_w(section.as_deref(), list.as_deref(), file.as_deref());
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernel32/profile.c WritePrivateProfileSectionW
#[win32_derive::dllexport]
pub fn WritePrivateProfileSectionW(
    ctx: &mut Context,
    lpAppName: u32,
    lpString: u32,
    lpFileName: u32,
) -> bool {
    let (section, file) = (w_arg(ctx, lpAppName), w_arg(ctx, lpFileName));
    let list = list_arg(ctx, lpString, true);
    let ok = write_section_w(section.as_deref(), list.as_deref(), file.as_deref());
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernel32/profile.c WriteProfileSectionA
#[win32_derive::dllexport]
pub fn WriteProfileSectionA(ctx: &mut Context, lpAppName: u32, lpString: u32) -> bool {
    WritePrivateProfileSectionA(ctx, lpAppName, lpString, 0)
}

// Wine: dlls/kernel32/profile.c WriteProfileSectionW
#[win32_derive::dllexport]
pub fn WriteProfileSectionW(ctx: &mut Context, lpAppName: u32, lpString: u32) -> bool {
    WritePrivateProfileSectionW(ctx, lpAppName, lpString, 0)
}

/// WritePrivateProfileStruct's data argument: `len` bytes at `addr`; Ok(None) for NULL (the key
/// is deleted), Err for bytes that aren't all guest memory (Wine and Windows fault reading them:
/// guest::bad_pointer, and the call fails without writing).
fn struct_bytes(ctx: &Context, call: &str, addr: u32, len: u32) -> Result<Option<Vec<u8>>, ()> {
    if addr == 0 {
        return Ok(None);
    }
    match crate::guest::bytes(&ctx.memory, addr, len as usize) {
        Some(b) => Ok(Some(b.to_vec())),
        None => {
            crate::guest::bad_pointer(call, addr);
            Err(())
        }
    }
}

/// GetPrivateProfileStruct's result stored: the bytes Wine wrote before it failed or compared
/// the checksum.
fn store_struct(
    ctx: &mut Context,
    call: &str,
    addr: u32,
    data: &[u8],
    size: u32,
    ok: bool,
) -> bool {
    store_a(ctx, call, addr, data, size) && ok
}

// Wine: dlls/kernel32/profile.c GetPrivateProfileStructA
#[win32_derive::dllexport]
pub fn GetPrivateProfileStructA(
    ctx: &mut Context,
    lpszSection: u32,
    lpszKey: u32,
    lpStruct: u32,
    uSizeStruct: u32,
    szFile: u32,
) -> bool {
    let (section, key, file) = (
        a_arg(ctx, lpszSection),
        a_arg(ctx, lpszKey),
        a_arg(ctx, szFile),
    );
    let (data, ok) = struct_w(
        section.as_deref(),
        key.as_deref(),
        uSizeStruct,
        file.as_deref(),
    );
    store_struct(
        ctx,
        "GetPrivateProfileStructA",
        lpStruct,
        &data,
        uSizeStruct,
        ok,
    )
}

// Wine: dlls/kernel32/profile.c GetPrivateProfileStructW
#[win32_derive::dllexport]
pub fn GetPrivateProfileStructW(
    ctx: &mut Context,
    lpszSection: u32,
    lpszKey: u32,
    lpStruct: u32,
    uSizeStruct: u32,
    szFile: u32,
) -> bool {
    let (section, key, file) = (
        w_arg(ctx, lpszSection),
        w_arg(ctx, lpszKey),
        w_arg(ctx, szFile),
    );
    let (data, ok) = struct_w(
        section.as_deref(),
        key.as_deref(),
        uSizeStruct,
        file.as_deref(),
    );
    store_struct(
        ctx,
        "GetPrivateProfileStructW",
        lpStruct,
        &data,
        uSizeStruct,
        ok,
    )
}

// Wine: dlls/kernel32/profile.c WritePrivateProfileStructA
#[win32_derive::dllexport]
pub fn WritePrivateProfileStructA(
    ctx: &mut Context,
    lpszSection: u32,
    lpszKey: u32,
    lpStruct: u32,
    uSizeStruct: u32,
    szFile: u32,
) -> bool {
    let (section, key, file) = (
        a_arg(ctx, lpszSection),
        a_arg(ctx, lpszKey),
        a_arg(ctx, szFile),
    );
    let Ok(data) = struct_bytes(ctx, "WritePrivateProfileStructA", lpStruct, uSizeStruct) else {
        return false;
    };
    let ok = write_struct_w(
        section.as_deref(),
        key.as_deref(),
        data.as_deref(),
        file.as_deref(),
    );
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernel32/profile.c WritePrivateProfileStructW
#[win32_derive::dllexport]
pub fn WritePrivateProfileStructW(
    ctx: &mut Context,
    lpszSection: u32,
    lpszKey: u32,
    lpStruct: u32,
    uSizeStruct: u32,
    szFile: u32,
) -> bool {
    let (section, key, file) = (
        w_arg(ctx, lpszSection),
        w_arg(ctx, lpszKey),
        w_arg(ctx, szFile),
    );
    let Ok(data) = struct_bytes(ctx, "WritePrivateProfileStructW", lpStruct, uSizeStruct) else {
        return false;
    };
    let ok = write_struct_w(
        section.as_deref(),
        key.as_deref(),
        data.as_deref(),
        file.as_deref(),
    );
    super::dirchanges::deliver(ctx);
    ok
}
