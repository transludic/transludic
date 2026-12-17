//! Compiled effects, made offline: the game compiles HLSL effects at run time
//! (D3DXCreateEffectCompiler + CompileEffect), and there is no HLSL compiler here. An ingest step
//! (deusex-web hitmanbm/fx_ingest.py, with vkd3d-shader) compiles every effect a capture run
//! saw; at run time CompileEffect serves the result, keyed by the source, the defines and the
//! flags.
//!
//! - The store is a directory of `<key>.fxo` files in the game's file tree (THESEUS_FX_STORE, a
//!   guest path; default `theseus-fx` in the current directory), read through the same file
//!   layer as the game's own files, so it works in the browser from the per-user game files.
//! - THESEUS_FX_CAPTURE=<host dir> (native only) saves what an ingest needs for each compile:
//!   `<key>.fx` (the source), `<key>.txt` (defines and flags) and the files it includes, under
//!   `inc/` by lower-cased name, read through the game's ID3DXInclude.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::kernel32;

/// FNV-1a, 64 bits.
pub fn fnv64(data: &[u8], seed: u64) -> u64 {
    data.iter()
        .fold(seed, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

pub const FNV_SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// The key of a compile (deusex-web tools/shadercap/capkey.py, KEY SPEC v1): the source's
/// hash, then a hash of the defines and flags. An effect's key (`.fxo`); a preprocess (`.pp`)
/// is keyed the same with flags 0.
pub fn key(source: &[u8], defines: &[(String, String)], flags: u32) -> String {
    key_tail(source, defines, flags, &[])
}

/// A shader compile's key (`.cso`): the defines and flags, then the tail
/// `function\0profile\0` (a NULL pointer as "").
pub fn shader_key(
    source: &[u8],
    defines: &[(String, String)],
    flags: u32,
    function: &str,
    profile: &str,
) -> String {
    let mut tail = Vec::new();
    for s in [function, profile] {
        tail.extend_from_slice(s.as_bytes());
        tail.push(0);
    }
    key_tail(source, defines, flags, &tail)
}

fn key_tail(source: &[u8], defines: &[(String, String)], flags: u32, tail: &[u8]) -> String {
    let mut d = Vec::new();
    for (n, v) in defines {
        d.extend_from_slice(n.as_bytes());
        d.push(b'=');
        d.extend_from_slice(v.as_bytes());
        d.push(0);
    }
    d.extend_from_slice(&flags.to_le_bytes());
    d.extend_from_slice(tail);
    format!(
        "{:016x}-{:016x}",
        fnv64(source, FNV_SEED),
        fnv64(&d, FNV_SEED)
    )
}

fn store_dir() -> String {
    host::env_var("THESEUS_FX_STORE").unwrap_or_else(|| "theseus-fx".to_string())
}

/// The compiled effect stored for `key`, if the ingest made one.
pub fn lookup(key: &str) -> Option<Vec<u8>> {
    lookup_ext(key, "fxo")
}

/// The store's `<key>.<ext>` (fxo: an effect, cso: a shader, pp: preprocessed text).
pub fn lookup_ext(key: &str, ext: &str) -> Option<Vec<u8>> {
    let path = kernel32::resolve_path(&format!("{}\\{key}.{ext}", store_dir()));
    host::fs::read(&path).ok()
}

/// A compile the store has no result for: a `THESEUS_SHADER_STORE_MISS {json}` report (the
/// page's telemetry on the web), naming the call and the key, for the next shadercap ingest.
pub fn report_miss(api: &str, key: &str, ext: &str) {
    log::warn!("d3dx: {api}: no {key}.{ext} in the shader store (tools/shadercap)");
    host::report(
        "shader_store_miss",
        &format!(r#"{{"api":"{api}","key":"{key}","ext":"{ext}"}}"#),
    );
}

/// `#include` names in HLSL source ("..." and <...>), conditionals ignored.
pub fn includes(src: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(src);
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim_start();
        let Some(rest) = l.strip_prefix('#') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix("include") else {
            continue;
        };
        let rest = rest.trim();
        let (open, close) = match rest.chars().next() {
            Some('"') => ('"', '"'),
            Some('<') => ('<', '>'),
            _ => continue,
        };
        let inner = &rest[open.len_utf8()..];
        if let Some(end) = inner.find(close) {
            out.push(inner[..end].to_string());
        }
    }
    out
}

/// Call the game's ID3DXInclude::Open for `name` (local include): the file's bytes.
/// None when the scratch blocks don't fit, Open fails (FAILED(hr), as Wine tests it), or the
/// data/size Open returns isn't guest memory (logged as a bad pointer: Wine hands them to
/// vkd3d, which would fault). Close follows every successful Open.
// Wine: dlls/d3dx9_36/effect.c D3DXCreateEffectFromFileExW (ID3DXInclude_Open(include,
// D3DXINC_LOCAL, name, NULL, &buffer, &size), FAILED(ret) is an error, ID3DXInclude_Close on the
// buffer after use)
/// `name` is the include's name as the program's bytes (an ANSI string: Wine hands the
/// caller's char * to ID3DXInclude::Open unconverted), not decoded text.
pub(super) fn open_include(ctx: &mut Context, include: u32, name: &[u8]) -> Option<Vec<u8>> {
    let mut cname = name.to_vec();
    cname.push(0);
    let (scratch, name_ptr) = {
        let k = kernel32::lock();
        let scratch = k.process_heap.try_alloc(&mut ctx.memory, 8);
        let name_len = u32::try_from(cname.len()).ok();
        let name_ptr = name_len.and_then(|n| k.process_heap.try_alloc(&mut ctx.memory, n));
        (scratch, name_ptr)
    };
    let shown = String::from_utf8_lossy(name);
    let out = match (scratch, name_ptr) {
        (Some(scratch), Some(name_ptr)) => {
            call_open(ctx, include, &shown, &cname, scratch, name_ptr)
        }
        _ => {
            log::warn!("d3dx: include {shown}: no room for the call's blocks");
            None
        }
    };
    let k = kernel32::lock();
    for p in [scratch, name_ptr].into_iter().flatten() {
        k.process_heap.free(&mut ctx.memory, p);
    }
    out
}

/// open_include's guest calls, once its blocks are allocated.
fn call_open(
    ctx: &mut Context,
    include: u32,
    name: &str,
    cname: &[u8],
    scratch: u32,
    name_ptr: u32,
) -> Option<Vec<u8>> {
    let rd = |ctx: &Context, at: u32| {
        crate::guest::bytes(&ctx.memory, at, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
    };
    if !crate::guest::write_bytes(&mut ctx.memory, name_ptr, cname)
        || !crate::guest::write_bytes(&mut ctx.memory, scratch, &[0; 8])
    {
        return None;
    }
    let Some(vtable) = rd(ctx, include) else {
        crate::guest::bad_pointer("ID3DXInclude::Open", include);
        return None;
    };
    let (Some(open), Some(close)) = (rd(ctx, vtable), rd(ctx, vtable.wrapping_add(4))) else {
        crate::guest::bad_pointer("ID3DXInclude::Open", vtable);
        return None;
    };
    // HRESULT Open(this, D3DXINCLUDE_TYPE (0 local), name, parent data, ppData, pBytes)
    let f = ctx.indirect32(open);
    let hr = ctx.call_guest(
        f,
        &[include, 0, name_ptr, 0, scratch, scratch.wrapping_add(4)],
    );
    if hr & 0x8000_0000 != 0 {
        log::warn!("d3dx: include {name} not opened ({hr:#x})");
        return None;
    }
    let data = rd(ctx, scratch).unwrap_or(0);
    let bytes = rd(ctx, scratch.wrapping_add(4)).unwrap_or(0);
    let v = crate::guest::bytes(&ctx.memory, data, bytes as usize).map(<[u8]>::to_vec);
    if v.is_none() {
        crate::guest::bad_pointer("ID3DXInclude::Open (data)", data);
    }
    let f = ctx.indirect32(close);
    ctx.call_guest(f, &[include, data]);
    v
}

/// THESEUS_FX_CAPTURE: save a compile's source, defines, flags and includes.
#[cfg(not(target_family = "wasm"))]
pub fn capture(
    ctx: &mut Context,
    key: &str,
    source: &[u8],
    defines: &[(String, String)],
    flags: u32,
    include: u32,
) {
    capture_meta(ctx, key, source, defines, flags, include, "");
}

/// THESEUS_FX_CAPTURE for a shader compile (`.cso`): also its function and profile, so
/// tools/shadercap/replay.py can recompile it with the game's own d3dx9 under Wine.
#[cfg(not(target_family = "wasm"))]
#[allow(clippy::too_many_arguments)]
pub fn capture_shader(
    ctx: &mut Context,
    key: &str,
    source: &[u8],
    defines: &[(String, String)],
    flags: u32,
    function: &str,
    profile: &str,
    include: u32,
) {
    let extra = format!("function {function}\nprofile {profile}\n");
    capture_meta(ctx, key, source, defines, flags, include, &extra);
}

#[cfg(not(target_family = "wasm"))]
fn capture_meta(
    ctx: &mut Context,
    key: &str,
    source: &[u8],
    defines: &[(String, String)],
    flags: u32,
    include: u32,
    extra: &str,
) {
    let Ok(dir) = envvar::var("THESEUS_FX_CAPTURE") else {
        return;
    };
    let _ = std::fs::create_dir_all(format!("{dir}/inc"));
    let _ = std::fs::write(format!("{dir}/{key}.fx"), source);
    let mut meta = format!("flags {flags:#x}\n{extra}");
    for (n, v) in defines {
        meta.push_str(&format!("define {n}={v}\n"));
    }
    if include != 0 {
        let mut todo = includes(source);
        let mut seen = std::collections::HashSet::new();
        while let Some(name) = todo.pop() {
            let lower = name.to_ascii_lowercase();
            if !seen.insert(lower.clone()) {
                continue;
            }
            meta.push_str(&format!("include {name}\n"));
            let path = format!(
                "{dir}/inc/{}",
                lower.rsplit(['/', '\\']).next().unwrap_or(&lower)
            );
            if let Some(data) = open_include(ctx, include, name.as_bytes()) {
                todo.extend(includes(&data));
                let _ = std::fs::write(path, data);
            }
        }
    }
    let _ = std::fs::write(format!("{dir}/{key}.txt"), meta);
    log::info!("d3dx: captured compile {key}");
}

#[cfg(target_family = "wasm")]
pub fn capture(_: &mut Context, _: &str, _: &[u8], _: &[(String, String)], _: u32, _: u32) {}

#[cfg(target_family = "wasm")]
#[allow(clippy::too_many_arguments)]
pub fn capture_shader(
    _: &mut Context,
    _: &str,
    _: &[u8],
    _: &[(String, String)],
    _: u32,
    _: &str,
    _: &str,
    _: u32,
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ID3DXInclude pointer (or its vtable) outside guest memory: no include, no guest call,
    /// no panic; the scratch blocks are freed either way.
    #[test]
    fn open_include_bad_pointers() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::open_include_bad_pointers"),
            || {
                // A context with kernel32's state and a process heap.
                let mut ctx = super::super::image_tests::big_context();
                assert_eq!(open_include(&mut ctx, 0xffff_fff0, b"a.fxh"), None);
                // A vtable pointer past guest memory.
                crate::guest::write_bytes(&mut ctx.memory, 0x100, &0xffff_fff0u32.to_le_bytes());
                assert_eq!(open_include(&mut ctx, 0x100, b"a.fxh"), None);
            },
        );
    }
}
