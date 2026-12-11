//===- undname.rs: msvcrt's C++ name undecorator (__unDName) -----------------===//
//
// Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
// See https://llvm.org/LICENSE.txt for license information.
// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//
//===----------------------------------------------------------------------===//
// provenance-file: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp MicrosoftDemangleNodes.cpp
//
// The parser is a Rust port of LLVM's Microsoft demangler: llvm/lib/Demangle/MicrosoftDemangle.cpp,
// llvm/lib/Demangle/MicrosoftDemangleNodes.cpp, llvm/include/llvm/Demangle/MicrosoftDemangle.h and
// MicrosoftDemangleNodes.h, LLVM 19.1.7 (the copy vendored in FreeBSD's contrib/llvm-project).
// It keeps LLVM's structure; nodes live in an arena (a Vec indexed by id) instead of LLVM's bump
// allocator, every failure is an Option (malformed input never panics), and recursion is bounded.
// The printer is written for this file: msvcrt's output format, as Wine 12's msvcrt prints it.

//! msvcrt's `__unDName`/`__unDNameEx` C++ name undecorator.
//!
//! [`undname`] is `__unDNameEx(NULL, mangled, 0, malloc, free, NULL, flags)`'s result without its
//! NUL. Expected values are Wine 12's msvcrt (deusex-web's tools/wineprobe/msvcrt_undname.c,
//! recorded into probes/msvcrt_undname.wine.txt; undname_tests.rs checks every line).
//!
//! # Deliberate differences from LLVM's MicrosoftDemangle
//!
//! The printer is msvcrt's, not LLVM's (MicrosoftDemangleNodes.cpp's output functions aren't
//! ported):
//! - lists (function parameters, template arguments, RTTI descriptor numbers, `{...}` template
//!   member pointers) are separated by `,` with no space;
//! - a template argument list ending in `>` closes with ` >`;
//! - pointers and references print with a space before them and before their qualifiers:
//!   `int * const`, `char const * &`, `int * __restrict`; `__unaligned` goes before the `*`;
//! - function and array pointers: `void (__cdecl*)(int)`, `int (__thiscall C::*)(int)`,
//!   `int (*)[10]`; their own cv-qualifiers follow the `*` with no space (`(__thiscall C::*const)`);
//!   a function returning one has no space before its calling convention:
//!   `int (__cdecl*__cdecl f(int))(char)`;
//! - a variable's name always follows its type after a space: `int * x`, `int (* x)[16]`;
//! - member-function qualifiers follow the `)` with no space and each is followed by one:
//!   `f(int)const `, `f(void)const volatile `; `__ptr64` ends the list (`(void) __ptr64`);
//! - 64-bit pointers print `__ptr64` (`class C * __ptr64`); UNDNAME_32_BIT_DECODE doesn't drop it;
//! - a pointer variable's storage qualifiers qualify the pointer (`int const * const x`), where
//!   LLVM moves them to the pointee;
//! - an array as a template argument is `int [3]`;
//! - special member names: `` `scalar deleting destructor' ``, `` `vector deleting destructor' ``,
//!   `` `default constructor closure' ``, `` `copy constructor closure' ``, `` `vbase destructor' ``,
//!   `` `vector constructor iterator' `` and so on (constructor/destructor spelled out), and
//!   `` `typeof' `` for `?_A`;
//! - string literals (`??_C@_...`) print `` `string' ``, their contents not decoded;
//! - thunks: `[thunk]:public: virtual ... ` with no space after the colon, the adjustor followed by
//!   a space (`` `adjustor{8}' (unsigned int) ``), vtordisp offsets as unsigned 32-bit numbers;
//!   vcall thunks print `` [thunk]: __thiscall B::`vcall'{4,{flat}}' }' `` (msvcrt's text);
//! - conversion operators print no return type, and a pointer target type is followed by a space
//!   (`operator char const * (void)`);
//! - `` `RTTI Type Descriptor' `` follows its type after a space, no `::`;
//! - template integer arguments print as 32-bit numbers;
//! - the literal operator prints `operator "" _km`;
//! - names in a local scope render the enclosing function with the caller's flags;
//! - the UNDNAME_* flags (LLVM has its own, different ones) are msvcrt's, as observed under
//!   Wine 12:
//!   - NO_LEADING_UNDERSCORES (0x0001) drops the leading `__` of calling conventions and
//!     `__ptr64`;
//!   - NO_MS_KEYWORDS (0x0002) drops calling conventions, `__ptr64`, `__restrict` and
//!     `__unaligned`;
//!   - NO_FUNCTION_RETURNS (0x0004) drops a function's return type;
//!   - NO_ALLOCATION_LANGUAGE (0x0010) drops calling conventions;
//!   - NO_MS_THISTYPE and NO_CV_THISTYPE (0x0020, 0x0040) drop all of a member function's
//!     qualifiers;
//!   - NO_ACCESS_SPECIFIERS (0x0080) drops `public:` and the like, and `[thunk]:` with them;
//!   - NO_MEMBER_TYPE (0x0200) drops `static` and `virtual`;
//!   - NAME_ONLY (0x1000) prints the qualified name alone, without tag keywords in it (but a thunk
//!     keeps its adjustor, and an RTTI type descriptor its type);
//!   - NO_ARGUMENTS (0x2000) parses the whole input as a type (what type_info::name passes) and
//!     prints it alone; a top-level pointer's cv-qualifiers are dropped;
//!   - the others (0x0008, 0x0100, 0x0400, 0x0800, 0x4000, 0x8000) change nothing.
//!
//! The parser rejects what msvcrt doesn't undecorate (the name is then returned as it is):
//! - `.`-prefixed type descriptor names, and MD5 names (`??@`);
//! - local static guards (`?_B`, `?__J`), dynamic initializers and atexit destructors (`?__E`,
//!   `?__F`), `?_P`/`?_Q`, and every `?__x` operator but the literal operator (`?__K`);
//! - a calling convention msvcrt doesn't name (`Q` vectorcall, clang's `S`/`W`, an unknown
//!   letter, or none at the end of a vcall thunk) where it would print;
//! - ref-qualified member functions (`G`/`H`), `$$J0` extern "C" functions, custom types (`?x@`);
//! - arrays other than a pointer's pointee or a `$$B` template argument;
//! - template arguments that are symbols (`$1?..`, `$H`, `$I`, `$J`, `$E`), `$S`, `$M` (auto),
//!   `$$Y` (alias);
//! - an `?_R1` base class descriptor without its closing `8`, and a variable whose storage
//!   qualifier is a member one (`Q`..`T`) when its type isn't a pointer.
//!
//! The parser also accepts what msvcrt accepts and LLVM doesn't: `?$name@args@` alone (the template
//! name prints), and a function whose return type is `@` but isn't a constructor or destructor
//! (`void`).
//!
//! Known differences from Wine's output, allowlisted in undname_tests.rs: names whose odd parse
//! msvcrt doesn't fail but prints something partial (`?$TSS0@...` prints `TSS0`; template
//! arguments `$$Z`, `$$$V`; `$M`; a corrupted operator; a lambda type descriptor), and `??_R`, on
//! which Wine's msvcrt aborts.

use std::cell::Cell;
use std::fmt::Write as _;

/// Drop the leading underscores of Microsoft keywords (`__cdecl` and so on).
pub const UNDNAME_NO_LEADING_UNDERSCORES: u32 = 0x0001;
/// No Microsoft keywords (calling conventions, `__ptr64`, ...).
pub const UNDNAME_NO_MS_KEYWORDS: u32 = 0x0002;
/// No return type on the primary declaration.
pub const UNDNAME_NO_FUNCTION_RETURNS: u32 = 0x0004;
/// No calling convention.
pub const UNDNAME_NO_ALLOCATION_LANGUAGE: u32 = 0x0010;
/// No `this` qualifiers from Microsoft keywords.
pub const UNDNAME_NO_MS_THISTYPE: u32 = 0x0020;
/// No cv-qualifiers on `this`.
pub const UNDNAME_NO_CV_THISTYPE: u32 = 0x0040;
/// No qualifiers on `this` at all.
pub const UNDNAME_NO_THISTYPE: u32 = UNDNAME_NO_MS_THISTYPE | UNDNAME_NO_CV_THISTYPE;
/// No `public:`/`protected:`/`private:`.
pub const UNDNAME_NO_ACCESS_SPECIFIERS: u32 = 0x0080;
/// No `static`/`virtual` on members.
pub const UNDNAME_NO_MEMBER_TYPE: u32 = 0x0200;
/// Decode 32-bit names (no effect in msvcrt: `__ptr64` still prints).
#[allow(dead_code)] // msvcrt's flag, kept with the others; nothing here acts on it
pub const UNDNAME_32_BIT_DECODE: u32 = 0x0800;
/// The name alone.
pub const UNDNAME_NAME_ONLY: u32 = 0x1000;
/// The input is a type (as in a type descriptor's name), printed alone.
pub const UNDNAME_NO_ARGUMENTS: u32 = 0x2000;
/// No `class`/`struct`/`union`/`enum` keywords.
pub const UNDNAME_NO_COMPLEX_TYPE: u32 = 0x8000;

/// The deepest nesting of types, scopes and nested symbols the parser follows.
const MAX_DEPTH: u32 = 64;
/// The deepest nesting the printer follows (backreferences can nest deeper than the parser).
const MAX_PRINT_DEPTH: u32 = 512;
/// The longest output this produces; longer is a failure.
const MAX_OUTPUT: usize = 1 << 16;

/// `__unDNameEx(NULL, mangled, 0, malloc, free, NULL, flags)` without the NUL: the undecorated
/// name, or `mangled` itself when it doesn't undecorate. msvcrt returns NULL only when its
/// allocator fails, so this is always `Some`.
pub fn undname(mangled: &[u8], flags: u32) -> Option<Vec<u8>> {
    let flags = flags & 0xffff;
    Some(demangle(mangled, flags).unwrap_or_else(|| mangled.to_vec()))
}

fn demangle(mangled: &[u8], flags: u32) -> Option<Vec<u8>> {
    let mut d = Demangler::new(mangled);
    if flags & UNDNAME_NO_ARGUMENTS != 0 {
        let ty = d.demangle_type(Qmm::Result)?;
        if let Some(n) = d.node_mut(ty) {
            if matches!(n.k, K::Pointer { .. }) {
                n.quals &= !(Q_CONST | Q_VOLATILE);
            }
        }
        let p = Printer::new(&d, flags);
        let t = p.ty(ty);
        return p.finish(t.map(|t| t.standalone()));
    }
    let sym = d.parse()?;
    let p = Printer::new(&d, flags);
    let s = p.symbol(sym);
    p.finish(s)
}

type Id = usize;

const Q_NONE: u8 = 0;
const Q_CONST: u8 = 1 << 0;
const Q_VOLATILE: u8 = 1 << 1;
const Q_UNALIGNED: u8 = 1 << 4;
const Q_RESTRICT: u8 = 1 << 5;
const Q_POINTER64: u8 = 1 << 6;

const FC_PUBLIC: u16 = 1 << 0;
const FC_PROTECTED: u16 = 1 << 1;
const FC_PRIVATE: u16 = 1 << 2;
const FC_GLOBAL: u16 = 1 << 3;
const FC_STATIC: u16 = 1 << 4;
const FC_VIRTUAL: u16 = 1 << 5;
const FC_FAR: u16 = 1 << 6;
const FC_EXTERN_C: u16 = 1 << 7;
const FC_NO_PARAMETER_LIST: u16 = 1 << 8;
const FC_VIRTUAL_THIS_ADJUST: u16 = 1 << 9;
const FC_VIRTUAL_THIS_ADJUST_EX: u16 = 1 << 10;
const FC_STATIC_THIS_ADJUST: u16 = 1 << 11;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Prim {
    Void,
    Bool,
    Char,
    Schar,
    Uchar,
    Char8,
    Char16,
    Char32,
    Short,
    Ushort,
    Int,
    Uint,
    Long,
    Ulong,
    Int64,
    Uint64,
    Wchar,
    Float,
    Double,
    Ldouble,
    Nullptr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Affinity {
    Pointer,
    Reference,
    RValueReference,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallConv {
    Cdecl,
    Pascal,
    Thiscall,
    Stdcall,
    Fastcall,
    Clrcall,
    Eabi,
    /// Vectorcall, or a missing one (a truncated vcall thunk): msvcrt undecorates the name only
    /// when the calling convention doesn't print.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StorageClass {
    None,
    PrivateStatic,
    ProtectedStatic,
    PublicStatic,
    Global,
    FunctionLocalStatic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagKind {
    Class,
    Struct,
    Union,
    Enum,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ifk {
    None,
    New,
    Delete,
    Assign,
    RightShift,
    LeftShift,
    LogicalNot,
    Equals,
    NotEquals,
    ArraySubscript,
    Pointer,
    Dereference,
    Increment,
    Decrement,
    Minus,
    Plus,
    BitwiseAnd,
    MemberPointer,
    Divide,
    Modulus,
    LessThan,
    LessThanEqual,
    GreaterThan,
    GreaterThanEqual,
    Comma,
    Parens,
    BitwiseNot,
    BitwiseXor,
    BitwiseOr,
    LogicalAnd,
    LogicalOr,
    TimesEqual,
    PlusEqual,
    MinusEqual,
    DivEqual,
    ModEqual,
    RshEqual,
    LshEqual,
    BitwiseAndEqual,
    BitwiseOrEqual,
    BitwiseXorEqual,
    VbaseDtor,
    VecDelDtor,
    DefaultCtorClosure,
    ScalarDelDtor,
    VecCtorIter,
    VecDtorIter,
    VecVbaseCtorIter,
    VdispMap,
    EHVecCtorIter,
    EHVecDtorIter,
    EHVecVbaseCtorIter,
    CopyCtorClosure,
    LocalVftableCtorClosure,
    ArrayNew,
    ArrayDelete,
    Typeof,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SpecialIntrinsicKind {
    None,
    Unsupported,
    Vftable,
    Vbtable,
    VcallThunk,
    StringLiteralSymbol,
    RttiTypeDescriptor,
    RttiBaseClassDescriptor,
    RttiBaseClassArray,
    RttiClassHierarchyDescriptor,
    RttiCompleteObjLocator,
    LocalVftable,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CodeGroup {
    Basic,
    Under,
    DoubleUnder,
}

#[derive(Clone, Copy, Default, Debug)]
struct ThisAdjust {
    static_offset: u32,
    vbptr_offset: i32,
    vboffset_offset: i32,
    vtordisp_offset: i32,
}

/// FunctionSignatureNode; a ThunkSignatureNode when `thunk` is set.
#[derive(Clone, Debug)]
struct Sig {
    cc: CallConv,
    fc: u16,
    ret: Option<Id>,
    /// The return type was `@` (a constructor's or destructor's).
    at_ret: bool,
    variadic: bool,
    params: Option<Vec<Id>>,
    thunk: Option<ThisAdjust>,
}

impl Default for Sig {
    fn default() -> Self {
        Sig {
            cc: CallConv::Cdecl,
            fc: FC_GLOBAL,
            ret: None,
            at_ret: false,
            variadic: false,
            params: None,
            thunk: None,
        }
    }
}

#[derive(Clone, Debug)]
enum Ident {
    Named(Vec<u8>),
    VcallThunk(u64),
    Intrinsic(Ifk),
    LiteralOperator(Vec<u8>),
    ConversionOperator {
        target: Option<Id>,
    },
    Structor {
        class: Option<Id>,
        is_destructor: bool,
    },
    RttiBaseClassDescriptor {
        nv_offset: u32,
        vbptr_offset: i32,
        vbtable_offset: u32,
        flags: u32,
    },
    /// A name in a function's local scope: `` `<scope>'::`<number>' ``.
    LocalScope {
        scope: Id,
        number: u64,
    },
}

#[derive(Clone, Debug)]
enum Sym {
    SpecialTable {
        target: Option<Id>,
        quals: u8,
    },
    StringLiteral,
    Variable {
        sc: StorageClass,
        ty: Option<Id>,
        /// A pointer variable's own storage qualifiers.
        storage: u8,
        /// Printed with its type even under UNDNAME_NAME_ONLY (an RTTI type descriptor).
        always_typed: bool,
    },
    Function {
        sig: Id,
    },
    /// `?$name@args@` alone.
    TemplateName,
}

#[derive(Clone, Debug)]
enum K {
    Primitive(Prim),
    Signature(Sig),
    Pointer {
        affinity: Affinity,
        class_parent: Option<Id>,
        pointee: Id,
    },
    Tag {
        tag: TagKind,
        name: Id,
    },
    Array {
        dims: Vec<u64>,
        elem: Id,
    },
    QualifiedName(Vec<Id>),
    TemplateParameterReference {
        offsets: Vec<i64>,
    },
    IntegerLiteral {
        value: u64,
        negative: bool,
    },
    Identifier {
        tparams: Option<Vec<Id>>,
        id: Ident,
    },
    Symbol {
        name: Option<Id>,
        sym: Sym,
    },
}

#[derive(Clone, Debug)]
struct Node {
    quals: u8,
    k: K,
}

#[derive(Default)]
struct Backrefs {
    function_params: Vec<Id>,
    /// The name back-reference table: each name's text (for the duplicate check) and its node.
    names: Vec<(Vec<u8>, Id)>,
}

const BACKREF_MAX: usize = 10;

struct Demangler<'a> {
    rest: &'a [u8],
    nodes: Vec<Node>,
    backrefs: Backrefs,
    depth: u32,
}

fn is_digit(c: Option<u8>) -> bool {
    matches!(c, Some(b'0'..=b'9'))
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp isMemberPointer
fn is_member_pointer(s: &[u8]) -> Option<bool> {
    let (&f, mut s) = s.split_first()?;
    match f {
        b'$' | b'A' => return Some(false),
        b'P' | b'Q' | b'R' | b'S' => {}
        _ => return None,
    }
    if is_digit(s.first().copied()) {
        return match s.first() {
            Some(b'6') => Some(false),
            Some(b'8') => Some(true),
            _ => None,
        };
    }
    for q in [b'E', b'I', b'F'] {
        if let Some(r) = s.strip_prefix(&[q]) {
            s = r;
        }
    }
    match s.first()? {
        b'A' | b'B' | b'C' | b'D' => Some(false),
        b'Q' | b'R' | b'S' | b'T' => Some(true),
        _ => None,
    }
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp startsWithLocalScopePattern
fn starts_with_local_scope_pattern(s: &[u8]) -> bool {
    let Some(s) = s.strip_prefix(b"?") else {
        return false;
    };
    let Some(end) = s.iter().position(|&c| c == b'?') else {
        return false;
    };
    let Some(cand) = s.get(..end) else {
        return false;
    };
    match cand {
        [] => false,
        [c] => *c == b'@' || c.is_ascii_digit(),
        [first, mid @ .., b'@'] => {
            (b'B'..=b'P').contains(first) && mid.iter().all(|c| (b'A'..=b'P').contains(c))
        }
        _ => false,
    }
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp isTagType
fn is_tag_type(s: &[u8]) -> bool {
    matches!(s.first(), Some(b'T' | b'U' | b'V' | b'W'))
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp isPointerType
fn is_pointer_type(s: &[u8]) -> bool {
    s.starts_with(b"$$Q") || matches!(s.first(), Some(b'A' | b'P' | b'Q' | b'R' | b'S'))
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp isFunctionType
fn is_function_type(s: &[u8]) -> bool {
    s.starts_with(b"$$A8@@") || s.starts_with(b"$$A6")
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp translateIntrinsicFunctionCode
fn translate_intrinsic(ch: u8, group: CodeGroup) -> Option<Ifk> {
    use Ifk::*;
    const BASIC: [Ifk; 36] = [
        None,
        None,
        New,
        Delete,
        Assign,
        RightShift,
        LeftShift,
        LogicalNot,
        Equals,
        NotEquals,
        ArraySubscript,
        None,
        Pointer,
        Dereference,
        Increment,
        Decrement,
        Minus,
        Plus,
        BitwiseAnd,
        MemberPointer,
        Divide,
        Modulus,
        LessThan,
        LessThanEqual,
        GreaterThan,
        GreaterThanEqual,
        Comma,
        Parens,
        BitwiseNot,
        BitwiseXor,
        BitwiseOr,
        LogicalAnd,
        LogicalOr,
        TimesEqual,
        PlusEqual,
        MinusEqual,
    ];
    // msvcrt: ?_A is `typeof'.
    const UNDER: [Ifk; 36] = [
        DivEqual,
        ModEqual,
        RshEqual,
        LshEqual,
        BitwiseAndEqual,
        BitwiseOrEqual,
        BitwiseXorEqual,
        None,
        None,
        None,
        Typeof,
        None,
        None,
        VbaseDtor,
        VecDelDtor,
        DefaultCtorClosure,
        ScalarDelDtor,
        VecCtorIter,
        VecDtorIter,
        VecVbaseCtorIter,
        VdispMap,
        EHVecCtorIter,
        EHVecDtorIter,
        EHVecVbaseCtorIter,
        CopyCtorClosure,
        None,
        None,
        None,
        None,
        LocalVftableCtorClosure,
        ArrayNew,
        ArrayDelete,
        None,
        None,
        None,
        None,
    ];
    let index = match ch {
        b'0'..=b'9' => usize::from(ch.wrapping_sub(b'0')),
        b'A'..=b'Z' => usize::from(ch.wrapping_sub(b'A')).wrapping_add(10),
        _ => return Option::None,
    };
    let op = match group {
        CodeGroup::Basic => *BASIC.get(index)?,
        CodeGroup::Under => *UNDER.get(index)?,
        // msvcrt: none of the ?__x operators but ?__K (the literal operator).
        CodeGroup::DoubleUnder => None,
    };
    if op == None {
        return Option::None;
    }
    Some(op)
}

impl<'a> Demangler<'a> {
    fn new(input: &'a [u8]) -> Self {
        Demangler {
            rest: input,
            nodes: Vec::new(),
            backrefs: Backrefs::default(),
            depth: 0,
        }
    }

    // ---- cursor helpers ----

    fn front(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    fn pop(&mut self) -> Option<u8> {
        let (&c, r) = self.rest.split_first()?;
        self.rest = r;
        Some(c)
    }

    fn consume(&mut self, c: u8) -> bool {
        if let Some(r) = self.rest.strip_prefix(&[c]) {
            self.rest = r;
            true
        } else {
            false
        }
    }

    fn consume_str(&mut self, p: &[u8]) -> bool {
        if let Some(r) = self.rest.strip_prefix(p) {
            self.rest = r;
            true
        } else {
            false
        }
    }

    fn starts(&self, p: &[u8]) -> bool {
        self.rest.starts_with(p)
    }

    fn enter(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth = self.depth.saturating_add(1);
        Some(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    // ---- arena ----

    fn alloc(&mut self, k: K) -> Id {
        self.nodes.push(Node { quals: Q_NONE, k });
        self.nodes.len().wrapping_sub(1)
    }

    fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.get(id)
    }

    fn node_mut(&mut self, id: Id) -> Option<&mut Node> {
        self.nodes.get_mut(id)
    }

    fn add_quals(&mut self, id: Id, q: u8) -> Option<()> {
        let n = self.node_mut(id)?;
        n.quals |= q;
        Some(())
    }

    fn named(&mut self, name: &[u8]) -> Id {
        self.ident(Ident::Named(name.to_vec()))
    }

    fn ident(&mut self, id: Ident) -> Id {
        self.alloc(K::Identifier { tparams: None, id })
    }

    fn ident_of(&self, id: Id) -> Option<&Ident> {
        match &self.node(id)?.k {
            K::Identifier { id, .. } => Some(id),
            _ => None,
        }
    }

    fn ident_mut(&mut self, id: Id) -> Option<&mut Ident> {
        match &mut self.node_mut(id)?.k {
            K::Identifier { id, .. } => Some(id),
            _ => None,
        }
    }

    fn symbol(&mut self, name: Option<Id>, sym: Sym) -> Id {
        self.alloc(K::Symbol { name, sym })
    }

    fn variable(&mut self, name: Option<Id>, ty: Option<Id>) -> Id {
        self.symbol(
            name,
            Sym::Variable {
                sc: StorageClass::None,
                ty,
                storage: Q_NONE,
                always_typed: false,
            },
        )
    }

    fn sig(&self, id: Id) -> Option<&Sig> {
        match &self.node(id)?.k {
            K::Signature(s) => Some(s),
            _ => None,
        }
    }

    fn sig_mut(&mut self, id: Id) -> Option<&mut Sig> {
        match &mut self.node_mut(id)?.k {
            K::Signature(s) => Some(s),
            _ => None,
        }
    }

    /// The last component of a qualified name.
    fn unqualified(&self, qn: Id) -> Option<Id> {
        match &self.node(qn)?.k {
            K::QualifiedName(c) => c.last().copied(),
            _ => None,
        }
    }

    fn set_symbol_name(&mut self, sym: Id, qn: Id) -> Option<()> {
        match &mut self.node_mut(sym)?.k {
            K::Symbol { name, .. } => {
                *name = Some(qn);
                Some(())
            }
            _ => None,
        }
    }

    // ---- parser ----

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp consumeSpecialIntrinsicKind
    fn consume_special_intrinsic_kind(&mut self) -> SpecialIntrinsicKind {
        use SpecialIntrinsicKind as S;
        // msvcrt: ?_A (typeof) is an operator name; local static guards, dynamic initializers and
        // atexit destructors and ?_P don't undecorate.
        const TABLE: [(&[u8], SpecialIntrinsicKind); 15] = [
            (b"?_7", S::Vftable),
            (b"?_8", S::Vbtable),
            (b"?_9", S::VcallThunk),
            (b"?_B", S::Unsupported),
            (b"?_C", S::StringLiteralSymbol),
            (b"?_P", S::Unsupported),
            (b"?_R0", S::RttiTypeDescriptor),
            (b"?_R1", S::RttiBaseClassDescriptor),
            (b"?_R2", S::RttiBaseClassArray),
            (b"?_R3", S::RttiClassHierarchyDescriptor),
            (b"?_R4", S::RttiCompleteObjLocator),
            (b"?_S", S::LocalVftable),
            (b"?__E", S::Unsupported),
            (b"?__F", S::Unsupported),
            (b"?__J", S::Unsupported),
        ];
        for (p, k) in TABLE {
            if self.consume_str(p) {
                return k;
            }
        }
        S::None
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demanglePointerCVQualifiers
    fn demangle_pointer_cv_qualifiers(&mut self) -> Option<(u8, Affinity)> {
        if self.consume_str(b"$$Q") {
            return Some((Q_NONE, Affinity::RValueReference));
        }
        Some(match self.pop()? {
            b'A' => (Q_NONE, Affinity::Reference),
            b'P' => (Q_NONE, Affinity::Pointer),
            b'Q' => (Q_CONST, Affinity::Pointer),
            b'R' => (Q_VOLATILE, Affinity::Pointer),
            b'S' => (Q_CONST | Q_VOLATILE, Affinity::Pointer),
            _ => return None,
        })
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleSpecialTableSymbolNode
    fn demangle_special_table_symbol_node(&mut self, k: SpecialIntrinsicKind) -> Option<Id> {
        let name: &[u8] = match k {
            SpecialIntrinsicKind::Vftable => b"`vftable'",
            SpecialIntrinsicKind::Vbtable => b"`vbtable'",
            SpecialIntrinsicKind::LocalVftable => b"`local vftable'",
            SpecialIntrinsicKind::RttiCompleteObjLocator => b"`RTTI Complete Object Locator'",
            _ => return None,
        };
        let ni = self.named(name);
        let qn = self.demangle_name_scope_chain(ni)?;
        let front = self.pop()?;
        if front != b'6' && front != b'7' {
            return None;
        }
        let (quals, _) = self.demangle_qualifiers()?;
        let target = if self.consume(b'@') {
            None
        } else {
            Some(self.demangle_fully_qualified_type_name()?)
        };
        Some(self.symbol(Some(qn), Sym::SpecialTable { target, quals }))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp synthesizeQualifiedName
    fn synthesize_qualified_name(&mut self, ident: Id) -> Id {
        self.alloc(K::QualifiedName(vec![ident]))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleUntypedVariable
    fn demangle_untyped_variable(&mut self, name: &[u8]) -> Option<Id> {
        let ni = self.named(name);
        let qn = self.demangle_name_scope_chain(ni)?;
        let vsn = self.variable(Some(qn), None);
        if self.consume(b'8') {
            Some(vsn)
        } else {
            None
        }
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleRttiBaseClassDescriptorNode
    fn demangle_rtti_base_class_descriptor_node(&mut self) -> Option<Id> {
        let nv_offset = self.demangle_unsigned()? as u32;
        let vbptr_offset = self.demangle_signed()? as i32;
        let vbtable_offset = self.demangle_unsigned()? as u32;
        let flags = self.demangle_unsigned()? as u32;
        let rbcdn = self.ident(Ident::RttiBaseClassDescriptor {
            nv_offset,
            vbptr_offset,
            vbtable_offset,
            flags,
        });
        let qn = self.demangle_name_scope_chain(rbcdn)?;
        let vsn = self.variable(Some(qn), None);
        // msvcrt: the closing 8 is required.
        if !self.consume(b'8') {
            return None;
        }
        Some(vsn)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleSpecialIntrinsic
    /// `Ok(None)`: not a special intrinsic; `Err(())`: a malformed one.
    fn demangle_special_intrinsic(&mut self) -> Result<Option<Id>, ()> {
        use SpecialIntrinsicKind as S;
        let sik = self.consume_special_intrinsic_kind();
        let r = match sik {
            S::None => return Ok(None),
            S::Unsupported => None,
            S::StringLiteralSymbol => self.demangle_string_literal(),
            S::Vftable | S::Vbtable | S::LocalVftable | S::RttiCompleteObjLocator => {
                self.demangle_special_table_symbol_node(sik)
            }
            S::VcallThunk => self.demangle_vcall_thunk_node(),
            S::RttiTypeDescriptor => (|| {
                let t = self.demangle_type(Qmm::Result)?;
                if !self.consume_str(b"@8") {
                    return None;
                }
                let ni = self.named(b"`RTTI Type Descriptor'");
                let qn = self.synthesize_qualified_name(ni);
                Some(self.symbol(
                    Some(qn),
                    Sym::Variable {
                        sc: StorageClass::None,
                        ty: Some(t),
                        storage: Q_NONE,
                        always_typed: true,
                    },
                ))
            })(),
            S::RttiBaseClassArray => self.demangle_untyped_variable(b"`RTTI Base Class Array'"),
            S::RttiClassHierarchyDescriptor => {
                self.demangle_untyped_variable(b"`RTTI Class Hierarchy Descriptor'")
            }
            S::RttiBaseClassDescriptor => self.demangle_rtti_base_class_descriptor_node(),
        };
        r.map(Some).ok_or(())
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFunctionIdentifierCode
    fn demangle_function_identifier_code(&mut self) -> Option<Id> {
        if !self.consume(b'?') || self.rest.is_empty() {
            return None;
        }
        if self.consume_str(b"__") {
            return self.demangle_function_identifier_code_group(CodeGroup::DoubleUnder);
        }
        if self.consume(b'_') {
            return self.demangle_function_identifier_code_group(CodeGroup::Under);
        }
        self.demangle_function_identifier_code_group(CodeGroup::Basic)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFunctionIdentifierCode
    fn demangle_function_identifier_code_group(&mut self, group: CodeGroup) -> Option<Id> {
        let ch = self.pop()?;
        match (group, ch) {
            (CodeGroup::Basic, b'0' | b'1') => Some(self.ident(Ident::Structor {
                class: None,
                is_destructor: ch == b'1',
            })),
            (CodeGroup::Basic, b'B') => {
                Some(self.ident(Ident::ConversionOperator { target: None }))
            }
            (CodeGroup::DoubleUnder, b'K') => {
                let name = self.demangle_simple_string(false)?;
                Some(self.ident(Ident::LiteralOperator(name)))
            }
            _ => {
                let op = translate_intrinsic(ch, group)?;
                Some(self.ident(Ident::Intrinsic(op)))
            }
        }
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleEncodedSymbol
    fn demangle_encoded_symbol(&mut self, name: Id) -> Option<Id> {
        if let b'0'..=b'4' = self.front()? {
            let sc = self.demangle_variable_storage_class()?;
            return self.demangle_variable_encoding(sc);
        }
        let fsn = self.demangle_function_encoding()?;
        let uqn = self.unqualified(name)?;
        let sig = match &self.node(fsn)?.k {
            K::Symbol {
                sym: Sym::Function { sig },
                ..
            } => *sig,
            _ => return None,
        };
        let is_structor = matches!(self.ident_of(uqn), Some(Ident::Structor { .. }));
        // msvcrt: a `@` return type is void but on a constructor or destructor.
        if !is_structor && self.sig(sig).is_some_and(|s| s.at_ret) {
            let void = self.alloc(K::Primitive(Prim::Void));
            self.sig_mut(sig)?.ret = Some(void);
        }
        let ret = self.sig(sig).and_then(|s| s.ret);
        if let Some(Ident::ConversionOperator { target }) = self.ident_mut(uqn) {
            *target = ret;
        }
        Some(fsn)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleDeclarator
    fn demangle_declarator(&mut self) -> Option<Id> {
        let qn = self.demangle_fully_qualified_symbol_name()?;
        let symbol = self.demangle_encoded_symbol(qn)?;
        self.set_symbol_name(symbol, qn)?;
        let uqn = self.unqualified(qn)?;
        if let Some(Ident::ConversionOperator { target }) = self.ident_of(uqn) {
            target.as_ref()?;
        }
        Some(symbol)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp Demangler::parse
    fn parse(&mut self) -> Option<Id> {
        self.enter()?;
        let r = self.parse_inner();
        self.leave();
        r
    }

    fn parse_inner(&mut self) -> Option<Id> {
        // msvcrt: no `.` type descriptor names and no MD5 names (`??@`); `?$name@args@` alone is
        // the template's name.
        if self.starts(b"?$") {
            let start = self.rest;
            let ident = match self.demangle_template_instantiation_name(NBB_NONE) {
                Some(i) => i,
                None => {
                    // msvcrt: when the arguments don't parse, the template's name alone.
                    self.rest = start.get(2..)?;
                    self.backrefs = Backrefs::default();
                    self.demangle_simple_name(false)?
                }
            };
            let qn = self.synthesize_qualified_name(ident);
            return Some(self.symbol(Some(qn), Sym::TemplateName));
        }
        if !self.consume(b'?') || self.starts(b"?@") {
            return None;
        }
        match self.demangle_special_intrinsic() {
            Ok(Some(si)) => return Some(si),
            Ok(None) => {}
            Err(()) => return None,
        }
        self.demangle_declarator()
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleVariableEncoding
    fn demangle_variable_encoding(&mut self, sc: StorageClass) -> Option<Id> {
        let ty = self.demangle_type(Qmm::Drop)?;
        let class_parent = match &self.node(ty)?.k {
            K::Pointer { class_parent, .. } => Some(class_parent.is_some()),
            _ => None,
        };
        let mut storage = Q_NONE;
        match class_parent {
            Some(has_class_parent) => {
                // msvcrt: the storage qualifiers qualify the pointer variable itself.
                storage = self.demangle_pointer_ext_qualifiers();
                let (cv, _) = self.demangle_qualifiers()?;
                storage |= cv;
                if has_class_parent {
                    self.demangle_fully_qualified_type_name()?;
                }
            }
            None => {
                let (q, is_member) = self.demangle_qualifiers()?;
                // msvcrt: no member qualifiers on a variable that isn't a pointer.
                if is_member {
                    return None;
                }
                self.node_mut(ty)?.quals = q;
            }
        }
        Some(self.symbol(
            None,
            Sym::Variable {
                sc,
                ty: Some(ty),
                storage,
                always_typed: false,
            },
        ))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleNumber
    fn demangle_number(&mut self) -> Option<(u64, bool)> {
        let negative = self.consume(b'?');
        if let Some(c @ b'0'..=b'9') = self.front() {
            self.pop();
            return Some((u64::from(c.wrapping_sub(b'0')).wrapping_add(1), negative));
        }
        let mut ret: u64 = 0;
        for (i, &c) in self.rest.iter().enumerate() {
            if c == b'@' {
                self.rest = self.rest.get(i.checked_add(1)?..)?;
                return Some((ret, negative));
            }
            if (b'A'..=b'P').contains(&c) {
                ret = ret.wrapping_shl(4) | u64::from(c.wrapping_sub(b'A'));
                continue;
            }
            break;
        }
        None
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleUnsigned
    fn demangle_unsigned(&mut self) -> Option<u64> {
        let (n, negative) = self.demangle_number()?;
        if negative {
            return None;
        }
        Some(n)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleSigned
    fn demangle_signed(&mut self) -> Option<i64> {
        let (n, negative) = self.demangle_number()?;
        let i = i64::try_from(n).ok()?;
        Some(if negative { i.wrapping_neg() } else { i })
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp memorizeString
    fn memorize_name(&mut self, key: Vec<u8>, node: Id) {
        if self.backrefs.names.len() >= BACKREF_MAX {
            return;
        }
        if self.backrefs.names.iter().any(|(k, _)| *k == key) {
            return;
        }
        self.backrefs.names.push((key, node));
    }

    fn memorize_string(&mut self, s: &[u8]) {
        if self.backrefs.names.len() >= BACKREF_MAX {
            return;
        }
        let n = self.named(s);
        self.memorize_name(s.to_vec(), n);
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleBackRefName
    fn demangle_back_ref_name(&mut self) -> Option<Id> {
        let c = self.front()?;
        let i = usize::from(c.wrapping_sub(b'0'));
        let id = self.backrefs.names.get(i)?.1;
        self.pop();
        Some(id)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp memorizeIdentifier
    fn memorize_identifier(&mut self, ident: Id) -> Option<()> {
        // The text is only the duplicate check's key; the node itself is what a back-reference
        // prints, with the caller's flags.
        let key = {
            let p = Printer::new(self, 0);
            let s = p.ident(ident);
            p.finish(s)?
        };
        self.memorize_name(key, ident);
        Some(())
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleTemplateInstantiationName
    fn demangle_template_instantiation_name(&mut self, nbb: u8) -> Option<Id> {
        if !self.consume_str(b"?$") {
            return None;
        }
        self.enter()?;
        let outer = std::mem::take(&mut self.backrefs);
        let r = (|| {
            let ident = self.demangle_unqualified_symbol_name(NBB_SIMPLE)?;
            let tparams = self.demangle_template_parameter_list()?;
            if let K::Identifier { tparams: t, .. } = &mut self.node_mut(ident)?.k {
                *t = Some(tparams);
            }
            Some(ident)
        })();
        self.backrefs = outer;
        self.leave();
        let ident = r?;
        if nbb & NBB_TEMPLATE != 0 {
            if matches!(
                self.ident_of(ident),
                Some(Ident::ConversionOperator { .. } | Ident::Structor { .. })
            ) {
                return None;
            }
            self.memorize_identifier(ident)?;
        }
        Some(ident)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleSimpleName
    fn demangle_simple_name(&mut self, memorize: bool) -> Option<Id> {
        let s = self.demangle_simple_string(memorize)?;
        Some(self.named(&s))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleVcallThunkNode
    fn demangle_vcall_thunk_node(&mut self) -> Option<Id> {
        let vtin = self.ident(Ident::VcallThunk(0));
        let qn = self.demangle_name_scope_chain(vtin)?;
        if !self.consume_str(b"$B") {
            return None;
        }
        let offset = self.demangle_unsigned()?;
        if let Some(Ident::VcallThunk(o)) = self.ident_mut(vtin) {
            *o = offset;
        }
        if !self.consume(b'A') {
            return None;
        }
        // msvcrt: a missing calling convention fails only where it would print.
        let cc = if self.rest.is_empty() {
            CallConv::Unknown
        } else {
            self.demangle_calling_convention()?
        };
        let sig = self.alloc(K::Signature(Sig {
            cc,
            fc: FC_NO_PARAMETER_LIST,
            thunk: Some(ThisAdjust::default()),
            ..Sig::default()
        }));
        Some(self.symbol(Some(qn), Sym::Function { sig }))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleStringLiteral
    fn demangle_string_literal(&mut self) -> Option<Id> {
        if !self.consume_str(b"@_") {
            return None;
        }
        if !matches!(self.pop()?, b'0' | b'1') {
            return None;
        }
        let (_, negative) = self.demangle_number()?;
        if negative {
            return None;
        }
        let crc_end = self.rest.iter().position(|&c| c == b'@')?;
        self.rest = self.rest.get(crc_end.checked_add(1)?..)?;
        // msvcrt: the contents aren't decoded (the literal prints `string'); they end at the
        // next '@', if there are any.
        if !self.rest.is_empty() {
            let end = self.rest.iter().position(|&c| c == b'@')?;
            self.rest = self.rest.get(end.checked_add(1)?..)?;
        }
        Some(self.symbol(None, Sym::StringLiteral))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleSimpleString
    fn demangle_simple_string(&mut self, memorize: bool) -> Option<Vec<u8>> {
        let i = self.rest.iter().position(|&c| c == b'@')?;
        if i == 0 {
            return None;
        }
        let s = self.rest.get(..i)?.to_vec();
        // msvcrt: only identifier characters (and the <>- of compiler-made names like
        // `<lambda_0>`).
        if !s.iter().all(|&c| {
            c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'<' | b'>' | b'-') || c >= 0x80
        }) {
            return None;
        }
        self.rest = self.rest.get(i.checked_add(1)?..)?;
        if memorize {
            self.memorize_string(&s);
        }
        Some(s)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleAnonymousNamespaceName
    fn demangle_anonymous_namespace_name(&mut self) -> Option<Id> {
        if !self.consume_str(b"?A") {
            return None;
        }
        let node = self.named(b"`anonymous namespace'");
        let end = self.rest.iter().position(|&c| c == b'@')?;
        let key = self.rest.get(..end)?.to_vec();
        self.memorize_string(&key);
        self.rest = self.rest.get(end.checked_add(1)?..)?;
        Some(node)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleLocallyScopedNamePiece
    fn demangle_locally_scoped_name_piece(&mut self) -> Option<Id> {
        self.consume(b'?');
        let (number, _) = self.demangle_number()?;
        self.consume(b'?');
        let scope = self.parse()?;
        // msvcrt: the enclosing function prints with the caller's flags, when the name prints.
        Some(self.ident(Ident::LocalScope { scope, number }))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFullyQualifiedTypeName
    fn demangle_fully_qualified_type_name(&mut self) -> Option<Id> {
        let ident = self.demangle_unqualified_type_name(true)?;
        self.demangle_name_scope_chain(ident)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFullyQualifiedSymbolName
    fn demangle_fully_qualified_symbol_name(&mut self) -> Option<Id> {
        let ident = self.demangle_unqualified_symbol_name(NBB_SIMPLE)?;
        let qn = self.demangle_name_scope_chain(ident)?;
        if matches!(self.ident_of(ident), Some(Ident::Structor { .. })) {
            let class = match &self.node(qn)?.k {
                K::QualifiedName(c) if c.len() >= 2 => *c.get(c.len().wrapping_sub(2))?,
                _ => return None,
            };
            if let Some(Ident::Structor { class: c, .. }) = self.ident_mut(ident) {
                *c = Some(class);
            }
        }
        Some(qn)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleUnqualifiedTypeName
    fn demangle_unqualified_type_name(&mut self, memorize: bool) -> Option<Id> {
        if is_digit(self.front()) {
            return self.demangle_back_ref_name();
        }
        if self.starts(b"?$") {
            return self.demangle_template_instantiation_name(NBB_TEMPLATE);
        }
        self.demangle_simple_name(memorize)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleUnqualifiedSymbolName
    fn demangle_unqualified_symbol_name(&mut self, nbb: u8) -> Option<Id> {
        if is_digit(self.front()) {
            return self.demangle_back_ref_name();
        }
        if self.starts(b"?$") {
            return self.demangle_template_instantiation_name(nbb);
        }
        if self.starts(b"?") {
            return self.demangle_function_identifier_code();
        }
        self.demangle_simple_name(nbb & NBB_SIMPLE != 0)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleNameScopePiece
    fn demangle_name_scope_piece(&mut self) -> Option<Id> {
        if is_digit(self.front()) {
            return self.demangle_back_ref_name();
        }
        if self.starts(b"?$") {
            return self.demangle_template_instantiation_name(NBB_TEMPLATE);
        }
        if self.starts(b"?A") {
            return self.demangle_anonymous_namespace_name();
        }
        if starts_with_local_scope_pattern(self.rest) {
            return self.demangle_locally_scoped_name_piece();
        }
        self.demangle_simple_name(true)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleNameScopeChain
    fn demangle_name_scope_chain(&mut self, unqualified: Id) -> Option<Id> {
        let mut parts = vec![unqualified];
        while !self.consume(b'@') {
            if self.rest.is_empty() {
                return None;
            }
            let elem = self.demangle_name_scope_piece()?;
            parts.push(elem);
        }
        parts.reverse();
        Some(self.alloc(K::QualifiedName(parts)))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFunctionClass
    fn demangle_function_class(&mut self) -> Option<u16> {
        Some(match self.pop()? {
            b'9' => FC_EXTERN_C | FC_NO_PARAMETER_LIST,
            b'A' => FC_PRIVATE,
            b'B' => FC_PRIVATE | FC_FAR,
            b'C' => FC_PRIVATE | FC_STATIC,
            b'D' => FC_PRIVATE | FC_STATIC | FC_FAR,
            b'E' => FC_PRIVATE | FC_VIRTUAL,
            b'F' => FC_PRIVATE | FC_VIRTUAL | FC_FAR,
            // Private adjustor thunks are virtual too (issue 0911: Microsoft's msvcrt 6.00 and
            // msvcr71 7.10 print "[thunk]:private: virtual"; LLVM leaves FC_VIRTUAL out).
            b'G' => FC_PRIVATE | FC_VIRTUAL | FC_STATIC_THIS_ADJUST,
            b'H' => FC_PRIVATE | FC_VIRTUAL | FC_STATIC_THIS_ADJUST | FC_FAR,
            b'I' => FC_PROTECTED,
            b'J' => FC_PROTECTED | FC_FAR,
            b'K' => FC_PROTECTED | FC_STATIC,
            b'L' => FC_PROTECTED | FC_STATIC | FC_FAR,
            b'M' => FC_PROTECTED | FC_VIRTUAL,
            b'N' => FC_PROTECTED | FC_VIRTUAL | FC_FAR,
            b'O' => FC_PROTECTED | FC_VIRTUAL | FC_STATIC_THIS_ADJUST,
            b'P' => FC_PROTECTED | FC_VIRTUAL | FC_STATIC_THIS_ADJUST | FC_FAR,
            b'Q' => FC_PUBLIC,
            b'R' => FC_PUBLIC | FC_FAR,
            b'S' => FC_PUBLIC | FC_STATIC,
            b'T' => FC_PUBLIC | FC_STATIC | FC_FAR,
            b'U' => FC_PUBLIC | FC_VIRTUAL,
            b'V' => FC_PUBLIC | FC_VIRTUAL | FC_FAR,
            b'W' => FC_PUBLIC | FC_VIRTUAL | FC_STATIC_THIS_ADJUST,
            b'X' => FC_PUBLIC | FC_VIRTUAL | FC_STATIC_THIS_ADJUST | FC_FAR,
            b'Y' => FC_GLOBAL,
            b'Z' => FC_GLOBAL | FC_FAR,
            b'$' => {
                let mut vflag = FC_VIRTUAL_THIS_ADJUST;
                if self.consume(b'R') {
                    vflag |= FC_VIRTUAL_THIS_ADJUST_EX;
                }
                match self.pop()? {
                    b'0' => FC_PRIVATE | FC_VIRTUAL | vflag,
                    b'1' => FC_PRIVATE | FC_VIRTUAL | vflag | FC_FAR,
                    b'2' => FC_PROTECTED | FC_VIRTUAL | vflag,
                    b'3' => FC_PROTECTED | FC_VIRTUAL | vflag | FC_FAR,
                    b'4' => FC_PUBLIC | FC_VIRTUAL | vflag,
                    b'5' => FC_PUBLIC | FC_VIRTUAL | vflag | FC_FAR,
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleCallingConvention
    fn demangle_calling_convention(&mut self) -> Option<CallConv> {
        // msvcrt: vectorcall (Q), clang's swift conventions (S, W) and unknown letters
        // undecorate only where the calling convention doesn't print.
        Some(match self.pop()? {
            b'A' | b'B' => CallConv::Cdecl,
            b'C' | b'D' => CallConv::Pascal,
            b'E' | b'F' => CallConv::Thiscall,
            b'G' | b'H' => CallConv::Stdcall,
            b'I' | b'J' => CallConv::Fastcall,
            b'M' | b'N' => CallConv::Clrcall,
            b'O' | b'P' => CallConv::Eabi,
            _ => CallConv::Unknown,
        })
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleVariableStorageClass
    fn demangle_variable_storage_class(&mut self) -> Option<StorageClass> {
        Some(match self.pop()? {
            b'0' => StorageClass::PrivateStatic,
            b'1' => StorageClass::ProtectedStatic,
            b'2' => StorageClass::PublicStatic,
            b'3' => StorageClass::Global,
            b'4' => StorageClass::FunctionLocalStatic,
            _ => return None,
        })
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleQualifiers
    fn demangle_qualifiers(&mut self) -> Option<(u8, bool)> {
        Some(match self.pop()? {
            b'Q' => (Q_NONE, true),
            b'R' => (Q_CONST, true),
            b'S' => (Q_VOLATILE, true),
            b'T' => (Q_CONST | Q_VOLATILE, true),
            b'A' => (Q_NONE, false),
            b'B' => (Q_CONST, false),
            b'C' => (Q_VOLATILE, false),
            b'D' => (Q_CONST | Q_VOLATILE, false),
            _ => return None,
        })
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleType
    fn demangle_type(&mut self, qmm: Qmm) -> Option<Id> {
        self.demangle_type_ex(qmm, false)
    }

    /// `allow_array`: msvcrt takes an array only as a pointer's pointee or a `$$B` argument.
    fn demangle_type_ex(&mut self, qmm: Qmm, allow_array: bool) -> Option<Id> {
        self.enter()?;
        let r = self.demangle_type_inner(qmm, allow_array);
        self.leave();
        r
    }

    fn demangle_type_inner(&mut self, qmm: Qmm, allow_array: bool) -> Option<Id> {
        let mut quals = Q_NONE;
        match qmm {
            Qmm::Mangle => quals = self.demangle_qualifiers()?.0,
            Qmm::Result => {
                if self.consume(b'?') {
                    quals = self.demangle_qualifiers()?.0;
                }
            }
            Qmm::Drop => {}
        }
        if self.rest.is_empty() {
            return None;
        }
        let ty = if is_tag_type(self.rest) {
            self.demangle_class_type()?
        } else if is_pointer_type(self.rest) {
            if is_member_pointer(self.rest)? {
                self.demangle_member_pointer_type()?
            } else {
                self.demangle_pointer_type()?
            }
        } else if self.starts(b"Y") {
            if !allow_array {
                return None;
            }
            self.demangle_array_type()?
        } else if is_function_type(self.rest) {
            if self.consume_str(b"$$A8@@") {
                self.demangle_function_type(true)?
            } else {
                self.consume_str(b"$$A6");
                self.demangle_function_type(false)?
            }
        } else if self.starts(b"?") {
            // msvcrt: no custom types.
            return None;
        } else {
            self.demangle_primitive_type()?
        };
        self.add_quals(ty, quals)?;
        Some(ty)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleThrowSpecification
    fn demangle_throw_specification(&mut self) -> Option<()> {
        // msvcrt: no noexcept (`_E`).
        if self.consume(b'Z') {
            return Some(());
        }
        None
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFunctionType
    fn demangle_function_type(&mut self, has_this_quals: bool) -> Option<Id> {
        let mut sig = Sig::default();
        let mut quals = Q_NONE;
        if has_this_quals {
            quals = self.demangle_pointer_ext_qualifiers();
            // msvcrt: no ref-qualified member functions (G, H).
            if self.starts(b"G") || self.starts(b"H") {
                return None;
            }
            quals |= self.demangle_qualifiers()?.0;
        }
        sig.cc = self.demangle_calling_convention()?;
        if self.consume(b'@') {
            sig.at_ret = true;
        } else {
            sig.ret = Some(self.demangle_type(Qmm::Result)?);
        }
        let (params, variadic) = self.demangle_function_parameter_list()?;
        sig.params = params;
        sig.variadic = variadic;
        self.demangle_throw_specification()?;
        let id = self.alloc(K::Signature(sig));
        self.node_mut(id)?.quals = quals;
        Some(id)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFunctionEncoding
    fn demangle_function_encoding(&mut self) -> Option<Id> {
        // msvcrt: no $$J0 (extern "C").
        let fc = self.demangle_function_class()?;
        let mut thunk = None;
        if fc & FC_STATIC_THIS_ADJUST != 0 {
            thunk = Some(ThisAdjust {
                static_offset: self.demangle_signed()? as u32,
                ..ThisAdjust::default()
            });
        } else if fc & FC_VIRTUAL_THIS_ADJUST != 0 {
            let mut t = ThisAdjust::default();
            if fc & FC_VIRTUAL_THIS_ADJUST_EX != 0 {
                t.vbptr_offset = self.demangle_signed()? as i32;
                t.vboffset_offset = self.demangle_signed()? as i32;
            }
            t.vtordisp_offset = self.demangle_signed()? as i32;
            t.static_offset = self.demangle_signed()? as u32;
            thunk = Some(t);
        }
        let sig = if fc & FC_NO_PARAMETER_LIST != 0 {
            self.alloc(K::Signature(Sig::default()))
        } else {
            let has_this_quals = fc & (FC_GLOBAL | FC_STATIC) == 0;
            self.demangle_function_type(has_this_quals)?
        };
        let s = self.sig_mut(sig)?;
        s.thunk = thunk;
        s.fc = fc;
        Some(self.symbol(None, Sym::Function { sig }))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demanglePrimitiveType
    fn demangle_primitive_type(&mut self) -> Option<Id> {
        if self.consume_str(b"$$T") {
            return Some(self.alloc(K::Primitive(Prim::Nullptr)));
        }
        let p = match self.pop()? {
            b'X' => Prim::Void,
            b'D' => Prim::Char,
            b'C' => Prim::Schar,
            b'E' => Prim::Uchar,
            b'F' => Prim::Short,
            b'G' => Prim::Ushort,
            b'H' => Prim::Int,
            b'I' => Prim::Uint,
            b'J' => Prim::Long,
            b'K' => Prim::Ulong,
            b'M' => Prim::Float,
            b'N' => Prim::Double,
            b'O' => Prim::Ldouble,
            b'_' => match self.pop()? {
                b'N' => Prim::Bool,
                b'J' => Prim::Int64,
                b'K' => Prim::Uint64,
                b'W' => Prim::Wchar,
                b'Q' => Prim::Char8,
                b'S' => Prim::Char16,
                b'U' => Prim::Char32,
                _ => return None,
            },
            _ => return None,
        };
        Some(self.alloc(K::Primitive(p)))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleClassType
    fn demangle_class_type(&mut self) -> Option<Id> {
        let tag = match self.pop()? {
            b'T' => TagKind::Union,
            b'U' => TagKind::Struct,
            b'V' => TagKind::Class,
            b'W' => {
                if !self.consume(b'4') {
                    return None;
                }
                TagKind::Enum
            }
            _ => return None,
        };
        let name = self.demangle_fully_qualified_type_name()?;
        Some(self.alloc(K::Tag { tag, name }))
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demanglePointerType
    fn demangle_pointer_type(&mut self) -> Option<Id> {
        let (mut quals, affinity) = self.demangle_pointer_cv_qualifiers()?;
        let pointee = if self.consume(b'6') {
            self.demangle_function_type(false)?
        } else {
            quals |= self.demangle_pointer_ext_qualifiers();
            self.demangle_type_ex(Qmm::Mangle, true)?
        };
        let id = self.alloc(K::Pointer {
            affinity,
            class_parent: None,
            pointee,
        });
        self.node_mut(id)?.quals = quals;
        Some(id)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleMemberPointerType
    fn demangle_member_pointer_type(&mut self) -> Option<Id> {
        let (mut quals, affinity) = self.demangle_pointer_cv_qualifiers()?;
        quals |= self.demangle_pointer_ext_qualifiers();
        let (class_parent, pointee) = if self.consume(b'8') {
            let cp = self.demangle_fully_qualified_type_name()?;
            (cp, self.demangle_function_type(true)?)
        } else {
            let (pointee_quals, _) = self.demangle_qualifiers()?;
            let cp = self.demangle_fully_qualified_type_name()?;
            let p = self.demangle_type(Qmm::Drop)?;
            self.node_mut(p)?.quals = pointee_quals;
            (cp, p)
        };
        let id = self.alloc(K::Pointer {
            affinity,
            class_parent: Some(class_parent),
            pointee,
        });
        self.node_mut(id)?.quals = quals;
        Some(id)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demanglePointerExtQualifiers
    fn demangle_pointer_ext_qualifiers(&mut self) -> u8 {
        let mut q = Q_NONE;
        if self.consume(b'E') {
            q |= Q_POINTER64;
        }
        if self.consume(b'I') {
            q |= Q_RESTRICT;
        }
        if self.consume(b'F') {
            q |= Q_UNALIGNED;
        }
        q
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleArrayType
    fn demangle_array_type(&mut self) -> Option<Id> {
        if !self.consume(b'Y') {
            return None;
        }
        let (rank, negative) = self.demangle_number()?;
        if negative || rank == 0 {
            return None;
        }
        let mut dims = Vec::new();
        for _ in 0..rank {
            let (d, negative) = self.demangle_number()?;
            if negative {
                return None;
            }
            dims.push(d);
        }
        let mut quals = Q_NONE;
        if self.consume_str(b"$$C") {
            let (q, is_member) = self.demangle_qualifiers()?;
            if is_member {
                return None;
            }
            quals = q;
        }
        let elem = self.demangle_type(Qmm::Drop)?;
        let id = self.alloc(K::Array { dims, elem });
        self.node_mut(id)?.quals = quals;
        Some(id)
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleFunctionParameterList
    fn demangle_function_parameter_list(&mut self) -> Option<(Option<Vec<Id>>, bool)> {
        if self.consume(b'X') {
            return Some((None, false));
        }
        let mut params = Vec::new();
        while !self.starts(b"@") && !self.starts(b"Z") {
            if let Some(c @ b'0'..=b'9') = self.front() {
                let n = usize::from(c.wrapping_sub(b'0'));
                let p = *self.backrefs.function_params.get(n)?;
                self.pop();
                params.push(p);
                continue;
            }
            if self.rest.is_empty() {
                return None;
            }
            let old = self.rest.len();
            let tn = self.demangle_type(Qmm::Drop)?;
            params.push(tn);
            let consumed = old.saturating_sub(self.rest.len());
            if self.backrefs.function_params.len() < BACKREF_MAX && consumed > 1 {
                self.backrefs.function_params.push(tn);
            }
        }
        if self.consume(b'@') {
            return Some((Some(params), false));
        }
        if self.consume(b'Z') {
            return Some((Some(params), true));
        }
        None
    }

    // provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangle.cpp demangleTemplateParameterList
    fn demangle_template_parameter_list(&mut self) -> Option<Vec<Id>> {
        let mut params = Vec::new();
        while !self.starts(b"@") {
            if self.rest.is_empty() {
                return None;
            }
            // msvcrt: `$$V` (an empty pack) but not `$S`; `$$Z` and `$$$V` are skipped as LLVM
            // does (msvcrt prints something odd for them: a known difference).
            if self.consume_str(b"$$V") || self.consume_str(b"$$$V") || self.consume_str(b"$$Z") {
                continue;
            }
            // msvcrt: no `$M` (auto), `$$Y` (alias), `$S`, or symbols as arguments (`$1`, `$H`,
            // `$I`, `$J`, `$E`).
            const UNSUPPORTED: [&[u8]; 8] =
                [b"$M", b"$$Y", b"$S", b"$1", b"$H", b"$I", b"$J", b"$E"];
            if UNSUPPORTED.iter().any(|p| self.starts(p)) {
                return None;
            }
            let n = if self.consume_str(b"$$B") {
                self.demangle_type_ex(Qmm::Drop, true)?
            } else if self.consume_str(b"$$C") {
                self.demangle_type(Qmm::Mangle)?
            } else if self.starts(b"$F") || self.starts(b"$G") {
                self.consume(b'$');
                let spec = self.pop()?;
                let count = if spec == b'G' { 3 } else { 2 };
                let mut offsets = Vec::new();
                for _ in 0..count {
                    offsets.push(self.demangle_signed()?);
                }
                self.alloc(K::TemplateParameterReference { offsets })
            } else if self.consume_str(b"$0") {
                let (value, negative) = self.demangle_number()?;
                self.alloc(K::IntegerLiteral { value, negative })
            } else {
                self.demangle_type(Qmm::Drop)?
            };
            params.push(n);
        }
        self.consume(b'@');
        Some(params)
    }
}

const NBB_NONE: u8 = 0;
const NBB_TEMPLATE: u8 = 1 << 0;
const NBB_SIMPLE: u8 = 1 << 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Qmm {
    Drop,
    Mangle,
    Result,
}

// ---- printer: msvcrt's format (written for this file from Wine 12's output; not LLVM's) ----

/// A type's text around the declarator: `left` <name> `right`, as `int (*` x `)[4]`. `open`: the
/// left part ends inside the parentheses of a function or array pointer.
#[derive(Default)]
struct T {
    left: Vec<u8>,
    right: Vec<u8>,
    open: bool,
}

impl T {
    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// The type with no declarator: `int (*)[10]`, `int [3]`.
    fn standalone(self) -> Vec<u8> {
        let mut s = self.left;
        if self.right.first() == Some(&b'[') {
            s.push(b' ');
        }
        s.extend_from_slice(&self.right);
        s
    }
}

struct Printer<'d, 'a> {
    d: &'d Demangler<'a>,
    f: u32,
    depth: Cell<u32>,
    overflow: Cell<bool>,
}

impl<'d, 'a> Printer<'d, 'a> {
    fn new(d: &'d Demangler<'a>, f: u32) -> Self {
        Printer {
            d,
            f,
            depth: Cell::new(0),
            overflow: Cell::new(false),
        }
    }

    fn finish(&self, s: Option<Vec<u8>>) -> Option<Vec<u8>> {
        let s = s?;
        if self.overflow.get() || s.len() > MAX_OUTPUT {
            return None;
        }
        Some(s)
    }

    fn has(&self, flag: u32) -> bool {
        self.f & flag != 0
    }

    /// Guards one level of recursion; None past the depth or output limit.
    fn enter(&self) -> Option<DepthGuard<'_>> {
        let d = self.depth.get();
        if d >= MAX_PRINT_DEPTH || self.overflow.get() {
            self.overflow.set(true);
            return None;
        }
        self.depth.set(d.saturating_add(1));
        Some(DepthGuard(&self.depth))
    }

    fn check(&self, v: &[u8]) -> Option<()> {
        if v.len() > MAX_OUTPUT {
            self.overflow.set(true);
            return None;
        }
        Some(())
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// A Microsoft keyword, without its leading underscores under NO_LEADING_UNDERSCORES.
    fn kw(&self, s: &'static str) -> &'static str {
        if self.has(UNDNAME_NO_LEADING_UNDERSCORES) {
            s.trim_start_matches('_')
        } else {
            s
        }
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// A calling convention: `Ok(None)` when it doesn't print (NO_ALLOCATION_LANGUAGE drops only
    /// the undecorated function's own), `Err` when it would print and can't.
    fn calling_convention(&self, cc: CallConv, top: bool) -> Result<Option<&'static str>, ()> {
        let hide = if top {
            UNDNAME_NO_MS_KEYWORDS | UNDNAME_NO_ALLOCATION_LANGUAGE
        } else {
            UNDNAME_NO_MS_KEYWORDS
        };
        if self.has(hide) {
            return Ok(None);
        }
        Ok(Some(self.kw(match cc {
            CallConv::Cdecl => "__cdecl",
            CallConv::Pascal => "__pascal",
            CallConv::Thiscall => "__thiscall",
            CallConv::Stdcall => "__stdcall",
            CallConv::Fastcall => "__fastcall",
            CallConv::Clrcall => "__clrcall",
            CallConv::Eabi => "__eabi",
            CallConv::Unknown => return Err(()),
        })))
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// The extended (Microsoft keyword) qualifiers: `__ptr64`, `__restrict`.
    fn ext_words(&self, q: u8) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.has(UNDNAME_NO_MS_KEYWORDS) {
            return v;
        }
        if q & Q_POINTER64 != 0 {
            v.push(self.kw("__ptr64"));
        }
        if q & Q_RESTRICT != 0 {
            v.push(self.kw("__restrict"));
        }
        if q & Q_UNALIGNED != 0 {
            v.push(self.kw("__unaligned"));
        }
        v
    }

    fn cv_words(q: u8) -> Vec<&'static str> {
        let mut v = Vec::new();
        if q & Q_CONST != 0 {
            v.push("const");
        }
        if q & Q_VOLATILE != 0 {
            v.push("volatile");
        }
        v
    }

    /// ` const volatile __ptr64`: each qualifier after a space.
    fn flat_quals(&self, out: &mut Vec<u8>, q: u8) {
        for w in Self::cv_words(q).into_iter().chain(self.ext_words(q)) {
            out.push(b' ');
            out.extend_from_slice(w.as_bytes());
        }
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// A member function's own qualifiers after its `)`: `const `, `const volatile `, ` __ptr64`.
    fn this_quals(&self, out: &mut Vec<u8>, q: u8, top: bool) {
        if top && self.has(UNDNAME_NO_THISTYPE) {
            return;
        }
        let mut s: Vec<u8> = Vec::new();
        for w in Self::cv_words(q) {
            s.extend_from_slice(w.as_bytes());
            s.push(b' ');
        }
        for w in self.ext_words(q) {
            if s.is_empty() {
                s.push(b' ');
            }
            s.extend_from_slice(w.as_bytes());
        }
        out.extend_from_slice(&s);
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    fn ty(&self, id: Id) -> Option<T> {
        let _g = self.enter()?;
        let n = self.d.node(id)?;
        let q = n.quals;
        let mut t = T::default();
        match &n.k {
            K::Primitive(p) => {
                t.left.extend_from_slice(primitive_name(*p).as_bytes());
                self.flat_quals(&mut t.left, q & (Q_CONST | Q_VOLATILE));
            }
            K::Tag { tag, name } => {
                if !self.has(UNDNAME_NAME_ONLY | UNDNAME_NO_COMPLEX_TYPE) {
                    t.left.extend_from_slice(match tag {
                        TagKind::Class => b"class ",
                        TagKind::Struct => b"struct ",
                        TagKind::Union => b"union ",
                        TagKind::Enum => b"enum ",
                    });
                }
                t.left.extend(self.name(*name)?);
                self.flat_quals(&mut t.left, q & (Q_CONST | Q_VOLATILE));
            }
            K::Array { dims, elem } => {
                let e = self.ty(*elem)?;
                t.left = e.left;
                self.flat_quals(&mut t.left, q & (Q_CONST | Q_VOLATILE));
                self.dims(&mut t.right, dims);
                t.right.extend(e.right);
            }
            K::Signature(sig) => {
                let r = match sig.ret {
                    Some(r) => self.ty(r)?,
                    None => T::default(),
                };
                // `void __cdecl(int)`, and `void (int)` without the calling convention.
                t.left = r.left;
                t.left.push(b' ');
                if let Some(cc) = self.calling_convention(sig.cc, false).ok()? {
                    t.left.extend_from_slice(cc.as_bytes());
                }
                self.args(&mut t.right, sig)?;
                self.this_quals(&mut t.right, q, false);
                t.right.extend(r.right);
            }
            K::Pointer {
                affinity,
                class_parent,
                pointee,
            } => t = self.pointer(*affinity, *class_parent, *pointee, q)?,
            _ => return None,
        }
        self.check(&t.left)?;
        self.check(&t.right)?;
        Some(t)
    }

    fn dims(&self, out: &mut Vec<u8>, dims: &[u64]) {
        for d in dims {
            out.push(b'[');
            if *d != 0 {
                let _ = write!(Str(out), "{d}");
            }
            out.push(b']');
        }
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    fn pointer(&self, affinity: Affinity, class: Option<Id>, pointee: Id, q: u8) -> Option<T> {
        let sym: &[u8] = match affinity {
            Affinity::Pointer => b"*",
            Affinity::Reference => b"&",
            Affinity::RValueReference => b"&&",
        };
        let class = match class {
            Some(c) => {
                let mut v = self.name(c)?;
                v.extend_from_slice(b"::");
                Some(v)
            }
            None => None,
        };
        let pn = self.d.node(pointee)?;
        let mut t = T::default();
        // Inside the parentheses of a function or array pointer: `*const __ptr64`.
        let paren_quals = |out: &mut Vec<u8>| {
            for (i, w) in Self::cv_words(q).into_iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                out.extend_from_slice(w.as_bytes());
            }
            for w in self.ext_words(q) {
                out.push(b' ');
                out.extend_from_slice(w.as_bytes());
            }
        };
        match &pn.k {
            K::Signature(sig) => {
                let r = match sig.ret {
                    Some(r) => self.ty(r)?,
                    None => T::default(),
                };
                t.left = r.left;
                t.left.extend_from_slice(b" (");
                if let Some(cc) = self.calling_convention(sig.cc, false).ok()? {
                    t.left.extend_from_slice(cc.as_bytes());
                }
                if let Some(c) = class {
                    t.left.push(b' ');
                    t.left.extend(c);
                }
                t.left.extend_from_slice(sym);
                paren_quals(&mut t.left);
                t.right.push(b')');
                self.args(&mut t.right, sig)?;
                self.this_quals(&mut t.right, pn.quals, false);
                t.right.extend(r.right);
                t.open = true;
            }
            K::Array { dims, elem } => {
                let e = self.ty(*elem)?;
                t.left = e.left;
                self.flat_quals(&mut t.left, pn.quals & (Q_CONST | Q_VOLATILE));
                t.left.extend_from_slice(b" (");
                if let Some(c) = class {
                    t.left.extend(c);
                }
                t.left.extend_from_slice(sym);
                paren_quals(&mut t.left);
                t.right.push(b')');
                self.dims(&mut t.right, dims);
                t.right.extend(e.right);
                t.open = true;
            }
            _ => {
                let p = self.ty(pointee)?;
                t.left = p.left;
                if q & Q_UNALIGNED != 0 && !self.has(UNDNAME_NO_MS_KEYWORDS) {
                    t.left.push(b' ');
                    t.left.extend_from_slice(self.kw("__unaligned").as_bytes());
                }
                t.left.push(b' ');
                if let Some(c) = class {
                    t.left.extend(c);
                }
                t.left.extend_from_slice(sym);
                self.flat_quals(&mut t.left, q & !Q_UNALIGNED);
                t.right = p.right;
                t.open = p.open;
            }
        }
        Some(t)
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// `(int,char)`, `(void)`, `(int,...)`, `(...)`.
    fn args(&self, out: &mut Vec<u8>, sig: &Sig) -> Option<()> {
        out.push(b'(');
        match &sig.params {
            None => out.extend_from_slice(b"void"),
            Some(p) => {
                for (i, &id) in p.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    out.extend(self.ty(id)?.standalone());
                }
                if sig.variadic {
                    if !p.is_empty() {
                        out.push(b',');
                    }
                    out.extend_from_slice(b"...");
                }
            }
        }
        out.push(b')');
        self.check(out)
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    /// A qualified name: `ns::C::f`.
    fn name(&self, qn: Id) -> Option<Vec<u8>> {
        let _g = self.enter()?;
        let K::QualifiedName(parts) = &self.d.node(qn)?.k else {
            return None;
        };
        let mut out = Vec::new();
        for (i, &p) in parts.iter().enumerate() {
            if i > 0 {
                out.extend_from_slice(b"::");
            }
            out.extend(self.ident(p)?);
            self.check(&out)?;
        }
        Some(out)
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    fn template_args(&self, out: &mut Vec<u8>, tparams: &Option<Vec<Id>>) -> Option<()> {
        let Some(tp) = tparams else {
            return Some(());
        };
        out.push(b'<');
        for (i, &id) in tp.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            let n = self.d.node(id)?;
            match &n.k {
                K::IntegerLiteral { value, negative } => {
                    // msvcrt prints template integers as 32-bit numbers.
                    let v = *value as u32;
                    let _ = if *negative {
                        write!(Str(out), "-{v}")
                    } else {
                        write!(Str(out), "{v}")
                    };
                }
                K::TemplateParameterReference { offsets } => {
                    out.push(b'{');
                    for (j, o) in offsets.iter().enumerate() {
                        if j > 0 {
                            out.push(b',');
                        }
                        let _ = write!(Str(out), "{o}");
                    }
                    out.push(b'}');
                }
                _ => out.extend(self.ty(id)?.standalone()),
            }
        }
        if out.last() == Some(&b'>') {
            out.push(b' ');
        }
        out.push(b'>');
        self.check(out)
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    fn ident(&self, id: Id) -> Option<Vec<u8>> {
        let _g = self.enter()?;
        let K::Identifier { tparams, id } = &self.d.node(id)?.k else {
            return None;
        };
        let mut out = Vec::new();
        match id {
            Ident::Named(name) => {
                out.extend_from_slice(name);
                self.template_args(&mut out, tparams)?;
            }
            Ident::VcallThunk(offset) => {
                let _ = write!(Str(&mut out), "`vcall'{{{offset},{{flat}}}}' }}'");
            }
            Ident::Intrinsic(op) => {
                out.extend_from_slice(intrinsic_name(*op).as_bytes());
                self.template_args(&mut out, tparams)?;
            }
            Ident::LiteralOperator(name) => {
                out.extend_from_slice(b"operator \"\" ");
                out.extend_from_slice(name);
                self.template_args(&mut out, tparams)?;
            }
            Ident::ConversionOperator { target } => {
                out.extend_from_slice(b"operator");
                self.template_args(&mut out, tparams)?;
                out.push(b' ');
                if let Some(t) = target {
                    out.extend(self.ty(*t)?.standalone());
                    if matches!(out.last(), Some(b'*' | b'&')) {
                        out.push(b' ');
                    }
                }
            }
            Ident::Structor {
                class,
                is_destructor,
            } => {
                if *is_destructor {
                    out.push(b'~');
                }
                if let Some(c) = class {
                    out.extend(self.ident(*c)?);
                }
                self.template_args(&mut out, tparams)?;
            }
            Ident::RttiBaseClassDescriptor {
                nv_offset,
                vbptr_offset,
                vbtable_offset,
                flags,
            } => {
                let _ = write!(
                    Str(&mut out),
                    "`RTTI Base Class Descriptor at ({nv_offset},{vbptr_offset},{vbtable_offset},{flags})'"
                );
            }
            Ident::LocalScope { scope, number } => {
                out.push(b'`');
                out.extend(self.symbol(*scope)?);
                let _ = write!(Str(&mut out), "'::`{number}'");
            }
        }
        self.check(&out)?;
        Some(out)
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    fn symbol(&self, id: Id) -> Option<Vec<u8>> {
        let _g = self.enter()?;
        let K::Symbol { name, sym } = &self.d.node(id)?.k else {
            return None;
        };
        if let (Sym::Function { sig }, Some(qn)) = (sym, name) {
            let mut out = Vec::new();
            self.function(&mut out, *qn, *sig)?;
            self.check(&out)?;
            return Some(out);
        }
        let name = match name {
            Some(n) => Some(self.name(*n)?),
            None => None,
        };
        let name_only = self.has(UNDNAME_NAME_ONLY);
        let mut out = Vec::new();
        match sym {
            Sym::StringLiteral => out.extend_from_slice(b"`string'"),
            Sym::TemplateName => out.extend(name?),
            Sym::SpecialTable { target, quals } => {
                if !name_only {
                    for w in Self::cv_words(*quals) {
                        out.extend_from_slice(w.as_bytes());
                        out.push(b' ');
                    }
                }
                out.extend(name?);
                if let (Some(t), false) = (target, name_only) {
                    out.extend_from_slice(b"{for `");
                    out.extend(self.name(*t)?);
                    out.extend_from_slice(b"'}");
                }
            }
            Sym::Variable {
                sc,
                ty,
                storage,
                always_typed,
            } => {
                if name_only && !always_typed {
                    return name;
                }
                let access: Option<&[u8]> = match sc {
                    StorageClass::PrivateStatic => Some(b"private: "),
                    StorageClass::ProtectedStatic => Some(b"protected: "),
                    StorageClass::PublicStatic => Some(b"public: "),
                    _ => None,
                };
                if let Some(a) = access {
                    if !self.has(UNDNAME_NO_ACCESS_SPECIFIERS) {
                        out.extend_from_slice(a);
                    }
                    if !self.has(UNDNAME_NO_MEMBER_TYPE) {
                        out.extend_from_slice(b"static ");
                    }
                }
                match ty {
                    Some(ty) => {
                        let mut t = self.ty(*ty)?;
                        self.flat_quals(&mut t.left, *storage);
                        out.extend(t.left);
                        out.push(b' ');
                        out.extend(name?);
                        out.extend(t.right);
                    }
                    None => out.extend(name?),
                }
            }
            Sym::Function { .. } => return None,
        }
        self.check(&out)?;
        Some(out)
    }

    // provenance: clean (msvcrt's format, observed under Wine 12)
    fn function(&self, out: &mut Vec<u8>, qn: Id, sig_id: Id) -> Option<()> {
        let name = self.name(qn)?;
        let sn = self.d.node(sig_id)?;
        let K::Signature(sig) = &sn.k else {
            return None;
        };
        let show_access = !self.has(UNDNAME_NO_ACCESS_SPECIFIERS);
        let conversion = self
            .d
            .unqualified(qn)
            .and_then(|u| self.d.ident_of(u))
            .is_some_and(|i| matches!(i, Ident::ConversionOperator { .. }));
        let mut adjustor = Vec::new();
        if let Some(t) = sig.thunk {
            if sig.fc & FC_STATIC_THIS_ADJUST != 0 {
                let _ = write!(Str(&mut adjustor), "`adjustor{{{}}}' ", t.static_offset);
            } else if sig.fc & FC_VIRTUAL_THIS_ADJUST_EX != 0 {
                let _ = write!(
                    Str(&mut adjustor),
                    "`vtordispex{{{},{},{},{}}}' ",
                    t.vbptr_offset as u32,
                    t.vboffset_offset as u32,
                    t.vtordisp_offset as u32,
                    t.static_offset
                );
            } else if sig.fc & FC_VIRTUAL_THIS_ADJUST != 0 {
                let _ = write!(
                    Str(&mut adjustor),
                    "`vtordisp{{{},{}}}' ",
                    t.vtordisp_offset as u32,
                    t.static_offset
                );
            }
        }
        if self.has(UNDNAME_NAME_ONLY) {
            out.extend(name);
            out.extend(adjustor);
            return Some(());
        }
        let cc = self.calling_convention(sig.cc, true).ok()?;
        // A vcall thunk: `[thunk]: __thiscall B::`vcall'{4,{flat}}' }'`.
        if sig.fc & FC_NO_PARAMETER_LIST != 0 && sig.thunk.is_some() {
            if show_access {
                out.extend_from_slice(b"[thunk]: ");
            }
            if let Some(cc) = cc {
                out.extend_from_slice(cc.as_bytes());
                out.push(b' ');
            }
            out.extend(name);
            return Some(());
        }
        if show_access {
            if sig.thunk.is_some() {
                out.extend_from_slice(b"[thunk]:");
            }
            if sig.fc & FC_PUBLIC != 0 {
                out.extend_from_slice(b"public: ");
            }
            if sig.fc & FC_PROTECTED != 0 {
                out.extend_from_slice(b"protected: ");
            }
            if sig.fc & FC_PRIVATE != 0 {
                out.extend_from_slice(b"private: ");
            }
        }
        if !self.has(UNDNAME_NO_MEMBER_TYPE) {
            if sig.fc & FC_GLOBAL == 0 && sig.fc & FC_STATIC != 0 {
                out.extend_from_slice(b"static ");
            }
            if sig.fc & FC_VIRTUAL != 0 {
                out.extend_from_slice(b"virtual ");
            }
            if sig.fc & FC_EXTERN_C != 0 {
                out.extend_from_slice(b"extern \"C\" ");
            }
        }
        // A conversion operator's return type is its name's.
        let rt = match sig.ret {
            Some(r) if !self.has(UNDNAME_NO_FUNCTION_RETURNS) && !conversion => Some(self.ty(r)?),
            _ => None,
        };
        let mut need_space = false;
        let mut right = Vec::new();
        if let Some(rt) = rt {
            need_space = !rt.open;
            out.extend(rt.left);
            right = rt.right;
        }
        if let Some(cc) = cc {
            if need_space {
                out.push(b' ');
            }
            out.extend_from_slice(cc.as_bytes());
            need_space = true;
        }
        if need_space {
            out.push(b' ');
        }
        out.extend(name);
        out.extend(adjustor);
        if sig.fc & FC_NO_PARAMETER_LIST == 0 {
            self.args(out, sig)?;
        }
        self.this_quals(out, sn.quals, true);
        out.extend(right);
        Some(())
    }
}

/// Lowers the printer's depth when a level of recursion ends.
struct DepthGuard<'p>(&'p Cell<u32>);

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// `write!` into a byte vector.
struct Str<'v>(&'v mut Vec<u8>);

impl std::fmt::Write for Str<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangleNodes.cpp PrimitiveTypeNode::outputPre
fn primitive_name(p: Prim) -> &'static str {
    match p {
        Prim::Void => "void",
        Prim::Bool => "bool",
        Prim::Char => "char",
        Prim::Schar => "signed char",
        Prim::Uchar => "unsigned char",
        Prim::Char8 => "char8_t",
        Prim::Char16 => "char16_t",
        Prim::Char32 => "char32_t",
        Prim::Short => "short",
        Prim::Ushort => "unsigned short",
        Prim::Int => "int",
        Prim::Uint => "unsigned int",
        Prim::Long => "long",
        Prim::Ulong => "unsigned long",
        Prim::Int64 => "__int64",
        Prim::Uint64 => "unsigned __int64",
        Prim::Wchar => "wchar_t",
        Prim::Float => "float",
        Prim::Double => "double",
        Prim::Ldouble => "long double",
        Prim::Nullptr => "std::nullptr_t",
    }
}

// provenance: other-Apache-2.0-WITH-LLVM-exception llvm/lib/Demangle/MicrosoftDemangleNodes.cpp IntrinsicFunctionIdentifierNode::output
/// The operator names; the special members as msvcrt spells them (not LLVM's `dtor`/`ctor`).
fn intrinsic_name(op: Ifk) -> &'static str {
    use Ifk::*;
    match op {
        New => "operator new",
        Delete => "operator delete",
        Assign => "operator=",
        RightShift => "operator>>",
        LeftShift => "operator<<",
        LogicalNot => "operator!",
        Equals => "operator==",
        NotEquals => "operator!=",
        ArraySubscript => "operator[]",
        Pointer => "operator->",
        Increment => "operator++",
        Decrement => "operator--",
        Minus => "operator-",
        Plus => "operator+",
        Dereference => "operator*",
        BitwiseAnd => "operator&",
        MemberPointer => "operator->*",
        Divide => "operator/",
        Modulus => "operator%",
        LessThan => "operator<",
        LessThanEqual => "operator<=",
        GreaterThan => "operator>",
        GreaterThanEqual => "operator>=",
        Comma => "operator,",
        Parens => "operator()",
        BitwiseNot => "operator~",
        BitwiseXor => "operator^",
        BitwiseOr => "operator|",
        LogicalAnd => "operator&&",
        LogicalOr => "operator||",
        TimesEqual => "operator*=",
        PlusEqual => "operator+=",
        MinusEqual => "operator-=",
        DivEqual => "operator/=",
        ModEqual => "operator%=",
        RshEqual => "operator>>=",
        LshEqual => "operator<<=",
        BitwiseAndEqual => "operator&=",
        BitwiseOrEqual => "operator|=",
        BitwiseXorEqual => "operator^=",
        VbaseDtor => "`vbase destructor'",
        VecDelDtor => "`vector deleting destructor'",
        DefaultCtorClosure => "`default constructor closure'",
        ScalarDelDtor => "`scalar deleting destructor'",
        VecCtorIter => "`vector constructor iterator'",
        VecDtorIter => "`vector destructor iterator'",
        VecVbaseCtorIter => "`vector vbase constructor iterator'",
        VdispMap => "`virtual displacement map'",
        EHVecCtorIter => "`eh vector constructor iterator'",
        EHVecDtorIter => "`eh vector destructor iterator'",
        EHVecVbaseCtorIter => "`eh vector vbase constructor iterator'",
        CopyCtorClosure => "`copy constructor closure'",
        LocalVftableCtorClosure => "`local vftable constructor closure'",
        ArrayNew => "operator new[]",
        ArrayDelete => "operator delete[]",
        Typeof => "`typeof'",
        None => "",
    }
}
