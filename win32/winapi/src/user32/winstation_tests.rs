//! Window stations. The checks are ported from Wine's dlls/user32/tests/winstation.c
//! test_handles; those values are what Windows returns, since the test passes there. The
//! station-name sizes follow dlls/user32/winstation.c GetUserObjectInformationA. No expected value
//! comes from this implementation's own output. The test runs in a process of its own because the
//! stations are the process's.

use runtime::Context;

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const WINSTA_ALL_ACCESS: u32 = 0x37f;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const UOI_NAME: u32 = 2;
const UOI_TYPE: u32 = 3;

/// Writes `s` NUL-terminated at `at` (ANSI); returns `at`.
fn put(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
    at
}

fn read(ctx: &Context, at: u32) -> String {
    let mut s = String::new();
    for i in 0.. {
        let b = ctx.memory.read::<u8>(at + i);
        if b == 0 {
            break;
        }
        s.push(b as char);
    }
    s
}

#[test]
fn window_stations() {
    in_own_process(concat!(module_path!(), "::window_stations"), || {
        let mut ctx = context_of(0x10000);
        let ctx = &mut ctx;
        let (name, buf, needed) = (0x1000, 0x2000, 0x3000);

        // winstation.c:131-133: the same process station each call; it can't be closed.
        let w1 = GetProcessWindowStation(ctx);
        assert_ne!(w1, 0);
        assert_eq!(GetProcessWindowStation(ctx), w1);
        assert!(!CloseWindowStation(ctx, w1));

        // :156-170: creating WinSta0 opens it (another handle), closable.
        put(ctx, name, "WinSta0");
        let w2 = CreateWindowStationA(ctx, name, 0, WINSTA_ALL_ACCESS, 0);
        assert_ne!(w2, 0);
        assert_ne!(w2, w1);
        assert!(CloseWindowStation(ctx, w2));

        // :175-178: opening it by name, case-insensitive.
        put(ctx, name, "winsta0");
        let w2 = OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS);
        assert_ne!(w2, 0);
        assert_ne!(w2, w1);
        assert!(CloseWindowStation(ctx, w2));

        // :180-181: no such station.
        put(ctx, name, "dummy name");
        assert_eq!(OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS), 0);

        // :184-197: a mutex's name doesn't stop a station of that name; a second handle opens the
        // same station; closing both destroys it.
        put(ctx, name, "foobar");
        let w2 = CreateWindowStationA(ctx, name, 0, WINSTA_ALL_ACCESS, 0);
        assert_ne!(w2, 0);
        let w3 = OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS);
        assert_ne!(w3, 0);
        assert_ne!(w3, w2);
        assert!(CloseWindowStation(ctx, w2));
        assert!(CloseWindowStation(ctx, w3));
        assert_eq!(OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS), 0);

        // :199-216: the process's station can't be closed until another one replaces it.
        put(ctx, name, "foobar1");
        let w2 = CreateWindowStationA(ctx, name, 0, WINSTA_ALL_ACCESS, 0);
        assert_ne!(w2, 0);
        put(ctx, name, "foobar2");
        let w3 = CreateWindowStationA(ctx, name, 0, WINSTA_ALL_ACCESS, 0);
        assert_ne!(w3, 0);
        assert!(SetProcessWindowStation(ctx, w2));
        assert!(!CloseWindowStation(ctx, w2));
        assert!(SetProcessWindowStation(ctx, w3));
        assert!(CloseWindowStation(ctx, w2));

        // :223-226: an empty name opens nothing until the default station exists.
        set_last_error(0xdeadbeef);
        put(ctx, name, "");
        assert_eq!(OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS), 0);
        assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);

        // :228-247: "" creates the default station; its name is "Service-0x<luid>$"; "" opens it.
        let w2 = CreateWindowStationA(ctx, name, 0, WINSTA_ALL_ACCESS, 0);
        assert_ne!(w2, 0);
        assert!(GetUserObjectInformationA(
            ctx, w2, UOI_NAME, buf, 29, needed
        ));
        let got = read(ctx, buf);
        assert!(got.starts_with("Service-0x") && got.ends_with('$'), "{got}");
        let w3 = OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS);
        assert_ne!(w3, 0);
        assert!(CloseWindowStation(ctx, w3));
        assert!(CloseWindowStation(ctx, w2));

        // :249-255: so does NULL.
        let w2 = CreateWindowStationA(ctx, 0, 0, WINSTA_ALL_ACCESS, 0);
        assert_ne!(w2, 0);
        assert!(GetUserObjectInformationA(
            ctx, w2, UOI_NAME, buf, 29, needed
        ));
        assert_eq!(read(ctx, buf), got);
        assert!(CloseWindowStation(ctx, w2));

        // :258-268: a backslash in the name: ERROR_PATH_NOT_FOUND.
        set_last_error(0xdeadbeef);
        put(ctx, name, "foo\\bar");
        assert_eq!(CreateWindowStationA(ctx, name, 0, WINSTA_ALL_ACCESS, 0), 0);
        assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
        set_last_error(0xdeadbeef);
        assert_eq!(OpenWindowStationA(ctx, name, true, WINSTA_ALL_ACCESS), 0);
        assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);

        // GetUserObjectInformationA (dlls/user32/winstation.c): UOI_TYPE is "WindowStation"; a
        // short buffer is ERROR_INSUFFICIENT_BUFFER with the size needed in UTF-16 bytes, NUL
        // included.
        let cur = w3_type_handle(ctx);
        assert!(GetUserObjectInformationA(
            ctx, cur, UOI_TYPE, buf, 64, needed
        ));
        assert_eq!(read(ctx, buf), "WindowStation");
        assert_eq!(ctx.memory.read::<u32>(needed), 14);
        set_last_error(0);
        assert!(!GetUserObjectInformationA(
            ctx, cur, UOI_TYPE, buf, 4, needed
        ));
        assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
        assert_eq!(ctx.memory.read::<u32>(needed), 28);
    });
}

/// The process's current station (foobar2 by then).
fn w3_type_handle(ctx: &mut Context) -> u32 {
    GetProcessWindowStation(ctx)
}
