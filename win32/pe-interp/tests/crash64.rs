//! A crash before the program's entry point: in a TLS callback, on the thread that maps the
//! modules, whose report needs `winapi::program::run`'s signal stack.
#![cfg(all(target_os = "linux", target_arch = "x86_64", feature = "x64"))]

use std::process::{Command, Output};

const BASE: u64 = 0x40_0000;
/// The first section's address in the image; its bytes are at 0x200 in the file.
const SECTION: u32 = 0x1000;
const CODE: u32 = 0x1100;

/// sub rsp, 28h; xor ecx, ecx; call [GetSystemTime]; add rsp, 28h; ret
const NULL_POINTER: &[u8] = &[
    0x48, 0x83, 0xec, 0x28, 0x31, 0xc9, 0xff, 0x15, 0, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
];
/// mov rsp, 100020000h; xor ecx, ecx; jmp [GetSystemTime]
const FAR_STACK: &[u8] = &[
    0x48, 0xbc, 0, 0, 2, 0, 1, 0, 0, 0, 0x31, 0xc9, 0xff, 0x25, 0, 0, 0, 0,
];

/// A 64-bit exe with one TLS callback, at `callback`; at CODE is `code`, whose first `ff` takes
/// the import's slot as its operand.
fn exe(callback: u64, code: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8; 0x400];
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
        (8, 0x200u32),
        (12, SECTION),
        (16, 0x200),
        (20, 0x200),
        (36, 0xe000_0020),
    ] {
        put(opt + 240 + at, &v.to_le_bytes());
    }
    let at = |rva: u32| (rva - SECTION + 0x200) as usize;
    // The import descriptor: the lookup table, the name, the address table.
    for (o, v) in [(0, 0x1040u32), (12, 0x1060), (16, 0x1050)] {
        put(at(SECTION) + o, &v.to_le_bytes());
    }
    for table in [0x1040, 0x1050] {
        put(at(table), &0x1080u64.to_le_bytes());
    }
    put(at(0x1060), b"kernel32.dll");
    put(at(0x1082), b"GetSystemTime");
    // The TLS directory: no data, the index, the callbacks and what they are.
    put(at(0x10b0), &(BASE + 0x10d8).to_le_bytes());
    put(at(0x10b8), &(BASE + 0x10c8).to_le_bytes());
    put(at(0x10c8), &callback.to_le_bytes());
    let operand = code.iter().position(|&b| b == 0xff).unwrap() + 2;
    let slot = 0x1050i32 - (CODE as i32 + operand as i32 + 4);
    put(at(CODE), code);
    put(at(CODE) + operand, &slot.to_le_bytes());
    f
}

fn run(name: &str, callback: u64, code: &[u8], engine: &str) -> Output {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{engine}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("crash.exe");
    std::fs::write(&path, exe(callback, code)).unwrap();
    Command::new(env!("CARGO_BIN_EXE_pe-interp"))
        .arg(&path)
        .current_dir(&dir)
        .env("THESEUS_ENGINE64", engine)
        // Any address may be code, so that the engine is asked for one below 64 KiB.
        .env("THESEUS_INTERP_HEAP", "1")
        .env("THESEUS_HEADLESS", "1")
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .output()
        .unwrap()
}

/// A null pointer given to a function of ours: the whole report, up to the functions known only
/// by reading.
#[test]
fn a_crash_in_a_tls_callback_is_reported() {
    for engine in ["direct", "interp"] {
        let out = run("tls-callback", BASE + CODE as u64, NULL_POINTER, engine);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(101), "{engine}: {err}");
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
        let out = run("small-callback", 0x2000, NULL_POINTER, engine);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(101), "{engine}: {err}");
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
        let out = run("far-stack", BASE + CODE as u64, FAR_STACK, engine);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(101), "{engine}: {err}");
        assert!(err.contains(want), "{engine}: {err}");
    }
}
