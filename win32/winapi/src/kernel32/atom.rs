//! Atom tables: the global one (GlobalAddAtom and friends, shared by the window classes and
//! properties user32 registers) and the process's local one (AddAtom and friends). An atom is
//! a 16-bit number: 1 to 0xBFFF are integral atoms (the number itself, or a "#1234" name);
//! string atoms are numbered from 0xC000 by their slot in the table, match case-insensitively
//! (RtlUpcaseUnicodeChar) and keep the case they were first added with. Names are kept as
//! UTF-16, as Windows keeps them; the A forms convert through the ANSI code page (1252).
// provenance-default: wine-informed (dlls/kernel32/atom.c; dlls/ntdll/atom.c and
// dlls/ntdll/unix/sync.c is_integral_atom/integral_atom_name; server/atom.c)

use runtime::Context;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_MORE_DATA: u32 = 234;

/// MAXINTATOM: the first string atom.
const MAXINTATOM: u16 = 0xc000;
/// The longest atom name (MAX_ATOM_LEN), in UTF-16 units.
const MAX_ATOM_LEN: usize = 255;

/// One atom table: slot `i` is atom 0xC000 + i, a name and its reference count (0: free).
pub(crate) struct Table {
    names: Vec<(Vec<u16>, u32)>,
}

impl Table {
    const fn new() -> Self {
        Table { names: Vec::new() }
    }

    fn position(&self, name: &[u16]) -> Option<usize> {
        self.names
            .iter()
            .position(|n| n.1 > 0 && same_name(&n.0, name))
    }

    /// The atom for `name`, one reference more if it is there, else a new one in the first
    /// free slot; None when the table is full (16384 string atoms).
    fn add(&mut self, name: &[u16]) -> Option<u16> {
        if let Some(i) = self.position(name) {
            if let Some(n) = self.names.get_mut(i) {
                n.1 = n.1.saturating_add(1);
            }
            return atom_of(i);
        }
        let i = match self.names.iter().position(|n| n.1 == 0) {
            Some(i) => i,
            None => self.names.len(),
        };
        let atom = atom_of(i)?;
        match self.names.get_mut(i) {
            Some(n) => *n = (name.to_vec(), 1),
            None => self.names.push((name.to_vec(), 1)),
        }
        Some(atom)
    }

    fn find(&self, name: &[u16]) -> Option<u16> {
        self.position(name).and_then(atom_of)
    }

    /// One reference less on string atom `atom`; false if it isn't in the table.
    fn delete(&mut self, atom: u16) -> bool {
        match index_of(atom).and_then(|i| self.names.get_mut(i)) {
            Some(n) if n.1 > 0 => {
                n.1 = n.1.saturating_sub(1);
                true
            }
            _ => false,
        }
    }

    /// The name of `atom` ("#n" for an integral one); Err(status error) for 0 (invalid
    /// parameter) or a string atom not in the table (invalid handle).
    fn name(&self, atom: u16) -> Result<Vec<u16>, u32> {
        if atom == 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if atom < MAXINTATOM {
            return Ok(format!("#{atom}").encode_utf16().collect());
        }
        match index_of(atom).and_then(|i| self.names.get(i)) {
            Some(n) if n.1 > 0 => Ok(n.0.clone()),
            _ => Err(ERROR_INVALID_HANDLE),
        }
    }
}

static GLOBAL: std::sync::Mutex<Table> = std::sync::Mutex::new(Table::new());
static LOCAL: std::sync::Mutex<Table> = std::sync::Mutex::new(Table::new());

fn table(global: bool) -> std::sync::MutexGuard<'static, Table> {
    if global { &GLOBAL } else { &LOCAL }
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Names compare as RtlCompareUnicodeStrings(case-insensitive) does: each unit upper-cased.
fn same_name(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(&x, &y)| super::nls::upcase_unit(x) == super::nls::upcase_unit(y))
}

/// String atoms are 0xC000 up to 0xFFFF: index `i` of the table, if it has a number.
fn atom_of(i: usize) -> Option<u16> {
    u16::try_from(i).ok()?.checked_add(MAXINTATOM)
}

/// The table index of string atom `atom`, if it is one.
fn index_of(atom: u16) -> Option<usize> {
    atom.checked_sub(MAXINTATOM).map(usize::from)
}

/// What a name (or MAKEINTATOM pointer) stands for.
enum Name {
    /// An integral atom (a MAKEINTATOM pointer, or "#" and decimal digits).
    Integral(u16),
    /// A string atom's name, 1 to 255 units.
    Str(Vec<u16>),
}

/// Wine: dlls/ntdll/unix/sync.c is_integral_atom (and dlls/ntdll/atom.c's twin): "#" and one
/// or more decimal digits is an integral atom, the number in RTL_ATOM arithmetic (mod 0x10000),
/// 0 or 0xC000 and up ERROR_INVALID_PARAMETER; otherwise an empty name is
/// STATUS_OBJECT_NAME_INVALID (ERROR_INVALID_NAME) and one longer than 255 units
/// ERROR_INVALID_PARAMETER.
fn classify(name: Vec<u16>) -> Result<Name, u32> {
    if name.is_empty() {
        return Err(ERROR_INVALID_NAME);
    }
    if name.first() == Some(&u16::from(b'#'))
        && name.len() > 1
        && name
            .iter()
            .skip(1)
            .all(|&c| (u16::from(b'0')..=u16::from(b'9')).contains(&c))
    {
        let atom = name.iter().skip(1).fold(0u16, |a, &c| {
            a.wrapping_mul(10)
                .wrapping_add(c.wrapping_sub(u16::from(b'0')))
        });
        return integral(atom);
    }
    if name.len() > MAX_ATOM_LEN {
        return Err(ERROR_INVALID_PARAMETER);
    }
    Ok(Name::Str(name))
}

fn integral(atom: u16) -> Result<Name, u32> {
    if atom == 0 || atom >= MAXINTATOM {
        Err(ERROR_INVALID_PARAMETER)
    } else {
        Ok(Name::Integral(atom))
    }
}

/// A MAKEINTATOM pointer: a zero high word. Wine: dlls/kernel32/atom.c check_integral_atom.
fn is_intatom(p: u32) -> bool {
    p >> 16 == 0
}

/// Up to `max` units of a NUL-terminated UTF-16 string in guest memory, and whether it went
/// on past them. None if it runs outside guest memory.
fn read_w(ctx: &Context, p: u32, max: usize) -> Option<(Vec<u16>, bool)> {
    let mut out = Vec::new();
    for i in 0..=max {
        let at = p.checked_add(u32::try_from(i).ok()?.checked_mul(2)?)?;
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let c = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if c == 0 {
            return Some((out, false));
        }
        if i == max {
            return Some((out, true));
        }
        out.push(c);
    }
    Some((out, true))
}

/// A W name argument (not a MAKEINTATOM pointer): its units, or more than 255 of them (which
/// is_integral_atom refuses unless it is "#digits": kept whole up to a bound for that test).
fn name_w(ctx: &Context, p: u32) -> Result<Vec<u16>, u32> {
    // A "#digits" name may be any length; anything past 64 KB units is refused as too long.
    match read_w(ctx, p, 0x1_0000) {
        Some((v, false)) => Ok(v),
        _ => Err(ERROR_INVALID_PARAMETER),
    }
}

/// An A name argument converted to UTF-16 (CP_ACP), as MultiByteToWideChar into a buffer of
/// `room` units does: 0 units (empty, or it doesn't fit) is ERROR_INVALID_PARAMETER.
/// Wine: GlobalAddAtomA/GlobalFindAtomA convert strlen(str) chars into MAX_ATOM_LEN units;
/// AddAtomA/FindAtomA convert the string and its NUL (-1) into MAX_ATOM_LEN + 1, so an empty
/// name converts (to just the NUL) and is refused later, as ERROR_INVALID_NAME.
fn name_a(ctx: &Context, p: u32, with_nul: bool) -> Result<Vec<u16>, u32> {
    let Some(s) = crate::guest::cstr(&ctx.memory, p) else {
        // Wine: GlobalAddAtomA's __EXCEPT_PAGE_FAULT.
        return Err(ERROR_INVALID_PARAMETER);
    };
    let units = s.len().saturating_add(usize::from(with_nul));
    let room = if with_nul {
        MAX_ATOM_LEN.saturating_add(1)
    } else {
        MAX_ATOM_LEN
    };
    if units == 0 || units > room {
        return Err(ERROR_INVALID_PARAMETER);
    }
    Ok(s.iter()
        .map(|&b| super::nls::cp1252_to_unicode(b))
        .collect())
}

/// `s` in the ANSI code page (WideCharToMultiByte(CP_ACP, 0): best fit, else '?').
fn to_ansi(s: &[u16]) -> Vec<u8> {
    s.iter()
        .map(|&u| super::cp1252_bestfit::unicode_to_cp1252_best_fit(u))
        .collect()
}

/// Add (or find) a name already read: the atom, or 0 with the error set.
fn add_or_find(global: bool, add: bool, name: Result<Vec<u16>, u32>) -> u16 {
    let r = name.and_then(classify).and_then(|n| match n {
        Name::Integral(a) => Ok(a),
        Name::Str(s) => {
            let mut t = table(global);
            if add {
                t.add(&s).ok_or(ERROR_NOT_ENOUGH_MEMORY)
            } else {
                t.find(&s).ok_or(ERROR_FILE_NOT_FOUND)
            }
        }
    });
    r.unwrap_or_else(|e| {
        super::set_last_error(e);
        0
    })
}

/// MAKEINTATOM pointers, as check_integral_atom: the number, 0 with ERROR_INVALID_PARAMETER
/// from 0xC000 on, 0 (no error) for NULL.
fn int_pointer(p: u32) -> u16 {
    if p >= u32::from(MAXINTATOM) {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    p as u16
}

// Wine: dlls/kernel32/atom.c GlobalAddAtomA (NtAddAtom; an empty name or one longer than
// MAX_ATOM_LEN is ERROR_INVALID_PARAMETER; a full table fails as STATUS_NO_MEMORY).
#[win32_derive::dllexport]
pub fn GlobalAddAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(true, true, name_a(ctx, lpString, false))
}

// Wine: dlls/kernel32/atom.c GlobalAddAtomW (NtAddAtom: is_integral_atom, then the server's
// add_atom).
#[win32_derive::dllexport]
pub fn GlobalAddAtomW(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(true, true, name_w(ctx, lpString))
}

// Wine: dlls/kernel32/atom.c AddAtomA (RtlAddAtomToAtomTable on the process's local table).
#[win32_derive::dllexport]
pub fn AddAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(false, true, name_a(ctx, lpString, true))
}

// Wine: dlls/kernel32/atom.c AddAtomW (RtlAddAtomToAtomTable).
#[win32_derive::dllexport]
pub fn AddAtomW(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(false, true, name_w(ctx, lpString))
}

// Wine: dlls/kernel32/atom.c GlobalFindAtomA (NtFindAtom: a name not there is
// STATUS_OBJECT_NAME_NOT_FOUND, ERROR_FILE_NOT_FOUND).
#[win32_derive::dllexport]
pub fn GlobalFindAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(true, false, name_a(ctx, lpString, false))
}

// Wine: dlls/kernel32/atom.c GlobalFindAtomW (NtFindAtom).
#[win32_derive::dllexport]
pub fn GlobalFindAtomW(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(true, false, name_w(ctx, lpString))
}

// Wine: dlls/kernel32/atom.c FindAtomA (RtlLookupAtomInAtomTable).
#[win32_derive::dllexport]
pub fn FindAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return int_pointer(lpString);
    }
    add_or_find(false, false, name_a(ctx, lpString, true))
}

// Wine: dlls/kernel32/atom.c FindAtomW: no check_integral_atom first, so a MAKEINTATOM pointer
// goes to RtlLookupAtomInAtomTable's is_integral_atom, where 0 too is ERROR_INVALID_PARAMETER.
#[win32_derive::dllexport]
pub fn FindAtomW(ctx: &mut Context, lpString: u32) -> u16 {
    if is_intatom(lpString) {
        return integral(lpString as u16)
            .map(|n| match n {
                Name::Integral(a) => a,
                Name::Str(_) => 0,
            })
            .unwrap_or_else(|e| {
                super::set_last_error(e);
                0
            });
    }
    add_or_find(false, false, name_w(ctx, lpString))
}

/// DeleteAtom/GlobalDeleteAtom: 0 for an integral atom or a string atom it took a reference
/// off; the atom back, ERROR_INVALID_HANDLE, for one not in the table.
fn delete(global: bool, atom: u16) -> u16 {
    if atom < MAXINTATOM {
        return 0;
    }
    if table(global).delete(atom) {
        0
    } else {
        super::set_last_error(ERROR_INVALID_HANDLE);
        atom
    }
}

// Wine: dlls/kernel32/atom.c GlobalDeleteAtom (NtDeleteAtom: an atom not there is
// STATUS_INVALID_HANDLE).
#[win32_derive::dllexport]
pub fn GlobalDeleteAtom(_ctx: &mut Context, nAtom: u16) -> u16 {
    delete(true, nAtom)
}

// Wine: dlls/kernel32/atom.c DeleteAtom (RtlDeleteAtomFromAtomTable).
#[win32_derive::dllexport]
pub fn DeleteAtom(_ctx: &mut Context, nAtom: u16) -> u16 {
    delete(false, nAtom)
}

/// InitAtomTable: the local table needs no setup here (it grows as atoms are added): TRUE.
// Wine: dlls/kernel32/atom.c InitAtomTable (get_local_table: TRUE once the table exists).
#[win32_derive::dllexport]
pub fn InitAtomTable(_ctx: &mut Context, _nSize: u32) -> bool {
    true
}

fn write_units(ctx: &mut Context, p: u32, units: &[u16]) -> bool {
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, p, &bytes)
}

/// The name of `atom` in `table`, or 0 with the error set.
fn name_of(global: bool, atom: u16) -> Result<Vec<u16>, u32> {
    table(global).name(atom)
}

/// GlobalGetAtomNameW: `count` units of the name; a name that doesn't fit is cut short with no
/// NUL, ERROR_MORE_DATA and `count` returned; one that fits exactly isn't NUL-terminated and
/// isn't an error.
// Wine: dlls/kernel32/atom.c GlobalGetAtomNameW (NtQueryInformationAtom)
#[win32_derive::dllexport]
pub fn GlobalGetAtomNameW(ctx: &mut Context, nAtom: u16, lpBuffer: u32, nSize: i32) -> u32 {
    let Some(count) = usize::try_from(nSize).ok().filter(|&n| n > 0) else {
        super::set_last_error(ERROR_MORE_DATA);
        return 0;
    };
    let name = match name_of(true, nAtom) {
        Ok(n) => n,
        Err(e) => {
            super::set_last_error(e);
            return 0;
        }
    };
    let length = name.len().min(count);
    let mut out = name.get(..length).unwrap_or_default().to_vec();
    let cut = length < name.len();
    if !cut && length < count {
        out.push(0);
    }
    if !write_units(ctx, lpBuffer, &out) {
        crate::guest::bad_pointer("GlobalGetAtomNameW", lpBuffer);
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if cut {
        super::set_last_error(ERROR_MORE_DATA);
        return count as u32;
    }
    length as u32
}

/// GetAtomNameW: up to `count` - 1 units of the name and a NUL; a buffer with room for none
/// (`count` 1) is 0 with ERROR_INSUFFICIENT_BUFFER (and the NUL); a longer name is cut short
/// silently.
// Wine: dlls/kernel32/atom.c GetAtomNameW (RtlQueryAtomInAtomTable)
#[win32_derive::dllexport]
pub fn GetAtomNameW(ctx: &mut Context, nAtom: u16, lpBuffer: u32, nSize: i32) -> u32 {
    let Some(count) = usize::try_from(nSize).ok().filter(|&n| n > 0) else {
        super::set_last_error(ERROR_MORE_DATA);
        return 0;
    };
    let name = match name_of(false, nAtom) {
        Ok(n) => n,
        Err(e) => {
            super::set_last_error(e);
            return 0;
        }
    };
    let length = name.len().min(count.saturating_sub(1));
    let mut out = name.get(..length).unwrap_or_default().to_vec();
    out.push(0);
    if !write_units(ctx, lpBuffer, &out) {
        crate::guest::bad_pointer("GetAtomNameW", lpBuffer);
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if length == 0 {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
    }
    length as u32
}

/// The A forms: the W name in the ANSI code page, `count` - 1 bytes of it and a NUL. A name
/// that doesn't fit is ERROR_MORE_DATA, returning 0 (global) or the bytes copied (local).
// Wine: dlls/kernel32/atom.c GlobalGetAtomNameA, GetAtomNameA
fn get_name_a(ctx: &mut Context, global: bool, atom: u16, p: u32, count: i32) -> u32 {
    let Some(count) = usize::try_from(count).ok().filter(|&n| n > 0) else {
        super::set_last_error(ERROR_MORE_DATA);
        return 0;
    };
    let name = match name_of(global, atom) {
        Ok(n) => n,
        Err(e) => {
            super::set_last_error(e);
            return 0;
        }
    };
    let ansi = to_ansi(&name);
    let c = ansi.len().min(count.saturating_sub(1));
    let mut out = ansi.get(..c).unwrap_or_default().to_vec();
    out.push(0);
    if !crate::guest::write_bytes(&mut ctx.memory, p, &out) {
        crate::guest::bad_pointer("GetAtomNameA", p);
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if ansi.len() >= count {
        super::set_last_error(ERROR_MORE_DATA);
        return if global { 0 } else { c as u32 };
    }
    ansi.len() as u32
}

/// The atom's name into lpBuffer (nSize bytes with its NUL): its length; 0 for an unknown atom
/// (ERROR_INVALID_HANDLE), for 0 (ERROR_INVALID_PARAMETER), for a size of 0 or less or a name
/// that doesn't fit (cut short in the buffer; ERROR_MORE_DATA).
// Wine: dlls/kernel32/atom.c GlobalGetAtomNameA
#[win32_derive::dllexport]
pub fn GlobalGetAtomNameA(ctx: &mut Context, nAtom: u16, lpBuffer: u32, nSize: i32) -> u32 {
    get_name_a(ctx, true, nAtom, lpBuffer, nSize)
}

// Wine: dlls/kernel32/atom.c GetAtomNameA
#[win32_derive::dllexport]
pub fn GetAtomNameA(ctx: &mut Context, nAtom: u16, lpBuffer: u32, nSize: i32) -> u32 {
    get_name_a(ctx, false, nAtom, lpBuffer, nSize)
}

/// GlobalAddAtom of a string atom's name (a reference more on an atom already there), for
/// callers holding the name as a string (user32's window classes and properties). None (the
/// error set) for an empty or too long name or a full table.
pub(crate) fn add_global_atom(s: &str) -> Option<u16> {
    let name: Vec<u16> = s.encode_utf16().collect();
    if name.is_empty() || name.len() > MAX_ATOM_LEN {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return None;
    }
    let a = table(true).add(&name);
    if a.is_none() {
        super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
    }
    a
}

/// GlobalFindAtom of a string atom's name, without setting an error: None if it isn't there.
pub(crate) fn find_global_atom(s: &str) -> Option<u16> {
    let name: Vec<u16> = s.encode_utf16().collect();
    table(true).find(&name)
}
