//! HLSL compiles served from the shader store: D3DXCompileShader(FromFileA),
//! D3DXPreprocessShader(FromFileA), D3DXCreateEffectFromFileA and
//! D3DXCreateEffectCompilerFromFileA. There is no HLSL compiler in the runtime; deusex-web
//! tools/shadercap captures what a game compiles (its original exe under Wine) and compiles it
//! offline into the store (store.rs), keyed as tools/shadercap/capkey.py (KEY SPEC v1) says:
//! `.cso` shaders with the tail `function\0profile\0`, `.pp` preprocessed text with flags 0,
//! `.fxo` effects as store::key.
//!
//! - **The key holds what the game asked for.** Wine's d3dx9 adds
//!   D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY to a compile's flags for D3DX_SDK_VERSION <= 36
//!   (d3dx9_27, 29, 30, 31, 34, 35) and not for d3dx9_41 (winapi::DLL_ALIASES), and vkd3d reads the
//!   version too; the key takes the flags as passed, so the store's compile (made under the
//!   DLL the game loaded, by the capture) is the one the game would get.
//! - **A miss** is Wine's answer to a compile that fails: E_FAIL from the compiler, with an
//!   error message buffer (Wine: dlls/d3dx9_36/shader.c D3DXCompileShader through
//!   vkd3d_D3DCompile2VKD3D; D3DXPreprocessShader through D3DPreprocess). It is never silent: a
//!   faked! site, and a `shader_store_miss` report naming the key (store::report_miss).
//! - **FromFileA** reads the file as Wine does: through the game's ID3DXInclude (Open,
//!   D3DXINC_LOCAL) when it passes one, else through the game's file layer (CreateFileA,
//!   ReadFile); D3DXCreateEffectCompilerFromFileA always maps the file (map_view_of_file), so
//!   an empty one fails there.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use super::*;
use crate::faked::faked;

/// The compiler's failure: E_FAIL and a message (as vkd3d's messages blob, no NUL).
pub(super) fn compile_failed(
    ctx: &mut Context,
    api: &str,
    key: &str,
    ext: &str,
    errors: u32,
) -> u32 {
    faked!(
        "d3dx9",
        "HLSL compile: no compiler, and the shader store has no result for this request (tools/shadercap): E_FAIL, Wine's answer to a failed compile"
    );
    if errors != 0 {
        // NUL-terminated, its size counting the NUL, as Wine's message blobs are
        // (issue 558). Wine: dlls/d3dcompiler_43/compiler.c compile_shader (strlen + 1).
        // provenance: wine-informed dlls/d3dcompiler_43/compiler.c compile_shader
        let msg = format!(
            "{api}: no precompiled {ext} for {key} in the shader store (theseus has no HLSL compiler)\n\0"
        );
        // No heap for the message: no message (said in the log), the E_FAIL stands.
        match new_buffer(ctx, msg.as_bytes()) {
            Ok(b) => ctx.memory.write::<u32>(errors, b),
            Err(_) => log::warn!("d3dx: {api}: no heap for the error message buffer"),
        }
    }
    E_FAIL
}

/// A C string argument as Memory::read_str reads it (NULL: ""), the key's S().
fn arg_str(ctx: &Context, p: u32) -> String {
    if p == 0 {
        String::new()
    } else {
        ctx.memory.read_str(p)
    }
}

/// The main file of a FromFile call: through the game's include (Open with D3DXINC_LOCAL and
/// no parent), else the file itself. None: Wine's D3DXERR_INVALIDDATA.
// Wine: dlls/d3dx9_36/shader.c D3DXCompileShaderFromFileW (ID3DXInclude_Open, or
// d3dx_include_from_file_open)
fn read_main_file(ctx: &mut Context, name: u32, include: u32) -> Option<Vec<u8>> {
    if include != 0 {
        // The caller's bytes as they are (issue 558: decoding them as Latin-1 and re-encoding
        // as UTF-8 changed every name byte >= 0x80).
        let n = shader::cstr(ctx, name)?;
        return store::open_include(ctx, include, &n);
    }
    texture::read_file_ex(ctx, name, true).ok()
}

/// `bytes` in guest memory for the length of `f`.
fn with_guest_copy(
    ctx: &mut Context,
    bytes: &[u8],
    f: impl FnOnce(&mut Context, u32) -> u32,
) -> u32 {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX).max(4);
    let Some(p) = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, len)
    else {
        return 0x8007_000e; // E_OUTOFMEMORY (Heap::alloc would panic)
    };
    if !crate::guest::write_bytes(&mut ctx.memory, p, bytes) {
        kernel32::lock().process_heap.free(&mut ctx.memory, p);
        return 0x8007_000e;
    }
    let hr = f(ctx, p);
    kernel32::lock().process_heap.free(&mut ctx.memory, p);
    hr
}

/// D3DXCompileShader's work on the source's bytes.
#[allow(clippy::too_many_arguments)]
fn compile_shader(
    ctx: &mut Context,
    api: &str,
    source: &[u8],
    defines: u32,
    function: u32,
    profile: u32,
    flags: u32,
    inc: store::IncludeFrom,
    shader: u32,
    errors: u32,
    constant_table: u32,
) -> u32 {
    // vkd3d_D3DCompile2VKD3D clears the messages; d3dx9 (< 42) clears the shader.
    if shader != 0 {
        ctx.memory.write::<u32>(shader, 0);
    }
    if errors != 0 {
        ctx.memory.write::<u32>(errors, 0);
    }
    let defs = read_defines(ctx, defines);
    let (fun, prof) = (arg_str(ctx, function), arg_str(ctx, profile));
    let key = store::shader_key(source, &defs, flags, &fun, &prof);
    store::capture_shader(
        ctx,
        &key,
        source,
        &defs,
        flags,
        (function != 0).then_some(fun.as_str()),
        (profile != 0).then_some(prof.as_str()),
        inc,
    );
    let Some(blob) = store::lookup_ext(&key, "cso") else {
        store::report_miss(api, &key, "cso");
        return compile_failed(ctx, api, &key, "cso", errors);
    };
    log::info!(
        "d3dx: {api} {fun} {prof} {key}: {} bytes from the store",
        blob.len()
    );
    let buf = match new_buffer(ctx, &blob) {
        Ok(b) => b,
        Err(hr) => return hr,
    };
    let mut hr = S_OK;
    if constant_table != 0 {
        // Wine: D3DXGetShaderConstantTable of the compiled shader; on failure the shader goes.
        let code = ID3DXBuffer::GetBufferPointer(ctx, buf);
        hr = ctab::D3DXGetShaderConstantTable(ctx, code, constant_table);
        if hr != S_OK {
            ID3DXBuffer::Release(ctx, buf);
            return hr;
        }
    }
    if shader != 0 {
        ctx.memory.write::<u32>(shader, buf);
    } else {
        ID3DXBuffer::Release(ctx, buf);
    }
    hr
}

/// HRESULT (const char *data; UINT length; const D3DXMACRO *defines; ID3DXInclude *include;
/// const char *function; const char *profile; DWORD flags; ID3DXBuffer **shader;
/// ID3DXBuffer **error_msgs; ID3DXConstantTable **constant_table)
// Wine: dlls/d3dx9_36/shader.c D3DXCompileShader
#[win32_derive::dllexport]
#[allow(clippy::too_many_arguments)]
pub fn D3DXCompileShader(
    ctx: &mut Context,
    data: u32,
    length: u32,
    defines: u32,
    include: u32,
    function: u32,
    profile: u32,
    flags: u32,
    shader: u32,
    error_msgs: u32,
    constant_table: u32,
) -> u32 {
    note("D3DXCompileShader");
    let source = source_bytes(ctx, data, length);
    compile_shader(
        ctx,
        "D3DXCompileShader",
        &source,
        defines,
        function,
        profile,
        flags,
        store::IncludeFrom::Guest(include),
        shader,
        error_msgs,
        constant_table,
    )
}

/// HRESULT (const char *filename; const D3DXMACRO *defines; ID3DXInclude *include;
/// const char *entrypoint; const char *profile; DWORD flags; ID3DXBuffer **shader;
/// ID3DXBuffer **error_messages; ID3DXConstantTable **constant_table)
// Wine: dlls/d3dx9_36/shader.c D3DXCompileShaderFromFileA, D3DXCompileShaderFromFileW
#[win32_derive::dllexport]
#[allow(clippy::too_many_arguments)]
pub fn D3DXCompileShaderFromFileA(
    ctx: &mut Context,
    filename: u32,
    defines: u32,
    include: u32,
    entrypoint: u32,
    profile: u32,
    flags: u32,
    shader: u32,
    error_messages: u32,
    constant_table: u32,
) -> u32 {
    note("D3DXCompileShaderFromFileA");
    if filename == 0 {
        return D3DXERR_INVALIDDATA;
    }
    let Some(source) = read_main_file(ctx, filename, include) else {
        return D3DXERR_INVALIDDATA;
    };
    // With no include, D3DX opens the file's #includes from its directory
    // (d3dx_include_from_file): the capture records them the same way.
    let main = arg_str(ctx, filename);
    let inc = match include {
        0 => store::IncludeFrom::File(&main),
        p => store::IncludeFrom::Guest(p),
    };
    compile_shader(
        ctx,
        "D3DXCompileShaderFromFileA",
        &source,
        defines,
        entrypoint,
        profile,
        flags,
        inc,
        shader,
        error_messages,
        constant_table,
    )
}

/// D3DXPreprocessShader's work: the stored text, with the NUL vkd3d adds to the buffer.
fn preprocess(
    ctx: &mut Context,
    api: &str,
    source: &[u8],
    defines: u32,
    shader: u32,
    errors: u32,
) -> u32 {
    if errors != 0 {
        ctx.memory.write::<u32>(errors, 0);
    }
    let defs = read_defines(ctx, defines);
    let key = store::key(source, &defs, 0);
    let Some(mut text) = store::lookup_ext(&key, "pp") else {
        store::report_miss(api, &key, "pp");
        return compile_failed(ctx, api, &key, "pp", errors);
    };
    // Wine: libs/vkd3d vkd3d_utils_main.c D3DPreprocessVKD3D: the size counts the terminator.
    text.push(0);
    if shader != 0 {
        let b = match new_buffer(ctx, &text) {
            Ok(b) => b,
            Err(hr) => return hr,
        };
        ctx.memory.write::<u32>(shader, b);
    }
    S_OK
}

/// HRESULT (const char *data; UINT data_len; const D3DXMACRO *defines; ID3DXInclude *include;
/// ID3DXBuffer **shader; ID3DXBuffer **error_messages)
// Wine: dlls/d3dx9_36/shader.c D3DXPreprocessShader (D3DPreprocess)
#[win32_derive::dllexport]
pub fn D3DXPreprocessShader(
    ctx: &mut Context,
    data: u32,
    data_len: u32,
    defines: u32,
    _include: u32,
    shader: u32,
    error_messages: u32,
) -> u32 {
    note("D3DXPreprocessShader");
    let source = source_bytes(ctx, data, data_len);
    preprocess(
        ctx,
        "D3DXPreprocessShader",
        &source,
        defines,
        shader,
        error_messages,
    )
}

/// HRESULT (const char *filename; const D3DXMACRO *defines; ID3DXInclude *include;
/// ID3DXBuffer **shader; ID3DXBuffer **error_messages)
// Wine: dlls/d3dx9_36/shader.c D3DXPreprocessShaderFromFileA, D3DXPreprocessShaderFromFileW
#[win32_derive::dllexport]
pub fn D3DXPreprocessShaderFromFileA(
    ctx: &mut Context,
    filename: u32,
    defines: u32,
    include: u32,
    shader: u32,
    error_messages: u32,
) -> u32 {
    note("D3DXPreprocessShaderFromFileA");
    if filename == 0 {
        return D3DXERR_INVALIDDATA;
    }
    let Some(source) = read_main_file(ctx, filename, include) else {
        return D3DXERR_INVALIDDATA;
    };
    preprocess(
        ctx,
        "D3DXPreprocessShaderFromFileA",
        &source,
        defines,
        shader,
        error_messages,
    )
}

/// HRESULT (IDirect3DDevice9 *device; const char *srcfile; const D3DXMACRO *defines;
/// ID3DXInclude *include; DWORD flags; ID3DXEffectPool *pool; ID3DXEffect **effect;
/// ID3DXBuffer **compilation_errors)
// Wine: dlls/d3dx9_36/effect.c D3DXCreateEffectFromFileA, D3DXCreateEffectFromFileExA/ExW
#[win32_derive::dllexport]
#[allow(clippy::too_many_arguments)]
pub fn D3DXCreateEffectFromFileA(
    ctx: &mut Context,
    device: u32,
    srcfile: u32,
    defines: u32,
    include: u32,
    flags: u32,
    pool: u32,
    effect: u32,
    compilation_errors: u32,
) -> u32 {
    note("D3DXCreateEffectFromFileA");
    if device == 0 || srcfile == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(source) = read_main_file(ctx, srcfile, include) else {
        return D3DXERR_INVALIDDATA;
    };
    let len = source.len() as u32;
    with_guest_copy(ctx, &source, |ctx, p| {
        D3DXCreateEffect(
            ctx,
            device,
            p,
            len,
            defines,
            include,
            flags,
            pool,
            effect,
            compilation_errors,
        )
    })
}

/// HRESULT (const char *srcfile; const D3DXMACRO *defines; ID3DXInclude *include; DWORD flags;
/// ID3DXEffectCompiler **compiler; ID3DXBuffer **parse_errors)
// Wine: dlls/d3dx9_36/effect.c D3DXCreateEffectCompilerFromFileA/W (map_view_of_file)
#[win32_derive::dllexport]
pub fn D3DXCreateEffectCompilerFromFileA(
    ctx: &mut Context,
    srcfile: u32,
    defines: u32,
    include: u32,
    flags: u32,
    compiler: u32,
    parse_errors: u32,
) -> u32 {
    note("D3DXCreateEffectCompilerFromFileA");
    if srcfile == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Ok(source) = texture::read_file_ex(ctx, srcfile, false) else {
        return D3DXERR_INVALIDDATA;
    };
    let len = source.len() as u32;
    with_guest_copy(ctx, &source, |ctx, p| {
        D3DXCreateEffectCompiler(ctx, p, len, defines, include, flags, compiler, parse_errors)
    })
}
