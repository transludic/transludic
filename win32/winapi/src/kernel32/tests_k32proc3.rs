//! Wine's kernel32 conformance checks fixed on cov-k32proc3 (ticket 2422): process.c and
//! loader.c lines whose failures blocked functions the games call. A topic module of its own,
//! so new tests don't append to the shared test files.
// Expected values: Wine's dlls/kernel32/tests/loader.c and process.c (attribution only: tests).

use super::CHILD_PEB;
use super::*;
use crate::Ptr;
use crate::test_util::in_own_process;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), *b);
    }
}

fn module_file_name(ctx: &mut runtime::Context, m: u32) -> String {
    let n = GetModuleFileNameA(ctx, m, Ptr::new(0x3000), 260);
    assert_ne!(n, 0, "GetModuleFileNameA({m:#x}) err {}", last_error());
    ctx.memory.read_str(0x3000).to_ascii_lowercase()
}

/// loader.c 1536-1552: a DLL loaded through a hard link's name is the module the file's other
/// name finds (GetModuleHandle), loading it by that name loads nothing twice, and the module
/// keeps the name it was loaded by. A copy of the file (same bytes, another file) is another
/// module. (Wine: ntdll find_dll_file looks the opened file's id up, find_fileid_module.)
#[test]
fn dll_loaded_by_a_hard_link_is_one_module() {
    in_own_process(
        concat!(module_path!(), "::dll_loaded_by_a_hard_link_is_one_module"),
        || {
            let (mut ctx, dir) = super::tests_load_file::setup(
                "winapi-k32proc3-link",
                super::tests_load_file::dll_image(),
            );
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll");
            put_a(&mut ctx, 0x1100, b"1\\another-name.dll");
            put_a(&mut ctx, 0x1200, b"1\\a-copy.dll");
            if envvar::var("THESEUS_FS_OVERLAY").is_ok_and(|v| v == "1") {
                // The in-memory overlay has no hard links (CreateHardLink refuses, reported).
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            assert!(
                super::hardlink::CreateHardLinkA(&mut ctx, Ptr::new(0x1100), Ptr::new(0x1000), 0),
                "CreateHardLinkA err {}",
                last_error()
            );
            std::fs::copy(
                dir.join("1").join("winetestdll.dll"),
                dir.join("1").join("a-copy.dll"),
            )
            .unwrap();

            let m = LoadLibraryA(&mut ctx, Ptr::new(0x1100));
            assert_ne!(m, 0, "loading failed err {}", last_error());
            assert!(module_file_name(&mut ctx, m).ends_with("\\1\\another-name.dll"));
            // loader.c 1545: the file's first name finds the module.
            assert_eq!(
                GetModuleHandleA(&mut ctx, Ptr::new(0x1000)),
                m,
                "wrong module"
            );
            // 1548: LoadLibrary by it is the same module, one more reference.
            assert_eq!(
                LoadLibraryA(&mut ctx, Ptr::new(0x1000)),
                m,
                "library loaded twice"
            );
            // 1550: still named as it was first loaded.
            assert!(module_file_name(&mut ctx, m).ends_with("\\1\\another-name.dll"));

            // A copy is another file: another module.
            let c = LoadLibraryA(&mut ctx, Ptr::new(0x1200));
            assert_ne!(c, 0, "err {}", last_error());
            assert_ne!(c, m);
            assert!(FreeLibrary(&mut ctx, c));

            assert!(FreeLibrary(&mut ctx, m));
            assert!(FreeLibrary(&mut ctx, m));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(0x1000)), 0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A CREATE_SUSPENDED child of exe file "proc3.tmp" (tests_child_image's exe, entry point at
/// RVA `entry`), never started (the spawner's command would leave a mark): (process, thread).
fn suspended_child(ctx: &mut runtime::Context, dir: &std::path::Path, entry: u32) -> (u32, u32) {
    let mut image = super::tests_child_image::exe_image(0x4000_0040);
    super::tests_load_file::set32(&mut image, 0x58 + 16, entry); // AddressOfEntryPoint
    std::fs::write(dir.join("proc3.tmp"), image).unwrap();
    put_a(ctx, 0x2000, b"proc3.tmp");
    const CREATE_SUSPENDED: u32 = 0x4;
    assert!(CreateProcessA(
        ctx,
        0x2000,
        0,
        0,
        0,
        false,
        CREATE_SUSPENDED,
        0,
        0,
        0,
        0x2100
    ));
    (
        ctx.memory.read::<u32>(0x2100),
        ctx.memory.read::<u32>(0x2104),
    )
}

fn child_setup(name: &str) -> (runtime::Context, std::path::PathBuf) {
    let dir = super::test_tmpdir::fresh_dir(name);
    let ctx = crate::test_util::context();
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x1_0000);
        assert!(m.reserve_at("null page".into(), 0, 0x1000));
        assert!(m.reserve_at("test buffers".into(), 0x1000, 0xf000));
    }
    set_spawner(|_exe| {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "touch started.mark"]);
        Some(cmd)
    });
    (ctx, dir)
}

fn end_child(ctx: &mut runtime::Context, dir: &std::path::Path, hp: u32, ht: u32) {
    let h = crate::HANDLE::from_raw;
    assert!(TerminateProcess(ctx, hp, 0));
    assert_eq!(WaitForSingleObject(ctx, h(hp), 3000), 0);
    assert!(CloseHandle(ctx, h(ht)));
    assert!(CloseHandle(ctx, h(hp)));
    assert!(!dir.join("started.mark").exists(), "a suspended child ran");
    let _ = std::fs::remove_dir_all(dir);
}

const CONTEXT_ALL: u32 = 0x1_003f;

/// process.c 4008-4099 (i386): GetThreadContext(CONTEXT_ALL) of a suspended child's thread
/// succeeds, keeps ContextFlags, and gives the registers its thread starts with: Eax its entry
/// point (the exe's base + AddressOfEntryPoint), Ebx its PEB, EFlags 0x202, the x87 and SSE
/// control words 0x27f, MxCsr 0x1f80, Ecx/Edx/Esi/Edi/Ebp 0. (Wine: ntdll init_syscall_frame.)
#[test]
fn get_thread_context_of_a_suspended_child() {
    in_own_process(
        concat!(module_path!(), "::get_thread_context_of_a_suspended_child"),
        || {
            let (mut ctx, dir) = child_setup("winapi-k32proc3-ctx");
            let (hp, ht) = suspended_child(&mut ctx, &dir, 0x1004);
            let c = 0x4000;
            for o in (0..0x2cc).step_by(4) {
                ctx.memory.write::<u32>(c + o, 0xcccc_cccc);
            }
            ctx.memory.write::<u32>(c, CONTEXT_ALL);
            set_last_error(0xdead_beef);
            assert!(
                GetThreadContext(&mut ctx, ht, c),
                "GetThreadContext err {}",
                last_error()
            );
            let r = |o: u32| ctx.memory.read::<u32>(c + o);
            assert_eq!(r(0), CONTEXT_ALL, "ContextFlags");
            let base = super::tests_child_image::IMAGE_BASE;
            assert_eq!(r(0xb0), base + 0x1004, "Eax: the entry point");
            assert_eq!(r(0xa4), CHILD_PEB, "Ebx: the PEB");
            assert_eq!(r(0xc0) & !2, 0x200, "EFlags");
            for (o, what) in [
                (0xb4, "Ebp"),
                (0xac, "Ecx"),
                (0xa8, "Edx"),
                (0xa0, "Esi"),
                (0x9c, "Edi"),
            ] {
                assert_eq!(r(o), 0, "{what}");
            }
            assert_eq!(r(0x1c) as u16, 0x27f, "FloatSave.ControlWord");
            assert_eq!(
                ctx.memory.read::<u16>(c + 0xcc),
                0x27f,
                "FXSAVE ControlWord"
            );
            assert_eq!(r(0xcc + 24), 0x1f80, "MxCsr");
            // Dr0-Dr7 written (0), not left as the caller's bytes.
            assert_eq!(r(0x4), 0, "Dr0");

            // Only the parts asked for: CONTEXT_INTEGER leaves the rest as it was.
            for o in (0..0x2cc).step_by(4) {
                ctx.memory.write::<u32>(c + o, 0xcccc_cccc);
            }
            ctx.memory.write::<u32>(c, 0x1_0002);
            assert!(GetThreadContext(&mut ctx, ht, c));
            let r = |o: u32| ctx.memory.read::<u32>(c + o);
            assert_eq!(r(0xb0), base + 0x1004);
            assert_eq!(r(0x1c), 0xcccc_cccc, "FloatSave untouched");
            assert_eq!(r(0xb8), 0xcccc_cccc, "Eip untouched");

            // The process handle isn't a thread: ERROR_INVALID_HANDLE, as before.
            assert!(!GetThreadContext(&mut ctx, hp, c));
            assert_eq!(last_error(), 6);
            end_child(&mut ctx, &dir, hp, ht);
        },
    );
}

/// process.c 4109-4123: a suspended child's PEB holds the parent's SessionId, a nonzero
/// CriticalSectionTimeout and the heap sizes, the same values this process's PEB gets
/// (init_process seeds both from session::peb_seed; Wine's defaults: ntdll unix/env.c).
#[test]
fn suspended_child_peb_matches_the_parent() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_peb_matches_the_parent"),
        || {
            let (mut ctx, dir) = child_setup("winapi-k32proc3-peb");
            let (hp, ht) = suspended_child(&mut ctx, &dir, 0);
            let p = 0x5000;
            assert!(
                ReadProcessMemory(&mut ctx, hp, CHILD_PEB, p, crate::Uptr(0x250), 0),
                "err {}",
                last_error()
            );
            let r = |o: u32| ctx.memory.read::<u32>(p + o);
            assert_eq!(r(0x1d4), super::session::SESSION_ID, "SessionId");
            let timeout = ctx.memory.read::<u64>(p + 0x70) as i64;
            assert_eq!(
                timeout,
                2_592_000 * -10_000_000,
                "CriticalSectionTimeout: 30 days"
            );
            assert_eq!(r(0x78), 0x10_0000, "HeapSegmentReserve");
            assert_eq!(r(0x7c), 0x1_0000, "HeapSegmentCommit");
            assert_eq!(r(0x80), 0x1_0000, "HeapDeCommitTotalFreeThreshold");
            assert_eq!(r(0x84), 0x1000, "HeapDeCommitFreeBlockThreshold");
            // process.c 4101-4107: what the child's loader sets later is still 0.
            for (o, what) in [
                (0xc, "LdrData"),
                (0x18, "ProcessHeap"),
                (0x1c, "FastPebLock"),
                (0x40, "TlsBitmap"),
                (0xa0, "LoaderLock"),
            ] {
                assert_eq!(r(o), 0, "{what}");
            }

            // This process's own PEB gets the same fields (init_process: session::seed_peb).
            let own = 0x6000;
            super::session::seed_peb(&mut ctx.memory, own);
            for o in [0x1d4, 0x70, 0x74, 0x78, 0x7c, 0x80, 0x84] {
                let child = ctx.memory.read::<u32>(p + o);
                assert_eq!(ctx.memory.read::<u32>(own + o), child, "PEB+{o:#x}");
            }
            end_child(&mut ctx, &dir, hp, ht);
        },
    );
}

/// process.c 3989 looks CallNamedPipeA up. No pipe exists here: a name under \\.\pipe\ fails
/// with ERROR_FILE_NOT_FOUND (Wine: WaitNamedPipe of a pipe nobody created, pipe.c 3872),
/// another name with ERROR_PATH_NOT_FOUND (WaitNamedPipeW: not a pipe name); faked, logged.
#[test]
fn call_named_pipe_of_no_pipe_fails() {
    let mut ctx = crate::test_util::context();
    ctx.memory = runtime::Memory::leak_new(0x1_0000);
    put_a(&mut ctx, 0x1000, b"\\\\.\\PIPE\\winetestpipe");
    set_last_error(0);
    assert!(!CallNamedPipeA(
        &mut ctx,
        Ptr::new(0x1000),
        0x2000,
        4,
        0x2100,
        4,
        0x2200,
        100
    ));
    assert_eq!(last_error(), 2, "ERROR_FILE_NOT_FOUND");
    for (i, u) in "\\\\.\\pipe\\x".encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(0x1100 + 2 * i as u32, u);
    }
    assert!(!CallNamedPipeW(
        &mut ctx,
        Ptr::new(0x1100),
        0,
        0,
        0,
        0,
        0,
        0
    ));
    assert_eq!(last_error(), 2);
    put_a(&mut ctx, 0x1000, b"C:\\not-a-pipe");
    assert!(!CallNamedPipeA(
        &mut ctx,
        Ptr::new(0x1000),
        0,
        0,
        0,
        0,
        0,
        0
    ));
    assert_eq!(last_error(), 3, "ERROR_PATH_NOT_FOUND");
    assert!(!CallNamedPipeA(&mut ctx, Ptr::new(0), 0, 0, 0, 0, 0, 0));
    assert_eq!(last_error(), 3);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, _, w, n)| w.contains("CallNamedPipe: named pipes aren't modelled") && *n > 0)
    );
}

/// OpenProcess(GetCurrentProcessId()) gives a handle of its own that holds the access asked
/// for: VirtualAllocEx/VirtualFreeEx need PROCESS_VM_OPERATION, VirtualQueryEx
/// PROCESS_QUERY_(LIMITED_)INFORMATION, ReadProcessMemory PROCESS_VM_READ, each else
/// ERROR_ACCESS_DENIED; a refused VirtualFreeEx leaves the region for VirtualFree.
// Wine: dlls/kernel32/tests/process.c test_OpenProcess (1828-1925; win8+ for the
// QUERY_LIMITED VirtualQueryEx)
#[test]
fn open_process_of_this_process_checks_access() {
    in_own_process(
        concat!(
            module_path!(),
            "::open_process_of_this_process_checks_access"
        ),
        || {
            const ERROR_ACCESS_DENIED: u32 = 5;
            const PROCESS_VM_OPERATION: u32 = 0x8;
            const PROCESS_QUERY_INFORMATION: u32 = 0x400;
            const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
            const PROCESS_ALL_ACCESS_NT4: u32 = 0x1f_0fff;
            const MEM_RESERVE: u32 = 0x2000;
            const MEM_RELEASE: u32 = 0x8000;
            const MEM_PRIVATE: u32 = 0x2_0000;
            const PAGE_NOACCESS: u32 = 1;
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            let pid = GetCurrentProcessId(&mut ctx);
            // Buffers in committed memory (ReadProcessMemory refuses an unmapped one).
            let page = VirtualAllocEx(&mut ctx, 0xffff_ffff, 0, 0x1000, 0x3000, 4);
            assert_ne!(page, 0);
            let (buf, nread, info) = (page, page + 0x10, page + 0x100); // DWORD, SIZE_T, MBI
            let read = |ctx: &mut runtime::Context, h: u32, at: u32| {
                ctx.memory.write::<u32>(nread, 0xdead_beef);
                set_last_error(0xdead_beef);
                ReadProcessMemory(ctx, h, at, buf, crate::Uptr(4), nread)
            };

            // Without PROCESS_VM_OPERATION: no allocation; reading is allowed.
            let h = OpenProcess(
                &mut ctx,
                PROCESS_ALL_ACCESS_NT4 & !PROCESS_VM_OPERATION,
                false,
                pid,
            );
            assert_ne!(h, 0);
            assert_ne!(h, 0xffff_ffff, "a handle of its own, not the pseudo handle");
            set_last_error(0xdead_beef);
            assert_eq!(
                VirtualAllocEx(&mut ctx, h, 0, 0xfffc, MEM_RESERVE, PAGE_NOACCESS),
                0
            );
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert!(read(&mut ctx, h, buf), "error {}", last_error());
            assert_eq!(ctx.memory.read::<u32>(nread), 4);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));

            // PROCESS_VM_OPERATION alone: allocate, but neither query nor read.
            let h = OpenProcess(&mut ctx, PROCESS_VM_OPERATION, false, pid);
            assert_ne!(h, 0);
            let addr1 = VirtualAllocEx(&mut ctx, h, 0, 0xfffc, MEM_RESERVE, PAGE_NOACCESS);
            assert_ne!(addr1, 0, "error {}", last_error());
            set_last_error(0xdead_beef);
            assert_eq!(VirtualQueryEx(&mut ctx, h, addr1, info, 28), 0);
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert!(!read(&mut ctx, h, addr1));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert_eq!(ctx.memory.read::<u32>(nread), 0);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));

            // PROCESS_QUERY_INFORMATION, then PROCESS_QUERY_LIMITED_INFORMATION: query, not free.
            for access in [PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION] {
                let h = OpenProcess(&mut ctx, access, false, pid);
                assert_ne!(h, 0);
                assert_eq!(
                    VirtualQueryEx(&mut ctx, h, addr1, info, 28),
                    28,
                    "{access:#x}"
                );
                let f = |o: u32| ctx.memory.read::<u32>(info + o);
                assert_eq!(
                    [f(0), f(4), f(8), f(12), f(16), f(20), f(24)],
                    [
                        addr1,
                        addr1,
                        PAGE_NOACCESS,
                        0x1_0000,
                        MEM_RESERVE,
                        0,
                        MEM_PRIVATE
                    ],
                    "{access:#x}"
                );
                set_last_error(0xdead_beef);
                assert!(!VirtualFreeEx(&mut ctx, h, addr1, 0, MEM_RELEASE));
                assert_eq!(last_error(), ERROR_ACCESS_DENIED, "{access:#x}");
                assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
                set_last_error(0xdead_beef);
                assert!(
                    !CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)),
                    "closed once"
                );
            }
            assert!(VirtualFree(&mut ctx, Ptr::new(addr1), 0, MEM_RELEASE));
        },
    );
}

/// The access an OpenProcess handle gets: generic rights mapped to process rights and the
/// implied ones added, MAXIMUM_ALLOWED all of it.
// Wine: server/process.c process_type generic mapping and process_map_access, server/handle.c
// alloc_handle_no_access_check (MAXIMUM_ALLOWED)
#[test]
fn open_process_access_mapping() {
    use super::selfproc::map_access;
    assert_eq!(
        map_access(0x400),
        0x1400,
        "QUERY_INFORMATION brings QUERY_LIMITED"
    );
    assert_eq!(
        map_access(0x200),
        0x2200,
        "SET_INFORMATION brings SET_LIMITED"
    );
    assert_eq!(
        map_access(0x28),
        0x1028,
        "VM_OPERATION | VM_WRITE bring QUERY_LIMITED"
    );
    assert_eq!(map_access(0x8), 0x8);
    assert_eq!(
        map_access(0x0200_0000),
        0x1f_ffff,
        "MAXIMUM_ALLOWED: PROCESS_ALL_ACCESS"
    );
    assert_eq!(map_access(0x1000_0000), 0x1f_ffff, "GENERIC_ALL");
    assert_eq!(map_access(0x8000_0000), 0x2_1410, "GENERIC_READ");
    assert_eq!(map_access(0x4000_0000), 0x2_3bea, "GENERIC_WRITE");
    assert_eq!(map_access(0x2000_0000), 0x12_1001, "GENERIC_EXECUTE");
}

/// DuplicateHandle of an OpenProcess handle to this process: a new handle, with the source's
/// access under DUPLICATE_SAME_ACCESS or else the access asked for; DUPLICATE_CLOSE_SOURCE
/// closes the source.
// Wine: server/handle.c DECL_HANDLER(dup_handle) (DUPLICATE_SAME_ACCESS, DUPLICATE_CLOSE_SOURCE);
// expected values from MS docs DuplicateHandle (dwOptions) and process.c test_OpenProcess's
// access rules
#[test]
fn duplicate_of_an_open_process_handle() {
    in_own_process(
        concat!(module_path!(), "::duplicate_of_an_open_process_handle"),
        || {
            const ME: u32 = 0xffff_ffff;
            const DUPLICATE_CLOSE_SOURCE: u32 = 1;
            const DUPLICATE_SAME_ACCESS: u32 = 2;
            const MEM_RESERVE: u32 = 0x2000;
            const MEM_RELEASE: u32 = 0x8000;
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            let pid = GetCurrentProcessId(&mut ctx);
            let page = VirtualAllocEx(&mut ctx, ME, 0, 0x1000, 0x3000, 4);
            assert_ne!(page, 0);
            let (out, info) = (page, page + 0x100);
            let h = OpenProcess(&mut ctx, 0x400, false, pid); // PROCESS_QUERY_INFORMATION
            assert_ne!(h, 0);

            assert!(DuplicateHandle(
                &mut ctx,
                ME,
                h,
                ME,
                out,
                0x8,
                false,
                DUPLICATE_SAME_ACCESS
            ));
            let same = ctx.memory.read::<u32>(out);
            assert!(same != 0 && same != h && same != ME, "{same:#x}");
            assert_eq!(VirtualQueryEx(&mut ctx, same, page, info, 28), 28);
            set_last_error(0xdead_beef);
            assert_eq!(VirtualAllocEx(&mut ctx, same, 0, 0x1000, MEM_RESERVE, 1), 0);
            assert_eq!(
                last_error(),
                5,
                "the source's access, not the 0x8 asked for"
            );

            let opts = DUPLICATE_CLOSE_SOURCE;
            assert!(DuplicateHandle(&mut ctx, ME, h, ME, out, 0x8, false, opts));
            let vmop = ctx.memory.read::<u32>(out);
            let a = VirtualAllocEx(&mut ctx, vmop, 0, 0x1000, MEM_RESERVE, 1);
            assert_ne!(
                a,
                0,
                "PROCESS_VM_OPERATION, asked for: error {}",
                last_error()
            );
            assert_eq!(VirtualQueryEx(&mut ctx, vmop, page, info, 28), 0);
            assert_eq!(last_error(), 5);
            assert!(
                !CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)),
                "source closed"
            );
            for d in [same, vmop] {
                assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(d)));
            }
            assert!(VirtualFree(&mut ctx, Ptr::new(a), 0, MEM_RELEASE));
        },
    );
}

/// The calls that take a process handle and act on this process accept an OpenProcess handle
/// as they do GetCurrentProcess(); TerminateProcess needs PROCESS_TERMINATE.
// Wine: dlls/kernelbase/process.c GetProcessId, GetExitCodeProcess (STILL_ACTIVE),
// IsWow64Process, GetPriorityClass (NORMAL_PRIORITY_CLASS); server/process.c
// DECL_HANDLER(terminate_process) (PROCESS_TERMINATE, else STATUS_ACCESS_DENIED)
#[test]
fn open_process_handle_names_this_process() {
    in_own_process(
        concat!(module_path!(), "::open_process_handle_names_this_process"),
        || {
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            let pid = GetCurrentProcessId(&mut ctx);
            let page = VirtualAllocEx(&mut ctx, 0xffff_ffff, 0, 0x1000, 0x3000, 4);
            assert_ne!(page, 0);
            let h = OpenProcess(&mut ctx, 0x1000, false, pid); // QUERY_LIMITED_INFORMATION
            assert_eq!(GetProcessId(&mut ctx, h), pid);
            assert!(GetExitCodeProcess(&mut ctx, h, page));
            assert_eq!(ctx.memory.read::<u32>(page), 259, "STILL_ACTIVE");
            assert!(IsWow64Process(&mut ctx, h, page + 4));
            assert_eq!(GetPriorityClass(&mut ctx, h), 0x20);
            set_last_error(0xdead_beef);
            assert!(!TerminateProcess(&mut ctx, h, 3), "no PROCESS_TERMINATE");
            assert_eq!(last_error(), 5);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            set_last_error(0xdead_beef);
            assert_eq!(GetProcessId(&mut ctx, h), 0, "closed");
        },
    );
}
