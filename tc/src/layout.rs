//! Multi-module programs (tc --layout): an exe plus the DLLs it loads, each translated by its
//! own tc run into its own crate. Every run reads the same layout file and derives the same
//! facts from it, so the separately translated modules agree on:
//!   - where each module's image lives (DLLs are rebased into one compact range, since several
//!     share a preferred base);
//!   - every module's export addresses, so an import from another module of the program is
//!     resolved statically to real code or data;
//!   - one program-wide numbering of builtins (system imports provided by winapi), so the
//!     synthetic addresses of different modules don't collide.
//!
//! Layout file: one module per line, `<file on disk> <Windows path>`, the exe first; '#' starts
//! a comment. `exe_base <addr>` (before the exe's line) places the exe there instead of its
//! preferred base, applying its relocations: UnrealTournament.exe prefers 0x10900000, which
//! would leave the guest memory below it (runtime GUEST_SIZE) mostly unused.

use std::collections::{BTreeSet, HashMap};

/// Where the first DLL goes; the rest follow it.
const DLL_BASE: u32 = 0x0100_0000;
/// First builtin (system import) address.
pub const BUILTIN_BASE: u32 = 0xfafb_0000;

/// Imports that stay builtins although the program has the module that exports them: their
/// calls are emitted inline (see codegen::func), and the translated module's own copy is
/// only reached from inside that module.
pub fn is_intrinsic(dll: &str, func: &str) -> bool {
    dll == "msvcrt" && func == "_ftol"
}

pub struct LayoutModule {
    pub file: String,
    pub win_path: String,
    /// Lowercased file name without extension, as import tables name it.
    pub stem: String,
    pub base: u32,
    pub size: u32,
    /// Export name -> address, and ordinal -> address, at `base`.
    pub exports: HashMap<String, u32>,
    pub ordinals: HashMap<u32, u32>,
    /// (dll stem, function) for every import.
    pub imports: Vec<(String, String)>,
}

impl LayoutModule {
    /// The page after the image, for the module's import-related data (COM vtables, dynamic
    /// exports).
    pub fn extra_page(&self) -> u32 {
        self.base + runtime::round_to_page(self.size)
    }
}

pub struct Layout {
    pub modules: Vec<LayoutModule>,
    /// 32, or 64 for a program of x86-64 modules: builtins are their `_win64` wrappers.
    pub bits: u32,
    /// Program-wide builtin addresses, by (dll stem, function).
    pub builtins: HashMap<(String, String), u32>,
}

/// The winapi module that provides an import-table DLL name (a stem, e.g. "kernel32"): its
/// own, except for DLLs that are another build of a winapi module (SDL2's 64-bit Windows
/// build is SDL264.dll).
pub fn winapi_dll(stem: &str) -> String {
    match stem {
        "sdl264" => "sdl2",
        s => s,
    }
    .to_string()
}

pub fn stem(name: &str) -> String {
    let name = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    match name.rsplit_once('.') {
        Some((s, _)) => s.to_string(),
        None => name,
    }
}

/// The end of an image placed at `base`: the image, its extra page, then 64K alignment like
/// Windows.
fn image_end(base: u32, size: u32) -> u32 {
    (base + runtime::round_to_page(size) + 0x1000 + 0xffff) & !0xffff
}

/// Where a DLL of `size` bytes goes: at `next`, unless it would overlap the exe's range, then
/// right after it.
fn dll_base(next: u32, size: u32, exe: &std::ops::Range<u32>) -> u32 {
    if next < exe.end && image_end(next, size) > exe.start {
        exe.end
    } else {
        next
    }
}

/// The PE image as the loader would map it at its preferred base (headers and sections).
fn map_image(buf: &[u8], pe: &exe::PE) -> Vec<u8> {
    let mut img = vec![0u8; pe.opt_header.SizeOfImage as usize];
    let hdr = 0x1000.min(buf.len()).min(img.len());
    img[..hdr].copy_from_slice(&buf[..hdr]);
    for sec in &pe.sections {
        let raw = &buf[sec.PointerToRawData as usize..][..sec.SizeOfRawData as usize];
        let at = sec.VirtualAddress as usize;
        let n = raw.len().min(img.len().saturating_sub(at));
        img[at..at + n].copy_from_slice(&raw[..n]);
    }
    img
}

impl Layout {
    pub fn load(path: &str) -> anyhow::Result<Layout> {
        let text = std::fs::read_to_string(path)?;
        let dir = std::path::Path::new(path)
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let mut modules = Vec::new();
        let mut dynamic = Vec::new();
        let mut next_dll = DLL_BASE;
        // Where the exe lies (its image, extra page and 64K alignment), which no DLL may overlap.
        let mut exe_range = 0..0;
        let mut bits = 32;
        let mut exe_base: Option<u32> = None;
        for line in text.lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            // "dynamic <dll>": the program loads <dll> by name (LoadLibrary), so include
            // winapi's dynamic exports for it even though nothing imports it.
            if let Some(dll) = line.strip_prefix("dynamic ") {
                dynamic.push(stem(dll.trim()));
                continue;
            }
            if let Some(addr) = line.strip_prefix("exe_base ") {
                let addr = addr.trim();
                let addr = u32::from_str_radix(addr.trim_start_matches("0x"), 16)
                    .map_err(|e| anyhow::anyhow!("{path}: exe_base {addr}: {e}"))?;
                anyhow::ensure!(modules.is_empty(), "{path}: exe_base after the exe");
                exe_base = Some(addr);
                continue;
            }
            let (file, win_path) = line.split_once(char::is_whitespace).ok_or_else(|| {
                anyhow::anyhow!("{path}: expected '<file> <windows path>': {line}")
            })?;
            let file = dir.join(file).to_string_lossy().to_string();
            let buf = std::fs::read(&file).map_err(|e| anyhow::anyhow!("{file}: {e}"))?;
            let exe::Parse::PE(pe) = exe::parse(&buf)? else {
                anyhow::bail!("{file}: not a PE file");
            };
            let img = map_image(&buf, &pe);
            let size = pe.opt_header.SizeOfImage;
            if modules.is_empty() {
                bits = pe.bits;
            } else if pe.bits != bits {
                anyhow::bail!("{file}: a {}-bit module in a {bits}-bit program", pe.bits);
            }
            let base = if modules.is_empty() {
                // The exe stays put (usually it has no relocations), unless it is a 64-bit
                // image above 4 GB, which is rebased like the DLLs (see x64/PLAN.md).
                let b = exe_base
                    .unwrap_or(u32::try_from(pe.image_base).unwrap_or(crate::exe::X64_EXE_BASE));
                exe_range = b..image_end(b, size);
                b
            } else {
                // DLLs go one after another from DLL_BASE, skipping the exe's range wherever it
                // lies: after an exe that starts below DLL_BASE and reaches it (ioquake3's 29 MB
                // of bss does), around one based at or above DLL_BASE.
                let b = dll_base(next_dll, size, &exe_range);
                next_dll = image_end(b, size);
                b
            };

            let mut exports = HashMap::new();
            let mut ordinals = HashMap::new();
            if let Some(d) = pe.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::EXPORT) {
                if let Some(section) = d.as_slice(&img) {
                    let ex = exe::read_exports(section);
                    let fns: Vec<u32> = ex.fns(&img).collect();
                    for (i, &rva) in fns.iter().enumerate() {
                        if rva != 0 {
                            ordinals.insert(ex.Base + i as u32, base.wrapping_add(rva));
                        }
                    }
                    for (name, index) in ex.names(&img) {
                        if let Some(&rva) = fns.get(index as usize) {
                            exports.insert(
                                String::from_utf8_lossy(name).to_string(),
                                base.wrapping_add(rva),
                            );
                        }
                    }
                }
            }
            let mut imports = Vec::new();
            if let Some(d) = pe.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::IMPORT) {
                for imp in exe::read_imports(d.as_slice(&img).unwrap()) {
                    let dll = winapi_dll(&stem(std::str::from_utf8(imp.image_name(&img))?));
                    for (_, entry) in imp.iat_iter(&img, pe.bits) {
                        let func = match entry.as_import_symbol(&img) {
                            exe::ImportSymbol::Name(n) => String::from_utf8_lossy(n).to_string(),
                            exe::ImportSymbol::Ordinal(n) => format!("ordinal{n}"),
                        };
                        imports.push((dll.clone(), func));
                    }
                }
            }
            modules.push(LayoutModule {
                stem: stem(&file),
                file,
                win_path: win_path.trim().to_string(),
                base,
                size,
                exports,
                ordinals,
                imports,
            });
        }
        if modules.is_empty() {
            anyhow::bail!("{path}: no modules");
        }

        let mut layout = Layout {
            modules,
            bits,
            builtins: HashMap::new(),
        };
        let mut names = BTreeSet::new();
        for m in &layout.modules {
            for (dll, func) in &m.imports {
                if (layout.module(dll).is_none() || is_intrinsic(dll, func))
                    && !crate::exe::is_data(dll, func)
                {
                    names.insert((dll.clone(), func.clone()));
                }
            }
        }
        // Extern modules' dynamic exports too (winapi::dynamic_exports): none unless configured.
        for (dll, funcs) in winapi::dynamic_exports() {
            if names.iter().any(|(d, _)| d == dll) || dynamic.iter().any(|d| d == dll) {
                for f in funcs.iter() {
                    names.insert((dll.to_string(), f.to_string()));
                }
            }
        }
        for d in &dynamic {
            if !winapi::dynamic_exports().any(|(dll, _)| dll == d) {
                log::warn!(
                    "{path}: dynamic {d}: winapi has no dynamic exports for it (an extern module \
                     not configured when tc was built? doc/extern-builtins.md)"
                );
            }
        }
        for (dll, dir) in winapi::EXTERN_DIRS {
            log::info!("extern builtins: {dll} ({dir})");
        }
        layout.builtins = names
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, BUILTIN_BASE + i as u32))
            .collect();
        Ok(layout)
    }

    /// The program's module with this import-table name (e.g. "core" or "Core.dll").
    pub fn module(&self, name: &str) -> Option<&LayoutModule> {
        let s = stem(name);
        self.modules.iter().find(|m| m.stem == s)
    }

    /// Where an import from a module of the program resolves to.
    pub fn resolve(&self, dll: &str, func: &str) -> Option<u32> {
        let m = self.module(dll)?;
        match func
            .strip_prefix("ordinal")
            .and_then(|n| n.parse::<u32>().ok())
        {
            Some(n) => m.ordinals.get(&n).copied(),
            None => m.exports.get(func).copied(),
        }
    }
}

impl Layout {
    /// The program crate's builtin table: every builtin address, mapped to its winapi function
    /// when `available` lists it ("dll::func") and to a panicking stub otherwise; plus the
    /// registration of winapi's dynamic exports (functions found through GetProcAddress).
    pub fn emit_builtins(&self, available: &std::collections::HashSet<String>) -> String {
        let mut v: Vec<(&(String, String), &u32)> = self.builtins.iter().collect();
        v.sort_by_key(|(_, a)| **a);
        let ident = |s: &str| -> String {
            s.chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect()
        };
        let mut stubs = String::new();
        let mut table = String::new();
        let mut missing = 0;
        for ((dll, func), addr) in &v {
            let key = format!("{dll}::{func}");
            let suffix = if self.bits == 64 {
                "_win64"
            } else {
                "_stdcall"
            };
            // An extern module's function comes first, then winapi's own, then a stub
            // (doc/extern-builtins.md).
            if winapi::is_extern_export(dll, func) {
                table.push_str(&format!(
                    "({addr:#x}, winapi::ext::{dll}::{func}{suffix} as ContFn),\n"
                ));
            } else if available.contains(&key) {
                table.push_str(&format!(
                    "({addr:#x}, winapi::{dll}::{func}{suffix} as ContFn),\n"
                ));
            } else {
                missing += 1;
                let name = format!("{}__{}", ident(dll), ident(func));
                stubs.push_str(&format!(
                    "pub fn {name}(_ctx: &mut Context) -> Cont {{ panic!(\"import {dll}!{func} is not implemented\") }}\n"
                ));
                table.push_str(&format!("({addr:#x}, stubs::{name} as ContFn),\n"));
            }
        }
        let mut register = String::new();
        if self.bits == 64 {
            register.push_str("winapi::program::set_x64();\n");
        }
        for (dll, funcs) in winapi::DYNAMIC_EXPORTS {
            for f in funcs.iter() {
                if let Some(addr) = self.builtins.get(&(dll.to_string(), f.to_string())) {
                    register.push_str(&format!(
                        "winapi::kernel32::register_export({dll:?}, {f:?}, {addr:#x});\n"
                    ));
                }
            }
        }
        // Then the extern modules', except names DYNAMIC_EXPORTS registered already (same
        // address: one builtin per name).
        for (dll, funcs) in winapi::EXTERN_EXPORTS {
            for f in funcs.iter() {
                let registered = winapi::DYNAMIC_EXPORTS
                    .iter()
                    .any(|(d, fs)| d == dll && fs.contains(f));
                if let Some(addr) = self.builtins.get(&(dll.to_string(), f.to_string()))
                    && !registered
                {
                    register.push_str(&format!(
                        "winapi::kernel32::register_export({dll:?}, {f:?}, {addr:#x});\n"
                    ));
                }
            }
        }
        // Then every other builtin: a system DLL the program imports from is loaded, as on
        // Windows, so GetModuleHandle finds it (MSVC 7.1's CRT gives up when
        // GetModuleHandle("kernel32.dll") fails), and GetProcAddress finds what it imports and
        // winapi implements. An unimplemented import isn't exported: GetProcAddress returns NULL
        // for it, as a program probing for an optional function expects (the CRT looks up
        // kernel32's fiber-local storage functions and falls back to TLS without them), rather
        // than its panicking stub.
        let mut modules = std::collections::BTreeSet::new();
        for ((dll, func), addr) in &v {
            modules.insert(dll.as_str());
            let registered =
                winapi::dynamic_exports().any(|(d, fs)| d == dll && fs.contains(&func.as_str()));
            let implemented = winapi::is_extern_export(dll, func)
                || available.contains(&format!("{dll}::{func}"));
            if !registered && implemented {
                register.push_str(&format!(
                    "winapi::kernel32::register_export({dll:?}, {func:?}, {addr:#x});\n"
                ));
            }
        }
        for dll in modules {
            register.push_str(&format!("winapi::kernel32::register_module({dll:?});\n"));
        }
        log::info!("builtins: {} total, {missing} stubbed", v.len());
        format!(
            "//! generated by tc --emit-builtins: the program's system imports
#![allow(non_snake_case)]
use runtime::{{Cont, ContFn, Context}};

pub mod stubs {{
use runtime::{{Cont, Context}};
{stubs}}}

pub static BUILTINS: &[(u32, ContFn)] = &[
{table}];

pub fn register() {{
{register}}}
"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DLLs never overlap the exe: one below DLL_BASE that reaches it pushes them past its end,
    /// as does one based exactly at DLL_BASE or inside the DLL range; one entirely below or
    /// above the DLLs leaves them where they are.
    #[test]
    fn dlls_skip_the_exe() {
        let exe = |b: u32, size: u32| b..image_end(b, size);
        // Entirely below DLL_BASE (most exes, at 0x400000).
        assert_eq!(
            dll_base(DLL_BASE, 0x5000, &exe(0x40_0000, 0x10_0000)),
            DLL_BASE
        );
        // Below DLL_BASE and reaching it.
        let e = exe(0x40_0000, 0x200_0000);
        assert_eq!(dll_base(DLL_BASE, 0x5000, &e), e.end);
        // Exactly at DLL_BASE.
        let e = exe(DLL_BASE, 0x3_0000);
        assert_eq!(e.end, 0x0104_0000);
        assert_eq!(dll_base(DLL_BASE, 0x5000, &e), e.end);
        // Inside the DLL range: DLLs before it stay; the one that would reach it goes past it.
        let e = exe(0x0110_0000, 0x3_0000);
        assert_eq!(dll_base(DLL_BASE, 0x5000, &e), DLL_BASE);
        assert_eq!(dll_base(0x010f_0000, 0x5000, &e), 0x010f_0000);
        assert_eq!(dll_base(0x010f_0000, 0x10_0000, &e), e.end);
        // Far above (UnrealTournament.exe's 0x10000000 style base).
        assert_eq!(
            dll_base(DLL_BASE, 0x5000, &exe(0x1000_0000, 0x1_0000)),
            DLL_BASE
        );
    }

    /// Only implemented builtins are GetProcAddress exports; every DLL with a builtin is
    /// registered as loaded, including one whose imports are all unimplemented.
    #[test]
    fn exports_only_implemented_builtins() {
        let builtins = [
            ("kernel32", "GetModuleHandleA"),
            ("kernel32", "TheseusNoSuchFunction"),
            ("theseusnodll", "Missing"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (d, f))| ((d.to_string(), f.to_string()), BUILTIN_BASE + i as u32))
        .collect();
        let layout = Layout {
            modules: vec![],
            bits: 32,
            builtins,
        };
        let available = ["kernel32::GetModuleHandleA".to_string()].into();
        let out = layout.emit_builtins(&available);
        let register = &out[out.find("pub fn register()").unwrap()..];
        assert!(register.contains(&format!(
            "register_export(\"kernel32\", \"GetModuleHandleA\", {BUILTIN_BASE:#x})"
        )));
        assert!(!register.contains("TheseusNoSuchFunction"));
        assert!(!register.contains("\"Missing\""));
        assert!(register.contains("register_module(\"kernel32\")"));
        assert!(register.contains("register_module(\"theseusnodll\")"));
        // The unimplemented ones still have their (panicking) stubs in the table.
        assert!(out.contains("stubs::kernel32__TheseusNoSuchFunction"));
    }
}
