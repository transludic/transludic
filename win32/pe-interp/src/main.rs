//! pe-interp: run a Windows exe without translating it. (A 64-bit exe: at the end.) The exe is loaded at run time
//! (its sections mapped as tc maps them, its imports bound to winapi's builtins by name), and
//! all of its code runs in the runtime's interpreter (feature `interp`): the program has no
//! translated code, so every address dispatch reaches is interpreted. One build serves any
//! program, which is what makes it fit Wine's conformance tests (deusex-web
//! tools/conformance.sh --interp): a test exe runs seconds after it is compiled, instead of
//! after a tc translation and a cargo build of the result.
//!
//!   pe-interp <exe>     the guest's command line is THESEUS_CMDLINE (else the exe's name)
//!
//! **Modules:** a DLL is winapi's when winapi has builtins of that name (kernel32, msvcrt,
//! ddraw, sdl2...) or an alias says so; any other DLL the program imports (statically, from any
//! module, recursively) is loaded from the exe's directory or the current one, as are (without
//! THESEUS_PE_LAYOUT) all the other DLLs in the exe's directory (for LoadLibrary: Halo's
//! strings.dll), and
//! THESEUS_PE_PRELOAD's files (`;`-separated, relative to the exe's directory: StarCraft's
//! .snp). Each goes at its preferred base if that is free, else is relocated; their imports
//! bind to each other's exports (forwarders followed) and to winapi; program::run runs the
//! DllMain of the exe's imports at start, the others' at LoadLibrary, all interpreted.
//! **Aliases**, as a layout's layer does: THESEUS_PE_ALIAS=ddraw=d3d6,... and THESEUS_PE_LAYER=
//! <layer file>[;...] (its `module <dll> winapi::<module>` lines) make a DLL winapi's
//! <module>: imports from it bind there, and GetProcAddress on it finds that module's builtins.
//! THESEUS_PE_LAYOUT=<file>: also a tc layout's modules (catalog/<game>/<game>.layout: its
//! `<host path> <Windows path>` lines), at those Windows paths (Hitman's mission DLLs), from
//! disk even where winapi has the name, as tc's program would (Deus Ex's MSVCRT.dll).
//! THESEUS_PE_FROM_DISK=<dll>,... loads those from the game's files although winapi has them.
//!
//! How it differs from a translated program (winapi::program::run, which this uses):
//! - **Builtins:** every winapi builtin is in the program (winapi's `BUILTIN_TABLE`), at an
//!   address of its own; an import winapi lacks gets an entry that fails when called with
//!   `import <dll>!<func> is not implemented`, as tc's stubs do.
//! - **GetProcAddress** finds every builtin winapi implements (not a whole stub), and
//!   GetModuleHandle every DLL winapi has: a program translated by tc finds only what it imports
//!   and winapi's DYNAMIC_EXPORTS. That is closer to Windows, where every system DLL is there.
//! - **Missing imports** panic when called, unless THESEUS_SOFT_IMPORTS gives their argument
//!   size: then they fail softly (0, or the failure value THESEUS_SOFT_FAIL gives, and
//!   ERROR_CALL_NOT_IMPLEMENTED) with a `THESEUS_MISSING` line, so the rest of a test still runs.
//!   Under THESEUS_SOFT_IMPORTS and THESEUS_SOFT_GPA, GetProcAddress of such a name in a module
//!   winapi has answers with a soft stub too, not NULL (`SoftExports`).
//! - **Data imports** (msvcrt's `_acmdln`, ...) are bound by winapi with its x64 feature
//!   (pe-interp's default feature x64, which also gives the interpreter SSE and cpuid SSE2);
//!   without it their slots stay 0 and the loader says so.
//! - Speed: the interpreter, not compiled code. Wine's tests are mostly checks that run once.
//!
//! **64-bit programs** (PE32+) load the same way, below the guest memory's end, and call the
//! builtins' `_win64` entries (calls64.rs). Their code runs on the processor for now (direct.rs,
//! x86-64 Linux only; deusex-web plans/NATIVE64.md).

#[cfg(feature = "x64")]
mod calls64;
#[cfg(all(feature = "x64", target_os = "linux", target_arch = "x86_64"))]
mod direct;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use runtime::{CodeMap, Cont, ContFn, Context, Mapping, Mappings, Memory, ModuleData, Regs};

include!(concat!(env!("OUT_DIR"), "/stubs.rs"));

/// Where builtin N of winapi's table lives in the guest's address space (above guest memory,
/// like tc's builtin addresses; below them, winapi's SEH markers at 0xfafa_0001...).
const BUILTIN_BASE: u32 = 0xfafb_0000;
/// Where missing import N's entry lives.
const STUB_BASE: u32 = 0xfaf0_0000;
/// In a 64-bit program the addresses of both are this far apart, so that each has room for code
/// (direct.rs); in a 32-bit one, 1.
const SPACING64: u32 = 16;
/// The program is 64-bit (its exe's machine type).
static WIDE: AtomicBool = AtomicBool::new(false);

fn wide() -> bool {
    WIDE.load(Ordering::Relaxed)
}

fn spacing() -> u32 {
    if wide() { SPACING64 } else { 1 }
}

/// The address of builtin `i` of winapi's table.
fn builtin_at(i: usize) -> u32 {
    BUILTIN_BASE + i as u32 * spacing()
}

/// The address of missing import `k`'s entry.
fn stub_at(k: usize) -> u32 {
    STUB_BASE + k as u32 * spacing()
}

/// `builtin_at` the other way round.
#[cfg(feature = "x64")]
fn builtin_index(at: u32) -> Option<usize> {
    let i = (at.checked_sub(BUILTIN_BASE)? / spacing()) as usize;
    (i < winapi::BUILTIN_TABLE.len() && builtin_at(i) == at).then_some(i)
}

#[cfg(feature = "x64")]
fn stub_index(at: u32) -> Option<usize> {
    let k = (at.checked_sub(STUB_BASE)? / spacing()) as usize;
    (k < STUBS.len() && stub_at(k) == at).then_some(k)
}

/// Builtin `i`'s entry for this program.
fn builtin_entry(i: usize) -> ContFn {
    #[cfg(feature = "x64")]
    if wide() {
        return winapi::BUILTIN_TABLE64[i].unwrap_or(calls64::no_entry);
    }
    winapi::BUILTIN_TABLE[i].1
}

/// The modules' images, as they go into guest memory (`init`).
static IMAGES: OnceLock<Vec<Image>> = OnceLock::new();
/// The names of the imports nothing provides, by stub index ("dll!func"): the static imports
/// first (at load), then the GetProcAddress misses `SoftExports` hands a stub as they're looked up.
static MISSING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The winapi DLLs the modules import from (registered as loaded, as tc does).
static IMPORTED_DLLS: OnceLock<Vec<String>> = OnceLock::new();
/// The DLLs a layout (THESEUS_PE_LAYOUT) lists: the game's own, even where winapi has the
/// name (Deus Ex's MSVCRT.dll, whose __dllonexit its DLLs' CRT startup needs).
static FROM_LAYOUT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Data imports: (IAT slot, dll, variable), bound by winapi (x64 feature) before the entry.
static DATA_IMPORTS: OnceLock<Vec<(u32, &'static str, &'static str)>> = OnceLock::new();
/// DLL -> winapi module (THESEUS_PE_ALIAS, THESEUS_PE_LAYER).
static ALIASES: OnceLock<Vec<(String, String)>> = OnceLock::new();

/// Soft missing imports (THESEUS_SOFT_IMPORTS, THESEUS_SOFT_FAIL): "dll!func" -> the bytes of
/// arguments its callee pops and the value it returns, for those whose signature is known.
/// Empty without THESEUS_SOFT_IMPORTS.
static SOFT: OnceLock<std::collections::HashMap<String, (u32, u32)>> = OnceLock::new();

/// THESEUS_SOFT_GPA set (to anything): GetProcAddress also answers a soft-list miss with a soft
/// stub (`SoftExports`). Opt-in per test file: most Wine tests win_skip a NULL lookup and lose
/// checks when they call a stub instead (issue 1405), so the harness sets it only where it helps.
static SOFT_GPA: OnceLock<bool> = OnceLock::new();

/// Stub index N's name and, when it fails softly, (bytes popped, failure value).
fn stub_entry(n: usize) -> (String, Option<(u32, u32)>) {
    let missing = MISSING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(name) = missing.get(n) else {
        return ("?".into(), None);
    };
    let soft = SOFT.get().and_then(|s| s.get(name.as_str()).copied());
    (name.clone(), soft)
}

fn missing<const N: usize>(ctx: &mut Context) -> Cont {
    missing_call(N, ctx)
}

/// missing::<N>'s body, once (one call count per stub index, as before). Inlined into each of the
/// 4096 instances it was most of pe-interp's own release compile: 4097 of its 4275 functions,
/// ~75 s of LLVM in one codegen unit, now ~10 s.
#[inline(never)]
fn missing_call(index: usize, ctx: &mut Context) -> Cont {
    let (name, soft) = stub_entry(index);
    let Some((pop, fail)) = soft else {
        panic!("import {name} is not implemented")
    };
    // Soft: fail the call as an unimplemented function does (its failure value: 0, or the one
    // THESEUS_SOFT_FAIL gives, such as ERROR_CALL_NOT_IMPLEMENTED for an LSTATUS function, where
    // 0 is ERROR_SUCCESS; and ERROR_CALL_NOT_IMPLEMENTED as the last error), say so, and go on.
    static CALLS: std::sync::Mutex<Vec<(usize, u32)>> = std::sync::Mutex::new(Vec::new());
    let n = {
        let mut calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        match calls.iter_mut().find(|(k, _)| *k == index) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                calls.push((index, 1));
                1
            }
        }
    };
    if n <= 3 || n.is_power_of_two() {
        eprintln!(r#"THESEUS_MISSING {{"api":"{name}","n":{n}}}"#);
    }
    winapi::kernel32::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
    ctx.cpu.regs.eax = fail;
    ctx.cpu.regs.edx = 0;
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        // The caller removes the arguments.
        // (Sign-extended, for INVALID_HANDLE_VALUE; an int's upper half doesn't matter.)
        ctx.cpu64.regs.rax = fail as i32 as u64;
        let rsp = ctx.cpu64.regs.rsp;
        let ret = ctx.memory.read::<u64>(rsp as u32) as u32;
        ctx.cpu64.regs.rsp = rsp.wrapping_add(8);
        return ctx.indirect32(ret);
    }
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.memory.read::<u32>(esp);
    ctx.cpu.regs.esp = esp.wrapping_add(4 + pop);
    ctx.indirect32(ret)
}

/// THESEUS_SOFT_IMPORTS=<file>: lines `<dll>!<func> <bytes>`, the missing imports to fail softly
/// and the argument bytes each pops (0 for cdecl). THESEUS_SOFT_FAIL=<file>: lines
/// `<dll>!<func> <value>`, what those whose 0 means success return instead (decimal or 0x hex;
/// default 0). deusex-web's conformance harness writes both from Wine's .spec files.
fn soft_imports() -> std::collections::HashMap<String, (u32, u32)> {
    let Some(text) = env_file("THESEUS_SOFT_IMPORTS") else {
        return Default::default();
    };
    let fail_text = env_file("THESEUS_SOFT_FAIL").unwrap_or_default();
    let fail: std::collections::HashMap<&str, u32> = fail_text
        .lines()
        .filter_map(|l| soft_line(l, parse_u32))
        .collect();
    text.lines()
        .filter_map(|l| soft_line(l, |v| v.parse().ok()))
        .map(|(name, pop)| {
            let f = fail.get(name).copied().unwrap_or(0);
            (name.to_string(), (pop, f))
        })
        .collect()
}

/// GetProcAddress under THESEUS_SOFT_IMPORTS (Wine's conformance tests): a name winapi lacks in
/// a module it has gets a soft stub when the soft list knows its signature, as a static import
/// of it does, instead of NULL. Wine's tests call much of what they look up without checking
/// for NULL (`pNtCreateFile = (void *)GetProcAddress(hntdll, "NtCreateFile")`, then called),
/// and a NULL ends the whole test file (issue 1405); the stub fails the call with a
/// THESEUS_MISSING line and the file goes on. Without THESEUS_SOFT_IMPORTS (games), a miss
/// stays NULL, which probes such as the CRT's FlsAlloc expect.
struct SoftExports(winapi::kernel32::Exports);

impl SoftExports {
    /// A stub for `module!name`: the one it already has, or the next free one (None when the
    /// soft list doesn't know it or the pool is used up).
    fn soft_stub(module: &str, name: &str) -> Option<u32> {
        if !SOFT_GPA.get().copied().unwrap_or(false) {
            return None;
        }
        let key = format!("{module}!{name}");
        SOFT.get()?.get(key.as_str())?;
        let mut missing = MISSING.lock().unwrap_or_else(|e| e.into_inner());
        let k = match missing.iter().position(|m| *m == key) {
            Some(k) => k,
            None if missing.len() < STUBS.len() => {
                missing.push(key);
                missing.len() - 1
            }
            None => return None,
        };
        Some(stub_at(k))
    }
}

impl winapi::kernel32::DLLs for SoftExports {
    fn add_exports(&mut self, tables: &'static [winapi::kernel32::ModuleExports]) {
        self.0.add_exports(tables)
    }
    fn register_export(&mut self, dll: &str, func: &str, addr: u32) {
        self.0.register_export(dll, func, addr)
    }
    fn register_module(&mut self, dll: &str) {
        self.0.register_module(dll)
    }
    fn load_library(&mut self, filename: &str) -> winapi::kernel32::HMODULE {
        self.0.load_library(filename)
    }
    fn module_handle(&self, dll: &str) -> Option<winapi::kernel32::HMODULE> {
        self.0.module_handle(dll)
    }
    fn module_name(&self, hmodule: winapi::kernel32::HMODULE) -> Option<String> {
        self.0.module_name(hmodule)
    }
    fn get_proc_address(&mut self, hmodule: winapi::kernel32::HMODULE, proc_name: &str) -> u32 {
        let addr = self.0.get_proc_address(hmodule, proc_name);
        if addr != 0 {
            return addr;
        }
        self.0
            .module_name(hmodule)
            .and_then(|module| Self::soft_stub(&module, proc_name))
            .unwrap_or(0)
    }
    fn module_of_address(&self, addr: u32) -> Option<winapi::kernel32::HMODULE> {
        self.0.module_of_address(addr)
    }
}

/// The text of the file an environment variable names (None when unset; empty, with a note,
/// when unreadable).
fn env_file(var: &str) -> Option<String> {
    let path = envvar::var_os(var)?;
    Some(std::fs::read_to_string(&path).unwrap_or_else(|e| {
        eprintln!("pe-interp: {var} {}: {e}", path.to_string_lossy());
        String::new()
    }))
}

/// One `<name> <number>` line of THESEUS_SOFT_IMPORTS or THESEUS_SOFT_FAIL.
fn soft_line(l: &str, num: impl Fn(&str) -> Option<u32>) -> Option<(&str, u32)> {
    let (name, v) = l.trim().split_once(' ')?;
    Some((name, num(v.trim())?))
}

/// Decimal, or hex with 0x.
fn parse_u32(v: &str) -> Option<u32> {
    match v.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => v.parse().ok(),
    }
}

/// A module's image as it goes into guest memory.
struct Image {
    base: u32,
    /// The whole image (SizeOfImage), relocated and with its IAT bound.
    bytes: Vec<u8>,
    /// (rva, mapped size, name) of the header page and each section.
    sections: Vec<(u32, u32, String)>,
}

/// Bounds-checked little-endian reads of an image.
fn rd16(b: &[u8], off: u32) -> Result<u16, String> {
    let o = off as usize;
    b.get(o..o + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("read past the image at {off:#x}"))
}

fn rd32(b: &[u8], off: u32) -> Result<u32, String> {
    let o = off as usize;
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("read past the image at {off:#x}"))
}

fn rd64(b: &[u8], off: u32) -> Result<u64, String> {
    Ok(u64::from(rd32(b, off)?) | u64::from(rd32(b, off.wrapping_add(4))?) << 32)
}

fn wr64(b: &mut [u8], off: u32, v: u64) -> Result<(), String> {
    wr32(b, off, v as u32)?;
    wr32(b, off.wrapping_add(4), (v >> 32) as u32)
}

fn wr32(b: &mut [u8], off: u32, v: u32) -> Result<(), String> {
    let o = off as usize;
    b.get_mut(o..o + 4)
        .map(|s| s.copy_from_slice(&v.to_le_bytes()))
        .ok_or_else(|| format!("write past the image at {off:#x}"))
}

fn cstr(b: &[u8], off: u32) -> Result<String, String> {
    let s = b
        .get(off as usize..)
        .ok_or_else(|| format!("string at {off:#x} outside the image"))?;
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    Ok(String::from_utf8_lossy(&s[..end]).into_owned())
}

/// A DLL name as tc's module names go: lowercase, without the path or extension.
fn dll_name(name: &str) -> String {
    let name = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    match stem {
        "sdl264" => "sdl2".to_string(),
        s => s.to_string(),
    }
}

/// A module's file name as Windows matches it: lowercase, without the path, ".dll" when it has
/// no extension (DeusEx.exe and DeusEx.dll are different modules).
fn file_key(name: &str) -> String {
    let name = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    if let Some(stem) = name.strip_suffix('.') {
        stem.to_string()
    } else if name.contains('.') {
        name
    } else {
        format!("{name}.dll")
    }
}

/// An import: by name or "ordinalN", as tc names them.
struct Import {
    /// The DLL as the import table names it (e.g. "Core.dll").
    dll: String,
    func: String,
    /// The IAT slot's rva.
    slot: u32,
}

/// A PE file mapped as an image at its preferred base (not yet placed, relocated or bound).
struct Pe {
    /// The file name, e.g. "Core.dll".
    name: String,
    host_path: std::path::PathBuf,
    /// Its Windows path, when a layout gives one (else from the host path: `guest_path`).
    guest: Option<String>,
    /// ImageBase; below 4 GiB in a 32-bit module.
    preferred: u64,
    /// PE32+: a 64-bit module.
    wide: bool,
    /// IMAGE_FILE_RELOCS_STRIPPED.
    fixed: bool,
    image: Vec<u8>,
    sections: Vec<(u32, u32, String)>,
    entry: u32,
    is_dll: bool,
    dirs: Vec<(u32, u32)>,
    imports: Vec<Import>,
}

fn parse_pe(name: String, host_path: std::path::PathBuf, file: &[u8]) -> Result<Pe, String> {
    let f = file;
    if rd16(f, 0)? != 0x5a4d {
        return Err("not an MZ executable".into());
    }
    let pe = rd32(f, 0x3c)?;
    if rd32(f, pe)? != 0x4550 {
        return Err("no PE header".into());
    }
    let machine = rd16(f, pe + 4)?;
    let nsections = rd16(f, pe + 6)? as u32;
    let opt_size = rd16(f, pe + 20)? as u32;
    let characteristics = rd16(f, pe + 22)?;
    let opt = pe + 24;
    let wide = match (machine, rd16(f, opt)?) {
        (0x14c, 0x10b) => false,
        (0x8664, 0x20b) => true,
        _ => {
            return Err(format!(
                "machine {machine:#x}: only x86 (PE32) and x64 (PE32+) modules are supported"
            ));
        }
    };
    let entry = rd32(f, opt + 16)?;
    let preferred = if wide {
        rd64(f, opt + 24)?
    } else {
        u64::from(rd32(f, opt + 28)?)
    };
    let section_alignment = rd32(f, opt + 32)?;
    // SizeOfImage rounded up to max(SectionAlignment - 1, page mask) + 1, as a section is
    // (Wine: server/mapping.c get_image_params' map_size).
    let size_mask = section_alignment.saturating_sub(1).max(0xfff);
    let size = rd32(f, opt + 56)?
        .checked_add(size_mask)
        .map_or(0, |s| s & !size_mask);
    let header_size = rd32(f, opt + 60)?;
    // NumberOfRvaAndSizes, after four stack and heap sizes that are 8 bytes in PE32+.
    let count = opt + if wide { 108 } else { 92 };
    let ndirs = rd32(f, count)?.min(16);
    let dirs = (0..ndirs)
        .map(|i| Ok((rd32(f, count + 4 + 8 * i)?, rd32(f, count + 8 + 8 * i)?)))
        .collect::<Result<Vec<_>, String>>()?;
    if size == 0 || size > 0x2000_0000 {
        return Err(format!("image size {size:#x}"));
    }
    let mut image = vec![0u8; size as usize];
    let head = (header_size.max(0x1000) as usize)
        .min(f.len())
        .min(image.len());
    image[..head].copy_from_slice(&f[..head]);
    let mut sections = vec![(0, 0x1000, "header".to_string())];
    let table = opt + opt_size;
    for k in 0..nsections {
        let s = table + 40 * k;
        let sname: String = cstr(f, s)?.chars().take(8).collect();
        let vsize = rd32(f, s + 8)?;
        let va = rd32(f, s + 12)?;
        let raw_size = rd32(f, s + 16)?;
        let raw_off = rd32(f, s + 20)?;
        // Wine: dlls/ntdll/unix/virtual.c map_image_into_view (and tc's section_file_range):
        // the image fails to load when a section's mapped size reaches past SizeOfImage...
        const SECTOR: u64 = 0x1ff;
        let round = |addr: u64, size: u64, mask: u64| ((addr & mask) + size + mask) & !mask;
        let align_mask = u64::from(section_alignment.saturating_sub(1).max(0xfff));
        let map_size = exe::pe::section_map_size(vsize, raw_size, section_alignment);
        if u64::from(va) + round(u64::from(va), map_size, align_mask) > u64::from(size) {
            // (load_program's callers log it)
            return Err(format!(
                "section {sname} at {va:#x} (mapped size {map_size:#x}) is past SizeOfImage {size:#x}: Wine refuses the image"
            ));
        }
        // ...its raw data is mapped whatever its IMAGE_SCN_CNT_* flags say, read in 0x200-byte
        // sectors whatever FileAlignment says (PointerToRawData rounded down; its offset in the
        // sector plus SizeOfRawData rounded up), at most the mapped size; only a section without
        // a file offset or raw size stays zero. An unpacked dump keeps its packer's
        // UNINITIALIZED_DATA-only .rdata/.data (rct2demo, issue 1903)...
        let ptr = u64::from(raw_off);
        let file_size = round(ptr, u64::from(raw_size), SECTOR).min(map_size);
        if ptr != 0 && file_size != 0 {
            let file_start = ptr & !SECTOR;
            let len = f.len() as u64;
            // ...and the image fails to load when that data is past the file's end (the part
            // of its last sector past the end reads as zeros).
            if ptr >= len || file_start + file_size > (len + SECTOR) & !SECTOR {
                return Err(format!(
                    "section {sname}: raw data {raw_off:#x}+{raw_size:#x} is past the file's end ({len:#x}): Wine refuses the image"
                ));
            }
            let src = f.get(file_start as usize..(file_start + file_size).min(len) as usize);
            // In bounds: va + map_size is inside the image (checked above).
            let dst = image
                .get_mut(va as usize..)
                .and_then(|d| d.get_mut(..src?.len()));
            match (dst, src) {
                (Some(dst), Some(src)) => dst.copy_from_slice(src),
                _ => return Err(format!("section {sname}: can't place its raw data")),
            }
        }
        let mapped = runtime::round_to_page(raw_size.max(vsize)).min(size.saturating_sub(va));
        sections.push((va, mapped, sname));
    }
    let mut pe = Pe {
        name,
        host_path,
        guest: None,
        preferred,
        wide,
        fixed: characteristics & 1 != 0,
        image,
        sections,
        entry,
        is_dll: characteristics & 0x2000 != 0,
        dirs,
        imports: Vec::new(),
    };
    pe.imports = read_imports(&pe)?;
    Ok(pe)
}

fn dir(pe: &Pe, i: usize) -> (u32, u32) {
    pe.dirs.get(i).copied().unwrap_or((0, 0))
}

/// The import table, as tc reads it (tc/src/exe.rs read_imports).
fn read_imports(pe: &Pe) -> Result<Vec<Import>, String> {
    let img = &pe.image;
    let mut out = Vec::new();
    let (rva, _) = dir(pe, 1);
    if rva == 0 {
        return Ok(out);
    }
    let mut d = rva;
    loop {
        let ilt = rd32(img, d)?;
        let name_rva = rd32(img, d + 12)?;
        let iat = rd32(img, d + 16)?;
        if name_rva == 0 && iat == 0 {
            break;
        }
        let dll = cstr(img, name_rva)?;
        let mut e = if ilt != 0 { ilt } else { iat };
        let mut slot = iat;
        loop {
            let (v, by_ordinal) = if pe.wide {
                let v = rd64(img, e)?;
                (v, v >> 63 != 0)
            } else {
                let v = rd32(img, e)?;
                (u64::from(v), v >> 31 != 0)
            };
            if v == 0 {
                break;
            }
            let func = if by_ordinal {
                format!("ordinal{}", v & 0xffff)
            } else {
                cstr(img, (v as u32).wrapping_add(2))?
            };
            out.push(Import {
                dll: dll.clone(),
                func,
                slot,
            });
            let size = if pe.wide { 8 } else { 4 };
            e += size;
            slot += size;
        }
        d += 20;
    }
    Ok(out)
}

/// Apply the base relocations for a move to `base`.
fn relocate(pe: &mut Pe, base: u32) -> Result<(), String> {
    let delta = u64::from(base).wrapping_sub(pe.preferred);
    let (rva, size) = dir(pe, 5);
    // (A 64-bit module without a table or the flag has no absolute addresses and runs anywhere.)
    if rva == 0 && (!pe.wide || pe.fixed) {
        return Err(format!("{}: moved, but it has no relocations", pe.name));
    }
    let mut at = rva;
    while at + 8 <= rva + size {
        let page = rd32(&pe.image, at)?;
        let block = rd32(&pe.image, at + 4)?;
        if block < 8 {
            break;
        }
        for k in 0..(block - 8) / 2 {
            let e = rd16(&pe.image, at + 8 + 2 * k)?;
            match e >> 12 {
                0 => {}
                3 => {
                    let off = page + (e & 0xfff) as u32;
                    let v = rd32(&pe.image, off)?;
                    wr32(&mut pe.image, off, v.wrapping_add(delta as u32))?;
                }
                // IMAGE_REL_BASED_DIR64
                10 if pe.wide => {
                    let off = page + (e & 0xfff) as u32;
                    let v = rd64(&pe.image, off)?;
                    wr64(&mut pe.image, off, v.wrapping_add(delta))?;
                }
                t => return Err(format!("{}: relocation type {t}", pe.name)),
            }
        }
        at += block;
    }
    if pe.wide {
        // The loader updates ImageBase in the mapped header of an image it moves.
        let at = rd32(&pe.image, 0x3c)? + 24 + 24;
        wr64(&mut pe.image, at, u64::from(base))?;
    }
    Ok(())
}

/// A module's exports: (name, rva or forwarder) and (ordinal, rva or forwarder).
enum Target {
    Rva(u32),
    Forward(String),
}

fn read_exports(pe: &Pe) -> Result<(Vec<(String, Target)>, Vec<(u32, Target)>), String> {
    let img = &pe.image;
    let (rva, size) = dir(pe, 0);
    if rva == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let base = rd32(img, rva + 16)?;
    let nfuncs = rd32(img, rva + 20)?;
    let nnames = rd32(img, rva + 24)?;
    let funcs = rd32(img, rva + 28)?;
    let names = rd32(img, rva + 32)?;
    let ords = rd32(img, rva + 36)?;
    let target = |i: u32| -> Result<Target, String> {
        let f = rd32(img, funcs + 4 * i)?;
        Ok(if f >= rva && f < rva + size {
            Target::Forward(cstr(img, f)?)
        } else {
            Target::Rva(f)
        })
    };
    let mut by_ord = Vec::new();
    for i in 0..nfuncs.min(0x10000) {
        if rd32(img, funcs + 4 * i)? != 0 {
            by_ord.push((base + i, target(i)?));
        }
    }
    let mut by_name = Vec::new();
    for i in 0..nnames.min(0x10000) {
        let name = cstr(img, rd32(img, names + 4 * i)?)?;
        let idx = rd16(img, ords + 2 * i)? as u32;
        by_name.push((name, target(idx)?));
    }
    Ok((by_name, by_ord))
}

/// The file `name` in `dir`, matched without regard to case.
fn find_file(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let want = name.to_ascii_lowercase();
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        (n == want && e.path().is_file()).then(|| e.path())
    })
}

/// Whether winapi provides this DLL (builtins of that name, or an alias).
fn is_builtin_dll(dll: &str) -> bool {
    let stem = dll_name(dll);
    // THESEUS_PE_FROM_DISK=msvcrt,...: these load from the game's files even though winapi has
    // them (a layout that translates the game's own MSVCRT.dll, as Deus Ex's does).
    if envvar::var("THESEUS_PE_FROM_DISK")
        .is_ok_and(|l| l.split(',').any(|d| dll_name(d.trim()) == stem))
        || FROM_LAYOUT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&stem)
    {
        return false;
    }
    alias(&stem).is_some()
        || winapi::BUILTIN_TABLE
            .iter()
            .any(|(n, _)| n.split_once("::").is_some_and(|(d, _)| d == stem) && found(n))
}

/// Whether this program finds a builtin: some are 64-bit Windows's only.
fn found(name: &str) -> bool {
    wide() || !winapi::win64_only(name)
}

/// The winapi module serving a DLL stem: THESEUS_PE_ALIAS's or THESEUS_PE_LAYER's when they name
/// one, else winapi::DLL_ALIASES's (d3dx9_34 -> d3dx9_27...), as tc's layout binds imports (issue
/// 2119). A DLL a layout lists as the program's own keeps its name all the same (FROM_LAYOUT, as
/// tc's winapi_dll keeps a program module's): is_builtin_dll answers false for it first.
fn alias(stem: &str) -> Option<&'static str> {
    alias_in(env_aliases(), stem)
}

/// THESEUS_PE_ALIAS's and THESEUS_PE_LAYER's aliases (none before main reads them, as in tests).
fn env_aliases() -> &'static [(String, String)] {
    ALIASES.get().map_or(&[], Vec::as_slice)
}

/// `alias` given the environment's aliases, which come first.
fn alias_in<'a>(env: &'a [(String, String)], stem: &str) -> Option<&'a str> {
    env.iter()
        .find(|(d, _)| d == stem)
        .map(|(_, m)| m.as_str())
        .or_else(|| {
            winapi::DLL_ALIASES
                .iter()
                .find(|(d, _)| *d == stem)
                .map(|(_, m)| *m)
        })
}

/// The aliases `register` exports under the aliased name: the environment's, then the
/// winapi::DLL_ALIASES ones for DLLs the program imports from winapi (`imported`). Only those, so
/// GetModuleHandle of an aliased DLL nobody imports stays NULL, as before.
fn registered_aliases(env: &[(String, String)], imported: &[String]) -> Vec<(String, String)> {
    let mut out = env.to_vec();
    for (d, m) in winapi::DLL_ALIASES {
        if imported.iter().any(|i| i == d) && !out.iter().any(|(e, _)| e == d) {
            out.push((d.to_string(), m.to_string()));
        }
    }
    out
}

/// THESEUS_PE_ALIAS (`dll=module,...`) and THESEUS_PE_LAYER's `module <dll> winapi::<module>`.
fn read_aliases() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(list) = envvar::var("THESEUS_PE_ALIAS") {
        for pair in list.split(',') {
            if let Some((d, m)) = pair.split_once('=') {
                out.push((dll_name(d.trim()), m.trim().to_string()));
            }
        }
    }
    if let Ok(files) = envvar::var("THESEUS_PE_LAYER") {
        for file in files.split(';').filter(|f| !f.is_empty()) {
            let text = std::fs::read_to_string(file).unwrap_or_else(|e| {
                eprintln!("pe-interp: THESEUS_PE_LAYER {file}: {e}");
                String::new()
            });
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                let mut w = line.split_whitespace();
                if let (Some("module"), Some(d), Some(m)) = (w.next(), w.next(), w.next())
                    && let Some(m) = m.strip_prefix("winapi::")
                {
                    out.push((dll_name(d), m.to_string()));
                }
            }
        }
    }
    out
}

/// The guest's path of a host file: C:\ is the host's current directory (kernel32's
/// resolve_path).
fn guest_path(host: &std::path::Path) -> String {
    let cwd = std::env::current_dir().ok();
    let abs = std::fs::canonicalize(host).unwrap_or_else(|_| host.to_path_buf());
    let rel = cwd
        .and_then(|c| std::fs::canonicalize(c).ok())
        .and_then(|c| abs.strip_prefix(c).ok().map(|r| r.to_path_buf()));
    match rel {
        Some(r) => format!("C:\\{}", r.to_string_lossy().replace('/', "\\")),
        None => format!(
            "C:\\{}",
            host.file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned())
        ),
    }
}

struct Program {
    modules: Vec<&'static ModuleData>,
    builtins: CodeMap<ContFn>,
}

/// Load the exe and its DLLs (see the module comment).
fn load_program(exe_path: &std::path::Path) -> Result<Program, String> {
    let read = |p: &std::path::Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let exe_dir = exe_path
        .parent()
        .map(|p| {
            if p.as_os_str().is_empty() {
                std::path::Path::new(".")
            } else {
                p
            }
        })
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();
    let search = [exe_dir.clone(), std::path::PathBuf::from(".")];
    let file_name = |p: &std::path::Path| {
        p.file_name()
            .map_or("program.exe".into(), |n| n.to_string_lossy().into_owned())
    };
    let mut pes = vec![parse_pe(
        file_name(exe_path),
        exe_path.to_path_buf(),
        &read(exe_path)?,
    )?];
    if pes[0].is_dll {
        return Err("a DLL, not an exe".into());
    }
    WIDE.store(pes[0].wide, Ordering::Relaxed);
    if wide()
        && !cfg!(all(
            feature = "x64",
            target_os = "linux",
            target_arch = "x86_64"
        ))
    {
        return Err("a 64-bit program needs x86-64 Linux and feature x64".into());
    }
    let same_bits = |pe: Pe| {
        if pe.wide == wide() {
            Ok(pe)
        } else {
            Err("not of the program's machine type".to_string())
        }
    };
    let have = |pes: &[Pe], name: &str| pes.iter().any(|p| file_key(&p.name) == file_key(name));
    // THESEUS_PE_LAYOUT=<file>: a tc layout's modules (`<host path> <Windows path>`, host paths
    // relative to the file; catalog/<game>/<game>.layout), with their Windows paths.
    if let Ok(layout) = envvar::var("THESEUS_PE_LAYOUT") {
        let text = std::fs::read_to_string(&layout).map_err(|e| format!("{layout}: {e}"))?;
        let base_dir = std::path::Path::new(&layout)
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf();
        let exe_abs = std::fs::canonicalize(exe_path).ok();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let mut w = line.split_whitespace();
            let (Some(host), Some(guest)) = (w.next(), w.next()) else {
                continue;
            };
            if !guest.contains(':') || ["dynamic", "layer", "exe_base", "module"].contains(&host) {
                continue;
            }
            let host = base_dir.join(host);
            if std::fs::canonicalize(&host).ok() == exe_abs {
                pes[0].guest = Some(guest.to_string());
                continue;
            }
            let name = file_name(&host);
            // The environment's aliases only: a DLL the layout lists that winapi::DLL_ALIASES
            // names is the program's own module, as in tc (winapi_dll_in).
            let stem = dll_name(&name);
            if env_aliases().iter().any(|(d, _)| *d == stem) || have(&pes, &name) {
                continue;
            }
            FROM_LAYOUT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(dll_name(&name));
            match read(&host)
                .and_then(|f| parse_pe(name, host.clone(), &f))
                .and_then(same_bits)
            {
                // Another exe (a layout made for a patched copy of this one) isn't a module, but
                // its Windows path is the exe's (Hitman's .exe.orig beside the patched exe).
                Ok(pe) if !pe.is_dll => {
                    pes[0].guest.get_or_insert_with(|| guest.to_string());
                }
                Ok(mut pe) => {
                    pe.guest = Some(guest.to_string());
                    pes.push(pe);
                }
                Err(e) => eprintln!("pe-interp: not loading {}: {e}", host.display()),
            }
        }
    }
    // The exe directory's DLLs and THESEUS_PE_PRELOAD's files, then whatever they import.
    let mut queue: Vec<String> = Vec::new();
    // Without a layout, every DLL beside the exe; a layout lists the program's modules itself
    // (as tc's program has them: Halo's handles its Keystone UI failing to load).
    let scan = envvar::var_os("THESEUS_PE_LAYOUT").is_none();
    if let Some(rd) = std::fs::read_dir(&exe_dir).ok().filter(|_| scan) {
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.to_ascii_lowercase().ends_with(".dll"))
            .collect();
        names.sort();
        queue.extend(names);
    }
    if let Ok(list) = envvar::var("THESEUS_PE_PRELOAD") {
        queue.extend(
            list.split(';')
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        );
    }
    for pe in &pes {
        queue.extend(pe.imports.iter().map(|i| i.dll.clone()));
    }
    while let Some(name) = queue.pop() {
        if is_builtin_dll(&name) || have(&pes, &name) {
            continue;
        }
        let file = if name.contains('.') {
            name.clone()
        } else {
            format!("{name}.dll")
        };
        // A preload with a directory: relative to the exe's.
        let in_dir = std::path::Path::new(&file);
        let found = if in_dir.components().count() > 1 {
            let p = exe_dir.join(in_dir);
            p.is_file().then_some(p)
        } else {
            search.iter().find_map(|d| find_file(d, &file))
        };
        let Some(path) = found else {
            continue; // bound to stubs below
        };
        match read(&path)
            .and_then(|f| parse_pe(file_name(&path), path.clone(), &f))
            .and_then(same_bits)
        {
            Ok(pe) => {
                queue.extend(pe.imports.iter().map(|i| i.dll.clone()));
                pes.push(pe);
            }
            Err(e) => eprintln!("pe-interp: not loading {}: {e}", path.display()),
        }
    }

    // Bases: the preferred one when free, else the next free 64K-aligned place.
    let limit = runtime::guest_size() as u64;
    let mut placed: Vec<(u32, u32)> = Vec::new();
    let mut bases = Vec::new();
    for (i, pe) in pes.iter().enumerate() {
        let size = pe.image.len() as u32;
        let free = |b: u32, placed: &[(u32, u32)]| {
            b >= 0x10000
                && (b as u64 + size as u64) <= limit
                && placed.iter().all(|&(lo, hi)| b >= hi || b + size <= lo)
        };
        let preferred = u32::try_from(pe.preferred).unwrap_or(0);
        let base = if free(preferred, &placed) {
            preferred
        } else if i == 0 && !pe.wide {
            return Err(format!(
                "exe at {:#x}+{size:#x} doesn't fit the guest memory (rebasing an exe isn't supported)",
                pe.preferred
            ));
        } else {
            // (A 64-bit exe prefers an address above 4 GiB, so it always moves.)
            let mut b = if i == 0 { 0x40_0000u32 } else { 0x1000_0000 };
            while !free(b, &placed) {
                b = b.wrapping_add(0x10000);
                if b as u64 + size as u64 > limit {
                    return Err(format!("{}: no room in the guest memory", pe.name));
                }
            }
            b
        };
        placed.push((base, base + size));
        bases.push(base);
    }
    for (pe, &base) in pes.iter_mut().zip(&bases) {
        if u64::from(base) != pe.preferred {
            eprintln!(
                "pe-interp: {} at {base:#x} (prefers {:#x})",
                pe.name, pe.preferred
            );
            relocate(pe, base)?;
        }
    }

    // Exports, at their final addresses.
    let mut exports: Vec<(Vec<(String, Target)>, Vec<(u32, Target)>)> = Vec::new();
    for pe in &pes {
        exports.push(read_exports(pe)?);
    }
    let index: std::collections::HashMap<&str, usize> = winapi::BUILTIN_TABLE
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| found(name))
        .map(|(i, (name, _))| (*name, i))
        .collect();
    let mut missing: Vec<String> = Vec::new();
    let mut builtin_dlls: Vec<String> = Vec::new();
    // The address an import resolves to (`depth` bounds forwarder chains).
    fn resolve(
        dll: &str,
        func: &str,
        pes: &[Pe],
        bases: &[u32],
        exports: &[(Vec<(String, Target)>, Vec<(u32, Target)>)],
        index: &std::collections::HashMap<&str, usize>,
        missing: &mut Vec<String>,
        builtin_dlls: &mut Vec<String>,
        depth: u32,
    ) -> Result<u32, String> {
        let stem = dll_name(dll);
        let module = (!is_builtin_dll(dll))
            .then(|| pes.iter().position(|p| file_key(&p.name) == file_key(dll)))
            .flatten();
        if let Some(m) = module {
            let (by_name, by_ord) = &exports[m];
            let t = match func
                .strip_prefix("ordinal")
                .and_then(|n| n.parse::<u32>().ok())
            {
                Some(n) => by_ord.iter().find(|(o, _)| *o == n).map(|(_, t)| t),
                None => by_name.iter().find(|(n, _)| n == func).map(|(_, t)| t),
            };
            match t {
                Some(Target::Rva(r)) => return Ok(bases[m].wrapping_add(*r)),
                Some(Target::Forward(f)) if depth < 8 => {
                    if let Some((d, fname)) = f.split_once('.') {
                        let fname = match fname.strip_prefix('#') {
                            Some(n) => format!("ordinal{n}"),
                            None => fname.to_string(),
                        };
                        return resolve(
                            d,
                            &fname,
                            pes,
                            bases,
                            exports,
                            index,
                            missing,
                            builtin_dlls,
                            depth + 1,
                        );
                    }
                }
                _ => {}
            }
        } else {
            let module = alias(&stem).unwrap_or(&stem).to_string();
            if !builtin_dlls.contains(&stem) {
                builtin_dlls.push(stem.clone());
            }
            if let Some(&i) = index.get(format!("{module}::{func}").as_str()) {
                return Ok(builtin_at(i));
            }
            // A C++-mangled export (msvcrt's operator new...): its builtin carries tc's
            // rust_name of it, found through the exact table rather than the lossy mapping.
            if module == "msvcrt"
                && let Some(rust) = winapi::msvcrt::mangled_export(func)
                && let Some(&i) = index.get(format!("msvcrt::{rust}").as_str())
            {
                return Ok(builtin_at(i));
            }
        }
        let name = format!("{stem}!{func}");
        let k = match missing.iter().position(|m| *m == name) {
            Some(k) => k,
            None => {
                missing.push(name);
                missing.len() - 1
            }
        };
        if k >= STUBS.len() {
            return Err(format!("more than {} missing imports", STUBS.len()));
        }
        Ok(stub_at(k))
    }
    let mut data_imports: Vec<(u32, &'static str, &'static str)> = Vec::new();
    let mut binds: Vec<Vec<(u32, u32)>> = Vec::new();
    for (m, pe) in pes.iter().enumerate() {
        let mut b = Vec::new();
        for imp in &pe.imports {
            let stem = dll_name(&imp.dll);
            if is_builtin_dll(&imp.dll)
                && winapi::is_data_export(alias(&stem).unwrap_or(&stem), &imp.func)
            {
                let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
                let dll = leak(alias(&stem).unwrap_or(&stem).to_string());
                data_imports.push((bases[m].wrapping_add(imp.slot), dll, leak(imp.func.clone())));
                continue;
            }
            let addr = resolve(
                &imp.dll,
                &imp.func,
                &pes,
                &bases,
                &exports,
                &index,
                &mut missing,
                &mut builtin_dlls,
                0,
            )?;
            b.push((imp.slot, addr));
        }
        binds.push(b);
    }
    if !data_imports.is_empty() && !cfg!(feature = "x64") {
        // winapi binds variables only with its x64 feature (data_imports.rs).
        let names: Vec<String> = data_imports
            .iter()
            .map(|(_, d, f)| format!("{d}!{f}"))
            .collect();
        eprintln!(
            "pe-interp: data imports left unbound (their slots are 0; build with feature x64): {}",
            names.join(", ")
        );
    }
    let mut images = Vec::new();
    let mut modules = Vec::new();
    let _ = DATA_IMPORTS.set(data_imports);
    for (i, (mut pe, base)) in pes.into_iter().zip(bases.iter().copied()).enumerate() {
        for &(slot, addr) in &binds[i] {
            if pe.wide {
                wr64(&mut pe.image, slot, u64::from(addr))?;
            } else {
                wr32(&mut pe.image, slot, addr)?;
            }
        }
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let (by_name, by_ord) = &exports[i];
        let rva_of = |t: &Target| match t {
            Target::Rva(r) => Some(base.wrapping_add(*r)),
            Target::Forward(_) => None,
        };
        let ex: Vec<(&'static str, u32)> = by_name
            .iter()
            .filter_map(|(n, t)| Some((leak(n.clone()), rva_of(t)?)))
            .collect();
        let ords: Vec<(u32, u32)> = by_ord
            .iter()
            .filter_map(|(o, t)| Some((*o, rva_of(t)?)))
            .collect();
        let mut deps: Vec<&'static str> = Vec::new();
        for imp in &pe.imports {
            if !is_builtin_dll(&imp.dll) && !deps.iter().any(|d| dll_name(d) == dll_name(&imp.dll))
            {
                deps.push(leak(imp.dll.clone()));
            }
        }
        let (res, res_size) = dir(&pe, 2);
        let data = ModuleData {
            name: leak(pe.name.clone()),
            path: leak(
                pe.guest
                    .clone()
                    .unwrap_or_else(|| guest_path(&pe.host_path)),
            ),
            base,
            size: pe.image.len() as u32,
            entry: if pe.entry != 0 {
                base.wrapping_add(pe.entry)
            } else {
                0
            },
            is_dll: pe.is_dll,
            exports: Box::leak(ex.into_boxed_slice()),
            ordinals: Box::leak(ords.into_boxed_slice()),
            imports: Box::leak(deps.into_boxed_slice()),
            resources: if res != 0 {
                base + res..base + res + res_size
            } else {
                0..0
            },
            funcs: runtime::CodeMap::EMPTY,
            init: if i == 0 { init } else { init_none },
        };
        modules.push(&*Box::leak(Box::new(data)));
        images.push(Image {
            base,
            bytes: pe.image,
            sections: pe.sections,
        });
    }

    let mut builtins: Vec<(u32, ContFn)> = winapi::BUILTIN_TABLE
        .iter()
        .enumerate()
        .map(|(i, _)| (builtin_at(i), builtin_entry(i)))
        .collect();
    // The whole pool: GetProcAddress misses take stubs past the static imports' (SoftExports).
    builtins.extend(STUBS.iter().enumerate().map(|(k, &f)| (stub_at(k), f)));
    #[cfg(all(feature = "x64", target_os = "linux", target_arch = "x86_64"))]
    if wide() {
        winapi::program::set_x64();
        // The processor's lock prefix is atomic, whatever the program's.
        for m in &modules {
            runtime::interrupt::note_atomic_locks(m.name);
        }
        direct::install(builtins.iter().map(|&(at, _)| at).collect());
    }
    let builtins = CodeMap::made(&builtins);
    let _ = SOFT.set(soft_imports());
    let _ = SOFT_GPA.set(envvar::var_os("THESEUS_SOFT_GPA").is_some());
    *MISSING.lock().unwrap_or_else(|e| e.into_inner()) = missing;
    let _ = IMPORTED_DLLS.set(builtin_dlls);
    let _ = IMAGES.set(images);
    Ok(Program { modules, builtins })
}

/// winapi::NO_GUEST_WRITE's builtins' addresses (their BUILTIN_TABLE index past BUILTIN_BASE).
#[cfg(feature = "jit")]
fn no_write_builtins() -> Vec<u32> {
    winapi::NO_GUEST_WRITE
        .iter()
        .filter_map(|name| {
            let i = winapi::BUILTIN_TABLE.iter().position(|(n, _)| n == name)?;
            Some(builtin_at(i))
        })
        .collect()
}

/// ModuleData::init of the exe: every module's image into guest memory (program::run calls each
/// module's init; the DLLs' do nothing).
fn init(_regs: &mut Regs, memory: &mut Memory, mappings: &mut Mappings) {
    #[cfg(feature = "x64")]
    for &(slot, dll, name) in DATA_IMPORTS.get().into_iter().flatten() {
        runtime::register_data_import(slot, dll, name);
    }
    mappings.reserve(Mapping {
        desc: "null page".to_string(),
        addr: 0,
        size: 0x1000,
        section: false,
    });
    for img in IMAGES.get().into_iter().flatten() {
        for (rva, size, name) in &img.sections {
            if *size == 0 {
                continue;
            }
            mappings.reserve(Mapping {
                desc: name.clone(),
                addr: img.base + rva,
                size: *size,
                section: true,
            });
        }
        memory.bytes[img.base as usize..][..img.bytes.len()].copy_from_slice(&img.bytes);
    }
}

fn init_none(_regs: &mut Regs, _memory: &mut Memory, _mappings: &mut Mappings) {}

/// program::run's `register`: what GetProcAddress and GetModuleHandle find (see the module
/// comment). Aliases first, so GetProcAddress on an aliased DLL finds its module's builtins.
fn register() {
    if SOFT.get().is_some_and(|s| !s.is_empty()) {
        winapi::kernel32::lock().dlls = Box::new(SoftExports(Default::default()));
    }
    let imported = IMPORTED_DLLS.get().map_or(&[][..], Vec::as_slice);
    for (dll, module) in &registered_aliases(env_aliases(), imported) {
        for (i, (name, _)) in winapi::BUILTIN_TABLE.iter().enumerate() {
            if let Some((m, func)) = name.split_once("::")
                && m == module
                && found(name)
            {
                // An msvcrt builtin from another runtime (msvcr80's _set_invalid_parameter_handler,
                // msvcr70/71's __security_error_handler) isn't an export of this one.
                if m == "msvcrt"
                    && !winapi::msvcrt::exported_in(
                        func,
                        winapi::msvcrt::version::msvcr_ver_of(dll),
                    )
                {
                    continue;
                }
                winapi::kernel32::register_export(dll, func, builtin_at(i));
            }
        }
        winapi::kernel32::register_module(dll);
    }
    for (i, (name, _)) in winapi::BUILTIN_TABLE.iter().enumerate() {
        let Some((dll, func)) = name.split_once("::") else {
            continue;
        };
        if !found(name) {
            continue;
        }
        // A function that is a whole stub isn't exported (GetProcAddress answers NULL, as a
        // program probing for it expects), but a COM method ("Interface::Method") is: winapi
        // builds an interface's vtable from all of its methods' addresses (com::new_object).
        if !func.contains("::")
            && winapi::export_kind(name).is_some_and(winapi::stub_kind::is_whole_stub)
        {
            continue;
        }
        // msvcrt.dll itself has none of the later runtimes' exports.
        if dll == "msvcrt" && !winapi::msvcrt::exported_in(func, 0) {
            continue;
        }
        winapi::kernel32::register_export(dll, func, builtin_at(i));
    }
    // msvcrt's C++ exports under their mangled names, for GetProcAddress (msvcp's heap
    // initialisation looks up operator new/delete so), on msvcrt and the DLLs aliased to it.
    let crt_names = std::iter::once("msvcrt").chain(
        ALIASES
            .get()
            .into_iter()
            .flatten()
            .filter(|(_, m)| m == "msvcrt")
            .map(|(d, _)| d.as_str()),
    );
    for dll in crt_names {
        for (mangled, rust) in winapi::msvcrt::MANGLED_EXPORTS {
            let key = format!("msvcrt::{rust}");
            if let Some(i) = winapi::BUILTIN_TABLE.iter().position(|(n, _)| *n == key) {
                winapi::kernel32::register_export(dll, mangled, builtin_at(i));
            }
        }
    }
    for dll in IMPORTED_DLLS.get().into_iter().flatten() {
        winapi::kernel32::register_module(dll);
    }
}

/// The program this process runs (its host path, absolute): a CreateProcess of its own name
/// re-runs it.
static OWN_EXE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// winapi's spawner (kernel32 child.rs): this interpreter on `exe`, or on the program it runs.
fn spawn(exe: Option<&std::path::Path>) -> Option<std::process::Command> {
    let me = std::env::current_exe().ok()?;
    let exe = match exe {
        Some(p) => p.to_path_buf(),
        None => OWN_EXE.get()?.clone(),
    };
    let mut cmd = std::process::Command::new(me);
    cmd.arg(exe);
    Some(cmd)
}

/// A child process (THESEUS_PARENT_PID) exits once its parent has: Windows would keep it
/// running, but a harness that stops a test program must not leave its children behind
/// (counted as faked by kernel32's CreateProcess).
fn watch_parent() {
    #[cfg(unix)]
    if let Some(parent) = envvar::var(winapi::kernel32::PARENT_PID_VAR)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
    {
        let _ = std::thread::Builder::new()
            .name("parent-watch".into())
            .spawn(move || {
                loop {
                    if std::os::unix::process::parent_id() != parent {
                        eprintln!("pe-interp: parent process {parent} has exited; exiting");
                        std::process::exit(1);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            });
    }
}

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: pe-interp <exe>  (the guest's command line: THESEUS_CMDLINE)");
        std::process::exit(2);
    };
    let _ = ALIASES.set(read_aliases());
    #[cfg(feature = "jit")]
    {
        theseus_jit::install();
        theseus_jit::set_no_write(no_write_builtins());
    }
    let path = std::path::PathBuf::from(path);
    // CreateProcess (issue 1459): children are more pe-interp processes.
    let _ = OWN_EXE.set(std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone()));
    winapi::kernel32::set_spawner(spawn);
    watch_parent();
    let program = match load_program(&path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pe-interp: {}: {e}", path.display());
            std::process::exit(2);
        }
    };
    if envvar::var_os("THESEUS_CMDLINE").is_none() {
        // SAFETY: before any other thread exists.
        unsafe { std::env::set_var("THESEUS_CMDLINE", program.modules[0].name) };
    }
    for m in &program.modules[1..] {
        eprintln!("pe-interp: {} at {:#x} ({})", m.name, m.base, m.path);
    }
    let exe = program.modules[0];
    let dlls: &'static [&'static ModuleData] =
        Box::leak(program.modules[1..].to_vec().into_boxed_slice());
    // The interpreter nests a host call per guest call: a deep guest stack needs a deep host
    // one.
    let main = std::thread::Builder::new()
        .name("main".into())
        .stack_size(1 << 30)
        .spawn(move || winapi::program::run(exe, dlls, program.builtins, register));
    match main.map(|t| t.join()) {
        Ok(Ok(())) => {}
        Ok(Err(_)) => std::process::exit(101),
        Err(e) => {
            eprintln!("pe-interp: can't start the program's thread: {e}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
#[path = "tests_sections.rs"]
mod tests_sections;

#[cfg(test)]
#[path = "tests_wide.rs"]
mod tests_wide;

#[cfg(test)]
mod tests {
    use super::{MISSING, SOFT, SOFT_GPA, STUB_BASE, SoftExports, parse_u32, soft_line};
    use winapi::kernel32::DLLs;

    /// Issue 1405: under THESEUS_SOFT_IMPORTS and THESEUS_SOFT_GPA a GetProcAddress miss on the
    /// soft list gets a stub (the same one each time, after the static imports'); a name off the
    /// list, a module not loaded and an export winapi has answer as before. Without
    /// THESEUS_SOFT_GPA the miss is NULL, as before. (Statics: one test sets them.)
    #[test]
    fn soft_get_proc_address() {
        let soft = [("ntdll!NtCreateFile".to_string(), (44, 0xc000_0002))];
        assert!(SOFT.set(soft.into_iter().collect()).is_ok());
        *MISSING.lock().unwrap() = vec!["kernel32!Static".into()];
        let mut dlls = SoftExports(Default::default());
        dlls.register_export("ntdll", "RtlGetVersion", 0xfafb_0010);
        let ntdll = dlls.load_library("ntdll.dll");
        assert_ne!(ntdll, 0);
        // THESEUS_SOFT_GPA unset: NULL, and no stub taken.
        assert_eq!(dlls.get_proc_address(ntdll, "NtCreateFile"), 0);
        assert_eq!(MISSING.lock().unwrap().len(), 1);
        assert!(SOFT_GPA.set(true).is_ok());
        assert_eq!(dlls.get_proc_address(ntdll, "RtlGetVersion"), 0xfafb_0010);
        assert_eq!(dlls.get_proc_address(ntdll, "NtCreateFile"), STUB_BASE + 1);
        assert_eq!(dlls.get_proc_address(ntdll, "NtCreateFile"), STUB_BASE + 1);
        assert_eq!(dlls.get_proc_address(ntdll, "NtNotOnTheList"), 0);
        assert_eq!(dlls.get_proc_address(0x1234, "NtCreateFile"), 0);
        assert_eq!(
            super::stub_entry(1),
            ("ntdll!NtCreateFile".into(), Some((44, 0xc000_0002)))
        );
        assert_eq!(super::stub_entry(0).1, None);
    }

    /// Issue 2119: with no THESEUS_PE_ALIAS or THESEUS_PE_LAYER (ALIASES unset, as in a test), an
    /// import from d3dx9_34 (Crysis's CryRenderD3D9.dll) binds to d3dx9_27's builtins through
    /// winapi::DLL_ALIASES, as tc's layout binds it (issue 951).
    #[test]
    fn static_dll_aliases() {
        assert_eq!(super::alias("d3dx9_34"), Some("d3dx9_27"));
        assert!(super::is_builtin_dll("D3DX9_34.dll"));
        assert!(
            winapi::BUILTIN_TABLE
                .iter()
                .any(|(n, _)| *n == "d3dx9_27::D3DXCreateEffect")
        );
        assert_eq!(super::alias("sdl264"), Some("sdl2"));
        assert_eq!(super::alias("d3dx9_27"), None);
        assert_eq!(super::alias("kernel32"), None);
        // THESEUS_PE_ALIAS and THESEUS_PE_LAYER keep priority over the static table.
        let env = [("d3dx9_34".to_string(), "d3dx9_36".to_string())];
        assert_eq!(super::alias_in(&env, "d3dx9_34"), Some("d3dx9_36"));
        assert_eq!(super::alias_in(&env, "d3dx9_35"), Some("d3dx9_27"));
        // GetProcAddress finds d3dx9_34's functions when the program imports it, and only then.
        let regs = super::registered_aliases(&[], &["d3dx9_34".to_string()]);
        assert_eq!(regs, [("d3dx9_34".to_string(), "d3dx9_27".to_string())]);
        assert!(super::registered_aliases(&[], &[]).is_empty());
        assert_eq!(
            super::registered_aliases(&env, &["d3dx9_34".to_string()]),
            env
        );
    }

    /// A 32-bit program doesn't find the functions only 64-bit Windows exports
    /// (winapi::WIN64_ONLY): GetProcAddress gives NULL with ERROR_PROC_NOT_FOUND.
    #[test]
    fn no_win64_only_exports() {
        // GetProcAddress starts the host: headless, with SDL's dummy drivers, as winapi's tests.
        static HEADLESS: std::sync::Once = std::sync::Once::new();
        // SAFETY: set once, before this test reads the environment; no other test here does.
        HEADLESS.call_once(|| unsafe {
            envvar::set_var("THESEUS_HEADLESS", "1");
            std::env::set_var("SDL_VIDEODRIVER", "dummy");
            std::env::set_var("SDL_AUDIODRIVER", "dummy");
        });
        winapi::kernel32::init_state(0x40_0000, 0..0);
        super::register();
        let mut memory = runtime::Memory::leak_new(0x2_0000);
        memory.null_page = false;
        let mut ctx = runtime::Context::new(
            runtime::CPU::default(),
            0,
            1,
            memory,
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let user32 = winapi::kernel32::lock().dlls.load_library("user32.dll");
        assert_ne!(user32, 0);
        // (A name below 0x10000 would be read as an ordinal.)
        let mut find = |name: &str| {
            for (i, b) in name.bytes().chain([0]).enumerate() {
                ctx.memory.write::<u8>(0x1_0000 + i as u32, b);
            }
            let addr =
                winapi::kernel32::GetProcAddress(&mut ctx, user32, winapi::Ptr::new(0x1_0000));
            (addr, winapi::kernel32::GetLastError(&mut ctx))
        };
        assert_eq!(winapi::WIN64_ONLY.len(), 8);
        for name in winapi::WIN64_ONLY {
            let (dll, func) = name.split_once("::").unwrap();
            assert_eq!(dll, "user32");
            assert!(
                winapi::BUILTIN_TABLE.iter().any(|(n, _)| n == name),
                "{name}"
            );
            assert_eq!(find(func), (0, 127), "{func}");
        }
        assert_ne!(find("GetWindowLongA").0, 0);
        // vulkan-1's functions have 64-bit entries only (deusex-web issue 3490): to a 32-bit
        // program there is no such DLL.
        #[cfg(feature = "x64")]
        assert!(
            winapi::BUILTIN_TABLE
                .iter()
                .any(|(n, _)| *n == "vulkan-1::vkCreateInstance")
        );
        assert!(!super::is_builtin_dll("vulkan-1.dll"));
        winapi::program::hooks::install_all();
        assert_eq!(
            winapi::hooks::lookup_export("vulkan-1", "vkCreateInstance"),
            None
        );
    }

    #[test]
    fn soft_lines() {
        assert_eq!(
            soft_line("user32!Foo 8", parse_u32),
            Some(("user32!Foo", 8))
        );
        assert_eq!(
            soft_line("advapi32!RegEnumValueW 120", parse_u32),
            Some(("advapi32!RegEnumValueW", 120))
        );
        assert_eq!(
            soft_line("ole32!Bar 0x80004001", parse_u32),
            Some(("ole32!Bar", 0x8000_4001))
        );
        assert_eq!(soft_line("bad", parse_u32), None);
        assert_eq!(soft_line("x!y nope", parse_u32), None);
    }
}
