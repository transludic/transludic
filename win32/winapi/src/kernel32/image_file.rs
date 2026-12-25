//! DLL files the program loads that are neither translated nor builtin (issue 1570): a PE image
//! found on disk at run time with no code to run, as Wine's module.c and loader.c tests write
//! and load. The image is laid out section by section (at its ImageBase when free, else
//! elsewhere with its base relocations applied), its imports bound to builtin DLLs' exports and
//! its TLS given a slot (loader.c test_import_resolution); LoadLibrary of it again, by any name
//! that finds the same file, counts a reference, and FreeLibrary unmaps it at the last one.
//! An image with code to run (an entry point, imports beside executable sections, TLS
//! callbacks) is refused with a faked! line: those need the translator.
// Wine: dlls/ntdll/loader.c load_dll / load_native_dll (find the file, map it, refcount),
// import_dll, alloc_tls_slot; dlls/ntdll/unix/virtual.c virtual_map_image (headers + sections
// into the view, zero-filled; relocation when the base is taken)
// provenance: wine-informed dlls/ntdll/loader.c load_dll, import_dll, alloc_tls_slot (shape only)

use std::sync::Mutex;

/// A loaded image: its Windows full path, base and page-rounded size, and LoadLibrary count.
struct Image {
    path: String,
    /// The host file it was read from: another name for the same file finds it.
    host: std::path::PathBuf,
    base: u32,
    refs: u32,
    /// Its TLS slot (kernel32 State::alloc_tls_slot), freed with it.
    tls_slot: Option<u32>,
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
/// The flag: the refusal came from resolving (the code check, imports, TLS), which a
/// DONT_RESOLVE_DLL_REFERENCES load skips, so it doesn't refuse one (review of k32sfp-fixes
/// d01925d5).
static REFUSED: Mutex<Vec<Refusal>> = Mutex::new(Vec::new());

/// A remembered refusal: (path, error, generation, from resolving).
type Refusal = (String, u32, u64, bool);

/// How many refusals are remembered for `full` (tests: a retry adds none).
#[cfg(test)]
pub(super) fn refusals_of(full_suffix: &str) -> usize {
    refused()
        .iter()
        .filter(|(p, _, _, _)| p.to_ascii_lowercase().ends_with(full_suffix))
        .count()
}

fn refused() -> std::sync::MutexGuard<'static, Vec<Refusal>> {
    REFUSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const ERROR_MOD_NOT_FOUND: u32 = 126;
const ERROR_BAD_EXE_FORMAT: u32 = 193;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_PROC_NOT_FOUND: u32 = 127;
const IMAGE_SCN_CNT_CODE: u32 = 0x20;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;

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

/// Pre-load error for LOAD_LIBRARY_AS_DATAFILE: ERROR_FILE_NOT_FOUND for a missing explicit
/// path, ERROR_SHARING_VIOLATION if locked, ERROR_FILE_INVALID for an empty file on disk
/// (Wine: kernel32 tests module.c 405, 425, 466).
pub(super) fn datafile_error(name: &str) -> Option<u32> {
    if datafile_missing(name) {
        return Some(2); // ERROR_FILE_NOT_FOUND
    }
    let trimmed = strip_long_prefix(super::dll::trim_trailing_spaces(name));
    for full in candidates(trimmed) {
        let real = super::resolve_path(&full);
        if host::fs::exists(&real) {
            if super::share::conflicts(&super::share::key_of(&real), 0x8000_0000, 5) {
                return Some(32); // ERROR_SHARING_VIOLATION
            }
            if host::fs::read(&real).is_ok_and(|d| d.is_empty()) {
                return Some(1006); // ERROR_FILE_INVALID
            }
            break;
        }
    }
    None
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

/// A loaded image whose path is `full` (case-insensitively), that was read from the same host
/// path, or whose file `full` names by another name (a hard link: one file, so one module,
/// which keeps the path it was first loaded by; kernel32 tests loader.c 1536-1552). Both names
/// are looked at as they are now: a file deleted since it was loaded matches nothing (Windows
/// keeps a mapped image's file from being deleted; here it was read whole).
// Wine: dlls/ntdll/loader.c find_dll_file (after the name lookups, the file's id),
// find_fileid_module
fn find_path(images: &[Image], full: &str) -> Option<usize> {
    if images.is_empty() {
        return None;
    }
    let host = super::resolve_path(full);
    images.iter().position(|i| {
        i.path.eq_ignore_ascii_case(full) || i.host == host || host::fs::same_file(&i.host, &host)
    })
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
            // Off PEB->LdrData's lists (Windows: LdrUnloadDll), its TLS slot free.
            let mut state = super::lock();
            if let Some(slot) = img.tls_slot {
                state.free_tls_slot(slot);
            }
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
            refused.retain(|&(_, _, g, _)| g == generation);
            // (A file refused while resolving, for its code, imports or TLS, may still load
            // without resolving; any other refusal stands.)
            if let Some(&(_, err, _, _)) = refused
                .iter()
                .filter(|&&(_, _, _, resolving)| !(dont_resolve && resolving))
                .find(|(p, _, _, _)| p.eq_ignore_ascii_case(&full))
            {
                super::set_last_error(err);
                return Some(0);
            }
        }
        let real = super::resolve_path(&full);
        if host::fs::exists(&real)
            && super::share::conflicts(&super::share::key_of(&real), 0x8000_0000, 5)
        {
            super::set_last_error(32); // ERROR_SHARING_VIOLATION
            return Some(0);
        }
        let Ok(data) = host::fs::read(&real) else {
            continue;
        };
        return Some(match map(ctx, &full, &data, dont_resolve) {
            Ok(base) => base,
            Err((err, resolving)) => {
                let mut refused = refused();
                let known = refused.iter().any(|(p, e, _, r)| {
                    *e == err && *r == resolving && p.eq_ignore_ascii_case(&full)
                });
                if err != ERROR_NOT_ENOUGH_MEMORY && !known {
                    refused.push((full.clone(), err, generation, resolving));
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
    /// The import, base relocation and TLS directories' RVA and size ((0, 0) without one).
    import_dir: (u32, u32),
    reloc_dir: (u32, u32),
    tls_dir: (u32, u32),
    /// A section holds code (IMAGE_SCN_CNT_CODE or IMAGE_SCN_MEM_EXECUTE).
    code: bool,
    /// Its imports are resolved by a load: IMAGE_FILE_DLL or IMAGE_SUBSYSTEM_NATIVE.
    resolvable: bool,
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
    let rva_size = |i: u32| -> Option<(u32, u32)> {
        if i >= ndirs {
            return Some((0, 0));
        }
        let at = (i as usize).checked_mul(8)?.checked_add(96)?;
        Some((oh_at(at)?, oh_at(at.checked_add(4)?)?))
    };
    let table = oh.checked_add(opt_size)?;
    let mut code = false;
    for i in 0..nsec.min(96) {
        let at = i.checked_mul(40)?.checked_add(table)?.checked_add(36)?;
        code |= u32_at(d, at)? & (IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE) != 0;
    }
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
        import_dir: rva_size(1)?,
        reloc_dir: rva_size(5)?,
        tls_dir: rva_size(9)?,
        code,
        resolvable: u16_at(d, fh.checked_add(18)?)? & 0x2000 != 0
            || u16_at(d, oh.checked_add(68)?)? == 1,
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

/// Map the image file `data` (at Windows path `full`): its base, or the error to set. The image
/// is laid out in a host buffer (headers, sections, relocations, bound imports), then copied
/// into its guest view, so a refusal part way leaves nothing behind but the released range.
fn map(
    ctx: &mut runtime::Context,
    full: &str,
    data: &[u8],
    dont_resolve: bool,
) -> Result<u32, (u32, bool)> {
    // Errors: (the Win32 error, whether it came from resolving: see REFUSED).
    let resolving = |err: u32| (err, true);
    let Some(h) = parse(data) else {
        return Err((ERROR_BAD_EXE_FORMAT, false));
    };
    // Wine: dlls/ntdll/loader.c build_module (imports fixed up only for an IMAGE_FILE_DLL or
    // native-subsystem image; kernel32 tests loader.c 2462-2470: an exe image loads unbound, and
    // none of its code runs)
    let dont_resolve = dont_resolve || !h.resolvable;
    // Only translated DLLs run code: an image with an entry point, or with imports and code,
    // is refused. Imports with no code (Wine's loader.c test_import_resolution writes one) are
    // bound below; nothing calls them.
    if !dont_resolve && (h.entry != 0 || (h.imports != 0 && h.code)) {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "LoadLibrary of a DLL file with code (an entry point or imports) found at run time: refused (ERROR_MOD_NOT_FOUND); only data-only images load"
        );
        log::warn!("LoadLibrary({full}): a DLL file with code isn't translated; refused");
        return Err(resolving(ERROR_MOD_NOT_FOUND));
    }
    if h.size_of_image > 0xffff_f000 {
        return Err((ERROR_BAD_EXE_FORMAT, false));
    }
    let size = runtime::round_to_page(h.size_of_image.max(1));
    let d = desc(full);
    let base = {
        let mut m = super::state::mappings();
        if h.image_base & 0xffff == 0 && m.reserve_at(d.clone(), h.image_base, size) {
            h.image_base
        } else if m.has_room(size) {
            // Elsewhere: relocated below when the image has relocations (without any, its
            // absolute addresses stay as they are, as before).
            m.alloc(d.clone(), size)
        } else {
            return Err((ERROR_NOT_ENOUGH_MEMORY, false));
        }
    };
    let release = |err: u32| {
        super::state::mappings().remove(base, &d);
        err
    };
    let Some(mut img) = lay_out(data, &h, size) else {
        return Err((release(ERROR_NOT_ENOUGH_MEMORY), false));
    };
    if base != h.image_base {
        relocate(&mut img, h.reloc_dir, base.wrapping_sub(h.image_base))
            .map_err(|e| (release(e), false))?;
        // The mapped headers' ImageBase is where it was mapped.
        // Wine: dlls/ntdll/unix/virtual.c map_image_into_view ("relocate to dynamic base")
        let at = u32_at(&img, 0x3c)
            .and_then(|nt| (nt as usize).checked_add(24 + 28))
            .filter(|&at| at.checked_add(4).is_some_and(|end| end <= img.len()));
        if let Some(at) = at {
            put32(&mut img, at, base);
        }
    }
    let tls = if dont_resolve {
        None
    } else {
        tls_template(&img, h.tls_dir, base).map_err(|e| {
            if e == ERROR_BAD_EXE_FORMAT {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "LoadLibrary of a DLL file whose TLS directory points outside the image (data range, AddressOfIndex or callback list): refused (ERROR_BAD_EXE_FORMAT); Windows doesn't check these addresses against the image and uses them as they are"
                );
                log::warn!("LoadLibrary({full}): TLS directory outside the image; refused");
            }
            resolving(release(e))
        })?
    };
    if !crate::guest::write_bytes(&mut ctx.memory, base, &img) {
        return Err((release(ERROR_NOT_ENOUGH_MEMORY), false));
    }
    if !dont_resolve {
        bind_imports(ctx, &img, h.import_dir, base).map_err(|e| {
            if e == ERROR_BAD_EXE_FORMAT {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "LoadLibrary of a DLL file whose import tables point outside the image (IAT slot, DLL or import name) or are cut short: refused (ERROR_BAD_EXE_FORMAT); Windows uses the addresses as they are"
                );
                log::warn!("LoadLibrary({full}): import table outside the image; refused");
            }
            resolving(release(e))
        })?;
    }
    // The DLL's TLS slot (Windows: LdrpHandleTlsData; Wine: alloc_tls_slot): its index in the
    // DWORD at AddressOfIndex, the module's LdrData TlsIndex -1.
    let mut tls_slot = None;
    if let Some((t, index_at)) = tls {
        if ctx.cpu.long_mode() {
            return Err(resolving(release(ERROR_BAD_EXE_FORMAT)));
        }
        let Some(slot) = super::lock().alloc_tls_slot(ctx, t) else {
            return Err(resolving(release(ERROR_NOT_ENOUGH_MEMORY)));
        };
        if !crate::guest::write_bytes(&mut ctx.memory, index_at, &slot.to_le_bytes()) {
            log::error!("LoadLibrary({full}): AddressOfIndex {index_at:#x} isn't guest memory");
        }
        tls_slot = Some(slot);
    }
    images().push(Image {
        path: full.to_string(),
        host: super::resolve_path(full),
        base,
        refs: 1,
        tls_slot,
        pinned: false,
    });
    {
        // On PEB->LdrData's lists (ldr.rs); TlsIndex -1 with a TLS slot, else 0.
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
        let entry = super::ldr::add(
            &mut ctx.memory,
            &state.process_heap,
            state.ldr_data,
            &module,
        );
        if let (Some(e), Some(_)) = (entry, tls_slot) {
            ctx.memory
                .write::<u16>(e.wrapping_add(super::ldr::TLS_INDEX), 0xffff);
        }
    }
    log::info!("LoadLibrary({full}): image at {base:#x} ({size:#x} bytes)");
    Ok(base)
}

/// A section as the kernel maps it.
pub(super) struct Section {
    pub va: u32,
    pub virtual_size: u32,
    pub raw_size: u32,
    /// Characteristics (IMAGE_SCN_*).
    pub flags: u32,
}

/// The optional header's fields SECTION_IMAGE_INFORMATION reports.
pub(super) struct Optional {
    pub entry: u32,
    pub os_major: u16,
    pub os_minor: u16,
    pub subsystem_major: u16,
    pub subsystem_minor: u16,
    pub checksum: u32,
    pub subsystem: u16,
    pub dll_characteristics: u16,
    pub stack_reserve: u32,
    pub stack_commit: u32,
    pub size_of_code: u32,
    pub section_alignment: u32,
    /// A COM descriptor (CLR) directory, a base relocation directory.
    pub clr: bool,
    pub relocs: bool,
}

/// A 32-bit PE file laid out as the kernel maps it at its ImageBase, with nothing resolved or
/// relocated (a CREATE_SUSPENDED child's exe before it runs: child_image.rs).
pub(super) struct Layout {
    pub image_base: u32,
    pub size_of_headers: u32,
    /// The image's bytes: SizeOfImage rounded up to whole pages.
    pub image: Vec<u8>,
    pub sections: Vec<Section>,
    /// The file header's Machine and Characteristics.
    pub machine: u16,
    pub characteristics: u16,
    pub optional: Optional,
}

/// `data` as an image (None when it isn't a 32-bit PE file, or bigger than the 32-bit user
/// address space, or too big to hold).
pub(super) fn layout(data: &[u8]) -> Option<Layout> {
    let h = parse(data)?;
    if h.size_of_image > 0x7fff_0000 {
        return None;
    }
    let image = lay_out(data, &h, runtime::round_to_page(h.size_of_image.max(1)))?;
    let nt = u32_at(data, 0x3c)? as usize;
    let fh = nt.checked_add(4)?;
    let oh = fh.checked_add(20)?;
    let table = oh.checked_add(u16_at(data, fh.checked_add(16)?)? as usize)?;
    let o16 = |off: usize| u16_at(data, oh.checked_add(off)?);
    let o32 = |off: usize| u32_at(data, oh.checked_add(off)?);
    let sections = h
        .sections
        .iter()
        .enumerate()
        .map(|(i, &(va, virtual_size, _, raw_size))| {
            let at = i.checked_mul(40)?.checked_add(table)?.checked_add(36)?;
            Some(Section {
                va,
                virtual_size,
                raw_size,
                flags: u32_at(data, at)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Layout {
        image_base: h.image_base,
        size_of_headers: h.size_of_headers,
        image,
        sections,
        machine: u16_at(data, fh)?,
        characteristics: u16_at(data, fh.checked_add(18)?)?,
        optional: Optional {
            entry: h.entry,
            os_major: o16(40)?,
            os_minor: o16(42)?,
            subsystem_major: o16(48)?,
            subsystem_minor: o16(50)?,
            checksum: o32(64)?,
            subsystem: o16(68)?,
            dll_characteristics: o16(70)?,
            stack_reserve: o32(72)?,
            stack_commit: o32(76)?,
            size_of_code: o32(4)?,
            section_alignment: o32(32)?,
            // Data directories 14 (IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR) and 5 (BASERELOC),
            // present only with both an address and a size (Wine mapping.c GET_DATA_DIR).
            clr: o32(92)? > 14 && o32(96 + 14 * 8)? != 0 && o32(100 + 14 * 8)? != 0,
            relocs: h.reloc_dir.0 != 0 && h.reloc_dir.1 != 0,
        },
    })
}

/// The image of `data` (headers `h`) laid out in `size` bytes: the headers, then each
/// section's raw data at its VirtualAddress (no more than its VirtualSize), the rest zero.
/// None when `size` bytes can't be allocated.
fn lay_out(data: &[u8], h: &Headers, size: u32) -> Option<Vec<u8>> {
    // (Fallible: a huge SizeOfImage mustn't abort the host, e.g. on wasm.)
    let mut img = Vec::new();
    img.try_reserve_exact(size as usize).ok()?;
    img.resize(size as usize, 0u8);
    let mut copy = |to: u32, from: u32, len: u32| {
        let (to, from) = (to as usize, from as usize);
        let len = (len as usize)
            .min(img.len().saturating_sub(to))
            .min(data.len().saturating_sub(from));
        // (len fits both by the min above; checked all the same.)
        let (Some(to_end), Some(from_end)) = (to.checked_add(len), from.checked_add(len)) else {
            return;
        };
        if let (Some(dst), Some(src)) = (img.get_mut(to..to_end), data.get(from..from_end)) {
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
    Some(img)
}

/// Apply the base relocations in `dir` (RVA, size) to the image laid out in `img`, moved by
/// `delta`. IMAGE_REL_BASED_HIGHLOW entries are applied and ABSOLUTE ones (padding) skipped;
/// any other type is refused (ERROR_BAD_EXE_FORMAT). An image without relocations keeps its
/// absolute addresses, as before (a data-only image's are rarely used).
// Wine: dlls/ntdll/unix/virtual.c relocate_image / dlls/ntdll/rtl.c LdrProcessRelocationBlock
// (HIGHLOW adds the delta to the DWORD at page + offset; ABSOLUTE is padding)
fn relocate(img: &mut [u8], dir: (u32, u32), delta: u32) -> Result<(), u32> {
    let (rva, size) = dir;
    if rva == 0 || size == 0 {
        return Ok(());
    }
    let mut at = rva as usize;
    let end = (rva as usize).saturating_add(size as usize).min(img.len());
    while at.saturating_add(8) <= end {
        let (Some(page), Some(block)) = (u32_at(img, at), u32_at(img, at.saturating_add(4))) else {
            break;
        };
        if block < 8 {
            break;
        }
        let entries = (block.saturating_sub(8) >> 1) as usize;
        for i in 0..entries {
            let Some(e) = u16_at(
                img,
                at.saturating_add(8).saturating_add(i.saturating_mul(2)),
            ) else {
                return Err(ERROR_BAD_EXE_FORMAT);
            };
            match e >> 12 {
                0 => {} // IMAGE_REL_BASED_ABSOLUTE
                3 => {
                    // IMAGE_REL_BASED_HIGHLOW
                    let target = (page as usize).saturating_add(usize::from(e & 0xfff));
                    let v = u32_at(img, target).ok_or(ERROR_BAD_EXE_FORMAT)?;
                    put32(img, target, v.wrapping_add(delta));
                }
                kind => {
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "LoadLibrary of a relocated DLL file with a base relocation type other than HIGHLOW: refused (ERROR_BAD_EXE_FORMAT)"
                    );
                    log::warn!("LoadLibrary: relocation type {kind} isn't applied; refused");
                    return Err(ERROR_BAD_EXE_FORMAT);
                }
            }
        }
        at = at.saturating_add(block as usize);
    }
    Ok(())
}

fn put32(img: &mut [u8], at: usize, v: u32) {
    if let Some(d) = img.get_mut(at..at.saturating_add(4)) {
        for (d, s) in d.iter_mut().zip(v.to_le_bytes()) {
            *d = s;
        }
    }
}

/// The NUL-terminated string at offset `at` of the image (None unless it ends inside it).
fn c_str_in(img: &[u8], at: usize) -> Option<String> {
    let rest = img.get(at..)?;
    let len = rest.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(rest.get(..len)?).into_owned())
}

/// Bind the imports of the image mapped at `base` (`img`: its bytes, the directory in `dir`)
/// into its import address tables: each name or ordinal looked up with GetProcAddress in a
/// builtin DLL. A DLL that isn't builtin is ERROR_MOD_NOT_FOUND (another DLL file would need its
/// own load: refused), a missing export ERROR_PROC_NOT_FOUND; either fails the load (Windows:
/// STATUS_DLL_NOT_FOUND, STATUS_PROCEDURE_NOT_FOUND).
// Wine: dlls/ntdll/loader.c import_dll (the lookup table is OriginalFirstThunk, else
// FirstThunk; IMAGE_ORDINAL_FLAG32 marks an ordinal; a name entry is a hint WORD then the
// name), find_named_export / find_ordinal_export
fn bind_imports(
    ctx: &mut runtime::Context,
    img: &[u8],
    dir: (u32, u32),
    base: u32,
) -> Result<(), u32> {
    let (rva, _) = dir;
    if rva == 0 {
        return Ok(());
    }
    for i in 0..img.len().checked_div(20).unwrap_or(0) {
        let at = (rva as usize).saturating_add(i.saturating_mul(20));
        let field = |off: usize| u32_at(img, at.saturating_add(off)).ok_or(ERROR_BAD_EXE_FORMAT);
        let (oft, name, iat) = (field(0)?, field(12)?, field(16)?);
        // Wine: dlls/ntdll/loader.c fixup_imports (the walk ends at a descriptor with no Name
        // or no FirstThunk)
        if name == 0 || iat == 0 {
            break;
        }
        let dll = c_str_in(img, name as usize).ok_or(ERROR_BAD_EXE_FORMAT)?;
        let Some(module) = super::lock().dlls.module_handle(&dll) else {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "LoadLibrary of a DLL file importing from a DLL that isn't builtin: refused (ERROR_MOD_NOT_FOUND)"
            );
            log::warn!("LoadLibrary: import from {dll}, not a builtin DLL; refused");
            return Err(ERROR_MOD_NOT_FOUND);
        };
        let lookup = if oft != 0 { oft } else { iat };
        for j in 0..img.len() >> 2 {
            let entry = u32_at(img, (lookup as usize).saturating_add(j.saturating_mul(4)))
                .ok_or(ERROR_BAD_EXE_FORMAT)?;
            if entry == 0 {
                break;
            }
            // Its IAT slot: inside the image, like every address the import tables give.
            let slot = (iat as usize)
                .checked_add(j.checked_mul(4).ok_or(ERROR_BAD_EXE_FORMAT)?)
                .filter(|&at| at.checked_add(4).is_some_and(|end| end <= img.len()))
                .ok_or(ERROR_BAD_EXE_FORMAT)?;
            // An ordinal, or the name after the hint WORD (read from the image).
            let proc = if entry & 0x8000_0000 != 0 {
                format!("ordinal{}", entry & 0xffff)
            } else {
                let at = (entry as usize)
                    .checked_add(2)
                    .ok_or(ERROR_BAD_EXE_FORMAT)?;
                c_str_in(img, at).ok_or(ERROR_BAD_EXE_FORMAT)?
            };
            let addr = super::dll::proc_address(ctx, module, proc);
            if addr == 0 {
                log::warn!("LoadLibrary: import {dll} entry {entry:#x} not found; refused");
                return Err(ERROR_PROC_NOT_FOUND);
            }
            let slot = base.wrapping_add(slot as u32);
            if !crate::guest::write_bytes(&mut ctx.memory, slot, &addr.to_le_bytes()) {
                return Err(ERROR_BAD_EXE_FORMAT);
            }
        }
    }
    Ok(())
}

/// The image's TLS directory (in `dir`) as a template, with where its index goes
/// (AddressOfIndex), when it has TLS data; None without. TLS callbacks would need to run:
/// refused (ERROR_MOD_NOT_FOUND). An address outside the image (data, index, callback list):
/// ERROR_BAD_EXE_FORMAT, logged faked (review of k32sfp-fixes d01925d5: nothing is written or
/// called there). Windows doesn't check them against the image: it uses them as they are.
// Wine: dlls/ntdll/loader.c alloc_tls_slot (no data, zero fill or callbacks: no slot)
fn tls_template(
    img: &[u8],
    dir: (u32, u32),
    base: u32,
) -> Result<Option<(super::TlsTemplate, u32)>, u32> {
    let (rva, _) = dir;
    if rva == 0 {
        return Ok(None);
    }
    let field =
        |off: usize| u32_at(img, (rva as usize).saturating_add(off)).ok_or(ERROR_BAD_EXE_FORMAT);
    let (start, end, index_at, callbacks, zero_fill) =
        (field(0)?, field(4)?, field(8)?, field(12)?, field(16)?);
    if end < start {
        return Err(ERROR_BAD_EXE_FORMAT);
    }
    if start == end && zero_fill == 0 && callbacks == 0 {
        return Ok(None);
    }
    // Every address the directory gives lies in the image (anything else, e.g. a moved image
    // without relocations, isn't followed; Windows would use them as they are).
    let rva = |va: u32, len: u32| -> Result<usize, u32> {
        va.checked_sub(base)
            .map(|r| r as usize)
            .filter(|&r| {
                r.checked_add(len as usize)
                    .is_some_and(|end| end <= img.len())
            })
            .ok_or(ERROR_BAD_EXE_FORMAT)
    };
    if end != start {
        rva(start, end.wrapping_sub(start))?;
    }
    rva(index_at, 4)?;
    // The callback list: verified empty here, else refused; none is kept to run.
    if callbacks != 0 && u32_at(img, rva(callbacks, 4)?).ok_or(ERROR_BAD_EXE_FORMAT)? != 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "LoadLibrary of a DLL file with TLS callbacks found at run time: refused (ERROR_MOD_NOT_FOUND); its code isn't translated"
        );
        return Err(ERROR_MOD_NOT_FOUND);
    }
    let t = super::TlsTemplate {
        start,
        end,
        zero_fill,
        callbacks: 0,
        base,
        wide: false,
    };
    Ok(Some((t, index_at)))
}
