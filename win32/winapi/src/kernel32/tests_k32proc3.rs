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
                ReadProcessMemory(&mut ctx, hp, CHILD_PEB, p, 0x250, 0),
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
