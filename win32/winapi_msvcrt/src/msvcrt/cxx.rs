//! The C++ runtime msvcrt exports: operator new/delete and the new handler. Their export names
//! are C++-mangled (`??2@YAPAXI@Z`); the Rust functions carry tc's rust_name of them (each
//! character that isn't alphanumeric, '_' or ':' as '_'), and MANGLED_EXPORTS maps one to the
//! other for loaders that bind by name (pe-interp, GetProcAddress).

use runtime::{Cont, Context};

use super::{call_cdecl, state};

/// (mangled export name, Rust function name) of msvcrt's C++ exports, for 32-bit code.
// Wine: dlls/msvcrt/msvcrt.spec (-arch=win32 entries).
pub const MANGLED_EXPORTS: &[(&str, &str)] = &[
    ("??2@YAPAXI@Z", "__2_YAPAXI_Z"),
    ("??3@YAXPAX@Z", "__3_YAXPAX_Z"),
    ("??_U@YAPAXI@Z", "___U_YAPAXI_Z"),
    ("??_V@YAXPAX@Z", "___V_YAXPAX_Z"),
    ("??2@YAPAXIHPBDH@Z", "__2_YAPAXIHPBDH_Z"),
    ("??_U@YAPAXIHPBDH@Z", "___U_YAPAXIHPBDH_Z"),
    (
        "?_query_new_handler@@YAP6AHI@ZXZ",
        "__query_new_handler__YAP6AHI_ZXZ",
    ),
    (
        "?_set_new_handler@@YAP6AHI@ZP6AHI@Z@Z",
        "__set_new_handler__YAP6AHI_ZP6AHI_Z_Z",
    ),
    ("?_query_new_mode@@YAHXZ", "__query_new_mode__YAHXZ"),
    ("?_set_new_mode@@YAHH@Z", "__set_new_mode__YAHH_Z"),
    (
        "?set_new_handler@@YAP6AXXZP6AXXZ@Z",
        "_set_new_handler__YAP6AXXZP6AXXZ_Z",
    ),
    // msvcrt's classes and RTTI (rtti.rs) and the terminate handlers (cxx_eh.rs).
    // provenance-begin: wine-data/fact dlls/msvcrt/msvcrt.spec (export names)
    ("??1type_info@@UAE@XZ", "__1type_info__UAE_XZ"),
    ("??8type_info@@QBEHABV0@@Z", "__8type_info__QBEHABV0__Z"),
    ("??9type_info@@QBEHABV0@@Z", "__9type_info__QBEHABV0__Z"),
    (
        "?before@type_info@@QBEHABV1@@Z",
        "_before_type_info__QBEHABV1__Z",
    ),
    ("?name@type_info@@QBEPBDXZ", "_name_type_info__QBEPBDXZ"),
    (
        "?raw_name@type_info@@QBEPBDXZ",
        "_raw_name_type_info__QBEPBDXZ",
    ),
    ("??0exception@@QAE@ABQBD@Z", "__0exception__QAE_ABQBD_Z"),
    ("??0exception@@QAE@ABQBDH@Z", "__0exception__QAE_ABQBDH_Z"),
    ("??0exception@@QAE@ABV0@@Z", "__0exception__QAE_ABV0__Z"),
    ("??0exception@@QAE@XZ", "__0exception__QAE_XZ"),
    ("??1exception@@UAE@XZ", "__1exception__UAE_XZ"),
    (
        "??4exception@@QAEAAV0@ABV0@@Z",
        "__4exception__QAEAAV0_ABV0__Z",
    ),
    ("??_Eexception@@UAEPAXI@Z", "___Eexception__UAEPAXI_Z"),
    ("??_Gexception@@UAEPAXI@Z", "___Gexception__UAEPAXI_Z"),
    ("?what@exception@@UBEPBDXZ", "_what_exception__UBEPBDXZ"),
    ("??0bad_typeid@@QAE@ABV0@@Z", "__0bad_typeid__QAE_ABV0__Z"),
    ("??0bad_typeid@@QAE@PBD@Z", "__0bad_typeid__QAE_PBD_Z"),
    ("??1bad_typeid@@UAE@XZ", "__1bad_typeid__UAE_XZ"),
    (
        "??4bad_typeid@@QAEAAV0@ABV0@@Z",
        "__4bad_typeid__QAEAAV0_ABV0__Z",
    ),
    ("??_Ebad_typeid@@UAEPAXI@Z", "___Ebad_typeid__UAEPAXI_Z"),
    ("??_Fbad_typeid@@QAEXXZ", "___Fbad_typeid__QAEXXZ"),
    ("??_Gbad_typeid@@UAEPAXI@Z", "___Gbad_typeid__UAEPAXI_Z"),
    ("??0bad_cast@@AAE@PBQBD@Z", "__0bad_cast__AAE_PBQBD_Z"),
    ("??0bad_cast@@QAE@ABQBD@Z", "__0bad_cast__QAE_ABQBD_Z"),
    ("??0bad_cast@@QAE@ABV0@@Z", "__0bad_cast__QAE_ABV0__Z"),
    ("??0bad_cast@@QAE@PBD@Z", "__0bad_cast__QAE_PBD_Z"),
    ("??1bad_cast@@UAE@XZ", "__1bad_cast__UAE_XZ"),
    (
        "??4bad_cast@@QAEAAV0@ABV0@@Z",
        "__4bad_cast__QAEAAV0_ABV0__Z",
    ),
    ("??_Ebad_cast@@UAEPAXI@Z", "___Ebad_cast__UAEPAXI_Z"),
    ("??_Fbad_cast@@QAEXXZ", "___Fbad_cast__QAEXXZ"),
    ("??_Gbad_cast@@UAEPAXI@Z", "___Gbad_cast__UAEPAXI_Z"),
    (
        "??0__non_rtti_object@@QAE@ABV0@@Z",
        "__0__non_rtti_object__QAE_ABV0__Z",
    ),
    (
        "??0__non_rtti_object@@QAE@PBD@Z",
        "__0__non_rtti_object__QAE_PBD_Z",
    ),
    (
        "??1__non_rtti_object@@UAE@XZ",
        "__1__non_rtti_object__UAE_XZ",
    ),
    (
        "??4__non_rtti_object@@QAEAAV0@ABV0@@Z",
        "__4__non_rtti_object__QAEAAV0_ABV0__Z",
    ),
    (
        "??_E__non_rtti_object@@UAEPAXI@Z",
        "___E__non_rtti_object__UAEPAXI_Z",
    ),
    (
        "??_G__non_rtti_object@@UAEPAXI@Z",
        "___G__non_rtti_object__UAEPAXI_Z",
    ),
    (
        "?set_terminate@@YAP6AXXZP6AXXZ@Z",
        "_set_terminate__YAP6AXXZP6AXXZ_Z",
    ),
    (
        "?set_unexpected@@YAP6AXXZP6AXXZ@Z",
        "_set_unexpected__YAP6AXXZP6AXXZ_Z",
    ),
    ("?terminate@@YAXXZ", "_terminate__YAXXZ"),
    ("?unexpected@@YAXXZ", "_unexpected__YAXXZ"),
    (
        "?_set_se_translator@@YAP6AXIPAU_EXCEPTION_POINTERS@@@ZP6AXI0@Z@Z",
        "__set_se_translator__YAP6AXIPAU_EXCEPTION_POINTERS___ZP6AXI0_Z_Z",
    ),
    // provenance-end
];

/// The Rust function name of msvcrt's export `name` when it is a C++-mangled one.
pub fn mangled_export(name: &str) -> Option<&'static str> {
    MANGLED_EXPORTS
        .iter()
        .find(|(m, _)| *m == name)
        .map(|(_, r)| *r)
}

/// _callnewh: call the new handler with `size`; 1 when it says to retry, 0 without one.
// Wine: dlls/msvcrt/heap.c _callnewh.
#[win32_derive::dllexport(cdecl)]
pub fn _callnewh(ctx: &mut Context, size: u32) -> i32 {
    let handler = state().new_handler;
    if handler == 0 {
        return 0;
    }
    (call_cdecl(ctx, handler, &[size]) != 0) as i32
}

/// operator new: malloc, calling the new handler while it asks to retry; NULL when it gives
/// up (msvcrt.dll and msvcr71; msvcr80 and later throw std::bad_alloc).
// Wine: dlls/msvcrt/heap.c operator_new (throw_bad_alloc only for _MSVCR_VER >= 80).
fn operator_new(ctx: &mut Context, size: u32) -> u32 {
    loop {
        let p = super::malloc(ctx, size);
        if p != 0 {
            return p;
        }
        if _callnewh(ctx, size) == 0 {
            break;
        }
    }
    if super::version::msvcr_ver() >= 80 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "operator new out of memory: NULL instead of throwing std::bad_alloc (msvcr80+)"
        );
    }
    0
}

// Wine: dlls/msvcrt/heap.c operator_new (??2@YAPAXI@Z)
#[win32_derive::dllexport(cdecl)]
pub fn __2_YAPAXI_Z(ctx: &mut Context, size: u32) -> u32 {
    operator_new(ctx, size)
}

// Wine: dlls/msvcrt/heap.c operator_new (??_U@YAPAXI@Z, operator new[])
#[win32_derive::dllexport(cdecl)]
pub fn ___U_YAPAXI_Z(ctx: &mut Context, size: u32) -> u32 {
    operator_new(ctx, size)
}

// Wine: dlls/msvcrt/heap.c operator_new_dbg (the debug arguments are ignored)
#[win32_derive::dllexport(cdecl)]
pub fn __2_YAPAXIHPBDH_Z(ctx: &mut Context, size: u32, _type: i32, _file: u32, _line: i32) -> u32 {
    operator_new(ctx, size)
}

// Wine: dlls/msvcrt/heap.c operator_new_dbg (??_U@YAPAXIHPBDH@Z)
#[win32_derive::dllexport(cdecl)]
pub fn ___U_YAPAXIHPBDH_Z(ctx: &mut Context, size: u32, _type: i32, _file: u32, _line: i32) -> u32 {
    operator_new(ctx, size)
}

// Wine: dlls/msvcrt/heap.c operator_delete (??3@YAXPAX@Z)
#[win32_derive::dllexport(cdecl)]
pub fn __3_YAXPAX_Z(ctx: &mut Context, p: u32) {
    super::free(ctx, p)
}

// Wine: dlls/msvcrt/heap.c operator_delete (??_V@YAXPAX@Z, operator delete[])
#[win32_derive::dllexport(cdecl)]
pub fn ___V_YAXPAX_Z(ctx: &mut Context, p: u32) {
    super::free(ctx, p)
}

// Wine: dlls/msvcrt/heap.c _query_new_handler
#[win32_derive::dllexport(cdecl)]
pub fn __query_new_handler__YAP6AHI_ZXZ(_ctx: &mut Context) -> u32 {
    state().new_handler
}

/// _set_new_handler: install `func`, returning the previous handler.
// Wine: dlls/msvcrt/heap.c _set_new_handler
#[win32_derive::dllexport(cdecl)]
pub fn __set_new_handler__YAP6AHI_ZP6AHI_Z_Z(_ctx: &mut Context, func: u32) -> u32 {
    std::mem::replace(&mut state().new_handler, func)
}

/// set_new_handler (the standard one): msvcrt clears the handler and returns NULL whatever it
/// is given.
// Wine: dlls/msvcrt/heap.c set_new_handler (_set_new_handler(NULL); return NULL)
#[win32_derive::dllexport(cdecl)]
pub fn _set_new_handler__YAP6AXXZP6AXXZ_Z(_ctx: &mut Context, _func: u32) -> u32 {
    state().new_handler = 0;
    0
}

// Wine: dlls/msvcrt/heap.c _query_new_mode
#[win32_derive::dllexport(cdecl)]
pub fn __query_new_mode__YAHXZ(_ctx: &mut Context) -> i32 {
    state().new_mode
}

/// _set_new_mode: whether malloc calls the new handler too; returns the previous mode.
// Wine: dlls/msvcrt/heap.c _set_new_mode (MSVCRT_new_mode; msvcrt_heap_alloc calls _callnewh
// on failure when it is set).
#[win32_derive::dllexport(cdecl)]
pub fn __set_new_mode__YAHH_Z(ctx: &mut Context, mode: i32) -> i32 {
    // Wine: MSVCRT_CHECK_PMT(mode == 0 || mode == 1), else EINVAL and -1.
    if mode != 0 && mode != 1 {
        super::set_errno(ctx, super::EINVAL);
        return -1;
    }
    if mode != 0 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_set_new_mode(1): malloc doesn't call the new handler on failure"
        );
    }
    std::mem::replace(&mut state().new_mode, mode)
}

/// _CxxThrowException(object, type): raise the C++ exception 0xE06D7363, noncontinuable, with
/// { 0x19930520, object, type }, for the frames' __CxxFrameHandler to catch. A raw builtin: it
/// redirects control to the first handler (kernel32's SEH dispatcher), as RaiseException does.
// Wine: dlls/msvcrt/cpp.c _CxxThrowException (stdcall; CXX_FRAME_MAGIC_VC6, the object and its
// type; WinRT types aren't modelled here). The signature must read exactly
// `(ctx: &mut Context) -> Cont` for winapi's build.rs to list it as a builtin (issue 0581).
pub fn _CxxThrowException_stdcall(ctx: &mut Context) -> Cont {
    const CXX_EXCEPTION: u32 = 0xe06d_7363;
    const EXCEPTION_NONCONTINUABLE: u32 = 1;
    const CXX_FRAME_MAGIC_VC6: u32 = 0x1993_0520;
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.cpu.regs.eip_context;
    let object = ctx.memory.read::<u32>(esp.wrapping_add(4));
    let ty = ctx.memory.read::<u32>(esp.wrapping_add(8));
    let args = [CXX_FRAME_MAGIC_VC6, object, ty];
    // stdcall: on return the marker address and both arguments are gone.
    match crate::kernel32::dispatch_exception(
        ctx,
        CXX_EXCEPTION,
        EXCEPTION_NONCONTINUABLE,
        &args,
        ret,
        esp.wrapping_add(12),
    ) {
        crate::kernel32::DispatchResult::ContinueHere => {}
        crate::kernel32::DispatchResult::Transfer(target) => ctx.redirect = target,
    }
    Cont(Context::return_from_x86, 0)
}
