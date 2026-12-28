//! InitializeProcThreadAttributeList, UpdateProcThreadAttribute, DeleteProcThreadAttributeList
//! (they were missing: Wine's process.c test_handle_list_attribute calls
//! pInitializeProcThreadAttributeList unguarded, through a NULL pointer) and CreateProcess's
//! PROC_THREAD_ATTRIBUTE_PARENT_PROCESS check. Expected values: ported from Wine's
//! dlls/kernel32/tests/process.c test_ProcThreadAttributeList 4519-4644 (the list compared
//! byte for byte with the test's struct _PROC_THREAD_ATTRIBUTE_LIST, 4502-4517) and
//! test_parent_process_attribute 4746-4770 (a parent handle of 0xdeadbeef or NULL:
//! CreateProcess fails with ERROR_INVALID_HANDLE).

use super::*;
use crate::test_util::{context, context_with, in_own_process};

const LIST: u32 = 0x3000;
const EXPECT: u32 = 0x3200;
const SIZE: u32 = 0x2f00;
const HANDLES: u32 = 0x2e00;
const GAFF: u32 = 0x2e40;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_BAD_LENGTH: u32 = 24;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_OBJECT_NAME_EXISTS: u32 = 698;
const PARENT_PROCESS: u32 = 0x0002_0000;
const HANDLE_LIST: u32 = 0x0002_0002;
const GROUP_AFFINITY: u32 = 0x0003_0003;
const IDEAL_PROCESSOR: u32 = 0x0003_0005;
const PSEUDOCONSOLE: u32 = 0x0002_0016;

/// sizeof(struct _PROC_THREAD_ATTRIBUTE_LIST) in the test: 20 bytes, then attrs[10].
const STRUCT: u32 = 20 + 10 * 12;

fn fill(ctx: &mut runtime::Context, at: u32, len: u32, byte: u8) {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        at,
        &vec![byte; len as usize]
    ));
}

fn update(ctx: &mut runtime::Context, attr: u32, value: u32, size: u32) -> bool {
    UpdateProcThreadAttribute(ctx, LIST, 0, attr, value, crate::Uptr(size.into()), 0, 0)
}

fn expect_entry(ctx: &mut runtime::Context, i: u32, attr: u32, size: u32, value: u32) {
    let at = EXPECT + 20 + i * 12;
    ctx.memory.write::<u32>(at, attr);
    ctx.memory.write::<u32>(at + 4, size);
    ctx.memory.write::<u32>(at + 8, value);
    let count = ctx.memory.read::<u32>(EXPECT + 8);
    ctx.memory.write::<u32>(EXPECT + 8, count + 1);
    let mask = ctx.memory.read::<u32>(EXPECT);
    ctx.memory.write::<u32>(EXPECT, mask | 1 << (attr & 0xffff));
}

#[test]
fn proc_thread_attribute_list() {
    in_own_process(
        concat!(module_path!(), "::proc_thread_attribute_list"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);

            // 4534-4551: the size asked for, then an emptied list, for 0..=10 slots.
            for i in 0..=10u32 {
                let needed = 20 + i * 12;
                set_last_error(0xdead_beef);
                assert!(!InitializeProcThreadAttributeList(&mut ctx, 0, i, 0, SIZE));
                assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER, "{i}");
                assert_eq!(ctx.memory.read::<u32>(SIZE), needed, "{i}");

                fill(&mut ctx, LIST, STRUCT, 0xcc);
                assert!(InitializeProcThreadAttributeList(
                    &mut ctx, LIST, i, 0, SIZE
                ));
                assert_eq!(ctx.memory.read::<u32>(LIST), 0, "{i}: mask");
                assert_eq!(ctx.memory.read::<u32>(LIST + 4), i, "{i}: size");
                assert_eq!(ctx.memory.read::<u32>(LIST + 8), 0, "{i}: count");
                assert_eq!(ctx.memory.read::<u32>(LIST + 16), 0, "{i}: unk");
            }
            // A list shorter than its slots need is refused, and the size reported.
            ctx.memory.write::<u32>(SIZE, 20 + 2 * 12 - 1);
            assert!(!InitializeProcThreadAttributeList(
                &mut ctx, EXPECT, 2, 0, SIZE
            ));
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
            assert_eq!(ctx.memory.read::<u32>(SIZE), 20 + 2 * 12);
            ctx.memory.write::<u32>(SIZE, 20 + 10 * 12);

            // 4553-4558: what the list must look like (pad and unused slots keep 0xcc).
            fill(&mut ctx, HANDLES, 16, 0);
            fill(&mut ctx, EXPECT, STRUCT, 0xcc);
            for off in [0, 8, 16] {
                ctx.memory.write::<u32>(EXPECT + off, 0);
            }
            ctx.memory.write::<u32>(EXPECT + 4, 10);

            // 4560-4570: an unknown attribute; a parent handle of the wrong size.
            assert!(!update(&mut ctx, 0xcafe, HANDLES, 4));
            assert_eq!(last_error(), ERROR_NOT_SUPPORTED);
            assert!(!update(&mut ctx, PARENT_PROCESS, HANDLES, 2));
            assert_eq!(last_error(), ERROR_BAD_LENGTH);
            assert!(!update(&mut ctx, PARENT_PROCESS, HANDLES, 8));
            assert_eq!(last_error(), ERROR_BAD_LENGTH);

            // 4572-4583: the parent once; twice is ERROR_OBJECT_NAME_EXISTS.
            assert!(update(&mut ctx, PARENT_PROCESS, HANDLES, 4));
            expect_entry(&mut ctx, 0, PARENT_PROCESS, 4, HANDLES);
            assert!(!update(&mut ctx, PARENT_PROCESS, HANDLES, 4));
            assert_eq!(last_error(), ERROR_OBJECT_NAME_EXISTS);

            // 4585-4600: a handle list of a size that isn't whole handles; then 4 handles.
            assert!(!update(&mut ctx, HANDLE_LIST, HANDLES, 15));
            assert_eq!(last_error(), ERROR_BAD_LENGTH);
            assert!(update(&mut ctx, HANDLE_LIST, HANDLES, 16));
            expect_entry(&mut ctx, 1, HANDLE_LIST, 16, HANDLES);
            assert!(!update(&mut ctx, HANDLE_LIST, HANDLES, 16));
            assert_eq!(last_error(), ERROR_OBJECT_NAME_EXISTS);

            // 4602-4631: ideal processor, pseudo console, group affinity (12 bytes in a
            // 32-bit process).
            assert!(update(&mut ctx, IDEAL_PROCESSOR, HANDLES, 4));
            expect_entry(&mut ctx, 2, IDEAL_PROCESSOR, 4, HANDLES);
            assert!(update(&mut ctx, PSEUDOCONSOLE, HANDLES, 4));
            expect_entry(&mut ctx, 3, PSEUDOCONSOLE, 4, HANDLES);
            assert!(!update(&mut ctx, GROUP_AFFINITY, GAFF, 8));
            assert_eq!(last_error(), ERROR_BAD_LENGTH);
            assert!(update(&mut ctx, GROUP_AFFINITY, GAFF, 12));
            expect_entry(&mut ctx, 4, GROUP_AFFINITY, 12, GAFF);

            // 4641: byte for byte, over the size InitializeProcThreadAttributeList reported.
            let n = ctx.memory.read::<u32>(SIZE) as usize;
            let got = crate::guest::bytes(&ctx.memory, LIST, n).unwrap().to_vec();
            let want = crate::guest::bytes(&ctx.memory, EXPECT, n)
                .unwrap()
                .to_vec();
            assert_eq!(got, want, "mismatch");

            DeleteProcThreadAttributeList(&mut ctx, LIST);
        },
    );
}

/// A full list: ERROR_GEN_FAILURE before the attribute is looked at (Wine's order).
#[test]
fn a_full_list_is_gen_failure() {
    in_own_process(
        concat!(module_path!(), "::a_full_list_is_gen_failure"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            ctx.memory.write::<u32>(SIZE, 20 + 12);
            assert!(InitializeProcThreadAttributeList(
                &mut ctx, LIST, 1, 0, SIZE
            ));
            assert!(update(&mut ctx, PARENT_PROCESS, HANDLES, 4));
            assert!(!update(&mut ctx, HANDLE_LIST, HANDLES, 4));
            assert_eq!(last_error(), 31); // ERROR_GEN_FAILURE
            assert!(!update(&mut ctx, 0xcafe, HANDLES, 4));
            assert_eq!(last_error(), 31);
            assert_eq!(ctx.memory.read::<u32>(LIST + 8), 1);
        },
    );
}

/// 4746-4770: CreateProcess (A and W) with EXTENDED_STARTUPINFO_PRESENT and a parent process
/// handle of 0xdeadbeef or NULL fails with ERROR_INVALID_HANDLE before any child starts; the
/// current process (GetCurrentProcess(), 4730-4743) starts one. The image is looked up first
/// (Wine: dlls/kernelbase/process.c CreateProcessInternalW, then create_nt_process): a program
/// that doesn't exist is ERROR_FILE_NOT_FOUND whatever the parent attribute.
#[test]
fn create_process_checks_the_parent_attribute() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_process_checks_the_parent_attribute"
        ),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32attrparent");
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            let mut ctx = context_with(0x800_0000);
            init_state(0, 0..0);
            mappings().alloc("test: page 0".into(), 0x1000);
            lock().init_process(&mut ctx);
            set_spawner(|_exe| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", "exit 7"]);
                Some(cmd)
            });
            const SI: u32 = 0x3400;
            const CMD: u32 = 0x3500;
            const CMD_W: u32 = 0x3700;
            const NONE: u32 = 0x3540;
            const NONE_W: u32 = 0x3800;
            const INFO: u32 = 0x3600;
            const EXIT: u32 = 0x3640;
            const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
            const ERROR_FILE_NOT_FOUND: u32 = 2;
            for (at, at_w, name) in [
                (CMD, CMD_W, &b"prog.exe\0"[..]),
                (NONE, NONE_W, b"no_such_program.exe\0"),
            ] {
                for (i, &b) in name.iter().enumerate() {
                    ctx.memory.write::<u8>(at + i as u32, b);
                    ctx.memory.write::<u16>(at_w + 2 * i as u32, b.into());
                }
            }
            let create = |ctx: &mut runtime::Context, parent: u32, wide: bool, found: bool| {
                fill(ctx, SI, 72, 0);
                ctx.memory.write::<u32>(SI, 72); // cb = sizeof(STARTUPINFOEX)
                ctx.memory.write::<u32>(SI + 68, LIST);
                ctx.memory.write::<u32>(SIZE, 20 + 12);
                assert!(InitializeProcThreadAttributeList(ctx, LIST, 1, 0, SIZE));
                ctx.memory.write::<u32>(HANDLES, parent);
                assert!(update(ctx, PARENT_PROCESS, HANDLES, 4));
                set_last_error(0xdead_beef);
                let (a, w) = if found { (CMD, CMD_W) } else { (NONE, NONE_W) };
                let flags = EXTENDED_STARTUPINFO_PRESENT;
                if wide {
                    CreateProcessW(ctx, 0, w, 0, 0, true, flags, 0, 0, SI, INFO)
                } else {
                    CreateProcessA(ctx, 0, a, 0, 0, true, flags, 0, 0, SI, INFO)
                }
            };
            for wide in [false, true] {
                for parent in [0xdead_beefu32, 0] {
                    assert!(!create(&mut ctx, parent, wide, true), "{parent:#x} {wide}");
                    assert_eq!(last_error(), ERROR_INVALID_HANDLE, "{parent:#x} {wide}");
                    assert!(!create(&mut ctx, parent, wide, false), "{parent:#x} {wide}");
                    assert_eq!(last_error(), ERROR_FILE_NOT_FOUND, "{parent:#x} {wide}");
                }
                // GetCurrentProcess() is a process.
                assert!(
                    create(&mut ctx, 0xffff_ffff, wide, true),
                    "current ({wide})"
                );
                let hp = ctx.memory.read::<u32>(INFO);
                assert_eq!(
                    WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), 10_000),
                    0
                );
                assert!(GetExitCodeProcess(&mut ctx, hp, EXIT));
                assert_eq!(ctx.memory.read::<u32>(EXIT), 7, "the child ran ({wide})");
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
