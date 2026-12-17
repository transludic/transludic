//! DLL files the program loads that are neither translated nor builtin (issue 1570): a data-only
//! PE image found on disk at run time (no entry point, no imports, no relocations needed), as
//! Wine's module.c and loader.c tests write and load. The image is mapped section by section
//! into fresh guest memory (at its ImageBase when free); LoadLibrary of it again, by any name
//! that finds the same file, counts a reference, and FreeLibrary unmaps it at the last one.
//! An image with code to run (an entry point or imports) or that would need relocating is
//! refused with a faked! line: those need the translator.
// Wine: dlls/ntdll/loader.c load_dll / load_native_dll (find the file, map it, refcount),
// dlls/ntdll/unix/virtual.c virtual_map_image (headers + sections into the view, zero-filled)
// provenance: wine-informed dlls/ntdll/loader.c load_dll (search and refcount shape only)

use std::sync::Mutex;

/// A loaded image: its Windows full path, base and page-rounded size, and LoadLibrary count.
struct Image {
    path: String,
    /// The host file it was read from: another name for the same file finds it.
    host: std::path::PathBuf,
    base: u32,
    refs: u32,
    /// GetModuleHandleEx(GET_MODULE_HANDLE_EX_FLAG_PIN): never unmapped.
    pinned: bool,
}

static IMAGES: Mutex<Vec<Image>> = Mutex::new(Vec::new());

fn images() -> std::sync::MutexGuard<'static, Vec<Image>> {
    IMAGES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// DLL files refused (code to run, or not an image): their full paths, the error, and
/// host::fs::generation() then. A file created, deleted or renamed since is read again (Wine's
/// loader test deletes and rewrites the same name; review of k32-fixes7 071dd0f0).
static REFUSED: Mutex<Vec<(String, u32, u64)>> = Mutex::new(Vec::new());

/// How many refusals are remembered for `full` (tests: a retry adds none).
#[cfg(test)]
pub(super) fn refusals_of(full_suffix: &str) -> usize {
    refused()
        .iter()
        .filter(|(p, _, _)| p.to_ascii_lowercase().ends_with(full_suffix))
        .count()
}

fn refused() -> std::sync::MutexGuard<'static, Vec<(String, u32, u64)>> {
    REFUSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const ERROR_MOD_NOT_FOUND: u32 = 126;
const ERROR_BAD_EXE_FORMAT: u32 = 193;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;

fn desc(path: &str) -> String {
    format!("image {path}")
}

/// `name` with Windows' default extension: ".dll" when its last component has none (a trailing
/// '.' means "no extension" and is dropped).
// Wine: dlls/ntdll/loader.c get_dll_load_path / find_dll_file (default ".dll")
fn with_default_ext(name: &str) -> String {
    let last = name.rsplit(['\\', '/']).next().unwrap_or(name);
    if let Some(stem) = name.strip_suffix('.')
        && !last.trim_end_matches('.').contains('.')
    {
        return stem.to_string();
    }
    if last.contains('.') {
        name.to_string()
    } else {
        format!("{name}.dll")
    }
}

/// The candidate full paths for `name`: a name with a directory part is relative to the current
/// directory; a bare name is looked for in the executable's directory, then the current one.
fn candidates(name: &str) -> Vec<String> {
    let name = with_default_ext(name);
    if name.contains(['\\', '/']) || super::drive_letter(&name).is_some() {
        return vec![super::extra::full_path(&name)];
    }
    let mut out = Vec::new();
    if let Some(exe) = super::dll::module_path(0)
        && let Some((dir, _)) = exe.rsplit_once('\\')
    {
        out.push(format!("{dir}\\{name}"));
    }
    out.push(super::extra::full_path(&name));
    out
}

/// Whether LoadLibraryEx(name, LOAD_LIBRARY_AS_DATAFILE...) must fail with ERROR_FILE_NOT_FOUND:
/// a name with a directory part naming a file that isn't there. Trailing spaces go first
/// (LoadLibraryExW). Windows looks a path up as a loaded module by its full name first
/// (LdrGetDllHandleEx: a loaded kernel32 is C:\windows\system32\kernel32.dll, not
/// <cwd>\kernel32.dll): an image loaded from a file, the program's translated modules and the
/// exe GetModuleFileName names have no host files here, but are there. Then SearchPathW finds no
/// file. Our builtins have no files either: a path in the Windows directory, its SYSTEM, System32
/// or SysWOW64 keeps naming the builtin, as in a Wine prefix whose system32 holds builtin stubs
/// (module.c 434-440).
// Wine: dlls/kernelbase/loader.c LoadLibraryExW, load_library, load_library_as_datafile
pub(super) fn datafile_missing(name: &str) -> bool {
    let name = with_default_ext(strip_long_prefix(super::dll::trim_trailing_spaces(name)));
    if !(name.contains(['\\', '/']) || super::drive_letter(&name).is_some()) {
        return false;
    }
    let full = super::extra::full_path(&name);
    let dir = full.rsplit_once('\\').map_or("", |(d, _)| d);
    let windows = super::wide::WINDOWS_DIR;
    let system_dirs = [
        windows.to_string(),
        super::wide::SYSTEM_DIR.to_string(),
        format!("{windows}\\System32"),
        format!("{windows}\\SysWOW64"),
    ];
    if system_dirs.iter().any(|d| dir.eq_ignore_ascii_case(d)) {
        return false;
    }
    if module_handle(&full).is_some() || is_program_module(&full) {
        return false;
    }
    !host::fs::exists(&super::resolve_path(&full))
}

/// `name` without a \\?\ (Win32 long path) or \??\ (NT) prefix before a drive letter: the
/// same file (issue 1665). A \\?\UNC\ path keeps its prefix.
// Wine: dlls/ntdll/path.c RtlDosPathNameToNtPathName_U (\\?\ becomes \??\, which names
// the DOS path after it)
fn strip_long_prefix(name: &str) -> &str {
    for prefix in ["\\\\?\\", "\\??\\"] {
        if let Some(rest) = name.strip_prefix(prefix)
            && super::drive_letter(rest).is_some()
        {
            return rest;
        }
    }
    name
}

/// Whether `full` is the path of one of the program's translated modules or of the exe
/// (GetModuleFileName(NULL)).
fn is_program_module(full: &str) -> bool {
    crate::program::bases()
        .into_iter()
        .filter_map(crate::program::find_by_base)
        .any(|m| m.path.eq_ignore_ascii_case(full))
        || super::dll::module_path(0).is_some_and(|p| p.eq_ignore_ascii_case(full))
}

/// A loaded image whose path is `full` (case-insensitively) or that was read from the same host
/// file.
fn find_path(images: &[Image], full: &str) -> Option<usize> {
    if images.is_empty() {
        return None;
    }
    let host = super::resolve_path(full);
    images
        .iter()
        .position(|i| i.path.eq_ignore_ascii_case(full) || i.host == host)
}

/// GetModuleHandle of `name`: an image loaded from a file, by its full path or, for a bare
/// name, by its file name.
pub(super) fn module_handle(name: &str) -> Option<u32> {
    if images().is_empty() {
        return None;
    }
    let name = with_default_ext(name);
    let images = images();
    if name.contains(['\\', '/']) || super::drive_letter(&name).is_some() {
        let full = super::extra::full_path(&name);
        return find_path(&images, &full)
            .and_then(|i| images.get(i))
            .map(|i| i.base);
    }
    images
        .iter()
        .find(|i| {
            i.path
                .rsplit('\\')
                .next()
                .is_some_and(|f| f.eq_ignore_ascii_case(&name))
        })
        .map(|i| i.base)
}

/// The bases of the images loaded from files, in load order (toolhelp's module list).
pub(super) fn bases() -> Vec<u32> {
    images().iter().map(|i| i.base).collect()
}

/// The Windows path of the image loaded at `base`.
pub(super) fn path_of(base: u32) -> Option<String> {
    images()
        .iter()
        .find(|i| i.base == base)
        .map(|i| i.path.clone())
}

/// GetModuleHandleEx of an image loaded from a file: one reference more (LdrAddRefDll), or
/// with `pin` loaded for good (LDR_ADDREF_DLL_PIN). False when `base` isn't one.
// Wine: dlls/ntdll/loader.c LdrAddRefDll
pub(super) fn add_ref(base: u32, pin: bool) -> bool {
    let mut images = images();
    let Some(img) = images.iter_mut().find(|i| i.base == base) else {
        return false;
    };
    if pin {
        img.pinned = true;
    } else {
        img.refs = img.refs.saturating_add(1);
    }
    true
}

/// FreeLibrary of an image loaded from a file: Some(true) when `base` is one (unmapped at its
/// last reference), None when it isn't.
pub(super) fn free(mem: &mut runtime::Memory, base: u32) -> Option<bool> {
    let mut images = images();
    let i = images.iter().position(|i| i.base == base)?;
    let img = images.get_mut(i)?;
    img.refs = img.refs.saturating_sub(1);
    if img.refs == 0 && !img.pinned {
        let img = images.remove(i);
        drop(images);
        {
            // Off PEB->LdrData's lists (Windows: LdrUnloadDll).
            let state = super::lock();
            super::ldr::remove(mem, &state.process_heap, state.ldr_data, img.base);
        }
        super::state::mappings().remove(img.base, &desc(&img.path));
    }
    Some(true)
}

/// LoadLibrary of a DLL file on disk: Some(handle) when the file was found (0 and the last
/// error when it can't be loaded), None when no candidate file exists. `dont_resolve`:
/// LoadLibraryEx's DONT_RESOLVE_DLL_REFERENCES, which maps an image with code too, running
/// none of it and resolving no imports (kernel32 tests loader.c 2437-2456).
pub(super) fn load(ctx: &mut runtime::Context, name: &str, dont_resolve: bool) -> Option<u32> {
    for full in candidates(name) {
        {
            let mut images = images();
            if let Some(img) = find_path(&images, &full).and_then(|i| images.get_mut(i)) {
                img.refs = img.refs.saturating_add(1);
                return Some(img.base);
            }
        }
        // A file refused before is refused again without reading it (programs retry a DLL
        // every frame).
        let generation = host::fs::generation();
        {
            let mut refused = refused();
            refused.retain(|&(_, _, g)| g == generation);
            // (A file refused for its code, ERROR_MOD_NOT_FOUND, may still load without
            // resolving; any other refusal stands.)
            if let Some(&(_, err, _)) = refused
                .iter()
                .filter(|&&(_, err, _)| !(dont_resolve && err == ERROR_MOD_NOT_FOUND))
                .find(|(p, _, _)| p.eq_ignore_ascii_case(&full))
            {
                super::set_last_error(err);
                return Some(0);
            }
        }
        let Ok(data) = host::fs::read(super::resolve_path(&full)) else {
            continue;
        };
        return Some(match map(ctx, &full, &data, dont_resolve) {
            Ok(base) => base,
            Err(err) => {
                let mut refused = refused();
                let known = refused
                    .iter()
                    .any(|(p, e, _)| *e == err && p.eq_ignore_ascii_case(&full));
                if err != ERROR_NOT_ENOUGH_MEMORY && !known {
                    refused.push((full.clone(), err, generation));
                }
                super::set_last_error(err);
                0
            }
        });
    }
    None
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The parts of a 32-bit PE image the mapping needs.
struct Headers {
    image_base: u32,
    size_of_image: u32,
    size_of_headers: u32,
    entry: u32,
    imports: u32,
    relocs: u32,
    /// The resource directory's RVA and size (0 without one).
    resources: (u32, u32),
    /// (VirtualAddress, VirtualSize, PointerToRawData, SizeOfRawData)
    sections: Vec<(u32, u32, u32, u32)>,
}

/// A 32-bit PE image's preferred base (OptionalHeader.ImageBase), if `d` is one.
pub(super) fn image_base_of(d: &[u8]) -> Option<u32> {
    parse(d).map(|h| h.image_base)
}

fn parse(d: &[u8]) -> Option<Headers> {
    if d.get(..2)? != b"MZ" {
        return None;
    }
    // Offsets come from the guest's file: every sum is checked (a bad one is not an image).
    let nt = u32_at(d, 0x3c)? as usize;
    if d.get(nt..nt.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let fh = nt.checked_add(4)?;
    let nsec = u16_at(d, fh.checked_add(2)?)? as usize;
    let opt_size = u16_at(d, fh.checked_add(16)?)? as usize;
    let oh = fh.checked_add(20)?;
    let oh_at = |off: usize| -> Option<u32> { u32_at(d, oh.checked_add(off)?) };
    if u16_at(d, oh)? != 0x10b {
        return None; // not PE32
    }
    let ndirs = oh_at(92)?;
    let dir = |i: u32| -> Option<u32> {
        if i >= ndirs {
            return Some(0);
        }
        // A directory's RVA and size; either nonzero means it's there.
        let at = (i as usize).checked_mul(8)?.checked_add(96)?;
        Some(oh_at(at)? | oh_at(at.checked_add(4)?)?)
    };
    let table = oh.checked_add(opt_size)?;
    let sections = (0..nsec.min(96))
        .map(|i| {
            let h = i.checked_mul(40)?.checked_add(table)?;
            let at = |off: usize| -> Option<u32> { u32_at(d, h.checked_add(off)?) };
            Some((at(12)?, at(8)?, at(20)?, at(16)?))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Headers {
        image_base: oh_at(28)?,
        size_of_image: oh_at(56)?,
        size_of_headers: oh_at(60)?,
        entry: oh_at(16)?,
        imports: dir(1)?,
        relocs: dir(5)?,
        resources: if ndirs > 2 {
            (oh_at(112)?, oh_at(116)?)
        } else {
            (0, 0)
        },
        sections,
    })
}

/// Whether the DLL file `name` has the resource `typ`/`id`, read from the file as data
/// (LoadLibraryEx's LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE): nothing is mapped
/// or loaded and none of its code runs, whatever code it has. None when no candidate file
/// exists; Some(Err(ERROR_BAD_EXE_FORMAT)) for a file that isn't a PE32 image.
// Wine: dlls/kernelbase/loader.c load_library_as_datafile (a SEC_IMAGE view, no loader)
pub(super) fn file_has_resource(
    name: &str,
    typ: exe::ResourceName,
    id: exe::ResourceName,
) -> Option<Result<bool, u32>> {
    let name = strip_long_prefix(super::dll::trim_trailing_spaces(name));
    for full in candidates(name) {
        let Ok(data) = host::fs::read(super::resolve_path(&full)) else {
            continue;
        };
        let Some(h) = parse(&data) else {
            return Some(Err(ERROR_BAD_EXE_FORMAT));
        };
        let (rva, size) = h.resources;
        if rva == 0 || size == 0 {
            return Some(Ok(false));
        }
        // The resource directory's bytes in the file: through the section holding its RVA.
        let dir = h.sections.iter().find_map(|&(va, vsize, raw, raw_size)| {
            let off = rva.checked_sub(va)?;
            if off >= vsize.max(raw_size) || off >= raw_size {
                return None;
            }
            let start = raw.checked_add(off)? as usize;
            let end = raw.checked_add(raw_size)? as usize;
            data.get(start..end.min(data.len()))
        });
        return Some(Ok(
            dir.is_some_and(|dir| exe::find_resource(dir, typ, id).is_some())
        ));
    }
    None
}

/// Map the image file `data` (at Windows path `full`): its base, or the error to set.
fn map(
    ctx: &mut runtime::Context,
    full: &str,
    data: &[u8],
    dont_resolve: bool,
) -> Result<u32, u32> {
    let Some(h) = parse(data) else {
        return Err(ERROR_BAD_EXE_FORMAT);
    };
    if !dont_resolve && (h.entry != 0 || h.imports != 0) {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "LoadLibrary of a DLL file with code (an entry point or imports) found at run time: refused (ERROR_MOD_NOT_FOUND); only data-only images load"
        );
        log::warn!("LoadLibrary({full}): a DLL file with code isn't translated; refused");
        return Err(ERROR_MOD_NOT_FOUND);
    }
    if h.size_of_image > 0xffff_f000 {
        return Err(ERROR_BAD_EXE_FORMAT);
    }
    let size = runtime::round_to_page(h.size_of_image.max(1));
    let d = desc(full);
    let base = {
        let mut m = super::state::mappings();
        if h.image_base & 0xffff == 0 && m.reserve_at(d.clone(), h.image_base, size) {
            h.image_base
        } else if h.relocs != 0 {
            drop(m);
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "LoadLibrary of a DLL file whose ImageBase is taken and that has relocations: refused (relocation isn't done)"
            );
            log::warn!(
                "LoadLibrary({full}): ImageBase {:#x} taken; relocating isn't done",
                h.image_base
            );
            return Err(ERROR_NOT_ENOUGH_MEMORY);
        } else if m.has_room(size) {
            m.alloc(d.clone(), size)
        } else {
            return Err(ERROR_NOT_ENOUGH_MEMORY);
        }
    };
    let Some(view) = crate::guest::bytes_mut(&mut ctx.memory, base, size as usize) else {
        super::state::mappings().remove(base, &d);
        return Err(ERROR_NOT_ENOUGH_MEMORY);
    };
    view.fill(0);
    let mut copy = |to: u32, from: u32, len: u32| {
        let (to, from) = (to as usize, from as usize);
        let len = (len as usize)
            .min(view.len().saturating_sub(to))
            .min(data.len().saturating_sub(from));
        // (len fits both by the min above; checked all the same.)
        let (Some(to_end), Some(from_end)) = (to.checked_add(len), from.checked_add(len)) else {
            return;
        };
        if let (Some(dst), Some(src)) = (view.get_mut(to..to_end), data.get(from..from_end)) {
            for (d, s) in dst.iter_mut().zip(src) {
                *d = *s;
            }
        }
    };
    copy(0, 0, h.size_of_headers);
    for &(va, vsize, raw, raw_size) in &h.sections {
        let len = if vsize == 0 {
            raw_size
        } else {
            raw_size.min(vsize)
        };
        copy(va, raw, len);
    }
    images().push(Image {
        path: full.to_string(),
        host: super::resolve_path(full),
        base,
        refs: 1,
        pinned: false,
    });
    {
        // On PEB->LdrData's lists (ldr.rs), TlsIndex 0: no TLS is set up.
        let state = super::lock();
        let module = super::ldr::Module {
            base,
            size,
            entry_point: if h.entry == 0 {
                0
            } else {
                base.wrapping_add(h.entry)
            },
            path: full,
            dll: true,
        };
        super::ldr::add(
            &mut ctx.memory,
            &state.process_heap,
            state.ldr_data,
            &module,
        );
    }
    log::info!("LoadLibrary({full}): data-only image at {base:#x} ({size:#x} bytes)");
    Ok(base)
}
