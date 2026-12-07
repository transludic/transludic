//! pe-interp: run a 32-bit Windows exe without translating it. The exe is loaded at run time
//! (its sections mapped as tc maps them, its imports bound to winapi's builtins by name), and
//! all of its code runs in the runtime's interpreter (feature `interp`): the program has no
//! translated code, so every address dispatch reaches is interpreted. One build serves any
//! program, which is what makes it fit Wine's conformance tests (deusex-web
//! tools/conformance.sh --interp): a test exe runs seconds after it is compiled, instead of
//! after a tc translation and a cargo build of the result.
//!
//!   pe-interp <exe>     the guest's command line is THESEUS_CMDLINE (else the exe's name)
//!
//! How it differs from a translated program (winapi::program::run, which this uses):
//! - **Builtins:** every winapi builtin is in the program (winapi's `BUILTIN_TABLE`), at an
//!   address of its own; an import winapi lacks gets an entry that fails when called with
//!   `import <dll>!<func> is not implemented`, as tc's stubs do.
//! - **GetProcAddress** finds every builtin winapi implements (not a whole stub), and
//!   GetModuleHandle every DLL winapi has: a program translated by tc finds only what it imports
//!   and winapi's DYNAMIC_EXPORTS. That is closer to Windows, where every system DLL is there.
//! - **Data imports** (msvcrt's `_acmdln`, ...) need winapi's x64 feature to be bound; without
//!   it their slots stay 0 and the loader says so.
//! - Speed: the interpreter, not compiled code. Wine's tests are mostly checks that run once.

use std::sync::OnceLock;

use runtime::{Cont, ContFn, Context, Mapping, Mappings, Memory, ModuleData, Regs};

include!(concat!(env!("OUT_DIR"), "/stubs.rs"));

/// Where builtin N of winapi's table lives in the guest's address space (above guest memory,
/// like tc's builtin addresses; below them, winapi's SEH markers at 0xfafa_0001...).
const BUILTIN_BASE: u32 = 0xfafb_0000;
/// Where missing import N's entry lives.
const STUB_BASE: u32 = 0xfaf0_0000;

/// The loaded exe: what `init` writes into guest memory.
struct Image {
    /// The file.
    file: Vec<u8>,
    base: u32,
    size: u32,
    /// (guest address, size, file range to copy or None for zeroes, name)
    sections: Vec<(u32, u32, Option<std::ops::Range<usize>>, String)>,
    /// IAT slots and the addresses they get.
    iat: Vec<(u32, u32)>,
}

static IMAGE: OnceLock<Image> = OnceLock::new();
/// The names of the imports winapi lacks, by stub index ("dll!func").
static MISSING: OnceLock<Vec<String>> = OnceLock::new();
/// The DLLs the exe imports from (registered as loaded, as tc does).
static IMPORTED_DLLS: OnceLock<Vec<String>> = OnceLock::new();

fn missing<const N: usize>(_ctx: &mut Context) -> Cont {
    let name = MISSING
        .get()
        .and_then(|m| m.get(N))
        .map_or("?", |s| s.as_str());
    panic!("import {name} is not implemented")
}

fn u16_at(b: &[u8], off: usize) -> Result<u16, String> {
    b.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("truncated at {off:#x}"))
}

fn u32_at(b: &[u8], off: usize) -> Result<u32, String> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("truncated at {off:#x}"))
}

fn cstr_at(b: &[u8], off: usize) -> Result<String, String> {
    let s = b
        .get(off..)
        .ok_or_else(|| format!("name at {off:#x} outside the image"))?;
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    Ok(String::from_utf8_lossy(&s[..end]).into_owned())
}

/// The file offset of an RVA (in a section's raw data, or the headers).
fn rva_to_off(file: &[u8], sections: &[(u32, u32, u32, u32)], rva: u32) -> Result<usize, String> {
    for &(va, vsize, raw_off, raw_size) in sections {
        if rva >= va && rva < va + vsize.max(raw_size) {
            let off = (rva - va) as usize;
            if off < raw_size as usize {
                return Ok(raw_off as usize + off);
            }
            return Err(format!("rva {rva:#x} is in a section's uninitialized part"));
        }
    }
    if (rva as usize) < file.len() {
        return Ok(rva as usize);
    }
    Err(format!("rva {rva:#x} outside the image"))
}

/// A DLL name as tc's module names go: lowercase, without the extension.
fn dll_name(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    match stem {
        "sdl264" => "sdl2".to_string(),
        s => s.to_string(),
    }
}

struct Loaded {
    image: Image,
    entry: u32,
    resources: std::ops::Range<u32>,
    builtins: Vec<(u32, ContFn)>,
    missing: Vec<String>,
    dlls: Vec<String>,
}

fn load(file: Vec<u8>) -> Result<Loaded, String> {
    if u16_at(&file, 0)? != 0x5a4d {
        return Err("not an MZ executable".into());
    }
    let pe = u32_at(&file, 0x3c)? as usize;
    if u32_at(&file, pe)? != 0x4550 {
        return Err("no PE header".into());
    }
    let machine = u16_at(&file, pe + 4)?;
    let nsections = u16_at(&file, pe + 6)? as usize;
    let opt_size = u16_at(&file, pe + 20)? as usize;
    let opt = pe + 24;
    if machine != 0x14c || u16_at(&file, opt)? != 0x10b {
        return Err(format!(
            "machine {machine:#x}: only 32-bit x86 (PE32) programs are supported"
        ));
    }
    let entry_rva = u32_at(&file, opt + 16)?;
    let base = u32_at(&file, opt + 28)?;
    let size = u32_at(&file, opt + 56)?;
    let ndirs = u32_at(&file, opt + 92)?;
    let dir = |i: u32| -> Result<(u32, u32), String> {
        if i >= ndirs {
            return Ok((0, 0));
        }
        let at = opt + 96 + 8 * i as usize;
        Ok((u32_at(&file, at)?, u32_at(&file, at + 4)?))
    };
    let mut raw = Vec::new();
    let mut sections = Vec::new();
    let table = opt + opt_size;
    for k in 0..nsections {
        let s = table + 40 * k;
        let name = cstr_at(&file, s).map(|n| n.chars().take(8).collect::<String>())?;
        let vsize = u32_at(&file, s + 8)?;
        let va = u32_at(&file, s + 12)?;
        let raw_size = u32_at(&file, s + 16)?;
        let raw_off = u32_at(&file, s + 20)?;
        let flags = u32_at(&file, s + 36)?;
        const CODE: u32 = 0x20;
        const INITIALIZED_DATA: u32 = 0x40;
        // As tc's load_pe: a section's raw data is loaded for code and initialized data.
        let data = (flags & (CODE | INITIALIZED_DATA) != 0 && raw_size != 0).then(|| {
            let lo = (raw_off as usize).min(file.len());
            lo..(lo + raw_size as usize).min(file.len())
        });
        let mapped = runtime::round_to_page(raw_size.max(vsize));
        sections.push((base.wrapping_add(va), mapped, data, name));
        raw.push((va, vsize, raw_off, raw_size));
    }
    let image_end = base as u64 + runtime::round_to_page(size) as u64;
    if base < 0x10000 || image_end > runtime::guest_size() as u64 {
        return Err(format!(
            "image at {base:#x}-{image_end:#x} doesn't fit the guest memory (rebasing isn't supported)"
        ));
    }

    // Imports, as tc reads them (tc/src/exe.rs read_imports).
    let index: std::collections::HashMap<&str, usize> = winapi::BUILTIN_TABLE
        .iter()
        .enumerate()
        .map(|(i, (name, _))| (*name, i))
        .collect();
    let mut iat = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut dlls = Vec::new();
    let mut data_imports = Vec::new();
    let (imp_rva, _) = dir(1)?;
    if imp_rva != 0 {
        let mut d = rva_to_off(&file, &raw, imp_rva)?;
        loop {
            let ilt = u32_at(&file, d)?;
            let name_rva = u32_at(&file, d + 12)?;
            let iat_rva = u32_at(&file, d + 16)?;
            if name_rva == 0 && iat_rva == 0 {
                break;
            }
            let dll = dll_name(&cstr_at(&file, rva_to_off(&file, &raw, name_rva)?)?);
            if !dlls.contains(&dll) {
                dlls.push(dll.clone());
            }
            let lookup = if ilt != 0 { ilt } else { iat_rva };
            let mut e = rva_to_off(&file, &raw, lookup)?;
            let mut slot = base.wrapping_add(iat_rva);
            loop {
                let v = u32_at(&file, e)?;
                if v == 0 {
                    break;
                }
                let func = if v & 0x8000_0000 != 0 {
                    format!("ordinal{}", v & 0xffff)
                } else {
                    cstr_at(&file, rva_to_off(&file, &raw, v)? + 2)?
                };
                let key = format!("{dll}::{func}");
                if winapi::is_data_export(&dll, &func) {
                    data_imports.push(format!("{dll}!{func}"));
                } else if let Some(&i) = index.get(key.as_str()) {
                    iat.push((slot, BUILTIN_BASE + i as u32));
                } else {
                    let name = format!("{dll}!{func}");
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
                    iat.push((slot, STUB_BASE + k as u32));
                }
                e += 4;
                slot = slot.wrapping_add(4);
            }
            d += 20;
        }
    }
    if !data_imports.is_empty() {
        // winapi binds variables only with its x64 feature (data_imports.rs).
        eprintln!(
            "pe-interp: data imports left unbound (their slots are 0): {}",
            data_imports.join(", ")
        );
    }
    let (res_rva, res_size) = dir(2)?;
    let resources = if res_rva != 0 {
        base + res_rva..base + res_rva + res_size
    } else {
        0..0
    };

    let mut builtins: Vec<(u32, ContFn)> = winapi::BUILTIN_TABLE
        .iter()
        .enumerate()
        .map(|(i, &(_, f))| (BUILTIN_BASE + i as u32, f))
        .collect();
    builtins.extend((0..missing.len()).map(|k| (STUB_BASE + k as u32, STUBS[k])));
    builtins.sort_by_key(|(a, _)| *a);

    Ok(Loaded {
        image: Image {
            file,
            base,
            size,
            sections,
            iat,
        },
        entry: base.wrapping_add(entry_rva),
        resources,
        builtins,
        missing,
        dlls,
    })
}

/// ModuleData::init: the image into guest memory, as tc's generated init writes it.
fn init(_regs: &mut Regs, memory: &mut Memory, mappings: &mut Mappings) {
    let Some(img) = IMAGE.get() else {
        return;
    };
    let mut reserve = |desc: &str, addr: u32, size: u32, section: bool| {
        mappings.reserve(Mapping {
            desc: desc.to_string(),
            addr,
            size,
            section,
        });
    };
    reserve("null page", 0, 0x1000, false);
    reserve("exe header", img.base, 0x1000, true);
    let header = &img.file[..img.file.len().min(0x1000)];
    memory.bytes[img.base as usize..][..header.len()].copy_from_slice(header);
    for (addr, size, data, name) in &img.sections {
        reserve(name, *addr, *size, true);
        if let Some(r) = data {
            let bytes = &img.file[r.clone()];
            memory.bytes[*addr as usize..][..bytes.len()].copy_from_slice(bytes);
        }
    }
    for &(slot, addr) in &img.iat {
        memory.write::<u32>(slot, addr);
    }
}

/// program::run's `register`: what GetProcAddress and GetModuleHandle find (see the module
/// comment).
fn register() {
    for (i, (name, _)) in winapi::BUILTIN_TABLE.iter().enumerate() {
        let Some((dll, func)) = name.split_once("::") else {
            continue;
        };
        if winapi::export_kind(name).is_some_and(winapi::stub_kind::is_whole_stub) {
            continue;
        }
        winapi::kernel32::register_export(dll, func, BUILTIN_BASE + i as u32);
    }
    for dll in IMPORTED_DLLS.get().into_iter().flatten() {
        winapi::kernel32::register_module(dll);
    }
}

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: pe-interp <exe>  (the guest's command line: THESEUS_CMDLINE)");
        std::process::exit(2);
    };
    let file = match std::fs::read(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("pe-interp: {path}: {e}");
            std::process::exit(2);
        }
    };
    let loaded = match load(file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("pe-interp: {path}: {e}");
            std::process::exit(2);
        }
    };
    let name: &'static str = Box::leak(
        std::path::Path::new(&path)
            .file_name()
            .map_or("program.exe".into(), |n| n.to_string_lossy().into_owned())
            .into_boxed_str(),
    );
    if std::env::var_os("THESEUS_CMDLINE").is_none() {
        // SAFETY: before any other thread exists.
        unsafe { std::env::set_var("THESEUS_CMDLINE", name) };
    }
    let path: &'static str = Box::leak(format!("C:\\{name}").into_boxed_str());
    let module: &'static ModuleData = Box::leak(Box::new(ModuleData {
        name,
        path,
        base: loaded.image.base,
        size: loaded.image.size,
        entry: loaded.entry,
        is_dll: false,
        exports: &[],
        ordinals: &[],
        imports: &[],
        resources: loaded.resources.clone(),
        blocks: &[],
        funcs: &[],
        init,
    }));
    let builtins: &'static [(u32, ContFn)] = Box::leak(loaded.builtins.into_boxed_slice());
    let _ = MISSING.set(loaded.missing);
    let _ = IMPORTED_DLLS.set(loaded.dlls);
    let _ = IMAGE.set(loaded.image);
    // The interpreter nests a host call per guest call: a deep guest stack needs a deep host
    // one.
    let main = std::thread::Builder::new()
        .name("main".into())
        .stack_size(1 << 30)
        .spawn(move || winapi::program::run(module, &[], builtins, register));
    match main.map(|t| t.join()) {
        Ok(Ok(())) => {}
        Ok(Err(_)) => std::process::exit(101),
        Err(e) => {
            eprintln!("pe-interp: can't start the program's thread: {e}");
            std::process::exit(2);
        }
    }
}
