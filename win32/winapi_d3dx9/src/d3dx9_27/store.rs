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
//!   `inc/` by lower-cased name (an `include-collision <name>` line when inc/ already holds
//!   another file by that name), read through the game's ID3DXInclude, or, for
//!   D3DXCompileShaderFromFileA with none, from the including file's directory as D3DX's
//!   file-system include does. (D3DXCreateEffectFromFileA with none records no includes.)
//!   Failures are logged; "captured" is logged only once both files are written.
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

/// Where a capture finds a compile's includes (as the D3DX call would).
#[derive(Clone, Copy, Debug)]
pub enum IncludeFrom<'a> {
    /// The game's ID3DXInclude. 0: none (an in-memory call with a NULL include: D3DX passes
    /// NULL on, so an `#include` fails there too and nothing is recorded).
    Guest(u32),
    /// A FromFile call with a NULL include: D3DX's file-system include
    /// (d3dx_include_from_file), the main file being this guest path.
    File(&'a str),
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
    capture_meta(
        ctx,
        key,
        source,
        defines,
        flags,
        IncludeFrom::Guest(include),
        None,
    );
}

/// THESEUS_FX_CAPTURE for a shader compile (`.cso`): also its function and profile, so
/// tools/shadercap/replay.py can recompile it with the game's own d3dx9 under Wine. A NULL
/// function or profile is a bare `function`/`profile` line, "" is `function ` (one space).
#[cfg(not(target_family = "wasm"))]
#[allow(clippy::too_many_arguments)]
pub fn capture_shader(
    ctx: &mut Context,
    key: &str,
    source: &[u8],
    defines: &[(String, String)],
    flags: u32,
    function: Option<&str>,
    profile: Option<&str>,
    inc: IncludeFrom,
) {
    capture_meta(
        ctx,
        key,
        source,
        defines,
        flags,
        inc,
        Some((function, profile)),
    );
}

/// The file d3dx_include_from_file opens for `name` included from `parent`: the parent's
/// path up to its last '\\', then the name with '/' turned into '\\' (deusex-web
/// tools/shadercap/shim/shadercap.c fs_open does the same).
// provenance: wine-informed dlls/d3dx9_36/shader.c d3dx_include_from_file_open
#[cfg(not(target_family = "wasm"))]
fn from_file_path(parent: &str, name: &str) -> String {
    let dir = parent
        .rfind('\\')
        .and_then(|i| parent.get(..=i))
        .unwrap_or("");
    format!("{dir}{}", name.replace('/', "\\"))
}

/// The capture is read back a line at a time (replay.py reads in text mode, where '\r' ends a
/// line too), so a string holding either can't be written.
#[cfg(not(target_family = "wasm"))]
fn one_line(s: &str) -> bool {
    !s.contains(['\n', '\r'])
}

/// capture/capture_shader's work: true when both `<key>.fx` and `<key>.txt` were written.
/// Every failure is logged; an include that can't be read or saved is logged but still
/// recorded by name (so replay.py skips the request and says why).
#[cfg(not(target_family = "wasm"))]
fn capture_meta(
    ctx: &mut Context,
    key: &str,
    source: &[u8],
    defines: &[(String, String)],
    flags: u32,
    inc: IncludeFrom,
    shader: Option<(Option<&str>, Option<&str>)>,
) -> bool {
    let Ok(dir) = envvar::var("THESEUS_FX_CAPTURE") else {
        return false;
    };
    let mut meta = format!("flags {flags:#x}\n");
    if let Some((function, profile)) = shader {
        for (word, s) in [("function", function), ("profile", profile)] {
            match s {
                None => meta.push_str(&format!("{word}\n")),
                Some(s) if one_line(s) => meta.push_str(&format!("{word} {s}\n")),
                Some(s) => {
                    log::warn!("d3dx: capture {key}: not captured, line break in the {word} {s:?}");
                    return false;
                }
            }
        }
    }
    for (n, v) in defines {
        if !one_line(n) || !one_line(v) {
            log::warn!("d3dx: capture {key}: not captured, line break in the define {n:?}={v:?}");
            return false;
        }
        meta.push_str(&format!("define {n}={v}\n"));
    }
    let inc_dir = format!("{dir}/inc");
    if let Err(e) = std::fs::create_dir_all(&inc_dir) {
        log::warn!("d3dx: capture {key}: can't create {inc_dir}: {e}");
    }
    // (name, the path of the file that includes it: IncludeFrom::File only)
    let mut todo: Vec<(String, String)> = match inc {
        IncludeFrom::Guest(0) => Vec::new(),
        IncludeFrom::Guest(_) => includes(source)
            .into_iter()
            .map(|n| (n, String::new()))
            .collect(),
        IncludeFrom::File(main) => {
            let main = main.replace('/', "\\");
            includes(source)
                .into_iter()
                .map(|n| (n, main.clone()))
                .collect()
        }
    };
    let mut seen = std::collections::HashSet::new();
    let mut walked = 0usize;
    while let Some((name, parent)) = todo.pop() {
        if !one_line(&name) {
            log::warn!("d3dx: capture {key}: not captured, line break in the include {name:?}");
            return false;
        }
        let (data, path) = match inc {
            IncludeFrom::Guest(include) => {
                if !seen.insert(name.to_ascii_lowercase()) {
                    continue;
                }
                (open_include(ctx, include, name.as_bytes()), String::new())
            }
            IncludeFrom::File(_) => {
                let path = from_file_path(&parent, &name);
                // Seen by the file it resolves to (".." applied), not by its text: a cycle
                // through ".." (a.h -> sub/x.h -> ../a.h) spells each visit differently.
                let host = kernel32::resolve_path(&path);
                if !seen.insert(host.to_string_lossy().to_ascii_lowercase()) {
                    continue;
                }
                (host::fs::read(&host).ok(), path)
            }
        };
        walked = walked.saturating_add(1);
        if walked > MAX_INCLUDES {
            log::warn!(
                "d3dx: capture {key}: more than {MAX_INCLUDES} includes; {name} and the rest not recorded"
            );
            meta.push_str(&format!("include {name}\n"));
            break;
        }
        meta.push_str(&format!("include {name}\n"));
        let Some(data) = data else {
            log::warn!("d3dx: capture {key}: include {name} not read; recorded by name only");
            continue;
        };
        todo.extend(includes(&data).into_iter().map(|n| (n, path.clone())));
        if !save_include(key, &inc_dir, &name, &data) {
            // inc/ holds another file under this name: the ingest would build against it.
            meta.push_str(&format!("include-collision {name}\n"));
        }
    }
    let fx = format!("{dir}/{key}.fx");
    if let Err(e) = std::fs::write(&fx, source) {
        log::warn!("d3dx: capture {key}: can't write {fx}: {e}");
        return false;
    }
    let txt = format!("{dir}/{key}.txt");
    if let Err(e) = std::fs::write(&txt, meta) {
        log::warn!("d3dx: capture {key}: can't write {txt}: {e}");
        return false;
    }
    log::info!("d3dx: captured compile {key}");
    true
}

/// A capture's bound on the includes it walks (a backstop: a walk ends anyway, each file once).
#[cfg(not(target_family = "wasm"))]
const MAX_INCLUDES: usize = 256;

/// An include's bytes as `inc/<its lower-cased file name>` (the name an ingest's include path
/// finds). False: a different file is already there under that name (a collision: logged,
/// the first one kept, and the caller marks it in the .txt).
#[cfg(not(target_family = "wasm"))]
fn save_include(key: &str, inc_dir: &str, name: &str, data: &[u8]) -> bool {
    let lower = name.to_ascii_lowercase();
    let base = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
    if matches!(base, "" | "." | "..") {
        log::warn!("d3dx: capture {key}: include {name} has no file name; not saved");
        return true;
    }
    let path = format!("{inc_dir}/{base}");
    match std::fs::read(&path) {
        Ok(old) if old == data => true,
        Ok(_) => {
            log::warn!(
                "d3dx: capture {key}: include {name}: {path} already holds a different file (name collision); kept the first"
            );
            false
        }
        Err(_) => {
            if let Err(e) = std::fs::write(&path, data) {
                log::warn!("d3dx: capture {key}: can't write {path}: {e}");
            }
            true
        }
    }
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
    _: Option<&str>,
    _: Option<&str>,
    _: IncludeFrom,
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
