//! ReadDirectoryChangesW, ported from Wine's kernel32 tests change.c test_readdirectorychanges
//! (397-633) and test_readdirectorychanges_cr (799-986). Expected values are Wine's checks
//! (Windows passes them; where Wine has a todo_wine, Windows' behaviour is the one checked).
// provenance: wine-data dlls/kernel32/tests/change.c (LGPL-2.1-or-later; test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{CALLBACK_3, ON_CALLBACK, context, in_own_process};

const OV: u32 = 0x9000;
const BUF: u32 = 0xa000;
const BUF_LEN: u32 = 0x1000;
const NAMES: u32 = 0x9100;
const WAIT_TIMEOUT: u32 = 0x102;
const STATUS_PENDING: u32 = 0x103;
const STATUS_NOTIFY_ENUM_DIR: u32 = 0x10c;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const ALL: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x100;

/// `s` as a NUL-terminated UTF-16 string at a slot of NAMES (0x80 bytes each).
fn name(ctx: &mut runtime::Context, slot: u32, s: &str) -> u32 {
    let at = NAMES + slot * 0x80;
    for (i, c) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
    at
}

/// The record at `at`: (NextEntryOffset, Action, name).
fn record(ctx: &runtime::Context, at: u32) -> (u32, u32, String) {
    let next = ctx.memory.read::<u32>(at);
    let action = ctx.memory.read::<u32>(at + 4);
    let len = ctx.memory.read::<u32>(at + 8);
    let units: Vec<u16> = (0..len / 2)
        .map(|i| ctx.memory.read::<u16>(at + 12 + 2 * i))
        .collect();
    (next, action, String::from_utf16_lossy(&units))
}

fn open_dir(ctx: &mut runtime::Context, path: u32) -> crate::HANDLE {
    let h = CreateFileW(
        ctx,
        Ptr::new(path),
        0x8000_0000 | 0x10_0000 | 1, // GENERIC_READ | SYNCHRONIZE | FILE_LIST_DIRECTORY
        1 | 2 | 4,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
        0,
    );
    assert!(!h.is_invalid(), "failed to open directory");
    h
}

#[allow(clippy::too_many_arguments)]
fn rdc(
    ctx: &mut runtime::Context,
    h: u32,
    buf: u32,
    len: u32,
    subtree: bool,
    filter: u32,
    ov: u32,
    routine: u32,
) -> bool {
    ReadDirectoryChangesW(
        ctx,
        crate::HANDLE::from_raw(h),
        buf,
        len,
        subtree,
        filter,
        0,
        ov,
        routine,
    )
}

// change.c test_readdirectorychanges 397-633
#[test]
fn read_directory_changes_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::read_directory_changes_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = super::test_tmpdir::fresh_dir("winapi-k32e-rdc");
            let path = name(&mut ctx, 0, "boo");
            let subdir = name(&mut ctx, 1, "boo\\hoo");
            let subsubdir = name(&mut ctx, 2, "boo\\hoo\\ga");
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(path), 0));

            // 429-432: no filter is ERROR_INVALID_PARAMETER, before the handle is looked at
            set_last_error(0xd0b0_0b00);
            assert!(!rdc(&mut ctx, 0, 0, 0, false, 0, 0, 0));
            assert_eq!(GetLastError(&mut ctx), 87);

            let hdir = open_dir(&mut ctx, path).to_raw();
            let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            for i in 0..5 {
                ctx.memory.write::<u32>(OV + 4 * i, 0);
            }
            ctx.memory.write::<u32>(OV + 16, ev.to_raw());

            // 441-449
            set_last_error(0xd0b0_0b00);
            assert!(!rdc(&mut ctx, hdir, 0, 0, false, 0, 0, 0));
            assert_eq!(GetLastError(&mut ctx), 87);
            set_last_error(0xd0b0_0b00);
            assert!(!rdc(&mut ctx, hdir, 0, 0, false, 0, OV, 0));
            assert_eq!(GetLastError(&mut ctx), 87);

            // 460-471: a filter with unknown bits, then 0
            ctx.memory.write::<u32>(OV, 0);
            ctx.memory.write::<u32>(OV + 4, 0);
            set_last_error(0xd0b0_0b00);
            assert!(!rdc(&mut ctx, hdir, BUF, BUF_LEN, false, u32::MAX, OV, 0));
            assert_eq!(GetLastError(&mut ctx), 87);
            assert!(!rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 0, OV, 0));
            assert_eq!(GetLastError(&mut ctx), 87);

            // 473-491: the first request (subtree, every filter) completes on a new directory
            assert!(rdc(&mut ctx, hdir, BUF, BUF_LEN, true, ALL, OV, 0));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 10), WAIT_TIMEOUT);
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(subdir), 0));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 1000), 0);
            assert_eq!(ctx.memory.read::<u32>(OV), 0);
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 0x12);
            assert_eq!(record(&ctx, BUF), (0, 1, "hoo".to_string())); // FILE_ACTION_ADDED

            // 493-501
            ResetEvent(&mut ctx, ev);
            set_last_error(0xd0b0_0b00);
            assert!(!rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 0, 0, 0));
            assert_eq!(GetLastError(&mut ctx), 87);
            assert!(!rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 0, OV, 0));
            assert_eq!(GetLastError(&mut ctx), 87);

            // 503-519: the event is reset, Internal is STATUS_PENDING, InternalHigh untouched
            SetEvent(&mut ctx, ev);
            ctx.memory.write::<u32>(OV, 1);
            ctx.memory.write::<u32>(OV + 4, 1);
            ctx.memory.write::<u32>(OV + 8, 0);
            ctx.memory.write::<u32>(OV + 12, 0);
            assert!(rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 0x8, OV, 0));
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_PENDING);
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 1);
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 0), WAIT_TIMEOUT);

            // 521-542: the first call's filter stays: a removal is still reported
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(subdir)));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 1000), 0);
            assert_eq!(ctx.memory.read::<u32>(OV), 0);
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 0x12);
            assert!(GetOverlappedResult(&mut ctx, hdir, OV, 0x9800, true));
            assert_eq!(ctx.memory.read::<u32>(0x9800), 0x12);
            assert_eq!(record(&ctx, BUF), (0, 2, "hoo".to_string())); // FILE_ACTION_REMOVED

            // 544-554: a buffer too small for the record
            assert!(rdc(&mut ctx, hdir, BUF, 0x10, false, 0x8, OV, 0));
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(subdir), 0));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 1000), 0);
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_NOTIFY_ENUM_DIR);
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 0);

            // 556-596: the first call's subtree flag stays: a change below the subdirectory
            assert!(rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 0x8, OV, 0));
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(subsubdir), 0));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 1000), 0);
            assert_eq!(ctx.memory.read::<u32>(OV), 0);
            let mut at = BUF;
            let mut got_subdir_change = false;
            loop {
                let (next, action, n) = record(&ctx, at);
                if action == 3 {
                    assert_eq!(n, "hoo"); // FILE_ACTION_MODIFIED of the parent, optional
                } else {
                    assert_eq!((action, n.as_str()), (1, "hoo\\ga"));
                    got_subdir_change = true;
                }
                if next == 0 {
                    break;
                }
                at += next;
            }
            assert!(got_subdir_change);

            // 598-628: a change made with no request outstanding completes the next one
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(subsubdir)));
            ctx.memory.write::<u32>(OV, 1);
            ctx.memory.write::<u32>(OV + 4, 1);
            assert!(rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 0x8, OV, 0));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(subdir)));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 1000), 0);
            assert_eq!(record(&ctx, BUF), (0, 2, "hoo\\ga".to_string()));
            assert_eq!(ctx.memory.read::<u32>(OV), 0);
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 12 + 12);

            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(hdir)));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(path)));
        },
    );
}

// change.c test_readdirectorychanges_cr 799-986: completion routines (an APC with the error, the
// byte count and the OVERLAPPED; hEvent untouched), renames, and changes queued between requests.
#[test]
fn read_directory_changes_completion_routine_follow_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::read_directory_changes_completion_routine_follow_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = super::test_tmpdir::fresh_dir("winapi-k32e-rdccr");
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, addr, a| {
                    assert_eq!(addr, CALLBACK_3);
                    // 790-794: no error, and the OVERLAPPED's hEvent unchanged
                    assert_eq!(a[0], 0, "ReadDirectoryChangesW error");
                    assert_eq!(ctx.memory.read::<u32>(a[2] + 16), 0xdead_beef);
                    s.borrow_mut().push((a[1], a[2]));
                }))
            });
            let path = name(&mut ctx, 0, "boo");
            let dir = name(&mut ctx, 1, "boo\\dir");
            let file = name(&mut ctx, 2, "boo\\file");
            let sub_file = name(&mut ctx, 3, "boo\\dir\\file");
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(path), 0));
            let mut hdir = open_dir(&mut ctx, path).to_raw();
            for i in 0..4 {
                ctx.memory.write::<u32>(OV + 4 * i, 0);
            }
            ctx.memory.write::<u32>(OV + 16, 0xdead_beef);
            const FILE_NAME: u32 = 1;
            const DIR_NAME: u32 = 2;
            // A request, `change`, then SleepEx(1000, TRUE) runs the completion routine.
            let round = |ctx: &mut runtime::Context,
                         hdir: u32,
                         filter: u32,
                         change: &mut dyn FnMut(&mut runtime::Context)| {
                assert!(rdc(ctx, hdir, BUF, BUF_LEN, false, filter, OV, CALLBACK_3));
                change(ctx);
                let before = seen.borrow().len();
                assert_ne!(SleepEx(ctx, 1000, true), 0, "no completion");
                assert_eq!(seen.borrow().len(), before + 1);
            };

            // 849-866: a new file
            round(&mut ctx, hdir, FILE_NAME, &mut |ctx| {
                let f = CreateFileW(
                    ctx,
                    Ptr::new(file),
                    0x4000_0000,
                    0,
                    Ptr::new(0),
                    Ok(CreationDisposition::CREATE_ALWAYS),
                    0,
                    0,
                );
                assert!(!f.is_invalid());
                assert!(CloseHandle(ctx, f));
            });
            assert_eq!(record(&ctx, BUF), (0, 1, "file".to_string()));
            // 868-886: a new directory isn't a file name change; a file moved out is a removal
            round(&mut ctx, hdir, FILE_NAME, &mut |ctx| {
                assert!(CreateDirectoryW(ctx, Ptr::new(dir), 0));
                assert!(MoveFileW(ctx, Ptr::new(file), Ptr::new(sub_file)));
            });
            assert_eq!(record(&ctx, BUF), (0, 2, "file".to_string()));
            // 888-902: moved back in, an addition
            round(&mut ctx, hdir, FILE_NAME, &mut |ctx| {
                assert!(MoveFileW(ctx, Ptr::new(sub_file), Ptr::new(file)));
            });
            assert_eq!(record(&ctx, BUF), (0, 1, "file".to_string()));
            // 904-918: deleted
            round(&mut ctx, hdir, FILE_NAME, &mut |ctx| {
                assert!(DeleteFileW(ctx, Ptr::new(file)));
            });
            assert_eq!(record(&ctx, BUF), (0, 2, "file".to_string()));

            // 920-956: a new handle, watching directory names: a rename within the directory is
            // RENAMED_OLD_NAME then RENAMED_NEW_NAME (Windows; Wine's is a todo_wine)
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(hdir)));
            hdir = open_dir(&mut ctx, path).to_raw();
            round(&mut ctx, hdir, DIR_NAME, &mut |ctx| {
                assert!(MoveFileW(ctx, Ptr::new(dir), Ptr::new(file)));
            });
            let (next, action, n) = record(&ctx, BUF);
            assert_eq!((action, n.as_str()), (4, "dir"));
            assert_ne!(next, 0, "no next entry in movement event");
            assert_eq!(record(&ctx, BUF + next), (0, 5, "file".to_string()));

            // 970-1010: changes made while no request is outstanding are queued for the next
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(dir), 0));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(dir)));
            round(&mut ctx, hdir, DIR_NAME, &mut |_| {});
            let (next, action, n) = record(&ctx, BUF);
            assert_eq!((action, n.as_str()), (1, "dir"));
            let second = if next != 0 {
                BUF + next
            } else {
                round(&mut ctx, hdir, DIR_NAME, &mut |_| {});
                BUF
            };
            assert_eq!(record(&ctx, second), (0, 2, "dir".to_string()));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(hdir)));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(file)));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(path)));
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        },
    );
}

/// Without an OVERLAPPED the call waits for a change (Wine: kernelbase ReadDirectoryChangesW,
/// WaitForSingleObjectEx on an event of its own): one already queued completes it at once, with
/// the byte count in lpBytesReturned. A handle that isn't a directory's is ERROR_INVALID_HANDLE
/// (server/change.c get_dir_obj: STATUS_OBJECT_TYPE_MISMATCH).
#[test]
fn read_directory_changes_without_overlapped() {
    in_own_process(
        concat!(
            module_path!(),
            "::read_directory_changes_without_overlapped"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = super::test_tmpdir::fresh_dir("winapi-k32e-rdcsync");
            let path = name(&mut ctx, 0, "w");
            let sub = name(&mut ctx, 1, "w\\sub");
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(path), 0));
            let hdir = open_dir(&mut ctx, path).to_raw();
            for i in 0..5 {
                ctx.memory.write::<u32>(OV + 4 * i, 0);
            }
            // The first request makes the watch; a change completes it.
            assert!(rdc(&mut ctx, hdir, BUF, BUF_LEN, false, 2, OV, 0));
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(sub), 0));
            assert_eq!(ctx.memory.read::<u32>(OV), 0);
            // Queued with no request outstanding, then read without an OVERLAPPED.
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(sub)));
            ctx.memory.write::<u32>(0x9800, 0);
            assert!(ReadDirectoryChangesW(
                &mut ctx,
                crate::HANDLE::from_raw(hdir),
                BUF,
                BUF_LEN,
                false,
                2,
                0x9800,
                0,
                0
            ));
            assert_eq!(ctx.memory.read::<u32>(0x9800), 12 + 6);
            assert_eq!(record(&ctx, BUF), (0, 2, "sub".to_string()));

            // A file's handle: ERROR_INVALID_HANDLE.
            let fname = name(&mut ctx, 2, "w\\f");
            let f = CreateFileW(
                &mut ctx,
                Ptr::new(fname),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!f.is_invalid());
            set_last_error(0);
            assert!(!rdc(&mut ctx, f.to_raw(), BUF, BUF_LEN, false, 2, OV, 0));
            assert_eq!(GetLastError(&mut ctx), 6);
            assert!(CloseHandle(&mut ctx, f));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(hdir)));
        },
    );
}
