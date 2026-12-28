//! EXE loading.

use runtime::{SegOfs, segofs};

use crate::{DOSModule, Import, Module, WindowsModule, memory::Memory};

// TODO: change load api to first load a dos exe then a windows one
// so we don't have this weird load param
pub fn load_exe(
    mem: &mut Memory,
    buf: Vec<u8>,
    load_segment: Option<u16>,
) -> anyhow::Result<Module> {
    load_exe_at(mem, buf, load_segment, None)
}

/// Like load_exe, placing a PE image at `base` (applying its relocations) instead of its
/// preferred base when given.
pub fn load_exe_at(
    mem: &mut Memory,
    buf: Vec<u8>,
    load_segment: Option<u16>,
    base: Option<u32>,
) -> anyhow::Result<Module> {
    Ok(match exe::parse(&buf)? {
        exe::Parse::PE(pe) => Module::Windows(load_pe(mem, &buf, pe, base)?),
        exe::Parse::LE(le) => Module::Windows(load_le(mem, le)?),
        exe::Parse::DOS(dos) => Module::DOS(load_dos(mem, &buf, dos, load_segment)),
    })
}

/// Code a DOS program loads at run time (tc --load seg:path), placed at `seg`:0 where the
/// program puts it: an MZ image (relocated to `seg`), or raw code copied as is (a Sierra SCI
/// .DRV driver, which its interpreter reads into a block of its own and enters at its first
/// byte). Returns the linear range the part occupies. A raw part must fit in one segment and
/// may not overlap memory already loaded.
pub fn load_runtime_part(
    mem: &mut Memory,
    buf: Vec<u8>,
    seg: u16,
) -> anyhow::Result<std::ops::Range<u32>> {
    if buf.starts_with(b"MZ") {
        return Ok(load_exe(mem, buf, Some(seg))?.code_memory());
    }
    let len = u32::try_from(buf.len())
        .ok()
        .filter(|&l| l > 0 && l <= 0x1_0000)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "--load {seg:04x}: raw code of {} bytes (1..=64K)",
                buf.len()
            )
        })?;
    let addr = segofs(seg, 0);
    let end = addr + len;
    if let Some(m) = mem
        .mappings
        .vec()
        .iter()
        .find(|m| m.addr < end && addr < m.addr + m.size)
    {
        anyhow::bail!(
            "--load {seg:04x}: {addr:#x}..{end:#x} overlaps {} at {:#x}",
            m.desc,
            m.addr
        );
    }
    mem.reserve(format!("loaded code {seg:04x}"), addr, len);
    mem.write_bytes(addr, &buf);
    Ok(addr..end)
}

fn load_dos(
    mem: &mut Memory,
    buf: &[u8],
    dos_header: exe::DOS,
    load_segment: Option<u16>,
) -> DOSModule {
    let (psp_segment, image_segment) = match load_segment {
        Some(seg) => (0, seg),
        None => {
            let psp_segment = dos::DOSBOX_SEG;
            mem.reserve("psp".into(), segofs(psp_segment, 0), 0x100);
            (psp_segment, psp_segment + 0x10)
        }
    };

    let dos_header: &exe::DOS = &dos_header;
    let load_addr = SegOfs::new(image_segment, 0).abs();
    let data = dos_header.image(buf);

    mem.reserve("dos image".into(), load_addr, data.len() as u32);

    mem.slice_mut(load_addr, data.len() as u32)
        .copy_from_slice(data);
    dos_header.apply_relocations(image_segment, &mut mem.bytes[load_addr as usize..]);
    let code_memory = load_addr..load_addr + data.len() as u32;

    DOSModule {
        is_com: false,
        psp_segment,
        load_segment: psp_segment + 0x10 + dos_header.header.initial_cs,
        stack_segment: image_segment + dos_header.header.initial_ss,
        stack_pointer: dos_header.header.initial_sp,
        entry_point: dos_header.header.entry_point,
        code_memory,
    }
}

/// Where a 64-bit image whose preferred base is above 4 GB goes: guest addresses stay 32-bit
/// (see x64/PLAN.md), so the image is rebased with its relocations.
pub const X64_EXE_BASE: u32 = 0x40_0000;

/// Wine: dlls/ntdll/unix/virtual.c map_image_into_view: the file range a section's raw data is
/// read from, in 0x200-byte sectors whatever FileAlignment says: PointerToRawData rounded down,
/// its offset in that sector plus SizeOfRawData rounded up, at most the mapped size. None
/// without a file offset or raw data (the section stays zero). Wine refuses the image (fails
/// the load) when a section lies past SizeOfImage or its raw data past the file's end.
pub(crate) fn section_file_range(
    sec: &exe::pe::IMAGE_SECTION_HEADER,
    section_alignment: u32,
    image_size: u32,
    file_len: usize,
) -> anyhow::Result<Option<std::ops::Range<usize>>> {
    const SECTOR: u64 = 0x1ff;
    let round = |addr: u64, size: u64, mask: u64| ((addr & mask) + size + mask) & !mask;
    let align_mask = u64::from(section_alignment.saturating_sub(1).max(0xfff));
    let map_size = exe::pe::section_map_size(sec.VirtualSize, sec.SizeOfRawData, section_alignment);
    // The image's size: SizeOfImage rounded up as a section is (Wine: server/mapping.c
    // get_image_params' map_size).
    let total = round(0, u64::from(image_size), align_mask);
    let va = u64::from(sec.VirtualAddress);
    if va + round(va, map_size, align_mask) > total {
        anyhow::bail!(
            "section {} at {va:#x} (mapped size {map_size:#x}) is past SizeOfImage {total:#x}: Wine refuses the image",
            sec.name().unwrap_or("?")
        );
    }
    let ptr = u64::from(sec.PointerToRawData);
    let file_size = round(ptr, u64::from(sec.SizeOfRawData), SECTOR).min(map_size);
    if ptr == 0 || file_size == 0 {
        return Ok(None);
    }
    let file_start = ptr & !SECTOR;
    let len = file_len as u64;
    if ptr >= len || file_start + file_size > (len + SECTOR) & !SECTOR {
        anyhow::bail!(
            "section {}: raw data {ptr:#x}+{:#x} is past the file's end ({len:#x}): Wine refuses the image",
            sec.name().unwrap_or("?"),
            sec.SizeOfRawData
        );
    }
    Ok(Some(
        file_start as usize..file_start as usize + file_size as usize,
    ))
}

fn load_pe(
    mem: &mut Memory,
    buf: &[u8],
    f: exe::PE,
    base: Option<u32>,
) -> anyhow::Result<WindowsModule> {
    // Wine checks every section before an image is used (map_image_into_view).
    let file_ranges = f
        .sections
        .iter()
        .map(|sec| {
            section_file_range(
                sec,
                f.opt_header.SectionAlignment,
                f.opt_header.SizeOfImage,
                buf.len(),
            )
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    mem.mappings.alloc("null page".into(), 0x1000);

    let preferred_base = f.image_base;
    let image_base = base.unwrap_or(match u32::try_from(preferred_base) {
        Ok(b) => b,
        Err(_) => X64_EXE_BASE,
    });
    mem.reserve("exe header".into(), image_base, 0x1000);
    mem.write_bytes(image_base, &buf[..0x1000.min(buf.len())]);
    let mut code_range = None;
    let mut data_sections = Vec::new();
    let mut initialized_data = Vec::new();
    let mut writable = Vec::new();
    for (sec, file_range) in f.sections.iter().zip(file_ranges) {
        let addr = image_base + sec.VirtualAddress;
        let file_size = file_range.as_ref().map_or(0, |r| r.len() as u32);
        let size = runtime::round_to_page(sec.SizeOfRawData.max(sec.VirtualSize).max(file_size));
        mem.reserve(sec.name().unwrap().into(), addr, size);

        use exe::pe::IMAGE_SCN;
        let flags = sec.characteristics().unwrap();
        if flags.contains(IMAGE_SCN::MEM_WRITE) {
            writable.push(addr..addr + size);
        }
        // Wine: dlls/ntdll/unix/virtual.c map_image_into_view: a section's raw data is mapped
        // whatever its IMAGE_SCN_CNT_* flags say (section_file_range). An unpacked dump keeps
        // its packer's UNINITIALIZED_DATA-only .rdata/.data (rct2demo, issue 1903). The part
        // of the file's last sector past its end reads as zeros.
        if let Some(data) = file_range.and_then(|r| buf.get(r.start..r.end.min(buf.len()))) {
            mem.write_bytes(addr, data);
        }
        if flags.contains(IMAGE_SCN::CODE) || flags.contains(IMAGE_SCN::MEM_EXECUTE) {
            match &mut code_range {
                None => code_range = Some(addr..addr + sec.SizeOfRawData),
                Some(range) => {
                    range.start = range.start.min(addr);
                    range.end = range.end.max(addr + sec.SizeOfRawData);
                }
            }
        } else {
            data_sections.push(addr..addr + size);
            if flags.contains(IMAGE_SCN::INITIALIZED_DATA) {
                initialized_data.push(addr..addr + file_size);
            }
        }
    }

    let resources = f
        .get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::RESOURCE)
        .map(|dir| {
            let addr = image_base + dir.VirtualAddress;
            addr..(addr + dir.Size)
        });

    // Rebase: every absolute address in the image moves with it. An image without a relocation
    // directory that isn't marked as stripped has no absolute addresses to fix.
    let reloc_dir = f.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::BASERELOC);
    if image_base as u64 != preferred_base && reloc_dir.is_none() {
        assert!(
            !f.header
                .Characteristics
                .contains(exe::pe::IMAGE_FILE::RELOCS_STRIPPED),
            "rebasing a module without relocations"
        );
    }
    if let Some(dir) = reloc_dir.filter(|_| image_base as u64 != preferred_base) {
        let relocs = dir.as_slice(mem.slice_all(image_base)).unwrap().to_vec();
        let mut writes = Vec::new();
        exe::apply_relocs(
            preferred_base,
            image_base as u64,
            &relocs,
            |rva| mem.read::<u32>(image_base.wrapping_add(rva)),
            |rva, v| writes.push((image_base.wrapping_add(rva), v)),
        );
        for (addr, v) in writes {
            mem.write_bytes(addr, &v.to_le_bytes());
        }
    }

    let imports = read_imports(&f, mem, image_base);
    // x64: every non-leaf function's start, from the exception directory.
    let mut func_starts: Vec<u32> =
        match f.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::EXCEPTION) {
            Some(dir) if f.bits == 64 => dir
                .as_slice(mem.slice_all(image_base))
                .map(|s| exe::runtime_functions(s))
                .unwrap_or_default()
                .iter()
                .map(|rf| image_base + rf.BeginAddress)
                .collect(),
            _ => Vec::new(),
        };
    func_starts.sort();
    func_starts.dedup();
    // A DLL that only carries resources or data (blood2demo's SRES.dll, issue 3633).
    let Some(code) = code_range else {
        anyhow::bail!(
            "no section of this file is marked as code (it has {}): there is nothing to translate",
            f.sections
                .iter()
                .map(|s| s.name().unwrap_or("?"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    };
    // The code range spans every section with the CODE or EXECUTE flag, and with them the
    // data sections between two of them: a pointer into one of those is no code pointer, and
    // one stored there is stored in data (Module::is_code, issue 2997).
    data_sections.retain(|r| code.contains(&r.start));
    let is_code = |a: u32| code.contains(&a) && !data_sections.iter().any(|r| r.contains(&a));

    // Exported functions are entry points (a DLL is mostly reached through them).
    let mut exports = Vec::new();
    let mut export_names = Vec::new();
    let mut export_ordinals = Vec::new();
    if let Some(dir) = f.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::EXPORT) {
        let image = mem.slice_all(image_base);
        if let Some(section) = dir.as_slice(image) {
            let ex = exe::read_exports(section);
            let fns: Vec<u32> = ex.fns(image).collect();
            for (i, &rva) in fns.iter().enumerate() {
                let addr = image_base.wrapping_add(rva);
                if rva != 0 {
                    export_ordinals.push((ex.Base + i as u32, addr));
                }
                if rva != 0 && code.contains(&addr) {
                    exports.push(addr);
                }
            }
            for (name, index) in ex.names(image) {
                if let Some(&rva) = fns.get(index as usize) {
                    let name = String::from_utf8_lossy(name).to_string();
                    export_names.push((name, image_base.wrapping_add(rva)));
                }
            }
        }
    }
    // The relocation directory itself holds page addresses and 16-bit offsets, no pointers:
    // --scan-memory passes over it (a padding entry and the next block's page address read as
    // an address in the image one byte in).
    let reloc_dir = f
        .get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::BASERELOC)
        .map_or(0..0, |dir| {
            let addr = image_base.wrapping_add(dir.VirtualAddress);
            addr..addr.wrapping_add(dir.Size)
        });
    // Every absolute pointer the image contains is listed in its relocations; the ones that
    // land in code are likely function pointers (vtables, callbacks, function tables).
    let mut relocated = Vec::new();
    if let Some(dir) = f.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::BASERELOC) {
        let image = mem.slice_all(image_base);
        if let Some(relocs) = dir.as_slice(image) {
            exe::apply_relocs(
                image_base as u64,
                image_base as u64,
                relocs,
                |rva| {
                    relocated.push(image_base.wrapping_add(rva));
                    mem.read::<u32>(image_base.wrapping_add(rva))
                },
                |_, _| {},
            );
        }
    }
    relocated.sort();
    relocated.dedup();
    // Three or more relocated dwords in a row in the code are a table of pointers, an MSVC
    // switch's for one: a pointer into the table is no code pointer (WindowsModule::
    // pointer_tables). The table's own entries are classified as before, as stored in code.
    // A 64-bit image's relocated pointers are 8 bytes each: left alone.
    let pointer_tables = if f.bits == 32 {
        crate::pointer_runs(&relocated, &is_code)
    } else {
        Vec::new()
    };
    let points_to_code = |v: u32| is_code(v) && !crate::in_ranges(&pointer_tables, v);
    let is_relocated = |at: u32| relocated.binary_search(&at).is_ok();
    let mut reloc_pointers = Vec::new();
    let mut reloc_entries = Vec::new();
    let mut reloc_code = Vec::new();
    // In address order, as `relocated`.
    let mut reloc_data = Vec::new();
    for &at in &relocated {
        let v = mem.read::<u32>(at);
        // What the image names, in a data section too: gather's taken set keeps of these the
        // ones where code was decoded, whatever led there.
        if code.contains(&v) {
            reloc_code.push((at, v));
        } else if f.bits == 32 {
            reloc_data.push((at, v));
        }
        if !is_code(v) {
            continue;
        }
        if !is_code(at) {
            // Stored in data (vtables, initializer and callback tables): an exact code address.
            if points_to_code(v) {
                reloc_entries.push(v);
            }
            continue;
        }
        // Stored in code: an instruction operand, which may also be the address of data in
        // code (a table). Decoding a table as code swallows what follows it (Watcom puts jump
        // tables just before their function), so these aren't code candidates:
        // - the displacement of [index*scale+disp32] (ModRM mod 00 rm 100, SIB base 101);
        // - the displacement of an indirect call or jmp through [reg+disp32] (FF /2, FF /4,
        //   ModRM mod 10, with or without SIB): a table of code pointers, whose entries are
        //   exact code addresses (RA95's `call cs:[esi+5a88cc]`). It is in pointer_tables when
        //   it has three entries or more, so this comes before points_to_code.
        let byte = |back: u32| mem.read::<u8>(at.wrapping_sub(back));
        let (modrm, sib) = (byte(2), byte(1));
        if modrm & 0xc7 == 0x04 && sib & 7 == 5 {
            continue;
        }
        let branch =
            |op: u8, modrm: u8| op == 0xff && modrm >> 6 == 2 && matches!((modrm >> 3) & 7, 2 | 4);
        // [FF][ModRM][disp32] or [FF][ModRM][SIB][disp32].
        let table = (branch(byte(2), byte(1)) && byte(1) & 7 != 4)
            || (branch(byte(3), byte(2)) && byte(2) & 7 == 4);
        if table {
            let mut entry = v;
            while is_relocated(entry) && points_to_code(mem.read::<u32>(entry)) {
                reloc_entries.push(mem.read::<u32>(entry));
                entry = entry.wrapping_add(4);
            }
            continue;
        }
        if points_to_code(v) {
            reloc_pointers.push(v);
        }
    }
    reloc_pointers.sort();
    reloc_pointers.dedup();
    reloc_entries.sort();
    reloc_entries.dedup();
    reloc_code.sort();
    reloc_code.dedup();

    Ok(WindowsModule {
        imports,
        image_base,
        entry_point: image_base + f.opt_header.AddressOfEntryPoint,
        code_memory: code,
        data_in_code: data_sections,
        initialized_data,
        pointer_tables,
        reloc_dir,
        // The loader maps one page for them ("exe header" above).
        headers: image_base..image_base + f.opt_header.SizeOfHeaders.min(0x1000),
        resources,
        vtables: Default::default(),
        dynamic_exports: Default::default(),
        exports,
        reloc_pointers,
        reloc_entries,
        reloc_code,
        reloc_data,
        export_names,
        export_ordinals,
        image_size: f.opt_header.SizeOfImage,
        writable,
        is_dll: f.header.Characteristics.contains(exe::pe::IMAGE_FILE::DLL),
        flat_dos: false,
        initial_esp: 0,
        bits: f.bits,
        func_starts,
    })
}

/// An import of a variable (msvcrt's `_acmdln`, ...): the loader points its slot at the
/// variable (see winapi's data_imports).
pub fn is_data(dll: &str, func: &str) -> bool {
    winapi::is_data_export(dll, func)
}

/// Read the file's imported symbols.
fn read_imports(pe_file: &exe::PE, mem: &Memory, image_base: u32) -> Vec<Import> {
    let mut imports = vec![];
    let Some(dir) = pe_file.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::IMPORT) else {
        return imports;
    };
    let image = mem.slice_all(image_base);
    for imp in exe::read_imports(dir.as_slice(image).unwrap()) {
        let name = std::str::from_utf8(imp.image_name(image))
            .unwrap()
            .to_lowercase();
        // The module name doubles as a Rust module path, so drop the extension
        // (.dll, or .drv for winspool).
        let name = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem);
        let name = crate::layout::winapi_dll(name);
        let name = name.as_str();
        for (addr, entry) in imp.iat_iter(image, pe_file.bits) {
            let func = match entry.as_import_symbol(image) {
                exe::ImportSymbol::Name(name) => std::str::from_utf8(name).unwrap().to_string(),
                exe::ImportSymbol::Ordinal(n) => format!("ordinal{n}"),
            };
            let data = is_data(name, &func);
            imports.push(Import {
                dll: name.to_string(),
                func,
                iat_addr: image_base + addr,
                addr: 0,
                data,
                module: false,
            });
        }
    }
    imports
}

/// Where an LE program's lowest object goes when its preferred bases fall in the first
/// megabyte, which the emulated DOS extender keeps for real-mode memory (conventional memory,
/// the VGA window at 0xa0000, the BIOS): DOS/4GW itself loads objects wherever it allocated
/// them and applies the fixups.
pub const LE_LOAD_BASE: u32 = 0x40_0000;

/// The object bases an LE program is loaded at (see LE_LOAD_BASE).
pub fn le_bases(le: &exe::LE) -> Vec<u32> {
    let lowest = le.objects.iter().map(|o| o.base).min().unwrap_or(0);
    let delta = if lowest < 0x11_0000 {
        LE_LOAD_BASE - (lowest & !0xfff)
    } else {
        0
    };
    le.objects
        .iter()
        .map(|o| o.base.wrapping_add(delta))
        .collect()
}

/// A 32-bit LE program (DOS/4GW): every object at its base (see le_bases) with the fixups
/// applied, as one flat module. Executable objects are code; code found in data objects
/// (Watcom links some asm there) is reached through the pointers the fixups give.
fn load_le(mem: &mut Memory, le: exe::LE) -> anyhow::Result<WindowsModule> {
    let bases = le_bases(&le);
    // Malformed files are errors, not panics (issue 900): every object inside the 32-bit
    // address space and apart from the others, the entry and stack objects real (exe::LE::parse
    // checks the numbers), every fixup inside its objects.
    let mut ranges = Vec::new();
    for (i, o) in le.objects.iter().enumerate() {
        let raw = o.size.max(u32::try_from(o.data.len()).unwrap_or(u32::MAX));
        let end = (raw <= 0xffff_f000)
            .then(|| runtime::round_to_page(raw))
            .and_then(|size| bases[i].checked_add(size));
        // le_bases moves low objects up; one that wrapped past 4 GB doing so is out too.
        let Some(end) = end.filter(|_| bases[i] >= o.base) else {
            anyhow::bail!("LE: object {} at {:#x}+{raw:#x} past 4 GB", i + 1, bases[i]);
        };
        ranges.push((bases[i], end));
    }
    let mut sorted = ranges.clone();
    sorted.sort();
    if sorted.windows(2).any(|w| w[1].0 < w[0].1) {
        anyhow::bail!("LE: objects overlap: {sorted:x?}");
    }
    for f in &le.fixups {
        let (Some(&(start, end)), Some(_)) = (ranges.get(f.src_obj), ranges.get(f.target_obj))
        else {
            anyhow::bail!("LE: fixup object out of range");
        };
        let width = match f.kind {
            0 => 1,
            2 | 5 => 2,
            3 | 7 | 8 => 4,
            6 => 6,
            _ => 0,
        };
        let at = (start as i64).saturating_add(f.src_off);
        // A fixup that straddles the object's start (src_off < 0) writes partly into the
        // object before it: its first and last bytes must be in objects, and two different
        // ones must touch.
        let last = at.saturating_add(width.max(1) - 1);
        let holder = |a: i64| ranges.iter().find(|&&(s, e)| a >= s as i64 && a < e as i64);
        let inside = match (holder(at), holder(last)) {
            (Some(r1), Some(r2)) => r1 == r2 || r1.1 == r2.0,
            _ => false,
        };
        if !inside {
            anyhow::bail!("LE: fixup at {at:#x} outside its object {start:#x}..{end:#x}");
        }
    }
    let (Some(&entry_base), Some(&stack_base)) = (bases.get(le.entry.0), bases.get(le.stack.0))
    else {
        anyhow::bail!("LE: entry or stack object out of range");
    };
    for (i, o) in le.objects.iter().enumerate() {
        let size = runtime::round_to_page(o.size.max(o.data.len() as u32));
        mem.reserve(format!("le object {}", i + 1), bases[i], size);
        let n = o.data.len().min(size as usize);
        mem.write_bytes(bases[i], &o.data[..n]);
    }
    le.relocate(&bases, |_| 0, |addr, bytes| mem.write_bytes(addr, bytes));

    // Code: the executable objects, and any object a self-relative fixup (a call or jmp)
    // targets.
    let mut code_objs: Vec<usize> = (0..le.objects.len())
        .filter(|&i| le.objects[i].is_code())
        .collect();
    for f in &le.fixups {
        if f.kind == 8 && !code_objs.contains(&f.target_obj) {
            code_objs.push(f.target_obj);
        }
    }
    code_objs.sort();
    code_objs.dedup();
    code_objs.retain(|&i| i < le.objects.len());
    let obj_range = |i: usize| bases[i]..bases[i].saturating_add(le.objects[i].size);
    let Some(&first) = code_objs.first() else {
        anyhow::bail!("LE: no code object (none executable, no call or jmp fixup)");
    };
    let first = obj_range(first);
    let code = code_objs.iter().fold(first, |r, &i| {
        r.start.min(obj_range(i).start)..r.end.max(obj_range(i).end)
    });
    let in_code = |a: u32| code_objs.iter().any(|&i| obj_range(i).contains(&a));

    // Pointers into code: stored in data, entry points; stored in code, candidates (with the
    // same exclusions as for PE relocations, see load_pe).
    let mut reloc_pointers = Vec::new();
    let mut reloc_entries = Vec::new();
    let mut reloc_code = Vec::new();
    for (at, v, _) in le.pointer_fixups(&bases) {
        if !in_code(v) {
            continue;
        }
        reloc_code.push((at, v));
        if !in_code(at) {
            reloc_entries.push(v);
            continue;
        }
        let byte = |back: u32| mem.read::<u8>(at.wrapping_sub(back));
        let (modrm, sib) = (byte(2), byte(1));
        if modrm & 0xc7 == 0x04 && sib & 7 == 5 {
            continue;
        }
        let branch =
            |op: u8, modrm: u8| op == 0xff && modrm >> 6 == 2 && matches!((modrm >> 3) & 7, 2 | 4);
        let table = (branch(byte(2), byte(1)) && byte(1) & 7 != 4)
            || (branch(byte(3), byte(2)) && byte(2) & 7 == 4);
        if table {
            continue;
        }
        reloc_pointers.push(v);
    }
    reloc_pointers.sort();
    reloc_pointers.dedup();
    reloc_entries.sort();
    reloc_entries.dedup();
    reloc_code.sort();
    reloc_code.dedup();

    let image_base = bases.iter().copied().min().unwrap_or(0);
    let image_end = (0..le.objects.len())
        .map(|i| bases[i].saturating_add(runtime::round_to_page(le.objects[i].size)))
        .max()
        .unwrap_or(0);
    log::info!(
        "LE: {} objects at {:x?}, code {:x}..{:x}, {} fixups",
        le.objects.len(),
        bases,
        code.start,
        code.end,
        le.fixups.len()
    );
    Ok(WindowsModule {
        image_base,
        entry_point: entry_base.wrapping_add(le.entry.1),
        code_memory: code,
        reloc_pointers,
        reloc_entries,
        reloc_code,
        image_size: image_end - image_base,
        flat_dos: true,
        initial_esp: stack_base.wrapping_add(le.stack.1),
        bits: 32,
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "exe_tests_code_sections.rs"]
mod tests_code_sections;

#[cfg(test)]
#[path = "exe_tests_le.rs"]
mod tests_le;

#[cfg(test)]
#[path = "exe_tests_pointer_tables.rs"]
mod tests_pointer_tables;

#[cfg(test)]
#[path = "exe_tests_load.rs"]
mod tests_load;

#[cfg(test)]
#[path = "exe_tests_pe.rs"]
mod tests_pe;

#[cfg(test)]
#[path = "exe_tests_scan_headers.rs"]
mod tests_scan_headers;
