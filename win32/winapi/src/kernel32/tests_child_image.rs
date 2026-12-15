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

use super::tests_load_file::{dll_image, set32};

const IMAGE_BASE: u32 = 0x1000_0000;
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
fn exe_image(flags: u32) -> Vec<u8> {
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
                // The test deletes the file only at the end; the child keeps its image anyway.
                std::fs::remove_file(dir.join("ldr.tmp")).unwrap();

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
                    ReadProcessMemory(&mut ctx, hp, peb, child_peb, 0x250, 0),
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
                        ReadProcessMemory(&mut ctx, hp, addr, buf, DATA.len() as u32, 0),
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
        assert!(!ReadProcessMemory(&mut ctx, hp, IMAGE_BASE, 0x7000, 4, 0));
        assert_eq!(last_error(), 299);
        assert_eq!(
            crate::ntdll::NtUnmapViewOfSection(&mut ctx, h, IMAGE_BASE),
            0xc000_0019
        );
        // ProcessBasicInformation needs its exact size.
        assert_eq!(
            crate::ntdll::NtQueryInformationProcess(&mut ctx, h, 0, 0x4000, 28, 0),
            0xc000_0004
        );
        // Not a process.
        assert_eq!(VirtualQueryEx(&mut ctx, 0x1234, IMAGE_BASE, info, 28), 0);
        assert_eq!(last_error(), 6);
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
