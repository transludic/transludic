//! Tests for _splitpath MBCS lead-byte handling and _searchenv quoted semicolons (A1-28).

use super::mbcp::*;
use super::path::*;
use crate::test_util::{context_of, in_own_process};

fn put_bytes(ctx: &mut runtime::Context, addr: u32, b: &[u8]) {
    for (i, &c) in b.iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, c);
    }
}

#[test]
fn splitpath_respects_mbcs_lead_bytes() {
    in_own_process(
        concat!(module_path!(), "::splitpath_respects_mbcs_lead_bytes"),
        || {
            let mut ctx = context_of(0x40_0000);
            let path = 0x2000;
            let drv = 0x2100;
            let dir = 0x2200;
            let fname = 0x2400;
            let ext = 0x2600;
            // "c:\\\x83\x5c\x83\x74\x83\x67.bin" (0x5c is '\\' when SBCS, trail byte in CP932)
            let bytes = b"c:\\\x83\x5c\x83\x74\x83\x67.bin";
            put_bytes(&mut ctx, path, bytes);

            assert_eq!(_setmbcp(&mut ctx, 1252), 0);
            _splitpath(&mut ctx, path, drv, dir, fname, ext);
            assert_eq!(ctx.memory.read_cstr(drv), b"c:");
            assert_eq!(ctx.memory.read_cstr(dir), b"\\\x83\x5c");
            assert_eq!(ctx.memory.read_cstr(fname), b"\x83\x74\x83\x67");
            assert_eq!(ctx.memory.read_cstr(ext), b".bin");

            assert_eq!(_setmbcp(&mut ctx, 932), 0);
            _splitpath(&mut ctx, path, drv, dir, fname, ext);
            assert_eq!(ctx.memory.read_cstr(drv), b"c:");
            assert_eq!(ctx.memory.read_cstr(dir), b"\\");
            assert_eq!(ctx.memory.read_cstr(fname), b"\x83\x5c\x83\x74\x83\x67");
            assert_eq!(ctx.memory.read_cstr(ext), b".bin");
        },
    );
}

#[test]
fn searchenv_keeps_semicolons_inside_quotes() {
    in_own_process(
        concat!(module_path!(), "::searchenv_keeps_semicolons_inside_quotes"),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-searchenv-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("a;b")).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write(dir.join("a;b").join("hit.dat"), b"ok").unwrap();
            let mut ctx = super::tests::ctx();
            let env_set = 0x2000;
            put_bytes(&mut ctx, env_set, b"MYSEARCH=\"C:\\a;b\";C:\\other");
            assert_eq!(super::environ::_putenv(&mut ctx, env_set), 0);
            let file = 0x2100;
            let env = 0x2200;
            let out = 0x2300;
            put_bytes(&mut ctx, file, b"hit.dat");
            put_bytes(&mut ctx, env, b"MYSEARCH");
            _searchenv(&mut ctx, file, env, out);
            assert_eq!(ctx.memory.read_str(out), "C:\\a;b\\hit.dat");
        },
    );
}
