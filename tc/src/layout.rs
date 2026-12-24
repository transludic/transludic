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
//!
//! `layer <file>` names a layer's export list (see `Layer`): builtins provided by a crate other
//! than winapi, which the program crate depends on.
//!
//! A module line may end in `smc` (`<file> <Windows path> smc`): the module's code is
//! self-modifying, so tc looks for stores into its code and makes the instructions they patch
//! read their operands from guest memory (see `detect_smc` in lib.rs). For PE modules that make
//! their own .text writable (VirtualProtect) and patch operands in place: the Dark Engine's
//! texture mappers, WinQuake.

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
    /// Lowercased file name without extension, as import tables name it (an exe whose name a
    /// DLL of the program shares: <stem>_exe).
    pub stem: String,
    pub base: u32,
    pub size: u32,
    /// Export name -> address, and ordinal -> address, at `base`.
    pub exports: HashMap<String, u32>,
    pub ordinals: HashMap<u32, u32>,
    /// (dll stem, function) for every import.
    pub imports: Vec<(String, String)>,
    /// The module line ends in `smc`: the module patches its own code (see the module docs).
    pub smc: bool,
}

impl LayoutModule {
    /// The image as the file has it (not relocated).
    pub fn image(&self) -> anyhow::Result<Vec<u8>> {
        let buf = std::fs::read(&self.file)?;
        let exe::Parse::PE(pe) = exe::parse(&buf)? else {
            anyhow::bail!("{}: not a PE file", self.file);
        };
        Ok(map_image(&buf, &pe))
    }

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
    /// Builtins provided by crates other than winapi (the layout's `layer <file>` lines).
    pub layer: Layer,
}

/// Builtins a *layer* provides: a crate outside this repository that implements DLL functions
/// for one program (a game's private SDK, say), as winapi's modules do for the system's, with
/// `#[win32_derive::dllexport]`. tc can't read such a crate's export lists as it reads winapi's
/// (it is built with winapi, not with the layer), so the layer hands them over as a text file,
/// which the layout names: `layer <file>` (relative to the layout; several lines add up).
///
/// The file, one entry per line ('#' starts a comment):
///
/// ```text
/// module <dll> <rust path>     the Rust module with <dll>'s functions, e.g. my_layer::foosdk
/// static <dll> <function>      a builtin: <rust path>::<function>_stdcall (or _win64)
/// dynamic <dll> <function>     the same, and a dynamic export of <dll> (see below)
/// ```
///
/// `<dll>` is an import-table name without `.dll`, lowercase; `<function>` is an export name,
/// `ordinal<N>`, or `<Interface>::<Method>` for a COM method (then the Rust function is
/// `<rust path>::<Interface>::<Method>_stdcall`, as in winapi).
///
/// A listed function is the program's builtin for that import, ahead of an extern module's and
/// of winapi's own, whatever `--builtins` lists: a layer may provide a DLL winapi doesn't have,
/// or replace single functions of one it has (the others stay winapi's). `dynamic` entries are
/// to the DLL what `winapi::DYNAMIC_EXPORTS` is to winapi's: when a module imports the DLL, or
/// the layout says `dynamic <dll>`, each gets a builtin address although nothing imports it,
/// registered with `winapi::kernel32::register_export` by the generated `register()` (so
/// GetProcAddress, or `winapi::com::new_object`, finds it).
///
/// Every tc run of a program must read the same list, as it must read the same layout: the
/// builtins' numbering depends on it. The program crate depends on the layer's crate; a listed
/// function the crate doesn't have fails that crate's build.
#[derive(Default)]
pub struct Layer {
    /// dll -> the Rust module providing it.
    pub modules: HashMap<String, String>,
    /// (dll, function, whether it is a dynamic export), in file order.
    pub exports: Vec<(String, String, bool)>,
}

impl Layer {
    /// Add the entries of a layer file's `text` (`path` is for messages).
    pub fn parse(&mut self, path: &str, text: &str) -> anyhow::Result<()> {
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            let at = format!("{path}:{}", n + 1);
            let words: Vec<&str> = line.split_whitespace().collect();
            let &[kind, dll, name] = words.as_slice() else {
                anyhow::bail!("{at}: expected '<module|static|dynamic> <dll> <name>': {line}");
            };
            anyhow::ensure!(
                dll == stem(dll) && winapi_dll(dll) == dll,
                "{at}: {dll}: a DLL is named without .dll, lowercase, as winapi names it"
            );
            match kind {
                "module" => {
                    let ok = name.split("::").all(|seg| {
                        seg.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                            && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    });
                    anyhow::ensure!(ok, "{at}: {name}: not a Rust path");
                    if let Some(old) = self.modules.insert(dll.to_string(), name.to_string()) {
                        anyhow::ensure!(
                            old == name,
                            "{at}: {dll} is provided by {old} already (one layer module per DLL)"
                        );
                    }
                }
                "static" | "dynamic" => {
                    anyhow::ensure!(
                        !self.provides(dll, name),
                        "{at}: {dll}!{name} is listed twice"
                    );
                    self.exports
                        .push((dll.to_string(), name.to_string(), kind == "dynamic"));
                }
                _ => anyhow::bail!("{at}: expected module, static or dynamic: {line}"),
            }
        }
        for (dll, func, _) in &self.exports {
            anyhow::ensure!(
                self.modules.contains_key(dll),
                "{path}: {dll}!{func}: no 'module {dll} <rust path>' line says where it is"
            );
        }
        Ok(())
    }

    /// Whether the layer provides `dll`'s `func`.
    pub fn provides(&self, dll: &str, func: &str) -> bool {
        self.exports.iter().any(|(d, f, _)| d == dll && f == func)
    }

    /// The Rust path of the layer's function for `dll`'s `func` (without the wrapper's
    /// suffix), if the layer provides it.
    pub fn rust_path(&self, dll: &str, func: &str) -> Option<String> {
        self.provides(dll, func)
            .then(|| format!("{}::{func}", self.modules[dll]))
    }

    /// The layer's dynamic exports, as (dll, function), in file order.
    pub fn dynamic_exports(&self) -> impl Iterator<Item = (&str, &str)> {
        self.exports
            .iter()
            .filter(|e| e.2)
            .map(|(d, f, _)| (d.as_str(), f.as_str()))
    }
}

/// The Rust name of the builtin for export `func`: the name itself, or for a name that isn't an
/// identifier (a decorated stdcall export, `_X3DAudioCalculate@20`, as x3daudio1_1.spec exports
/// it on i386) each other character as `_` (`_X3DAudioCalculate_20`), the name winapi's function
/// has and tools/winapi_have.py lists. `ordinal<N>` and `Interface::Method` are left alone.
pub fn rust_name(func: &str) -> std::borrow::Cow<'_, str> {
    if func
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
    {
        return func.into();
    }
    func.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == ':' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .into()
}

/// The winapi module that provides an import-table DLL name (a stem, e.g. "kernel32"): its
/// own, except for DLLs another winapi module serves (winapi::DLL_ALIASES: SDL2's 64-bit
/// Windows build SDL264.dll, D3DX 9 versions bound to d3dx9_27) and the versioned C runtimes
/// the program's layout opts into with `crt <dll>` (see `crt_runtimes`), served by msvcrt.
///
/// A DLL the program has as a module of its own keeps its name: a title that ships Microsoft's
/// d3dx9_26.dll translates it, and its importers bind to that module, not to the d3dx9_27
/// builtins the alias would pick (plans/BUNDLED_MS_DLLS.md).
pub fn winapi_dll(stem: &str) -> String {
    winapi_dll_in(stem, &program_modules(), &crt_runtimes())
}

/// `winapi_dll` given the program's DLL module stems and its `crt` runtimes.
fn winapi_dll_in(stem: &str, modules: &[String], crts: &[String]) -> String {
    if modules.iter().any(|m| m == stem) {
        return stem.to_string();
    }
    if crts.iter().any(|c| c == stem) {
        return "msvcrt".to_string();
    }
    winapi::winapi_dll(stem).to_string()
}

/// The stems of the program's DLL modules (its layout's module lines after the exe), which
/// `winapi_dll` never maps to another name. Process-wide like CRT_RUNTIMES: set by
/// Layout::load, before the module being translated reads its imports.
static PROGRAM_MODULES: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

fn program_modules() -> Vec<String> {
    PROGRAM_MODULES
        .read()
        .map(|v| v.clone())
        .unwrap_or_else(|e| e.into_inner().clone())
}

fn set_program_modules(v: Vec<String>) {
    match PROGRAM_MODULES.write() {
        Ok(mut g) => *g = v,
        Err(e) => *e.into_inner() = v,
    }
}

/// The versioned Microsoft C runtimes (msvcr71, msvcr80, ...) this program's imports of are
/// bound to winapi's msvcrt: its layout's `crt <dll>` lines, one per title that opts in (the
/// rest translate the copy they ship, or don't run). Wine builds those DLLs from msvcrt's
/// sources with their own _MSVCR_VER; the program's register() tells winapi the version
/// (winapi::msvcrt::version::set_msvcr_ver) and registers the DLL's name as loaded, with the
/// msvcrt builtins it imports as its exports. Process-wide, as a tc run translates one program.
// Wine: dlls/msvcr71/Makefile.in (PARENTSRC = ../msvcrt), tools/makedep.c get_crt_define
static CRT_RUNTIMES: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

pub fn crt_runtimes() -> Vec<String> {
    CRT_RUNTIMES
        .read()
        .map(|v| v.clone())
        .unwrap_or_else(|e| e.into_inner().clone())
}

fn set_crt_runtimes(v: Vec<String>) {
    match CRT_RUNTIMES.write() {
        Ok(mut g) => *g = v,
        Err(e) => *e.into_inner() = v,
    }
}

/// "msvcr71" -> 71: a versioned msvcrt name, as makedep reads it (None for msvcrt itself and
/// anything else).
fn crt_version(stem: &str) -> Option<u32> {
    let v = winapi::msvcrt::version::msvcr_ver_of(stem);
    (v != 0).then_some(v)
}

/// A module line's host file and Windows path. Either may hold spaces (a catalog game installed
/// under "C:\\PFiles\\Kalypso Media\\Tropico 4 Demo"; issue 316): the Windows path starts at
/// the first drive ("X:\\") after whitespace, as tools/api_coverage.py and layout_com_check.py
/// read layouts. Without a drive, the line splits at its first whitespace, as before.
pub fn split_module_line(line: &str) -> Option<(&str, &str)> {
    let b = line.as_bytes();
    let drive_at = |i: usize| {
        b.get(i).is_some_and(u8::is_ascii_alphabetic)
            && b.get(i + 1) == Some(&b':')
            && b.get(i + 2) == Some(&b'\\')
    };
    for (i, c) in line.char_indices() {
        if c.is_whitespace() {
            let rest = &line[i..];
            let start = i + (rest.len() - rest.trim_start().len());
            if start < line.len() && drive_at(start) {
                return Some((line[..i].trim_end(), &line[start..]));
            }
        }
    }
    line.split_once(char::is_whitespace)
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
        let mut layer = Layer::default();
        let mut crt: Vec<String> = Vec::new();
        set_crt_runtimes(Vec::new());
        set_program_modules(Vec::new());
        for line in text.lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            // "crt <dll>": imports of the versioned C runtime <dll> bind to winapi's msvcrt
            // (see crt_runtimes). Before the modules, whose imports it changes.
            if let Some(dll) = line.strip_prefix("crt ") {
                let dll = stem(dll.trim());
                anyhow::ensure!(
                    crt_version(&dll).is_some(),
                    "{path}: crt {dll}: not a versioned C runtime (msvcr<N>)"
                );
                anyhow::ensure!(
                    modules.is_empty(),
                    "{path}: crt {dll} after the modules (it changes how their imports bind)"
                );
                anyhow::ensure!(
                    crt.is_empty() || crt.contains(&dll),
                    "{path}: crt {dll}: a second versioned C runtime (msvcrt serves one version)"
                );
                if !crt.contains(&dll) {
                    crt.push(dll);
                }
                set_crt_runtimes(crt.clone());
                continue;
            }
            // "dynamic <dll>": the program loads <dll> by name (LoadLibrary), so include
            // winapi's dynamic exports for it even though nothing imports it.
            if let Some(dll) = line.strip_prefix("dynamic ") {
                dynamic.push(stem(dll.trim()));
                continue;
            }
            // "layer <file>": builtins a crate other than winapi provides (see Layer).
            if let Some(file) = line.strip_prefix("layer ") {
                let file = dir.join(file.trim()).to_string_lossy().to_string();
                let text =
                    std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("{file}: {e}"))?;
                layer.parse(&file, &text)?;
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
            let (file, win_path) = split_module_line(line).ok_or_else(|| {
                anyhow::anyhow!("{path}: expected '<file> <windows path>': {line}")
            })?;
            // A trailing "smc": the module patches its own code.
            let (win_path, smc) = match win_path.trim_end().strip_suffix("smc") {
                Some(p) if p.ends_with(char::is_whitespace) => (p.trim_end(), true),
                _ => (win_path, false),
            };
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
                    // The raw stem: mapped by winapi_dll once every module is known (below).
                    let dll = stem(std::str::from_utf8(imp.image_name(&img))?);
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
                smc,
            });
        }
        if modules.is_empty() {
            anyhow::bail!("{path}: no modules");
        }
        for dll in &crt {
            anyhow::ensure!(
                !modules.iter().any(|m| &m.stem == dll),
                "{path}: crt {dll}: the program has its own {dll} (a module line); it is \
                 translated, not served by msvcrt"
            );
        }
        // An exe and a DLL may share a name (the Deus Ex demo's DeusEx.exe and DeusEx.dll). Import
        // tables name DLLs, so the DLL keeps the stem and the exe becomes <stem>_exe (also its
        // crate's name: deusex-web tools/translate_program.sh does the same).
        if modules[1..].iter().any(|m| m.stem == modules[0].stem) {
            modules[0].stem = format!("{}_exe", modules[0].stem);
        }
        // Now that the DLLs are known, bind each import name: to the program's own module of
        // that name, else to the winapi module serving it (DLL_ALIASES, `crt` lines).
        set_program_modules(modules[1..].iter().map(|m| m.stem.clone()).collect());
        for m in &mut modules {
            for (dll, _) in &mut m.imports {
                *dll = winapi_dll(dll);
            }
        }

        let mut layout = Layout {
            modules,
            bits,
            builtins: HashMap::new(),
            layer,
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
        // And a layer's (the layout's `layer` lines), under the same condition.
        for (dll, func) in layout.layer.dynamic_exports() {
            if names.iter().any(|(d, _)| d == dll) || dynamic.iter().any(|d| d == dll) {
                names.insert((dll.to_string(), func.to_string()));
            }
        }
        for d in &dynamic {
            if !winapi::dynamic_exports().any(|(dll, _)| dll == d)
                && !layout.layer.dynamic_exports().any(|(dll, _)| dll == d)
            {
                log::warn!(
                    "{path}: dynamic {d}: winapi has no dynamic exports for it (an extern module \
                     not configured when tc was built? doc/extern-builtins.md; a layer's export \
                     list not named with 'layer <file>'?)"
                );
            }
        }
        for (dll, module) in &layout.layer.modules {
            log::info!("layer builtins: {dll} ({module})");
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
    /// The program crate's builtin table: every builtin address, mapped to a layer's function
    /// if one provides it (see `Layer`), else to its winapi function when `available` lists it
    /// ("dll::func"), and to a panicking stub otherwise; plus the registration of winapi's and
    /// the layers' dynamic exports (functions found through GetProcAddress).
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
            let rust = rust_name(func);
            let key = format!("{dll}::{rust}");
            let suffix = if self.bits == 64 {
                "_win64"
            } else {
                "_stdcall"
            };
            // A layer's function comes first (see Layer), then an extern module's
            // (doc/extern-builtins.md), then winapi's own, then a stub.
            if let Some(path) = self.layer.rust_path(dll, func) {
                table.push_str(&format!("({addr:#x}, {path}{suffix} as ContFn),\n"));
            } else if winapi::is_extern_export(dll, func) {
                table.push_str(&format!(
                    "({addr:#x}, winapi::ext::{dll}::{func}{suffix} as ContFn),\n"
                ));
            } else if available.contains(&key) {
                table.push_str(&format!(
                    "({addr:#x}, winapi::{dll}::{rust}{suffix} as ContFn),\n"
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
        // Then a layer's, with the same exception.
        for (dll, f) in self.layer.dynamic_exports() {
            let registered = winapi::dynamic_exports().any(|(d, fs)| d == dll && fs.contains(&f));
            if let Some(addr) = self.builtins.get(&(dll.to_string(), f.to_string()))
                && !registered
            {
                register.push_str(&format!(
                    "winapi::kernel32::register_export({dll:?}, {f:?}, {addr:#x});\n"
                ));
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
            let registered = winapi::dynamic_exports()
                .any(|(d, fs)| d == dll && fs.contains(&func.as_str()))
                || self
                    .layer
                    .dynamic_exports()
                    .any(|(d, f)| d == dll && f == func);
            let implemented = self.layer.provides(dll, func)
                || winapi::is_extern_export(dll, func)
                || available.contains(&format!("{dll}::{}", rust_name(func)));
            if !registered && implemented {
                register.push_str(&format!(
                    "winapi::kernel32::register_export({dll:?}, {func:?}, {addr:#x});\n"
                ));
            }
        }
        for dll in modules {
            register.push_str(&format!("winapi::kernel32::register_module({dll:?});\n"));
        }
        // The versioned C runtimes msvcrt serves (`crt <dll>`): their _MSVCR_VER, their name
        // loaded, and the msvcrt builtins the program imports as their exports (GetProcAddress
        // on GetModuleHandle("msvcr71.dll") finds them, as the CRT's own startup does).
        for crt in crt_runtimes() {
            let Some(ver) = crt_version(&crt) else {
                continue;
            };
            register.push_str(&format!(
                "winapi::msvcrt::version::set_msvcr_ver({ver});\n\
                 winapi::kernel32::register_module({crt:?});\n"
            ));
            for ((dll, func), addr) in &v {
                let implemented = self.layer.provides(dll, func)
                    || available.contains(&format!("{dll}::{}", rust_name(func)));
                if dll == "msvcrt" && implemented {
                    register.push_str(&format!(
                        "winapi::kernel32::register_export({crt:?}, {func:?}, {addr:#x});\n"
                    ));
                }
            }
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
#[path = "layout_bundled_tests.rs"]
mod bundled_tests;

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

    /// Module lines whose host path has spaces split at the Windows path's drive; lines without
    /// spaces split as before (issue 316).
    #[test]
    fn module_lines_with_spaces() {
        let line = "../../game/PFiles/Kalypso Media/Tropico 4 Demo/Tropico4-demo.exe C:\\PFiles\\Kalypso Media\\Tropico 4 Demo\\Tropico4-demo.exe";
        assert_eq!(
            split_module_line(line),
            Some((
                "../../game/PFiles/Kalypso Media/Tropico 4 Demo/Tropico4-demo.exe",
                "C:\\PFiles\\Kalypso Media\\Tropico 4 Demo\\Tropico4-demo.exe"
            ))
        );
        // As before: no spaces, or no drive (and a trailing "smc" stays with the Windows path).
        assert_eq!(
            split_module_line("a.exe C:\\a.exe"),
            Some(("a.exe", "C:\\a.exe"))
        );
        assert_eq!(
            split_module_line("a.exe C:\\a.exe smc"),
            Some(("a.exe", "C:\\a.exe smc"))
        );
        assert_eq!(split_module_line("a.exe a.exe"), Some(("a.exe", "a.exe")));
        assert_eq!(
            split_module_line("a.exe   D:\\x y.exe"),
            Some(("a.exe", "D:\\x y.exe"))
        );
        assert_eq!(split_module_line("a.exe"), None);
    }

    /// Import names bind to the module winapi::DLL_ALIASES names (d3dx9_26/29/30/31/34/35/41 to d3dx9_27, SDL264
    /// to sdl2); every other DLL, d3dx9_27 itself and versions not listed keep their own name.
    /// A layout file names a DLL as winapi does, so an alias there is refused.
    /// The process-wide CRT_RUNTIMES and PROGRAM_MODULES: tests that read or set them hold this,
    /// with the program's modules reset, so a parallel test's state never leaks in.
    static GLOBALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn globals() -> std::sync::MutexGuard<'static, ()> {
        let g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        set_program_modules(Vec::new());
        g
    }

    #[test]
    fn dll_aliases() {
        let _g = globals();
        for v in [
            "d3dx9_26", "d3dx9_29", "d3dx9_30", "d3dx9_31", "d3dx9_34", "d3dx9_35", "d3dx9_41",
        ] {
            assert_eq!(winapi_dll(v), "d3dx9_27");
        }
        assert_eq!(winapi_dll(&stem("D3DX9_30.dll")), "d3dx9_27");
        assert_eq!(winapi_dll("sdl264"), "sdl2");
        for own in ["d3dx9_27", "d3dx9_36", "kernel32", "sdl2", ""] {
            assert_eq!(winapi_dll(own), own);
        }
        for (from, to) in winapi::DLL_ALIASES {
            assert_ne!(from, to);
            assert_eq!(winapi_dll(to), *to, "{to} is itself aliased");
        }
        let mut layer = Layer::default();
        assert!(
            layer
                .parse(
                    "t",
                    "module d3dx9_30 l::d3dx\nstatic d3dx9_30 D3DXCreateEffect"
                )
                .is_err()
        );
        let mut layer = Layer::default();
        assert!(
            layer
                .parse(
                    "t",
                    "module d3dx9_27 l::d3dx\nstatic d3dx9_27 D3DXCreateEffect"
                )
                .is_ok()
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
            layer: Layer::default(),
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

    /// A decorated stdcall export (x3daudio1_1's `_X3DAudioCalculate@20` on i386) binds to
    /// winapi's function of the identifier name (`_X3DAudioCalculate_20`, as winapi_have.py
    /// lists it), and is registered for GetProcAddress under its real name (issue 296).
    #[test]
    fn decorated_export_names() {
        assert_eq!(rust_name("_X3DAudioCalculate@20"), "_X3DAudioCalculate_20");
        assert_eq!(rust_name("GetModuleHandleA"), "GetModuleHandleA");
        assert_eq!(rust_name("IFoo::Bar"), "IFoo::Bar");
        assert_eq!(rust_name("ordinal2"), "ordinal2");
        let builtins = [
            ("x3daudio1_1", "_X3DAudioCalculate@20"),
            ("x3daudio1_1", "_Other@4"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (d, f))| ((d.to_string(), f.to_string()), BUILTIN_BASE + i as u32))
        .collect();
        let layout = Layout {
            modules: vec![],
            bits: 32,
            builtins,
            layer: Layer::default(),
        };
        let available = ["x3daudio1_1::_X3DAudioCalculate_20".to_string()].into();
        let out = layout.emit_builtins(&available);
        assert!(out.contains(&format!(
            "({BUILTIN_BASE:#x}, winapi::x3daudio1_1::_X3DAudioCalculate_20_stdcall as ContFn),"
        )));
        assert!(out.contains(&format!(
            "register_export(\"x3daudio1_1\", \"_X3DAudioCalculate@20\", {BUILTIN_BASE:#x})"
        )));
        // Not in winapi: a stub whose name is an identifier.
        assert!(out.contains("stubs::x3daudio1_1___Other_4"));
    }

    /// `crt msvcr71`: msvcr71's imports bind to msvcrt; the program's register() sets
    /// _MSVCR_VER 71, registers msvcr71 as loaded and the msvcrt builtins it imports (the
    /// implemented ones) as msvcr71's exports. Another versioned runtime keeps its name.
    #[test]
    fn crt_runtime_served_by_msvcrt() {
        let _g = globals();
        assert_eq!(crt_version("msvcr71"), Some(71));
        assert_eq!(crt_version("msvcr80"), Some(80));
        assert_eq!(crt_version("msvcrt"), None);
        assert_eq!(crt_version("msvcp71"), None);
        set_crt_runtimes(vec!["msvcr71".to_string()]);
        assert_eq!(winapi_dll("msvcr71"), "msvcrt");
        assert_eq!(winapi_dll(&stem("MSVCR71.dll")), "msvcrt");
        assert_eq!(winapi_dll("msvcr80"), "msvcr80");
        let out = layout(
            Layer::default(),
            &[("msvcrt", "malloc"), ("msvcrt", "_TheseusNone")],
        )
        .emit_builtins(&["msvcrt::malloc".to_string()].into());
        set_crt_runtimes(Vec::new());
        let register = &out[out.find("pub fn register()").unwrap()..];
        assert!(register.contains("winapi::msvcrt::version::set_msvcr_ver(71);"));
        assert!(register.contains("register_module(\"msvcr71\")"));
        assert!(register.contains(&format!(
            "register_export(\"msvcr71\", \"malloc\", {:#x})",
            BUILTIN_BASE + 1 // numbered by sorted name: _TheseusNone first
        )));
        assert!(!register.contains("register_export(\"msvcr71\", \"_TheseusNone\""));
        assert_eq!(winapi_dll("msvcr71"), "msvcr71");
    }

    const LAYER: &str = "\
# a layer providing foosdk.dll, and one function of user32
module foosdk my_layer::foosdk
static foosdk ordinal1
dynamic foosdk IFoo::Bar   # a COM method
dynamic foosdk IFoo::Baz
module user32 my_layer::pump
static user32 PeekMessageA
";

    fn layout(layer: Layer, builtins: &[(&str, &str)]) -> Layout {
        let names: BTreeSet<(String, String)> = builtins
            .iter()
            .map(|(d, f)| (d.to_string(), f.to_string()))
            .collect();
        Layout {
            modules: Vec::new(),
            bits: 32,
            builtins: names
                .into_iter()
                .enumerate()
                .map(|(i, k)| (k, BUILTIN_BASE + i as u32))
                .collect(),
            layer,
        }
    }

    #[test]
    fn layer_file() {
        let mut layer = Layer::default();
        layer.parse("test.exports", LAYER).unwrap();
        assert_eq!(layer.modules["foosdk"], "my_layer::foosdk");
        assert!(layer.provides("foosdk", "ordinal1"));
        assert!(!layer.provides("user32", "PeekMessageW"));
        assert_eq!(
            layer.rust_path("foosdk", "IFoo::Bar").as_deref(),
            Some("my_layer::foosdk::IFoo::Bar")
        );
        assert_eq!(
            layer.dynamic_exports().collect::<Vec<_>>(),
            [("foosdk", "IFoo::Bar"), ("foosdk", "IFoo::Baz")]
        );
        for bad in [
            "static foosdk ordinal1",                             // no module line
            "module FooSdk.dll my_layer::foosdk",                 // not a stem
            "module foosdk my-layer::foosdk",                     // not a Rust path
            "module foosdk a::b\nmodule foosdk a::c",             // two providers
            "module foosdk a\nstatic foosdk f\ndynamic foosdk f", // twice
            "module foosdk",                                      // too few words
            "export foosdk f",                                    // unknown kind
        ] {
            assert!(Layer::default().parse("bad", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn layer_builtins() {
        let mut layer = Layer::default();
        layer.parse("test.exports", LAYER).unwrap();
        let l = layout(
            layer,
            &[
                ("foosdk", "IFoo::Bar"),
                ("foosdk", "IFoo::Baz"),
                ("foosdk", "ordinal1"),
                ("foosdk", "ordinal2"),
                ("user32", "PeekMessageA"),
                ("user32", "PeekMessageW"),
            ],
        );
        // winapi "has" all of user32 here, and even the layer's ordinal1: the layer still wins.
        let have = [
            "user32::PeekMessageA",
            "user32::PeekMessageW",
            "foosdk::ordinal1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let out = l.emit_builtins(&have);
        for line in [
            "(0xfafb0000, my_layer::foosdk::IFoo::Bar_stdcall as ContFn),",
            "(0xfafb0001, my_layer::foosdk::IFoo::Baz_stdcall as ContFn),",
            "(0xfafb0002, my_layer::foosdk::ordinal1_stdcall as ContFn),",
            // Not listed by the layer, not in winapi: a stub.
            "(0xfafb0003, stubs::foosdk__ordinal2 as ContFn),",
            "(0xfafb0004, my_layer::pump::PeekMessageA_stdcall as ContFn),",
            // The DLL's other functions stay winapi's.
            "(0xfafb0005, winapi::user32::PeekMessageW_stdcall as ContFn),",
            "winapi::kernel32::register_export(\"foosdk\", \"IFoo::Bar\", 0xfafb0000);",
            "winapi::kernel32::register_export(\"foosdk\", \"IFoo::Baz\", 0xfafb0001);",
        ] {
            assert!(out.contains(line), "missing {line} in:\n{out}");
        }
        // Every implemented builtin is a GetProcAddress export once (the layer's static ones
        // too), the unimplemented one is not.
        assert!(out.contains("register_export(\"foosdk\", \"ordinal1\", 0xfafb0002);"));
        assert!(out.contains("register_export(\"user32\", \"PeekMessageA\", 0xfafb0004);"));
        assert!(!out.contains("register_export(\"foosdk\", \"ordinal2\""));
        assert_eq!(out.matches("register_export").count(), 5, "{out}");
    }

    #[test]
    fn no_layer_is_as_before() {
        let l = layout(Layer::default(), &[("user32", "PeekMessageA")]);
        let have = ["user32::PeekMessageA".to_string()].into_iter().collect();
        let out = l.emit_builtins(&have);
        assert!(out.contains("(0xfafb0000, winapi::user32::PeekMessageA_stdcall as ContFn),"));
        assert!(!out.contains("my_layer"));
        assert_eq!(out.matches("register_export").count(), 1, "{out}");
    }
}
