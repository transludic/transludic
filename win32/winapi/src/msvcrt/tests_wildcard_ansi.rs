//! Tests that wildcard expansion in __getmainargs converts between ANSI (cp1252) and host UTF-8
//! in both directions (C10).

use super::startup::*;
use crate::test_util::in_own_process;

fn put_bytes(ctx: &mut runtime::Context, addr: u32, bytes: &[u8]) {
    for (i, &b) in bytes.iter().chain(&[0u8]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

#[test]
fn getmainargs_wildcard_uses_ansi_codepage() {
    in_own_process(
        concat!(module_path!(), "::getmainargs_wildcard_uses_ansi_codepage"),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-wildansi-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let sub = dir.join("d\u{00e9}"); // "dé"
            std::fs::create_dir_all(&sub).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            // Create files with cp1252-representable non-ASCII names: "é1.txt" (0xe9) and "€2.txt" (0x80).
            std::fs::write(dir.join("\u{00e9}1.txt"), b"1").unwrap();
            std::fs::write(sub.join("\u{20ac}2.txt"), b"2").unwrap();
            let mut ctx = super::tests::ctx();

            // Command line in ANSI (cp1252): `prog.exe <0xe9>*.txt d<0xe9>\*.txt`
            let mut cmd = Vec::new();
            cmd.extend_from_slice(b"prog.exe ");
            cmd.extend_from_slice(b"\xe9*.txt ");
            cmd.extend_from_slice(b"d\xe9\\*.txt");
            let cmd_addr = 0x2000;
            put_bytes(&mut ctx, cmd_addr, &cmd);
            crate::kernel32::lock().command_line.command_line_8 = cmd_addr;

            let argc_p = 0x2400;
            let argv_p = 0x2404;
            let envp_p = 0x2408;

            assert_eq!(__getmainargs(&mut ctx, argc_p, argv_p, envp_p, 1, 0), 0);
            assert_eq!(ctx.memory.read::<u32>(argc_p), 3);
            let arr = ctx.memory.read::<u32>(argv_p);
            let got: Vec<Vec<u8>> = (0..3)
                .map(|i| {
                    let s = ctx.memory.read::<u32>(arr + i * 4);
                    ctx.memory.read_cstr(s).to_vec()
                })
                .collect();
            assert_eq!(got[0], b"prog.exe");
            // Expanded name must be cp1252 bytes, not UTF-8 (`0xc3 0xa9`).
            assert_eq!(got[1], b"\xe91.txt");
            // Directory prefix and matched file name must both be cp1252 (`0xe9` and `0x80`).
            assert_eq!(got[2], b"d\xe9\\\x802.txt");

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
