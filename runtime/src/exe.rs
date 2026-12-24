use crate::{CodeMap, Cont, ContFn, FuncFn, Memory, Regs, mapping::Mappings};

pub struct EXEData {
    pub image_base: u32,
    pub resources: std::ops::Range<u32>,
    /// The builtins it imports and, in block mode, its blocks.
    pub blocks: CodeMap<ContFn>,
    /// Function mode: every translated block address and the function that contains it. Empty
    /// for block-mode output.
    pub funcs: CodeMap<FuncFn>,
    pub init: fn(&mut Regs, &mut Memory, &mut Mappings),
    pub entry_point: Cont,
}

/// One translated PE module of a multi-module program (tc --layout): its image, entry point,
/// exports and translated code. A program is an exe plus the DLLs it loads; see
/// winapi::program.
pub struct ModuleData {
    /// File name, e.g. "Core.dll".
    pub name: &'static str,
    /// Its full Windows path, as GetModuleFileName reports it, e.g. "C:\\System\\Core.dll".
    pub path: &'static str,
    /// Where the image lives in guest memory (the layout's base, after rebasing).
    pub base: u32,
    pub size: u32,
    /// Exe entry point or DllMain; 0 if none.
    pub entry: u32,
    pub is_dll: bool,
    /// Exported names and addresses.
    pub exports: &'static [(&'static str, u32)],
    /// Export ordinals and addresses.
    pub ordinals: &'static [(u32, u32)],
    /// Names of the program's modules this one imports from (loaded, and their DllMain run,
    /// before this module's).
    pub imports: &'static [&'static str],
    pub resources: std::ops::Range<u32>,
    /// Every translated block address and the function that contains it, all inside the image.
    /// (The builtins the modules import are the program's: winapi program.rs `run`.)
    pub funcs: CodeMap<FuncFn>,
    /// Writes the image into guest memory and reserves its mappings.
    pub init: fn(&mut Regs, &mut Memory, &mut Mappings),
}

/// A module's imports of variables (msvcrt's `_acmdln`, ...): IAT slot, DLL, name. The
/// module's init registers them (generated code; module crates depend only on runtime), and
/// winapi's loader points each slot at the variable once the process exists.
#[cfg(feature = "x64")]
static DATA_IMPORTS: std::sync::Mutex<Vec<(u32, &'static str, &'static str)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(feature = "x64")]
pub fn register_data_import(iat: u32, dll: &'static str, name: &'static str) {
    DATA_IMPORTS.lock().unwrap().push((iat, dll, name));
}

/// The data imports registered since the last call.
#[cfg(feature = "x64")]
pub fn take_data_imports() -> Vec<(u32, &'static str, &'static str)> {
    std::mem::take(&mut *DATA_IMPORTS.lock().unwrap())
}

/// Set by `no_sse`.
pub(crate) static NO_SSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A module's init (generated, tc gen_init): the program was translated without tc --sse, so
/// cpuid shows it a processor without SSE. The x64 feature alone doesn't say: a program that
/// imports variables (DATA_IMPORTS) has it too.
pub fn no_sse() {
    NO_SSE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the processor shown to the compiled code has SSE.
#[cfg(feature = "interp")]
pub(crate) fn has_sse() -> bool {
    cfg!(feature = "x64") && !NO_SSE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Modules whose image isn't in the program's binary (on the web, build-wasm.sh `split_image`:
/// a DLL the program loads only sometimes, whose image would weigh on every download): their
/// init reserves the mappings but copies nothing, and registers here which sections the image
/// has, as (address, length) in file order. winapi's loader places the image (the sections'
/// bytes, one after the other, from a file of their own) when the program loads the module,
/// before its DllMain (winapi program.rs). Keyed by the image base.
static SPLIT_IMAGES: std::sync::Mutex<Vec<(u32, &'static [(u32, u32)])>> =
    std::sync::Mutex::new(Vec::new());

/// A module's init (generated, tc gen_init): its image is placed later (see SPLIT_IMAGES).
pub fn split_image(base: u32, sections: &'static [(u32, u32)]) {
    let mut images = SPLIT_IMAGES.lock().unwrap_or_else(|e| e.into_inner());
    images.retain(|&(b, _)| b != base);
    images.push((base, sections));
}

/// Whether the module at `base` still waits for its image (split_image, not placed yet).
pub fn split_image_pending(base: u32) -> bool {
    SPLIT_IMAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|&(b, _)| b == base)
}

/// The sections of the module at `base` whose image waits to be placed, if any.
pub fn split_image_sections(base: u32) -> Option<&'static [(u32, u32)]> {
    SPLIT_IMAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|&&(b, _)| b == base)
        .map(|&(_, s)| s)
}

/// Place the image of the module at `base` from `bytes` (its sections, one after the other):
/// Err (nothing written) if their lengths don't add up to the file's, or a section lies outside
/// guest memory. Once placed, the module no longer waits (split_image_pending is false).
pub fn place_split_image(memory: &mut Memory, base: u32, bytes: &[u8]) -> Result<(), String> {
    let Some(sections) = split_image_sections(base) else {
        return Err(format!("no split image registered at {base:#x}"));
    };
    let total: u64 = sections.iter().map(|&(_, len)| len as u64).sum();
    if total != bytes.len() as u64 {
        return Err(format!(
            "image at {base:#x}: {} bytes, its sections add up to {total}",
            bytes.len()
        ));
    }
    let size = memory.bytes.len() as u64;
    if let Some(&(addr, len)) = sections
        .iter()
        .find(|&&(addr, len)| addr as u64 + len as u64 > size)
    {
        return Err(format!(
            "image at {base:#x}: section {addr:#x}+{len:#x} outside guest memory"
        ));
    }
    let mut at = 0usize;
    for &(addr, len) in sections {
        let len = len as usize;
        memory.bytes[addr as usize..][..len].copy_from_slice(&bytes[at..at + len]);
        at += len;
    }
    SPLIT_IMAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|&(b, _)| b != base);
    Ok(())
}

#[cfg(test)]
mod split_image_tests {
    use super::*;

    static SECTIONS: [(u32, u32); 2] = [(0x10000, 4), (0x11000, 2)];

    #[test]
    fn placed_once_and_checked() {
        let mut memory = Memory::leak_new(0x20000);
        split_image(0x10000, &SECTIONS);
        assert!(split_image_pending(0x10000));
        // Wrong length: refused, nothing written, still pending.
        assert!(place_split_image(&mut memory, 0x10000, &[1, 2, 3]).is_err());
        assert_eq!(memory.bytes[0x10000], 0);
        assert!(split_image_pending(0x10000));
        place_split_image(&mut memory, 0x10000, &[1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(&memory.bytes[0x10000..0x10004], &[1, 2, 3, 4]);
        assert_eq!(&memory.bytes[0x11000..0x11002], &[5, 6]);
        assert!(!split_image_pending(0x10000));
        // Placed: a second placement has nothing to place (it can't clobber .data).
        assert!(place_split_image(&mut memory, 0x10000, &[9, 9, 9, 9, 9, 9]).is_err());
        assert_eq!(memory.bytes[0x10000], 1);
    }

    #[test]
    fn outside_memory_refused() {
        static FAR: [(u32, u32); 1] = [(0x30000, 4)];
        let mut memory = Memory::leak_new(0x20000);
        split_image(0x30000, &FAR);
        assert!(place_split_image(&mut memory, 0x30000, &[1, 2, 3, 4]).is_err());
        assert!(split_image_pending(0x30000));
    }
}
