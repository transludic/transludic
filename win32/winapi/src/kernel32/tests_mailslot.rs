//! Mailslots: CreateMailslotA, a client opened with CreateFileA, message reads and writes,
//! GetMailslotInfo and the read timeout.
// Ported from Wine's dlls/kernel32/tests/mailslot.c test_mailslot (48-330, 389-399): the
// kernel32-level checks (the Nt* ones aside), with a 50 ms read timeout in place of 1000 ms.
use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};
use runtime::Context;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_SEM_TIMEOUT: u32 = 121;
const ERROR_ALREADY_EXISTS: u32 = 183;
const NO_MESSAGE: u32 = u32::MAX; // MAILSLOT_NO_MESSAGE
const GENERIC_RW: u32 = 0xc000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SHARE_RW: u32 = 3;

#[test]
fn mailslot() {
    in_own_process(concat!(module_path!(), "::mailslot"), body);
}

fn body() {
    let mut ctx = context();
    init_state(0, 0..0);
    let (path, bad, buf, count, info) = (0x2000u32, 0x2100u32, 0x3000u32, 0x2200u32, 0x2300u32);
    let put = |ctx: &mut Context, at: u32, s: &str| {
        crate::guest::write_bytes(&mut ctx.memory, at, format!("{s}\0").as_bytes());
    };
    put(&mut ctx, path, r"\\.\mailslot\wine_mailslot_test");
    put(&mut ctx, bad, "blah");
    let invalid = HANDLE::invalid();
    let rd = |ctx: &Context, a: u32| ctx.memory.read::<u32>(a);
    let open = |ctx: &mut Context, access: u32| {
        CreateFileA(
            ctx,
            Ptr::new(path),
            access,
            SHARE_RW,
            Ptr::new(0),
            Ok(CreationDisposition::OPEN_EXISTING),
            0,
            0,
        )
    };
    let info_of = |ctx: &mut Context, h: HANDLE| -> Option<[u32; 4]> {
        GetMailslotInfo(ctx, h, info, info + 4, info + 8, info + 12).then(|| {
            [
                rd(ctx, info),
                rd(ctx, info + 4),
                rd(ctx, info + 8),
                rd(ctx, info + 12),
            ]
        })
    };
    let read = |ctx: &mut Context, h: HANDLE, n: u32| {
        ReadFile(ctx, h, Ptr::new(buf), n, Ptr::new(count), Ptr::new(0))
    };
    let write = |ctx: &mut Context, h: HANDLE, n: u32| {
        WriteFile(
            ctx,
            h.to_raw(),
            Ptr::new(buf),
            n,
            Ptr::new(count),
            Ptr::new(0),
        ) != 0
    };

    assert!(info_of(&mut ctx, invalid).is_none());
    assert_eq!(open(&mut ctx, GENERIC_RW), invalid); // no such mailslot
    assert_eq!(CreateMailslotA(&mut ctx, Ptr::new(bad), 0, 0, 0), invalid);
    assert_eq!(last_error(), ERROR_INVALID_NAME);
    assert_eq!(CreateMailslotA(&mut ctx, Ptr::new(0), 0, 0, 0), invalid);
    assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);

    let slot = CreateMailslotA(&mut ctx, Ptr::new(path), u32::MAX, u32::MAX, 0);
    assert_ne!(slot, invalid);
    assert_eq!(
        info_of(&mut ctx, slot),
        Some([u32::MAX, NO_MESSAGE, 0, u32::MAX])
    );
    assert!(GetMailslotInfo(&mut ctx, slot, 0, 0, 0, 0));
    assert!(CloseHandle(&mut ctx, slot));

    let slot = CreateMailslotA(&mut ctx, Ptr::new(path), 0, 0, 0);
    assert_ne!(slot, invalid);
    ctx.memory.write::<u32>(count, 0xdeadbeef);
    assert!(!read(&mut ctx, slot, 0));
    assert_eq!(last_error(), ERROR_SEM_TIMEOUT);
    assert_eq!(rd(&ctx, count), 0);
    assert!(!write(&mut ctx, slot, 8));
    assert_eq!(last_error(), ERROR_ACCESS_DENIED);

    let writer = open(&mut ctx, GENERIC_RW);
    assert_ne!(writer, invalid);
    assert!(!read(&mut ctx, writer, 8));
    assert_eq!(last_error(), ERROR_ACCESS_DENIED);
    assert!(write(&mut ctx, writer, 8));
    assert!(read(&mut ctx, slot, 16));
    assert_eq!(rd(&ctx, count), 8);
    assert!(!read(&mut ctx, slot, 16));
    assert_eq!(last_error(), ERROR_SEM_TIMEOUT);
    // A second mailslot of the name.
    assert_eq!(CreateMailslotA(&mut ctx, Ptr::new(path), 0, 0, 0), invalid);
    assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
    assert!(CloseHandle(&mut ctx, writer));

    let w1 = open(&mut ctx, GENERIC_WRITE);
    let w2 = open(&mut ctx, GENERIC_WRITE);
    assert_ne!(w1, invalid);
    assert_ne!(w2, invalid);
    assert_eq!(info_of(&mut ctx, slot), Some([0, NO_MESSAGE, 0, 0]));
    ctx.memory.write::<u8>(buf, b'a');
    assert!(write(&mut ctx, w1, 1));
    assert_eq!(info_of(&mut ctx, slot).map(|i| [i[1], i[2]]), Some([1, 1]));
    crate::guest::write_bytes(&mut ctx.memory, buf, b"bc");
    assert!(write(&mut ctx, w2, 2));
    assert_eq!(info_of(&mut ctx, slot).map(|i| [i[1], i[2]]), Some([1, 2]));
    assert!(write(&mut ctx, w2, 0));
    assert_eq!(info_of(&mut ctx, slot).map(|i| [i[1], i[2]]), Some([1, 3]));
    assert!(read(&mut ctx, slot, 16));
    assert_eq!((rd(&ctx, count), ctx.memory.read::<u8>(buf)), (1, b'a'));
    assert_eq!(info_of(&mut ctx, slot).map(|i| [i[1], i[2]]), Some([2, 2]));
    assert!(read(&mut ctx, slot, 16));
    assert_eq!(rd(&ctx, count), 2);
    assert_eq!(ctx.memory.read::<[u8; 2]>(buf), *b"bc");
    assert_eq!(info_of(&mut ctx, slot).map(|i| [i[1], i[2]]), Some([0, 1]));
    assert!(read(&mut ctx, slot, 16));
    assert_eq!(rd(&ctx, count), 0);
    assert_eq!(
        info_of(&mut ctx, slot).map(|i| [i[1], i[2]]),
        Some([NO_MESSAGE, 0])
    );
    // A message larger than the buffer stays queued.
    assert!(write(&mut ctx, w1, 2));
    assert!(!read(&mut ctx, slot, 1));
    assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
    assert_eq!(info_of(&mut ctx, slot).map(|i| [i[1], i[2]]), Some([2, 1]));
    assert!(read(&mut ctx, slot, 2));
    // The client isn't the mailslot.
    assert!(info_of(&mut ctx, w1).is_none());
    assert_eq!(last_error(), ERROR_INVALID_HANDLE);
    for h in [w1, w2, slot] {
        assert!(CloseHandle(&mut ctx, h));
    }
    // Closed: the name is free and no client opens.
    assert_eq!(open(&mut ctx, GENERIC_WRITE), invalid);

    // The read timeout (mailslot.c:389-399): an empty mailslot's read fails with
    // ERROR_SEM_TIMEOUT once it has passed; SetMailslotInfo changes it.
    let slot = CreateMailslotA(&mut ctx, Ptr::new(path), 0, 50, 0);
    assert_ne!(slot, invalid);
    let t0 = GetTickCount(&mut ctx);
    assert!(!read(&mut ctx, slot, 16));
    assert_eq!(last_error(), ERROR_SEM_TIMEOUT);
    assert!(GetTickCount(&mut ctx).wrapping_sub(t0) >= 45);
    assert!(SetMailslotInfo(&mut ctx, slot, 0));
    assert_eq!(info_of(&mut ctx, slot).map(|i| i[3]), Some(0));
    assert!(CloseHandle(&mut ctx, slot));
}
