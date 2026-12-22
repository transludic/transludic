//! The C runtime's block of inherited descriptors, STARTUPINFO.lpReserved2/cbReserved2, from a
//! CreateProcess to its child (startinfo.rs, startinfo_block.rs; issue 2737).
//!
//! Expected values:
//! - Wine's dlls/kernelbase/process.c create_process_params (runtimeW: the block goes into the
//!   child's RuntimeInfo whatever bInheritHandles is) and GetStartupInfoW,
//!   dlls/kernel32/kernel_main.c copy_startup_info (cbReserved2 is RuntimeInfo.MaximumLength and
//!   lpReserved2 its Buffer, NULL for a length of 0), dlls/ntdll/unix/env.c (the child's
//!   RuntimeInfo: Length and MaximumLength both the byte count), dlls/ntdll/env.c
//!   append_unicode_string (nothing is copied for a length of 0);
//! - Wine's dlls/msvcrt/tests/file.c test_file_inherit_child 1636-1660 (the child reads the
//!   count and the handles from GetStartupInfoA's lpReserved2; a descriptor's handle there is
//!   the value its parent wrote) and test_file_inherit 1927-1941 (a descriptor 1 whose handle is
//!   INVALID_HANDLE_VALUE, NULL or 0xdeadbeef: the child's stdout is its standard handle);
//! - Microsoft's VC 7.1 static runtime, run as the child under Wine 12 with hand-made blocks
//!   whose handles named nothing in the child: with flags 0x01 or 0x41 descriptor 1 is
//!   GetStdHandle(STD_OUTPUT_HANDLE) and descriptor 3 stays closed; with flags 0x09 (open, pipe)
//!   the runtime takes the value unchecked (_get_osfhandle returns it) and printf fails; a count
//!   past what cbReserved2 holds is trusted (handles are read past the block's end). The same
//!   runtime started without a block, its standard output a value that names nothing
//!   (STARTF_USESTDHANDLES, hStdOutput 0xdead0, bInheritHandles TRUE): GetStartupInfo's
//!   hStdOutput and GetStdHandle are that value, GetFileType of it is 0 with
//!   ERROR_INVALID_HANDLE, descriptor 1 has no handle (_get_osfhandle -1, _write EBADF) and
//!   WriteFile to the value fails with ERROR_INVALID_HANDLE.
//!
//! Every test runs in its own process: the startup information and the handle table are the
//! process's.

use super::*;
use crate::Ptr;
use crate::kernel32;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const STARTF_USESHOWWINDOW: u32 = 0x1;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
const INVALID_HANDLE_VALUE: u32 = u32::MAX;
const FILE_TYPE_UNKNOWN: u32 = 0;
const FILE_TYPE_CHAR: u32 = 2;
const ERROR_INVALID_HANDLE: u32 = 6;
const SENTINEL: u32 = 12_345_678;
const GENERIC_RW: u32 = 0xc000_0000;
/// A descriptor's flags (Wine: dlls/msvcrt/file.c WX_OPEN, WX_PIPE, WX_TTY).
const FOPEN: u8 = 0x01;
const FPIPE: u8 = 0x08;
const FDEV: u8 = 0x40;

const STARTF_USESTDHANDLES: u32 = 0x100;
const STD_KEPT: &str = "CreateProcess with bInheritHandles: the child's standard handles keep the parent's values, which name nothing in the child (a child shares no handles)";
const NOT_INHERITED: &str = "CreateProcess STARTUPINFO.lpReserved2: the handles in the C runtime's block of inherited descriptors aren't inherited (a child shares no handles); the child gets the block as it is and those values stay invalid handles there, so its C runtime opens 0, 1 and 2 on its own standard handles and output meant for the parent's file or pipe doesn't reach it";
const UNREADABLE: &str = "CreateProcess STARTUPINFO.lpReserved2 that can't be read for cbReserved2 bytes: the child is started without the block (Wine faults in the parent, copying it)";

fn process() -> Context {
    let mut ctx = context_with(0x800_0000);
    kernel32::init_state(0, 0..0);
    kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    kernel32::lock().init_process(&mut ctx);
    ctx
}

/// `size` bytes of the process heap, zeroed.
fn scratch(ctx: &mut Context, size: u32) -> u32 {
    let at = kernel32::lock().process_heap.alloc(&mut ctx.memory, size);
    assert!(crate::guest::fill(&mut ctx.memory, at, size as usize, 0));
    at
}

/// Leaves freed memory that isn't zeros in the process heap for the next allocations of about
/// `size` bytes, so that a check of the zeros after a block doesn't pass by a fresh heap's luck.
fn dirty_heap(ctx: &mut Context, size: u32) {
    let blocks: Vec<u32> = (0..16)
        .map(|_| {
            let at = kernel32::lock().process_heap.alloc(&mut ctx.memory, size);
            assert!(crate::guest::fill(&mut ctx.memory, at, size as usize, 0xcc));
            at
        })
        .collect();
    for at in blocks.into_iter().step_by(2) {
        kernel32::lock().process_heap.free(&mut ctx.memory, at);
    }
}

fn put(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let at = scratch(ctx, bytes.len() as u32 + 1);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, bytes));
    at
}

fn u32_at(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn logged(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, _, w, _)| *w == what)
}

/// A block as a parent's C runtime builds it (Wine: dlls/msvcrt/tests/file.c
/// create_io_inherit_block 1705-1723): the count, a flag byte each, then the handles.
fn block(descriptors: &[(u8, u32)]) -> Vec<u8> {
    let mut b = (descriptors.len() as u32).to_le_bytes().to_vec();
    b.extend(descriptors.iter().map(|d| d.0));
    b.extend(descriptors.iter().flat_map(|d| d.1.to_le_bytes()));
    b
}

/// A STARTUPINFOA with wShowWindow 1, cbReserved2 `cb` and lpReserved2 `block`: its address.
fn startup(ctx: &mut Context, cb: u16, block: u32) -> u32 {
    let si = scratch(ctx, 68);
    ctx.memory.write::<u32>(si, 68);
    ctx.memory.write::<u32>(si + 44, STARTF_USESHOWWINDOW);
    ctx.memory.write::<u16>(si + 48, 1);
    ctx.memory.write::<u16>(si + 50, cb);
    ctx.memory.write::<u32>(si + 52, block);
    si
}

/// A STARTUPINFOA whose block is `bytes`.
fn startup_with(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let at = put(ctx, bytes);
    startup(ctx, bytes.len() as u16, at)
}

/// The child's GetStartupInfoA and GetStartupInfoW: (cbReserved2, lpReserved2) of each.
fn reserved2(ctx: &mut Context) -> [(u16, u32); 2] {
    let out = scratch(ctx, 2 * 68);
    GetStartupInfoA(ctx, Ptr::new(out));
    GetStartupInfoW(ctx, out + 68);
    for o in [out, out + 68] {
        assert_eq!(ctx.memory.read::<u16>(o + 48), 1, "wShowWindow");
    }
    [out, out + 68].map(|o| (ctx.memory.read::<u16>(o + 50), u32_at(ctx, o + 52)))
}

/// The PEB's ProcessParameters->RuntimeInfo: Length, MaximumLength, Buffer (Wine:
/// include/winternl.h RTL_USER_PROCESS_PARAMETERS, at 136).
fn runtime_info(ctx: &Context) -> (u16, u16, u32) {
    let peb = u32_at(ctx, ctx.cpu.regs.fs_base + 0x30);
    let params = u32_at(ctx, peb + 0x10);
    (
        ctx.memory.read::<u16>(params + 136),
        ctx.memory.read::<u16>(params + 138),
        u32_at(ctx, params + 140),
    )
}

fn guest_bytes(ctx: &Context, at: u32, len: usize) -> Vec<u8> {
    crate::guest::bytes(&ctx.memory, at, len).unwrap().to_vec()
}

/// GetFileType after SetLastError(12345678): (type, last error).
fn file_type(ctx: &mut Context, h: u32) -> (u32, u32) {
    set_last_error(SENTINEL);
    let t = GetFileType(ctx, h);
    (t, last_error())
}

fn create_file(ctx: &mut Context, name: &str) -> u32 {
    let at = put(ctx, name.as_bytes());
    let h = CreateFileA(
        ctx,
        Ptr::new(at),
        GENERIC_RW,
        3,
        Ptr::new(0),
        Ok(CreationDisposition::CREATE_ALWAYS),
        0,
        0,
    )
    .to_raw();
    assert_ne!(h, INVALID_HANDLE_VALUE, "CreateFileA({name})");
    h
}

/// WriteFile of `text` to `h` after SetLastError(12345678): (result, last error).
fn write(ctx: &mut Context, h: u32, text: &[u8]) -> (u32, u32) {
    let at = put(ctx, text);
    let written = scratch(ctx, 4);
    set_last_error(SENTINEL);
    let ok = WriteFile(
        ctx,
        h,
        Ptr::new(at),
        text.len() as u32,
        Ptr::new(written),
        Ptr::new(0),
    );
    (ok, last_error())
}

/// What a C runtime's start makes of the block GetStartupInfoA reports: the handle of each of
/// its descriptors, None for one without a handle (Wine: dlls/msvcrt/file.c msvcrt_init_io: a
/// block of at least 4 bytes; at most (cbReserved2 - 4) / 5 descriptors; one is taken if it's
/// flagged open and GetFileType of its handle isn't FILE_TYPE_UNKNOWN; 0, 1 and 2 not taken
/// are GetStdHandle's, or have no handle (MSVCRT_NO_CONSOLE) when GetFileType of that is
/// FILE_TYPE_UNKNOWN). With `microsoft`, the VC 7.1 runtime's two differences (this file's
/// comment): the count isn't bounded by cbReserved2, and a descriptor flagged open and pipe is
/// taken without GetFileType.
fn runtime_start(ctx: &mut Context, microsoft: bool) -> Vec<Option<u32>> {
    let [(cb, lp), _] = reserved2(ctx);
    let mut fds = vec![None; 3];
    if cb >= 4 && lp != 0 {
        let count = u32_at(ctx, lp);
        let taken = if microsoft {
            count.min(2048)
        } else {
            count.min((u32::from(cb) - 4) / 5).min(2048)
        };
        for i in 0..taken {
            let flags = ctx.memory.read::<u8>(lp + 4 + i);
            let h = u32_at(ctx, lp + 4 + count + 4 * i);
            let unchecked = microsoft && flags & FPIPE != 0;
            let take =
                flags & FOPEN != 0 && (unchecked || GetFileType(ctx, h) != FILE_TYPE_UNKNOWN);
            if fds.len() <= i as usize {
                fds.resize(i as usize + 1, None);
            }
            fds[i as usize] = take.then_some(h);
        }
    }
    for (fd, std) in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .enumerate()
    {
        if fds[fd].is_none_or(|h| h == INVALID_HANDLE_VALUE) {
            let h = GetStdHandle(ctx, std);
            fds[fd] = (GetFileType(ctx, h) != FILE_TYPE_UNKNOWN).then_some(h);
        }
    }
    fds
}

/// The block reaches the child's GetStartupInfoA, GetStartupInfoW and RuntimeInfo as it is, with
/// and without bInheritHandles (Wine: create_process_params copies it whatever bInheritHandles
/// is); GetStartupInfoW reads the parameters as they are now, GetStartupInfoA its copy from the
/// process's start (Wine: GetStartupInfoW; kernel_main.c copy_startup_info).
#[test]
fn the_block_reaches_the_child_as_it_is() {
    in_own_process(
        concat!(module_path!(), "::the_block_reaches_the_child_as_it_is"),
        || {
            let mut ctx = process();
            // msvcrt/tests/file.c create_io_inherit_block's shape, handles that name nothing.
            let bytes = block(&[(FOPEN, 0x1081), (FOPEN | 0x80, 0x1082)]);
            assert_eq!(bytes.len(), 14);
            let si = startup_with(&mut ctx, &bytes);
            for inherit in [true, false] {
                let v = super::startinfo::encode(&mut ctx, si, false, 0, inherit);
                assert!(super::startinfo::seed(&mut ctx, &v, false), "{v}");
                let [a, w] = reserved2(&mut ctx);
                assert_eq!(a.0, 14, "GetStartupInfoA cbReserved2 (inherit {inherit})");
                assert_eq!(a, w, "GetStartupInfoW reports the same block");
                assert_ne!(a.1, 0, "lpReserved2");
                assert_eq!(guest_bytes(&ctx, a.1, 14), bytes, "the bytes, as they were");
                assert_eq!(runtime_info(&ctx), (14, 14, a.1), "RuntimeInfo");
            }
            // The parent's own startup information isn't the child's: the copy is another.
            let [(_, lp), _] = reserved2(&mut ctx);
            assert_ne!(lp, u32_at(&ctx, si + 52));
            // A program that empties RuntimeInfo: GetStartupInfoW reports no block (lpReserved2
            // NULL for a MaximumLength of 0), GetStartupInfoA what the process started with.
            let peb = u32_at(&ctx, ctx.cpu.regs.fs_base + 0x30);
            let params = u32_at(&ctx, peb + 0x10);
            ctx.memory.write::<u16>(params + 138, 0);
            let [a, w] = reserved2(&mut ctx);
            assert_eq!(a, (14, lp), "GetStartupInfoA");
            assert_eq!(w, (0, 0), "GetStartupInfoW");
            // A MaximumLength alone decides (Length isn't read).
            ctx.memory.write::<u16>(params + 136, 0);
            ctx.memory.write::<u16>(params + 138, 9);
            let [_, w] = reserved2(&mut ctx);
            assert_eq!(w, (9, lp), "GetStartupInfoW: MaximumLength and Buffer");
        },
    );
}

/// No block without a size: cbReserved2 0 with an lpReserved2 is none in the child (Wine:
/// append_unicode_string copies nothing for a MaximumLength of 0; GetStartupInfoW: lpReserved2
/// NULL then), and nothing is logged. A child started after one with a block has none of it.
#[test]
fn no_block_without_a_size() {
    in_own_process(concat!(module_path!(), "::no_block_without_a_size"), || {
        let mut ctx = process();
        let bytes = block(&[(FOPEN, 0x1081)]);
        let with = startup_with(&mut ctx, &bytes);
        let v = super::startinfo::encode(&mut ctx, with, false, 0, true);
        assert!(super::startinfo::seed(&mut ctx, &v, false));
        assert_eq!(runtime_info(&ctx).0, 9);
        let before = crate::faked::snapshot().len();
        let at = put(&mut ctx, &bytes);
        let si = startup(&mut ctx, 0, at);
        let v = super::startinfo::encode(&mut ctx, si, false, 0, true);
        assert_eq!(crate::faked::snapshot().len(), before, "nothing logged");
        assert!(super::startinfo::seed(&mut ctx, &v, false), "{v}");
        assert_eq!(reserved2(&mut ctx), [(0, 0); 2]);
        assert_eq!(runtime_info(&ctx), (0, 0, 0), "RuntimeInfo");
        // And a process no CreateProcess described at all.
        let none = startup(&mut ctx, 0, 0);
        let v = super::startinfo::encode(&mut ctx, none, false, 0, true);
        assert!(super::startinfo::seed(&mut ctx, &v, false));
        assert_eq!(reserved2(&mut ctx), [(0, 0); 2]);
    });
}

/// A block that can't be read (a NULL lpReserved2 with a cbReserved2, or one that runs past the
/// end of memory) isn't passed: faked! "CreateProcess STARTUPINFO.lpReserved2 that can't be read
/// for cbReserved2 bytes" (Wine's parent faults copying it: append_unicode_string's memcpy).
#[test]
fn an_unreadable_block_is_refused_and_logged() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_unreadable_block_is_refused_and_logged"
        ),
        || {
            let mut ctx = process();
            let end = ctx.memory.bytes.len() as u32;
            for (i, lp) in [0, 0xfff, end - 4, end, u32::MAX].into_iter().enumerate() {
                let si = startup(&mut ctx, 14, lp);
                let v = super::startinfo::encode(&mut ctx, si, false, 0, true);
                assert!(logged(UNREADABLE), "logged ({lp:#x})");
                assert_eq!(
                    crate::faked::snapshot()
                        .iter()
                        .find(|s| s.2 == UNREADABLE)
                        .map(|s| s.3),
                    Some(i as u64 + 1),
                    "once a call"
                );
                assert!(super::startinfo::seed(&mut ctx, &v, false), "{v}");
                assert_eq!(reserved2(&mut ctx), [(0, 0); 2], "{lp:#x}");
                assert_eq!(runtime_info(&ctx), (0, 0, 0));
            }
            assert!(!logged(NOT_INHERITED));
        },
    );
}

/// The usual block of a program that redirected nothing (its descriptors 0, 1 and 2 on the
/// console, others closed with INVALID_HANDLE_VALUE): no fake is logged, and the child's
/// runtime takes the console's handles, which are the same in every process (GetFileType
/// FILE_TYPE_CHAR: Wine's msvcrt_init_io takes the descriptor).
#[test]
fn a_block_of_console_descriptors_works_in_the_child() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_block_of_console_descriptors_works_in_the_child"
        ),
        || {
            let mut ctx = process();
            let std = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
                .map(|n| GetStdHandle(&mut ctx, n));
            let bytes = block(&[
                (FOPEN | FDEV, std[0]),
                (FOPEN | FDEV, std[1]),
                (FOPEN | FDEV, std[2]),
                (0, INVALID_HANDLE_VALUE),
                // (Not open: its handle isn't read.)
                (0, 0x1234),
                (FOPEN, 0),
                (FOPEN, -2i32 as u32),
            ]);
            let si = startup_with(&mut ctx, &bytes);
            let v = super::startinfo::encode(&mut ctx, si, false, 0, true);
            assert!(!logged(NOT_INHERITED), "nothing to inherit: nothing logged");
            assert!(super::startinfo::seed(&mut ctx, &v, true), "{v}");
            for microsoft in [false, true] {
                let fds = runtime_start(&mut ctx, microsoft);
                assert_eq!(
                    fds,
                    [
                        Some(std[0]),
                        Some(std[1]),
                        Some(std[2]),
                        None,
                        None,
                        None,
                        None
                    ]
                );
            }
            assert_eq!(file_type(&mut ctx, std[1]), (FILE_TYPE_CHAR, SENTINEL));
        },
    );
}

/// The 2736 trap, in one process: the handle values a block names are never given to this
/// process's own objects, whatever makes them (files, events, pipes, console screen buffers), so
/// they stay invalid handles: GetFileType FILE_TYPE_UNKNOWN with ERROR_INVALID_HANDLE, WriteFile
/// ERROR_INVALID_HANDLE. Without that, the second object made here would be the block's
/// descriptor 1. A handle the block's end cuts short counts as the bytes that are there (the
/// shape of Wine's "small size block": cbReserved2 - 3), and handles the count claims past the
/// block's end read as zeros in the child's copy, which is what Microsoft's runtime then takes.
#[test]
fn a_blocks_handles_are_never_this_processes_own() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_blocks_handles_are_never_this_processes_own"
        ),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32resv2-own");
            let mut ctx = process();
            assert!(AllocConsole(&mut ctx));
            let std = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
                .map(|n| GetStdHandle(&mut ctx, n));
            // Where this process's handles are now.
            let first = create_file(&mut ctx, "first.txt");
            let named = [first + 2, first + 4, first + 5, first + 9];
            // Descriptor 3's handle is cut by one byte (its high byte, 0).
            let mut cut = block(&[
                (FOPEN | FDEV, std[0]),
                (FOPEN, named[0]),
                (FOPEN | FPIPE, named[1]),
                (FOPEN | FPIPE, named[2]),
            ]);
            cut.truncate(cut.len() - 1);
            // A count of 4 with the handle of descriptor 0 only.
            let mut short = block(&[
                (FOPEN | FPIPE, named[3]),
                (FOPEN | FPIPE, 0x5555),
                (FOPEN | FPIPE, 0x5555),
                (FOPEN | FPIPE, 0x5555),
            ]);
            short.truncate(12);
            dirty_heap(&mut ctx, 27);
            dirty_heap(&mut ctx, 15);
            for bytes in [&cut, &short] {
                let si = startup_with(&mut ctx, bytes);
                let v = super::startinfo::encode(&mut ctx, si, false, 0, true);
                assert!(logged(NOT_INHERITED), "logged");
                assert!(super::startinfo::seed(&mut ctx, &v, true), "{v}");
                let [(cb, lp), _] = reserved2(&mut ctx);
                assert_eq!(usize::from(cb), bytes.len());
                assert_eq!(&guest_bytes(&ctx, lp, bytes.len()), bytes);
                // Zeros up to the end of what the count claims (4 + 5 * 4), and 3 more.
                let pad = guest_bytes(&ctx, lp + u32::from(cb), 24 - bytes.len() + 3);
                assert!(pad.iter().all(|&b| b == 0), "{pad:?}");
            }
            // What a runtime starting now takes from the short block: Wine's, bounded by
            // cbReserved2, asks about descriptor 0 only; Microsoft's takes four pipes
            // unchecked, the last three on the zeros past the block's end.
            assert_eq!(runtime_start(&mut ctx, false), std.map(Some));
            assert_eq!(
                runtime_start(&mut ctx, true),
                [Some(named[3]), Some(0), Some(0), Some(0)]
            );
            let mut own = Vec::new();
            for i in 0..3 {
                own.push(create_file(&mut ctx, &format!("own{i}.txt")));
                let name = put(&mut ctx, format!("resv2-event-{i}").as_bytes());
                own.push(CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(name)).to_raw());
                let ends = scratch(&mut ctx, 8);
                assert!(CreatePipe(&mut ctx, ends, ends + 4, 0, 0));
                own.extend([u32_at(&ctx, ends), u32_at(&ctx, ends + 4)]);
                own.push(CreateConsoleScreenBuffer(&mut ctx, GENERIC_RW, 3, 0, 1, 0));
            }
            assert!(
                own.iter().all(|&h| h != 0 && h != INVALID_HANDLE_VALUE),
                "{own:x?}"
            );
            let mut sorted = own.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), own.len(), "all different: {own:x?}");
            // The values straddle the block's: the counter has passed every one of them.
            assert_eq!(own[..2], [first + 1, first + 3], "{own:x?}");
            assert!(own.iter().any(|&h| h > first + 9), "{own:x?}");
            for h in named {
                assert!(!own.contains(&h), "{h:#x} was given out: {own:x?}");
                assert_eq!(
                    file_type(&mut ctx, h),
                    (FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE),
                    "{h:#x}"
                );
                assert_eq!(
                    write(&mut ctx, h, b"stray"),
                    (0, ERROR_INVALID_HANDLE),
                    "{h:#x}"
                );
            }
            // A runtime starting after those opens takes what it took before them.
            assert_eq!(runtime_start(&mut ctx, false), std.map(Some));
            assert_eq!(
                runtime_start(&mut ctx, true),
                [Some(named[3]), Some(0), Some(0), Some(0)]
            );
            for i in 0..3 {
                assert_eq!(std::fs::metadata(format!("own{i}.txt")).unwrap().len(), 0);
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A handle in a block that names one of this process's objects already (nothing a child has
/// when its program starts but its first thread) stays that object's.
#[test]
fn a_block_naming_an_object_here_leaves_it() {
    in_own_process(
        concat!(module_path!(), "::a_block_naming_an_object_here_leaves_it"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32resv2-live");
            let mut ctx = process();
            let live = create_file(&mut ctx, "live.txt");
            let bytes = block(&[(FOPEN, live)]);
            let si = startup_with(&mut ctx, &bytes);
            let v = super::startinfo::encode(&mut ctx, si, false, 0, true);
            assert!(super::startinfo::seed(&mut ctx, &v, true), "{v}");
            assert_eq!(write(&mut ctx, live, b"mine"), (1, SENTINEL));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(live)));
            assert_eq!(std::fs::read("live.txt").unwrap(), b"mine");
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Handles::never_issue: the table passes over the value for good, for objects and aliases, and
/// refuses a value that is an object's or an alias's now.
#[test]
fn never_issue_passes_over_a_value() {
    let mut t = crate::handle::Handles::<u8>::new(0x1000);
    let a = t.add(1);
    assert_eq!(a.to_raw(), 0x1000);
    assert!(!t.never_issue(a), "an object's");
    for h in [0x1001, 0x1002, 0x1004, 0x1000_0000, 0, u32::MAX] {
        assert!(t.never_issue(crate::HANDLE::from_raw(h)));
    }
    assert_eq!(t.add(2).to_raw(), 0x1003);
    let alias = t.alias(a, 1).unwrap();
    assert_eq!(alias.to_raw(), 0x1005);
    assert!(!t.never_issue(alias), "an alias's");
    assert_eq!(t.reserve().to_raw(), 0x1006);
    assert!(t.get(crate::HANDLE::from_raw(0x1001)).is_none());
    // A value given out and closed since isn't given out again either way.
    assert_eq!(t.remove(a), Some(1));
    assert!(t.never_issue(a));
    assert_eq!(t.add(3).to_raw(), 0x1007);
}

/// The longest block (cbReserved2 0xffff) with a title and a desktop too long for the rest of
/// the environment string: the block arrives whole and the strings are cut.
#[test]
fn the_longest_block_fits_the_environment_string() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_longest_block_fits_the_environment_string"
        ),
        || {
            let mut ctx = process();
            let bytes = big_block();
            let si = startup_with(&mut ctx, &bytes);
            let long = scratch(&mut ctx, 0x7001);
            assert!(crate::guest::fill(&mut ctx.memory, long, 0x7000, b'a'));
            ctx.memory.write::<u32>(si + 8, long);
            ctx.memory.write::<u32>(si + 12, long);
            let v = super::startinfo::encode(&mut ctx, si, false, 0, true);
            assert!(v.len() < 128 * 1024 - 32, "{}", v.len());
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            let [(cb, lp), w] = reserved2(&mut ctx);
            assert_eq!((cb, lp), w);
            assert_eq!(cb, 0xffff);
            assert!(guest_bytes(&ctx, lp, 0xffff) == bytes, "the bytes");
            let out = scratch(&mut ctx, 68);
            GetStartupInfoA(&mut ctx, Ptr::new(out));
            for at in [out + 8, out + 12] {
                let s = ctx.memory.read_str(u32_at(&ctx, at));
                assert!(
                    !s.is_empty() && s.len() < 0x7000 && s.bytes().all(|b| b == b'a'),
                    "{}",
                    s.len()
                );
            }
        },
    );
}

/// Blocks of every short length arrive as they were (the token's three groupings), and a
/// description whose block isn't one is refused whole: GetStartupInfo then reports none.
#[test]
fn short_blocks_arrive_and_a_bad_one_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::short_blocks_arrive_and_a_bad_one_is_refused"
        ),
        || {
            let mut ctx = process();
            // (A count of 0: no descriptors.)
            let all: Vec<u8> = [0, 0, 0, 0].into_iter().chain((0..=255u8).rev()).collect();
            let mut v = String::new();
            for len in 1..=all.len() {
                let si = startup_with(&mut ctx, &all[..len]);
                v = super::startinfo::encode(&mut ctx, si, false, 0, true);
                assert!(super::startinfo::seed(&mut ctx, &v, true), "{v}");
                let [(cb, lp), _] = reserved2(&mut ctx);
                assert_eq!(usize::from(cb), len);
                assert_eq!(guest_bytes(&ctx, lp, len), &all[..len], "{len}");
            }
            assert!(!logged(NOT_INHERITED) && !logged(UNREADABLE));
            // Field 15 is the block's.
            let fields: Vec<&str> = v.split(' ').collect();
            assert_eq!(fields.len(), 18, "{v}");
            let with = |block: &str| {
                let mut f = fields.clone();
                f[15] = block;
                f.join(" ")
            };
            assert!(super::startinfo::seed(&mut ctx, &with("-"), true));
            assert!(super::startinfo::seed(&mut ctx, &with("AAAA"), true));
            assert_eq!(reserved2(&mut ctx)[0].0, 3);
            for bad in ["", "A", "AAAAA", "AA=A", "AAA=", "A A", "*", "AA\u{e9}"] {
                assert!(
                    !super::startinfo::seed(&mut ctx, &with(bad), true),
                    "{bad:?}"
                );
            }
            // More than cbReserved2 can say.
            let long = "A".repeat(0x1_0000 / 3 * 4 + 4);
            assert!(!super::startinfo::seed(&mut ctx, &with(&long), true));
            // The format before the block's field, and that format's number alone.
            let mut old = fields.clone();
            old[0] = "1";
            assert!(!super::startinfo::seed(&mut ctx, &old.join(" "), true));
            old.remove(15);
            assert!(!super::startinfo::seed(&mut ctx, &old.join(" "), true));
            // (A refused description changes nothing.)
            assert_eq!(reserved2(&mut ctx)[0].0, 3);
        },
    );
}

/// 0xffff bytes: a count of 0x2000 (more descriptors than a runtime takes), then a pattern.
fn big_block() -> Vec<u8> {
    let mut b: Vec<u8> = (0..0xffffu32).map(|i| (i * 7 + 3) as u8).collect();
    b[..4].copy_from_slice(&0x2000u32.to_le_bytes());
    b
}

const CHILD_VAR: &str = "THESEUS_RESERVED2_TEST_CHILD";
const CHILD_STDOUT: &str = "child-stdout.txt";
const MARKER: &[u8] = b"reserved2-child-out\n";
const OWN_FILES: usize = 6;

/// The child side of the real-child tests below (a no-op run on its own): this test binary
/// started by CreateProcess with a block, doing what a child program's C runtime does at its
/// start and exiting 7 if all of it is as on Windows (8: its stderr line says what wasn't).
/// Its command line is `prog.exe <mode> <handle of descriptor 1> <handle of descriptor 3>`.
#[test]
fn reserved2_child() {
    if std::env::var_os(CHILD_VAR).is_none() {
        return;
    }
    let mut ctx = process();
    seed_inherited_console(&mut ctx);
    let line = GetCommandLineA(&mut ctx);
    let line = ctx.memory.read_str(line);
    let args: Vec<&str> = line.split(' ').collect();
    let hex = |i: usize| u32::from_str_radix(args.get(i).copied().unwrap_or(""), 16).unwrap_or(0);
    let mode = args.get(1).copied().unwrap_or("");
    let bad = match mode {
        "walk-first" | "open-first" => {
            child_with_redirects(&mut ctx, mode == "walk-first", hex(2), hex(3))
        }
        "std" => child_with_standard_handles(&mut ctx, hex(2), hex(3)),
        "big" => {
            let [(cb, lp), _] = reserved2(&mut ctx);
            let same = cb == 0xffff && guest_bytes(&ctx, lp, 0xffff) == big_block();
            if same {
                Vec::new()
            } else {
                vec![format!("cb {cb:#x} lp {lp:#x}")]
            }
        }
        _ => vec![format!("command line {line:?}")],
    };
    eprintln!("reserved2_child {mode}: {bad:?}");
    std::process::exit(if bad.is_empty() { 7 } else { 8 });
}

/// The child whose parent redirected descriptor 1 to its file (handle `file`) and descriptor 3
/// to its pipe (handle `pipe`, flagged open and pipe): what isn't as it should be.
fn child_with_redirects(ctx: &mut Context, walk_first: bool, file: u32, pipe: u32) -> Vec<String> {
    let mut bad = Vec::new();
    let mut check = |ok: bool, what: String| {
        if !ok {
            bad.push(what);
        }
    };
    // msvcrt/tests/file.c test_file_inherit_child: the count, and the handles as the parent
    // wrote them.
    let [(cb, lp), w] = reserved2(ctx);
    check(
        (cb, lp) == w && cb == 24 && lp != 0,
        format!("cb {cb} lp {lp:#x} W {w:x?}"),
    );
    if lp == 0 {
        return bad;
    }
    let count = u32_at(ctx, lp);
    check(count == 4, format!("count {count}"));
    let handle = |ctx: &Context, fd: u32| u32_at(ctx, lp + 4 + 4 + 4 * fd);
    check(
        handle(ctx, 1) == file && handle(ctx, 3) == pipe,
        format!("handles {:#x} {:#x}", handle(ctx, 1), handle(ctx, 3)),
    );
    let stdout = GetStdHandle(ctx, STD_OUTPUT_HANDLE);
    check(
        stdout != file && stdout != pipe,
        format!("stdout {stdout:#x}"),
    );
    // A runtime's start: descriptor 1 is the standard output, not the parent's file; 3 is
    // closed (Wine's runtime) or the pipe's value, an invalid handle (Microsoft's).
    let walk = |ctx: &mut Context, when: &str, check: &mut dyn FnMut(bool, String)| {
        for microsoft in [false, true] {
            let fds = runtime_start(ctx, microsoft);
            let want3 = microsoft.then_some(pipe);
            check(
                fds.len() == 4 && fds[1] == Some(stdout) && fds[3] == want3,
                format!("{when}, microsoft {microsoft}: {fds:x?}"),
            );
        }
        for h in [file, pipe] {
            let t = file_type(ctx, h);
            check(
                t == (FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE),
                format!("{when}: GetFileType({h:#x}) {t:?}"),
            );
            let wrote = write(ctx, h, b"stray");
            check(
                wrote == (0, ERROR_INVALID_HANDLE),
                format!("{when}: WriteFile({h:#x}) {wrote:?}"),
            );
        }
    };
    if walk_first {
        walk(ctx, "at the start", &mut check);
    }
    // The program's own files: enough of them to pass both of the parent's values.
    let own: Vec<u32> = (0..OWN_FILES)
        .map(|i| create_file(ctx, &format!("own{i}.txt")))
        .collect();
    check(
        own.iter().any(|&h| h < file)
            && own.iter().any(|&h| h > pipe)
            && !own.contains(&file)
            && !own.contains(&pipe),
        format!("own files {own:x?} around {file:#x} and {pipe:#x}"),
    );
    walk(ctx, "after its own opens", &mut check);
    // Its output, through descriptor 1.
    let fd1 = runtime_start(ctx, true)[1].unwrap_or(0);
    let wrote = write(ctx, fd1, MARKER);
    check(
        wrote == (1, SENTINEL),
        format!("the output's WriteFile {wrote:?}"),
    );
    for (i, h) in own.into_iter().enumerate() {
        check(
            CloseHandle(ctx, crate::HANDLE::from_raw(h)),
            format!("CloseHandle({h:#x})"),
        );
        let len = std::fs::metadata(format!("own{i}.txt")).map(|m| m.len());
        check(matches!(len, Ok(0)), format!("own{i}.txt: {len:?}"));
    }
    bad
}

/// The child whose parent gave it, with STARTF_USESTDHANDLES and bInheritHandles, its file
/// (handle `file`) as standard output and its pipe (handle `pipe`) as standard error, and no
/// block: what isn't as it should be.
fn child_with_standard_handles(ctx: &mut Context, file: u32, pipe: u32) -> Vec<String> {
    let mut bad = Vec::new();
    let mut check = |ok: bool, what: String| {
        if !ok {
            bad.push(what);
        }
    };
    // The values as the parent gave them: GetStartupInfoA, GetStartupInfoW and the PEB's
    // ProcessParameters (hStdOutput at 28, hStdError at 32).
    let out = scratch(ctx, 2 * 68);
    GetStartupInfoA(ctx, Ptr::new(out));
    GetStartupInfoW(ctx, out + 68);
    let peb = u32_at(ctx, ctx.cpu.regs.fs_base + 0x30);
    let params = u32_at(ctx, peb + 0x10);
    for (what, flags, at) in [
        ("GetStartupInfoA", u32_at(ctx, out + 44), out + 60),
        ("GetStartupInfoW", u32_at(ctx, out + 68 + 44), out + 68 + 60),
        ("ProcessParameters", STARTF_USESTDHANDLES, params + 28),
    ] {
        let std = (u32_at(ctx, at), u32_at(ctx, at + 4));
        check(
            flags & STARTF_USESTDHANDLES != 0 && std == (file, pipe),
            format!("{what}: flags {flags:#x} hStdOutput and hStdError {std:x?}"),
        );
    }
    check(reserved2(ctx) == [(0, 0); 2], "a block".into());
    check(logged(STD_KEPT), "the fake isn't logged".into());
    let walk = |ctx: &mut Context, when: &str, check: &mut dyn FnMut(bool, String)| {
        for h in [file, pipe] {
            let t = file_type(ctx, h);
            check(
                t == (FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE),
                format!("{when}: GetFileType({h:#x}) {t:?}"),
            );
            let wrote = write(ctx, h, b"stray");
            check(
                wrote == (0, ERROR_INVALID_HANDLE),
                format!("{when}: WriteFile({h:#x}) {wrote:?}"),
            );
        }
    };
    walk(ctx, "at the start", &mut check);
    let own: Vec<u32> = (0..OWN_FILES)
        .map(|i| create_file(ctx, &format!("own{i}.txt")))
        .collect();
    check(
        own.iter().any(|&h| h < file)
            && own.iter().any(|&h| h > pipe)
            && !own.contains(&file)
            && !own.contains(&pipe),
        format!("own files {own:x?} around {file:#x} and {pipe:#x}"),
    );
    walk(ctx, "after its own opens", &mut check);
    for (i, h) in own.into_iter().enumerate() {
        check(
            CloseHandle(ctx, crate::HANDLE::from_raw(h)),
            format!("CloseHandle({h:#x})"),
        );
        let len = std::fs::metadata(format!("own{i}.txt")).map(|m| m.len());
        check(matches!(len, Ok(0)), format!("own{i}.txt: {len:?}"));
    }
    bad
}

/// This test binary again, as `reserved2_child`, its standard output in CHILD_STDOUT.
fn reserved2_spawner(_exe: Option<&std::path::Path>) -> Option<std::process::Command> {
    let mut cmd = std::process::Command::new(std::env::current_exe().ok()?);
    cmd.args([
        "--exact",
        "kernel32::tests_startinfo_reserved2::reserved2_child",
        "--test-threads=1",
        "--nocapture",
    ])
    .env(CHILD_VAR, "1")
    .stdout(std::fs::File::create(std::env::current_dir().ok()?.join(CHILD_STDOUT)).ok()?);
    Some(cmd)
}

/// CreateProcessA (or W) of `line` with the STARTUPINFO at `si`, waited for: its exit code.
fn run_child(ctx: &mut Context, line: &str, si: u32, wide: bool) -> u32 {
    let out = scratch(ctx, 24);
    let started = if wide {
        let units: Vec<u8> = line
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        let at = put(ctx, &units);
        CreateProcessW(ctx, 0, at, 0, 0, true, 0, 0, 0, si, out)
    } else {
        let at = put(ctx, line.as_bytes());
        CreateProcessA(ctx, 0, at, 0, 0, true, 0, 0, 0, si, out)
    };
    assert!(started, "CreateProcess({line})");
    let hp = u32_at(ctx, out);
    assert_eq!(
        WaitForSingleObject(ctx, crate::HANDLE::from_raw(hp), 120_000),
        0
    );
    assert!(GetExitCodeProcess(ctx, hp, out + 16));
    u32_at(ctx, out + 16)
}

/// The acceptance of issue 2737, with a real child (this test binary): its parent redirects
/// descriptor 1 to a file and descriptor 3 to a pipe, as _spawn and _popen do. The child's
/// GetStartupInfo reports the block with the parent's values (msvcrt/tests/file.c
/// test_file_inherit_child); those values are invalid handles in the child, before and after
/// it opens files of its own whose handles pass them, so its runtime's descriptor 1 is its
/// standard output (test_file_inherit's "invalid stdout handle": the output is in the standard
/// handle's file) and its output lands there, not in one of its own files. The parent's file
/// stays empty: its handle isn't inherited, the fake CreateProcess logs.
#[test]
fn a_real_childs_output_goes_to_its_standard_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_real_childs_output_goes_to_its_standard_handle"
        ),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32resv2-real");
            let mut ctx = process();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(reserved2_spawner);
            // The parent's objects: a file, its descriptor 1's file, and its pipe.
            create_file(&mut ctx, "parent-other.txt");
            let file = create_file(&mut ctx, "parent-redirect.txt");
            let ends = scratch(&mut ctx, 8);
            assert!(CreatePipe(&mut ctx, ends, ends + 4, 0, 0));
            let pipe = u32_at(&ctx, ends + 4);
            let bytes = block(&[
                (FOPEN | FDEV, GetStdHandle(&mut ctx, STD_INPUT_HANDLE)),
                (FOPEN, file),
                (FOPEN | FDEV, GetStdHandle(&mut ctx, STD_ERROR_HANDLE)),
                (FOPEN | FPIPE, pipe),
            ]);
            let si = startup_with(&mut ctx, &bytes);
            for (mode, wide) in [
                ("walk-first", false),
                ("open-first", false),
                ("open-first", true),
            ] {
                let line = format!("prog.exe {mode} {file:x} {pipe:x}");
                let code = run_child(&mut ctx, &line, si, wide);
                assert_eq!(
                    code, 7,
                    "{mode} (wide {wide}): 8 is the child's reserved2_child line on stderr"
                );
                assert!(logged(NOT_INHERITED), "the fake is logged");
                let out = std::fs::read(dir.join(CHILD_STDOUT)).unwrap();
                let at = out.windows(MARKER.len()).filter(|w| *w == MARKER).count();
                assert_eq!(
                    at,
                    1,
                    "its standard output: {:?}",
                    String::from_utf8_lossy(&out)
                );
                for i in 0..OWN_FILES {
                    let own = std::fs::read(dir.join(format!("own{i}.txt"))).unwrap();
                    assert!(own.is_empty(), "own{i}.txt: {own:?}");
                }
                assert!(
                    std::fs::read(dir.join("parent-redirect.txt"))
                        .unwrap()
                        .is_empty()
                );
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// The same trap without a block, with a real child: its parent gives it a file as standard
/// output and a pipe as standard error (STARTF_USESTDHANDLES, bInheritHandles). The child's
/// GetStartupInfo and ProcessParameters report the parent's values (Wine:
/// create_process_params; with bInheritHandles the values as they are), which name nothing in
/// it: the fake seed logs. They go on naming nothing after the child opens files of its own
/// whose handles pass them, so a program that writes to the hStdOutput it was given gets what
/// Wine 12 gives for a value that is no handle (measured: GetFileType 0 and WriteFile FALSE,
/// both ERROR_INVALID_HANDLE) and nothing lands in one of its own files. (GetStdHandle in a
/// child is the host's stream whatever the parent gave: child.rs's fake.)
#[test]
fn a_real_childs_standard_handles_stay_invalid() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_real_childs_standard_handles_stay_invalid"
        ),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32resv2-std");
            let mut ctx = process();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(reserved2_spawner);
            create_file(&mut ctx, "parent-other.txt");
            let file = create_file(&mut ctx, "parent-redirect.txt");
            let ends = scratch(&mut ctx, 8);
            assert!(CreatePipe(&mut ctx, ends, ends + 4, 0, 0));
            let pipe = u32_at(&ctx, ends + 4);
            let si = startup(&mut ctx, 0, 0);
            ctx.memory
                .write::<u32>(si + 44, STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES);
            let stdin = GetStdHandle(&mut ctx, STD_INPUT_HANDLE);
            for (at, h) in [(56, stdin), (60, file), (64, pipe)] {
                ctx.memory.write::<u32>(si + at, h);
            }
            for wide in [false, true] {
                let line = format!("prog.exe std {file:x} {pipe:x}");
                assert_eq!(
                    run_child(&mut ctx, &line, si, wide),
                    7,
                    "wide {wide}: 8 is the child's reserved2_child line on stderr"
                );
                for i in 0..OWN_FILES {
                    let own = std::fs::read(dir.join(format!("own{i}.txt"))).unwrap();
                    assert!(own.is_empty(), "own{i}.txt: {own:?}");
                }
                assert!(
                    std::fs::read(dir.join("parent-redirect.txt"))
                        .unwrap()
                        .is_empty()
                );
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// The longest block through a real spawn: one environment string holds it (no E2BIG), and the
/// child's GetStartupInfo reports all 0xffff bytes.
#[test]
fn a_real_child_gets_the_longest_block() {
    in_own_process(
        concat!(module_path!(), "::a_real_child_gets_the_longest_block"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32resv2-big");
            let mut ctx = process();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(reserved2_spawner);
            let si = startup_with(&mut ctx, &big_block());
            let long = scratch(&mut ctx, 0x7001);
            assert!(crate::guest::fill(&mut ctx.memory, long, 0x7000, b'a'));
            ctx.memory.write::<u32>(si + 8, long);
            ctx.memory.write::<u32>(si + 12, long);
            assert_eq!(run_child(&mut ctx, "prog.exe big", si, false), 7);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
