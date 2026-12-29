//! A crash before the program's entry point: in a TLS callback, on the thread that maps the
//! modules, whose report needs `winapi::program::run`'s signal stack.
#![cfg(all(target_os = "linux", target_arch = "x86_64", feature = "x64"))]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BASE: u64 = 0x40_0000;
/// The first section's address in the image; its bytes are at 0x200 in the file.
const SECTION: u32 = 0x1000;
const CODE: u32 = 0x1100;
const IAT: u32 = 0x1050;

const IMPORTS: [&[u8]; 5] = [
    b"GetSystemTime",
    b"CreateThread",
    b"WaitForSingleObject",
    b"TerminateThread",
    b"CreateMutexA",
];

// The code below calls and jumps through the import whose number is the operand.

/// sub rsp, 28h; xor ecx, ecx; call [GetSystemTime]; add rsp, 28h; ret
const NULL_POINTER: &[u8] = &[
    0x48, 0x83, 0xec, 0x28, 0x31, 0xc9, 0xff, 0x15, 0, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
];
/// mov rsp, 100020000h; xor ecx, ecx; jmp [GetSystemTime]
const FAR_STACK: &[u8] = &[
    0x48, 0xbc, 0, 0, 2, 0, 1, 0, 0, 0, 0x31, 0xc9, 0xff, 0x25, 0, 0, 0, 0,
];

/// WaitForSingleObject(CreateThread(NULL, 0, thread, NULL, 0, NULL), INFINITE); return 0. In
/// `thread`: CreateMutexA(NULL, FALSE, NULL), then what is appended here.
const ON_A_THREAD: &[u8] = &[
    0x48, 0x83, 0xec, 0x38, 0x31, 0xc9, 0x31, 0xd2, 0x4c, 0x8d, 0x05, 0x26, 0, 0, 0, 0x45, 0x31,
    0xc9, 0x4c, 0x89, 0x4c, 0x24, 0x20, 0x4c, 0x89, 0x4c, 0x24, 0x28, 0xff, 0x15, 1, 0, 0, 0, 0x48,
    0x89, 0xc1, 0x83, 0xca, 0xff, 0xff, 0x15, 2, 0, 0, 0, 0x48, 0x83, 0xc4, 0x38, 0x31, 0xc0, 0xc3,
    0x48, 0x83, 0xec, 0x28, 0x31, 0xc9, 0x31, 0xd2, 0x45, 0x31, 0xc0, 0xff, 0x15, 4, 0, 0, 0,
];
/// TerminateThread(NULL, 0); return
const REFUSED: &[u8] = &[
    0x31, 0xc9, 0x31, 0xd2, 0xff, 0x15, 3, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
];
/// xor eax, eax; mov [rax], eax; add rsp, 28h; ret
const NULL_WRITE: &[u8] = &[0x31, 0xc0, 0x89, 0x00, 0x48, 0x83, 0xc4, 0x28, 0xc3];

/// A 64-bit exe that starts at CODE, where `code` is; one TLS callback, at `callback` (0: none).
fn exe(callback: u64, code: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8; 0x600];
    let mut put = |at: usize, b: &[u8]| f[at..at + b.len()].copy_from_slice(b);
    put(0, b"MZ");
    put(0x3c, &0x40u32.to_le_bytes());
    put(0x40, b"PE");
    put(0x44, &0x8664u16.to_le_bytes());
    put(0x46, &1u16.to_le_bytes());
    put(0x54, &240u16.to_le_bytes());
    // Relocations stripped, executable, large addresses.
    put(0x56, &0x23u16.to_le_bytes());
    let opt = 0x58;
    put(opt, &0x20bu16.to_le_bytes());
    put(opt + 24, &BASE.to_le_bytes());
    for (at, v) in [
        (16, CODE),
        (32, 0x1000),
        (36, 0x200),
        (56, 0x2000),
        (60, 0x200),
        (108, 16),
        // The import and the TLS directory.
        (112 + 8, SECTION),
        (112 + 12, 40),
        (112 + 9 * 8, 0x10a0),
        (112 + 9 * 8 + 4, 40),
    ] {
        put(opt + at, &v.to_le_bytes());
    }
    put(opt + 68, &3u16.to_le_bytes()); // a console program
    put(opt + 240, b".text");
    for (at, v) in [
        (8, 0x400u32),
        (12, SECTION),
        (16, 0x400),
        (20, 0x200),
        (36, 0xe000_0020),
    ] {
        put(opt + 240 + at, &v.to_le_bytes());
    }
    let at = |rva: u32| (rva - SECTION + 0x200) as usize;
    // The import descriptor: the lookup table, the name, the address table.
    for (o, v) in [(0, 0x1200u32), (12, 0x1240), (16, IAT)] {
        put(at(SECTION) + o, &v.to_le_bytes());
    }
    put(at(0x1240), b"kernel32.dll");
    for (k, name) in IMPORTS.iter().enumerate() {
        let hint = 0x1250 + 0x20 * k as u32;
        for table in [0x1200, IAT] {
            put(at(table) + 8 * k, &u64::from(hint).to_le_bytes());
        }
        put(at(hint) + 2, name);
    }
    // The TLS directory: no data, the index, the callbacks and what they are.
    put(at(0x10b0), &(BASE + 0x10d8).to_le_bytes());
    put(at(0x10b8), &(BASE + 0x10c8).to_le_bytes());
    put(at(0x10c8), &callback.to_le_bytes());
    put(at(CODE), code);
    for i in 0..code.len().saturating_sub(5) {
        if let [0xff, 0x15 | 0x25, k, 0, 0, 0] = code[i..i + 6] {
            let end = CODE + i as u32 + 6;
            put(
                at(end) - 4,
                &((IAT + 8 * u32::from(k)).wrapping_sub(end)).to_le_bytes(),
            );
        }
    }
    f
}

/// A run that doesn't end by itself is ended after this, and its test fails.
const LIMIT: Duration = Duration::from_secs(60);

/// The program's exit code and what it wrote to stderr.
fn run(name: &str, callback: u64, code: &[u8], engine: &str) -> (Option<i32>, String) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{engine}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("crash.exe");
    std::fs::write(&path, exe(callback, code)).unwrap();
    let log = dir.join("stderr.txt");
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pe-interp"))
        .arg(&path)
        .current_dir(&dir)
        .env("THESEUS_ENGINE64", engine)
        // Any address may be code, so that the engine is asked for one below 64 KiB.
        .env("THESEUS_INTERP_HEAP", "1")
        .env("THESEUS_HEADLESS", "1")
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > LIMIT {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let err = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
    let Some(status) = status else {
        panic!("{name}, {engine}: the run did not end in {LIMIT:?}: {err}");
    };
    (status.code(), err)
}

/// A null pointer given to a function of ours: the whole report, up to the functions known only
/// by reading.
#[test]
fn a_crash_in_a_tls_callback_is_reported() {
    for engine in ["direct", "interp"] {
        let (status, err) = run("tls-callback", BASE + CODE as u64, NULL_POINTER, engine);
        assert_eq!(status, Some(101), "{engine}: {err}");
        let want = "THESEUS_FAIL {\"kind\":\"exception\",\"signal\":11,\"at\":\"our code\",\
                    \"address\":\"0x0\",\"last\":\"kernel32::GetSystemTime\"}";
        assert!(err.contains(want), "{engine}: {err}");
    }
}

/// A callback below 64 KiB, which nothing of ours can read: both engines name it. (In a debug
/// build this report needs more than the 8 KB of signal stack std gives a thread.)
#[test]
fn a_callback_at_a_small_address_is_named() {
    for (engine, want) in [
        (
            "direct",
            "\"signal\":11,\"at\":\"0x2000\",\"address\":\"0x2000\",\"last\":\"0x0\"}",
        ),
        (
            "interp",
            "INVALID at 0x2000 ([]): access violation: no code at 0x2000",
        ),
    ] {
        let (status, err) = run("small-callback", 0x2000, NULL_POINTER, engine);
        assert_eq!(status, Some(101), "{engine}: {err}");
        assert!(err.contains(want), "{engine}: {err}");
    }
}

/// One of our functions entered with rsp above 4 GiB: neither engine goes on with its lower half.
#[test]
fn a_stack_above_4_gib_is_named() {
    for (engine, want) in [
        (
            "direct",
            "kernel32::GetSystemTime called with rsp = 0x100020000: no stack there",
        ),
        (
            "interp",
            "Jmp at 0x40110c ([ff, 25, 3e, ff, ff, ff]): access violation: read of 0x100020000",
        ),
    ] {
        let (status, err) = run("far-stack", BASE + CODE as u64, FAR_STACK, engine);
        assert_eq!(status, Some(101), "{engine}: {err}");
        assert!(err.contains(want), "{engine}: {err}");
    }
}

/// A call that is refused, and a crash, on another thread than the first: the whole run ends, and
/// says what it called.
#[test]
fn a_failure_on_another_thread_ends_the_run() {
    for (engine, name, code, want) in [
        ("direct", "refused-thread", REFUSED, NOT_YET),
        ("interp", "refused-thread", REFUSED, NOT_YET),
        (
            "direct",
            "crash-thread",
            NULL_WRITE,
            "\"address\":\"0x0\",\"last\":\"kernel32::CreateMutexA\"}",
        ),
        (
            "interp",
            "crash-thread",
            NULL_WRITE,
            "([89, 00]): access violation: write to 0x0",
        ),
    ] {
        let (status, err) = run(name, 0, &[ON_A_THREAD, code].concat(), engine);
        assert_eq!(status, Some(101), "{engine}: {err}");
        for want in [
            want,
            "THESEUS_READ64 {\"count\":1,\"apis\":\"kernel32::CreateMutexA\"}",
        ] {
            assert!(err.contains(want), "{engine}: {err}");
        }
    }
}

const NOT_YET: &str = "kernel32::TerminateThread isn't possible in a 64-bit program yet";
