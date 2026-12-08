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
pub(super) fn open_include(ctx: &mut Context, include: u32, name: &str) -> Option<Vec<u8>> {
    let (scratch, name_ptr) = {
        let k = kernel32::lock();
        let scratch = k.process_heap.alloc(&mut ctx.memory, 8);
        let name_ptr = k.process_heap.alloc(&mut ctx.memory, name.len() as u32 + 1);
        (scratch, name_ptr)
    };
    ctx.memory[name_ptr..][..name.len()].copy_from_slice(name.as_bytes());
    ctx.memory.write::<u8>(name_ptr + name.len() as u32, 0);
    ctx.memory.write::<[u32; 2]>(scratch, [0, 0]);
    let vtable: u32 = ctx.memory.read(include);
    let open: u32 = ctx.memory.read(vtable);
    let close: u32 = ctx.memory.read(vtable + 4);
    // HRESULT Open(this, D3DXINCLUDE_TYPE (0 local), name, parent data, ppData, pBytes)
    let f = ctx.indirect32(open);
    let hr = ctx.call_guest(f, &[include, 0, name_ptr, 0, scratch, scratch + 4]);
    let [data, bytes]: [u32; 2] = ctx.memory.read(scratch);
    let out = if hr == 0 && data != 0 {
        let v = ctx.memory[data..][..bytes as usize].to_vec();
        let f = ctx.indirect32(close);
        ctx.call_guest(f, &[include, data]);
        Some(v)
    } else {
        log::warn!("d3dx: include {name} not opened ({hr:#x})");
        None
    };
    let k = kernel32::lock();
    k.process_heap.free(&mut ctx.memory, scratch);
    k.process_heap.free(&mut ctx.memory, name_ptr);
    out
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
    let Ok(dir) = std::env::var("THESEUS_FX_CAPTURE") else {
        return;
    };
    let _ = std::fs::create_dir_all(format!("{dir}/inc"));
    let _ = std::fs::write(format!("{dir}/{key}.fx"), source);
    let mut meta = format!("flags {flags:#x}\n");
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
            if let Some(data) = open_include(ctx, include, &name) {
                todo.extend(includes(&data));
                let _ = std::fs::write(path, data);
            }
        }
    }
    let _ = std::fs::write(format!("{dir}/{key}.txt"), meta);
    log::info!("d3dx: captured effect {key}");
}

#[cfg(target_family = "wasm")]
pub fn capture(_: &mut Context, _: &str, _: &[u8], _: &[(String, String)], _: u32, _: u32) {}
