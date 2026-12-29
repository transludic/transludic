//! `winapi` as its users name it (tc, pe-interp, the generated program crates, build-wasm.sh): the
//! core package (win32/winapi) re-exported whole, the split-out DLL crates' modules beside it
//! (win32/winapi_d3dx9: `d3dx9_27`; win32/winapi_misc: oleaut32, version and the other small
//! leaf DLLs), and the registries that list builtins of every crate
//! (deusex-web traces/winsplit/DESIGN.md). Its items shadow the core's of the same name.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// win32/winapi_compat: wing32/storm/starcraft.
pub use compat_leaf::{starcraft, storm, wing32};
pub use d3dx9::d3dx9_27;
// win32/winapi_dsound: dsound/dsound8/dsound_propset/dsdmo (crate split X3).
pub use dsound_leaf::{dsdmo, dsound, dsound_propset, dsound8};
// win32/winapi_dx_legacy: dinput/dinput7/dinput8/dplayx/shelllink (crate split X2).
pub use dx_legacy::{dinput, dinput7, dinput8, dplayx, shelllink};
// win32/winapi_misc: the small leaf DLLs (crate split X1).
pub use misc::{
    avifil32, avrt, bcrypt, clientsdk, comctl32, comdlg32, crtdll, crypt32, dbghelp, faultrep,
    gdiplus, imagehlp, iphlpapi, mapi32, mpr, msacm32, msacm32_adpcm_wine, mscoree, msvfw32,
    netapi32, oleacc, oleaut32, pdh, powrprof, rpcrt4, setupapi, shcore, shfolder, shlwapi,
    shlwapi_stream, tapi32, urlmon, uxtheme, version, winhttp, wininet, winspool, wintrust,
    wmvcore, wnaspi32, wtsapi32, x3daudio1_1, xinput1_3, xinput1_4,
};
// win32/winapi_msvcrt: msvcrt (crate split X5).
pub use msvcrt_leaf::msvcrt;
#[cfg(all(feature = "vulkan", not(target_family = "wasm")))]
pub use vulkan_1;
// win32/winapi_winmm: winmm (crate split X5).
pub use winapi_core::*;
pub use winmm_leaf::winmm;

/// Register hooks and COM class factories owned by split-out leaf crates.
/// Called once before any guest code runs (`program::run`, `load`, `load_x64`) and by facade tests.
pub fn install_leaf_hooks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        compat_leaf::register_hooks();
        dsound_leaf::register_hooks();
        dx_legacy::register_hooks();
        msvcrt_leaf::register_hooks();
        winmm_leaf::register_hooks();
    });
}

/// Program loader/runner: installs leaf-crate hooks before delegating to the core.
pub mod program {
    pub use winapi_core::program::*;

    pub fn run(
        exe: &'static runtime::ModuleData,
        dlls: &[&'static runtime::ModuleData],
        builtins: runtime::CodeMap<runtime::ContFn>,
        register: fn(),
    ) {
        crate::install_leaf_hooks();
        winapi_core::program::run(exe, dlls, builtins, register);
    }
}

pub fn load(exe: &runtime::EXEData) -> runtime::Context {
    install_leaf_hooks();
    winapi_core::load(exe)
}

#[cfg(feature = "x64")]
pub fn load_x64(exe: &runtime::EXEData) -> runtime::Context {
    install_leaf_hooks();
    winapi_core::load_x64(exe)
}

/// Loads and starts a single-image program (its main.rs calls this). The core's `run` calls the
/// core's own `load`, which knows nothing of the leaf crates (H628, issue 3784).
pub fn run(exe: &runtime::EXEData) {
    install_leaf_hooks();
    winapi_core::run(exe);
}

/// `run` for a 64-bit program.
#[cfg(feature = "x64")]
pub fn run_x64(exe: &runtime::EXEData) {
    install_leaf_hooks();
    winapi_core::run_x64(exe);
}

/// Whether a builtin ("dll::func") is one that a 32-bit program must not find: functions only
/// 64-bit Windows exports (WIN64_ONLY), and vulkan-1's, which have 64-bit entries only.
pub fn win64_only(key: &str) -> bool {
    WIN64_ONLY.contains(&key) || key.starts_with("vulkan-1::")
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
    // File-backed COM IStream for shlwapi's SHCreateStreamOnFile* (shlwapi_stream.rs), under its
    // own pseudo-DLL "shlwapi_stream" so existing shlwapi importers keep their builtin numbering.
    ("shlwapi_stream", shlwapi_stream::FileStream::EXPORTS),
    // CoGetMalloc's singleton IMalloc COM interface (ole32/malloc.rs).
    ("ole32", ole32::IMalloc::EXPORTS),
    // CreateErrorInfo's COM interfaces (oleaut32/errorinfo.rs).
    ("oleaut32", oleaut32::IErrorInfo::EXPORTS),
    ("oleaut32", oleaut32::ICreateErrorInfo::EXPORTS),
    ("oleaut32", oleaut32::ISupportErrorInfo::EXPORTS),
    // WMI's objects (CoCreateInstance(CLSID_WbemLocator); wbemprox.rs), for a layout that opts
    // in with "dynamic wbemprox", last, so no program's builtins renumber.
    ("wbemprox", wbemprox::IWbemLocator::EXPORTS),
    ("wbemprox", wbemprox::IWbemServices::EXPORTS),
    ("wbemprox", wbemprox::IEnumWbemClassObject::EXPORTS),
    ("wbemprox", wbemprox::IWbemClassObject::EXPORTS),
    // bcrypt, for a program that loads it by name; last, so no program's builtins renumber.
    ("bcrypt", bcrypt::EXPORTS),
    // gdiplus likewise; new entries go after it.
    ("gdiplus", gdiplus::EXPORTS),
];

/// Every dll's dynamic exports: DYNAMIC_EXPORTS, then the extern modules' (whose functions may
/// repeat names of DYNAMIC_EXPORTS: an extern module standing in for a winapi DLL).
pub fn dynamic_exports() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    DYNAMIC_EXPORTS.iter().chain(EXTERN_EXPORTS).copied()
}

// Every builtin of the core and the split-out crates with what its body is (`EXPORT_KINDS`), from
// build.rs (the core's scanner, win32/winapi/build_scan.rs, over every crate's src).
include!(concat!(env!("OUT_DIR"), "/export_kinds.rs"));
// Every builtin with its entry (`BUILTIN_TABLE`), from build.rs: only for hosts that load
// programs at run time (win32/pe-interp), so a translated program doesn't link all of them.
// Unit tests have it too: the wtrace replay (wtrace_replay.rs) calls builtins by name.
#[cfg(any(test, feature = "builtin-table"))]
include!(concat!(env!("OUT_DIR"), "/builtin_table.rs"));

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

// Issue 171's guard over every crate (the core's every_dllexport_is_listed sees only its own src).
#[cfg(test)]
mod export_kinds_tests {
    use std::path::{Path, PathBuf};

    include!("../leaves.rs");

    /// Every winapi crate's src: win32/winapi/src and each win32/winapi_*/src, found on disk
    /// (convert/winapi_roots.py's list), not taken from build.rs: a crate that build.rs doesn't
    /// scan goes red below too.
    fn roots() -> Vec<PathBuf> {
        let win32 = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut out: Vec<PathBuf> = std::fs::read_dir(win32)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "winapi" || n.starts_with("winapi_"))
            })
            // A crate, not any directory of that name (a leftover target or src dir).
            .filter(|p| p.join("Cargo.toml").is_file())
            .map(|p| p.join("src"))
            .filter(|p| p.is_dir())
            .collect();
        out.sort();
        out
    }

    /// The dllexport functions under `roots` that `keys` lacks ("<file>:<line> <name>"), and how
    /// many each root has. The core's scan: line by line, the first line after the attribute that
    /// isn't another attribute, a comment or blank names the function (not build_scan.rs's).
    fn unlisted(roots: &[PathBuf], keys: &[&str]) -> (Vec<String>, Vec<(PathBuf, usize)>) {
        let attr = concat!("#[win32_derive::", "dllexport");
        let mut missing = vec![];
        let mut seen = vec![];
        for src in roots {
            let mut n = 0;
            let mut dirs = vec![src.clone()];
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
                    let rel = p.strip_prefix(src).unwrap();
                    let top = rel
                        .iter()
                        .next()
                        .unwrap()
                        .to_string_lossy()
                        .replace(".rs", "");
                    let text = std::fs::read_to_string(&p).unwrap();
                    let lines: Vec<&str> = text.lines().collect();
                    for (i, l) in lines.iter().enumerate() {
                        // A hand-written builtin (build_scan.rs's `pub fn <f>_stdcall(ctx: &mut
                        // Context) -> Cont`) counts toward the root's floor; the listing check
                        // below is the dllexports'.
                        if l.trim_start().starts_with("pub fn ")
                            && l.contains("_stdcall(ctx: &mut Context) -> Cont")
                        {
                            n += 1;
                            continue;
                        }
                        if !l.trim_start().starts_with(attr) {
                            continue;
                        }
                        let Some(def) = lines[i + 1..].iter().map(|l| l.trim()).find(|l| {
                            !l.is_empty() && !l.starts_with("#[") && !l.starts_with("//")
                        }) else {
                            continue;
                        };
                        let Some(name) = def
                            .split("fn ")
                            .nth(1)
                            .and_then(|r| r.split(|c: char| c == '(' || c == '<').next())
                        else {
                            continue;
                        };
                        n += 1;
                        let listed = keys.iter().any(|k| {
                            k.starts_with(&format!("{top}::")) && k.ends_with(&format!("::{name}"))
                        });
                        if !listed {
                            missing.push(format!("{}:{} {name}", p.display(), i + 1));
                        }
                    }
                }
            }
            seen.push((src.clone(), n));
        }
        (missing, seen)
    }

    /// Every `#[win32_derive::dllexport]` function of every winapi crate is in the facade's
    /// EXPORT_KINDS and BUILTIN_TABLE (issue 171: a function build.rs's scan misses has no
    /// builtin, and tc stubs it with a panic).
    #[test]
    fn every_dllexport_is_listed() {
        let roots = roots();
        // build.rs scans the core and LEAF_CRATES: every winapi crate on disk but this one.
        let mut on_disk: Vec<String> = roots
            .iter()
            .map(|r| {
                r.parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .filter(|n| n != "winapi_facade")
            .collect();
        on_disk.sort();
        let mut scanned: Vec<String> = std::iter::once("winapi")
            .chain(LEAF_CRATES.iter().copied())
            .map(String::from)
            .collect();
        scanned.sort();
        assert_eq!(
            on_disk, scanned,
            "win32/winapi_* crates on disk vs leaves.rs's LEAF_CRATES (build.rs scans only those)"
        );
        let kinds: Vec<&str> = super::EXPORT_KINDS.iter().map(|(k, _)| *k).collect();
        let table: Vec<&str> = super::BUILTIN_TABLE.iter().map(|(k, _)| *k).collect();
        for keys in [&kinds, &table] {
            let (missing, seen) = unlisted(&roots, keys);
            for (r, n) in &seen {
                // A split-out crate holds DLLs, so at least one builtin (dllexport or
                // hand-written); the facade none.
                let floor = if r.ends_with("winapi/src") {
                    500
                } else if r.ends_with("winapi_d3dx9/src") {
                    300
                } else if r.ends_with("winapi_misc/src") {
                    200
                } else if r.ends_with("winapi_facade/src") {
                    0
                } else {
                    1
                };
                assert!(
                    *n >= floor,
                    "scanned only {n} builtins under {}",
                    r.display()
                );
            }
            assert!(
                missing.is_empty(),
                "builtins missing from EXPORT_KINDS/BUILTIN_TABLE: {missing:#?}"
            );
        }
    }

    /// Every ordinal Crysis's CryInput.dll imports from xinput1_3 (2, 3, 4) is a builtin export,
    /// so an import by ordinal binds to it instead of a missing-import stub (issue 2120). Moved
    /// here from win32/winapi_misc's xinput1_3_tests.rs: the table over every crate is this one.
    #[test]
    fn crysis_xinput_ordinals_are_builtins() {
        for ord in ["ordinal2", "ordinal3", "ordinal4"] {
            let key = format!("xinput1_3::{ord}");
            assert!(
                super::BUILTIN_TABLE.iter().any(|(n, _)| *n == key),
                "{key} isn't a builtin"
            );
        }
    }

    /// The guard goes red on a d3dx9_27 builtin the tables lack.
    #[test]
    fn a_missing_d3dx9_builtin_is_reported() {
        let gone = "d3dx9_27::D3DXCreateEffect";
        let keys: Vec<&str> = super::EXPORT_KINDS
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| *k != gone)
            .collect();
        assert_eq!(keys.len() + 1, super::EXPORT_KINDS.len());
        let (missing, _) = unlisted(&roots(), &keys);
        assert_eq!(missing.len(), 1, "{missing:#?}");
        assert!(
            missing[0].contains("winapi_d3dx9/src/d3dx9_27/")
                && missing[0].ends_with(" D3DXCreateEffect"),
            "{missing:#?}"
        );
    }
}

// build.rs's scanner over several source roots, on fixture trees: the core's and N split-out
// crates' keys merged into one sorted table, a builtin under two roots refused.
#[cfg(test)]
#[allow(dead_code)]
mod build_scan_tests {
    use std::path::{Path, PathBuf};

    include!("../../winapi/build_scan.rs");

    /// A fresh fixture tree under OUT_DIR: `roots` of (crate dir, [(file under src,
    /// contents)]); returns each crate's src.
    fn fixture(name: &str, roots: &[(&str, &[(&str, &str)])]) -> Vec<PathBuf> {
        // Under this crate's OUT_DIR (the target dir), not the system temp dir.
        let base =
            Path::new(env!("OUT_DIR")).join(format!("build_scan_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        roots
            .iter()
            .map(|(dir, files)| {
                let src = base.join(dir).join("src");
                for (f, text) in files.iter() {
                    let p = src.join(f);
                    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                    std::fs::write(p, text).unwrap();
                }
                src
            })
            .collect()
    }

    fn export(func: &str) -> String {
        format!(
            "{}]\npub fn {func}() {{}}\n",
            concat!("#[win32_derive::", "dllexport")
        )
    }

    #[test]
    fn three_roots_merge_sorted() {
        let (a, b, c, d) = (
            export("Zeta"),
            export("Alpha"),
            export("Mid"),
            export("Beta"),
        );
        let srcs = fixture(
            "merge",
            &[
                ("winapi", &[("zdll.rs", &a), ("lib.rs", "")]),
                ("winapi_one", &[("adll/mod.rs", &b), ("lib.rs", "")]),
                ("winapi_two", &[("mdll.rs", &c), ("adll2.rs", &d)]),
            ],
        );
        let (kinds, table) = export_tables(&srcs, &[]);
        let (kinds, pops) = kinds.split_once("EXPORT_POPS").unwrap();
        let keys: Vec<&str> = kinds
            .lines()
            .filter_map(|l| l.trim().strip_prefix("(\""))
            .map(|l| &l[..l.find('"').unwrap()])
            .collect();
        assert_eq!(
            keys,
            ["adll2::Beta", "adll::Alpha", "mdll::Mid", "zdll::Zeta"]
        );
        assert!(
            kinds.contains("(\"adll::Alpha\", crate::adll::Alpha_STUB)"),
            "{kinds}"
        );
        assert!(
            pops.contains("(\"adll::Alpha\", crate::adll::Alpha_POPS)"),
            "{pops}"
        );
        assert!(
            table.contains("(\"mdll::Mid\", crate::mdll::Mid_stdcall as runtime::ContFn)"),
            "{table}"
        );
        assert_eq!(table.lines().filter(|l| l.contains("_stdcall")).count(), 4);
    }

    /// A builtin given beside the sources (vulkan-1's) is in every table, at its place.
    #[test]
    fn a_row_beside_the_sources() {
        let (a, b) = (export("One"), export("Two"));
        let srcs = fixture("rows", &[("winapi", &[("a.rs", &a), ("z.rs", &b)])]);
        let row = Row {
            key: "m-1::lookup::F".into(),
            entry32: "made::none".into(),
            entry64: "made::F".into(),
        };
        let (kinds, table) = export_tables(&srcs, &[row]);
        assert!(kinds.contains("(\"m-1::lookup::F\", 0)"), "{kinds}");
        assert!(kinds.contains("(\"m-1::lookup::F\", u16::MAX)"), "{kinds}");
        let at = |s: &str| {
            table
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {table}"))
        };
        let row = at("(\"m-1::lookup::F\", crate::made::none as runtime::ContFn)");
        assert!(at("\"a::One\"") < row && row < at("\"z::Two\""));
        let (tables, cut) = table.split_once("BUILTIN_CUT64").unwrap();
        let wide = |s: &str| tables.rfind(s).unwrap();
        assert!(
            wide("a::One") < at("Some(crate::made::F as")
                && at("Some(crate::made::F as") < wide("z::Two")
        );
        // By the same index; it takes its arguments whole.
        let cut: Vec<&str> = cut.lines().skip(1).map(str::trim).collect();
        assert_eq!(
            cut,
            ["crate::a::One_CUT64,", "0,", "crate::z::Two_CUT64,", "];"]
        );
    }

    /// A 64-bit entry written by hand has to say what it cuts.
    #[test]
    #[should_panic(expected = "pub const Hand_CUT64: u32")]
    fn a_hand_written_entry_without_its_mask_is_refused() {
        let hand = "pub fn Hand_stdcall(ctx: &mut Context) -> Cont {}\n\
                    pub fn Hand_win64(ctx: &mut Context) -> Cont {}\n";
        let srcs = fixture("hand", &[("winapi", &[("a.rs", hand)])]);
        export_tables(&srcs, &[]);
    }

    #[test]
    #[should_panic(expected = "beside them")]
    fn a_row_with_a_builtins_name_is_refused() {
        let a = export("One");
        let srcs = fixture("rowdup", &[("winapi", &[("a.rs", &a)])]);
        let row = Row {
            key: "a::One".into(),
            entry32: "x".into(),
            entry64: "y".into(),
        };
        export_tables(&srcs, &[row]);
    }

    #[test]
    #[should_panic(expected = "defined under both")]
    fn a_builtin_in_two_roots_is_refused() {
        let a = export("Same");
        let srcs = fixture(
            "dup",
            &[
                ("winapi", &[("dll.rs", &a)]),
                ("winapi_one", &[("dll.rs", &a)]),
            ],
        );
        export_tables(&srcs, &[]);
    }

    /// A module under two roots is refused even with no builtin in it (a file left behind in the
    /// core by a split).
    #[test]
    #[should_panic(expected = "module util is defined under both")]
    fn a_module_in_two_roots_is_refused() {
        let srcs = fixture(
            "dupmod",
            &[
                ("winapi", &[("util.rs", "pub fn f() {}\n"), ("lib.rs", "")]),
                ("winapi_one", &[("util/mod.rs", ""), ("lib.rs", "")]),
            ],
        );
        export_tables(&srcs, &[]);
    }

    /// Unit-test files (#[path]-included by their module) and data directories aren't modules:
    /// one name in two roots is fine.
    #[test]
    fn test_files_and_data_dirs_in_two_roots_are_not_modules() {
        let (a, b) = (export("One"), export("Two"));
        let srcs = fixture(
            "dupdata",
            &[
                (
                    "winapi",
                    &[
                        ("adll.rs", &a),
                        ("shared_tests.rs", ""),
                        ("tests.rs", ""),
                        ("data/x.txt", ""),
                    ],
                ),
                (
                    "winapi_one",
                    &[
                        ("bdll.rs", &b),
                        ("shared_tests.rs", ""),
                        ("tests.rs", ""),
                        ("data/y.txt", ""),
                    ],
                ),
            ],
        );
        let (kinds, _) = export_tables(&srcs, &[]);
        assert!(
            kinds.contains("adll::One") && kinds.contains("bdll::Two"),
            "{kinds}"
        );
    }
}

// Tests of the registries over every crate, under their old names (test-only modules standing in
// for the core's, which they re-export).
#[cfg(test)]
#[allow(hidden_glob_reexports)]
mod wtrace_replay {
    /// The d3dx9_33 fixture, replayed with this crate's BUILTIN_TABLE (d3dx9_27's builtins with
    /// the core's): the core's replay has only its own. A fixture of a leaf crate's DLL replays
    /// here; in the core its calls would all be pending, which fails (0 calls replayed).
    #[test]
    fn d3dx9_33() {
        winapi_core::wtrace_replay::set_builtin_table(crate::BUILTIN_TABLE);
        winapi_core::wtrace_replay::replay_test(
            concat!(module_path!(), "::d3dx9_33"),
            "d3dx9_33",
            include_str!("../../winapi/tests/wtrace/d3dx9_33.json"),
        );
    }

    /// The comctl32 fixture: comctl32 is winapi_misc's, not in the core's table (issue 2339).
    #[test]
    fn comctl32() {
        winapi_core::wtrace_replay::set_builtin_table(crate::BUILTIN_TABLE);
        winapi_core::wtrace_replay::replay_test(
            concat!(module_path!(), "::comctl32"),
            "comctl32",
            include_str!("../../winapi/tests/wtrace/comctl32.json"),
        );
    }

    /// The winmm fixture: winmm is winapi_winmm's, not in the core's table.
    #[test]
    fn winmm() {
        winapi_core::wtrace_replay::set_builtin_table(crate::BUILTIN_TABLE);
        winapi_core::wtrace_replay::replay_test(
            concat!(module_path!(), "::winmm"),
            "winmm",
            include_str!("../../winapi/tests/wtrace/winmm.json"),
        );
    }

    /// The msvcrt fixture: msvcrt is winapi_msvcrt's, not in the core's table.
    #[test]
    fn msvcrt() {
        crate::install_leaf_hooks();
        winapi_core::wtrace_replay::set_builtin_table(crate::BUILTIN_TABLE);
        winapi_core::wtrace_replay::replay_test(
            concat!(module_path!(), "::msvcrt"),
            "msvcrt",
            include_str!("../../winapi/tests/wtrace/msvcrt.json"),
        );
    }
}

#[cfg(test)]
mod no_guest_write_tests;
#[cfg(test)]
mod run_hooks_tests;

#[cfg(test)]
mod do_nothing_logged_facade_tests {
    /// Logged by the wrapper as the program calls them (spanning core + leaf crates).
    #[test]
    fn the_wrapper_logs_them() {
        use crate::stub_kind::{IGNORES, IGNORES_FAILS, name};
        let silent: Vec<_> = [
            "d3d6::IDirect3DDevice3::BeginIndexed",
            "d3d6::IDirect3DDevice3::End",
            "d3d6::IDirect3DDevice3::Index",
            "d3d6::IDirect3DDevice3::Vertex",
            "d3d6::IDirect3DViewport3::NextLight",
            "d3d6::IDirect3DViewport3::TransformVertices",
            "d3d6::IDirectDrawClipper::GetClipList",
            "d3d6::IDirectDrawClipper::SetClipList",
            "d3d9::IDirect3DVolumeTexture9::GenerateMipSubLevels",
            "imm32::ImmGetCandidateListA",
            "imm32::ImmGetCandidateListW",
            "imm32::ImmGetCompositionStringA",
            "imm32::ImmGetCompositionStringW",
            "imm32::ImmGetIMEFileNameA",
            "user32::DrawEdge",
            "user32::DrawIcon",
            "winmm::midiInAddBuffer",
            "winmm::midiInClose",
            "winmm::midiInMessage",
            "winmm::midiInPrepareHeader",
            "winmm::midiInReset",
            "winmm::midiInStart",
            "winmm::midiInStop",
            "winmm::midiInUnprepareHeader",
            "winmm::midiOutClose",
            "winmm::midiOutLongMsg",
            "winmm::midiOutPrepareHeader",
            "winmm::midiOutReset",
            "winmm::midiOutShortMsg",
            "winmm::midiOutUnprepareHeader",
            "winmm::mixerClose",
        ]
        .into_iter()
        .map(|f| (f, crate::export_kind(f).map(name)))
        .filter(|(_, k)| ![Some(name(IGNORES)), Some(name(IGNORES_FAILS))].contains(k))
        .collect();
        assert!(silent.is_empty(), "not logged by the wrapper: {silent:?}");
    }

    /// Direct3D 8's SetCursorPosition logs itself via faked! (moved from winmm's test).
    #[test]
    fn d3d8_set_cursor_position_logs_itself() {
        winapi_core::test_util::in_own_process(
            concat!(module_path!(), "::d3d8_set_cursor_position_logs_itself"),
            || {
                let mut ctx = winapi_core::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                let r = crate::d3d8::IDirect3DDevice8::SetCursorPosition(&mut ctx, 0, 1, 1, 0);
                assert_eq!(r, 0);
                let hits: u64 = crate::faked::snapshot()
                    .iter()
                    .filter(|(_, _, what, _)| what.starts_with("SetCursorPosition:"))
                    .map(|(.., n)| *n)
                    .sum();
                assert_eq!(hits, 1);
            },
        );
    }
}

#[cfg(test)]
mod nolock_audio_tests;

#[cfg(test)]
mod dsound_facade_tests {
    mod dsound_fix_tests {
        /// The import sweep's gpa:DirectSoundCreate (Bink asks dsound for it with GetProcAddress): it is
        /// one of dsound's dynamic exports, and that name is an implemented builtin.
        #[test]
        fn direct_sound_create_has_an_address() {
            let names: Vec<&str> = crate::dynamic_exports()
                .filter(|(d, _)| *d == "dsound")
                .flat_map(|(_, n)| n.iter().copied())
                .collect();
            assert!(names.contains(&"DirectSoundCreate"));
            assert!(
                crate::BUILTIN_TABLE
                    .binary_search_by(|(k, _)| (*k).cmp("dsound::DirectSoundCreate"))
                    .is_ok()
            );
        }

        /// FileStream's COM methods are registered under the pseudo-DLL "shlwapi_stream" in both
        /// DYNAMIC_EXPORTS and BUILTIN_TABLE so tc-translated games can opt in via
        /// "dynamic shlwapi_stream".
        #[test]
        fn shlwapi_file_stream_exports_are_registered() {
            let dyn_names: Vec<&str> = crate::dynamic_exports()
                .filter(|(d, _)| *d == "shlwapi_stream")
                .flat_map(|(_, n)| n.iter().copied())
                .collect();
            assert_eq!(dyn_names, crate::shlwapi_stream::FileStream::EXPORTS);
            for method in crate::shlwapi_stream::FileStream::EXPORTS {
                let key = format!("shlwapi_stream::{method}");
                assert!(
                    crate::BUILTIN_TABLE
                        .binary_search_by(|(k, _)| (*k).cmp(key.as_str()))
                        .is_ok(),
                    "missing builtin {key}"
                );
            }
        }
    }
}

#[cfg(test)]
mod leaf_integration_tests {
    /// Every class in `ole32::CLASS_DLLS` (core and leaf crates alike) refuses cleanly with
    /// REGDB_E_CLASSNOTREG when its layout did not opt in, and succeeds once its methods are
    /// registered.
    #[test]
    fn ole32_classes_without_layout_opt_in() {
        winapi_core::test_util::in_own_process(
            concat!(module_path!(), "::ole32_classes_without_layout_opt_in"),
            || {
                crate::install_leaf_hooks();
                let mut ctx = winapi_core::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
                // Each class's interfaces, by the DLL CLASS_DLLS names.
                let ifaces = |dll: &str| -> &[&[&str]] {
                    match dll {
                        "dsound" => &[crate::dsound::IDirectSound::EXPORTS],
                        "dxdiagn" => &[
                            crate::dxdiagn::IDxDiagProvider::EXPORTS,
                            crate::dxdiagn::IDxDiagContainer::EXPORTS,
                        ],
                        "dplayx" => &[
                            crate::dplayx::IDirectPlay::EXPORTS,
                            crate::dplayx::IDirectPlay2A::EXPORTS,
                            crate::dplayx::IDirectPlay2::EXPORTS,
                            crate::dplayx::IDirectPlay3A::EXPORTS,
                            crate::dplayx::IDirectPlay3::EXPORTS,
                            crate::dplayx::IDirectPlay4A::EXPORTS,
                            crate::dplayx::IDirectPlay4::EXPORTS,
                            crate::dplayx::IDirectPlayLobby3::EXPORTS,
                            crate::dplayx::IDirectPlayLobby3A::EXPORTS,
                        ],
                        "ddraw" => &[
                            crate::ddraw::IDirectDraw::EXPORTS,
                            crate::ddraw::IDirectDraw2::EXPORTS,
                            crate::ddraw::IDirectDraw4::EXPORTS,
                            crate::ddraw::IDirectDraw7::EXPORTS,
                            crate::ddraw::IDirectDrawClipper::EXPORTS,
                        ],
                        "shelllink" => &[
                            crate::shelllink::IShellLinkA::EXPORTS,
                            crate::shelllink::IShellLinkW::EXPORTS,
                            crate::shelllink::IPersistFile::EXPORTS,
                        ],
                        "wbemprox" => &[
                            crate::wbemprox::IWbemLocator::EXPORTS,
                            crate::wbemprox::IWbemServices::EXPORTS,
                            crate::wbemprox::IEnumWbemClassObject::EXPORTS,
                            crate::wbemprox::IWbemClassObject::EXPORTS,
                        ],
                        _ => panic!("{dll}: add its interfaces to this test"),
                    }
                };
                let (clsid, riid, ppv) = (0x2000, 0x2010, 0x2020);
                let write_guid = |ctx: &mut runtime::Context, at: u32, g: u128| {
                    ctx.memory.write::<u32>(at, (g >> 96) as u32);
                    ctx.memory.write::<u16>(at + 4, (g >> 80) as u16);
                    ctx.memory.write::<u16>(at + 6, (g >> 64) as u16);
                    ctx.memory
                        .write::<[u8; 8]>(at + 8, (g as u64).to_be_bytes());
                };
                write_guid(&mut ctx, riid, 0x00000000_0000_0000_c000_000000000046);
                for &(name, g, _) in crate::ole32::CLASS_DLLS {
                    write_guid(&mut ctx, clsid, g);
                    ctx.memory.write::<u32>(ppv, 0xdead);
                    assert_eq!(
                        crate::ole32::CoCreateInstance(&mut ctx, clsid, 0, 1, riid, ppv),
                        crate::com::REGDB_E_CLASSNOTREG,
                        "{name} without layout opt-in"
                    );
                    assert_eq!(ctx.memory.read::<u32>(ppv), 0, "{name} cleared *ppv");
                }
                let mut addr = 0x100u32;
                for &(_, _, dll) in crate::ole32::CLASS_DLLS {
                    for methods in ifaces(dll) {
                        for m in *methods {
                            crate::kernel32::register_export(dll, m, addr);
                            addr += 1;
                        }
                    }
                }
                for &(name, g, _) in crate::ole32::CLASS_DLLS {
                    write_guid(&mut ctx, clsid, g);
                    ctx.memory.write::<u32>(ppv, 0);
                    assert_eq!(
                        crate::ole32::CoCreateInstance(&mut ctx, clsid, 0, 1, riid, ppv),
                        0,
                        "{name} with layout opt-in"
                    );
                    assert_ne!(ctx.memory.read::<u32>(ppv), 0, "{name} wrote object");
                }
            },
        );
    }

    /// DirectInput do-nothing stubs moved to `winapi_dx_legacy` remain classified in the facade's
    /// EXPORT_KINDS table.
    #[test]
    fn dinput_wrapper_logs_do_nothing() {
        use crate::stub_kind::{IGNORES, IGNORES_FAILS, name};
        for f in [
            "dinput::IDirectInput::EnumDevices",
            "dinput::IDirectInput::GetDeviceStatus",
        ] {
            let kind = crate::export_kind(f).map(name);
            assert!(
                [Some(name(IGNORES)), Some(name(IGNORES_FAILS))].contains(&kind),
                "{f}: unexpected export_kind {kind:?}"
            );
        }
    }

    /// Shared two-thread H101 regression test body:
    /// Thread 1 calls `IDirectDrawSurface::Flip`, which calls `dsound::pump` -> `run_audio_timers` ->
    /// guest `timeSetEvent` callback. The callback blocks until Thread 2 completes a `ddraw` call
    /// (`IDirectDraw::GetCaps`). Holding `ddraw::API_LOCK` across `dsound::pump` deadlocks both
    /// parallel mode (Thread 2 blocked on `API_LOCK`) and turn-taking mode (callback hands over the
    /// turn inside `WaitForSingleObject`, Thread 2 blocks on `API_LOCK` without handing the turn
    /// back), and panics `lock_audit::assert_none_held` on `guest_enter`.
    fn run_h101_flip_timer_ddraw_test(parallel: bool) {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
        };
        use std::time::Duration;
        use winapi_core::ddraw::ddraw::DirectDrawCreate_stdcall;
        use winapi_core::ddraw::types::DD;
        use winapi_core::ddraw::{IDirectDraw, IDirectDrawSurface};
        use winapi_core::test_util::{CALLBACK_5, ON_CALLBACK, context, push_call};

        // Hang guard in case a regression deadlocks either mode.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            eprintln!("H101 test deadlocked (parallel={parallel})");
            std::process::exit(3);
        });

        crate::install_leaf_hooks();

        let call_stdcall = |ctx: &mut runtime::Context,
                            stack: u32,
                            f: fn(&mut runtime::Context) -> runtime::Cont,
                            args: &[u32]|
         -> u32 {
            ctx.cpu.regs.esp = stack;
            push_call(ctx, args);
            f(ctx);
            assert_eq!(ctx.cpu.regs.esp, stack);
            ctx.cpu.regs.eax
        };

        let mut mem = runtime::Memory::leak_new(32 << 20);
        mem.null_page = false;
        crate::kernel32::init_state(0, 0..0);
        {
            let mut m = crate::kernel32::mappings();
            m.set_limit(32 << 20);
            m.reserve(runtime::Mapping {
                desc: "test low".into(),
                addr: 0,
                size: 0x20_0000,
                section: false,
            });
        }
        let process_heap = crate::heap::Heap::create("process heap", 0x10_0000, 0x10_0000);
        crate::kernel32::lock().process_heap = process_heap;
        for i in 1u32..=6 {
            let teb = i * 0x1000;
            mem.write::<u32>(teb + 0x18, teb);
            mem.write::<u32>(teb + 0x24, i);
        }
        unsafe {
            crate::ddraw::IDirectDraw::VTABLE = 0x8100;
            crate::ddraw::IDirectDrawSurface::VTABLE = 0x8110;
            crate::dsound::IDirectSound::VTABLE = 0x8300;
            crate::dsound::IDirectSoundBuffer::VTABLE = 0x8304;
        }
        crate::gil::install();
        assert_eq!(crate::gil::parallel(), parallel);

        let mut ctx = context();
        ctx.memory = mem.unsafe_clone();
        ctx.thread_id = 1;
        ctx.cpu.regs.fs_base = 0x1000;

        // 1. DirectDraw exclusive flip chain (primary + back buffer).
        let hwnd = crate::user32::create_host_window("h101", 640, 480).to_raw();
        assert_eq!(
            call_stdcall(
                &mut ctx,
                0x18000,
                DirectDrawCreate_stdcall,
                &[0, 0x19000, 0]
            ),
            DD::OK as u32
        );
        let dd = ctx.memory.read::<u32>(0x19000);
        assert_ne!(dd, 0);
        assert_eq!(
            call_stdcall(
                &mut ctx,
                0x18000,
                IDirectDraw::SetCooperativeLevel_stdcall,
                &[dd, hwnd, 0x10 | 0x1]
            ),
            DD::OK as u32
        );
        let desc = 0x30100u32;
        let out = 0x30200u32;
        ctx.memory[desc..][..108].fill(0);
        ctx.memory.write::<u32>(desc, 108);
        ctx.memory.write::<u32>(desc + 4, 0x1 | 0x20);
        ctx.memory.write::<u32>(desc + 20, 1);
        ctx.memory.write::<u32>(desc + 104, 0x200 | 0x8 | 0x10);
        assert_eq!(
            call_stdcall(
                &mut ctx,
                0x18000,
                IDirectDraw::CreateSurface_stdcall,
                &[dd, desc, out, 0]
            ),
            DD::OK as u32
        );
        let primary = ctx.memory.read::<u32>(out);
        assert_ne!(primary, 0);

        // 2. Live DirectSound secondary buffer so `dsound::pump` enters the mixing loop and calls
        //    `winmm::run_audio_timers(ctx)`.
        let ds_out = 0x30300u32;
        assert_eq!(crate::dsound::DirectSoundCreate(&mut ctx, 0, ds_out, 0), 0);
        let ds = ctx.memory.read::<u32>(ds_out);
        assert_ne!(ds, 0);
        let wf = 0x30400u32;
        let fmt: [u16; 9] = [1, 1, 0x5622, 0, 0xac44, 0, 2, 16, 0];
        for (i, v) in fmt.iter().enumerate() {
            ctx.memory.write::<u16>(wf + 2 * i as u32, *v);
        }
        let dsdesc = 0x30440u32;
        ctx.memory
            .write::<[u32; 9]>(dsdesc, [36, 0, 4800, 0, wf, 0, 0, 0, 0]);
        let buf_out = 0x30480u32;
        assert_eq!(
            crate::dsound::IDirectSound::CreateSoundBuffer(&mut ctx, ds, dsdesc, buf_out, 0),
            0
        );
        let buf = ctx.memory.read::<u32>(buf_out);
        assert_eq!(
            crate::dsound::IDirectSoundBuffer::Play(&mut ctx, buf, 0, 0, 1),
            0
        );

        // 3. Events synchronizing the timer callback (Thread 1 inside Flip) and Thread 2's ddraw call.
        let ev_in_cb = crate::kernel32::CreateEventA(
            &mut ctx,
            crate::Ptr::new(0),
            true,
            false,
            crate::Ptr::new(0),
        );
        let ev_ddraw_done = crate::kernel32::CreateEventA(
            &mut ctx,
            crate::Ptr::new(0),
            true,
            false,
            crate::Ptr::new(0),
        );
        assert_ne!(ev_in_cb.to_raw(), 0);
        assert_ne!(ev_ddraw_done.to_raw(), 0);

        // 4. Register a periodic multimedia timer and run one tick so it marks itself as an audio
        //    timer (just like a game mixer calling GetCurrentPosition/Lock on DirectSoundBuffer).
        let timer_id = crate::winmm::timeSetEvent(&mut ctx, 1, 0, CALLBACK_5, 0, 1);
        assert_ne!(timer_id, 0);

        let tick_count = Arc::new(AtomicU32::new(0));
        let flip_cb_ran = Arc::new(AtomicBool::new(false));
        let tc = tick_count.clone();
        let fcr = flip_cb_ran.clone();
        ON_CALLBACK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move |cb_ctx, _addr, _args| {
                let n = tc.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    // First tick: touch dsound so winmm tags this timer as `audio = true`.
                    crate::winmm::mark_audio_timer();
                } else if n == 2 {
                    // Second tick (triggered inside Flip -> dsound::pump -> run_audio_timers):
                    // wake Thread 2 and block until Thread 2's ddraw call returns!
                    assert!(crate::kernel32::SetEvent(cb_ctx, ev_in_cb));
                    let w = crate::kernel32::WaitForSingleObject(cb_ctx, ev_ddraw_done, 5000);
                    assert_eq!(w, 0, "timer callback timed out waiting for Thread 2 ddraw");
                    fcr.store(true, Ordering::SeqCst);
                }
            }));
        });

        while tick_count.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(2));
            crate::winmm::run_timers(&mut ctx);
        }

        // 5. Spawn Thread 2: wait for Thread 1 to enter Flip's timer callback, run a real ddraw call
        //    (`IDirectDraw::GetCaps_stdcall`), then signal Thread 1 to finish the callback and Flip.
        let ticket = crate::gil::thread_created();
        let wmem = mem.unsafe_clone();
        let worker_ok = Arc::new(AtomicBool::new(false));
        let wok = worker_ok.clone();
        let worker = std::thread::spawn(move || {
            crate::gil::thread_body(ticket, || {
                crate::gil::as_guest(|| {
                    let mut wctx = context();
                    wctx.memory = wmem;
                    wctx.thread_id = 2;
                    wctx.cpu.regs.fs_base = 0x2000;
                    let sp = 0x24000u32;
                    let caps = 0x38000u32;
                    wctx.memory[caps..][..380].fill(0);
                    wctx.memory.write::<u32>(caps, 380);

                    let w = crate::kernel32::WaitForSingleObject(&mut wctx, ev_in_cb, 5000);
                    assert_eq!(w, 0, "Thread 2 timed out waiting for Flip timer callback");

                    // Calling ddraw while Thread 1 is blocked inside Flip's dsound::pump timer
                    // callback:
                    let hr =
                        call_stdcall(&mut wctx, sp, IDirectDraw::GetCaps_stdcall, &[dd, caps, 0]);
                    assert_eq!(hr, DD::OK as u32);
                    wok.store(true, Ordering::SeqCst);
                    assert!(crate::kernel32::SetEvent(&mut wctx, ev_ddraw_done));
                });
            });
        });

        // 6. Thread 1 runs Flip as guest code (releasing WINAPI_GIL in parallel mode; holding turn
        //    in turn-taking mode).
        crate::gil::as_guest(|| {
            let hr = call_stdcall(
                &mut ctx,
                0x18000,
                IDirectDrawSurface::Flip_stdcall,
                &[primary, 0, 1],
            );
            assert_eq!(hr, DD::OK as u32);
            assert!(
                flip_cb_ran.load(Ordering::SeqCst),
                "Flip must have pumped dsound and run the audio timer callback"
            );

            if parallel {
                worker.join().unwrap();
            } else {
                // In turn mode, hand over the turn so Thread 2 can finish `thread_body` and exit.
                crate::gil::blocking(|| worker.join().unwrap());
            }
        });
        assert!(worker_ok.load(Ordering::SeqCst));

        ON_CALLBACK.with(|slot| *slot.borrow_mut() = None);
        let _ = crate::winmm::timeKillEvent(&mut ctx, timer_id);
        let _ = call_stdcall(
            &mut ctx,
            0x18000,
            IDirectDrawSurface::Release_stdcall,
            &[primary],
        );
        let _ = call_stdcall(&mut ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]);
    }

    #[test]
    fn h101_flip_dsound_pump_timer_callback_releases_api_lock_parallel() {
        winapi_core::test_util::in_own_process_with_env(
            concat!(
                module_path!(),
                "::h101_flip_dsound_pump_timer_callback_releases_api_lock_parallel"
            ),
            &[
                ("THESEUS_THREADS", "parallel"),
                ("THESEUS_STRICT_LOCKS", "1"),
            ],
            || run_h101_flip_timer_ddraw_test(true),
        );
    }

    #[test]
    fn h101_flip_dsound_pump_timer_callback_releases_api_lock_turns() {
        winapi_core::test_util::in_own_process_with_env(
            concat!(
                module_path!(),
                "::h101_flip_dsound_pump_timer_callback_releases_api_lock_turns"
            ),
            &[("THESEUS_THREADS", "turn"), ("THESEUS_STRICT_LOCKS", "1")],
            || run_h101_flip_timer_ddraw_test(false),
        );
    }
}

#[cfg(test)]
mod msvcrt_facade_tests {
    /// Each mangled msvcrt export is listed in EXPORT_KINDS (moved from batch5_tests).
    #[test]
    fn mangled_exports_are_listed() {
        for (_, rust) in crate::msvcrt::MANGLED_EXPORTS {
            assert!(
                crate::export_kind(&format!("msvcrt::{rust}")).is_some(),
                "no builtin msvcrt::{rust}"
            );
        }
        // pe-interp binds imports through winapi's builtin table (issue 0581): the raw
        // builtin must be listed there, as RaiseException is.
        assert!(crate::export_kind("msvcrt::_CxxThrowException").is_some());
    }

    /// Locale version exports are listed in EXPORT_KINDS (moved from batch8_tests).
    #[test]
    fn locale_exports_are_listed() {
        for n in [
            "_get_current_locale",
            "_free_locale",
            "__get_current_locale",
            "__free_locale",
            "___lc_handle_func",
            "__lconv_init",
            "localeconv",
        ] {
            // Every name is a builtin; exported_in says which runtimes list it.
            assert!(crate::export_kind(&format!("msvcrt::{n}")).is_some(), "{n}");
        }
    }
}
