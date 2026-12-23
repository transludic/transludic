//! A CREATE_SUSPENDED child's address space before its first ResumeThread (child.rs). Until
//! then the child has run nothing: on Windows its address space holds only what the kernel
//! mapped (the exe image as SEC_IMAGE at its ImageBase, its PEB, ntdll, a stack and TEB) and
//! the loader hasn't touched it. Here the host process isn't started yet, so the parent keeps
//! that image itself, laid out from the exe file as the kernel lays it out, plus a PEB page,
//! and answers VirtualQueryEx, ReadProcessMemory, NtQueryInformationProcess (basic, image
//! information) and NtUnmapViewOfSection from it (kernel32 tests loader.c 2064-2101). Once the
//! child runs, it is another host process and none of this applies.
// Wine: dlls/ntdll/unix/virtual.c map_image_into_view (the header page read-only, each section
// its characteristics' protection, the rest of the view PAGE_EXECUTE_WRITECOPY; MEM_IMAGE),
// get_basic_memory_info; server/mapping.c get_image_params (SECTION_IMAGE_INFORMATION)
// provenance: wine-informed dlls/ntdll/unix/virtual.c map_image_into_view (section protections), server/mapping.c get_image_params (image information fields)

const PAGE: u32 = 0x1000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_WRITECOPY: u32 = 0x08;
const PAGE_EXECUTE: u32 = 0x10;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
const MEM_COMMIT: u32 = 0x1000;
const MEM_FREE: u32 = 0x1_0000;
const MEM_PRIVATE: u32 = 0x2_0000;
const MEM_IMAGE: u32 = 0x100_0000;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;
const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;
/// The highest user address + 1 (32-bit Windows without /3GB).
const USER_END: u32 = 0x7fff_0000;
/// Where the child's PEB is: Windows XP's fixed PEB address (before Vista randomised it), the
/// release era's (Windows 9x has no PEB).
pub(crate) const PEB: u32 = 0x7ffd_f000;
const PEB_END: u32 = 0x7ffe_0000;
/// PEB.ImageBaseAddress (winternl.h, 32-bit).
const PEB_IMAGE_BASE: usize = 8;

/// What VirtualQuery(Ex) reports for one region: MEMORY_BASIC_INFORMATION's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mbi {
    pub base: u32,
    pub alloc_base: u32,
    pub alloc_prot: u32,
    pub size: u32,
    pub state: u32,
    pub protect: u32,
    pub kind: u32,
}

/// A not-yet-run child's exe image and PEB.
pub(crate) struct ChildImage {
    /// Where the image is mapped (its ImageBase) and its bytes, SizeOfImage rounded to pages.
    base: u32,
    image: Vec<u8>,
    /// Each page's protection, from the headers and section table.
    protect: Vec<u32>,
    /// NtUnmapViewOfSection took the image away.
    unmapped: bool,
    peb: Vec<u8>,
    /// SECTION_IMAGE_INFORMATION (48 bytes, 32-bit).
    info: [u8; 48],
}

/// The Win32 protection of an image section with `flags` (IMAGE_SCN_MEM_*): writable sections
/// are copy-on-write.
fn section_protect(flags: u32) -> u32 {
    let (r, w, x) = (
        flags & IMAGE_SCN_MEM_READ != 0,
        flags & IMAGE_SCN_MEM_WRITE != 0,
        flags & IMAGE_SCN_MEM_EXECUTE != 0,
    );
    match (x, w, r) {
        (false, false, false) => PAGE_NOACCESS,
        (false, false, true) => PAGE_READONLY,
        (false, true, _) => PAGE_WRITECOPY,
        (true, false, false) => PAGE_EXECUTE,
        (true, false, true) => PAGE_EXECUTE_READ,
        (true, true, _) => PAGE_EXECUTE_WRITECOPY,
    }
}

fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
    for (d, s) in buf.iter_mut().skip(at).zip(bytes) {
        *d = *s;
    }
}

impl ChildImage {
    /// The child of exe file `data` as the kernel maps it, or None for a file that isn't a
    /// 32-bit PE image (the child then gets no model; its queries behave as for a started one).
    pub(crate) fn new(data: &[u8]) -> Option<ChildImage> {
        let file_size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let l = super::image_file::layout(data)?;
        let pages = (l.image.len() >> 12).max(1);
        // The view: PAGE_EXECUTE_WRITECOPY, then the headers' pages read-only, then each
        // section's pages its protection, in table order.
        let mut protect = vec![PAGE_EXECUTE_WRITECOPY; pages];
        let mut set = |va: u32, len: u32, p: u32| {
            let first = (va >> 12) as usize;
            let end = (va.saturating_add(len).saturating_add(0xfff) >> 12) as usize;
            for slot in protect.iter_mut().take(end).skip(first) {
                *slot = p;
            }
        };
        set(0, l.size_of_headers.max(1), PAGE_READONLY);
        // Wine: server/mapping.c get_image_params (contains_code: SizeOfCode, an entry point,
        // a section alignment below a page, or an executable section). ImageFlags is decided
        // from the header part alone: the section loop comes after it there.
        let o = &l.optional;
        let header_code = o.size_of_code != 0 || o.entry != 0 || o.section_alignment & 0xfff != 0;
        let mut code = header_code;
        for s in &l.sections {
            let len = if s.virtual_size != 0 {
                s.virtual_size
            } else {
                s.raw_size
            };
            set(s.va, len, section_protect(s.flags));
            code |= s.flags & IMAGE_SCN_MEM_EXECUTE != 0;
        }
        let mut peb = vec![0u8; PAGE as usize];
        put(&mut peb, PEB_IMAGE_BASE, &l.image_base.to_le_bytes());
        // The fields the kernel sets from its own state before the child runs, as this
        // process's PEB has them (session.rs peb_seed).
        // Wine: dlls/ntdll/unix/env.c init_peb (a new process's, before its loader runs)
        for (off, bytes) in super::session::peb_seed() {
            put(&mut peb, off as usize, &bytes);
        }
        // SECTION_IMAGE_INFORMATION (winternl.h): TransferAddress, ZeroBits, MaximumStackSize,
        // CommittedStackSize, SubSystemType, Minor/MajorSubsystemVersion, Major/Minor
        // OperatingSystemVersion, ImageCharacteristics, DllCharacteristics, Machine,
        // ImageContainsCode, ImageFlags, LoaderFlags, ImageFileSize, CheckSum.
        let mut info = [0u8; 48];
        // TransferAddress: base + AddressOfEntryPoint, the base itself without an entry point
        // (Wine: dlls/ntdll/unix/virtual.c virtual_fill_image_information).
        let entry = l.image_base.wrapping_add(o.entry);
        // ImageFlags (get_image_params): ImageMappedFlat (8) for a section alignment below a
        // page, else ImageDynamicallyRelocated (4) for DYNAMIC_BASE without RELOCS_STRIPPED,
        // with relocations or header-declared code, and no CLR header. (The ComPlus flags
        // need the CLR header, which isn't read: logged.)
        let flags: u8 = if o.section_alignment & 0xfff != 0 {
            8
        } else if o.dll_characteristics & 0x40 != 0
            && l.characteristics & 0x1 == 0
            && (o.relocs || header_code)
            && !o.clr
        {
            4
        } else {
            0
        };
        if o.clr {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "ProcessImageInformation of a suspended child with a CLR header: the ComPlus image flags aren't set"
            );
        }
        put(&mut info, 0, &entry.to_le_bytes());
        put(&mut info, 8, &o.stack_reserve.to_le_bytes());
        put(&mut info, 12, &o.stack_commit.to_le_bytes());
        put(&mut info, 16, &u32::from(o.subsystem).to_le_bytes());
        put(&mut info, 20, &o.subsystem_minor.to_le_bytes());
        put(&mut info, 22, &o.subsystem_major.to_le_bytes());
        put(&mut info, 24, &o.os_major.to_le_bytes());
        put(&mut info, 26, &o.os_minor.to_le_bytes());
        put(&mut info, 28, &l.characteristics.to_le_bytes());
        put(&mut info, 30, &o.dll_characteristics.to_le_bytes());
        put(&mut info, 32, &l.machine.to_le_bytes());
        put(&mut info, 34, &[u8::from(code), flags]);
        // LoaderFlags: whether there is a CLR header (get_image_params: !!clr_dir).
        put(&mut info, 36, &u32::from(o.clr).to_le_bytes());
        put(&mut info, 40, &file_size.to_le_bytes());
        put(&mut info, 44, &o.checksum.to_le_bytes());
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "A CREATE_SUSPENDED child's address space before it runs: its exe image and a PEB page holding only ImageBaseAddress, SessionId, CriticalSectionTimeout and the heap sizes (no process parameters, Ldr, OS version...); ntdll, its TEB, stack and KUSER_SHARED_DATA read as free memory; the exe is read at the first query, not at CreateProcess"
        );
        Some(ChildImage {
            base: l.image_base,
            image: l.image,
            protect,
            unmapped: false,
            peb,
            info,
        })
    }

    /// The image's view [base, end), None once unmapped.
    pub(crate) fn range(&self) -> Option<(u32, u32)> {
        (!self.unmapped).then(|| (self.base, self.image_end()))
    }

    /// NtUnmapViewOfSection took the image away.
    pub(crate) fn is_unmapped(&self) -> bool {
        self.unmapped
    }

    fn image_end(&self) -> u32 {
        self.base.saturating_add(self.image.len() as u32)
    }

    fn in_image(&self, addr: u32) -> bool {
        !self.unmapped && addr >= self.base && addr < self.image_end()
    }

    /// VirtualQueryEx at `addr`: the region from its page on with the same state and
    /// protection; None past the user address space (ERROR_INVALID_PARAMETER).
    pub(crate) fn query(&self, addr: u32) -> Option<Mbi> {
        if addr >= USER_END {
            return None;
        }
        let page = addr & !0xfff;
        if self.in_image(addr) {
            let first = (page.wrapping_sub(self.base) >> 12) as usize;
            let p = *self.protect.get(first)?;
            let run = self
                .protect
                .iter()
                .skip(first)
                .take_while(|&&q| q == p)
                .count() as u32;
            return Some(Mbi {
                base: page,
                alloc_base: self.base,
                alloc_prot: PAGE_EXECUTE_WRITECOPY,
                size: run.saturating_mul(PAGE),
                state: MEM_COMMIT,
                protect: p,
                kind: MEM_IMAGE,
            });
        }
        if page == PEB {
            return Some(Mbi {
                base: PEB,
                alloc_base: PEB,
                alloc_prot: PAGE_READWRITE,
                size: PAGE,
                state: MEM_COMMIT,
                protect: PAGE_READWRITE,
                kind: MEM_PRIVATE,
            });
        }
        // Free up to the next thing mapped (the image, the PEB) or the end of user space.
        let mut next = USER_END;
        if !self.unmapped && self.base > page {
            next = next.min(self.base);
        }
        if PEB > page {
            next = next.min(PEB);
        }
        Some(Mbi {
            base: page,
            alloc_base: 0,
            alloc_prot: 0,
            size: next.saturating_sub(page),
            state: MEM_FREE,
            protect: PAGE_NOACCESS,
            kind: 0,
        })
    }

    /// ReadProcessMemory of `len` bytes at `addr`: all of them, or None when any byte is in a
    /// page that isn't readable (free, or PAGE_NOACCESS).
    pub(crate) fn read(&self, addr: u32, len: u32) -> Option<Vec<u8>> {
        let end = addr.checked_add(len)?;
        if self.in_image(addr) && end <= self.image_end() {
            let first = (addr.wrapping_sub(self.base) >> 12) as usize;
            let last = (end.saturating_sub(1).max(addr).wrapping_sub(self.base) >> 12) as usize;
            if self
                .protect
                .get(first..=last)?
                .iter()
                .any(|&p| p == PAGE_NOACCESS)
            {
                return None;
            }
            let at = addr.wrapping_sub(self.base) as usize;
            return self
                .image
                .get(at..at.checked_add(len as usize)?)
                .map(<[u8]>::to_vec);
        }
        if addr >= PEB && end <= PEB_END {
            let at = addr.wrapping_sub(PEB) as usize;
            return self
                .peb
                .get(at..at.checked_add(len as usize)?)
                .map(<[u8]>::to_vec);
        }
        None
    }

    /// NtUnmapViewOfSection at `addr` (anywhere in the view): whether it was the image's.
    pub(crate) fn unmap(&mut self, addr: u32) -> bool {
        let hit = self.in_image(addr);
        self.unmapped |= hit;
        hit
    }

    /// SECTION_IMAGE_INFORMATION (ProcessImageInformation): kept after the view is unmapped.
    pub(crate) fn image_information(&self) -> &[u8; 48] {
        &self.info
    }
}
