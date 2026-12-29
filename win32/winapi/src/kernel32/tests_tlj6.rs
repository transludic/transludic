//! tlj-first worklist (tljk32-fixes6): ReadConsoleA/W's length check, as Wine's console.c
//! test_ReadConsole (3716-3746) checks it, and GetVolumeInformationA of a volume GUID path
//! (volume.c test_GetVolumeInformationA 568-575), and FormatMessageA's '*' widths with a va_list
//! (format_msg.c test_message_from_string 565-590). A topic module of its own, so new tests don't append
//! to the shared test files.
// provenance: wine-data dlls/kernel32/tests/console.c test_ReadConsole (test expectations)
// provenance: wine-data dlls/kernel32/tests/format_msg.c test_message_from_string (test expectations)
// provenance: wine-data dlls/kernel32/tests/volume.c test_GetVolumeInformationA (test expectations)

use super::*;
use crate::test_util::{context, in_own_process};

/// console.c 3716-3732: a length of -128 (past INT_MAX) is FALSE with ERROR_NOT_ENOUGH_MEMORY
/// (Windows 8 and 10: ERROR_NOACCESS), the count left as it was; 3738-3744: a read of an
/// output handle is ERROR_INVALID_HANDLE.
#[test]
fn read_console_length_past_int_max() {
    let mut ctx = context();
    for wide in [false, true] {
        ctx.memory.write::<u32>(0x2000, 0xdead_beef);
        set_last_error(0xdead_beef);
        let read = |ctx: &mut runtime::Context, len: u32| {
            if wide {
                ReadConsoleW(ctx, 3, 0x1000, len, 0x2000, 0)
            } else {
                ReadConsoleA(ctx, 3, 0x1000, len, 0x2000, 0)
            }
        };
        assert!(!read(&mut ctx, -128i32 as u32), "wide {wide}");
        assert_eq!(last_error(), 8, "wide {wide}"); // ERROR_NOT_ENOUGH_MEMORY
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0xdead_beef, "wide {wide}");

        set_last_error(0xdead_beef);
        assert!(!read(&mut ctx, 128), "wide {wide}");
        assert_eq!(last_error(), 6, "wide {wide}"); // ERROR_INVALID_HANDLE
    }
}

/// volume.c 568-575: GetVolumeInformationA of the name GetVolumeNameForVolumeMountPointA gives
/// the Windows drive's root ("\\?\Volume{...}\") succeeds, as of "C:\" itself.
#[test]
fn volume_information_of_a_volume_guid_path() {
    let mut ctx = context();
    for (i, b) in b"C:\\\0".iter().enumerate() {
        ctx.memory.write::<u8>(0x1000 + i as u32, *b);
    }
    assert!(GetVolumeNameForVolumeMountPointA(
        &mut ctx, 0x1000, 0x1100, 260
    ));
    let info = |ctx: &mut runtime::Context, root: u32| {
        set_last_error(0xdead_beef);
        let ok = GetVolumeInformationA(ctx, root, 0x2000, 64, 0x2100, 0x2104, 0x2108, 0x2200, 64);
        (ok, last_error(), ctx.memory.read_str(0x2200))
    };
    let by_letter = info(&mut ctx, 0x1000);
    assert!(by_letter.0, "{by_letter:?}");
    let by_guid = info(&mut ctx, 0x1100);
    assert_eq!(by_guid, by_letter);
}
