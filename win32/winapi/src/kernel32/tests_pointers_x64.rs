//! Handles, pointers and SIZE_T values stored through a program's pointer: 8 bytes in a 64-bit
//! program, 4 in a 32-bit one. Microsoft's "Windows Data Types"
//! (learn.microsoft.com/windows/win32/winprog/windows-data-types): HANDLE, HKEY, HMODULE,
//! HCRYPTPROV and SIZE_T are the pointer's width; DWORD and ULONG stay 32 bits. winreg.h: the
//! predefined keys are (HKEY)(ULONG_PTR)(LONG)0x8000000x.

use super::*;
use crate::Ptr;
use crate::advapi32::{
    CryptAcquireContextA, CryptCreateHash, DuplicateToken, OpenProcessToken, RegOpenKeyA,
};
use crate::test_util::in_own_process;
use runtime::Context;

/// A variable as the program left it before the call.
const POISON: u64 = 0xcccc_cccc_cccc_cccc;
/// Two 16-byte places a call stores into.
const OUT: u32 = 0x3000;
const OUT2: u32 = 0x3020;

/// A process with mappings for the low 64 KB and a process heap, in 128 MB (HeapCreate's room).
fn process() -> Context {
    const SIZE: usize = 0x800_0000;
    let mut ctx = crate::test_util::context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    ctx
}

fn put(ctx: &mut Context, at: u32, text: &str) {
    for (i, b) in text.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
}

fn put_wide(ctx: &mut Context, at: u32, text: &str) {
    for (i, u) in text.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, u);
    }
}

fn poison(ctx: &mut Context) {
    for at in [OUT, OUT + 8, OUT2, OUT2 + 8] {
        ctx.memory.write::<u64>(at, POISON);
    }
}

/// A 32-bit program's results: 4 bytes stored, the next 4 untouched.
#[test]
fn four_bytes_32() {
    in_own_process(concat!(module_path!(), "::four_bytes_32"), || {
        let mut ctx = process();
        // What a call stored at `at`: a value whose next 4 bytes are still the poison.
        let four = |ctx: &Context, at: u32, what: &str| {
            assert_eq!(ctx.memory.read::<u32>(at + 4), 0xcccc_cccc, "{what}");
            ctx.memory.read::<u32>(at)
        };

        poison(&mut ctx);
        assert_eq!(RegOpenKeyA(&mut ctx, 0x8000_0001, 0, OUT), 0);
        assert_eq!(four(&ctx, OUT, "RegOpenKeyA"), 0x8000_0001);

        poison(&mut ctx);
        assert!(CryptAcquireContextA(&mut ctx, OUT, 0, 0, 1, 0xf000_0000));
        let prov = four(&ctx, OUT, "CryptAcquireContextA");
        poison(&mut ctx);
        assert!(CryptCreateHash(&mut ctx, prov, 0x8004, 0, 0, OUT));
        four(&ctx, OUT, "CryptCreateHash");

        poison(&mut ctx);
        assert!(CreatePipe(&mut ctx, OUT, OUT2, 0, 0));
        let read = four(&ctx, OUT, "CreatePipe read");
        four(&ctx, OUT2, "CreatePipe write");
        poison(&mut ctx);
        assert!(DuplicateHandle(
            &mut ctx,
            u32::MAX,
            read,
            u32::MAX,
            OUT,
            0,
            false,
            2
        ));
        four(&ctx, OUT, "DuplicateHandle");

        poison(&mut ctx);
        assert!(OpenProcessToken(&mut ctx, u32::MAX, 0xf01ff, OUT));
        let token = four(&ctx, OUT, "OpenProcessToken");
        poison(&mut ctx);
        assert!(DuplicateToken(&mut ctx, token, 2, OUT));
        four(&ctx, OUT, "DuplicateToken");

        poison(&mut ctx);
        assert_eq!(GetProcessHeaps(&mut ctx, 1, OUT), 1);
        let heap = four(&ctx, OUT, "GetProcessHeaps");
        poison(&mut ctx);
        assert!(HeapQueryInformation(
            &mut ctx,
            heap,
            0,
            OUT2,
            crate::Uptr(4),
            OUT
        ));
        assert_eq!(four(&ctx, OUT, "HeapQueryInformation"), 4);

        poison(&mut ctx);
        assert!(GetProcessAffinityMask(&mut ctx, u32::MAX, OUT, OUT2));
        assert_eq!(four(&ctx, OUT, "affinity: process"), 1);
        assert_eq!(four(&ctx, OUT2, "affinity: system"), 1);

        poison(&mut ctx);
        assert!(ReadProcessMemory(
            &mut ctx,
            u32::MAX,
            0x4000,
            0x5000,
            crate::Uptr(16),
            OUT
        ));
        assert_eq!(four(&ctx, OUT, "ReadProcessMemory"), 16);

        poison(&mut ctx);
        put(&mut ctx, 0x4000, "C:\\w64\\a.txt");
        let name = Ptr::new(0x4000);
        assert_eq!(GetFullPathNameA(&mut ctx, name, 0x100, 0x6000, OUT), 12);
        assert_eq!(four(&ctx, OUT, "GetFullPathNameA"), 0x6007);
    });
}

#[cfg(feature = "x64")]
mod x64 {
    use super::*;
    use crate::advapi32::*;
    use crate::test_util::call_win64;

    /// HKEY_CURRENT_USER as a 64-bit program passes it.
    const HKCU: u64 = 0xffff_ffff_8000_0001;
    /// GetCurrentProcess().
    const PROCESS: u64 = u64::MAX;

    /// The 8 bytes a call stored at `at`; the 8 after them are untouched.
    fn stored(ctx: &Context, at: u32, what: &str) -> u64 {
        assert_eq!(ctx.memory.read::<u64>(at + 8), POISON, "{what}: past it");
        ctx.memory.read::<u64>(at)
    }

    /// A handle that isn't negative: stored with zeros above it.
    fn handle(ctx: &Context, at: u32, what: &str) -> u64 {
        let h = stored(ctx, at, what);
        assert!(h != 0 && h >> 32 == 0, "{what}: {h:#x}");
        h
    }

    #[test]
    fn registry_keys() {
        in_own_process(concat!(module_path!(), "::registry_keys"), || {
            let mut ctx = process();
            let (name, wide) = (0x4000u32, 0x4100u32);
            put(&mut ctx, name, "Software\\w64_pointers");
            put_wide(&mut ctx, wide, "Software\\w64_pointers");
            let (a, w, out) = (u64::from(name), u64::from(wide), u64::from(OUT));
            let sam = 0x2_0019; // KEY_READ
            type Entry = fn(&mut Context) -> runtime::Cont;
            let opened: [(&str, Entry, Vec<u64>); 6] = [
                (
                    "RegCreateKeyExW",
                    RegCreateKeyExW_win64,
                    vec![HKCU, w, 0, 0, 0, 0xf003f, 0, out, 0],
                ),
                (
                    "RegCreateKeyExA",
                    RegCreateKeyExA_win64,
                    vec![HKCU, a, 0, 0, 0, 0xf003f, 0, out, 0],
                ),
                ("RegCreateKeyA", RegCreateKeyA_win64, vec![HKCU, a, out]),
                ("RegCreateKeyW", RegCreateKeyW_win64, vec![HKCU, w, out]),
                (
                    "RegOpenKeyExA",
                    RegOpenKeyExA_win64,
                    vec![HKCU, a, 0, sam, out],
                ),
                (
                    "RegOpenKeyExW",
                    RegOpenKeyExW_win64,
                    vec![HKCU, w, 0, sam, out],
                ),
            ];
            for (what, f, args) in opened {
                poison(&mut ctx);
                assert_eq!(call_win64(&mut ctx, f, &args), 0, "{what}");
                handle(&ctx, OUT, what);
            }
            // No subkey: the predefined key itself, sign-extended.
            let itself: [(&str, Entry, Vec<u64>); 4] = [
                ("RegOpenKeyA", RegOpenKeyA_win64, vec![HKCU, 0, out]),
                ("RegOpenKeyW", RegOpenKeyW_win64, vec![HKCU, 0, out]),
                (
                    "RegOpenKeyExA",
                    RegOpenKeyExA_win64,
                    vec![HKCU, 0, 0, sam, out],
                ),
                (
                    "RegOpenKeyExW",
                    RegOpenKeyExW_win64,
                    vec![HKCU, 0, 0, sam, out],
                ),
            ];
            for (what, f, args) in itself {
                poison(&mut ctx);
                assert_eq!(call_win64(&mut ctx, f, &args), 0, "{what}");
                assert_eq!(stored(&ctx, OUT, what), HKCU, "{what}");
            }
            // A bad key: the result is a NULL handle, all of it.
            poison(&mut ctx);
            let bad = [0x1234, w, 0, sam, out];
            assert_eq!(call_win64(&mut ctx, RegOpenKeyExW_win64, &bad), 6);
            assert_eq!(stored(&ctx, OUT, "bad key"), 0);
        });
    }

    #[test]
    fn crypt_and_token_handles() {
        in_own_process(concat!(module_path!(), "::crypt_and_token_handles"), || {
            let mut ctx = process();
            let out = u64::from(OUT);
            const VERIFYCONTEXT: u64 = 0xf000_0000;
            poison(&mut ctx);
            let args = [out, 0, 0, 1, VERIFYCONTEXT]; // PROV_RSA_FULL
            assert_eq!(call_win64(&mut ctx, CryptAcquireContextA_win64, &args), 1);
            let prov = handle(&ctx, OUT, "CryptAcquireContextA");
            poison(&mut ctx);
            assert_eq!(call_win64(&mut ctx, CryptAcquireContextW_win64, &args), 1);
            handle(&ctx, OUT, "CryptAcquireContextW");

            poison(&mut ctx);
            let args = [prov, 0x8004, 0, 0, out]; // CALG_SHA1
            assert_eq!(call_win64(&mut ctx, CryptCreateHash_win64, &args), 1);
            handle(&ctx, OUT, "CryptCreateHash");

            // CRYPT_NEWKEYSET then CRYPT_DELETEKEYSET, which zeroes the handle.
            put(&mut ctx, 0x4000, "w64_pointers");
            for (flags, what) in [(8, "new"), (0x10, "delete")] {
                poison(&mut ctx);
                let args = [out, 0x4000, 0, 1, flags];
                assert_eq!(
                    call_win64(&mut ctx, CryptAcquireContextA_win64, &args),
                    1,
                    "{what}"
                );
                let h = stored(&ctx, OUT, what);
                assert_eq!((h == 0, h >> 32), (flags == 0x10, 0), "{what}: {h:#x}");
            }

            poison(&mut ctx);
            let args = [PROCESS, 0xf01ff, out];
            assert_eq!(call_win64(&mut ctx, OpenProcessToken_win64, &args), 1);
            let token = handle(&ctx, OUT, "OpenProcessToken");
            poison(&mut ctx);
            let args = [token, 2, out]; // SecurityImpersonation
            assert_eq!(call_win64(&mut ctx, DuplicateToken_win64, &args), 1);
            handle(&ctx, OUT, "DuplicateToken");
            assert_eq!(call_win64(&mut ctx, ImpersonateSelf_win64, &[2]), 1);
            poison(&mut ctx);
            let args = [u64::MAX - 1, 0xf01ff, 0, out]; // GetCurrentThread()
            assert_eq!(call_win64(&mut ctx, OpenThreadToken_win64, &args), 1);
            handle(&ctx, OUT, "OpenThreadToken");
        });
    }

    /// Each of DuplicateHandle's ways to a duplicate, and CreatePipe.
    #[test]
    fn duplicates_and_pipes() {
        in_own_process(concat!(module_path!(), "::duplicates_and_pipes"), || {
            let mut ctx = process();
            let out = u64::from(OUT);
            poison(&mut ctx);
            let args = [out, u64::from(OUT2), 0, 0];
            assert_eq!(call_win64(&mut ctx, CreatePipe_win64, &args), 1);
            let read = handle(&ctx, OUT, "CreatePipe read");
            handle(&ctx, OUT2, "CreatePipe write");

            let mutex = call_win64(&mut ctx, CreateMutexA_win64, &[0, 0, 0]);
            let duplicate = |ctx: &mut Context, source: u64, options: u64, what: &str| {
                poison(ctx);
                // SYNCHRONIZE, used without DUPLICATE_SAME_ACCESS.
                let args = [PROCESS, source, PROCESS, out, 0x10_0000, 0, options];
                assert_eq!(call_win64(ctx, DuplicateHandle_win64, &args), 1, "{what}");
                handle(ctx, OUT, what)
            };
            let process = duplicate(&mut ctx, PROCESS, 2, "of GetCurrentProcess()");
            duplicate(&mut ctx, process, 2, "of a process handle");
            duplicate(&mut ctx, mutex, 0, "with less access");
            duplicate(&mut ctx, read, 2, "of a pipe end");
        });
    }

    /// HANDLE and HMODULE arrays: 8-byte elements.
    #[test]
    fn stored_arrays() {
        in_own_process(concat!(module_path!(), "::stored_arrays"), || {
            let mut ctx = process();
            // Two modules at least, so that an element's stride shows.
            for dll in ["advapi32.dll", "user32.dll"] {
                crate::kernel32::register_export(dll, "Test", 0x100);
                put(&mut ctx, 0x4000, dll);
                assert_ne!(LoadLibraryA(&mut ctx, Ptr::new(0x4000)), 0, "{dll}");
            }

            let second = call_win64(&mut ctx, HeapCreate_win64, &[0, 0, 0]);
            let first = call_win64(&mut ctx, GetProcessHeap_win64, &[]);
            let list = 0x5000u32;
            for i in 0..3 {
                ctx.memory.write::<u64>(list + 8 * i, POISON);
            }
            let args = [3, u64::from(list)];
            assert_eq!(call_win64(&mut ctx, GetProcessHeaps_win64, &args), 2);
            assert_eq!(ctx.memory.read::<u64>(list), first);
            assert_eq!(ctx.memory.read::<u64>(list + 8), second);
            assert_eq!(ctx.memory.read::<u64>(list + 16), POISON);

            // *lpcbNeeded is a DWORD, 8 bytes per module.
            type Entry = fn(&mut Context) -> runtime::Cont;
            let enumerate: [(&str, Entry); 2] = [
                ("K32EnumProcessModules", K32EnumProcessModules_win64),
                ("EnumProcessModules", crate::psapi::EnumProcessModules_win64),
            ];
            for (what, f) in enumerate {
                poison(&mut ctx);
                let args = [PROCESS, 0, 0, u64::from(OUT)];
                assert_eq!(call_win64(&mut ctx, f, &args), 1, "{what}");
                assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0xcccc_cccc, "{what}");
                let needed = ctx.memory.read::<u32>(OUT);
                assert!(needed >= 16 && needed % 8 == 0, "{what}: {needed}");
                for i in 0..=needed / 8 {
                    ctx.memory.write::<u64>(list + 8 * i, POISON);
                }
                let args = [PROCESS, u64::from(list), needed.into(), u64::from(OUT)];
                assert_eq!(call_win64(&mut ctx, f, &args), 1, "{what}");
                for i in 0..needed / 8 {
                    let module = ctx.memory.read::<u64>(list + 8 * i);
                    assert!(module != 0 && module >> 32 == 0, "{what} {i}: {module:#x}");
                }
                assert_eq!(ctx.memory.read::<u64>(list + needed), POISON, "{what}");
            }
        });
    }

    /// A HANDLE array that is read has 8-byte elements: read at 4-byte steps the second element
    /// would be the first one's upper half.
    #[test]
    fn waited_arrays() {
        in_own_process(concat!(module_path!(), "::waited_arrays"), || {
            let mut ctx = process();
            let unset = call_win64(&mut ctx, CreateEventA_win64, &[0, 1, 0, 0]);
            let set = call_win64(&mut ctx, CreateEventA_win64, &[0, 1, 1, 0]);
            let array = 0x5000u32;
            ctx.memory.write::<u64>(array, unset);
            ctx.memory.write::<u64>(array + 8, set);
            let at = u64::from(array);
            type Entry = fn(&mut Context) -> runtime::Cont;
            let waits: [(&str, Entry, Vec<u64>); 3] = [
                (
                    "WaitForMultipleObjects",
                    WaitForMultipleObjects_win64,
                    vec![2, at, 0, 0],
                ),
                (
                    "WaitForMultipleObjectsEx",
                    WaitForMultipleObjectsEx_win64,
                    vec![2, at, 0, 0, 0],
                ),
                (
                    "MsgWaitForMultipleObjects",
                    crate::user32::MsgWaitForMultipleObjects_win64,
                    vec![2, at, 0, 0, 0],
                ),
            ];
            for (what, f, args) in waits {
                assert_eq!(call_win64(&mut ctx, f, &args) as u32, 1, "{what}");
            }
        });
    }

    /// PSIZE_T, PDWORD_PTR and LPSTR* results.
    #[test]
    fn sizes_and_pointers() {
        in_own_process(concat!(module_path!(), "::sizes_and_pointers"), || {
            let mut ctx = process();
            let (out, out2) = (u64::from(OUT), u64::from(OUT2));

            let heap = call_win64(&mut ctx, GetProcessHeap_win64, &[]);
            poison(&mut ctx);
            let args = [heap, 0, out2, 4, out];
            assert_eq!(call_win64(&mut ctx, HeapQueryInformation_win64, &args), 1);
            assert_eq!(stored(&ctx, OUT, "HeapQueryInformation"), 4);
            // The information itself is a ULONG.
            assert_eq!(ctx.memory.read::<u32>(OUT2 + 4), 0xcccc_cccc);
            // A SIZE_T of 4 GB is room enough, not 0 bytes.
            let args = [heap, 0, out2, 0x1_0000_0000, out];
            assert_eq!(call_win64(&mut ctx, HeapQueryInformation_win64, &args), 1);

            poison(&mut ctx);
            let args = [PROCESS, out, out2];
            assert_eq!(call_win64(&mut ctx, GetProcessAffinityMask_win64, &args), 1);
            assert_eq!(stored(&ctx, OUT, "affinity: process"), 1);
            assert_eq!(stored(&ctx, OUT2, "affinity: system"), 1);

            // Read, a source that isn't mapped, a buffer that isn't: the count each time.
            // (The source is in the heap: nothing below 64 KB can be read, tests_low_pointers.rs.)
            for (source, buffer, ok, count, what) in [
                (0x21_0000, 0x5000, 1, 16, "read"),
                (0x18_0000, 0x5000, 0, 0, "bad source"),
                (0x21_0000, 0x18_0000, 0, 0, "bad buffer"),
            ] {
                poison(&mut ctx);
                let args = [PROCESS, source, buffer, 16, out];
                let got = call_win64(&mut ctx, ReadProcessMemory_win64, &args);
                assert_eq!(got, ok, "{what}");
                assert_eq!(stored(&ctx, OUT, what), count, "{what}");
            }
            // A SIZE_T of 4 GB and 16 bytes is refused, not read as 16 bytes.
            poison(&mut ctx);
            let args = [PROCESS, 0x21_0000, 0x5000, 0x1_0000_0010, out];
            assert_eq!(call_win64(&mut ctx, ReadProcessMemory_win64, &args), 0);
            assert_eq!(stored(&ctx, OUT, "4 GB"), 0);

            // The file part: a pointer into the buffer, NULL after a trailing backslash.
            let (name, wide, buffer) = (0x4000u32, 0x4100u32, 0x6000u64);
            put(&mut ctx, name, "C:\\w64\\a.txt");
            put_wide(&mut ctx, wide, "C:\\w64\\a.txt");
            let full: [(&str, u64, u64); 2] = [("A", name.into(), 7), ("W", wide.into(), 14)];
            for (what, name, part) in full {
                poison(&mut ctx);
                let f = if what == "A" {
                    GetFullPathNameA_win64
                } else {
                    GetFullPathNameW_win64
                };
                let args = [name, 0x100, buffer, out];
                assert_eq!(call_win64(&mut ctx, f, &args), 12, "{what}");
                assert_eq!(stored(&ctx, OUT, what), buffer + part, "{what}");
            }
            put(&mut ctx, name, "C:\\w64\\");
            poison(&mut ctx);
            let args = [name.into(), 0x100, buffer, out];
            call_win64(&mut ctx, GetFullPathNameA_win64, &args);
            assert_eq!(stored(&ctx, OUT, "no file part"), 0);

            let dir = super::super::test_tmpdir::fresh_dir("winapi-w64-pointers");
            assert!(std::fs::write(dir.join("w64part.tmp"), b"x").is_ok());
            put(&mut ctx, name, "w64part.tmp");
            put_wide(&mut ctx, wide, "w64part.tmp");
            for (what, name, unit) in [("A", name, 1), ("W", wide, 2)] {
                poison(&mut ctx);
                let f = if what == "A" {
                    SearchPathA_win64
                } else {
                    SearchPathW_win64
                };
                let args = [0, name.into(), 0, 0x200, buffer, out];
                let len = call_win64(&mut ctx, f, &args);
                assert!(len > 11, "{what}");
                let part = buffer + (len - 11) * unit;
                assert_eq!(stored(&ctx, OUT, what), part, "SearchPath{what}");
            }
            let _ = std::fs::remove_dir_all(dir);
        });
    }
}
