#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// `#[win32_derive::dllexport]` and `#[derive(ABIEnum)]` expand to absolute paths
// (`::winapi::trace::Trace`, `::winapi::FromABIParam`...), so that crates outside winapi can
// use them (a game layer providing a DLL's functions); this makes the paths resolve here too.
extern crate self as winapi;

pub mod advapi32;
pub mod avifil32;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod bot;
/// The test bots run natively on x86-64 Linux only (bot.rs).
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub mod bot {
    #[inline]
    pub fn on() -> bool {
        false
    }
    pub fn init() {}
    pub fn wants_frame() -> bool {
        false
    }
    pub fn draws_skipped() -> bool {
        false
    }
    pub fn frame(_: u32, _: u32, _: Option<&[u8]>) {}
    pub fn tick() {}
    pub fn event(_: String) {}
    pub fn note_stub(_: &'static str) {}
    pub fn note_call(_: u32, _: &'static &'static str, _: u32) {}
    pub fn note_return(_: u32) {}
    pub fn note_exit(_: u32, _: u32) {}
    pub fn set_memory(_: *const u8, _: usize) {}
    pub fn failure(_: &str, _: &str) {}
}
pub mod bitmap_format;
pub mod clientsdk;
pub mod com;
pub mod comctl32;
pub mod comdlg32;
pub mod crash;
pub mod crtdll;
pub mod crypt32;
pub mod d3d6;
pub mod d3d8;
pub mod d3d9;
pub mod d3d9_validator;
pub mod d3dim;
// Moved to win32/winapi_d3dx9 (its own crate in the next commit); this keeps the move commit building.
#[path = "../../winapi_d3dx9/src/d3dx9_27/mod.rs"]
pub mod d3dx9_27;
mod data_imports;
pub mod ddraw;
pub mod dinput;
pub mod dinput7;
pub mod dinput8;
mod dllexport;
pub mod dplayx;
pub mod dsdmo;
pub mod dsound;
pub mod dsound8;
pub mod dsound_propset;
pub mod dxdiagn;
pub mod faked;
pub mod faultrep;
pub mod fxhash;
pub mod gdi32;
pub mod gil;
pub mod gl;
pub mod glu32;
pub mod guest;
mod handle;
mod heap;
#[cfg(target_os = "linux")]
pub mod hookbench;
pub mod host_texture;
pub mod idle;
pub mod iids;
pub mod imagehlp;
pub mod imm32;
mod interp;
pub mod iphlpapi;
pub mod kernel32;
mod locked_state;
pub mod memstat;
pub mod mpr;
pub mod msacm32;
pub mod msacm32_adpcm_wine;
pub mod msimg32;
pub mod msvcrt;
pub mod msvfw32;
pub mod netapi32;
pub mod ntdll;
pub mod ole32;
/// The compound file format (structured storage's container), from [MS-CFB].
pub mod ole32_cfb;
pub mod ole32_clip;
mod ole32_inproc;
#[cfg(test)]
mod ole32_inproc_tests;
pub mod ole32_stg;
pub mod oleacc;
pub mod oleaut32;
pub mod opengl32;
pub mod opengl32_core;
pub mod opengl32_ext;
pub mod pace;
mod point;
pub mod powrprof;
pub mod program;
pub mod psapi;
mod ptr;
mod rect;
pub mod region;
mod resample;
pub(crate) mod reserved;
pub mod rpcrt4;
pub mod sdl2;
pub mod setupapi;
pub mod shell32;
pub mod shelllink;
pub mod shfolder;
pub mod shlwapi;
pub mod starcraft;
pub mod storm;
pub(crate) mod stuck;
pub mod tapi32;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod tfork;
pub mod trace;
#[cfg(target_os = "linux")]
pub mod ucdiff;
pub mod urlmon;
pub mod user32;
pub mod uxtheme;
pub mod version;
pub mod webgpu;
pub mod wing32;
pub mod wininet;
pub mod winmm;
pub mod winspool;
pub mod wintrust;
pub mod ws2_32;
pub mod wsock32;
pub mod x3daudio1_1;
pub mod xinput1_3;

/// Import-table DLL names that another winapi module serves: (the DLL's stem, lowercase, as
/// an import names it; the winapi module). tc binds such imports to the module
/// (tc/src/layout.rs winapi_dll), and the deusex-web tools read this list for coverage
/// (tools/catalog/ingest.py winapi_facts, tools/api_coverage.py WINAPI_ALIAS). A version
/// alias is listed when Wine builds the two DLLs to behave alike for every export the module
/// has; exports the module lacks stay missing under either name (an importer's gap is then
/// reported against the module, e.g. d3dx9_27!D3DXCreateMesh for d3dx9_29).
///
/// - sdl264: SDL2's 64-bit Windows build is SDL264.dll.
/// - d3dx9_29, d3dx9_30, d3dx9_31, d3dx9_34, d3dx9_35, d3dx9_41 -> d3dx9_27. Wine builds every
///   d3dx9_NN from dlls/d3dx9_36 with -DD3DX_SDK_VERSION=NN. The code that reads it (wine-12.0-rc1) is:
///   effect.c:4298/4601 (>= 26: DeleteParameterBlock), effect.c:4442/4605 and
///   include/d3dx9effect.h:291/295 (>= 27: SetRawValue), include/d3dx9effect.h:200-206
///   (IID_ID3DXEffect: <= 25, == 26, else), effect.c:6701 and shader.c:457 (<= 36:
///   D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY when compiling HLSL), shader.c:197-199 and
///   shader.c:460 (== 42, == 43, < 42: which compiler), include/d3dx9shader.h:119 (< 43:
///   IID_ID3DXConstantTable) and main.c:31 D3DXCheckVersion (the DLL's own version; winapi
///   has no D3DXCheckVersion, so no alias answers it wrongly). Every one of those gives 29,
///   30, 31, 34 and 35 the same result as 27, as do the thresholds vkd3d applies to the version
///   shader.c:465 passes its HLSL compiler (vkd3d_utils_main.c: > 43, >= 37, <= 39, < 42);
///   d3dx9_27/sdk_version_tests.rs checks the table. 41 differs only where HLSL is compiled:
///   no D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY (> 36), and vkd3d's >= 37 and <= 39
///   rules. winapi compiles no HLSL yet, so nothing
///   reads that today; when D3DXCompileShader (or effect source compilation) lands, it needs
///   the importing DLL's version to pick the flag (tropico4demo imports D3DXCompileShader from
///   d3dx9_41). Wine's spec files give the exports these DLLs share with d3dx9_27.spec the
///   same signatures; the later ones only add exports (D3DXPreprocessShader*,
///   D3DXGetShaderConstantTableEx, D3DXSHMultiply*, ...).
/// - d3dx9_26 -> d3dx9_27 too, though not alike in everything: its IID_ID3DXEffect differs
///   (d3dx9effect.h:202) and its ID3DXEffect vtable lacks SetRawValue, 27's last method. Every
///   other row gives 26 what it gives 27, so the module serves it and picks 26's effect
///   interface itself, from the program's import directories (d3dx9_27/sdk.rs). No builtin is
///   added: other programs' numbering is unchanged.
pub const DLL_ALIASES: &[(&str, &str)] = &[
    ("sdl264", "sdl2"),
    ("d3dx9_26", "d3dx9_27"),
    ("d3dx9_29", "d3dx9_27"),
    ("d3dx9_30", "d3dx9_27"),
    ("d3dx9_31", "d3dx9_27"),
    // Crysis (d3dx9_34, shipped in its DirectX cab) and the UT3 demo (d3dx9_35): Microsoft's
    // copies are not translated, winapi's is far smaller (deusex-web plans/BUNDLED_MS_DLLS.md,
    // bucket 2; issue 0951).
    ("d3dx9_34", "d3dx9_27"),
    ("d3dx9_35", "d3dx9_27"),
    ("d3dx9_41", "d3dx9_27"),
];

/// The winapi module serving an import-table DLL stem (DLL_ALIASES, else the stem itself).
pub fn winapi_dll(stem: &str) -> &str {
    DLL_ALIASES
        .iter()
        .find(|(from, _)| *from == stem)
        .map_or(stem, |(_, to)| *to)
}

/// Functions a program may resolve at runtime with LoadLibrary/GetProcAddress
/// instead of importing statically. The translator reserves a callable address
/// for each of these, so a call through the returned pointer lands somewhere.
///
/// Statically imported functions need no entry here; only add a name when a
/// program is seen looking it up by hand.
pub const DYNAMIC_EXPORTS: &[(&str, &[&str])] = &[
    // The Microsoft C runtime loads user32 on demand to report fatal errors.
    (
        "user32",
        &["MessageBoxA", "GetActiveWindow", "GetLastActivePopup"],
    ),
    // OpenGL drivers load OpenGL and its GDI helpers by name (program layouts opt in with
    // "dynamic opengl32").
    ("opengl32", opengl32::EXPORTS),
    // OpenGL 4.6 core profile, found through wglGetProcAddress (layouts opt in with
    // "dynamic opengl32_core"; a separate list, so other programs' builtins keep their numbers).
    ("opengl32_core", opengl32_core::EXPORTS),
    // OpenGL extensions for the compatibility front end on WebGPU (gl/), found through
    // wglGetProcAddress (layouts opt in with "dynamic opengl32_ext").
    ("opengl32_ext", opengl32_ext::EXPORTS),
    (
        "gdi32",
        &[
            "ChoosePixelFormat",
            "DescribePixelFormat",
            "GetPixelFormat",
            "SetPixelFormat",
            "SwapBuffers",
            // Smacker (smackw32.dll) looks these up by name (strict import gate, StarCraft).
            "CreateDIBSection",
            "SetDIBColorTable",
        ],
    ),
    // DirectSound's COM methods, for programs that create its objects through
    // CoCreateInstance (layouts opt in with "dynamic dsound"; see dsound::new_object).
    ("dsound", dsound::IDirectSound::EXPORTS),
    ("dsound", dsound::IDirectSoundBuffer::EXPORTS),
    // Found with GetProcAddress (Bink's binkw32 asks for DirectSoundCreate), last so the
    // methods' numbering stays.
    ("dsound", &["DirectSoundCreate"]),
    // DirectDraw's COM methods (see com::new_object), for programs that import ddraw.
    ("ddraw", ddraw::IDirectDraw::EXPORTS),
    ("ddraw", ddraw::IDirectDrawSurface::EXPORTS),
    ("ddraw", ddraw::IDirectDrawPalette::EXPORTS),
    ("ddraw", ddraw::IDirectDraw7::EXPORTS),
    ("ddraw", ddraw::IDirectDrawSurface7::EXPORTS),
    // Direct3D 9, D3DX 9's effects, DirectInput 8 and DirectSound 8 (see com::new_object):
    // programs that import d3d9, d3dx9_27 or dinput8 get them; DirectSound 8's interfaces are
    // under "dsound8" (a layout opts in with "dynamic dsound8"), so dsound's numbering stays.
    ("d3d9", d3d9::IDirect3D9::EXPORTS),
    ("d3d9", d3d9::IDirect3DDevice9::EXPORTS),
    ("d3d9", d3d9::IDirect3DSwapChain9::EXPORTS),
    ("d3d9", d3d9::IDirect3DSurface9::EXPORTS),
    ("d3d9", d3d9::IDirect3DVolume9::EXPORTS),
    ("d3d9", d3d9::IDirect3DVertexBuffer9::EXPORTS),
    ("d3d9", d3d9::IDirect3DIndexBuffer9::EXPORTS),
    ("d3d9", d3d9::IDirect3DTexture9::EXPORTS),
    ("d3d9", d3d9::IDirect3DCubeTexture9::EXPORTS),
    ("d3d9", d3d9::IDirect3DVolumeTexture9::EXPORTS),
    ("d3d9", d3d9::IDirect3DVertexDeclaration9::EXPORTS),
    ("d3d9", d3d9::IDirect3DVertexShader9::EXPORTS),
    ("d3d9", d3d9::IDirect3DPixelShader9::EXPORTS),
    ("d3d9", d3d9::IDirect3DStateBlock9::EXPORTS),
    ("d3d9", d3d9::IDirect3DQuery9::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXEffect::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXEffectCompiler::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXBuffer::EXPORTS),
    ("dinput8", dinput8::IDirectInput8::EXPORTS),
    ("dinput8", dinput8::IDirectInputDevice8::EXPORTS),
    ("dsound8", dsound8::IDirectSound8::EXPORTS),
    ("dsound8", dsound8::IDirectSoundBuffer8::EXPORTS),
    ("dsound8", dsound8::IDirectSound3DBuffer::EXPORTS),
    ("dsound8", dsound8::IDirectSound3DListener::EXPORTS),
    ("dsound8", dsound8::IDirectSoundNotify::EXPORTS),
    // DirectSound's standard effects (dsdmo.rs), the DMOs SetFX makes: under "dsdmo" (a layout
    // opts in with "dynamic dsdmo"), a DLL name of its own so no program's builtins renumber.
    ("dsdmo", dsdmo::IMediaObject::EXPORTS),
    ("dsdmo", dsdmo::IMediaObjectInPlace::EXPORTS),
    ("dsdmo", dsdmo::IDirectSoundFX::EXPORTS),
    ("dsdmo", dsdmo::IDirectSoundFXI3DL2Reverb::EXPORTS),
    // The factories, for programs that load d3d9.dll or dinput8.dll by name and look them up
    // (Halo; layouts opt in with "dynamic d3d9", "dynamic dinput8"). A program that imports
    // these DLLs imports the factory too, so its builtins keep their numbering. DirectSoundCreate8
    // is not here: dsound's importers (most of the other games) would gain a name and renumber;
    // a program that needs it lists it in a layer file (halo/halo.layer).
    ("d3d9", &["Direct3DCreate9"]),
    ("dinput8", &["DirectInput8Create"]),
    // DirectDraw 4 and Direct3D 3 (DirectX 6) on the Direct3D 9 device (d3d6.rs): their COM
    // methods under the pseudo-DLL "d3d6", which a layout opts into with "dynamic d3d6", so
    // ddraw's importers keep their builtin numbering. The factories (d3d6::DirectDrawCreate,
    // DirectDrawEnumerateA) are named in a program's layer file as ddraw's.
    ("d3d6", d3d6::IDirectDraw::EXPORTS),
    ("d3d6", d3d6::IDirectDraw4::EXPORTS),
    ("d3d6", d3d6::IDirectDrawSurface4::EXPORTS),
    ("d3d6", d3d6::IDirectDrawPalette::EXPORTS),
    ("d3d6", d3d6::IDirectDrawClipper::EXPORTS),
    ("d3d6", d3d6::IDirectDrawGammaControl::EXPORTS),
    ("d3d6", d3d6::IDirect3D3::EXPORTS),
    ("d3d6", d3d6::IDirect3DDevice3::EXPORTS),
    ("d3d6", d3d6::IDirect3DViewport3::EXPORTS),
    ("d3d6", d3d6::IDirect3DTexture2::EXPORTS),
    ("d3d6", d3d6::IDirect3DVertexBuffer::EXPORTS),
    ("d3d6", d3d6::IDirect3DMaterial3::EXPORTS),
    ("d3d6", d3d6::IDirect3DLight::EXPORTS),
    // Direct3D 3 and 5 on crate::ddraw's surfaces (d3dim.rs): their COM methods under the
    // pseudo-DLL "d3dim", which a layout opts into with "dynamic d3dim" (a DLL name of its own,
    // so no other program's builtins renumber).
    ("d3dim", d3dim::IDirect3D::EXPORTS),
    ("d3dim", d3dim::IDirect3D2::EXPORTS),
    ("d3dim", d3dim::IDirect3D3::EXPORTS),
    ("d3dim", d3dim::IDirect3DDevice::EXPORTS),
    ("d3dim", d3dim::IDirect3DDevice2::EXPORTS),
    ("d3dim", d3dim::IDirect3DExecuteBuffer::EXPORTS),
    ("d3dim", d3dim::IDirect3DViewport3::EXPORTS),
    ("d3dim", d3dim::IDirect3DMaterial::EXPORTS),
    ("d3dim", d3dim::IDirect3DMaterial2::EXPORTS),
    ("d3dim", d3dim::IDirect3DMaterial3::EXPORTS),
    ("d3dim", d3dim::IDirect3DLight::EXPORTS),
    ("d3dim", d3dim::IDirect3DTexture::EXPORTS),
    ("d3dim", d3dim::IDirect3DTexture2::EXPORTS),
    ("d3dim", d3dim::IDirect3DDevice3::EXPORTS),
    // dsound's class objects (DllGetClassObject; dsound8.rs), under the opt-in "dsound8" and
    // last, so no program's builtins renumber.
    ("dsound8", dsound8::IClassFactory::EXPORTS),
    // The DxDiag provider's interfaces (CoCreateInstance(CLSID_DxDiagProvider); Halo), for a
    // layout that opts in with "dynamic dxdiagn".
    ("dxdiagn", dxdiagn::IDxDiagProvider::EXPORTS),
    ("dxdiagn", dxdiagn::IDxDiagContainer::EXPORTS),
    // The stub shader validator (d3d9's Direct3DShaderValidatorCreate9), opt-in.
    (
        "d3d9_validator",
        d3d9_validator::IDirect3DShaderValidator9::EXPORTS,
    ),
    // DirectSound buffers' IKsPropertySet (no property sets), opt-in.
    ("dsound_propset", dsound_propset::IKsPropertySet::EXPORTS),
    // IStream and ILockBytes on an HGLOBAL (ole32's CreateStreamOnHGlobal,
    // CreateILockBytesOnHGlobal; ole32_stg.rs), opt-in with "dynamic ole32_stg".
    ("ole32_stg", ole32_stg::IStream::EXPORTS),
    ("ole32_stg", ole32_stg::ILockBytes::EXPORTS),
    // IStorage, its IStream and IEnumSTATSTG (StgCreateDocfile, StgOpenStorage...;
    // ole32_stg/storage.rs), the same opt-in.
    ("ole32_stg", ole32_stg::IStorage::EXPORTS),
    ("ole32_stg", ole32_stg::StgStream::EXPORTS),
    ("ole32_stg", ole32_stg::IEnumSTATSTG::EXPORTS),
    // OleGetClipboard's IDataObject (ole32_clip.rs), opt-in with "dynamic ole32_clip".
    ("ole32_clip", ole32_clip::IDataObject::EXPORTS),
    ("ole32_clip", ole32_clip::IEnumFORMATETC::EXPORTS),
    // WinG (wing32.rs), which programs load by name (Smacker's SMACKW32.DLL does), opt-in with
    // "dynamic wing32": a separate DLL name, so no other program's builtins renumber.
    ("wing32", wing32::EXPORTS),
    // d3dx9_27's ID3DXConstantTable (D3DXGetShaderConstantTable). Its place in this list doesn't
    // matter for numbering: tc numbers a program's builtins in sorted name order (layout.rs), so
    // every d3dx9_27 importer gains these 27 and its later builtins shift. Only a separate DLL
    // name (as opengl32_core or d3d9_validator below) leaves other programs' numbers alone.
    ("d3dx9_27", d3dx9_27::ID3DXConstantTable::EXPORTS),
    // d3dx9_27's ID3DXMesh, ID3DXFont, ID3DXLine, ID3DXRenderToSurface and ID3DXEffectPool (the
    // objects of D3DXCreateMesh/Box/..., D3DXCreateFont*, D3DXCreateLine,
    // D3DXCreateRenderToSurface, D3DXCreateEffectPool). As above, every d3dx9_27 importer gains
    // these builtins.
    ("d3dx9_27", d3dx9_27::ID3DXMesh::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXFont::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXLine::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXRenderToSurface::EXPORTS),
    ("d3dx9_27", d3dx9_27::ID3DXEffectPool::EXPORTS),
    // DirectPlay's and DirectPlayLobby's COM methods and class objects (dplayx.rs), last, so no
    // program's builtins renumber.
    ("dplayx", dplayx::IDirectPlay::EXPORTS),
    ("dplayx", dplayx::IDirectPlay2A::EXPORTS),
    ("dplayx", dplayx::IDirectPlay2::EXPORTS),
    ("dplayx", dplayx::IDirectPlay3A::EXPORTS),
    ("dplayx", dplayx::IDirectPlay3::EXPORTS),
    ("dplayx", dplayx::IDirectPlay4A::EXPORTS),
    ("dplayx", dplayx::IDirectPlay4::EXPORTS),
    ("dplayx", dplayx::IDirectPlayLobby3::EXPORTS),
    ("dplayx", dplayx::IDirectPlayLobby3A::EXPORTS),
    ("dplayx", dplayx::IClassFactory::EXPORTS),
    // The shell link object's interfaces (CoCreateInstance(CLSID_ShellLink); shelllink.rs), for a
    // layout that opts in with "dynamic shelllink": a DLL name of its own, so no shell32
    // importer's builtins renumber.
    ("shelllink", shelllink::IShellLinkA::EXPORTS),
    ("shelllink", shelllink::IShellLinkW::EXPORTS),
    ("shelllink", shelllink::IPersistFile::EXPORTS),
    // Direct3D 8 on the Direct3D 9 device (d3d8/): its interfaces' methods and the factory, for
    // programs that import d3d8 or load it by name (layouts opt in with "dynamic d3d8"). Last,
    // so no other program's builtins renumber.
    ("d3d8", d3d8::IDirect3D8::EXPORTS),
    ("d3d8", d3d8::IDirect3DDevice8::EXPORTS),
    ("d3d8", d3d8::IDirect3DSwapChain8::EXPORTS),
    ("d3d8", d3d8::IDirect3DSurface8::EXPORTS),
    ("d3d8", d3d8::IDirect3DVolume8::EXPORTS),
    ("d3d8", d3d8::IDirect3DVertexBuffer8::EXPORTS),
    ("d3d8", d3d8::IDirect3DIndexBuffer8::EXPORTS),
    ("d3d8", d3d8::IDirect3DTexture8::EXPORTS),
    ("d3d8", d3d8::IDirect3DCubeTexture8::EXPORTS),
    ("d3d8", d3d8::IDirect3DVolumeTexture8::EXPORTS),
    (
        "d3d8",
        &[
            "Direct3DCreate8",
            "DebugSetMute",
            "ValidateVertexShader",
            "ValidatePixelShader",
            "D3D8GetSWInfo",
        ],
    ),
    // DirectDraw's other interfaces (IDirectDraw2, 4; IDirectDrawSurface2, 3, 4; the clipper,
    // the gamma control) and DirectDrawCreateClipper, last, so no program's builtins renumber.
    ("ddraw", ddraw::IDirectDraw2::EXPORTS),
    ("ddraw", ddraw::IDirectDraw4::EXPORTS),
    ("ddraw", ddraw::IDirectDrawSurface2::EXPORTS),
    ("ddraw", ddraw::IDirectDrawSurface3::EXPORTS),
    ("ddraw", ddraw::IDirectDrawSurface4::EXPORTS),
    ("ddraw", ddraw::IDirectDrawClipper::EXPORTS),
    ("ddraw", ddraw::IDirectDrawGammaControl::EXPORTS),
    ("ddraw", &["DirectDrawCreateClipper"]),
    ("ddraw", &["GetSurfaceFromDC"]),
    // IDirectInput7 (dinput7.rs; DirectInputCreateEx's object), under the opt-in pseudo-DLL
    // "dinput7" ("dynamic dinput7"), last, so no program's builtins renumber.
    ("dinput7", dinput7::IDirectInput7::EXPORTS),
    // The exclusive-mode window procedure SetCooperativeLevel(DDSCL_EXCLUSIVE) subclasses the
    // window with (ddraw/focus_window.rs; not a Windows export: it gives the procedure an
    // address). ddraw's importers renumber (tc sorts by name); d3d6's layouts gain it too.
    ("ddraw", &["DDrawWindowProc"]),
    ("d3d6", &["DDrawWindowProc"]),
];

// Out-of-tree builtin modules (doc/extern-builtins.md): `ext::<dll>` and EXTERN_EXPORTS, from
// the glue build.rs generates for this checkout's setting (empty without one).
include!(concat!(env!("OUT_DIR"), "/extern_builtins.rs"));

/// After every builtin (the dllexport wrapper's end): THESEUS_UCSNAP's sampling of real states
/// for the differential test (ucdiff.rs); one relaxed load when off. Also where a thread that
/// another one terminated stops (one more load when none was).
#[inline(always)]
pub fn ucsnap(ctx: &mut runtime::Context, return_addr: u32) {
    kernel32::flush_last_error(ctx);
    // A thread another one terminated (TerminateThread) runs none of its code again.
    kernel32::stop_if_terminated();
    #[cfg(target_os = "linux")]
    if ucdiff::SNAP_ON.load(std::sync::atomic::Ordering::Relaxed) {
        ucdiff::snap(ctx, return_addr);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (ctx, return_addr);
}

/// Every dll's dynamic exports: DYNAMIC_EXPORTS, then the extern modules' (whose functions may
/// repeat names of DYNAMIC_EXPORTS: an extern module standing in for a winapi DLL).
pub fn dynamic_exports() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    DYNAMIC_EXPORTS.iter().chain(EXTERN_EXPORTS).copied()
}

/// Whether an extern module provides `dll`'s `func`; then it is the builtin, ahead of winapi's
/// own (`winapi::ext::<dll>::<func>`).
pub fn is_extern_export(dll: &str, func: &str) -> bool {
    EXTERN_EXPORTS
        .iter()
        .any(|(d, funcs)| *d == dll && funcs.contains(&func))
}

// Every builtin with what its body is (`EXPORT_KINDS`), from build.rs.
include!(concat!(env!("OUT_DIR"), "/export_kinds.rs"));
// Every builtin with its entry (`BUILTIN_TABLE`), from build.rs: only for hosts that load
// programs at run time (win32/pe-interp), so a translated program doesn't link all of them.
// Unit tests have it too: the wtrace replay (wtrace_replay.rs) calls builtins by name.
#[cfg(any(test, feature = "builtin-table"))]
include!(concat!(env!("OUT_DIR"), "/builtin_table.rs"));

/// What a builtin's body is (`EXPORT_KINDS`; the `<func>_STUB` constant `#[dllexport]` emits
/// beside each function, see win32-derive's `stub_kind`).
pub mod stub_kind {
    /// Implemented.
    pub const NONE: u8 = 0;
    /// The whole body is `todo!`, `unimplemented!` or `panic!`.
    pub const TODO: u8 = 1;
    /// The whole body is `unimplemented_call!` (fails with ERROR_CALL_NOT_IMPLEMENTED).
    pub const FAILS: u8 = 2;
    /// Marked `#[dllexport(stub)]`: logs and returns success without doing the work.
    pub const EXPLICIT: u8 = 3;
    /// `todo!` or `unimplemented!` on some path of an otherwise implemented body.
    pub const PARTIAL_TODO: u8 = 4;
    /// `stub!` (log and return a value) on some path of an otherwise implemented body.
    pub const PARTIAL_STUB: u8 = 5;
    /// `panic!` on some path of an otherwise implemented body.
    pub const PARTIAL_PANIC: u8 = 6;
    /// The body ignores all of its arguments (`this` included) and returns a constant, without a
    /// stub macro: accepts the call and does nothing (DirectSound 3D's methods before they were
    /// implemented). Logging, `if tracing() { .. }` blocks and forwarding branches
    /// (`if gl::active() { ..; return; }`, counted only when the call falls through) are set
    /// aside first (win32-derive ignores_args). A heuristic: counted (faked.rs).
    pub const IGNORES: u8 = 7;
    /// IGNORES returning a failure code (E_NOTIMPL...): the program sees the refusal.
    pub const IGNORES_FAILS: u8 = 8;

    /// A short name for reports.
    pub fn name(kind: u8) -> &'static str {
        match kind {
            NONE => "implemented",
            TODO => "todo",
            FAILS => "fails",
            EXPLICIT => "stub",
            PARTIAL_TODO => "partial-todo",
            PARTIAL_STUB => "partial-stub",
            PARTIAL_PANIC => "partial-panic",
            IGNORES => "ignores",
            IGNORES_FAILS => "ignores-fails",
            _ => "?",
        }
    }

    /// A function that isn't implemented at all (the whole body is a stub): what tc
    /// --strict-stubs treats as missing. A function with a stub on one path only isn't.
    pub fn is_whole_stub(kind: u8) -> bool {
        matches!(kind, TODO | FAILS | EXPLICIT)
    }
}

#[cfg(test)]
mod bad_input_tests;
#[cfg(test)]
mod wtrace_replay;
#[cfg(test)]
mod export_kinds_tests {
    /// Every `#[win32_derive::dllexport]` function is in EXPORT_KINDS (and so in BUILTIN_TABLE
    /// and GetProcAddress's view). Issue 171: a comment between the attribute and `pub fn` hid
    /// glFogfv and IDirectInputDevice::Acquire from build.rs's scan. This scan is a different
    /// one: line by line, the first line after the attribute that isn't another attribute, a
    /// comment or blank names the function.
    #[test]
    fn every_dllexport_is_listed() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![src.clone()];
        let mut missing = vec![];
        let mut seen = 0;
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap();
                let top = rel
                    .iter()
                    .next()
                    .unwrap()
                    .to_string_lossy()
                    .replace(".rs", "");
                let text = std::fs::read_to_string(&p).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                for (i, l) in lines.iter().enumerate() {
                    if !l.trim_start().starts_with("#[win32_derive::dllexport") {
                        continue;
                    }
                    let Some(def) = lines[i + 1..]
                        .iter()
                        .map(|l| l.trim())
                        .find(|l| !l.is_empty() && !l.starts_with("#[") && !l.starts_with("//"))
                    else {
                        continue;
                    };
                    let Some(name) = def
                        .split("fn ")
                        .nth(1)
                        .and_then(|r| r.split(|c: char| c == '(' || c == '<').next())
                    else {
                        continue;
                    };
                    seen += 1;
                    let listed = super::EXPORT_KINDS.iter().any(|(k, _)| {
                        k.starts_with(&format!("{top}::")) && k.ends_with(&format!("::{name}"))
                    });
                    if !listed {
                        missing.push(format!("{}:{} {name}", rel.display(), i + 1));
                    }
                }
            }
        }
        assert!(seen > 500, "scanned only {seen} builtins");
        assert!(
            missing.is_empty(),
            "builtins missing from EXPORT_KINDS: {missing:#?}"
        );
    }
}

/// The stub kind of a builtin ("dll::func", or "dll::Interface::Method"), if winapi has it.
pub fn export_kind(key: &str) -> Option<u8> {
    EXPORT_KINDS
        .binary_search_by(|(k, _)| (*k).cmp(key))
        .ok()
        .map(|i| EXPORT_KINDS[i].1)
}

/// The builtins whose whole body is a stub (`stub_kind::is_whole_stub`), with their kind.
pub fn stub_exports() -> impl Iterator<Item = (&'static str, u8)> {
    EXPORT_KINDS
        .iter()
        .copied()
        .filter(|(_, k)| stub_kind::is_whole_stub(*k))
}

pub use data_imports::{DATA_EXPORTS, is_data_export};
#[cfg(feature = "x64")]
pub use dllexport::win64_home;
pub use dllexport::{ABIReturn, FromABIParam};
pub use handle::{HANDLE, Handles};
// The type of the public `kernel32::State::process_heap` (com::new_object allocates from it).
pub use heap::Heap;
pub use point::POINT;
pub use ptr::Ptr;
pub use rect::RECT;

/// Keeps its contents when winapi is built with the x64 feature, and drops them otherwise.
/// `#[dllexport]` wraps each function's Win64 wrapper in it, so whether the wrapper exists is
/// decided by winapi's feature in every crate the attribute is used in (a `#[cfg(feature)]` in
/// the expansion would be evaluated in the using crate, which would need an `x64` feature of
/// its own, kept in step with winapi's).
#[cfg(feature = "x64")]
#[doc(hidden)]
#[macro_export]
macro_rules! __win64 {
    ($($item:tt)*) => { $($item)* };
}
#[cfg(not(feature = "x64"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __win64 {
    ($($item:tt)*) => {};
}

/// A builtin that does nothing because Wine does nothing there either (a conformant no-op, not
/// a gap): `crate::wine_noop!("dlls/ddraw/ddraw.c ddraw7_Compact")`, the Wine source file and
/// function it matches. win32-derive refuses it without one, and its silent-stub check
/// (IGNORES) doesn't count the body. Never for a body that does less than Wine: that's
/// faked!.
#[macro_export]
macro_rules! wine_noop {
    ($cite:literal) => {};
}

macro_rules! stub {
    ($arg:expr) => {{
        log::warn!("stub: using {:?}", $arg);
        {
            static SITE: $crate::faked::Site = $crate::faked::Site::new(
                "stub",
                module_path!(),
                concat!("stub ", file!(), ": ", stringify!($arg)),
            );
            $crate::faked::hit(&SITE);
        }
        $arg
    }};
}
/// A function winapi doesn't implement: report the call (the first few times, then at powers
/// of two), set ERROR_CALL_NOT_IMPLEMENTED and return `ret`, the function's failure value.
macro_rules! unimplemented_call {
    ($name:expr, $ret:expr $(, $arg:expr)*) => {{
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 4 || n.is_power_of_two() {
            let args: &[u32] = &[$($arg),*];
            log::warn!(
                "unimplemented: {}({}) fails with {:#x} (call {})",
                $name,
                args.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>().join(", "),
                $ret,
                n + 1
            );
        }
        {
            static SITE: $crate::faked::Site =
                $crate::faked::Site::new("unimplemented", module_path!(), $name);
            $crate::faked::hit(&SITE);
        }
        crate::kernel32::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
        $ret
    }};
}
use runtime::{CPU, Context, EXEData, Mappings, Memory, Regs};
pub(crate) use stub;
pub(crate) use unimplemented_call;

/// 64-bit code's stack pointer (the low half: guest memory is below 4 GB). Only for
/// `ctx.cpu.long_mode()`, which is never true without the x64 feature.
#[inline(always)]
pub(crate) fn rsp(ctx: &Context) -> u32 {
    #[cfg(feature = "x64")]
    return ctx.cpu64.regs.rsp as u32;
    #[cfg(not(feature = "x64"))]
    {
        let _ = ctx;
        unreachable!()
    }
}

pub fn load(exe: &EXEData) -> Context {
    load_bits(exe, false)
}

/// `load` for a 64-bit (x86-64) program: 64-bit registers, stack and TEB (see x64/PLAN.md).
#[cfg(feature = "x64")]
pub fn load_x64(exe: &EXEData) -> Context {
    load_bits(exe, true)
}

/// With runtime's guest-dynamic, size the guest from the page's THESEUS_WASM_INITIAL (the wasm
/// memory's initial size, web/host.ts) before the guest memory is made. Otherwise nothing.
pub(crate) fn init_guest_size() {
    if runtime::GUEST_DYNAMIC {
        runtime::init_guest_size(
            host::env_var("THESEUS_WASM_INITIAL").and_then(|v| v.parse().ok()),
        );
    }
}

fn load_bits(exe: &EXEData, long_mode: bool) -> Context {
    host::init();
    runtime::set_tsc_source(|| host::host().time_ns());
    runtime::set_divide_error_hook(kernel32::seh_divide_error);
    crate::trace::init(&host::trace_spec());

    // Room for the program's image, its heaps and the flat pool games of this
    // era carve out for themselves.
    init_guest_size();
    let memory_size = (256 << 20).min(runtime::guest_size());
    let mut memory = Memory::leak_new(memory_size);

    kernel32::init_state(exe.image_base, exe.resources.clone());

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    mappings.set_limit(memory_size);
    (exe.init)(&mut regs, &mut memory, &mut mappings);
    crash::install();

    let mut lock = kernel32::lock();
    // The mappings the program declared have to reach the state, or every
    // later allocation hands out addresses the program is already using.
    *kernel32::mappings() = mappings;
    let mut ctx = Context::new(
        CPU::default(),
        lock.objects
            .add(kernel32::Object::thread(1, false))
            .to_raw(),
        1,
        memory,
        // The single exe's blocks with the reserved builtins (reserved.rs), as program::run's.
        Box::leak(reserved::with_reserved(exe.blocks.to_vec()).into_boxed_slice()),
        exe.funcs,
    );
    runtime::interrupt::set_max_depth(crate::program::max_call_depth());
    interp::configure();
    interp::register_exe(&ctx.memory, exe.image_base);
    ctx.cpu.regs = regs;
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    lock.init_process(&mut ctx);
    drop(lock);
    #[cfg(feature = "x64")]
    data_imports::bind(&mut ctx);
    ctx
}

pub fn start(ctx: &mut Context, exe: &EXEData) {
    assert!(!ctx.cpu.real_mode);
    crash::set_context(ctx);
    stuck::start();
    runtime::interrupt::set_spin_hook(|| {
        crate::trace::note_spin();
        gil::yield_now();
    });
    kernel32::init_static_tls(ctx, &[exe.image_base]);
    kernel32::run_tls_callbacks(ctx, 1); // DLL_PROCESS_ATTACH
    ctx.call_guest(exe.entry_point, &[]);
    // TODO: per Windows, we need to join any spawned threads here.
}

/// `run` for a 64-bit program (its main.rs calls this instead of `run`).
#[cfg(feature = "x64")]
pub fn run_x64(exe: &EXEData) {
    let mut ctx = load_x64(exe);
    start(&mut ctx, exe);
}

pub fn run(exe: &EXEData) {
    let mut ctx = load(exe);
    start(&mut ctx, exe);
}

/// Unit tests that call builtins' wrappers: a thread context over a small guest memory, whose
/// only code is a return address (`RET`) for the wrappers to jump to.
#[cfg(test)]
pub(crate) mod test_util {
    use runtime::{CPU, Cont, ContFn, Context, Memory};

    pub const RET: u32 = 0x1000;
    /// The initial stack pointer: the stack grows down from here.
    pub const STACK: u32 = 0x8000;

    fn ret(_ctx: &mut Context) -> Cont {
        Cont(ret, 0)
    }

    /// Guest callbacks for tests: each runs the thread's ON_CALLBACK with its address and the
    /// first five stack slots above the return address, then returns as its convention does.
    /// The set is complete, so branches never add to it (issue 0761: the callbacks each branch
    /// added here conflicted four times in one night): CALLBACK_0 ..= CALLBACK_8 are stdcall
    /// callbacks of that many arguments (they pop them), CALLBACK_C is a cdecl one (it pops only
    /// its return address), and CALLBACK_A and CALLBACK_B are two distinct stdcall callbacks of
    /// five arguments (as LPTIMECALLBACK), for tests that tell two callbacks apart. Their
    /// addresses come from callback_addr, below.
    pub const CALLBACK_A: u32 = 0x1100;
    pub const CALLBACK_B: u32 = 0x1200;
    pub const CALLBACK_C: u32 = 0x1400;
    pub const CALLBACK_0: u32 = callback_addr(0);
    pub const CALLBACK_1: u32 = callback_addr(1);
    pub const CALLBACK_2: u32 = callback_addr(2);
    pub const CALLBACK_3: u32 = callback_addr(3);
    pub const CALLBACK_4: u32 = callback_addr(4);
    pub const CALLBACK_5: u32 = callback_addr(5);
    pub const CALLBACK_6: u32 = callback_addr(6);
    pub const CALLBACK_7: u32 = callback_addr(7);
    pub const CALLBACK_8: u32 = callback_addr(8);
    /// The address of the stdcall callback of `n` arguments. 4, 1 and 3 keep the addresses they
    /// had before the set was made complete (0x1300, 0x1500, 0x1600); the rest are 0x2000 + n
    /// pages of 0x100.
    pub const fn callback_addr(n: u32) -> u32 {
        match n {
            4 => 0x1300,
            1 => 0x1500,
            3 => 0x1600,
            _ => 0x2000 + n * 0x100,
        }
    }
    pub type OnCallback = Box<dyn FnMut(&mut Context, u32, [u32; 5])>;
    thread_local! {
        pub static ON_CALLBACK: std::cell::RefCell<Option<OnCallback>> =
            const { std::cell::RefCell::new(None) };
    }
    fn callback_n(ctx: &mut Context, addr: u32, nargs: u32) -> Cont {
        let esp = ctx.cpu.regs.esp;
        let args = std::array::from_fn(|i| ctx.memory.read::<u32>(esp + 4 + 4 * i as u32));
        let mut f = ON_CALLBACK.with(|c| c.borrow_mut().take());
        if let Some(f) = f.as_mut() {
            f(ctx, addr, args);
        }
        ON_CALLBACK.with(|c| *c.borrow_mut() = f);
        ctx.cpu.regs.esp += 4 + 4 * nargs; // the return address (to the host) and the arguments
        Cont(ret, 0)
    }
    /// The callback at ADDR, popping NARGS arguments.
    fn callback_at<const ADDR: u32, const NARGS: u32>(ctx: &mut Context) -> Cont {
        callback_n(ctx, ADDR, NARGS)
    }
    fn return_from_x86(ctx: &mut Context) -> Cont {
        ctx.return_from_x86()
    }
    /// In address order, as the code map's binary-search fallback needs (issue 0767).
    static BLOCKS: [(u32, ContFn); 14] = [
        (RET, ret),
        (CALLBACK_A, callback_at::<CALLBACK_A, 5>),
        (CALLBACK_B, callback_at::<CALLBACK_B, 5>),
        (CALLBACK_4, callback_at::<CALLBACK_4, 4>),
        (CALLBACK_C, callback_at::<CALLBACK_C, 0>),
        (CALLBACK_1, callback_at::<CALLBACK_1, 1>),
        (CALLBACK_3, callback_at::<CALLBACK_3, 3>),
        (CALLBACK_0, callback_at::<CALLBACK_0, 0>),
        (CALLBACK_2, callback_at::<CALLBACK_2, 2>),
        (CALLBACK_5, callback_at::<CALLBACK_5, 5>),
        (CALLBACK_6, callback_at::<CALLBACK_6, 6>),
        (CALLBACK_7, callback_at::<CALLBACK_7, 7>),
        (CALLBACK_8, callback_at::<CALLBACK_8, 8>),
        // Where host::call_guest's calls return to (as a program's code map has it): function
        // mode's enter_func looks the return address up.
        (runtime::RETURN_FROM_X86_ADDR32, return_from_x86),
    ];

    #[test]
    fn callbacks_are_distinct_and_pop_their_arguments() {
        let addrs: Vec<u32> = BLOCKS.iter().map(|b| b.0).collect();
        // Strictly increasing: in address order (issue 0767) and no two at one address.
        assert!(
            addrs.windows(2).all(|w| w[0] < w[1]),
            "BLOCKS not in strictly increasing address order: {addrs:x?}"
        );
        for n in 0..=8u32 {
            let mut ctx = context();
            push_call(&mut ctx, &[1, 2, 3, 4, 5, 6, 7, 8][..n as usize]);
            let before = ctx.cpu.regs.esp;
            let (_, f) = BLOCKS.iter().find(|b| b.0 == callback_addr(n)).unwrap();
            f(&mut ctx);
            assert_eq!(ctx.cpu.regs.esp, before + 4 + 4 * n, "CALLBACK_{n}");
        }
        let mut ctx = context();
        push_call(&mut ctx, &[1, 2]);
        let before = ctx.cpu.regs.esp;
        let (_, f) = BLOCKS.iter().find(|b| b.0 == CALLBACK_C).unwrap();
        f(&mut ctx);
        assert_eq!(
            ctx.cpu.regs.esp,
            before + 4,
            "CALLBACK_C pops only its return address"
        );
    }

    pub fn context() -> Context {
        context_with(0x10000)
    }

    /// `context()` with `size` bytes of guest memory: past 0x10000, an address isn't taken for
    /// an atom or a resource id (MAKEINTATOM) by the functions that take either. (The same as
    /// main's context_with; both names are in use.)
    pub fn context_of(size: usize) -> Context {
        context_with(size)
    }

    /// context() over `size` bytes of guest memory (tests whose builtins allocate more, such as
    /// the wtrace replay's DirectDraw and Direct3D objects).
    pub fn context_with(size: usize) -> Context {
        // Builtins may reach the host (winmm's timers read its clock): headless, with SDL's
        // dummy drivers, so a test never opens a window or audio device on the desktop.
        static HEADLESS: std::sync::Once = std::sync::Once::new();
        HEADLESS.call_once(|| unsafe {
            envvar::set_var("THESEUS_HEADLESS", "1");
            std::env::set_var("SDL_VIDEODRIVER", "dummy");
            std::env::set_var("SDL_AUDIODRIVER", "dummy");
        });
        crate::trace::init("");
        let mut mem = Memory::leak_new(size);
        mem.null_page = false;
        let mut ctx = Context::new(CPU::default(), 0, 1, mem, &BLOCKS, &[]);
        ctx.cpu.regs.esp = STACK;
        ctx
    }

    /// Run `f` in a test process of its own, this test (`test`: its path, as
    /// `concat!(module_path!(), "::name")` gives it) alone in it: for tests of global state
    /// (user32's window and input, d3d9's device, dsound's buffers) or of code that reaches the
    /// host, which belongs to the first thread that used it (SDL is single-threaded), where the
    /// other tests' threads would interfere. Headless, as context().
    pub fn in_own_process(test: &str, f: impl FnOnce()) {
        in_own_process_output(test, f);
    }

    /// in_own_process, returning the child's output (stdout then stderr; empty in the child).
    pub fn in_own_process_output(test: &str, f: impl FnOnce()) -> String {
        const VAR: &str = "THESEUS_OWN_PROCESS_TEST";
        let test = test.strip_prefix("winapi::").unwrap_or(test);
        if envvar::var(VAR).as_deref() == Ok(test) {
            // A bounded wait: a child that hangs (a guest callback popping the wrong number
            // of arguments loops forever) ends itself and fails the test instead of holding a
            // build slot.
            // THESEUS_OWN_PROCESS_TIMEOUT: the limit in seconds (300; 0 for none), for a
            // loaded host.
            let secs = envvar::var("THESEUS_OWN_PROCESS_TIMEOUT")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(300);
            if secs != 0 {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(secs));
                    eprintln!("in_own_process: test still running after {secs} s, aborting");
                    std::process::abort();
                });
            }
            f();
            return String::new();
        }
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        // The child reads UTSUSHI_X before THESEUS_X (envvar): an exported UTSUSHI_X mustn't
        // shadow what's set here.
        for (k, v) in [(VAR, test), ("THESEUS_HEADLESS", "1")] {
            for other in envvar::other_names(k) {
                cmd.env_remove(other);
            }
            cmd.env(k, v);
        }
        let out = cmd
            .args([test, "--exact", "--test-threads=1", "--nocapture"])
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{test}, in its own process:\n{text}"
        );
        text
    }

    /// Push a stdcall/cdecl call's arguments (in order) and the return address, as a caller
    /// would before jumping to the builtin.
    pub fn push_call(ctx: &mut Context, args: &[u32]) {
        for &a in args.iter().rev() {
            ctx.cpu.regs.esp -= 4;
            ctx.memory.write::<u32>(ctx.cpu.regs.esp, a);
        }
        ctx.cpu.regs.esp -= 4;
        ctx.memory.write::<u32>(ctx.cpu.regs.esp, RET);
    }
}
