// SPDX-License-Identifier: LGPL-2.1-or-later
// A port of msvcrt's RTTI, type_info and exception classes, and __unDName from Wine 12.0-rc1. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msvcrt/cpp.c:
//   Copyright 2000 Jon Griffiths
//   Copyright 2003, 2004 Alexandre Julliard
// Wine 12.0-rc1 dlls/msvcrt/cxx.h:
//   Copyright 2012 Piotr Caban for CodeWeavers
// Wine 12.0-rc1 dlls/msvcrt/cppexcept.h:
//   Copyright 2002 Alexandre Julliard
// Wine 12.0-rc1 dlls/msvcrt/undname.c:
//   Copyright 2000 Jon Griffiths
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.
// provenance-file: wine-port dlls/msvcrt/cpp.c cxx.h cppexcept.h undname.c (LGPL-2.1-or-later)
//! msvcrt's RTTI and its own C++ classes: __RTtypeid, __RTDynamicCast, __RTCastToVoid,
//! type_info's members, and exception, bad_typeid, bad_cast and __non_rtti_object (their
//! constructors, destructors, operator= and what), with the vtables, RTTI and throw
//! descriptions msvcrt keeps for them, built once in guest memory.
//! Wine: dlls/msvcrt/cpp.c, cppexcept.h (CREATE_EXCEPTION_OBJECT), cxx.h (DEFINE_RTTI_DATA,
//! DEFINE_CXX_TYPE, CREATE_TYPE_INFO_VTABLE).
//!
//! The members are __thiscall (`this` in ecx, the callee pops its arguments), which
//! win32-derive doesn't generate: each is a raw builtin around `thiscall`. Their export names
//! are C++-mangled; the functions carry tc's rust_name of them and cxx.rs's MANGLED_EXPORTS
//! maps one to the other.
//!
//! Where Wine catches an access violation reading a C++ object's RTTI (__EXCEPT_PAGE_FAULT) and
//! throws __non_rtti_object, there is no guest access-violation path here (guest.rs): a pointer
//! outside the guest memory is caught the same way, by checking it, but garbage inside the
//! guest memory reads as whatever is there.

use runtime::{Cont, Context};

use super::cxx_eh::{arg, cstr, ret_cdecl, str_eq, throw_from_builtin};
use crate::guest;

/// exception { vtable, name, do_free }.
const EXCEPTION_SIZE: u32 = 12;
/// type_info { vtable, name (undecorated, allocated lazily), mangled[] }.
const TI_NAME: u32 = 4;
const TI_MANGLED: u32 = 8;
/// The mangled name past its leading ".", which Wine compares and undecorates.
const TI_MANGLED_TEXT: u32 = 9;
/// type_info's vector deleting destructor, the one entry of its vtable: msvcrt doesn't export
/// it (Wine: cxx.h CREATE_TYPE_INFO_VTABLE type_info_vector_dtor), so it lives at a marker
/// address as kernel32's SEH continuations do (program.rs).
pub use crate::hooks::TYPE_INFO_VECTOR_DTOR;

fn rd(ctx: &Context, addr: u32) -> Option<u32> {
    guest::bytes(&ctx.memory, addr, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
}

fn wr(ctx: &mut Context, addr: u32, v: u32) {
    if !guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes()) {
        guest::bad_pointer("msvcrt C++ class", addr);
    }
}

fn rd0(ctx: &Context, addr: u32) -> u32 {
    rd(ctx, addr).unwrap_or_else(|| {
        guest::bad_pointer("msvcrt C++ class", addr);
        0
    })
}

/// A __thiscall raw builtin with `nargs` stack arguments: `f(ctx, this, args)` gives eax.
fn thiscall<const N: usize>(
    ctx: &mut Context,
    f: impl FnOnce(&mut Context, u32, [u32; N]) -> u32,
) -> Cont {
    let this = ctx.cpu.regs.ecx;
    let mut args = [0u32; N];
    for (i, a) in args.iter_mut().enumerate() {
        *a = arg(ctx, i as u32);
    }
    let eax = f(ctx, this, args);
    ctx.cpu.regs.eax = eax;
    // The marker return address and the arguments.
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(words(N.saturating_add(1)));
    Cont(Context::return_from_x86, 0)
}

/// The classes msvcrt defines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    TypeInfo,
    Exception,
    BadTypeid,
    BadCast,
    NonRttiObject,
}

impl Class {
    const ALL: [Class; 5] = [
        Class::TypeInfo,
        Class::Exception,
        Class::BadTypeid,
        Class::BadCast,
        Class::NonRttiObject,
    ];

    /// The type descriptor's name. msvcr80 and later name the exceptions in namespace std.
    // provenance: wine-port dlls/msvcrt/cpp.c DEFINE_RTTI_DATA (LGPL-2.1-or-later)
    // Wine: dlls/msvcrt/cpp.c DEFINE_RTTI_DATA (and cppexcept.h EXCEPTION_MANGLED_NAME)
    fn mangled(self, std: bool) -> &'static str {
        match (self, std) {
            (Class::TypeInfo, _) => ".?AVtype_info@@",
            (Class::Exception, false) => ".?AVexception@@",
            (Class::Exception, true) => ".?AVexception@std@@",
            (Class::BadTypeid, false) => ".?AVbad_typeid@@",
            (Class::BadTypeid, true) => ".?AVbad_typeid@std@@",
            (Class::BadCast, false) => ".?AVbad_cast@@",
            (Class::BadCast, true) => ".?AVbad_cast@std@@",
            (Class::NonRttiObject, false) => ".?AV__non_rtti_object@@",
            (Class::NonRttiObject, true) => ".?AV__non_rtti_object@std@@",
        }
    }

    /// Its base classes, nearest first.
    fn bases(self) -> &'static [Class] {
        match self {
            Class::TypeInfo | Class::Exception => &[],
            Class::BadTypeid | Class::BadCast => &[Class::Exception],
            Class::NonRttiObject => &[Class::BadTypeid, Class::Exception],
        }
    }

    /// The vtable's functions (vector deleting destructor, what) and the copy constructor and
    /// destructor of its throw description, by export name.
    fn methods(self) -> [&'static str; 4] {
        match self {
            Class::TypeInfo => ["", "", "", ""],
            Class::Exception => [
                "??_Eexception@@UAEPAXI@Z",
                "?what@exception@@UBEPBDXZ",
                "??0exception@@QAE@ABV0@@Z",
                "??1exception@@UAE@XZ",
            ],
            Class::BadTypeid => [
                "??_Ebad_typeid@@UAEPAXI@Z",
                "?what@exception@@UBEPBDXZ",
                "??0bad_typeid@@QAE@ABV0@@Z",
                "??1bad_typeid@@UAE@XZ",
            ],
            Class::BadCast => [
                "??_Ebad_cast@@UAEPAXI@Z",
                "?what@exception@@UBEPBDXZ",
                "??0bad_cast@@QAE@ABV0@@Z",
                "??1bad_cast@@UAE@XZ",
            ],
            Class::NonRttiObject => [
                "??_E__non_rtti_object@@UAEPAXI@Z",
                "?what@exception@@UBEPBDXZ",
                "??0__non_rtti_object@@QAE@ABV0@@Z",
                "??1__non_rtti_object@@UAE@XZ",
            ],
        }
    }
}

/// Guest addresses of one class's data.
#[derive(Clone, Copy, Default)]
struct ClassData {
    type_info: u32,
    base_descriptor: u32,
    vtable: u32,
    cxx_type_info: u32,
    exception_type: u32,
}

/// The five classes' data, by class (fields, so no indexing can panic).
#[derive(Clone, Copy, Default)]
struct Classes {
    type_info: ClassData,
    exception: ClassData,
    bad_typeid: ClassData,
    bad_cast: ClassData,
    non_rtti_object: ClassData,
}

impl Classes {
    fn of(&self, c: Class) -> ClassData {
        match c {
            Class::TypeInfo => self.type_info,
            Class::Exception => self.exception,
            Class::BadTypeid => self.bad_typeid,
            Class::BadCast => self.bad_cast,
            Class::NonRttiObject => self.non_rtti_object,
        }
    }

    fn of_mut(&mut self, c: Class) -> &mut ClassData {
        match c {
            Class::TypeInfo => &mut self.type_info,
            Class::Exception => &mut self.exception,
            Class::BadTypeid => &mut self.bad_typeid,
            Class::BadCast => &mut self.bad_cast,
            Class::NonRttiObject => &mut self.non_rtti_object,
        }
    }
}

static CLASSES: std::sync::Mutex<Option<Classes>> = std::sync::Mutex::new(None);

/// The size of `s` with its NUL, as a guest length.
fn len_nul(s: &[u8]) -> u32 {
    u32::try_from(s.len()).unwrap_or(u32::MAX).saturating_add(1)
}

/// Guest bytes for a block of `n` words.
fn words(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(0).saturating_mul(4)
}

/// Write `fields` (offset, value) at `base`.
fn fill(ctx: &mut Context, base: u32, fields: &[(u32, u32)]) {
    for &(o, v) in fields {
        wr(ctx, base.wrapping_add(o), v);
    }
}

/// The address of msvcrt's export `name` (a builtin), 0 with a note if the program has none
/// registered (a translated program whose layout doesn't export msvcrt's members).
fn export(name: &str) -> u32 {
    match crate::kernel32::lookup_export("msvcrt", name) {
        Some(a) => a,
        None => {
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "a C++ class's vtable or throw description lacks a member msvcrt doesn't export here (0)"
            );
            log::warn!("msvcrt: no address for {name}");
            0
        }
    }
}

/// msvcrt's RTTI, vtables and throw descriptions, built the first time they're needed.
// provenance: wine-port dlls/msvcrt/cxx.h DEFINE_RTTI_DATA (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cxx.h DEFINE_RTTI_DATA (rtti_base_descriptor { type_descriptor,
// num_base_classes, offsets { 0, -1, 0 }, attributes 64 }, rtti_base_array, rtti_object_hierarchy
// { 0, 0, array_len, base_classes }, rtti_object_locator { 0, off, 0, type_descriptor,
// hierarchy }), __ASM_VTABLE (the locator before the functions), DEFINE_CXX_TYPE
// (cxx_type_info { 0, type_info, { 0, -1, 0 }, size, copy_ctor }, cxx_type_info_table { count,
// info[] }, cxx_exception_type { 0, dtor, NULL, table }); cpp.c (the classes and their bases).
fn classes(ctx: &mut Context) -> Classes {
    if let Some(c) = *CLASSES.lock().unwrap_or_else(|e| e.into_inner()) {
        return c;
    }
    let std = super::version::msvcr_ver() >= 80;
    let mut data = Classes::default();
    // Type descriptors and base descriptors first: the others refer to them.
    for class in Class::ALL {
        let name = class.mangled(std).as_bytes();
        let size = u32::try_from(name.len())
            .unwrap_or(0)
            .saturating_add(TI_MANGLED_TEXT);
        let ti = super::galloc(ctx, size);
        guest::write_cstr(&mut ctx.memory, ti.wrapping_add(TI_MANGLED), name);
        let bd = super::galloc(ctx, 24);
        let nbases = u32::try_from(class.bases().len()).unwrap_or(0);
        fill(
            ctx,
            bd,
            &[
                (0, ti),
                (4, nbases),
                (8, 0),
                (12, 0xffff_ffff),
                (16, 0),
                (20, 64),
            ],
        );
        let d = data.of_mut(class);
        d.type_info = ti;
        d.base_descriptor = bd;
    }
    // type_info's vtable (its locator and vector deleting destructor) first: every type
    // descriptor points at it.
    let locator = rtti_locator(ctx, &data, Class::TypeInfo);
    let vt = super::galloc(ctx, 8);
    crate::register_hooks();
    fill(ctx, vt, &[(0, locator), (4, TYPE_INFO_VECTOR_DTOR)]);
    let type_info_vtable = vt.wrapping_add(4);
    for class in Class::ALL {
        let ti = data.of(class).type_info;
        wr(ctx, ti, type_info_vtable);
    }
    data.type_info.vtable = type_info_vtable;
    for class in Class::ALL {
        if class == Class::TypeInfo {
            continue;
        }
        let locator = rtti_locator(ctx, &data, class);
        let [vector_dtor, what, copy_ctor, _] = class.methods().map(export);
        let vt = super::galloc(ctx, 12);
        fill(ctx, vt, &[(0, locator), (4, vector_dtor), (8, what)]);
        let ct = super::galloc(ctx, 28);
        let ti = data.of(class).type_info;
        fill(
            ctx,
            ct,
            &[
                (0, 0),
                (4, ti),
                (8, 0),
                (12, 0xffff_ffff),
                (16, 0),
                (20, EXCEPTION_SIZE),
                (24, copy_ctor),
            ],
        );
        let d = data.of_mut(class);
        d.vtable = vt.wrapping_add(4);
        d.cxx_type_info = ct;
    }
    for class in Class::ALL {
        if class == Class::TypeInfo {
            continue;
        }
        let bases = class.bases();
        let table = super::galloc(ctx, words(bases.len().saturating_add(2)));
        let count = u32::try_from(bases.len()).unwrap_or(0).saturating_add(1);
        fill(ctx, table, &[(0, count), (4, data.of(class).cxx_type_info)]);
        let mut at = table.wrapping_add(8);
        for b in bases {
            wr(ctx, at, data.of(*b).cxx_type_info);
            at = at.wrapping_add(4);
        }
        let [_, _, _, dtor_name] = class.methods();
        let dtor = export(dtor_name);
        let et = super::galloc(ctx, 16);
        fill(ctx, et, &[(0, 0), (4, dtor), (8, 0), (12, table)]);
        data.of_mut(class).exception_type = et;
    }
    let mut lock = CLASSES.lock().unwrap_or_else(|e| e.into_inner());
    *lock.get_or_insert(data)
}

/// A class's rtti_object_locator (with its hierarchy and base class array).
fn rtti_locator(ctx: &mut Context, data: &Classes, class: Class) -> u32 {
    let me = data.of(class);
    let bases = class.bases();
    let array = super::galloc(ctx, words(bases.len().saturating_add(1)));
    wr(ctx, array, me.base_descriptor);
    let mut at = array.wrapping_add(4);
    for b in bases {
        wr(ctx, at, data.of(*b).base_descriptor);
        at = at.wrapping_add(4);
    }
    let hierarchy = super::galloc(ctx, 16);
    let len = u32::try_from(bases.len()).unwrap_or(0).saturating_add(1);
    fill(ctx, hierarchy, &[(0, 0), (4, 0), (8, len), (12, array)]);
    let locator = super::galloc(ctx, 20);
    fill(
        ctx,
        locator,
        &[(0, 0), (4, 0), (8, 0), (12, me.type_info), (16, hierarchy)],
    );
    locator
}

fn class(ctx: &mut Context, c: Class) -> ClassData {
    classes(ctx).of(c)
}

// exception (Wine: cppexcept.h CREATE_EXCEPTION_OBJECT, cpp.c).

/// __exception_ctor: a malloc'ed copy of `name` (do_free), or no name.
fn exception_init(ctx: &mut Context, this: u32, name: u32, vtable: u32) -> u32 {
    let copy = if name != 0 {
        match cstr(ctx, name) {
            Some(s) => {
                let p = super::malloc(ctx, len_nul(&s));
                if p != 0 {
                    guest::write_cstr(&mut ctx.memory, p, &s);
                }
                p
            }
            None => {
                guest::bad_pointer("exception::exception", name);
                0
            }
        }
    } else {
        0
    };
    wr(ctx, this, vtable);
    wr(ctx, this.wrapping_add(4), copy);
    wr(ctx, this.wrapping_add(8), (name != 0) as u32);
    this
}

/// __exception_copy_ctor: a copy of the name when the source owns its copy, else the pointer.
fn exception_copy(ctx: &mut Context, this: u32, rhs: u32, vtable: u32) -> u32 {
    if rd0(ctx, rhs.wrapping_add(8)) != 0 {
        let name = rd0(ctx, rhs.wrapping_add(4));
        exception_init(ctx, this, name, vtable)
    } else {
        let name = rd0(ctx, rhs.wrapping_add(4));
        let do_free = rd0(ctx, rhs.wrapping_add(8));
        wr(ctx, this, vtable);
        wr(ctx, this.wrapping_add(4), name);
        wr(ctx, this.wrapping_add(8), do_free);
        this
    }
}

fn exception_dtor(ctx: &mut Context, this: u32) {
    if rd0(ctx, this.wrapping_add(8)) != 0 {
        let name = rd0(ctx, this.wrapping_add(4));
        super::free(ctx, name);
    }
}

/// The vector deleting destructor: an array (flags & 2, its count before the first object)
/// or one object, freed with operator delete when flags & 1.
fn exception_vector_dtor(ctx: &mut Context, this: u32, flags: u32) -> u32 {
    if flags & 2 != 0 {
        let ptr = this.wrapping_sub(4);
        let n = rd0(ctx, ptr);
        for i in (0..n.min(1 << 20)).rev() {
            exception_dtor(ctx, this.wrapping_add(EXCEPTION_SIZE.wrapping_mul(i)));
        }
        super::free(ctx, ptr);
    } else {
        exception_dtor(ctx, this);
        if flags & 1 != 0 {
            super::free(ctx, this);
        }
    }
    this
}

fn exception_scalar_dtor(ctx: &mut Context, this: u32, flags: u32) -> u32 {
    exception_dtor(ctx, this);
    if flags & 1 != 0 {
        super::free(ctx, this);
    }
    this
}

fn exception_opequals(ctx: &mut Context, this: u32, rhs: u32) -> u32 {
    if this != rhs {
        exception_dtor(ctx, this);
        let vt = class(ctx, Class::Exception).vtable;
        exception_copy(ctx, this, rhs, vt);
    }
    this
}

fn vtable_of(ctx: &mut Context, c: Class) -> u32 {
    class(ctx, c).vtable
}

// provenance: wine-port dlls/msvcrt/cpp.c exception_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c exception_ctor (??0exception@@QAE@ABQBD@Z: a reference to the name)
pub fn __0exception__QAE_ABQBD_Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [name]: [u32; 1]| {
        let name = rd0(ctx, name);
        let vt = vtable_of(ctx, Class::Exception);
        exception_init(ctx, this, name, vt)
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c exception_ctor_noalloc (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c exception_ctor_noalloc (??0exception@@QAE@ABQBDH@Z: the name itself)
pub fn __0exception__QAE_ABQBDH_Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [name, _noalloc]: [u32; 2]| {
        let name = rd0(ctx, name);
        let vt = vtable_of(ctx, Class::Exception);
        wr(ctx, this, vt);
        wr(ctx, this.wrapping_add(4), name);
        wr(ctx, this.wrapping_add(8), 0);
        this
    })
}

// provenance: wine-port dlls/msvcrt/cppexcept.h exception_copy_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h exception_copy_ctor (??0exception@@QAE@ABV0@@Z)
pub fn __0exception__QAE_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
        let vt = vtable_of(ctx, Class::Exception);
        exception_copy(ctx, this, rhs, vt)
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c exception_default_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c exception_default_ctor (??0exception@@QAE@XZ)
pub fn __0exception__QAE_XZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| {
        let vt = vtable_of(ctx, Class::Exception);
        exception_init(ctx, this, 0, vt)
    })
}

// provenance: wine-port dlls/msvcrt/cppexcept.h exception_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h exception_dtor (??1exception@@UAE@XZ)
pub fn __1exception__UAE_XZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| {
        exception_dtor(ctx, this);
        0
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c exception_opequals (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c exception_opequals (??4exception@@QAEAAV0@ABV0@@Z)
pub fn __4exception__QAEAAV0_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
        exception_opequals(ctx, this, rhs)
    })
}

// provenance: wine-port dlls/msvcrt/cppexcept.h exception_vector_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h exception_vector_dtor (??_Eexception@@UAEPAXI@Z)
pub fn ___Eexception__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [flags]: [u32; 1]| {
        exception_vector_dtor(ctx, this, flags)
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c exception_scalar_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c exception_scalar_dtor (??_Gexception@@UAEPAXI@Z)
pub fn ___Gexception__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [flags]: [u32; 1]| {
        exception_scalar_dtor(ctx, this, flags)
    })
}

/// "Unknown exception" when the object has no name (a guest string allocated once).
// provenance: wine-port dlls/msvcrt/cppexcept.h exception_what (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h exception_what (?what@exception@@UBEPBDXZ)
pub fn _what_exception__UBEPBDXZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| {
        let name = rd0(ctx, this.wrapping_add(4));
        if name != 0 {
            name
        } else {
            super::block(ctx, "exception::what unknown", 18, |ctx, a| {
                guest::write_cstr(&mut ctx.memory, a, b"Unknown exception");
            })
        }
    })
}

// bad_typeid, bad_cast, __non_rtti_object: exceptions with their own vtables (Wine: cpp.c).

macro_rules! derived {
    ($class:expr, $copy:ident, $ctor:ident, $dtor:ident, $opeq:ident, $vdtor:ident, $sdtor:ident) => {
        pub fn $copy(ctx: &mut Context) -> Cont {
            thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
                let vt = vtable_of(ctx, $class);
                exception_copy(ctx, this, rhs, vt)
            })
        }
        pub fn $ctor(ctx: &mut Context) -> Cont {
            thiscall(ctx, |ctx, this, [name]: [u32; 1]| {
                let vt = vtable_of(ctx, $class);
                exception_init(ctx, this, name, vt)
            })
        }
        pub fn $dtor(ctx: &mut Context) -> Cont {
            thiscall(ctx, |ctx, this, []: [u32; 0]| {
                exception_dtor(ctx, this);
                0
            })
        }
        pub fn $opeq(ctx: &mut Context) -> Cont {
            thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
                exception_opequals(ctx, this, rhs)
            })
        }
        pub fn $vdtor(ctx: &mut Context) -> Cont {
            thiscall(ctx, |ctx, this, [flags]: [u32; 1]| {
                exception_vector_dtor(ctx, this, flags)
            })
        }
        pub fn $sdtor(ctx: &mut Context) -> Cont {
            thiscall(ctx, |ctx, this, [flags]: [u32; 1]| {
                exception_scalar_dtor(ctx, this, flags)
            })
        }
    };
}

// The hand-written builtins winapi's build.rs lists must be spelled out (it reads the source
// for `pub fn <name>_stdcall(ctx: &mut Context) -> Cont`): each forwards to a macro-made body.
mod bodies {
    use super::*;
    derived!(
        Class::BadTypeid,
        bad_typeid_copy,
        bad_typeid_ctor,
        bad_typeid_dtor,
        bad_typeid_opeq,
        bad_typeid_vdtor,
        bad_typeid_sdtor
    );
    derived!(
        Class::BadCast,
        bad_cast_copy,
        bad_cast_ctor_charptr,
        bad_cast_dtor,
        bad_cast_opeq,
        bad_cast_vdtor,
        bad_cast_sdtor
    );
    derived!(
        Class::NonRttiObject,
        nro_copy,
        nro_ctor,
        nro_dtor,
        nro_opeq,
        nro_vdtor,
        nro_sdtor
    );
}

// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_copy_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_copy_ctor (??0bad_typeid@@QAE@ABV0@@Z)
pub fn __0bad_typeid__QAE_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_typeid_copy(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_ctor (??0bad_typeid@@QAE@PBD@Z)
pub fn __0bad_typeid__QAE_PBD_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_typeid_ctor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_dtor (??1bad_typeid@@UAE@XZ)
pub fn __1bad_typeid__UAE_XZ_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_typeid_dtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_opequals (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_opequals (??4bad_typeid@@QAEAAV0@ABV0@@Z)
pub fn __4bad_typeid__QAEAAV0_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_typeid_opeq(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_vector_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_vector_dtor (??_Ebad_typeid@@UAEPAXI@Z)
pub fn ___Ebad_typeid__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_typeid_vdtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_scalar_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_scalar_dtor (??_Gbad_typeid@@UAEPAXI@Z)
pub fn ___Gbad_typeid__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_typeid_sdtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_typeid_default_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_typeid_default_ctor (??_Fbad_typeid@@QAEXXZ: "bad typeid")
pub fn ___Fbad_typeid__QAEXXZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| {
        let vt = vtable_of(ctx, Class::BadTypeid);
        let name = literal(ctx, "bad typeid");
        exception_init(ctx, this, name, vt)
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_ctor (??0bad_cast@@AAE@PBQBD@Z: a pointer to the name)
pub fn __0bad_cast__AAE_PBQBD_Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [name]: [u32; 1]| {
        let name = rd0(ctx, name);
        let vt = vtable_of(ctx, Class::BadCast);
        exception_init(ctx, this, name, vt)
    })
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_ctor (??0bad_cast@@QAE@ABQBD@Z: a reference to the name)
pub fn __0bad_cast__QAE_ABQBD_Z_stdcall(ctx: &mut Context) -> Cont {
    __0bad_cast__AAE_PBQBD_Z_stdcall(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_copy_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_copy_ctor (??0bad_cast@@QAE@ABV0@@Z)
pub fn __0bad_cast__QAE_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_cast_copy(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_ctor_charptr (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_ctor_charptr (??0bad_cast@@QAE@PBD@Z)
pub fn __0bad_cast__QAE_PBD_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_cast_ctor_charptr(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_dtor (??1bad_cast@@UAE@XZ)
pub fn __1bad_cast__UAE_XZ_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_cast_dtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_opequals (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_opequals (??4bad_cast@@QAEAAV0@ABV0@@Z)
pub fn __4bad_cast__QAEAAV0_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_cast_opeq(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_vector_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_vector_dtor (??_Ebad_cast@@UAEPAXI@Z)
pub fn ___Ebad_cast__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_cast_vdtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_scalar_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_scalar_dtor (??_Gbad_cast@@UAEPAXI@Z)
pub fn ___Gbad_cast__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::bad_cast_sdtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c bad_cast_default_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c bad_cast_default_ctor (??_Fbad_cast@@QAEXXZ: "bad cast")
pub fn ___Fbad_cast__QAEXXZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| {
        let vt = vtable_of(ctx, Class::BadCast);
        let name = literal(ctx, "bad cast");
        exception_init(ctx, this, name, vt)
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c __non_rtti_object_copy_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __non_rtti_object_copy_ctor (??0__non_rtti_object@@QAE@ABV0@@Z)
pub fn __0__non_rtti_object__QAE_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::nro_copy(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c __non_rtti_object_ctor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __non_rtti_object_ctor (??0__non_rtti_object@@QAE@PBD@Z)
pub fn __0__non_rtti_object__QAE_PBD_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::nro_ctor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c __non_rtti_object_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __non_rtti_object_dtor (??1__non_rtti_object@@UAE@XZ)
pub fn __1__non_rtti_object__UAE_XZ_stdcall(ctx: &mut Context) -> Cont {
    bodies::nro_dtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c __non_rtti_object_opequals (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __non_rtti_object_opequals (??4__non_rtti_object@@QAEAAV0@ABV0@@Z)
pub fn __4__non_rtti_object__QAEAAV0_ABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::nro_opeq(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c __non_rtti_object_vector_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __non_rtti_object_vector_dtor (??_E__non_rtti_object@@UAEPAXI@Z)
pub fn ___E__non_rtti_object__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::nro_vdtor(ctx)
}
// provenance: wine-port dlls/msvcrt/cpp.c __non_rtti_object_scalar_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __non_rtti_object_scalar_dtor (??_G__non_rtti_object@@UAEPAXI@Z)
pub fn ___G__non_rtti_object__UAEPAXI_Z_stdcall(ctx: &mut Context) -> Cont {
    bodies::nro_sdtor(ctx)
}

/// A string literal of msvcrt's in guest memory (allocated once).
fn literal(ctx: &mut Context, s: &'static str) -> u32 {
    super::block(ctx, s, len_nul(s.as_bytes()), |ctx, a| {
        guest::write_cstr(&mut ctx.memory, a, s.as_bytes());
    })
}

// type_info (Wine: cpp.c).

fn mangled_cmp(ctx: &Context, a: u32, b: u32) -> std::cmp::Ordering {
    // Wine compares from mangled + 1 (past the '.').
    let x = cstr(ctx, a.wrapping_add(TI_MANGLED_TEXT)).unwrap_or_default();
    let y = cstr(ctx, b.wrapping_add(TI_MANGLED_TEXT)).unwrap_or_default();
    x.cmp(&y)
}

// provenance: wine-port dlls/msvcrt/cpp.c type_info_opequals_equals (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c type_info_opequals_equals (??8type_info@@QBEHABV0@@Z)
pub fn __8type_info__QBEHABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
        mangled_cmp(ctx, this, rhs).is_eq() as u32
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c type_info_opnot_equals (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c type_info_opnot_equals (??9type_info@@QBEHABV0@@Z)
pub fn __9type_info__QBEHABV0__Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
        mangled_cmp(ctx, this, rhs).is_ne() as u32
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c type_info_before (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c type_info_before (?before@type_info@@QBEHABV1@@Z)
pub fn _before_type_info__QBEHABV1__Z_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, [rhs]: [u32; 1]| {
        mangled_cmp(ctx, this, rhs).is_lt() as u32
    })
}

// provenance: wine-port dlls/msvcrt/cpp.c type_info_dtor (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c type_info_dtor (??1type_info@@UAE@XZ: frees the undecorated name)
pub fn __1type_info__UAE_XZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| {
        let name = rd0(ctx, this.wrapping_add(TI_NAME));
        super::free(ctx, name);
        0
    })
}

/// type_info's vector deleting destructor (TYPE_INFO_VECTOR_DTOR, a __thiscall block).
// provenance: wine-port dlls/msvcrt/cxx.h CREATE_TYPE_INFO_VTABLE (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cxx.h CREATE_TYPE_INFO_VTABLE type_info_vector_dtor
pub fn type_info_vector_dtor(ctx: &mut Context) -> Cont {
    let ret = rd0(ctx, ctx.cpu.regs.esp);
    let this = ctx.cpu.regs.ecx;
    let flags = arg(ctx, 0);
    // type_info is 8 bytes before its (variable) name; Wine's array walk uses sizeof(type_info).
    if flags & 2 != 0 {
        let ptr = this.wrapping_sub(4);
        let n = rd0(ctx, ptr);
        for i in (0..n.min(1 << 20)).rev() {
            let name = rd0(
                ctx,
                this.wrapping_add(136u32.wrapping_mul(i))
                    .wrapping_add(TI_NAME),
            );
            super::free(ctx, name);
        }
        super::free(ctx, ptr);
    } else {
        let name = rd0(ctx, this.wrapping_add(TI_NAME));
        super::free(ctx, name);
        if flags & 1 != 0 {
            super::free(ctx, this);
        }
    }
    ctx.cpu.regs.eax = this;
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(8);
    ctx.indirect32(ret)
}

/// The undecorated name, made with __unDName the first time and kept in the type_info.
// provenance: wine-port dlls/msvcrt/cpp.c type_info_name (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c type_info_name (__unDName(0, mangled + 1, 0, malloc, free,
// UNDNAME_NO_ARGUMENTS | UNDNAME_32_BIT_DECODE), trailing blanks trimmed)
pub fn _name_type_info__QBEPBDXZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |ctx, this, []: [u32; 0]| type_info_name(ctx, this))
}

pub(crate) fn type_info_name(ctx: &mut Context, this: u32) -> u32 {
    let cached = rd0(ctx, this.wrapping_add(TI_NAME));
    if cached != 0 {
        return cached;
    }
    let Some(mangled) = cstr(ctx, this.wrapping_add(TI_MANGLED_TEXT)) else {
        return 0;
    };
    let Some(mut name) = super::undname::undname(&mangled, 0x2000 | 0x0800) else {
        return 0;
    };
    while name.last() == Some(&b' ') {
        name.pop();
    }
    let p = super::malloc(ctx, len_nul(&name));
    if p == 0 {
        return 0;
    }
    guest::write_cstr(&mut ctx.memory, p, &name);
    wr(ctx, this.wrapping_add(TI_NAME), p);
    p
}

// provenance: wine-port dlls/msvcrt/cpp.c type_info_raw_name (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c type_info_raw_name (?raw_name@type_info@@QBEPBDXZ)
pub fn _raw_name_type_info__QBEPBDXZ_stdcall(ctx: &mut Context) -> Cont {
    thiscall(ctx, |_ctx, this, []: [u32; 0]| {
        this.wrapping_add(TI_MANGLED)
    })
}

// RTTI.

/// The object's rtti_object_locator (vtable[-1]), None if the pointers lead outside the guest
/// memory (Wine's __EXCEPT_PAGE_FAULT).
fn obj_locator(ctx: &Context, object: u32) -> Option<u32> {
    let vtable = rd(ctx, object)?;
    rd(ctx, vtable.wrapping_sub(4))
}

/// Throw `class` (bad_typeid, bad_cast or __non_rtti_object) named `msg` from a raw builtin.
fn throw_class(ctx: &mut Context, c: Class, msg: &'static str) -> Cont {
    let data = class(ctx, c);
    let name = literal(ctx, msg);
    throw_from_builtin(ctx, EXCEPTION_SIZE, data.exception_type, |ctx, object| {
        exception_init(ctx, object, name, data.vtable);
    })
}

fn no_rtti(ctx: &mut Context, msg: &'static str) -> Cont {
    crate::faked::faked!(
        kind: "differs",
        "msvcrt",
        "RTTI of an object outside the guest memory: __non_rtti_object thrown by a pointer check, not an access violation"
    );
    throw_class(ctx, Class::NonRttiObject, msg)
}

/// __RTtypeid(object): the type_info of a polymorphic object; bad_typeid for NULL.
// provenance: wine-port dlls/msvcrt/cpp.c __RTtypeid (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __RTtypeid
pub fn __RTtypeid_stdcall(ctx: &mut Context) -> Cont {
    let object = arg(ctx, 0);
    if object == 0 {
        return throw_class(ctx, Class::BadTypeid, "Attempted a typeid of NULL pointer!");
    }
    match obj_locator(ctx, object).and_then(|l| rd(ctx, l.wrapping_add(12))) {
        Some(ti) => ret_cdecl(ctx, ti),
        None => no_rtti(ctx, "Bad read pointer - no RTTI data!"),
    }
}

/// __RTDynamicCast(object, vfdelta, src, dst, do_throw): the object as `dst` (a base or the
/// object's own class) from its RTTI, NULL if it isn't one (bad_cast if do_throw).
// provenance: wine-port dlls/msvcrt/cpp.c __RTDynamicCast (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __RTDynamicCast
pub fn __RTDynamicCast_stdcall(ctx: &mut Context) -> Cont {
    let object = arg(ctx, 0);
    let dst = arg(ctx, 3);
    let do_throw = arg(ctx, 4);
    if object == 0 {
        return ret_cdecl(ctx, 0);
    }
    let found = (|| {
        let locator = obj_locator(ctx, object)?;
        let base_class_offset = rd(ctx, locator.wrapping_add(4))?;
        let hierarchy = rd(ctx, locator.wrapping_add(16))?;
        let count = rd(ctx, hierarchy.wrapping_add(8))? as i32;
        let array = rd(ctx, hierarchy.wrapping_add(12))?;
        for i in 0..count.clamp(0, 4096) as u32 {
            let base = rd(ctx, array.wrapping_add(i.wrapping_mul(4)))?;
            let ti = rd(ctx, base)?;
            if str_eq(
                ctx,
                ti.wrapping_add(TI_MANGLED),
                dst.wrapping_add(TI_MANGLED),
            ) {
                // The this pointer of that base class.
                let this = object.wrapping_sub(base_class_offset);
                return Some(Some(this_pointer(ctx, base.wrapping_add(8), this)?));
            }
        }
        Some(None)
    })();
    match found {
        Some(Some(p)) => ret_cdecl(ctx, p),
        // VC++ sets do_throw when the result is a reference, which can't be NULL.
        Some(None) if do_throw != 0 => throw_class(ctx, Class::BadCast, "Bad dynamic_cast!"),
        Some(None) => ret_cdecl(ctx, 0),
        None => no_rtti(ctx, "Access violation - no RTTI data!"),
    }
}

/// get_this_pointer with checked reads.
// provenance: wine-port dlls/msvcrt/cppexcept.h get_this_pointer (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cppexcept.h get_this_pointer
fn this_pointer(ctx: &Context, offsets: u32, object: u32) -> Option<u32> {
    if object == 0 {
        return Some(0);
    }
    let mut object = object;
    let vbase_descr = rd(ctx, offsets.wrapping_add(4))? as i32;
    if vbase_descr >= 0 {
        object = object.wrapping_add(vbase_descr as u32);
        let offset_ptr = rd(ctx, object)?.wrapping_add(rd(ctx, offsets.wrapping_add(8))?);
        object = object.wrapping_add(rd(ctx, offset_ptr)?);
    }
    Some(object.wrapping_add(rd(ctx, offsets)?))
}

/// __RTCastToVoid(object): the start of the complete object.
// provenance: wine-port dlls/msvcrt/cpp.c __RTCastToVoid (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/cpp.c __RTCastToVoid
pub fn __RTCastToVoid_stdcall(ctx: &mut Context) -> Cont {
    let object = arg(ctx, 0);
    if object == 0 {
        return ret_cdecl(ctx, 0);
    }
    match obj_locator(ctx, object).and_then(|l| rd(ctx, l.wrapping_add(4))) {
        Some(offset) => ret_cdecl(ctx, object.wrapping_sub(offset)),
        None => no_rtti(ctx, "Access violation - no RTTI data!"),
    }
}

/// __unDNameEx(buffer, mangled, buflen, memget, memfree, unknown, flags): the undecorated name,
/// copied into `buffer` (at most buflen - 1 characters, as lstrcpynA) or, without one, into a
/// block from the program's `memget`; NULL if that fails. A name that doesn't demangle is
/// returned as it is.
// provenance: wine-port dlls/msvcrt/undname.c __unDNameEx (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c __unDNameEx (its intermediate strings come from memget too;
// here only the result does, so a memget that fails midway changes nothing but the result).
#[win32_derive::dllexport(cdecl)]
pub fn __unDNameEx(
    ctx: &mut Context,
    buffer: u32,
    mangled: u32,
    buflen: i32,
    memget: u32,
    _memfree: u32,
    _unknown: u32,
    flags: u32,
) -> u32 {
    let Some(input) = cstr(ctx, mangled) else {
        guest::bad_pointer("__unDNameEx", mangled);
        return 0;
    };
    // Wine's flags are an unsigned short.
    let result = super::undname::undname(&input, flags & 0xffff).unwrap_or(input);
    if buffer != 0 && buflen != 0 {
        // lstrcpynA: the count is unsigned, so a negative one copies everything.
        let max = (buflen as u32 as usize).saturating_sub(1);
        let n = result.len().min(max);
        if !guest::write_cstr(&mut ctx.memory, buffer, result.get(..n).unwrap_or_default()) {
            guest::bad_pointer("__unDNameEx", buffer);
            return 0;
        }
        buffer
    } else {
        let p = super::call_cdecl(ctx, memget, &[len_nul(&result)]) as u32;
        if p != 0 && !guest::write_cstr(&mut ctx.memory, p, &result) {
            guest::bad_pointer("__unDNameEx", p);
            return 0;
        }
        p
    }
}

// provenance: wine-port dlls/msvcrt/undname.c __unDName (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/undname.c __unDName (= __unDNameEx with no callback)
#[win32_derive::dllexport(cdecl)]
pub fn __unDName(
    ctx: &mut Context,
    buffer: u32,
    mangled: u32,
    buflen: i32,
    memget: u32,
    memfree: u32,
    flags: u32,
) -> u32 {
    __unDNameEx(ctx, buffer, mangled, buflen, memget, memfree, 0, flags)
}

/// The storage of msvcrt's vtable data exports (`??_7exception@@6B@`...): the class's vtable.
// provenance: wine-port dlls/msvcrt/msvcrt.spec (@ (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/msvcrt.spec (@ extern ??_7exception@@6B@ exception_vtable, ...)
pub(crate) fn vtable_export(ctx: &mut Context, name: &str) -> Option<u32> {
    let c = match name {
        "??_7exception@@6B@" => Class::Exception,
        "??_7bad_typeid@@6B@" => Class::BadTypeid,
        "??_7bad_cast@@6B@" => Class::BadCast,
        "??_7__non_rtti_object@@6B@" => Class::NonRttiObject,
        _ => return None,
    };
    Some(class(ctx, c).vtable)
}
