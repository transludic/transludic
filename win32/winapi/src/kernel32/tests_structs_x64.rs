//! The structures that hold pointers or SIZE_Ts, in a 64-bit program's layout. Offsets and sizes
//! are those of mingw-w64's declarations (processthreadsapi.h STARTUPINFOW and
//! PROCESS_INFORMATION, sysinfoapi.h SYSTEM_INFO, winnt.h
//! SYSTEM_LOGICAL_PROCESSOR_INFORMATION, SID_AND_ATTRIBUTES, TOKEN_* and SLIST_ENTRY,
//! minwinbase.h PROCESS_HEAP_ENTRY, psapi.h PROCESS_MEMORY_COUNTERS).

use super::*;
use crate::advapi32::GetTokenInformation;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

/// A structure as the program left it before the call.
const POISON: u8 = 0xcc;
/// Where calls store their structures.
const OUT: u32 = 0x4000;
/// GetCurrentProcessToken().
const TOKEN: u32 = 0xffff_fffc;

/// A process with a PEB and a process heap, as tests_startup_child's.
fn process() -> Context {
    let mut ctx = context_with(0x800_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    crate::kernel32::lock().init_process(&mut ctx);
    ctx
}

fn poison(ctx: &mut Context, at: u32, len: u32) {
    for i in 0..len {
        ctx.memory.write::<u8>(at + i, POISON);
    }
}

/// The `len` bytes from `at` are as `poison` left them.
fn untouched(ctx: &Context, at: u32, len: u32, what: &str) {
    for i in 0..len {
        assert_eq!(ctx.memory.read::<u8>(at + i), POISON, "{what}: at +{i}");
    }
}

fn dword(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn qword(ctx: &Context, at: u32) -> u64 {
    ctx.memory.read::<u64>(at)
}

/// The 32-bit layouts stay: each structure's size, and nothing past it.
#[test]
fn layouts_32() {
    in_own_process(concat!(module_path!(), "::layouts_32"), || {
        let mut ctx = process();

        poison(&mut ctx, OUT, 64);
        GetSystemInfo(&mut ctx, OUT);
        assert_eq!(dword(&ctx, OUT + 12), 0x7ffe_ffff);
        untouched(&ctx, OUT + 36, 16, "SYSTEM_INFO");

        poison(&mut ctx, OUT, 96);
        GetStartupInfoA(&mut ctx, crate::Ptr::new(OUT));
        assert_eq!(dword(&ctx, OUT), 68);
        untouched(&ctx, OUT + 68, 16, "STARTUPINFOA");

        // MEMORYSTATUS is 32 bytes, all DWORDs.
        poison(&mut ctx, OUT, 64);
        GlobalMemoryStatus(&mut ctx, OUT);
        assert_eq!((dword(&ctx, OUT), dword(&ctx, OUT + 4)), (32, 25));
        untouched(&ctx, OUT + 32, 16, "MEMORYSTATUS");

        // TOKEN_USER: the SID follows the 8-byte SID_AND_ATTRIBUTES.
        poison(&mut ctx, OUT, 96);
        assert!(GetTokenInformation(&mut ctx, TOKEN, 1, OUT, 64, 0x3000));
        assert_eq!(dword(&ctx, OUT), OUT + 8);
        assert_eq!(dword(&ctx, 0x3000), 36);

        // InterlockedPushEntrySList: a 4-byte Next.
        let (head, entry) = (0x5000, 0x5100);
        poison(&mut ctx, head, 32);
        poison(&mut ctx, entry, 16);
        InitializeSListHead(&mut ctx, head);
        untouched(&ctx, head + 8, 8, "SLIST_HEADER");
        InterlockedPushEntrySList(&mut ctx, head, entry);
        assert_eq!(dword(&ctx, entry), 0);
        untouched(&ctx, entry + 4, 4, "SLIST_ENTRY");
    });
}

#[cfg(feature = "x64")]
mod x64 {
    use super::*;
    use crate::advapi32::GetTokenInformation_win64;
    use crate::test_util::call_win64;

    /// GetCurrentProcess().
    const PROCESS: u64 = u64::MAX;

    fn put(ctx: &mut Context, at: u32, text: &[u8]) {
        for (i, &b) in text.iter().chain(&[0]).enumerate() {
            ctx.memory.write::<u8>(at + i as u32, b);
        }
    }

    fn put_wide(ctx: &mut Context, at: u32, text: &str) {
        for (i, u) in text.encode_utf16().chain(std::iter::once(0)).enumerate() {
            ctx.memory.write::<u16>(at + 2 * i as u32, u);
        }
    }

    #[test]
    fn system_info() {
        in_own_process(concat!(module_path!(), "::system_info"), || {
            let mut ctx = process();
            poison(&mut ctx, OUT, 64);
            call_win64(&mut ctx, GetSystemInfo_win64, &[OUT.into()]);
            let top = runtime::guest_size() as u64 - 1;
            assert_eq!(dword(&ctx, OUT), 9, "PROCESSOR_ARCHITECTURE_AMD64");
            assert_eq!(dword(&ctx, OUT + 4), 0x1000);
            assert_eq!(qword(&ctx, OUT + 8), 0x1_0000);
            assert_eq!(qword(&ctx, OUT + 16), top);
            assert_eq!(qword(&ctx, OUT + 24), 1, "dwActiveProcessorMask");
            assert_eq!(dword(&ctx, OUT + 32), 1, "dwNumberOfProcessors");
            assert_eq!(dword(&ctx, OUT + 36), 8664, "PROCESSOR_AMD_X8664");
            assert_eq!(dword(&ctx, OUT + 40), 0x1_0000);
            assert_eq!(dword(&ctx, OUT + 44), 0x0303_0006, "level and revision");
            untouched(&ctx, OUT + 48, 16, "SYSTEM_INFO");

            // MEMORYSTATUSEX's virtual sizes are of the same address space.
            ctx.memory.write::<u32>(OUT, 64);
            let args = [OUT.into()];
            assert_eq!(call_win64(&mut ctx, GlobalMemoryStatusEx_win64, &args), 1);
            let total = qword(&ctx, OUT + 40);
            assert_eq!(total, top - 0x1_0000 + 1);
            assert!(qword(&ctx, OUT + 48) <= total);
        });
    }

    /// MEMORYSTATUS, 56 bytes: two DWORDs and six SIZE_Ts.
    #[test]
    fn memory_status() {
        in_own_process(concat!(module_path!(), "::memory_status"), || {
            let mut ctx = process();
            poison(&mut ctx, OUT, 72);
            call_win64(&mut ctx, GlobalMemoryStatus_win64, &[OUT.into()]);
            assert_eq!((dword(&ctx, OUT), dword(&ctx, OUT + 4)), (56, 25));
            let sizes = [0, 1, 2, 3, 4, 5].map(|i| qword(&ctx, OUT + 8 + 8 * i));
            assert_eq!(
                sizes,
                [
                    256 << 20,
                    192 << 20,
                    512 << 20,
                    384 << 20,
                    0x7ffe_0000,
                    0x6000_0000
                ]
            );
            untouched(&ctx, OUT + 56, 16, "MEMORYSTATUS");
        });
    }

    #[test]
    fn startup_info() {
        in_own_process(concat!(module_path!(), "::startup_info"), || {
            let mut ctx = process();
            let out = u64::from(OUT);
            ctx.cpu.long_mode = true;

            // No parent passed any: GetStartupInfoA reports INVALID_HANDLE_VALUE for the
            // standard handles, GetStartupInfoW leaves them.
            poison(&mut ctx, OUT, 128);
            call_win64(&mut ctx, GetStartupInfoA_win64, &[out]);
            assert_eq!(dword(&ctx, OUT), 104);
            for at in [80, 88, 96] {
                assert_eq!(qword(&ctx, OUT + at), u64::MAX, "+{at}");
            }
            untouched(&ctx, OUT + 104, 16, "STARTUPINFOA");
            poison(&mut ctx, OUT, 128);
            call_win64(&mut ctx, GetStartupInfoW_win64, &[out]);
            assert_eq!(dword(&ctx, OUT), 104);
            untouched(&ctx, OUT + 80, 40, "STARTUPINFOW");

            // A parent's 64-bit STARTUPINFOW, through the child's description of it.
            let (si, title) = (0x3000u32, 0x2000u32);
            put_wide(&mut ctx, title, "title");
            for i in 0..104 / 8 {
                ctx.memory.write::<u64>(si + 8 * i, 0);
            }
            ctx.memory.write::<u32>(si, 104);
            ctx.memory.write::<u64>(si + 24, title.into()); // lpTitle
            ctx.memory.write::<u32>(si + 32, 0x3434_3434); // dwX
            ctx.memory.write::<u32>(si + 60, 0x101); // USESTDHANDLES | USESHOWWINDOW
            ctx.memory.write::<u16>(si + 64, 5); // wShowWindow
            for (at, h) in [(80, 0x120u64), (88, 0x124), (96, 0x128)] {
                ctx.memory.write::<u64>(si + at, h);
            }
            let v = super::super::startinfo::encode(&mut ctx, si, true, 0, true);
            assert!(super::super::startinfo::seed(&mut ctx, &v, true), "{v}");
            for (what, f) in [("A", false), ("W", true)] {
                poison(&mut ctx, OUT, 128);
                let get = if f {
                    GetStartupInfoW_win64
                } else {
                    GetStartupInfoA_win64
                };
                call_win64(&mut ctx, get, &[out]);
                assert_eq!(dword(&ctx, OUT + 32), 0x3434_3434, "{what}: dwX");
                assert_eq!(dword(&ctx, OUT + 60), 0x101, "{what}: dwFlags");
                assert_eq!(dword(&ctx, OUT + 64), 5, "{what}: wShowWindow");
                for (at, h) in [(80, 0x120), (88, 0x124), (96, 0x128)] {
                    assert_eq!(qword(&ctx, OUT + at), h, "{what}: +{at}");
                }
                let title = qword(&ctx, OUT + 24);
                assert!(title != 0 && title >> 32 == 0, "{what}: {title:#x}");
                assert_eq!(ctx.memory.read::<u8>(title as u32), b't', "{what}");
                assert_eq!(qword(&ctx, OUT + 16), 0, "{what}: lpDesktop");
                untouched(&ctx, OUT + 104, 16, what);
            }
        });
    }

    /// PROCESS_INFORMATION: two HANDLEs and two DWORDs, 24 bytes; the parent's STARTUPINFO is
    /// read in the 64-bit layout.
    #[test]
    fn process_information() {
        in_own_process(concat!(module_path!(), "::process_information"), || {
            let dir = super::super::test_tmpdir::fresh_dir("winapi-w64-createprocess");
            let mut ctx = process();
            assert!(std::fs::write(dir.join("prog.exe"), b"MZ").is_ok());
            set_spawner(|_exe| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args([
                    "-c",
                    r#"case "$THESEUS_STARTUPINFO" in "2 34343434 45454545 "*) exit 7;; esac; exit 9"#,
                ]);
                Some(cmd)
            });
            let (si, name, wide, info) = (0x3000u32, 0x2800u32, 0x2c00u32, 0x2900u32);
            put(&mut ctx, name, b"prog.exe");
            put_wide(&mut ctx, wide, "prog.exe");
            for i in 0..104 / 8 {
                ctx.memory.write::<u64>(si + 8 * i, 0);
            }
            ctx.memory.write::<u32>(si, 104);
            ctx.memory.write::<u32>(si + 32, 0x3434_3434);
            ctx.memory.write::<u32>(si + 36, 0x4545_4545);
            type Entry = fn(&mut Context) -> runtime::Cont;
            let calls: [(&str, Entry, u32); 2] = [
                ("CreateProcessA", CreateProcessA_win64, name),
                ("CreateProcessW", CreateProcessW_win64, wide),
            ];
            for (what, f, line) in calls {
                poison(&mut ctx, info, 40);
                let args = [0, line.into(), 0, 0, 0, 0, 0, 0, si.into(), info.into()];
                assert_eq!(call_win64(&mut ctx, f, &args), 1, "{what}");
                let (process, thread) = (qword(&ctx, info), qword(&ctx, info + 8));
                for h in [process, thread] {
                    assert!(h != 0 && h >> 32 == 0, "{what}: {h:#x}");
                }
                let (pid, tid) = (dword(&ctx, info + 16), dword(&ctx, info + 20));
                assert!(pid != 0 && tid != 0, "{what}");
                untouched(&ctx, info + 24, 16, what);
                let args = [process, 10_000];
                assert_eq!(call_win64(&mut ctx, WaitForSingleObject_win64, &args), 0);
                let args = [process, 0x2a00];
                assert_eq!(call_win64(&mut ctx, GetExitCodeProcess_win64, &args), 1);
                assert_eq!(dword(&ctx, 0x2a00), 7, "{what}: dwX and dwY passed");
            }
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// STARTUPINFOEX.lpAttributeList is at 104.
    #[test]
    fn startup_info_ex() {
        in_own_process(concat!(module_path!(), "::startup_info_ex"), || {
            let mut ctx = process();
            let (size, list, value, si) = (0x2000u32, 0x2100u32, 0x2200u32, 0x3000u32);
            // A 64-bit program's list has its own layout: built in the mode that reads it.
            ctx.cpu.long_mode = true;
            ctx.memory.write::<u64>(size, 0x100);
            assert!(InitializeProcThreadAttributeList(
                &mut ctx, list, 1, 0, size
            ));
            ctx.memory.write::<u32>(value, 0x1234); // no process
            // PROC_THREAD_ATTRIBUTE_PARENT_PROCESS.
            assert!(UpdateProcThreadAttribute(
                &mut ctx,
                list,
                0,
                0x2_0000,
                value,
                crate::Uptr(8),
                0,
                0
            ));
            for i in 0..112 / 8 {
                ctx.memory.write::<u64>(si + 8 * i, 0);
            }
            ctx.memory.write::<u64>(si + 104, list.into());
            let check = super::super::attrlist::check_extended(&ctx, 0x8_0000, si);
            assert_eq!(check, Err(6)); // ERROR_INVALID_HANDLE
        });
    }

    #[test]
    fn logical_processors() {
        in_own_process(concat!(module_path!(), "::logical_processors"), || {
            let mut ctx = process();
            let (len, out) = (0x2000u32, OUT);
            let args = [out.into(), len.into()];
            ctx.memory.write::<u64>(len, 0xcccc_cccc_0000_0000);
            let f = GetLogicalProcessorInformation_win64;
            assert_eq!(call_win64(&mut ctx, f, &args), 0);
            assert_eq!(qword(&ctx, len), 0xcccc_cccc_0000_0060, "a DWORD: 96");
            poison(&mut ctx, out, 112);
            assert_eq!(call_win64(&mut ctx, f, &args), 1);
            // (mask, relationship): the core, the package, the NUMA node.
            for (i, relationship) in [0, 3, 1].into_iter().enumerate() {
                let at = out + 32 * i as u32;
                assert_eq!(qword(&ctx, at), 1, "entry {i}");
                assert_eq!(dword(&ctx, at + 8), relationship, "entry {i}");
                assert_eq!(qword(&ctx, at + 16), 0, "entry {i}");
                assert_eq!(qword(&ctx, at + 24), 0, "entry {i}");
            }
            untouched(&ctx, out + 96, 16, "after three entries");
        });
    }

    /// A walk of a heap with one block: the region first, then the block.
    #[test]
    fn heap_walk() {
        in_own_process(concat!(module_path!(), "::heap_walk"), || {
            let mut ctx = process();
            let heap = call_win64(&mut ctx, HeapCreate_win64, &[0, 0, 0]);
            let block = call_win64(&mut ctx, HeapAlloc_win64, &[heap, 0, 100]);
            assert_ne!(block, 0);
            let entry = OUT;
            poison(&mut ctx, entry, 56);
            ctx.memory.write::<u64>(entry, 0);
            let args = [heap, entry.into()];
            assert_eq!(call_win64(&mut ctx, HeapWalk_win64, &args), 1);
            let flags = ctx.memory.read::<u16>(entry + 14);
            assert_eq!(flags & 1, 1, "PROCESS_HEAP_REGION: {flags:#x}");
            let (first, last) = (qword(&ctx, entry + 24), qword(&ctx, entry + 32));
            for p in [qword(&ctx, entry), first, last] {
                assert!(p != 0 && p >> 32 == 0, "{p:#x}");
            }
            assert!(
                first <= block && block < last,
                "{first:#x} {block:#x} {last:#x}"
            );
            untouched(&ctx, entry + 40, 16, "PROCESS_HEAP_ENTRY");
            let mut found = false;
            for _ in 0..64 {
                if call_win64(&mut ctx, HeapWalk_win64, &args) == 0 {
                    break;
                }
                let flags = ctx.memory.read::<u16>(entry + 14);
                if flags & 4 != 0 && qword(&ctx, entry) == block {
                    assert_eq!(dword(&ctx, entry + 8), 100, "cbData");
                    found = true;
                }
            }
            assert!(found, "the block at {block:#x}");
        });
    }

    #[test]
    fn process_memory_counters() {
        in_own_process(concat!(module_path!(), "::process_memory_counters"), || {
            let mut ctx = process();
            let size = u64::from(runtime::guest_size() as u32);
            type Entry = fn(&mut Context) -> runtime::Cont;
            let calls: [(&str, Entry); 2] = [
                ("K32GetProcessMemoryInfo", K32GetProcessMemoryInfo_win64),
                (
                    "GetProcessMemoryInfo",
                    crate::psapi::GetProcessMemoryInfo_win64,
                ),
            ];
            for (what, f) in calls {
                poison(&mut ctx, OUT, 96);
                let args = [PROCESS, OUT.into(), 72];
                assert_eq!(call_win64(&mut ctx, f, &args), 1, "{what}");
                assert_eq!(qword(&ctx, OUT), 72, "{what}: cb, PageFaultCount");
                for (at, value) in [(8, size), (16, size), (24, 0), (56, size), (64, size)] {
                    assert_eq!(qword(&ctx, OUT + at), value, "{what}: +{at}");
                }
                untouched(&ctx, OUT + 72, 24, what);
                // The 32-bit size is too small.
                let args = [PROCESS, OUT.into(), 40];
                assert_eq!(call_win64(&mut ctx, f, &args), 0, "{what}");
            }
        });
    }

    #[test]
    fn token_information() {
        in_own_process(concat!(module_path!(), "::token_information"), || {
            let mut ctx = process();
            let need = 0x3000u32;
            let out = u64::from(OUT);
            // The class's information, stored; its length.
            let get = |ctx: &mut Context, class: u64| {
                poison(ctx, OUT, 256);
                let args = [TOKEN.into(), class, out, 256, need.into()];
                let ok = call_win64(ctx, GetTokenInformation_win64, &args);
                assert_eq!(ok, 1, "class {class}");
                let len = dword(ctx, need);
                untouched(ctx, OUT + len, 16, "past the information");
                len
            };
            // A SID at `at` in the buffer: its revision, 1.
            let sid = |ctx: &Context, pointer: u32, at: u32| {
                assert_eq!(qword(ctx, pointer), out + u64::from(at), "+{pointer:#x}");
                assert_eq!(ctx.memory.read::<u8>(OUT + at), 1, "SID at +{at}");
            };
            // TokenUser and TokenIntegrityLevel: one SID_AND_ATTRIBUTES, 16 bytes.
            for (class, attributes) in [(1, 0), (25, 0x60)] {
                get(&mut ctx, class);
                sid(&ctx, OUT, 16);
                assert_eq!(dword(&ctx, OUT + 8), attributes, "class {class}");
            }
            // TokenGroups: the count, then two of them from 8.
            get(&mut ctx, 2);
            assert_eq!(dword(&ctx, OUT), 2);
            sid(&ctx, OUT + 8, 40);
            assert_eq!(dword(&ctx, OUT + 16), 0xf);
            sid(&ctx, OUT + 24, 56);
            assert_eq!(dword(&ctx, OUT + 32), 7);
            // TokenOwner and TokenPrimaryGroup: a PSID.
            for class in [4, 5] {
                get(&mut ctx, class);
                sid(&ctx, OUT, 8);
            }
            // TokenDefaultDacl: a PACL (ACL_REVISION 2).
            get(&mut ctx, 6);
            assert_eq!(qword(&ctx, OUT), out + 8);
            assert_eq!(ctx.memory.read::<u8>(OUT + 8), 2);
        });
    }

    /// SLIST_ENTRY.Next is 8 bytes, the header 16.
    #[test]
    fn slist() {
        in_own_process(concat!(module_path!(), "::slist"), || {
            let mut ctx = process();
            let head = 0x5000u32;
            let [a, b, c, d, e, f] = [0, 1, 2, 3, 4, 5].map(|i| 0x5100 + 0x20 * i);
            poison(&mut ctx, head, 32);
            poison(&mut ctx, a, 6 * 0x20);
            let h = u64::from(head);
            call_win64(&mut ctx, InitializeSListHead_win64, &[h]);
            assert_eq!((qword(&ctx, head), qword(&ctx, head + 8)), (0, 0));
            untouched(&ctx, head + 16, 16, "SLIST_HEADER");

            let push = InterlockedPushEntrySList_win64;
            assert_eq!(call_win64(&mut ctx, push, &[h, a.into()]), 0);
            assert_eq!(call_win64(&mut ctx, push, &[h, b.into()]), u64::from(a));
            // c..d, then e..f, each already linked by its first entry.
            ctx.memory.write::<u64>(c, d.into());
            ctx.memory.write::<u64>(e, f.into());
            let args = [h, c.into(), d.into(), 2];
            let ex = InterlockedPushListSListEx_win64;
            assert_eq!(call_win64(&mut ctx, ex, &args), u64::from(b));
            let args = [h, e.into(), f.into(), 2];
            let list = crate::ntdll::RtlInterlockedPushListSList_win64;
            assert_eq!(call_win64(&mut ctx, list, &args), u64::from(c));

            let flush = InterlockedFlushSList_win64;
            assert_eq!(call_win64(&mut ctx, flush, &[h]), u64::from(e));
            for (entry, next) in [(e, f), (f, c), (c, d), (d, b), (b, a), (a, 0)] {
                assert_eq!(qword(&ctx, entry), u64::from(next), "Next of {entry:#x}");
                untouched(&ctx, entry + 8, 8, "SLIST_ENTRY");
            }
        });
    }

    /// *lpSize is a SIZE_T and cbSize is checked against the caller's width (mingw's
    /// processthreadsapi.h: PSIZE_T, SIZE_T; a HANDLE is 8 bytes, a GROUP_AFFINITY 16).
    #[test]
    fn proc_thread_attribute_list_sizes() {
        in_own_process(
            concat!(module_path!(), "::proc_thread_attribute_list_sizes"),
            || {
                let mut ctx = process();
                let (size, list, value) = (0x2000u32, 0x2100u32, 0x2200u32);
                // 4 slots: 24 + 4 * 24 bytes, in all 8 bytes of *lpSize.
                ctx.memory.write::<u64>(size, 0xcccc_cccc_0000_0000);
                let init = InitializeProcThreadAttributeList_win64;
                let args = [0, 4, 0, size.into()];
                assert_eq!(call_win64(&mut ctx, init, &args), 0);
                assert_eq!(qword(&ctx, size), 120);
                // A size of 4 GB and more is room enough, not its low half.
                ctx.memory.write::<u64>(size, 0x1_0000_0000);
                let args = [list.into(), 4, 0, size.into()];
                assert_eq!(call_win64(&mut ctx, init, &args), 1);
                assert_eq!(qword(&ctx, size), 120);
                let update = UpdateProcThreadAttribute_win64;
                for (attribute, bytes, want) in [
                    (0x2_0000u64, 4u64, 0), // PARENT_PROCESS
                    (0x2_0000, 8, 1),
                    (0x3_0003, 12, 0), // GROUP_AFFINITY
                    (0x3_0003, 16, 1),
                    (0x2_0002, 12, 0), // HANDLE_LIST
                    (0x2_0002, 0x1_0000_0008, 0),
                    (0x2_0002, 16, 1),
                ] {
                    let args = [list.into(), 0, attribute, value.into(), bytes, 0, 0];
                    assert_eq!(
                        call_win64(&mut ctx, update, &args),
                        want,
                        "{attribute:#x} of {bytes:#x} bytes"
                    );
                }
            },
        );
    }
}
