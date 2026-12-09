// SPDX-License-Identifier: LGPL-2.1-or-later
// A port of Wine's C++ name demangler (__unDNameEx) from Wine 12.0-rc1. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msvcrt/undname.c:
//   Copyright 2000 Jon Griffiths
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.
// provenance-file: wine-port dlls/msvcrt/undname.c (LGPL-2.1-or-later)
//! MSVC C++ name demangler: a pure-Rust port of Wine's `__unDNameEx`.
//!
//! Wine: dlls/msvcrt/undname.c (wine-12.0-rc1). The port follows Wine function by function
//! (`symbol_demangle`, `handle_method`, `handle_data`, `demangle_datatype`,
//! `get_qualified_type`, `get_class`, `get_args`, ...); each Rust function cites its Wine
//! counterpart. Wine's pool allocator (`und_alloc`/`und_free_all`) and `str_printf` are replaced
//! by ordinary `String`s; a C `NULL` string becomes `None`, and `%s` of `NULL` prints nothing,
//! exactly as Wine's `str_printf` does.
//!
//! This module works on host bytes only (no guest memory, no `Context`, nothing from winapi).
//!
//! # Return value
//! [`undname`] returns what Wine's `__unDNameEx` returns, without the trailing NUL. Wine falls
//! back to a copy of the *mangled* input when demangling fails, and returns `NULL` only when the
//! caller's `memget` allocator fails; so this function always returns `Some`. The caller maps an
//! allocation failure of its guest `memget` to `NULL` itself.
//!
//! # Buffer truncation (done by the caller)
//! Wine: `__unDNameEx` with `buffer != NULL && buflen != 0` does
//! `lstrcpynA(buffer, result, buflen)` and returns `buffer`. Wine's lstrcpynA
//! (dlls/kernelbase/string.c) treats `buflen` as *unsigned* (`UINT count = n`), copies while
//! `count > 1 && *s` (so at most `count - 1` bytes), then writes a NUL if `count != 0`. A negative
//! `buflen` therefore copies the whole string (no truncation). If `buffer == NULL` *or*
//! `buflen == 0`, Wine ignores `buffer`, allocates `strlen(result) + 1` with `memget`, copies the
//! full string and returns that (or `NULL` when `memget` fails).
//!
//! # Flags
//! Wine's `flags` parameter is `unsigned short`, so only the low 16 bits are used. With
//! `UNDNAME_NAME_ONLY`, `__unDNameEx` adds `UNDNAME_NO_FUNCTION_RETURNS |
//! UNDNAME_NO_ACCESS_SPECIFIERS | UNDNAME_NO_MEMBER_TYPE | UNDNAME_NO_ALLOCATION_LANGUAGE |
//! UNDNAME_NO_COMPLEX_TYPE`. `UNDNAME_32_BIT_DECODE` is accepted and, as in Wine, has no effect
//! of its own (type_info::name passes it together with `UNDNAME_NO_ARGUMENTS`).
//!
//! # The `unknown` (get_parameter callback) argument
//! Wine's `__unDNameEx` takes a sixth `void *unknown` argument (the undocumented
//! get-parameter callback) and never uses it, so there is no `undname_ex`: callers simply ignore
//! that argument.
//!
//! # msvcrt vs ucrtbase
//! Wine compiles undname.c with `_UCRT` defined for ucrtbase only; that enables the `G`/`H`
//! (`&`/`&&` ref-qualifier) extended qualifiers. [`undname`] is the msvcrt/msvcrXX build,
//! [`undname_ucrt`] the ucrtbase build.
//!
//! # Deliberate differences from Wine (all on malformed input where Wine has undefined
//! behaviour, hangs or crashes; well-formed names are demangled exactly as Wine does)
//! - Input is treated as a C string: it ends at the first NUL. Wine sometimes advances past the
//!   terminating NUL and keeps reading (undefined behaviour); here every read past the end yields
//!   NUL.
//! - `?A` (anonymous namespace) scanning for '@' that reaches the end of the string fails here;
//!   Wine keeps scanning past the NUL.
//! - Multi-dimensional array dimension counts (`Y<n>`) that are negative or larger than
//!   [`MAX_ARRAY_DIMS`] fail here; Wine loops ~2^32 times (negative) or builds a huge string.
//! - A pointer whose pointee is a function pointer while the outer qualifier produced no text
//!   (`ct->left++` on a NULL pointer in Wine's get_qualified_type) fails here; Wine crashes.
//! - An unknown `??_R<x>` RTTI code makes Wine push a NULL name (assertion/crash); it fails here.
//! - Recursion deeper than [`MAX_DEPTH`] fails here instead of overflowing the stack.
//! - `get_args` on an empty last argument: Wine reads `last[-1]` (one byte before the string);
//!   here that byte is taken as not '>'.
//! - `get_class_string` over an empty range returns "" (what 32-bit Wine does, where
//!   `und_alloc(len - 1)` wraps to a 3-byte allocation).
//!
//! Every "fails here" case sets a sticky abort flag, so the mangled input is returned even
//! where Wine's own structure would swallow an inner failure (e.g. `demangle_datatype` succeeds
//! whenever `ct->left` was already set). This std-only module can't log through faked.rs: a
//! caller that wants these limits logged must do it.

// Wine: include/dbghelp.h UNDNAME_* constants.
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_COMPLETE: u32 = 0x0000;
pub const UNDNAME_NO_LEADING_UNDERSCORES: u32 = 0x0001;
pub const UNDNAME_NO_MS_KEYWORDS: u32 = 0x0002;
pub const UNDNAME_NO_FUNCTION_RETURNS: u32 = 0x0004;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_NO_ALLOCATION_MODEL: u32 = 0x0008;
pub const UNDNAME_NO_ALLOCATION_LANGUAGE: u32 = 0x0010;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_NO_MS_THISTYPE: u32 = 0x0020;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_NO_CV_THISTYPE: u32 = 0x0040;
pub const UNDNAME_NO_THISTYPE: u32 = 0x0060;
pub const UNDNAME_NO_ACCESS_SPECIFIERS: u32 = 0x0080;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_NO_THROW_SIGNATURES: u32 = 0x0100;
pub const UNDNAME_NO_MEMBER_TYPE: u32 = 0x0200;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_NO_RETURN_UDT_MODEL: u32 = 0x0400;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_32_BIT_DECODE: u32 = 0x0800;
pub const UNDNAME_NAME_ONLY: u32 = 0x1000;
pub const UNDNAME_NO_ARGUMENTS: u32 = 0x2000;
#[allow(dead_code)] // no effect in Wine's demangler
pub const UNDNAME_NO_SPECIAL_SYMS: u32 = 0x4000;
// provenance: wine-port dlls/msvcrt/undname.c UNDNAME_NO_COMPLEX_TYPE (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c UNDNAME_NO_COMPLEX_TYPE (private to Wine).
pub const UNDNAME_NO_COMPLEX_TYPE: u32 = 0x8000;

/// Recursion limit (deliberate difference: Wine has none and would overflow the stack).
pub const MAX_DEPTH: u32 = 128;
/// Limit on a `Y<n>` multi-dimensional array dimension count (deliberate difference, see the
/// module doc).
pub const MAX_ARRAY_DIMS: i64 = 4096;

// Wine: enum datatype_e
const DT_NO_LEADING_WS: u32 = 0x01;
const DT_NO_LRSEP_WS: u32 = 0x02;
// Wine: enum datatype_flags
const IN_ARGS: u32 = 0x01;
const WS_AFTER_QUAL_IF: u32 = 0x02;

/// Demangle `mangled` as Wine's msvcrt `__unDNameEx(NULL, mangled, 0, malloc, free, NULL, flags)`
/// does, returning the result without its NUL. Always `Some` (see the module doc).
// provenance: wine-port dlls/msvcrt/undname.c __unDNameEx (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c __unDNameEx
pub fn undname(mangled: &[u8], flags: u32) -> Option<Vec<u8>> {
    undname_impl(mangled, flags, false)
}

/// As [`undname`], for Wine's ucrtbase build (undname.c compiled with `_UCRT`).
// provenance: wine-port dlls/msvcrt/undname.c __unDNameEx (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c __unDNameEx (#ifdef _UCRT)
#[allow(dead_code)] // ucrtbase's build of the demangler: winapi has no ucrtbase yet.
pub fn undname_ucrt(mangled: &[u8], flags: u32) -> Option<Vec<u8>> {
    undname_impl(mangled, flags, true)
}

// provenance: wine-port dlls/msvcrt/undname.c __unDNameEx (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c __unDNameEx
fn undname_impl(mangled: &[u8], flags: u32, ucrt: bool) -> Option<Vec<u8>> {
    // C string: stop at the first NUL.
    let end = mangled
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(mangled.len());
    let mangled = mangled.get(..end).unwrap_or(&[]);
    // `unsigned short int flags`
    let mut flags = flags & 0xffff;
    if flags & UNDNAME_NAME_ONLY != 0 {
        flags |= UNDNAME_NO_FUNCTION_RETURNS
            | UNDNAME_NO_ACCESS_SPECIFIERS
            | UNDNAME_NO_MEMBER_TYPE
            | UNDNAME_NO_ALLOCATION_LANGUAGE
            | UNDNAME_NO_COMPLEX_TYPE;
    }
    let mut sym = Sym {
        flags,
        input: mangled,
        cur: 0,
        result: None,
        names: StrArray::default(),
        args: StrArray::default(),
        stack: StrArray::default(),
        depth: 0,
        aborted: false,
        ucrt,
    };
    let ok = symbol_demangle(&mut sym);
    // A deliberate-difference bail-out anywhere (even one Wine's structure would swallow) gives
    // the mangled input back.
    Some(match (ok && !sym.aborted, sym.result) {
        (true, Some(r)) => r.into_bytes(),
        _ => mangled.to_vec(),
    })
}

/// `%s` of a possibly-NULL string.
// provenance: wine-port dlls/msvcrt/undname.c str_printf (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c str_printf (`%s` of NULL prints nothing)
fn o(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("")
}

/// `cond ? str : NULL` as printed by `%s`.
// provenance: wine-port dlls/msvcrt/undname.c str_printf (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c str_printf
fn when(cond: bool, s: &str) -> &str {
    if cond { s } else { "" }
}

/// Wine's `atoi` on a get_number() result (always `-?[0-9]+`).
// provenance: wine-port dlls/msvcrt/undname.c get_qualified_type (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_qualified_type / demangle_datatype (atoi(n1))
fn atoi(s: &str) -> i64 {
    s.parse::<i64>().unwrap_or(0)
}

// provenance: wine-port dlls/msvcrt/undname.c handle_method (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c handle_method (access_id arithmetic)
/// C `(a - b) / d` on chars promoted to int (truncating division, as checked_div).
fn sub_div(a: u8, b: u8, d: i32) -> i32 {
    i32::from(a)
        .wrapping_sub(i32::from(b))
        .checked_div(d)
        .unwrap_or(0)
}

// provenance: wine-port dlls/msvcrt/undname.c struct (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c struct array (+ str_array_init)
#[derive(Default)]
struct StrArray {
    start: usize,
    num: usize,
    max: usize,
    elts: Vec<String>,
}

impl StrArray {
    // provenance: wine-port dlls/msvcrt/undname.c str_array_push (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/undname.c str_array_push
    fn push(&mut self, s: String) {
        if let Some(slot) = self.elts.get_mut(self.num) {
            *slot = s;
        } else {
            self.elts.push(s);
        }
        self.num = self.num.saturating_add(1);
        if self.num >= self.max {
            self.max = self.num;
        }
    }

    // provenance: wine-port dlls/msvcrt/undname.c str_array_get_ref (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/undname.c str_array_get_ref (bounded by `max`, not `num`, as in Wine)
    fn get_ref(&self, idx: usize) -> Option<String> {
        let i = self.start.checked_add(idx)?;
        self.get_abs(i)
    }

    // provenance: wine-port dlls/msvcrt/undname.c str_array_get_ref (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/undname.c str_array_get_ref (absolute index)
    fn get_abs(&self, i: usize) -> Option<String> {
        if i >= self.max {
            return None;
        }
        self.elts.get(i).cloned()
    }
}

// provenance: wine-port dlls/msvcrt/undname.c struct (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c struct datatype_t
#[derive(Default, Clone)]
struct DataType {
    left: Option<String>,
    right: Option<String>,
    flags: u32,
}

// provenance: wine-port dlls/msvcrt/undname.c struct (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c struct parsed_symbol
struct Sym<'a> {
    flags: u32,
    input: &'a [u8],
    cur: usize,
    result: Option<String>,
    names: StrArray,
    args: StrArray,
    stack: StrArray,
    depth: u32,
    /// Set by every deliberate-difference bail-out (see the module doc); sticky.
    aborted: bool,
    ucrt: bool,
}

// provenance: wine-port dlls/msvcrt/undname.c parsed_symbol (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c parsed_symbol `current` accesses
impl Sym<'_> {
    /// `sym->current[off]`; NUL at and past the end of the C string.
    fn peek(&self, off: usize) -> u8 {
        self.cur
            .checked_add(off)
            .and_then(|i| self.input.get(i))
            .copied()
            .unwrap_or(0)
    }

    /// `*sym->current++`
    fn next(&mut self) -> u8 {
        let c = self.peek(0);
        self.adv(1);
        c
    }

    fn adv(&mut self, n: usize) {
        self.cur = self.cur.saturating_add(n);
    }

    fn back(&mut self) {
        self.cur = self.cur.saturating_sub(1);
    }

    fn enter(&mut self) -> bool {
        if self.depth >= MAX_DEPTH {
            self.aborted = true;
            return false;
        }
        self.depth = self.depth.saturating_add(1);
        true
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

// provenance: wine-port dlls/msvcrt/undname.c get_number (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_number
fn get_number(sym: &mut Sym) -> Option<String> {
    let mut sgn = false;
    if sym.peek(0) == b'?' {
        sgn = true;
        sym.adv(1);
    }
    let neg = when(sgn, "-");
    let c = sym.peek(0);
    if (b'0'..=b'8').contains(&c) {
        sym.adv(1);
        Some(format!("{neg}{}", char::from(c.saturating_add(1))))
    } else if c == b'9' {
        sym.adv(1);
        Some(format!("{neg}10"))
    } else if (b'A'..=b'P').contains(&c) {
        let mut ret: i32 = 0;
        while (b'A'..=b'P').contains(&sym.peek(0)) {
            let d = i32::from(sym.next().saturating_sub(b'A'));
            ret = ret.wrapping_mul(16).wrapping_add(d);
        }
        if sym.peek(0) != b'@' {
            return None;
        }
        sym.adv(1);
        Some(format!("{neg}{}", ret as u32))
    } else {
        None
    }
}

// provenance: wine-port dlls/msvcrt/undname.c get_args (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_args
fn get_args(sym: &mut Sym, z_term: bool, open: char, close: char) -> Option<String> {
    if z_term && sym.peek(0) == b'X' && sym.peek(1) == b'Z' {
        sym.adv(2);
        return Some(format!("{open}void{close}"));
    }

    let mut arg_collect: Vec<String> = Vec::new();
    while sym.peek(0) != 0 {
        let p = sym.cur;
        if sym.peek(0) == b'@' {
            sym.adv(1);
            break;
        }
        if z_term && sym.peek(0) == b'Z' {
            sym.adv(1);
            arg_collect.push("...".to_string());
            break;
        }
        // Handle empty list in variadic template
        if !z_term && sym.peek(0) == b'$' && sym.peek(1) == b'$' && sym.peek(2) == b'V' {
            sym.adv(3);
            continue;
        }
        let mut ct = DataType::default();
        if !demangle_datatype(sym, &mut ct, IN_ARGS) {
            return None;
        }
        arg_collect.push([o(&ct.left), o(&ct.right)].concat());
        if z_term && sym.cur.saturating_sub(p) > 1 && sym.args.num < 20 {
            sym.args.push(o(&ct.left).to_string());
            sym.args.push(o(&ct.right).to_string());
        }
    }
    // Functions are always terminated by 'Z'.
    if z_term && sym.next() != b'Z' {
        return None;
    }

    let Some(first) = arg_collect.first() else {
        return Some(format!("{open}{close}"));
    };
    let mut args_str: Option<String> = None;
    for e in arg_collect.iter().skip(1) {
        args_str = Some(format!("{},{}", o(&args_str), e));
    }
    let last = args_str.as_deref().unwrap_or(first);
    // C reads last[strlen(last) - 1]; for an empty string that is out of bounds: treat as not '>'.
    if close == '>' && last.ends_with('>') {
        Some(format!("{open}{first}{} {close}", o(&args_str)))
    } else {
        Some(format!("{open}{first}{}{close}", o(&args_str)))
    }
}

// provenance: wine-port dlls/msvcrt/undname.c append_extended_qualifier (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c append_extended_qualifier
fn append_extended_qualifier(sym: &Sym, place: &mut Option<String>, s: &str, is_ms_keyword: bool) {
    if !is_ms_keyword || sym.flags & UNDNAME_NO_MS_KEYWORDS == 0 {
        let s = if is_ms_keyword && sym.flags & UNDNAME_NO_LEADING_UNDERSCORES != 0 {
            s.get(2..).unwrap_or("")
        } else {
            s
        };
        *place = Some(match place {
            Some(w) => [
                w.as_str(),
                when(is_ms_keyword, " "),
                s,
                when(!is_ms_keyword, " "),
            ]
            .concat(),
            None => [s, when(!is_ms_keyword, " ")].concat(),
        });
    }
}

// provenance: wine-port dlls/msvcrt/undname.c get_extended_qualifier (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_extended_qualifier
fn get_extended_qualifier(sym: &mut Sym) -> DataType {
    let mut xdt = DataType::default();
    let mut fl = 0u32;
    loop {
        match sym.peek(0) {
            b'E' => {
                append_extended_qualifier(sym, &mut xdt.right, "__ptr64", true);
                fl |= 2;
            }
            b'F' => {
                append_extended_qualifier(sym, &mut xdt.left, "__unaligned", true);
                fl |= 2;
            }
            b'G' if sym.ucrt => {
                append_extended_qualifier(sym, &mut xdt.right, "&", false);
                fl |= 1;
            }
            b'H' if sym.ucrt => {
                append_extended_qualifier(sym, &mut xdt.right, "&&", false);
                fl |= 1;
            }
            b'I' => {
                append_extended_qualifier(sym, &mut xdt.right, "__restrict", true);
                fl |= 2;
            }
            _ => {
                if fl == 1 || (fl == 3 && sym.flags & UNDNAME_NO_MS_KEYWORDS != 0) {
                    xdt.flags = DT_NO_LRSEP_WS;
                }
                return xdt;
            }
        }
        sym.adv(1);
    }
}

// provenance: wine-port dlls/msvcrt/undname.c get_qualifier (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_qualifier
// `pclass` is Wine's `const char** pclass` (None == NULL).
fn get_qualifier(sym: &mut Sym, xdt: &mut DataType, pclass: Option<&mut Option<String>>) -> bool {
    *xdt = get_extended_qualifier(sym);
    let ch = sym.next();
    let qualif = match ch {
        b'A' | b'Q' => None,
        b'B' | b'R' => Some("const"),
        b'C' | b'S' => Some("volatile"),
        b'D' | b'T' => Some("const volatile"),
        _ => return false,
    };
    if let Some(q) = qualif {
        xdt.flags &= !DT_NO_LRSEP_WS;
        xdt.left = Some(match &xdt.left {
            Some(l) => format!("{q} {l}"),
            None => q.to_string(),
        });
    }
    if (b'Q'..=b'T').contains(&ch) {
        // pointer to member, fetch class
        let Some(class) = get_class_name(sym) else {
            return false;
        };
        match pclass {
            // Wine: FIXME("Got pointer to class %s member without storage")
            None => return false,
            Some(p) => *p = Some(class),
        }
    } else if let Some(p) = pclass {
        *p = None;
    }
    true
}

// provenance: wine-port dlls/msvcrt/undname.c get_function_qualifier (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_function_qualifier
fn get_function_qualifier(sym: &mut Sym) -> Option<Option<String>> {
    let mut xdt = DataType::default();
    if !get_qualifier(sym, &mut xdt, None) {
        return None;
    }
    Some(if xdt.left.is_some() || xdt.right.is_some() {
        Some(
            [
                o(&xdt.left),
                when(xdt.flags & DT_NO_LRSEP_WS == 0, " "),
                o(&xdt.right),
            ]
            .concat(),
        )
    } else {
        None
    })
}

// provenance: wine-port dlls/msvcrt/undname.c get_qualified_type (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_qualified_type
fn get_qualified_type(ct: &mut DataType, sym: &mut Sym, qualif: u8, flags: u32) -> bool {
    let xdt1 = get_extended_qualifier(sym);

    let (mut r#ref, str_qualif): (Option<&str>, Option<&str>) = match qualif {
        b'A' => (Some(" &"), None),
        b'B' => (Some(" &"), Some(" volatile")),
        b'P' => (Some(" *"), None),
        b'Q' => (Some(" *"), Some(" const")),
        b'R' => (Some(" *"), Some(" volatile")),
        b'S' => (Some(" *"), Some(" const volatile")),
        b'?' => (None, None),
        b'$' => (Some(" &&"), None),
        _ => return false,
    };
    ct.right = None;
    ct.flags = 0;

    // parse managed handle information
    if sym.peek(0) == b'$' && sym.peek(1) == b'A' {
        sym.adv(2);
        r#ref = match qualif {
            b'A' | b'B' => Some(" %"),
            b'P' | b'Q' | b'R' | b'S' => Some(" ^"),
            _ => return false,
        };
    }

    let any =
        r#ref.is_some() || str_qualif.is_some() || xdt1.left.is_some() || xdt1.right.is_some();
    // "%s%s%s%s%s%s", xdt1.left ? " " : NULL, xdt1.left, ref, xdt1.right ? " " : NULL, xdt1.right, str_qualif
    let plain = |xdt1: &DataType| -> String {
        [
            when(xdt1.left.is_some(), " "),
            o(&xdt1.left),
            r#ref.unwrap_or(""),
            when(xdt1.right.is_some(), " "),
            o(&xdt1.right),
            str_qualif.unwrap_or(""),
        ]
        .concat()
    };

    let mut xdt2 = DataType::default();
    let mut class: Option<String> = None;
    if get_qualifier(sym, &mut xdt2, Some(&mut class)) {
        let mark = sym.stack.num;
        let mut sub_ct = DataType::default();

        if any {
            if let Some(class) = &class {
                // Wine's format "%s%s%s%s::%s%s%s" has seven %s for eight arguments: str_qualif
                // (the eighth) is never printed for pointers to members.
                ct.left = Some(
                    [
                        when(xdt1.left.is_some(), " "),
                        o(&xdt1.left),
                        " ",
                        class.as_str(),
                        "::",
                        r#ref.and_then(|r| r.get(1..)).unwrap_or(""),
                        when(xdt1.right.is_some(), " "),
                        o(&xdt1.right),
                    ]
                    .concat(),
                );
            } else {
                ct.left = Some(plain(&xdt1));
            }
        } else {
            ct.left = None;
        }
        // multidimensional arrays
        if sym.peek(0) == b'Y' {
            sym.adv(1);
            let Some(n1) = get_number(sym) else {
                return false;
            };
            let num = atoi(&n1);
            if !(0..=MAX_ARRAY_DIMS).contains(&num) {
                // Deliberate difference: Wine loops (num--) ~forever on these.
                sym.aborted = true;
                return false;
            }
            let inner = match (&ct.left, &xdt2.left) {
                (Some(l), None) => l.get(1..).unwrap_or(""),
                (l, _) => o(l),
            };
            ct.left = Some(format!(" ({}{}", o(&xdt2.left), inner));
            let mut right = String::from(")");
            xdt2.left = None;
            for _ in 0..num {
                let n = get_number(sym);
                right.push('[');
                right.push_str(o(&n));
                right.push(']');
            }
            ct.right = Some(right);
        }

        // Recurse to get the referred-to type
        if !demangle_datatype(sym, &mut sub_ct, 0) {
            return false;
        }
        if sub_ct.flags & DT_NO_LEADING_WS != 0 {
            // Wine: ct->left++
            match &ct.left {
                // Deliberate difference: Wine increments a NULL pointer and crashes.
                None => {
                    sym.aborted = true;
                    return false;
                }
                Some(l) => ct.left = Some(l.get(1..).unwrap_or("").to_string()),
            }
        }
        ct.left = Some(
            [
                o(&sub_ct.left),
                when(xdt2.left.is_some(), " "),
                o(&xdt2.left),
                o(&ct.left),
                when(
                    (xdt2.left.is_some() || str_qualif.is_some()) && flags & WS_AFTER_QUAL_IF != 0,
                    " ",
                ),
            ]
            .concat(),
        );
        if let Some(r) = &sub_ct.right {
            ct.right = Some([o(&ct.right), r.as_str()].concat());
        }
        sym.stack.num = mark;
    } else if any {
        ct.left = Some(plain(&xdt1));
    } else {
        ct.left = None;
    }
    true
}

// provenance: wine-port dlls/msvcrt/undname.c get_literal_string (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_literal_string
fn get_literal_string(sym: &mut Sym) -> Option<String> {
    let start = sym.cur;
    loop {
        let c = sym.peek(0);
        if !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'<' | b'>')) {
            return None;
        }
        sym.adv(1);
        if sym.peek(0) == b'@' {
            break;
        }
    }
    sym.adv(1);
    let lit: String = sym
        .input
        .get(start..sym.cur.saturating_sub(1))
        .unwrap_or(&[])
        .iter()
        .map(|&b| char::from(b))
        .collect();
    sym.names.push(lit);
    // str_array_get_ref(&names, names.num - names.start - 1) == elts[names.num - 1] (unsigned
    // arithmetic, so this holds even when names.start > names.num).
    let idx = sym.names.num.checked_sub(1)?;
    sym.names.get_abs(idx)
}

// provenance: wine-port dlls/msvcrt/undname.c get_template_name (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_template_name
fn get_template_name(sym: &mut Sym) -> Option<String> {
    let num_mark = sym.names.num;
    let start_mark = sym.names.start;
    let stack_mark = sym.stack.num;
    let args_mark = sym.args.num;

    sym.names.start = sym.names.num;
    let Some(mut name) = get_literal_string(sym) else {
        sym.names.start = start_mark;
        return None;
    };
    if let Some(args) = get_args(sym, false, '<', '>') {
        name.push_str(&args);
    }
    sym.names.num = num_mark;
    sym.names.start = start_mark;
    sym.stack.num = stack_mark;
    sym.args.num = args_mark;
    Some(name)
}

// provenance: wine-port dlls/msvcrt/undname.c get_class (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_class
fn get_class(sym: &mut Sym) -> bool {
    // As in Wine, `name` keeps its value across iterations.
    let mut name: Option<String> = None;

    while sym.peek(0) != b'@' {
        match sym.peek(0) {
            0 => return false,
            c @ b'0'..=b'9' => {
                sym.adv(1);
                name = sym.names.get_ref(usize::from(c.saturating_sub(b'0')));
            }
            b'?' => {
                sym.adv(1);
                match sym.peek(0) {
                    b'$' => {
                        sym.adv(1);
                        name = get_template_name(sym);
                        if let Some(n) = &name {
                            sym.names.push(n.clone());
                        }
                    }
                    b'A' => {
                        while sym.peek(0) != b'@' {
                            if sym.peek(0) == 0 {
                                // Deliberate difference: Wine scans on past the NUL.
                                sym.aborted = true;
                                return false;
                            }
                            sym.adv(1);
                        }
                        name = Some("`anonymous namespace'".to_string());
                        sym.adv(1);
                    }
                    b'?' => {
                        let stack = std::mem::take(&mut sym.stack);
                        let start = sym.names.start;
                        let num = sym.names.num;
                        if symbol_demangle(sym) {
                            name = Some(format!("`{}'", o(&sym.result)));
                        }
                        sym.names.start = start;
                        sym.names.num = num;
                        sym.stack = stack;
                    }
                    _ => {
                        let Some(n) = get_number(sym) else {
                            return false;
                        };
                        name = Some(format!("`{n}'"));
                    }
                }
            }
            _ => name = get_literal_string(sym),
        }
        match &name {
            None => return false,
            Some(n) => sym.stack.push(n.clone()),
        }
    }
    sym.adv(1);
    true
}

// provenance: wine-port dlls/msvcrt/undname.c get_class_string (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_class_string
fn get_class_string(sym: &Sym, start: usize) -> Option<String> {
    let a = &sym.stack;
    let mut ret = String::new();
    // Empty range: Wine's und_alloc(len - 1) wraps; 32-bit Wine yields "" (see module doc).
    let mut i = a.num;
    while i > start {
        i = i.saturating_sub(1);
        ret.push_str(a.elts.get(i)?);
        if i > start {
            ret.push_str("::");
        }
    }
    Some(ret)
}

// provenance: wine-port dlls/msvcrt/undname.c get_class_name (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_class_name
fn get_class_name(sym: &mut Sym) -> Option<String> {
    let mark = sym.stack.num;
    let s = if get_class(sym) {
        get_class_string(sym, mark)
    } else {
        None
    };
    sym.stack.num = mark;
    s
}

type CallConv = (Option<&'static str>, Option<&'static str>);

// provenance: wine-port dlls/msvcrt/undname.c get_calling_convention (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_calling_convention
// Returns (call_conv, exported), or None where Wine returns FALSE.
fn get_calling_convention(ch: u8, flags: u32) -> Option<CallConv> {
    let mut call_conv = None;
    let mut exported = None;
    if flags & (UNDNAME_NO_MS_KEYWORDS | UNDNAME_NO_ALLOCATION_LANGUAGE) == 0 {
        // C: ((ch - 'A') % 2) == 1, with truncating signed modulo (same as checked_rem).
        let odd = i32::from(ch).wrapping_sub(i32::from(b'A')).checked_rem(2) == Some(1);
        let plain = flags & UNDNAME_NO_LEADING_UNDERSCORES != 0;
        if odd {
            exported = Some(if plain {
                "dll_export "
            } else {
                "__dll_export "
            });
        }
        call_conv = match ch {
            b'A' | b'B' => Some(if plain { "cdecl" } else { "__cdecl" }),
            b'C' | b'D' => Some(if plain { "pascal" } else { "__pascal" }),
            b'E' | b'F' => Some(if plain { "thiscall" } else { "__thiscall" }),
            b'G' | b'H' => Some(if plain { "stdcall" } else { "__stdcall" }),
            b'I' | b'J' => Some(if plain { "fastcall" } else { "__fastcall" }),
            b'K' | b'L' => None,
            b'M' => Some(if plain { "clrcall" } else { "__clrcall" }),
            // Wine: ERR("Unknown calling convention %c")
            _ => return None,
        };
    }
    Some((call_conv, exported))
}

// provenance: wine-port dlls/msvcrt/undname.c get_simple_type (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_simple_type
fn get_simple_type(c: u8) -> Option<&'static str> {
    Some(match c {
        b'C' => "signed char",
        b'D' => "char",
        b'E' => "unsigned char",
        b'F' => "short",
        b'G' => "unsigned short",
        b'H' => "int",
        b'I' => "unsigned int",
        b'J' => "long",
        b'K' => "unsigned long",
        b'M' => "float",
        b'N' => "double",
        b'O' => "long double",
        b'X' => "void",
        // 'Z' (...) is handled in get_args()
        _ => return None,
    })
}

// provenance: wine-port dlls/msvcrt/undname.c get_extended_type (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_extended_type
fn get_extended_type(c: u8) -> Option<&'static str> {
    Some(match c {
        b'D' => "__int8",
        b'E' => "unsigned __int8",
        b'F' => "__int16",
        b'G' => "unsigned __int16",
        b'H' => "__int32",
        b'I' => "unsigned __int32",
        b'J' => "__int64",
        b'K' => "unsigned __int64",
        b'L' => "__int128",
        b'M' => "unsigned __int128",
        b'N' => "bool",
        b'Q' => "char8_t",
        b'S' => "char16_t",
        b'U' => "char32_t",
        b'W' => "wchar_t",
        _ => return None,
    })
}

// provenance: wine-port dlls/msvcrt/undname.c struct (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c struct function_signature
struct FunctionSignature {
    call_conv: Option<&'static str>,
    return_ct: DataType,
    arguments: String,
}

// provenance: wine-port dlls/msvcrt/undname.c get_function_signature (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c get_function_signature
fn get_function_signature(sym: &mut Sym) -> Option<FunctionSignature> {
    let mark = sym.stack.num;
    let ch = sym.next();
    let (call_conv, _exported) =
        get_calling_convention(ch, sym.flags & !UNDNAME_NO_ALLOCATION_LANGUAGE)?;
    let mut return_ct = DataType::default();
    if !demangle_datatype(sym, &mut return_ct, 0) {
        return None;
    }
    let arguments = get_args(sym, true, '(', ')')?;
    sym.stack.num = mark;
    Some(FunctionSignature {
        call_conv,
        return_ct,
        arguments,
    })
}

// provenance: wine-port dlls/msvcrt/undname.c demangle_datatype (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c demangle_datatype
fn demangle_datatype(sym: &mut Sym, ct: &mut DataType, flags: u32) -> bool {
    if !sym.enter() {
        return false;
    }
    demangle_datatype_inner(sym, ct, flags);
    sym.leave();
    // Wine: done: return ct->left != NULL;
    ct.left.is_some()
}

// provenance: wine-port dlls/msvcrt/undname.c demangle_datatype (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c demangle_datatype (body; every `goto done` is a `return`)
fn demangle_datatype_inner(sym: &mut Sym, ct: &mut DataType, flags: u32) {
    ct.left = None;
    ct.right = None;
    ct.flags = 0;

    let mut dt = sym.next();
    match dt {
        b'_' => {
            // MS type: __int8,__int16 etc
            ct.left = get_extended_type(sym.next()).map(str::to_string);
        }
        b'C' | b'D' | b'E' | b'F' | b'G' | b'H' | b'I' | b'J' | b'K' | b'M' | b'N' | b'O'
        | b'X' | b'Z' => {
            ct.left = get_simple_type(dt).map(str::to_string);
        }
        b'T' | b'U' | b'V' | b'Y' => {
            // Class/struct/union/cointerface
            let Some(struct_name) = get_class_name(sym) else {
                return;
            };
            let mut type_name = "";
            if sym.flags & UNDNAME_NO_COMPLEX_TYPE == 0 {
                type_name = match dt {
                    b'T' => "union ",
                    b'U' => "struct ",
                    b'V' => "class ",
                    _ => "cointerface ",
                };
            }
            ct.left = Some([type_name, struct_name.as_str()].concat());
        }
        b'?' => {
            // not all the time is seems
            if flags & IN_ARGS != 0 {
                let Some(ptr) = get_number(sym) else {
                    return;
                };
                ct.left = Some(format!("`template-parameter-{ptr}'"));
            } else {
                // `goto done` on failure: done follows anyway.
                let _ = get_qualified_type(ct, sym, b'?', flags);
            }
        }
        b'A' | b'B' => {
            // reference / volatile reference
            // `goto done` on failure: done follows anyway.
            let _ = get_qualified_type(ct, sym, dt, flags);
        }
        b'P' | b'Q' | b'R' | b'S' => {
            if flags & IN_ARGS == 0 {
                dt = b'P';
            }
            if sym.peek(0).is_ascii_digit() {
                let ptr_qualif = match dt {
                    b'Q' => "const",
                    b'R' => "volatile",
                    b'S' => "const volatile",
                    _ => "",
                };
                // FIXME (Wine): P6 = Function pointer, P8 = Member function pointer, others who knows..
                if sym.peek(0) == b'8' {
                    sym.adv(1);
                    let Some(class) = get_class_name(sym) else {
                        return;
                    };
                    let Some(function_qualifier) = get_function_qualifier(sym) else {
                        return;
                    };
                    let Some(fs) = get_function_signature(sym) else {
                        return;
                    };
                    ct.left = Some(format!(
                        "{}{} ({} {}::*{}",
                        o(&fs.return_ct.left),
                        o(&fs.return_ct.right),
                        fs.call_conv.unwrap_or(""),
                        class,
                        ptr_qualif
                    ));
                    ct.right = Some(format!("){}{}", fs.arguments, o(&function_qualifier)));
                } else if sym.peek(0) == b'6' {
                    sym.adv(1);
                    let Some(fs) = get_function_signature(sym) else {
                        return;
                    };
                    ct.left = Some(format!(
                        "{}{} ({}*{}",
                        o(&fs.return_ct.left),
                        o(&fs.return_ct.right),
                        fs.call_conv.unwrap_or(""),
                        ptr_qualif
                    ));
                    ct.flags = DT_NO_LEADING_WS;
                    ct.right = Some(format!("){}", fs.arguments));
                }
            } else {
                // `goto done` on failure: done follows anyway.
                let _ = get_qualified_type(ct, sym, dt, flags);
            }
        }
        b'W' => {
            if sym.peek(0) == b'4' {
                sym.adv(1);
                let Some(enum_name) = get_class_name(sym) else {
                    return;
                };
                if sym.flags & UNDNAME_NO_COMPLEX_TYPE != 0 {
                    ct.left = Some(enum_name);
                } else {
                    ct.left = Some(format!("enum {enum_name}"));
                }
            }
        }
        b'0'..=b'9' => {
            // Referring back to previously parsed type; left and right are pushed as two
            // separate strings.
            let i = usize::from(dt.saturating_sub(b'0')).saturating_mul(2);
            ct.left = sym.args.get_ref(i);
            ct.right = sym.args.get_ref(i.saturating_add(1));
        }
        b'$' => match sym.next() {
            b'0' => {
                ct.left = get_number(sym);
            }
            b'D' => {
                let Some(ptr) = get_number(sym) else {
                    return;
                };
                ct.left = Some(format!("`template-parameter{ptr}'"));
            }
            b'F' => {
                let Some(p1) = get_number(sym) else {
                    return;
                };
                let Some(p2) = get_number(sym) else {
                    return;
                };
                ct.left = Some(format!("{{{p1},{p2}}}"));
            }
            b'G' => {
                let Some(p1) = get_number(sym) else {
                    return;
                };
                let Some(p2) = get_number(sym) else {
                    return;
                };
                let Some(p3) = get_number(sym) else {
                    return;
                };
                ct.left = Some(format!("{{{p1},{p2},{p3}}}"));
            }
            b'Q' => {
                let Some(ptr) = get_number(sym) else {
                    return;
                };
                ct.left = Some(format!("`non-type-template-parameter{ptr}'"));
            }
            b'$' => match sym.peek(0) {
                b'A' => {
                    sym.adv(1);
                    if sym.peek(0) == b'6' {
                        sym.adv(1);
                        let Some(fs) = get_function_signature(sym) else {
                            return;
                        };
                        ct.left = Some(format!(
                            "{}{} {}{}",
                            o(&fs.return_ct.left),
                            o(&fs.return_ct.right),
                            fs.call_conv.unwrap_or(""),
                            fs.arguments
                        ));
                    }
                }
                b'B' => {
                    let mark = sym.stack.num;
                    let mut sub_ct = DataType::default();
                    let mut arr: Option<String> = None;
                    sym.adv(1);

                    // multidimensional arrays
                    if sym.peek(0) == b'Y' {
                        sym.adv(1);
                        let Some(n1) = get_number(sym) else {
                            return;
                        };
                        let num = atoi(&n1);
                        if !(0..=MAX_ARRAY_DIMS).contains(&num) {
                            // Deliberate difference: Wine loops (num--) ~forever on these.
                            sym.aborted = true;
                            return;
                        }
                        for _ in 0..num {
                            let n = get_number(sym);
                            let a = arr.get_or_insert_with(String::new);
                            a.push('[');
                            a.push_str(o(&n));
                            a.push(']');
                        }
                    }

                    if !demangle_datatype(sym, &mut sub_ct, 0) {
                        return;
                    }
                    ct.left = match &arr {
                        Some(arr) => Some(format!("{} {arr}", o(&sub_ct.left))),
                        None => sub_ct.left,
                    };
                    ct.right = sub_ct.right;
                    sym.stack.num = mark;
                }
                b'C' => {
                    sym.adv(1);
                    let mut xdt = DataType::default();
                    if !get_qualifier(sym, &mut xdt, None) {
                        return;
                    }
                    if !demangle_datatype(sym, ct, flags) {
                        return;
                    }
                    ct.left = Some(format!("{} {}", o(&ct.left), o(&xdt.left)));
                }
                b'Q' => {
                    sym.adv(1);
                    // `goto done` on failure: done follows anyway.
                    let _ = get_qualified_type(ct, sym, b'$', flags);
                }
                b'T' => {
                    sym.adv(1);
                    ct.left = Some("std::nullptr_t".to_string());
                }
                _ => {}
            },
            _ => {}
        },
        // Wine: ERR("Unknown type %c")
        _ => {}
    }
}

// provenance: wine-port dlls/msvcrt/undname.c handle_data (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c handle_data
fn handle_data(sym: &mut Sym) -> bool {
    let mut access: Option<&str> = None;
    let mut member_type: Option<&str> = None;
    let mut xdt = DataType::default();
    let mut ct = DataType::default();

    // 0 private static, 1 protected static, 2 public static, 3 private non-static,
    // 4 protected non-static, 5 public non-static, 6 ?? static, 7 ?? static
    if sym.flags & UNDNAME_NO_ACCESS_SPECIFIERS == 0 {
        // we only print the access for static members
        access = match sym.peek(0) {
            b'0' => Some("private: "),
            b'1' => Some("protected: "),
            b'2' => Some("public: "),
            _ => None,
        };
    }

    if sym.flags & UNDNAME_NO_MEMBER_TYPE == 0 && (b'0'..=b'2').contains(&sym.peek(0)) {
        member_type = Some("static ");
    }

    let name = get_class_string(sym, 0);

    match sym.next() {
        b'0'..=b'5' => {
            let mark = sym.stack.num;
            let mut class: Option<String> = None;
            if !demangle_datatype(sym, &mut ct, 0) {
                return false;
            }
            // class doesn't seem to be displayed
            if !get_qualifier(sym, &mut xdt, Some(&mut class)) {
                return false;
            }
            if let (Some(l), Some(r)) = (&xdt.left, &xdt.right) {
                xdt.left = Some(format!("{l} {r}"));
            } else if xdt.left.is_none() {
                xdt.left = xdt.right.clone();
            }
            sym.stack.num = mark;
        }
        b'6' | b'7' => {
            // compiler generated static
            ct.left = None;
            ct.right = None;
            if !get_qualifier(sym, &mut xdt, None) {
                return false;
            }
            if sym.peek(0) != b'@' {
                let Some(cls) = get_class_name(sym) else {
                    return false;
                };
                ct.right = Some(format!("{{for `{cls}'}}"));
            }
        }
        b'8' | b'9' => {
            xdt.left = None;
            ct.left = None;
            ct.right = None;
        }
        _ => return false,
    }
    if sym.flags & UNDNAME_NAME_ONLY != 0 {
        ct.left = None;
        ct.right = None;
        xdt.left = None;
    }

    sym.result = Some(
        [
            access.unwrap_or(""),
            member_type.unwrap_or(""),
            o(&ct.left),
            when(xdt.left.is_some() && ct.left.is_some(), " "),
            o(&xdt.left),
            when(xdt.left.is_some() || ct.left.is_some(), " "),
            o(&name),
            o(&ct.right),
        ]
        .concat(),
    );
    true
}

// provenance: wine-port dlls/msvcrt/undname.c handle_method (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c handle_method
fn handle_method(sym: &mut Sym, cast_op: bool) -> bool {
    let mut access_id: i32 = -1;
    let mut member_type: Option<&str> = None;
    let mut function_qualifier: Option<String> = None;
    let mut args_str: Option<String> = None;
    let mut has_args = true;
    let mut has_ret = true;

    let accmem = sym.next();
    if accmem == b'$' {
        let c = sym.peek(0);
        if (b'0'..=b'5').contains(&c) {
            access_id = sub_div(c, b'0', 2);
        } else if c == b'R' {
            access_id = sub_div(sym.peek(1), b'0', 2);
        } else if c != b'B' {
            return false;
        }
    } else if accmem.is_ascii_uppercase() {
        access_id = sub_div(accmem, b'A', 8);
    } else {
        return false;
    }

    let mut access: Option<String> = match access_id {
        0 => Some("private: ".to_string()),
        1 => Some("protected: ".to_string()),
        2 => Some("public: ".to_string()),
        _ => None,
    };
    // C: (accmem - 'A') % 8 with truncating signed modulo.
    let am8 = i32::from(accmem)
        .wrapping_sub(i32::from(b'A'))
        .checked_rem(8)
        .unwrap_or(0);
    if accmem == b'$' || am8 == 6 || am8 == 7 {
        access = Some(format!("[thunk]:{}", access.as_deref().unwrap_or(" ")));
    }

    if accmem == b'$' && sym.peek(0) != b'B' {
        member_type = Some("virtual ");
    } else if accmem <= b'X' {
        member_type = match am8 {
            2 | 3 => Some("static "),
            4..=7 => Some("virtual "),
            _ => None,
        };
    }

    if sym.flags & UNDNAME_NO_ACCESS_SPECIFIERS != 0 {
        access = None;
    }
    if sym.flags & UNDNAME_NO_MEMBER_TYPE != 0 {
        member_type = None;
    }

    let mut name = get_class_string(sym, 0);

    if accmem == b'$' && sym.peek(0) == b'B' {
        // vcall thunk
        sym.adv(1);
        let Some(n) = get_number(sym) else {
            return false;
        };
        if sym.next() != b'A' {
            return false;
        }
        name = Some(format!("{}{{{n},{{flat}}}}' }}'", o(&name)));
        has_args = false;
        has_ret = false;
    } else if accmem == b'$' && sym.peek(0) == b'R' {
        // vtordispex thunk
        sym.adv(2);
        let n1 = get_number(sym);
        let n2 = get_number(sym);
        let n3 = get_number(sym);
        let n4 = get_number(sym);
        let (Some(n1), Some(n2), Some(n3), Some(n4)) = (n1, n2, n3, n4) else {
            return false;
        };
        name = Some(format!("{}`vtordispex{{{n1},{n2},{n3},{n4}}}' ", o(&name)));
    } else if accmem == b'$' {
        // vtordisp thunk
        sym.adv(1);
        let n1 = get_number(sym);
        let n2 = get_number(sym);
        let (Some(n1), Some(n2)) = (n1, n2) else {
            return false;
        };
        name = Some(format!("{}`vtordisp{{{n1},{n2}}}' ", o(&name)));
    } else if am8 == 6 || am8 == 7 {
        // a thunk
        let n = get_number(sym);
        name = Some(format!("{}`adjustor{{{}}}' ", o(&name), o(&n)));
    }

    if has_args && (accmem == b'$' || (accmem <= b'X' && am8 != 2 && am8 != 3)) {
        // Implicit 'this' pointer
        let Some(q) = get_function_qualifier(sym) else {
            return false;
        };
        function_qualifier = q;
    }

    let ch = sym.next();
    let Some((call_conv, exported)) = get_calling_convention(ch, sym.flags) else {
        return false;
    };

    // Return type, or @ if 'void'
    let mut ct_ret = DataType::default();
    if has_ret && sym.peek(0) == b'@' {
        ct_ret.left = Some("void".to_string());
        ct_ret.right = None;
        sym.adv(1);
    } else if has_ret
        && !demangle_datatype(sym, &mut ct_ret, if cast_op { WS_AFTER_QUAL_IF } else { 0 })
    {
        return false;
    }
    if !has_ret || sym.flags & UNDNAME_NO_FUNCTION_RETURNS != 0 {
        ct_ret.left = None;
        ct_ret.right = None;
    }
    if cast_op {
        name = Some(format!(
            "{} {}{}",
            o(&name),
            o(&ct_ret.left),
            o(&ct_ret.right)
        ));
        ct_ret.left = None;
        ct_ret.right = None;
    }

    let mark = sym.stack.num;
    if has_args {
        args_str = get_args(sym, true, '(', ')');
        if args_str.is_none() {
            return false;
        }
    }
    if sym.flags & UNDNAME_NAME_ONLY != 0 {
        args_str = None;
        function_qualifier = None;
    }
    if sym.flags & UNDNAME_NO_THISTYPE != 0 {
        function_qualifier = None;
    }
    sym.stack.num = mark;

    // Note (Wine): '()' after 'Z' means 'throws', but we don't care here. Yet!!! FIXME
    sym.result = Some(
        [
            o(&access),
            member_type.unwrap_or(""),
            o(&ct_ret.left),
            when(ct_ret.left.is_some() && ct_ret.right.is_none(), " "),
            call_conv.unwrap_or(""),
            when(call_conv.is_some(), " "),
            exported.unwrap_or(""),
            o(&name),
            o(&args_str),
            o(&function_qualifier),
            o(&ct_ret.right),
        ]
        .concat(),
    );
    true
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum PostProcess {
    None,
    Constructor,
    Destructor,
    CastOperator,
}

// provenance: wine-port dlls/msvcrt/undname.c symbol_demangle (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c symbol_demangle
fn symbol_demangle(sym: &mut Sym) -> bool {
    if !sym.enter() {
        return false;
    }
    let ret = symbol_demangle_inner(sym);
    sym.leave();
    ret
}

// provenance: wine-port dlls/msvcrt/undname.c symbol_demangle (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c symbol_demangle (body)
fn symbol_demangle_inner(sym: &mut Sym) -> bool {
    let mut post_process = PostProcess::None;

    // FIXME (Wine): seems wrong as name, as it demangles a simple data type
    if sym.flags & UNDNAME_NO_ARGUMENTS != 0 {
        let mut ct = DataType::default();
        if demangle_datatype(sym, &mut ct, 0) {
            sym.result = Some([o(&ct.left), o(&ct.right)].concat());
            return true;
        }
        return false;
    }

    // MS mangled names always begin with '?'
    if sym.peek(0) != b'?' {
        return false;
    }
    sym.adv(1);

    // Then function name or operator code
    if sym.peek(0) == b'?' {
        let mut in_template = false;

        if sym.peek(1) == b'$' && sym.peek(2) == b'?' {
            in_template = true;
            sym.adv(2);
        }

        // C++ operator code (one character, or two if the first is '_')
        sym.adv(1);
        let function_name: Option<String> = match sym.peek(0) {
            b'0' => {
                post_process = PostProcess::Constructor;
                Some(String::new())
            }
            b'1' => {
                post_process = PostProcess::Destructor;
                Some(String::new())
            }
            b'B' => {
                post_process = PostProcess::CastOperator;
                Some("operator".to_string())
            }
            b'_' => {
                sym.adv(1);
                match sym.peek(0) {
                    b'C' => {
                        // string literal: followed by string encoding (native never undecode it)
                        // FIXME (Wine): should unmangle the whole string for error reporting
                        sym.result = Some("`string'".to_string());
                        let rest = sym.input.get(sym.cur..).unwrap_or(&[]);
                        return rest.last() == Some(&b'@');
                    }
                    b'R' => {
                        sym.flags |= UNDNAME_NO_FUNCTION_RETURNS;
                        sym.adv(1);
                        match sym.peek(0) {
                            b'0' => {
                                sym.adv(1);
                                let mut ct = DataType::default();
                                if !demangle_datatype(sym, &mut ct, 0) {
                                    return false;
                                }
                                sym.back();
                                Some(format!(
                                    "{}{} `RTTI Type Descriptor'",
                                    o(&ct.left),
                                    o(&ct.right)
                                ))
                            }
                            b'1' => {
                                sym.adv(1);
                                let n1 = get_number(sym);
                                let n2 = get_number(sym);
                                let n3 = get_number(sym);
                                let n4 = get_number(sym);
                                sym.back();
                                Some(format!(
                                    "`RTTI Base Class Descriptor at ({},{},{},{})'",
                                    o(&n1),
                                    o(&n2),
                                    o(&n3),
                                    o(&n4)
                                ))
                            }
                            b'2' => Some("`RTTI Base Class Array'".to_string()),
                            b'3' => Some("`RTTI Class Hierarchy Descriptor'".to_string()),
                            b'4' => Some("`RTTI Complete Object Locator'".to_string()),
                            // Wine: ERR("Unknown RTTI operator"), function_name stays NULL
                            _ => None,
                        }
                    }
                    b'_' => {
                        sym.adv(1);
                        match sym.peek(0) {
                            b'K' => {
                                sym.adv(1);
                                let lit = get_literal_string(sym);
                                sym.back();
                                Some(format!("operator \"\" {}", o(&lit)))
                            }
                            // Wine: FIXME("Unknown operator: __%c")
                            _ => return false,
                        }
                    }
                    c => match underscore_operator(c) {
                        Some(n) => Some(n.to_string()),
                        // Wine: ERR("Unknown operator: _%c")
                        None => return false,
                    },
                }
            }
            b'$' => {
                sym.adv(1);
                let Some(n) = get_template_name(sym) else {
                    return false;
                };
                sym.back();
                Some(n)
            }
            c => match simple_operator(c) {
                Some(n) => Some(n.to_string()),
                // Wine: FIXME: Other operators
                None => return false,
            },
        };
        sym.adv(1);
        let mut function_name = function_name;
        if in_template {
            let args_mark = sym.args.num;
            if let Some(args) = get_args(sym, false, '<', '>') {
                function_name = Some(match function_name {
                    Some(f) => [f.as_str(), args.as_str()].concat(),
                    None => args,
                });
            }
            sym.args.num = args_mark;
            sym.names.num = 0;
        }
        match function_name {
            Some(f) => sym.stack.push(f),
            // Deliberate difference: Wine pushes NULL (assert/crash).
            None => {
                sym.aborted = true;
                return false;
            }
        }
    } else if sym.peek(0) == b'$' {
        // Strange construct, it's a name with a template argument list and that's all.
        sym.adv(1);
        sym.result = get_template_name(sym);
        return sym.result.is_some();
    }

    // Either a class name, or '@' if the symbol is not a class member
    match sym.peek(0) {
        b'@' => sym.adv(1),
        b'$' => {}
        // Class the function is associated with, terminated by '@@'
        _ => {
            if !get_class(sym) {
                return false;
            }
        }
    }

    match post_process {
        PostProcess::None => {}
        PostProcess::Constructor | PostProcess::Destructor => {
            // it's time to set the member name for ctor & dtor
            if sym.stack.num <= 1 {
                return false;
            }
            let (Some(e0), Some(e1)) = (sym.stack.elts.first(), sym.stack.elts.get(1)) else {
                return false;
            };
            let s = [
                when(post_process == PostProcess::Destructor, "~"),
                e1.as_str(),
                e0.as_str(),
            ]
            .concat();
            if let Some(slot) = sym.stack.elts.get_mut(0) {
                *slot = s;
            }
            // ctors and dtors don't have return type
            sym.flags |= UNDNAME_NO_FUNCTION_RETURNS;
        }
        PostProcess::CastOperator => {
            sym.flags &= !UNDNAME_NO_FUNCTION_RETURNS;
        }
    }

    // Function/Data type and access level
    let c = sym.peek(0);
    if c.is_ascii_digit() {
        handle_data(sym)
    } else if c.is_ascii_uppercase() || c == b'$' {
        handle_method(sym, post_process == PostProcess::CastOperator)
    } else {
        false
    }
}

// provenance: wine-port dlls/msvcrt/undname.c symbol_demangle (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c symbol_demangle (one-character operator codes)
fn simple_operator(c: u8) -> Option<&'static str> {
    Some(match c {
        b'2' => "operator new",
        b'3' => "operator delete",
        b'4' => "operator=",
        b'5' => "operator>>",
        b'6' => "operator<<",
        b'7' => "operator!",
        b'8' => "operator==",
        b'9' => "operator!=",
        b'A' => "operator[]",
        b'C' => "operator->",
        b'D' => "operator*",
        b'E' => "operator++",
        b'F' => "operator--",
        b'G' => "operator-",
        b'H' => "operator+",
        b'I' => "operator&",
        b'J' => "operator->*",
        b'K' => "operator/",
        b'L' => "operator%",
        b'M' => "operator<",
        b'N' => "operator<=",
        b'O' => "operator>",
        b'P' => "operator>=",
        b'Q' => "operator,",
        b'R' => "operator()",
        b'S' => "operator~",
        b'T' => "operator^",
        b'U' => "operator|",
        b'V' => "operator&&",
        b'W' => "operator||",
        b'X' => "operator*=",
        b'Y' => "operator+=",
        b'Z' => "operator-=",
        _ => return None,
    })
}

// provenance: wine-port dlls/msvcrt/undname.c symbol_demangle (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c symbol_demangle ('_' + one-character operator codes)
fn underscore_operator(c: u8) -> Option<&'static str> {
    Some(match c {
        b'0' => "operator/=",
        b'1' => "operator%=",
        b'2' => "operator>>=",
        b'3' => "operator<<=",
        b'4' => "operator&=",
        b'5' => "operator|=",
        b'6' => "operator^=",
        b'7' => "`vftable'",
        b'8' => "`vbtable'",
        b'9' => "`vcall'",
        b'A' => "`typeof'",
        b'B' => "`local static guard'",
        b'D' => "`vbase destructor'",
        b'E' => "`vector deleting destructor'",
        b'F' => "`default constructor closure'",
        b'G' => "`scalar deleting destructor'",
        b'H' => "`vector constructor iterator'",
        b'I' => "`vector destructor iterator'",
        b'J' => "`vector vbase constructor iterator'",
        b'K' => "`virtual displacement map'",
        b'L' => "`eh vector constructor iterator'",
        b'M' => "`eh vector destructor iterator'",
        b'N' => "`eh vector vbase constructor iterator'",
        b'O' => "`copy constructor closure'",
        b'S' => "`local vftable'",
        b'T' => "`local vftable constructor closure'",
        b'U' => "operator new[]",
        b'V' => "operator delete[]",
        b'X' => "`placement delete closure'",
        b'Y' => "`placement delete[] closure'",
        _ => return None,
    })
}

// provenance: wine-data dlls/msvcrt/tests/cpp.c test_demangle test_demangle_datatype test_type_info, dlls/ucrtbase/tests test___unDName (LGPL-2.1-or-later)
#[cfg(test)]
mod tests {
    use super::*;

    fn und(m: &str, flags: u32) -> String {
        String::from_utf8_lossy(&undname(m.as_bytes(), flags).unwrap_or_default()).into_owned()
    }

    // provenance: wine-port dlls/msvcrt/tests/cpp.c test_demangle (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/tests/cpp.c test_demangle. (in, out, broken-on-native, flags).
    // `broken` is only accepted on native Windows (broken() is FALSE under Wine), so the
    // expected value is always `out`. Wine's table has no entry 134.
    #[rustfmt::skip]
    const DEMANGLE: &[(&str, &str, Option<&str>, u32)] = &[
            /* 0 */ ("??0bad_alloc@std@@QAE@ABV01@@Z", "public: __thiscall std::bad_alloc::bad_alloc(class std::bad_alloc const &)", Some("public: __thiscall std::bad_alloc::bad_alloc(class bad_alloc::bad_alloc const &)"), 0x0),
            /* 1 */ ("??0bad_alloc@std@@QAE@PBD@Z", "public: __thiscall std::bad_alloc::bad_alloc(char const *)", None, 0x0),
            /* 2 */ ("??0bad_cast@@AAE@PBQBD@Z", "private: __thiscall bad_cast::bad_cast(char const * const *)", None, 0x0),
            /* 3 */ ("??0bad_cast@@QAE@ABQBD@Z", "public: __thiscall bad_cast::bad_cast(char const * const &)", None, 0x0),
            /* 4 */ ("??0bad_cast@@QAE@ABV0@@Z", "public: __thiscall bad_cast::bad_cast(class bad_cast const &)", None, 0x0),
            /* 5 */ ("??0bad_exception@std@@QAE@ABV01@@Z", "public: __thiscall std::bad_exception::bad_exception(class std::bad_exception const &)", Some("public: __thiscall std::bad_exception::bad_exception(class bad_exception::bad_exception const &)"), 0x0),
            /* 6 */ ("??0bad_exception@std@@QAE@PBD@Z", "public: __thiscall std::bad_exception::bad_exception(char const *)", None, 0x0),
            /* 7 */ ("??0?$basic_filebuf@DU?$char_traits@D@std@@@std@@QAE@ABV01@@Z", "public: __thiscall std::basic_filebuf<char,struct std::char_traits<char> >::basic_filebuf<char,struct std::char_traits<char> >(class std::basic_filebuf<char,struct std::char_traits<char> > const &)", Some("public: __thiscall std::basic_filebuf<char,struct std::char_traits<char> >::basic_filebuf<char,struct std::char_traits<char> >(class basic_filebuf<char,struct std::char_traits<char> >::basic_filebuf<char,struct std::char_traits<char> > const &)"), 0x0),
            /* 8 */ ("??0?$basic_filebuf@DU?$char_traits@D@std@@@std@@QAE@PAU_iobuf@@@Z", "public: __thiscall std::basic_filebuf<char,struct std::char_traits<char> >::basic_filebuf<char,struct std::char_traits<char> >(struct _iobuf *)", None, 0x0),
            /* 9 */ ("??0?$basic_filebuf@DU?$char_traits@D@std@@@std@@QAE@W4_Uninitialized@1@@Z", "public: __thiscall std::basic_filebuf<char,struct std::char_traits<char> >::basic_filebuf<char,struct std::char_traits<char> >(enum std::_Uninitialized)", Some("public: __thiscall std::basic_filebuf<char,struct std::char_traits<char> >::basic_filebuf<char,struct std::char_traits<char> >(enum basic_filebuf<char,struct std::char_traits<char> >::_Uninitialized)"), 0x0),
            /* 10 */ ("??0?$basic_filebuf@GU?$char_traits@G@std@@@std@@QAE@ABV01@@Z", "public: __thiscall std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >(class std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> > const &)", Some("public: __thiscall std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >(class basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> > const &)"), 0x0),
            /* 11 */ ("??0?$basic_filebuf@GU?$char_traits@G@std@@@std@@QAE@PAU_iobuf@@@Z", "public: __thiscall std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >(struct _iobuf *)", None, 0x0),
            /* 12 */ ("??0?$basic_filebuf@GU?$char_traits@G@std@@@std@@QAE@W4_Uninitialized@1@@Z", "public: __thiscall std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >(enum std::_Uninitialized)", Some("public: __thiscall std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >(enum basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::_Uninitialized)"), 0x0),
            /* 13 */ ("??0?$basic_stringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAE@ABV01@@Z", "public: __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >(class std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> > const &)", Some("public: __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >(class basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> > const &)"), 0x0),
            /* 14 */ ("??0?$basic_stringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAE@ABV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@1@H@Z", "public: __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >(class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &,int)", Some("public: __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >(class basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &,int)"), 0x0),
            /* 15 */ ("??0?$basic_stringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAE@H@Z", "public: __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >(int)", None, 0x0),
            /* 16 */ ("??0?$basic_stringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAE@ABV01@@Z", "public: __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >(class std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)", Some("public: __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >(class basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)"), 0x0),
            /* 17 */ ("??0?$basic_stringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAE@ABV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@1@H@Z", "public: __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >(class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &,int)", Some("public: __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >(class basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &,int)"), 0x0),
            /* 18 */ ("??0?$basic_stringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAE@H@Z", "public: __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >(int)", None, 0x0),
            /* 19 */ ("??0?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QAE@ABV_Locinfo@1@I@Z", "public: __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >(class std::_Locinfo const &,unsigned int)", Some("public: __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >(class num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::_Locinfo const &,unsigned int)"), 0x0),
            /* 20 */ ("??0?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QAE@I@Z", "public: __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >(unsigned int)", None, 0x0),
            /* 21 */ ("??0?$num_get@GV?$istreambuf_iterator@GU?$char_traits@G@std@@@std@@@std@@QAE@ABV_Locinfo@1@I@Z", "public: __thiscall std::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >(class std::_Locinfo const &,unsigned int)", Some("public: __thiscall std::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >(class num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >::_Locinfo const &,unsigned int)"), 0x0),
            /* 22 */ ("??0?$num_get@GV?$istreambuf_iterator@GU?$char_traits@G@std@@@std@@@std@@QAE@I@Z", "public: __thiscall std::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >(unsigned int)", None, 0x0),
            /* 23 */ ("??0streambuf@@QAE@ABV0@@Z", "public: __thiscall streambuf::streambuf(class streambuf const &)", None, 0x0),
            /* 24 */ ("??0strstreambuf@@QAE@ABV0@@Z", "public: __thiscall strstreambuf::strstreambuf(class strstreambuf const &)", None, 0x0),
            /* 25 */ ("??0strstreambuf@@QAE@H@Z", "public: __thiscall strstreambuf::strstreambuf(int)", None, 0x0),
            /* 26 */ ("??0strstreambuf@@QAE@Q6APAXJ@ZS6AXPAX@Z@Z", "public: __thiscall strstreambuf::strstreambuf(void * (__cdecl*const)(long),void (__cdecl*const volatile)(void *))", None, 0x0),
            /* 27 */ ("??0strstreambuf@@QAE@PADH0@Z", "public: __thiscall strstreambuf::strstreambuf(char *,int,char *)", None, 0x0),
            /* 28 */ ("??0strstreambuf@@QAE@PAEH0@Z", "public: __thiscall strstreambuf::strstreambuf(unsigned char *,int,unsigned char *)", None, 0x0),
            /* 29 */ ("??0strstreambuf@@QAE@XZ", "public: __thiscall strstreambuf::strstreambuf(void)", None, 0x0),
            /* 30 */ ("??1__non_rtti_object@std@@UAE@XZ", "public: virtual __thiscall std::__non_rtti_object::~__non_rtti_object(void)", None, 0x0),
            /* 31 */ ("??1__non_rtti_object@@UAE@XZ", "public: virtual __thiscall __non_rtti_object::~__non_rtti_object(void)", None, 0x0),
            /* 32 */ ("??1?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@UAE@XZ", "public: virtual __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::~num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >(void)", None, 0x0),
            /* 33 */ ("??1?$num_get@GV?$istreambuf_iterator@GU?$char_traits@G@std@@@std@@@std@@UAE@XZ", "public: virtual __thiscall std::num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >::~num_get<unsigned short,class std::istreambuf_iterator<unsigned short,struct std::char_traits<unsigned short> > >(void)", None, 0x0),
            /* 34 */ ("??4istream_withassign@@QAEAAV0@ABV0@@Z", "public: class istream_withassign & __thiscall istream_withassign::operator=(class istream_withassign const &)", None, 0x0),
            /* 35 */ ("??4istream_withassign@@QAEAAVistream@@ABV1@@Z", "public: class istream & __thiscall istream_withassign::operator=(class istream const &)", None, 0x0),
            /* 36 */ ("??4istream_withassign@@QAEAAVistream@@PAVstreambuf@@@Z", "public: class istream & __thiscall istream_withassign::operator=(class streambuf *)", None, 0x0),
            /* 37 */ ("??5std@@YAAAV?$basic_istream@DU?$char_traits@D@std@@@0@AAV10@AAC@Z", "class std::basic_istream<char,struct std::char_traits<char> > & __cdecl std::operator>>(class std::basic_istream<char,struct std::char_traits<char> > &,signed char &)", None, 0x0),
            /* 38 */ ("??5std@@YAAAV?$basic_istream@DU?$char_traits@D@std@@@0@AAV10@AAD@Z", "class std::basic_istream<char,struct std::char_traits<char> > & __cdecl std::operator>>(class std::basic_istream<char,struct std::char_traits<char> > &,char &)", None, 0x0),
            /* 39 */ ("??5std@@YAAAV?$basic_istream@DU?$char_traits@D@std@@@0@AAV10@AAE@Z", "class std::basic_istream<char,struct std::char_traits<char> > & __cdecl std::operator>>(class std::basic_istream<char,struct std::char_traits<char> > &,unsigned char &)", None, 0x0),
            /* 40 */ ("??6?$basic_ostream@GU?$char_traits@G@std@@@std@@QAEAAV01@P6AAAVios_base@1@AAV21@@Z@Z", "public: class std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> > & __thiscall std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> >::operator<<(class std::ios_base & (__cdecl*)(class std::ios_base &))", None, 0x0),
            /* 41 */ ("??6?$basic_ostream@GU?$char_traits@G@std@@@std@@QAEAAV01@PAV?$basic_streambuf@GU?$char_traits@G@std@@@1@@Z", "public: class std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> > & __thiscall std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> >::operator<<(class std::basic_streambuf<unsigned short,struct std::char_traits<unsigned short> > *)", None, 0x0),
            /* 42 */ ("??6?$basic_ostream@GU?$char_traits@G@std@@@std@@QAEAAV01@PBX@Z", "public: class std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> > & __thiscall std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> >::operator<<(void const *)", None, 0x0),
            /* 43 */ ("??_8?$basic_fstream@DU?$char_traits@D@std@@@std@@7B?$basic_ostream@DU?$char_traits@D@std@@@1@@", "const std::basic_fstream<char,struct std::char_traits<char> >::`vbtable'{for `std::basic_ostream<char,struct std::char_traits<char> >'}", None, 0x0),
            /* 44 */ ("??_8?$basic_fstream@GU?$char_traits@G@std@@@std@@7B?$basic_istream@GU?$char_traits@G@std@@@1@@", "const std::basic_fstream<unsigned short,struct std::char_traits<unsigned short> >::`vbtable'{for `std::basic_istream<unsigned short,struct std::char_traits<unsigned short> >'}", None, 0x0),
            /* 45 */ ("??_8?$basic_fstream@GU?$char_traits@G@std@@@std@@7B?$basic_ostream@GU?$char_traits@G@std@@@1@@", "const std::basic_fstream<unsigned short,struct std::char_traits<unsigned short> >::`vbtable'{for `std::basic_ostream<unsigned short,struct std::char_traits<unsigned short> >'}", None, 0x0),
            /* 46 */ ("??9std@@YA_NPBDABV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@0@@Z", "bool __cdecl std::operator!=(char const *,class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &)", None, 0x0),
            /* 47 */ ("??9std@@YA_NPBGABV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@0@@Z", "bool __cdecl std::operator!=(unsigned short const *,class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)", None, 0x0),
            /* 48 */ ("??A?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAEAADI@Z", "public: char & __thiscall std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> >::operator[](unsigned int)", None, 0x0),
            /* 49 */ ("??A?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QBEABDI@Z", "public: char const & __thiscall std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> >::operator[](unsigned int)const ", None, 0x0),
            /* 50 */ ("??A?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAEAAGI@Z", "public: unsigned short & __thiscall std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::operator[](unsigned int)", None, 0x0),
            /* 51 */ ("??A?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QBEABGI@Z", "public: unsigned short const & __thiscall std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::operator[](unsigned int)const ", None, 0x0),
            /* 52 */ ("?abs@std@@YAMABV?$complex@M@1@@Z", "float __cdecl std::abs(class std::complex<float> const &)", None, 0x0),
            /* 53 */ ("?abs@std@@YANABV?$complex@N@1@@Z", "double __cdecl std::abs(class std::complex<double> const &)", None, 0x0),
            /* 54 */ ("?abs@std@@YAOABV?$complex@O@1@@Z", "long double __cdecl std::abs(class std::complex<long double> const &)", None, 0x0),
            /* 55 */ ("?cin@std@@3V?$basic_istream@DU?$char_traits@D@std@@@1@A", "class std::basic_istream<char,struct std::char_traits<char> > std::cin", None, 0x0),
            /* 56 */ ("?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MBE?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AAVios_base@2@AAHAAG@Z", "protected: virtual class std::istreambuf_iterator<char,struct std::char_traits<char> > __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::do_get(class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::ios_base &,int &,unsigned short &)const ", None, 0x0),
            /* 57 */ ("?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MBE?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AAVios_base@2@AAHAAI@Z", "protected: virtual class std::istreambuf_iterator<char,struct std::char_traits<char> > __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::do_get(class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::ios_base &,int &,unsigned int &)const ", None, 0x0),
            /* 58 */ ("?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MBE?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AAVios_base@2@AAHAAJ@Z", "protected: virtual class std::istreambuf_iterator<char,struct std::char_traits<char> > __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::do_get(class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::ios_base &,int &,long &)const ", None, 0x0),
            /* 59 */ ("?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MBE?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AAVios_base@2@AAHAAK@Z", "protected: virtual class std::istreambuf_iterator<char,struct std::char_traits<char> > __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::do_get(class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::ios_base &,int &,unsigned long &)const ", None, 0x0),
            /* 60 */ ("?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MBE?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AAVios_base@2@AAHAAM@Z", "protected: virtual class std::istreambuf_iterator<char,struct std::char_traits<char> > __thiscall std::num_get<char,class std::istreambuf_iterator<char,struct std::char_traits<char> > >::do_get(class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::istreambuf_iterator<char,struct std::char_traits<char> >,class std::ios_base &,int &,float &)const ", None, 0x0),
            /* 61 */ ("?_query_new_handler@@YAR6AHI@ZXZ", "int (__cdecl*__cdecl _query_new_handler(void))(unsigned int)", None, 0x0),
            /* 62 */ ("?register_callback@ios_base@std@@QAEXP6AXW4event@12@AAV12@H@ZH@Z", "public: void __thiscall std::ios_base::register_callback(void (__cdecl*)(enum std::ios_base::event,class std::ios_base &,int),int)", None, 0x0),
            /* 63 */ ("?seekg@?$basic_istream@DU?$char_traits@D@std@@@std@@QAEAAV12@JW4seekdir@ios_base@2@@Z", "public: class std::basic_istream<char,struct std::char_traits<char> > & __thiscall std::basic_istream<char,struct std::char_traits<char> >::seekg(long,enum std::ios_base::seekdir)", None, 0x0),
            /* 64 */ ("?seekg@?$basic_istream@DU?$char_traits@D@std@@@std@@QAEAAV12@V?$fpos@H@2@@Z", "public: class std::basic_istream<char,struct std::char_traits<char> > & __thiscall std::basic_istream<char,struct std::char_traits<char> >::seekg(class std::fpos<int>)", None, 0x0),
            /* 65 */ ("?seekg@?$basic_istream@GU?$char_traits@G@std@@@std@@QAEAAV12@JW4seekdir@ios_base@2@@Z", "public: class std::basic_istream<unsigned short,struct std::char_traits<unsigned short> > & __thiscall std::basic_istream<unsigned short,struct std::char_traits<unsigned short> >::seekg(long,enum std::ios_base::seekdir)", None, 0x0),
            /* 66 */ ("?seekg@?$basic_istream@GU?$char_traits@G@std@@@std@@QAEAAV12@V?$fpos@H@2@@Z", "public: class std::basic_istream<unsigned short,struct std::char_traits<unsigned short> > & __thiscall std::basic_istream<unsigned short,struct std::char_traits<unsigned short> >::seekg(class std::fpos<int>)", None, 0x0),
            /* 67 */ ("?seekoff@?$basic_filebuf@DU?$char_traits@D@std@@@std@@MAE?AV?$fpos@H@2@JW4seekdir@ios_base@2@H@Z", "protected: virtual class std::fpos<int> __thiscall std::basic_filebuf<char,struct std::char_traits<char> >::seekoff(long,enum std::ios_base::seekdir,int)", None, 0x0),
            /* 68 */ ("?seekoff@?$basic_filebuf@GU?$char_traits@G@std@@@std@@MAE?AV?$fpos@H@2@JW4seekdir@ios_base@2@H@Z", "protected: virtual class std::fpos<int> __thiscall std::basic_filebuf<unsigned short,struct std::char_traits<unsigned short> >::seekoff(long,enum std::ios_base::seekdir,int)", None, 0x0),
            /* 69 */ ("?set_new_handler@@YAP6AXXZP6AXXZ@Z", "void (__cdecl*__cdecl set_new_handler(void (__cdecl*)(void)))(void)", None, 0x0),
            /* 70 */ ("?str@?$basic_istringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAEXABV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@@Z", "public: void __thiscall std::basic_istringstream<char,struct std::char_traits<char>,class std::allocator<char> >::str(class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &)", None, 0x0),
            /* 71 */ ("?str@?$basic_istringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QBE?AV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@XZ", "public: class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > __thiscall std::basic_istringstream<char,struct std::char_traits<char>,class std::allocator<char> >::str(void)const ", None, 0x0),
            /* 72 */ ("?str@?$basic_istringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAEXABV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@@Z", "public: void __thiscall std::basic_istringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)", None, 0x0),
            /* 73 */ ("?str@?$basic_istringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QBE?AV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@XZ", "public: class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > __thiscall std::basic_istringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(void)const ", None, 0x0),
            /* 74 */ ("?str@?$basic_ostringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAEXABV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@@Z", "public: void __thiscall std::basic_ostringstream<char,struct std::char_traits<char>,class std::allocator<char> >::str(class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &)", None, 0x0),
            /* 75 */ ("?str@?$basic_ostringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QBE?AV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@XZ", "public: class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > __thiscall std::basic_ostringstream<char,struct std::char_traits<char>,class std::allocator<char> >::str(void)const ", None, 0x0),
            /* 76 */ ("?str@?$basic_ostringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAEXABV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@@Z", "public: void __thiscall std::basic_ostringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)", None, 0x0),
            /* 77 */ ("?str@?$basic_ostringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QBE?AV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@XZ", "public: class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > __thiscall std::basic_ostringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(void)const ", None, 0x0),
            /* 78 */ ("?str@?$basic_stringbuf@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAEXABV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@@Z", "public: void __thiscall std::basic_stringbuf<char,struct std::char_traits<char>,class std::allocator<char> >::str(class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &)", None, 0x0),
            /* 79 */ ("?str@?$basic_stringbuf@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QBE?AV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@XZ", "public: class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > __thiscall std::basic_stringbuf<char,struct std::char_traits<char>,class std::allocator<char> >::str(void)const ", None, 0x0),
            /* 80 */ ("?str@?$basic_stringbuf@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAEXABV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@@Z", "public: void __thiscall std::basic_stringbuf<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)", None, 0x0),
            /* 81 */ ("?str@?$basic_stringbuf@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QBE?AV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@XZ", "public: class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > __thiscall std::basic_stringbuf<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(void)const ", None, 0x0),
            /* 82 */ ("?str@?$basic_stringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QAEXABV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@@Z", "public: void __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::str(class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > const &)", None, 0x0),
            /* 83 */ ("?str@?$basic_stringstream@DU?$char_traits@D@std@@V?$allocator@D@2@@std@@QBE?AV?$basic_string@DU?$char_traits@D@std@@V?$allocator@D@2@@2@XZ", "public: class std::basic_string<char,struct std::char_traits<char>,class std::allocator<char> > __thiscall std::basic_stringstream<char,struct std::char_traits<char>,class std::allocator<char> >::str(void)const ", None, 0x0),
            /* 84 */ ("?str@?$basic_stringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QAEXABV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@@Z", "public: void __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > const &)", None, 0x0),
            /* 85 */ ("?str@?$basic_stringstream@GU?$char_traits@G@std@@V?$allocator@G@2@@std@@QBE?AV?$basic_string@GU?$char_traits@G@std@@V?$allocator@G@2@@2@XZ", "public: class std::basic_string<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> > __thiscall std::basic_stringstream<unsigned short,struct std::char_traits<unsigned short>,class std::allocator<unsigned short> >::str(void)const ", None, 0x0),
            /* 86 */ ("?_Sync@ios_base@std@@0_NA", "private: static bool std::ios_base::_Sync", None, 0x0),
            /* 87 */ ("??_U@YAPAXI@Z", "void * __cdecl operator new[](unsigned int)", None, 0x0),
            /* 88 */ ("??_V@YAXPAX@Z", "void __cdecl operator delete[](void *)", None, 0x0),
            /* 89 */ ("??X?$_Complex_base@M@std@@QAEAAV01@ABM@Z", "public: class std::_Complex_base<float> & __thiscall std::_Complex_base<float>::operator*=(float const &)", None, 0x0),
            /* 90 */ ("??Xstd@@YAAAV?$complex@M@0@AAV10@ABV10@@Z", "class std::complex<float> & __cdecl std::operator*=(class std::complex<float> &,class std::complex<float> const &)", None, 0x0),
            /* 91 */ ("?aaa@@YAHAAUbbb@@@Z", "int __cdecl aaa(struct bbb &)", None, 0x0),
            /* 92 */ ("?aaa@@YAHBAUbbb@@@Z", "int __cdecl aaa(struct bbb & volatile)", None, 0x0),
            /* 93 */ ("?aaa@@YAHPAUbbb@@@Z", "int __cdecl aaa(struct bbb *)", None, 0x0),
            /* 94 */ ("?aaa@@YAHQAUbbb@@@Z", "int __cdecl aaa(struct bbb * const)", None, 0x0),
            /* 95 */ ("?aaa@@YAHRAUbbb@@@Z", "int __cdecl aaa(struct bbb * volatile)", None, 0x0),
            /* 96 */ ("?aaa@@YAHSAUbbb@@@Z", "int __cdecl aaa(struct bbb * const volatile)", None, 0x0),
            /* 97 */ ("??0aa.a@@QAE@XZ", "??0aa.a@@QAE@XZ", None, 0x0),
            /* 98 */ ("??0aa$_3a@@QAE@XZ", "public: __thiscall aa$_3a::aa$_3a(void)", None, 0x0),
            /* 99 */ ("??2?$aaa@AAUbbb@@AAUccc@@AAU2@@ddd@1eee@2@QAEHXZ", "public: int __thiscall eee::eee::ddd::ddd::aaa<struct bbb &,struct ccc &,struct ccc &>::operator new(void)", None, 0x0),
            /* 100 */ ("?pSW@@3P6GHKPAX0PAU_tagSTACKFRAME@@0P6GH0K0KPAK@ZP6GPAX0K@ZP6GK0K@ZP6GK00PAU_tagADDRESS@@@Z@ZA", "int (__stdcall* pSW)(unsigned long,void *,void *,struct _tagSTACKFRAME *,void *,int (__stdcall*)(void *,unsigned long,void *,unsigned long,unsigned long *),void * (__stdcall*)(void *,unsigned long),unsigned long (__stdcall*)(void *,unsigned long),unsigned long (__stdcall*)(void *,void *,struct _tagADDRESS *))", None, 0x0),
            /* 101 */ ("?$_aaa@Vbbb@@", "_aaa<class bbb>", None, 0x0),
            /* 102 */ ("?$aaa@Vbbb@ccc@@Vddd@2@", "aaa<class ccc::bbb,class ccc::ddd>", None, 0x0),
            /* 103 */ ("??0?$Foo@P6GHPAX0@Z@@QAE@PAD@Z", "public: __thiscall Foo<int (__stdcall*)(void *,void *)>::Foo<int (__stdcall*)(void *,void *)>(char *)", None, 0x0),
            /* 104 */ ("??0?$Foo@P6GHPAX0@Z@@QAE@PAD@Z", "__thiscall Foo<int (__stdcall*)(void *,void *)>::Foo<int (__stdcall*)(void *,void *)>(char *)", None, 0x880),
            /* 105 */ ("?Qux@Bar@@0PAP6AHPAV1@AAH1PAH@ZA", "private: static int (__cdecl** Bar::Qux)(class Bar *,int &,int &,int *)", None, 0x0),
            /* 106 */ ("?Qux@Bar@@0PAP6AHPAV1@AAH1PAH@ZA", "Bar::Qux", None, 0x1800),
            /* 107 */ ("?$AAA@$DBAB@", "AAA<`template-parameter257'>", None, 0x0),
            /* 108 */ ("?$AAA@?C@", "AAA<`template-parameter-2'>", None, 0x0),
            /* 109 */ ("?$AAA@PAUBBB@@", "AAA<struct BBB *>", None, 0x0),
            /* 110 */ ("??$ccccc@PAVaaa@@@bar@bb@foo@@DGPAV0@PAV0@PAVee@@IPAPAVaaa@@1@Z", "private: static class bar * __stdcall foo::bb::bar::ccccc<class aaa *>(class bar *,class ee *,unsigned int,class aaa * *,class ee *)", Some("??$ccccc@PAVaaa@@@bar@bb@foo@@DGPAV0@PAV0@PAVee@@IPAPAVaaa@@1@Z"), 0x0),
            /* 111 */ ("?f@T@@QAEHQCY1BE@BO@D@Z", "public: int __thiscall T::f(char (volatile * const)[20][30])", None, 0x0),
            /* 112 */ ("?f@T@@QAEHQAY2BE@BO@CI@D@Z", "public: int __thiscall T::f(char (* const)[20][30][40])", None, 0x0),
            /* 113 */ ("?f@T@@QAEHQAY1BE@BO@$$CBD@Z", "public: int __thiscall T::f(char const (* const)[20][30])", None, 0x0),
            /* 114 */ ("??0?$Foo@U?$vector_c@H$00$01$0?1$0A@$0A@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@$0HPPPPPPP@@mpl@boost@@@@QAE@XZ", "public: __thiscall Foo<struct boost::mpl::vector_c<int,1,2,-2,0,0,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647> >::Foo<struct boost::mpl::vector_c<int,1,2,-2,0,0,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647,2147483647> >(void)", None, 0x0),
            /* 115 */ ("?swprintf@@YAHPAGIPBGZZ", "int __cdecl swprintf(unsigned short *,unsigned int,unsigned short const *,...)", None, 0x0),
            /* 116 */ ("?vswprintf@@YAHPAGIPBGPAD@Z", "int __cdecl vswprintf(unsigned short *,unsigned int,unsigned short const *,char *)", None, 0x0),
            /* 117 */ ("?vswprintf@@YAHPA_WIPB_WPAD@Z", "int __cdecl vswprintf(wchar_t *,unsigned int,wchar_t const *,char *)", None, 0x0),
            /* 118 */ ("?swprintf@@YAHPA_WIPB_WZZ", "int __cdecl swprintf(wchar_t *,unsigned int,wchar_t const *,...)", None, 0x0),
            /* 119 */ ("??Xstd@@YAAEAV?$complex@M@0@AEAV10@AEBV10@@Z", "class std::complex<float> & __ptr64 __cdecl std::operator*=(class std::complex<float> & __ptr64,class std::complex<float> const & __ptr64)", None, 0x0),
            /* 120 */ ("?_Doraise@bad_cast@std@@MEBAXXZ", "protected: virtual void __cdecl std::bad_cast::_Doraise(void)const __ptr64", None, 0x0),
            /* 121 */ ("??$?DM@std@@YA?AV?$complex@M@0@ABMABV10@@Z", "class std::complex<float> __cdecl std::operator*<float>(float const &,class std::complex<float> const &)", Some("??$?DM@std@@YA?AV?$complex@M@0@ABMABV10@@Z"), 0x0),
            /* 122 */ ("?_R2@?BN@???$_Fabs@N@std@@YANAEBV?$complex@N@1@PEAH@Z@4NB", "double const `double __cdecl std::_Fabs<double>(class std::complex<double> const & __ptr64,int * __ptr64)'::`29'::_R2", Some("?_R2@?BN@???$_Fabs@N@std@@YANAEBV?$complex@N@1@PEAH@Z@4NB"), 0x0),
            /* 123 */ ("?vtordisp_thunk@std@@$4PPPPPPPM@3EAA_NXZ", "[thunk]:public: virtual bool __cdecl std::vtordisp_thunk`vtordisp{4294967292,4}' (void) __ptr64", Some("[thunk]:public: virtual bool __cdecl std::vtordisp_thunk`vtordisp{-4,4}' (void) __ptr64"), 0x0),
            /* 124 */ ("??_9CView@@$BBII@AE", "[thunk]: __thiscall CView::`vcall'{392,{flat}}' }'", Some("[thunk]: __thiscall CView::`vcall'{392,{flat}}' "), 0x0),
            /* 125 */ ("?_dispatch@_impl_Engine@SalomeApp@@$R4CE@BA@PPPPPPPM@7AE_NAAVomniCallHandle@@@Z", "[thunk]:public: virtual bool __thiscall SalomeApp::_impl_Engine::_dispatch`vtordispex{36,16,4294967292,8}' (class omniCallHandle &)", Some("?_dispatch@_impl_Engine@SalomeApp@@$R4CE@BA@PPPPPPPM@7AE_NAAVomniCallHandle@@@Z"), 0x0),
            /* 126 */ ("?_Doraise@bad_cast@std@@MEBAXXZ", "protected: virtual void __cdecl std::bad_cast::_Doraise(void)", None, 0x60),
            /* 127 */ ("??Xstd@@YAAEAV?$complex@M@0@AEAV10@AEBV10@@Z", "class std::complex<float> & ptr64 cdecl std::operator*=(class std::complex<float> & ptr64,class std::complex<float> const & ptr64)", None, 0x1),
            /* 128 */ ("??Xstd@@YAAEAV?$complex@M@0@AEAV10@AEBV10@@Z", "class std::complex<float> & std::operator*=(class std::complex<float> &,class std::complex<float> const &)", Some("??Xstd@@YAAEAV?$complex@M@0@AEAV10@AEBV10@@Z"), 0x2),
            /* 129 */ ("??$run@XVTask_Render_Preview@@@QtConcurrent@@YA?AV?$QFuture@X@@PEAVTask_Render_Preview@@P82@EAAXXZ@Z", "class QFuture<void> __cdecl QtConcurrent::run<void,class Task_Render_Preview>(class Task_Render_Preview * __ptr64,void (__cdecl Task_Render_Preview::*)(void) __ptr64)", Some("??$run@XVTask_Render_Preview@@@QtConcurrent@@YA?AV?$QFuture@X@@PEAVTask_Render_Preview@@P82@EAAXXZ@Z"), 0x0),
            /* 130 */ ("??_E?$TStrArray@$$BY0BAA@D$0BA@@@UAEPAXI@Z", "public: virtual void * __thiscall TStrArray<char [256],16>::`vector deleting destructor'(unsigned int)", None, 0x0),
            /* 131 */ ("??_R0?AVCC@DD@@@8", "class DD::CC `RTTI Type Descriptor'", None, 0x0),
            /* 132 */ ("??$meth@FD@DD@CC@@QAE_NK@Z", "public: bool __thiscall CC::DD::meth<short,char>(unsigned long)", None, 0x0),
            /* 133 */ ("?func@@YAXPIFAH@Z", "void __cdecl func(int __unaligned * __restrict)", None, 0x0),
            /* 135 */ ("?x@@3PAY02HA", "int (* x)[3]", None, 0x0),
            /* 136 */ ("?Qux@Bar@@0PAPAP6AHPAV1@AAH1PAH@ZA", "private: static int (__cdecl** * Bar::Qux)(class Bar *,int &,int &,int *)", None, 0x0),
            /* 137 */ ("?x@@3PAW4myenum@@A", "enum myenum * x", None, 0x0),
            /* 138 */ ("?pfunc@@3PAY0E@P6AXF@ZA", "void (__cdecl*(* pfunc)[4])(short)", None, 0x0),
            /* 139 */ ("??$?0AEAVzzz@BB4@AA@@AEAV012@$0A@@?$pair@Vzzz@BB4@AA@@V123@@std@@QEAA@AEAVzzz@BB4@AA@@0@Z", "public: __cdecl std::pair<class AA::BB4::zzz,class AA::BB4::zzz>::pair<class AA::BB4::zzz,class AA::BB4::zzz><class AA::BB4::zzz & __ptr64,class AA::BB4::zzz & __ptr64,0>(class AA::BB4::zzz & __ptr64,class AA::BB4::zzz & __ptr64) __ptr64", None, 0x0),
            /* 140 */ ("??$?BH@?$foo@N@@QEAAHXZ", "public: __cdecl foo<double>::operator<int> int(void) __ptr64", None, 0x0),
            /* 141 */ ("??Bcastop@@QAEHXZ", "public: __thiscall castop::operator int(void)", None, 0x0),
            /* 142 */ ("??Bcastop@@QAE?BHXZ", "public: __thiscall castop::operator int const (void)", None, 0x0),
            /* 143 */ ("?pfield@@3PTAA@@DT1@", "char const volatile AA::* const volatile pfield", None, 0x0),
            /* 144 */ ("?ptititi1@@3PEQtititi@@IEQ1@", "unsigned int tititi::* __ptr64 __ptr64 ptititi1", None, 0x0),
            /* 145 */ ("?ptititi2@@3PERtititi@@IER1@", "unsigned int const tititi::* __ptr64 const __ptr64 ptititi2", None, 0x0),
            /* 146 */ ("?ptititi3@@3PEStititi@@IES1@", "unsigned int volatile tititi::* __ptr64 volatile __ptr64 ptititi3", None, 0x0),
            /* 147 */ ("?ptititi4@@3PETtititi@@IET1@", "unsigned int const volatile tititi::* __ptr64 const volatile __ptr64 ptititi4", None, 0x0),
            /* 148 */ ("?ptititi4v@@3RETtititi@@IET1@", "unsigned int const volatile tititi::* __ptr64 const volatile __ptr64 ptititi4v", None, 0x0),
            /* 149 */ ("?meth@AAA@@QFCEXXZ", "public: void __thiscall AAA::meth(void)volatile __unaligned ", None, 0x0),
            /* 150 */ ("?RegisterModuleUninitializer@<CrtImplementationDetails>@@YAXP$AAVEventHandler@System@@@Z", "void __cdecl <CrtImplementationDetails>::RegisterModuleUninitializer(class System::EventHandler ^)", None, 0x0),
            /* 151 */ ("?RegisterModuleUninitializer@<CrtImplementationDetails>@@YAXBE$AAVEventHandler@System@@@Z", "void __cdecl <CrtImplementationDetails>::RegisterModuleUninitializer(class System::EventHandler % __ptr64 volatile)", None, 0x0),
            /* 152 */ ("??$forward@AEAUFFIValue@?1??call@FFIFunctionBinder@@CAHPEAUlua_State@@@Z@@std@@YAAEAUFFIValue@?1??call@FFIFunctionBinder@@CAHPEAUxlua_State@@@Z@AEAU1?1??23@CAH0@Z@@Z", "struct `private: static int __cdecl FFIFunctionBinder::call(struct xlua_State * __ptr64)'::`2'::FFIValue & __ptr64 __cdecl std::forward<struct `private: static int __cdecl FFIFunctionBinder::call(struct lua_State * __ptr64)'::`2'::FFIValue & __ptr64>(struct `private: static int __cdecl FFIFunctionBinder::call(struct xlua_State * __ptr64)'::`2'::FFIValue & __ptr64)", None, 0x0),
            /* 153 */ ("?$AAA@XX", "AAA<void,void>", None, 0x0),
            /* 154 */ ("?$AAA@", "AAA<>", None, 0x0),
    ];

    #[test]
    fn wine_test_demangle() {
        let mut failures = Vec::new();
        for (i, &(inp, out, _broken, flags)) in DEMANGLE.iter().enumerate() {
            let got = und(inp, flags);
            if got != out {
                failures.push(format!(
                    "#{i} {inp:?} flags {flags:#x}\n  got  {got:?}\n  want {out:?}"
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} failed:\n{}",
            failures.len(),
            DEMANGLE.len(),
            failures.join("\n")
        );
    }

    // provenance: wine-port dlls/msvcrt/tests/cpp.c test_demangle_datatype (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/tests/cpp.c test_demangle_datatype, flags 0x2800
    // (UNDNAME_NO_ARGUMENTS | UNDNAME_32_BIT_DECODE). (mangled, result, test_in_wine).
    #[rustfmt::skip]
    const DATATYPE: &[(&str, &str, bool)] = &[
            ("BlaBla", " ?? ::Bla", false),
            ("ABVVec4@ref2@dice@@", "class dice::ref2::Vec4 const &", true),
            ("?AV?$CDB_GEN_BIG_ENUM_FLAG@W4CDB_WYSIWYG_BITS_ENUM@@$0H@@@", "class CDB_GEN_BIG_ENUM_FLAG<enum CDB_WYSIWYG_BITS_ENUM,7>", true),
            ("?AV?$CDB_GEN_BIG_ENUM_FLAG@W4CDB_WYSIWYG_BITS_ENUM@@$0HO@@@", "class CDB_GEN_BIG_ENUM_FLAG<enum CDB_WYSIWYG_BITS_ENUM,126>", true),
            ("?AV?$CDB_GEN_BIG_ENUM_FLAG@W4CDB_WYSIWYG_BITS_ENUM@@$0HOA@@@", "class CDB_GEN_BIG_ENUM_FLAG<enum CDB_WYSIWYG_BITS_ENUM,2016>", true),
            ("?AV?$CDB_GEN_BIG_ENUM_FLAG@W4CDB_WYSIWYG_BITS_ENUM@@$0HOAA@@@", "class CDB_GEN_BIG_ENUM_FLAG<enum CDB_WYSIWYG_BITS_ENUM,32256>", true),
            ("?AV?$CDB_GEN_BIG_ENUM_FLAG@W4CDB_WYSIWYG_BITS_ENUM@@$01@@@", "?AV?$CDB_GEN_BIG_ENUM_FLAG@W4CDB_WYSIWYG_BITS_ENUM@@$01@@@", false),
            ("P8test@@AACXZ", "signed char (__cdecl test::*)(void)", true),
            ("P8test@@BACXZ", "signed char (__cdecl test::*)(void)const ", true),
    ];

    #[test]
    fn wine_test_demangle_datatype() {
        let mut failures = Vec::new();
        for &(m, want, in_wine) in DATATYPE {
            let got = und(m, 0x2800);
            if in_wine && got != want {
                failures.push(format!("{m:?}: got {got:?} want {want:?}"));
            }
            // todo_wine_if(!test_in_wine): Wine fails these, i.e. differs from native.
            if !in_wine && got == want {
                failures.push(format!(
                    "{m:?}: todo_wine entry unexpectedly matches native {want:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    // provenance: wine-port dlls/ucrtbase/tests/cpp.c test___unDName (LGPL-2.1-or-later)
    // Wine: dlls/ucrtbase/tests/cpp.c test___unDName (ucrtbase build, _UCRT defined).
    #[rustfmt::skip]
    const UCRT: &[(&str, &str, Option<&str>, u32)] = &[
            /* 0 */ ("??4QDnsDomainNameRecord@@QAEAAV0@$$QAV0@@Z", "public: class QDnsDomainNameRecord & __thiscall QDnsDomainNameRecord::operator=(class QDnsDomainNameRecord &&)", None, 0x0),
            /* 1 */ ("??4QDnsDomainNameRecord@@QAEAAV0@$$QEAV0@@Z", "public: class QDnsDomainNameRecord & __thiscall QDnsDomainNameRecord::operator=(class QDnsDomainNameRecord && __ptr64)", None, 0x0),
            /* 2 */ ("??__K_l@@YA?AUCC@@I@Z", "struct CC __cdecl operator \"\" _l(unsigned int)", Some("??__K_l@@YA?AUCC@@I@Z"), 0x0),
            /* 3 */ ("?meth@Q@@QEGBA?AV1@XZ", "public: class Q __cdecl Q::meth(void)const __ptr64& ", Some("public: ?? :: ?? ::XZ::V1"), 0x0),
            /* 4 */ ("?meth@Q@@QEHAA?AV1@XZ", "public: class Q __cdecl Q::meth(void) __ptr64&& ", Some("public: ?? :: ?? ::XZ::V1"), 0x0),
            /* 5 */ ("?meth@Q@@QEGBA?AV1@XZ", "public: class Q Q::meth(void)const & ", Some("public: ?? :: ?? ::XZ::V1"), 0x2),
            /* 6 */ ("?meth@Q@@QEHAA?AV1@XZ", "public: class Q Q::meth(void)&& ", Some("public: ?? :: ?? ::XZ::V1"), 0x2),
            /* 7 */ ("?AU?$my_iter@H$0A@$$V@@", "struct my_iter<int,0>", None, 0x2000),
            /* 8 */ ("??$foo@J_W$$T@bar@@YAJQB_W$$THQAUgod@@@Z", "long __cdecl bar::foo<long,wchar_t,std::nullptr_t>(wchar_t const * const,std::nullptr_t,int,struct god * const)", None, 0x0),
            /* 9 */ ("?AU?$DeprecatedRAIIContextManager@UEnablePythonDispatcher@?A0x1272d024@@$$V@impl@torch@@", "struct torch::impl::DeprecatedRAIIContextManager<struct `anonymous namespace'::EnablePythonDispatcher>", None, 0x2000),
    ];

    #[test]
    fn wine_ucrtbase_test_undname() {
        let mut failures = Vec::new();
        for (i, &(inp, out, _broken, flags)) in UCRT.iter().enumerate() {
            let got =
                String::from_utf8_lossy(&undname_ucrt(inp.as_bytes(), flags).unwrap_or_default())
                    .into_owned();
            if got != out {
                failures.push(format!(
                    "#{i} {inp:?} flags {flags:#x}\n  got  {got:?}\n  want {out:?}"
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} failed:\n{}",
            failures.len(),
            UCRT.len(),
            failures.join("\n")
        );
    }

    // provenance: wine-port dlls/msvcrt/tests/cpp.c test_type_info (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/tests/cpp.c test_type_info: type_info::name of ".?AVtest1@@" is
    // "class test1". Wine's type_info_name (dlls/msvcrt/cpp.c) calls __unDName on mangled+1
    // with UNDNAME_NO_ARGUMENTS | UNDNAME_32_BIT_DECODE and trims trailing blanks.
    #[test]
    fn wine_test_type_info_name() {
        let mangled = ".?AVtest1@@";
        let got = und(
            mangled.strip_prefix('.').unwrap_or(mangled),
            UNDNAME_NO_ARGUMENTS | UNDNAME_32_BIT_DECODE,
        );
        assert_eq!(got.trim_end_matches(' '), "class test1");
    }

    // Wine: __unDNameEx returns the mangled input when demangling fails.
    #[test]
    fn failure_returns_mangled_input() {
        assert_eq!(und("not-mangled", 0), "not-mangled");
        assert_eq!(und("", 0), "");
        // C string: stops at the first NUL.
        assert_eq!(undname(b"abc\0def", 0), Some(b"abc".to_vec()));
    }

    // Deliberate differences (module doc): the mangled input comes back, even from inside a
    // context Wine would otherwise accept a partial result from.
    #[test]
    fn deliberate_differences_return_input() {
        let mut deep = b"?x@@3".to_vec();
        deep.extend(std::iter::repeat_n(b"PA".iter().copied(), 1000).flatten());
        deep.extend_from_slice(b"HA");
        let mut deep_tmpl = b"?$f@".to_vec();
        deep_tmpl.extend(std::iter::repeat_n(b"PA".iter().copied(), 1000).flatten());
        deep_tmpl.extend_from_slice(b"H@");
        let cases: Vec<Vec<u8>> = vec![
            b"?f@@YAXPAY?0H@Z".to_vec(),     // negative array dimension count
            b"?x@@3PAYPPPPPPPP@HA".to_vec(), // huge dimension count (atoi -> negative)
            b"?x@@3PAYBAAAA@HA".to_vec(),    // 65536 dimensions > MAX_ARRAY_DIMS
            b"?x@@3?6AXXZA".to_vec(),        // ct->left++ on NULL
            b"?x@?Aabc".to_vec(),            // `?A` scan reaches the end
            b"??_R9x@@3HA".to_vec(),         // unknown RTTI code: NULL function_name
            deep,
            deep_tmpl,
        ];
        for c in &cases {
            for flags in [0, 0x2800] {
                assert_eq!(
                    undname(c, flags).as_deref(),
                    Some(c.as_slice()),
                    "{:?} flags {flags:#x}",
                    String::from_utf8_lossy(c)
                );
            }
        }
    }

    // Panic audit: malformed input must never panic or overflow the stack.
    #[test]
    fn malformed_input_never_panics() {
        let mut inputs: Vec<Vec<u8>> = Vec::new();
        for &(inp, _, _, _) in DEMANGLE.iter().chain(UCRT.iter()) {
            let b = inp.as_bytes();
            for cut in 0..=b.len() {
                inputs.push(b.get(..cut).unwrap_or(&[]).to_vec());
            }
        }
        inputs.push(b"?x@@3PAY0?0HA".to_vec());
        inputs.push(b"?x@@3PAYPPPPPPPP@HA".to_vec());
        inputs.push(b"?x@@3?6AXXZA".to_vec());
        inputs.push(b"??_R9x@@".to_vec());
        inputs.push(b"?x@?Aabc".to_vec());
        let mut deep = b"?x@@3".to_vec();
        deep.extend(std::iter::repeat_n(b"PA".iter().copied(), 5000).flatten());
        deep.extend_from_slice(b"HA");
        inputs.push(deep);
        let mut deep2 = b"?x@@3".to_vec();
        deep2.extend(std::iter::repeat_n(b"V??$".iter().copied(), 3000).flatten());
        inputs.push(deep2);
        for inp in &inputs {
            for flags in [0, 0x2800, 0x1000, 0x2, 0x1] {
                let _ = undname(inp, flags);
                let _ = undname_ucrt(inp, flags);
            }
        }
    }
}
