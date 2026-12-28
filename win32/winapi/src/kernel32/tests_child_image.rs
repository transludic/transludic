//! A CREATE_SUSPENDED child before it runs (child_image.rs): kernel32 tests loader.c
//! test_section_access 2061-2111 writes an exe with one section of each protection, starts it
//! suspended and reads its address space: NtQueryInformationProcess(ProcessBasicInformation)
//! gives its PEB, ReadProcessMemory of that its ImageBaseAddress, VirtualQueryEx of the section
//! a MEM_IMAGE page with the section's protection (td[]'s scn_page_access), ReadProcessMemory
//! the section's bytes, ProcessImageInformation its exe's characteristics (no IMAGE_FILE_DLL)
//! before and after NtUnmapViewOfSection; TerminateProcess ends it, and its handle signals.
//! SetFilePointer, which writes the file, waits on check 2075.
// provenance: wine-data dlls/kernel32/tests/loader.c test_section_access (layout, td[] and expectations)

use super::*;
use crate::test_util::{context, in_own_process};

use super::CHILD_PEB;
use super::tests_load_file::{dll_image, set32};

pub(super) const IMAGE_BASE: u32 = 0x1000_0000;
const SECTION: u32 = 0x1000;
const DATA: &[u8; 16] = b"0123456789abcdef";

/// loader.c's td[]: (section characteristics, scn_page_access).
const TD: [(u32, u32); 24] = {
    const R: u32 = 0x4000_0000;
    const W: u32 = 0x8000_0000;
    const X: u32 = 0x2000_0000;
    const INIT: u32 = 0x40;
    const UNINIT: u32 = 0x80;
    [
        (0, 0x01),
        (R, 0x02),
        (W, 0x08),
        (X, 0x10),
        (R | W, 0x08),
        (R | X, 0x20),
        (W | X, 0x80),
        (R | W | X, 0x80),
        (INIT, 0x01),
        (INIT | R, 0x02),
        (INIT | W, 0x08),
        (INIT | X, 0x10),
        (INIT | R | W, 0x08),
        (INIT | R | X, 0x20),
        (INIT | W | X, 0x80),
        (INIT | R | W | X, 0x80),
        (UNINIT, 0x01),
        (UNINIT | R, 0x02),
        (UNINIT | W, 0x08),
        (UNINIT | X, 0x10),
        (UNINIT | R | W, 0x08),
        (UNINIT | R | X, 0x20),
        (UNINIT | W | X, 0x80),
        (UNINIT | R | W | X, 0x80),
    ]
};

/// The exe test_section_access writes: headers, one page-sized section at 0x1000 with
/// `flags`, its 16 bytes of data from the file's offset 0x1000; IMAGE_FILE_DLL cleared.
pub(super) fn exe_image(flags: u32) -> Vec<u8> {
    let mut f = dll_image();
    let (fh, oh) = (0x44, 0x58);
    let sh = oh + 0xe0;
    set32(&mut f, fh + 16, 0xe0 | 0x0102 << 16); // EXECUTABLE_IMAGE | 32BIT_MACHINE
    set32(&mut f, sh + 8, DATA.len() as u32); // VirtualSize
    set32(&mut f, sh + 12, SECTION); // VirtualAddress
    set32(&mut f, sh + 16, DATA.len() as u32); // SizeOfRawData
    set32(&mut f, sh + 20, 0x1000); // PointerToRawData
    set32(&mut f, sh + 36, flags);
    for (d, s) in f.iter_mut().skip(0x1000).zip(DATA) {
        *d = *s;
    }
    f
}

/// The test's guest memory (context(): 64 KB) mapped as the runtime maps a program's: page 0 as
/// the "null page" (pe-interp main.rs), the rest as memory the test hands out.
fn map_test_memory() {
    let mut m = mappings();
    m.set_limit(0x1_0000);
    assert!(m.reserve_at("null page".into(), 0, 0x1000));
    assert!(m.reserve_at("test buffers".into(), 0x1000, 0xf000));
}

/// How many times the faked! line containing `what` was hit.
fn faked_count(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|(_, _, w, _)| w.contains(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// sh exiting 0, whatever program was asked for (the child must never run here).
fn spawner() -> Spawner {
    |_exe| {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "touch started.mark"]);
        Some(cmd)
    }
}

#[test]
fn suspended_child_address_space() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_address_space"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32childimage");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            map_test_memory();
            set_spawner(spawner());
            let h = |v: u32| crate::HANDLE::from_raw(v);
            for (i, &(flags, access)) in TD.iter().enumerate() {
                std::fs::write(dir.join("ldr.tmp"), exe_image(flags)).unwrap();
                put_a(&mut ctx, 0x2000, "ldr.tmp");
                const CREATE_SUSPENDED: u32 = 0x4;
                assert!(CreateProcessA(
                    &mut ctx,
                    0x2000,
                    0,
                    0,
                    0,
                    false,
                    CREATE_SUSPENDED,
                    0,
                    0,
                    0,
                    0x3000
                ));
                let (hp, ht) = (
                    ctx.memory.read::<u32>(0x3000),
                    ctx.memory.read::<u32>(0x3004),
                );

                // ProcessBasicInformation (PROCESS_BASIC_INFORMATION, 24 bytes).
                let pbi = 0x4000;
                assert_eq!(
                    crate::ntdll::NtQueryInformationProcess(&mut ctx, h(hp), 0, pbi, 24, 0),
                    0,
                    "{i}: ProcessBasicInformation"
                );
                let peb = ctx.memory.read::<u32>(pbi + 4);
                assert_eq!(
                    ctx.memory.read::<u32>(pbi + 16),
                    GetProcessId(&mut ctx, hp),
                    "{i}: UniqueProcessId"
                );
                // ReadProcessMemory of the PEB (sizeof(PEB) bytes): ImageBaseAddress at 8.
                let child_peb = 0x5000;
                assert!(
                    ReadProcessMemory(&mut ctx, hp, peb, child_peb, crate::Uptr(0x250), 0),
                    "{i}: ReadProcessMemory of the PEB, err {}",
                    last_error()
                );
                let hlib = ctx.memory.read::<u32>(child_peb + 8);
                assert_eq!(hlib, IMAGE_BASE, "{i}: ImageBaseAddress");

                set_last_error(0xdead_beef);
                let info = 0x6000;
                let addr = hlib + SECTION;
                assert_eq!(
                    VirtualQueryEx(&mut ctx, hp, addr, info, 28),
                    28,
                    "{i}: VirtualQuery error {}",
                    last_error()
                );
                let mbi = |off: u32| ctx.memory.read::<u32>(info + off);
                assert_eq!(mbi(0), addr, "{i}: BaseAddress");
                assert_eq!(mbi(12), 0x1000, "{i}: RegionSize");
                assert_eq!(mbi(20), access, "{i}: Protect");
                assert_eq!(mbi(4), hlib, "{i}: AllocationBase");
                assert_eq!(
                    mbi(8),
                    0x80,
                    "{i}: AllocationProtect PAGE_EXECUTE_WRITECOPY"
                );
                assert_eq!(mbi(16), 0x1000, "{i}: State MEM_COMMIT");
                assert_eq!(mbi(24), 0x100_0000, "{i}: Type SEC_IMAGE");
                if access != 0x01 {
                    let buf = 0x7000;
                    assert!(
                        ReadProcessMemory(
                            &mut ctx,
                            hp,
                            addr,
                            buf,
                            crate::Uptr(DATA.len() as u64),
                            0
                        ),
                        "{i}: ReadProcessMemory() error {}",
                        last_error()
                    );
                    for (k, &b) in DATA.iter().enumerate() {
                        assert_eq!(
                            ctx.memory.read::<u8>(buf + k as u32),
                            b,
                            "{i}: section data"
                        );
                    }
                }

                // ProcessImageInformation (SECTION_IMAGE_INFORMATION, 48 bytes), before and
                // after the image's view is unmapped.
                let image_info = 0x4100;
                for unmapped in [false, true] {
                    if unmapped {
                        assert_eq!(
                            crate::ntdll::NtUnmapViewOfSection(&mut ctx, h(hp), addr),
                            0,
                            "{i}: NtUnmapViewOfSection"
                        );
                    }
                    assert_eq!(
                        crate::ntdll::NtQueryInformationProcess(
                            &mut ctx,
                            h(hp),
                            37,
                            image_info,
                            48,
                            0
                        ),
                        0,
                        "{i}: ProcessImageInformation"
                    );
                    let characteristics = ctx.memory.read::<u16>(image_info + 28);
                    assert_eq!(characteristics & 0x2000, 0, "{i}: IMAGE_FILE_DLL");
                }

                assert!(TerminateProcess(&mut ctx, hp, 0), "{i}: TerminateProcess");
                assert_eq!(WaitForSingleObject(&mut ctx, h(hp), 3000), 0, "{i}: wait");
                assert!(CloseHandle(&mut ctx, h(ht)));
                assert!(CloseHandle(&mut ctx, h(hp)));
                std::fs::remove_file(dir.join("ldr.tmp")).unwrap();
            }
            assert!(!dir.join("started.mark").exists(), "a suspended child ran");
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Beyond loader.c: the rest of the suspended child's address space. The header page is
/// read-only image memory; memory outside the image and PEB is free (MEM_FREE, PAGE_NOACCESS,
/// up to the image); an address past the user space is ERROR_INVALID_PARAMETER; after
/// NtUnmapViewOfSection the image's addresses are free and unreadable (ERROR_PARTIAL_COPY);
/// a handle that isn't a process is ERROR_INVALID_HANDLE / STATUS_INVALID_HANDLE.
// Windows: MEMORY_BASIC_INFORMATION of free memory (AllocationBase 0, State MEM_FREE, Protect
// PAGE_NOACCESS, Type 0); Wine: dlls/ntdll/unix/virtual.c get_basic_memory_info
#[test]
fn suspended_child_regions() {
    in_own_process(concat!(module_path!(), "::suspended_child_regions"), || {
        let dir = super::test_tmpdir::fresh_dir("winapi-k32childregions");
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        map_test_memory();
        set_spawner(spawner());
        std::fs::write(dir.join("ldr.exe"), exe_image(0x4000_0040)).unwrap();
        put_a(&mut ctx, 0x2000, "ldr");
        assert!(CreateProcessA(
            &mut ctx, 0x2000, 0, 0, 0, false, 0x4, 0, 0, 0, 0x3000
        ));
        let hp = ctx.memory.read::<u32>(0x3000);
        let info = 0x6000;
        let mbi = |ctx: &runtime::Context, off: u32| ctx.memory.read::<u32>(info + off);
        // The header page and the read-only section: one read-only run of two pages.
        assert_eq!(
            VirtualQueryEx(&mut ctx, hp, IMAGE_BASE + 0x10, info, 28),
            28
        );
        assert_eq!(
            [0, 4, 12, 16, 20, 24].map(|o| mbi(&ctx, o)),
            [IMAGE_BASE, IMAGE_BASE, 0x2000, 0x1000, 0x02, 0x100_0000]
        );
        // Free memory below the image.
        assert_eq!(VirtualQueryEx(&mut ctx, hp, 0x0f00_0123, info, 28), 28);
        assert_eq!(
            [0, 4, 8, 12, 16, 20, 24].map(|o| mbi(&ctx, o)),
            [0x0f00_0000, 0, 0, 0x0100_0000, 0x1_0000, 0x01, 0]
        );
        set_last_error(0xdead_beef);
        assert_eq!(VirtualQueryEx(&mut ctx, hp, 0x8000_0000, info, 28), 0);
        assert_eq!(last_error(), 87);
        // A short buffer: ERROR_BAD_LENGTH, as VirtualQuery.
        assert_eq!(VirtualQueryEx(&mut ctx, hp, IMAGE_BASE, info, 27), 0);
        assert_eq!(last_error(), 24);
        // Unmapped: free, unreadable; unmapping again finds no view.
        let h = crate::HANDLE::from_raw(hp);
        assert_eq!(
            crate::ntdll::NtUnmapViewOfSection(&mut ctx, h, IMAGE_BASE + 0x1000),
            0
        );
        assert_eq!(VirtualQueryEx(&mut ctx, hp, IMAGE_BASE, info, 28), 28);
        assert_eq!(mbi(&ctx, 16), 0x1_0000, "MEM_FREE");
        assert!(!ReadProcessMemory(
            &mut ctx,
            hp,
            IMAGE_BASE,
            0x7000,
            crate::Uptr(4),
            0
        ));
        assert_eq!(last_error(), 299);
        assert_eq!(
            crate::ntdll::NtUnmapViewOfSection(&mut ctx, h, IMAGE_BASE),
            0xc000_0019
        );
        // ProcessBasicInformation: a larger buffer is filled, then
        // STATUS_INFO_LENGTH_MISMATCH (Wine process.c); a smaller one isn't.
        ctx.memory.write::<u32>(0x4004, 0);
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 0, 0x4000, 28, 0),
            0xc000_0004
        );
        assert_eq!(ctx.memory.read::<u32>(0x4004), CHILD_PEB, "PebBaseAddress");
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 0, 0x4000, 20, 0),
            0xc000_0004
        );
        // A NULL buffer faults; nothing is written at page 0.
        ctx.memory.write::<u32>(4, 0x5555_5555);
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 0, 0, 24, 0),
            0xc000_0005
        );
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 37, 0, 48, 0),
            0xc000_0005
        );
        // NULL and larger than 24 bytes: STATUS_INFO_LENGTH_MISMATCH, set after the fault
        // (Wine process.c ProcessBasicInformation).
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 0, 0, 28, 0),
            0xc000_0004
        );
        // A pointer into page 0 that isn't NULL: the runtime maps that page ("null page"),
        // still no buffer (Wine virtual_check_buffer_for_write; Windows MmLowestUserAddress).
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 0, 4, 24, 0),
            0xc000_0005
        );
        // ReadProcessMemory: STATUS_ACCESS_VIOLATION is ERROR_NOACCESS (998), checked before
        // the source; nothing read, *lpNumberOfBytesRead 0.
        for buf in [0, 4, 0xf000 + 0x1000] {
            ctx.memory.write::<u32>(0x5000, 0xdead);
            set_last_error(0);
            assert!(!ReadProcessMemory(
                &mut ctx,
                hp,
                CHILD_PEB,
                buf,
                crate::Uptr(16),
                0x5000
            ));
            assert_eq!(last_error(), 998, "{buf:#x}");
            assert_eq!(ctx.memory.read::<u32>(0x5000), 0, "{buf:#x}: bytes read");
        }
        // Of this process too.
        set_last_error(0);
        assert!(!ReadProcessMemory(
            &mut ctx,
            CURRENT_PROCESS_HANDLE,
            0x2000,
            4,
            crate::Uptr(16),
            0
        ));
        assert_eq!(last_error(), 998);
        assert_eq!(ctx.memory.read::<u32>(4), 0x5555_5555, "page 0 written");
        // 0 bytes need no buffer.
        assert!(ReadProcessMemory(
            &mut ctx,
            hp,
            CHILD_PEB,
            0,
            crate::Uptr(0),
            0
        ));
        // Not a process; a short buffer is ERROR_BAD_LENGTH first.
        assert_eq!(VirtualQueryEx(&mut ctx, 0x1234, IMAGE_BASE, info, 28), 0);
        assert_eq!(last_error(), 6);
        assert_eq!(VirtualQueryEx(&mut ctx, 0x1234, IMAGE_BASE, info, 27), 0);
        assert_eq!(last_error(), 24);
        assert_eq!(
            crate::ntdll::NtUnmapViewOfSection(
                &mut ctx,
                crate::HANDLE::from_raw(0x1234),
                IMAGE_BASE
            ),
            0xc000_0008
        );
        assert!(TerminateProcess(&mut ctx, hp, 0));
        assert!(!dir.join("started.mark").exists(), "a suspended child ran");
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// Wine server/mapping.c get_image_params: ImageContainsCode for an entry point or an
/// executable section (not IMAGE_SCN_CNT_CODE alone); TransferAddress = base + entry, the base
/// without one; ImageFlags ImageDynamicallyRelocated (4) for a DYNAMIC_BASE image with code or
/// relocations; LoaderFlags 0 without a CLR header. Resuming a child whose image was unmapped
/// logs a faked line (it runs its exe all the same).
#[test]
fn suspended_child_image_information() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_image_information"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32childimageinfo");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            map_test_memory();
            set_spawner(spawner());
            const OH: usize = 0x58;
            // exe_image with an entry point and data directories `dirs` (index, rva, size).
            let image = |flags: u32, entry: u32, dirs: &[(usize, u32, u32)]| {
                let mut f = exe_image(flags);
                set32(&mut f, OH + 16, entry); // AddressOfEntryPoint
                set32(&mut f, OH + 92, 16); // NumberOfRvaAndSizes
                for &(i, rva, size) in dirs {
                    set32(&mut f, OH + 96 + 8 * i, rva);
                    set32(&mut f, OH + 100 + 8 * i, size);
                }
                f
            };
            let query = |ctx: &mut runtime::Context, f: Vec<u8>| {
                std::fs::write(dir.join("ldr.exe"), f).unwrap();
                put_a(ctx, 0x2000, "ldr");
                assert!(CreateProcessA(
                    ctx, 0x2000, 0, 0, 0, false, 0x4, 0, 0, 0, 0x3000
                ));
                let hp = ctx.memory.read::<u32>(0x3000);
                let h = crate::HANDLE::from_raw(hp);
                assert_eq!(
                    crate::ntdll::NtQueryInformationProcess(ctx, h, 37, 0x4100, 48, 0),
                    0
                );
                let at = |o: u32| 0x4100 + o;
                let out = (
                    ctx.memory.read::<u32>(at(0)),
                    ctx.memory.read::<u8>(at(34)),
                    ctx.memory.read::<u8>(at(35)),
                    ctx.memory.read::<u32>(at(36)),
                );
                (hp, out)
            };
            const RX: u32 = 0x6000_0020;
            let mut check = |f: Vec<u8>, want: (u32, u8, u8, u32), what: &str| {
                let (hp, out) = query(&mut ctx, f);
                assert_eq!(out, want, "{what}");
                assert!(TerminateProcess(&mut ctx, hp, 0));
            };
            // CNT_CODE alone (read-only), no entry point: no code, so not relocatable.
            check(image(0x4000_0020, 0, &[]), (IMAGE_BASE, 0, 0, 0), "no code");
            // An executable section without SizeOfCode or an entry point: code, but ImageFlags
            // is decided before the section loop there, so not dynamically relocated.
            check(
                image(RX, 0, &[]),
                (IMAGE_BASE, 1, 0, 0),
                "exec section only",
            );
            // Relocations make it relocatable, only with both an address and a size
            // (GET_DATA_DIR).
            check(
                image(0x4000_0020, 0, &[(5, 0x1000, 8)]),
                (IMAGE_BASE, 0, 4, 0),
                "relocs",
            );
            check(
                image(0x4000_0020, 0, &[(5, 0x1000, 0)]),
                (IMAGE_BASE, 0, 0, 0),
                "reloc rva only",
            );
            // A CLR header: LoaderFlags 1 and not dynamically relocated; an address alone is none.
            let at = IMAGE_BASE + 0x1004;
            check(
                image(RX, 0x1004, &[(14, 0x1000, 0x48)]),
                (at, 1, 0, 1),
                "clr",
            );
            check(
                image(RX, 0x1004, &[(14, 0x1000, 0)]),
                (at, 1, 4, 0),
                "clr rva only",
            );
            // The exe is read at the first query, not at CreateProcess: rewritten in between,
            // the query sees the new file. (Not Windows' outcome, which maps the file at
            // CreateProcess: the faked line checked below says so.)
            std::fs::write(dir.join("ldr.exe"), image(0x4000_0020, 0, &[])).unwrap();
            put_a(&mut ctx, 0x2000, "ldr");
            assert!(CreateProcessA(
                &mut ctx, 0x2000, 0, 0, 0, false, 0x4, 0, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            let h = crate::HANDLE::from_raw(hp);
            std::fs::write(dir.join("ldr.exe"), image(RX, 0x1004, &[])).unwrap();
            assert_eq!(
                crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 37, 0x4100, 48, 0),
                0
            );
            assert_eq!(
                ctx.memory.read::<u32>(0x4100),
                IMAGE_BASE + 0x1004,
                "built lazily"
            );
            assert!(TerminateProcess(&mut ctx, hp, 0));
            // Only the image and a PEB page, read at the first query: logged.
            assert!(faked_count("a PEB page holding only ImageBaseAddress") > 0);
            // A SizeOfImage past the 32-bit user address space (0x7fff0000): no image of it
            // (logged); the handle answers as a running child's.
            let mut big = image(0x4000_0020, 0, &[]);
            set32(&mut big, OH + 56, 0x7fff_1000); // SizeOfImage
            std::fs::write(dir.join("ldr.exe"), big).unwrap();
            assert!(CreateProcessA(
                &mut ctx, 0x2000, 0, 0, 0, false, 0x4, 0, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            assert_eq!(VirtualQueryEx(&mut ctx, hp, IMAGE_BASE, 0x4100, 28), 0);
            assert!(faked_count("SizeOfImage passes the user address space") > 0);
            assert!(TerminateProcess(&mut ctx, hp, 0));
            // An executable section and an entry point: code, dynamically relocated.
            let (hp, out) = query(&mut ctx, image(RX, 0x1004, &[]));
            assert_eq!(out, (IMAGE_BASE + 0x1004, 1, 4, 0));
            // Unmapped, then resumed: logged.
            let h = crate::HANDLE::from_raw(hp);
            assert_eq!(
                crate::ntdll::NtUnmapViewOfSection(&mut ctx, h, IMAGE_BASE),
                0
            );
            let ht = ctx.memory.read::<u32>(0x3004);
            assert_eq!(ResumeThread(&mut ctx, crate::HANDLE::from_raw(ht)), 1);
            assert!(faked_count("NtUnmapViewOfSection unmapped") > 0);
            let _ = WaitForSingleObject(&mut ctx, h, 5000);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A CREATE_SUSPENDED child the host can't start at its ResumeThread: ResumeThread still
/// returns the previous count (1), the child ends at once with exit code 1, and that is logged
/// faked (Windows: CreateProcess itself would have failed).
#[test]
fn suspended_child_that_cannot_start() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_that_cannot_start"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32childnostart");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            map_test_memory();
            set_spawner(|_exe| {
                Some(std::process::Command::new(
                    "/nonexistent/winapi-k32childnostart",
                ))
            });
            std::fs::write(dir.join("ldr.exe"), exe_image(0x6000_0020)).unwrap();
            put_a(&mut ctx, 0x2000, "ldr");
            assert!(CreateProcessA(
                &mut ctx, 0x2000, 0, 0, 0, false, 0x4, 0, 0, 0, 0x3000
            ));
            let (hp, ht) = (
                ctx.memory.read::<u32>(0x3000),
                ctx.memory.read::<u32>(0x3004),
            );
            assert_eq!(ResumeThread(&mut ctx, crate::HANDLE::from_raw(ht)), 1);
            assert!(faked_count("the host can't start") > 0);
            let h = crate::HANDLE::from_raw(hp);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 3000), 0);
            assert!(GetExitCodeProcess(&mut ctx, hp, 0x5000));
            assert_eq!(ctx.memory.read::<u32>(0x5000), 1);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
