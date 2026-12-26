//! VirtualQuery and VirtualProtect outside VirtualAlloc's memory (issue 1456): read/write
//! private pages, not read/write/execute; an image's sections their own protections.
// provenance: clean (Windows' documented section mapping; Wine 12 ddraw check_vtbl_protection
// wants PAGE_READWRITE or PAGE_WRITECOPY for data)

use super::*;
use crate::test_util::{context, in_own_process};

const INFO: u32 = 0x3000;

#[test]
fn heap_memory_is_read_write() {
    in_own_process(
        concat!(module_path!(), "::heap_memory_is_read_write"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            assert_eq!(VirtualQuery(&mut ctx, 0x2_1234, INFO, 28), 28);
            let info: [u32; 7] =
                std::array::from_fn(|i| ctx.memory.read::<u32>(INFO + 4 * i as u32));
            // Base, allocation base, PAGE_READWRITE, a page, MEM_COMMIT, PAGE_READWRITE, MEM_PRIVATE.
            assert_eq!(
                info,
                [0x2_1000, 0x2_1000, 0x04, 0x1000, 0x1000, 0x04, 0x2_0000]
            );
            // VirtualProtect there gives back the same protection.
            assert!(VirtualProtect(&mut ctx, 0x2_1000, 0x1000, 0x02, 0x3100));
            assert_eq!(ctx.memory.read::<u32>(0x3100), 0x04);
        },
    );
}

/// An image's headers are read-only and each section has its header's protection, for the
/// section's page-rounded extent.
#[test]
fn image_sections_have_their_protections() {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    let base = 0x10_0000u32;
    let w16 = |ctx: &mut runtime::Context, a: u32, v: u16| ctx.memory.write::<u16>(base + a, v);
    let w32 = |ctx: &mut runtime::Context, a: u32, v: u32| ctx.memory.write::<u32>(base + a, v);
    w16(&mut ctx, 0, 0x5a4d);
    w32(&mut ctx, 0x3c, 0x80);
    w32(&mut ctx, 0x80, 0x4550);
    w16(&mut ctx, 0x86, 4); // sections
    w16(&mut ctx, 0x94, 0xe0); // SizeOfOptionalHeader
    let table = 0x80 + 24 + 0xe0;
    // (VirtualSize, VirtualAddress, SizeOfRawData, Characteristics)
    let sections = [
        (0x1800, 0x1000, 0x1800, 0x6000_0020u32), // .text: execute, read
        (0x0100, 0x3000, 0x0200, 0x4000_0040),    // .rdata: read
        (0x0300, 0x4000, 0x0200, 0xc000_0040),    // .data: read, write
        (0x1000, 0x5000, 0x0000, 0xe000_0020),    // execute, read, write
    ];
    for (i, &(vsize, va, raw, ch)) in sections.iter().enumerate() {
        let h = table + 40 * i as u32;
        w32(&mut ctx, h + 8, vsize);
        w32(&mut ctx, h + 12, va);
        w32(&mut ctx, h + 16, raw);
        w32(&mut ctx, h + 36, ch);
    }
    let q = |rva| super::system::image_section(&ctx.memory, base, rva);
    assert_eq!(q(0x10), Some((0, 0x1000, 0x02)));
    assert_eq!(q(0x1000), Some((0x1000, 0x2000, 0x20)));
    assert_eq!(q(0x2fff), Some((0x1000, 0x2000, 0x20)));
    assert_eq!(q(0x3000), Some((0x3000, 0x1000, 0x02)));
    assert_eq!(q(0x4100), Some((0x4000, 0x1000, 0x08)));
    assert_eq!(q(0x5000), Some((0x5000, 0x1000, 0x80)));
    assert_eq!(q(0x6000), None);
    assert_eq!(
        super::system::image_section(&ctx.memory, 0x20_0000, 0),
        None
    );
}

static IMAGE: runtime::ModuleData = runtime::ModuleData {
    name: "vq.dll",
    path: "C:\\Game\\vq.dll",
    base: 0x10_0000,
    size: 0x6000,
    entry: 0,
    is_dll: true,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

/// (Protect, RegionSize) VirtualQuery reports at `addr`.
fn query(ctx: &mut runtime::Context, addr: u32) -> (u32, u32) {
    assert_eq!(VirtualQuery(ctx, addr, INFO, 28), 28);
    (
        ctx.memory.read::<u32>(INFO + 20),
        ctx.memory.read::<u32>(INFO + 12),
    )
}

/// VirtualProtect's old protection, setting `new` on `size` bytes at `addr`.
fn protect(ctx: &mut runtime::Context, addr: u32, size: u32, new: u32) -> u32 {
    ctx.memory.write::<u32>(0x3100, 0xdead_beef);
    assert!(VirtualProtect(ctx, addr, size, new, 0x3100));
    ctx.memory.read::<u32>(0x3100)
}

/// VirtualProtect outside VirtualAlloc's memory is remembered per page, as Wine's set_vprot
/// records it: VirtualQuery and the next VirtualProtect report the protection just set, on a
/// heap page and in an image section, and the pages around keep theirs (review of k32vq-fixes
/// 9768801f).
#[test]
fn protection_set_outside_virtualalloc_sticks() {
    in_own_process(
        concat!(
            module_path!(),
            "::protection_set_outside_virtualalloc_sticks"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            // A heap page: read/write, then read-only.
            assert_eq!(protect(&mut ctx, 0x2_1000, 0x1000, 0x02), 0x04);
            assert_eq!(query(&mut ctx, 0x2_1234), (0x02, 0x1000));
            assert_eq!(protect(&mut ctx, 0x2_1000, 0x1000, 0x40), 0x02);
            assert_eq!(query(&mut ctx, 0x2_1000).0, 0x40);
            assert_eq!(query(&mut ctx, 0x2_2000).0, 0x04);
            // An image: headers, then .text 0x1000..0x3000 (execute/read), .data 0x3000.
            let base = IMAGE.base;
            let w16 =
                |ctx: &mut runtime::Context, a: u32, v: u16| ctx.memory.write::<u16>(base + a, v);
            let w32 =
                |ctx: &mut runtime::Context, a: u32, v: u32| ctx.memory.write::<u32>(base + a, v);
            w16(&mut ctx, 0, 0x5a4d);
            w32(&mut ctx, 0x3c, 0x80);
            w32(&mut ctx, 0x80, 0x4550);
            w16(&mut ctx, 0x86, 2);
            w16(&mut ctx, 0x94, 0xe0);
            let table = 0x80 + 24 + 0xe0;
            for (i, &(vsize, va, ch)) in [
                (0x2000, 0x1000, 0x6000_0020u32),
                (0x1000, 0x3000, 0xc000_0040),
            ]
            .iter()
            .enumerate()
            {
                let h = table + 40 * i as u32;
                w32(&mut ctx, h + 8, vsize);
                w32(&mut ctx, h + 12, va);
                w32(&mut ctx, h + 16, vsize);
                w32(&mut ctx, h + 36, ch);
            }
            crate::program::set_modules_for_tests(&[&IMAGE]);
            assert_eq!(query(&mut ctx, base + 0x1000), (0x20, 0x2000));
            // The section's second page made read/write: the first keeps execute/read, now a
            // one-page region.
            assert_eq!(protect(&mut ctx, base + 0x2000, 0x1000, 0x04), 0x20);
            assert_eq!(query(&mut ctx, base + 0x2000), (0x04, 0x1000));
            assert_eq!(query(&mut ctx, base + 0x1000), (0x20, 0x1000));
            assert_eq!(protect(&mut ctx, base + 0x2000, 0x1000, 0x20), 0x04);
            // Back to the section's protection: one region again.
            assert_eq!(query(&mut ctx, base + 0x1000), (0x20, 0x2000));
            assert_eq!(query(&mut ctx, base + 0x3000).0, 0x08);
        },
    );
}

// Wine: dlls/kernel32/tests/virtual.c 3864-3877 and 3906-3929 (test_mapping protections; they
// pass on Windows): a view is MEM_MAPPED, allocated with the protection its access asks for
// (kernelbase/memory.c MapViewOfFileEx: FILE_MAP_WRITE read/write, FILE_MAP_READ read-only,
// FILE_MAP_EXECUTE the execute form), and a VirtualProtect of a view ends with it (issue 1515).
/// A view of a file mapping reports MEM_MAPPED with its access's protection, and a view mapped
/// again after UnmapViewOfFile starts from that protection, not the old view's VirtualProtect.
#[test]
fn mapped_views_have_their_access_protection() {
    in_own_process(
        concat!(
            module_path!(),
            "::mapped_views_have_their_access_protection"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let info = |ctx: &mut runtime::Context, a: u32| -> [u32; 7] {
                assert_eq!(VirtualQuery(ctx, a, INFO, 28), 28);
                std::array::from_fn(|i| ctx.memory.read::<u32>(INFO + 4 * i as u32))
            };
            let paging = crate::HANDLE::invalid();
            // PAGE_EXECUTE_READWRITE mapping, one page.
            let m = CreateFileMappingA(&mut ctx, paging, 0, 0x40, 0, 0x1000, 0);
            assert!(!m.is_null());
            for _ in 0..2 {
                // FILE_MAP_READ | FILE_MAP_WRITE | FILE_MAP_EXECUTE
                let view = MapViewOfFile(&mut ctx, m, 0x26, 0, 0, 0);
                assert_ne!(view, 0);
                assert!(VirtualProtect(&mut ctx, view, 0x1000, 0x01, 0x3100));
                assert_eq!(ctx.memory.read::<u32>(0x3100), 0x40, "old protection");
                // Base, allocation base, PAGE_EXECUTE_READWRITE, a page, MEM_COMMIT,
                // PAGE_NOACCESS, MEM_MAPPED.
                assert_eq!(
                    info(&mut ctx, view),
                    [view, view, 0x40, 0x1000, 0x1000, 0x01, 0x4_0000]
                );
                assert!(VirtualProtect(&mut ctx, view, 0x1000, 0x80, 0x3100));
                assert!(UnmapViewOfFile(&mut ctx, view));
            }
            // FILE_MAP_READ: read-only.
            let view = MapViewOfFile(&mut ctx, m, 0x04, 0, 0, 0);
            assert_ne!(view, 0);
            assert_eq!(
                info(&mut ctx, view),
                [view, view, 0x02, 0x1000, 0x1000, 0x02, 0x4_0000]
            );
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));
        },
    );
}

/// VirtualProtect refuses a protection that needs more access than the view was mapped with
/// (ERROR_INVALID_PARAMETER), and keeps the page's protection then (issue 1515).
// Wine: dlls/kernel32/tests/virtual.c test_mapping (is_compatible_protection: a protection's
// read/write/execute access must be within the view's; PAGE_WRITECOPY and PAGE_EXECUTE count as
// read, as Windows does), lines 4364/4365 and 4462/4463; dlls/ntdll/unix/virtual.c
// set_protection (STATUS_INVALID_PAGE_PROTECTION).
#[test]
fn view_protection_limits_virtualprotect() {
    in_own_process(
        concat!(module_path!(), "::view_protection_limits_virtualprotect"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let paging = crate::HANDLE::invalid();
            // PAGE_READWRITE mapping, two pages, viewed FILE_MAP_READ (PAGE_READONLY).
            let m = CreateFileMappingA(&mut ctx, paging, 0, 0x04, 0, 0x2000, 0);
            assert!(!m.is_null());
            let view = MapViewOfFile(&mut ctx, m, 0x04, 0, 0, 0);
            assert_ne!(view, 0);
            for refused in [0x04, 0x40, 0x10, 0x20, 0x80] {
                crate::kernel32::set_last_error(0xdead_beef);
                assert!(
                    !VirtualProtect(&mut ctx, view, 0x1000, refused, 0x3100),
                    "{refused:#x} on a read-only view"
                );
                assert_eq!(GetLastError(&mut ctx), 87);
            }
            // Read-only kinds are within it: PAGE_WRITECOPY, PAGE_NOACCESS, PAGE_READONLY.
            for (prot, old) in [(0x08, 0x02), (0x01, 0x08), (0x02, 0x01)] {
                ctx.memory.write::<u32>(0x3100, 0xdead_beef);
                assert!(VirtualProtect(&mut ctx, view, 0x1000, prot, 0x3100));
                assert_eq!(ctx.memory.read::<u32>(0x3100), old, "old protection");
            }
            // A refused change leaves the page as it was.
            assert!(!VirtualProtect(&mut ctx, view, 0x1000, 0x04, 0x3100));
            assert!(VirtualProtect(&mut ctx, view, 0x1000, 0x02, 0x3100));
            assert_eq!(ctx.memory.read::<u32>(0x3100), 0x02);
            assert!(UnmapViewOfFile(&mut ctx, view));
            // FILE_MAP_COPY (PAGE_WRITECOPY): PAGE_READWRITE needs write access it lacks.
            let view = MapViewOfFile(&mut ctx, m, 0x01, 0, 0, 0);
            assert_ne!(view, 0);
            assert!(!VirtualProtect(&mut ctx, view, 0x1000, 0x04, 0x3100));
            assert!(VirtualProtect(&mut ctx, view, 0x1000, 0x02, 0x3100));
            assert_eq!(ctx.memory.read::<u32>(0x3100), 0x08);
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));
        },
    );
}

/// A written PAGE_WRITECOPY page of a view is the process's own copy: Windows reports it
/// PAGE_READWRITE (a region of that one page), the untouched page beside it stays
/// PAGE_WRITECOPY, and VirtualProtect returns the written protection as the old one and maps a
/// new PAGE_WRITECOPY on that page to PAGE_READWRITE (Wine's kernel32 virtual test, 4410-4458:
/// map PAGE_READONLY, view FILE_MAP_COPY; map_prot_written).
#[test]
fn written_writecopy_page_reports_readwrite() {
    in_own_process(
        concat!(module_path!(), "::written_writecopy_page_reports_readwrite"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let paging = crate::HANDLE::invalid();
            // PAGE_READONLY mapping, two pages, viewed FILE_MAP_COPY (PAGE_WRITECOPY).
            let m = CreateFileMappingA(&mut ctx, paging, 0, 0x02, 0, 0x2000, 0);
            assert!(!m.is_null());
            let view = MapViewOfFile(&mut ctx, m, 0x01, 0, 0, 0);
            assert_ne!(view, 0);
            assert_eq!(protect(&mut ctx, view, 0x2000, 0x08), 0x08);
            assert_eq!(query(&mut ctx, view), (0x08, 0x2000), "before the write");
            ctx.memory.write::<u32>(view, 0xdead_beef);
            assert_eq!(query(&mut ctx, view), (0x04, 0x1000), "written page");
            assert_eq!(query(&mut ctx, view + 0x1000).0, 0x08, "untouched page");
            assert_eq!(
                protect(&mut ctx, view, 0x1000, 0x02),
                0x04,
                "old protection"
            );
            assert_eq!(protect(&mut ctx, view, 0x1000, 0x08), 0x02);
            assert_eq!(
                query(&mut ctx, view).0,
                0x04,
                "PAGE_WRITECOPY on a written page"
            );
            assert_eq!(
                query(&mut ctx, view + 0x1000).0,
                0x08,
                "untouched page after"
            );
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));
        },
    );
}

/// An image (SEC_IMAGE) view's pages are copy-on-write: VirtualProtect turns PAGE_READWRITE into
/// PAGE_WRITECOPY and PAGE_EXECUTE_READWRITE into PAGE_EXECUTE_WRITECOPY, which any view of it
/// allows (Wine's kernel32 virtual test 4339-4360 with SEC_IMAGE: map_prot_no_write, the
/// allocation PAGE_EXECUTE_WRITECOPY; dlls/ntdll/unix/virtual.c get_vprot_flags' image case).
/// A plain mapping's FILE_MAP_COPY view still refuses PAGE_READWRITE
/// (view_protection_limits_virtualprotect).
#[test]
fn image_view_takes_readwrite_as_writecopy() {
    in_own_process(
        concat!(module_path!(), "::image_view_takes_readwrite_as_writecopy"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let root = std::env::temp_dir().join(format!("winapi-vq-img-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("temp dir");
            let mut image = b"MZ".to_vec();
            image.resize(0x2000, 0);
            std::fs::write(root.join("img.dll"), &image).expect("image file");
            std::env::set_current_dir(&root).expect("cd");
            for (i, &b) in b"img.dll\0".iter().enumerate() {
                ctx.memory.write::<u8>(0x2000 + i as u32, b);
            }
            // GENERIC_READ | GENERIC_EXECUTE, FILE_SHARE_READ, OPEN_EXISTING.
            let h = CreateFileA(
                &mut ctx,
                crate::Ptr::new(0x2000),
                0xa000_0000,
                1,
                crate::Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!h.is_null() && h != crate::HANDLE::invalid());
            // PAGE_READONLY | SEC_IMAGE.
            let m = CreateFileMappingA(&mut ctx, h, 0, 0x0100_0002, 0, 0, 0);
            assert!(!m.is_null());
            for access in [0x01, 0x04] {
                // FILE_MAP_COPY, FILE_MAP_READ
                let view = MapViewOfFile(&mut ctx, m, access, 0, 0, 0);
                assert_ne!(view, 0);
                let first = query(&mut ctx, view).0;
                assert_eq!(
                    protect(&mut ctx, view, 0x1000, 0x04),
                    first,
                    "view {access:#x}"
                );
                assert_eq!(
                    query(&mut ctx, view).0,
                    0x08,
                    "PAGE_READWRITE -> PAGE_WRITECOPY"
                );
                assert_eq!(protect(&mut ctx, view, 0x1000, 0x40), 0x08);
                assert_eq!(query(&mut ctx, view).0, 0x80, "-> PAGE_EXECUTE_WRITECOPY");
                assert_eq!(protect(&mut ctx, view, 0x1000, 0x02), 0x80);
                assert!(UnmapViewOfFile(&mut ctx, view));
            }
            assert!(CloseHandle(&mut ctx, m));
            assert!(CloseHandle(&mut ctx, h));
        },
    );
}
