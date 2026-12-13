//! GetVolumeInformationA on the \\?\Volume{GUID}\ name GetVolumeNameForVolumeMountPointA gives
//! (Wine's kernel32 volume test, volume.c:568-575: "try again with unique volume name").

use super::*;
use crate::test_util::context;

const PATH: u32 = 0x2000;
const BUF: u32 = 0x3000;
const FS: u32 = 0x3400;

fn put_a(ctx: &mut runtime::Context, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(PATH + i as u32, b);
    }
}

fn info(ctx: &mut runtime::Context) -> (bool, u32) {
    set_last_error(0xdead_beef);
    let ok = GetVolumeInformationA(ctx, PATH, 0, 0, 0, 0, 0, FS, 32);
    (ok, GetLastError(ctx))
}

#[test]
fn volume_information_of_a_volume_guid_name() {
    let mut ctx = context();
    put_a(&mut ctx, "c:\\");
    assert!(GetVolumeNameForVolumeMountPointA(&mut ctx, PATH, BUF, 260));
    let name = ctx.memory.read_str(BUF).to_string();
    put_a(&mut ctx, &name);
    assert!(info(&mut ctx).0, "GetVolumeInformationA({name})");
    assert_eq!(ctx.memory.read_str(FS), "NTFS");
    // Without its trailing backslash the name has a directory part (Wine's root check).
    put_a(&mut ctx, name.trim_end_matches('\\'));
    assert_eq!(info(&mut ctx), (false, 144)); // ERROR_DIR_NOT_ROOT
    // A volume that doesn't exist doesn't open (Wine: NtOpenFile fails, ERROR_FILE_NOT_FOUND).
    put_a(
        &mut ctx,
        "\\\\?\\Volume{00000000-0000-0000-0000-000000000000}\\",
    );
    assert_eq!(info(&mut ctx), (false, 2));
}
