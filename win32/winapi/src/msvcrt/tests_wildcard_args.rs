//! Tests for doWildCard expansion in __getmainargs / __wgetmainargs (A1-26).

use super::startup::*;
use crate::test_util::in_own_process;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

#[test]
fn getmainargs_expands_unquoted_wildcards_only() {
    in_own_process(
        concat!(
            module_path!(),
            "::getmainargs_expands_unquoted_wildcards_only"
        ),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-wildargs-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("wt")).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write(dir.join("wt").join("a"), b"1").unwrap();
            std::fs::write(dir.join("wt").join("test"), b"2").unwrap();
            let mut ctx = super::tests::ctx();

            let cmd_addr = 0x2000;
            put_a(&mut ctx, cmd_addr, "prog.exe data *\\* wt/* \"wt/*\"");
            crate::kernel32::lock().command_line.command_line_8 = cmd_addr;

            let argc_p = 0x2400;
            let argv_p = 0x2404;
            let envp_p = 0x2408;

            // Without wildcards: 5 args, unexpanded.
            assert_eq!(__getmainargs(&mut ctx, argc_p, argv_p, envp_p, 0, 0), 0);
            assert_eq!(ctx.memory.read::<u32>(argc_p), 5);
            let p_argc = super::__p___argc(&mut ctx);
            assert_eq!(ctx.memory.read::<u32>(p_argc), 5);

            // With wildcards: wt/* expands to wt/a and wt/test, while *\* and quoted "wt/*" stay literal.
            assert_eq!(__getmainargs(&mut ctx, argc_p, argv_p, envp_p, 1, 0), 0);
            assert_eq!(ctx.memory.read::<u32>(argc_p), 6);
            assert_eq!(ctx.memory.read::<u32>(p_argc), 6);
            let arr = ctx.memory.read::<u32>(argv_p);
            let mut got: Vec<String> = (0..6)
                .map(|i| {
                    let s = ctx.memory.read::<u32>(arr + i * 4);
                    ctx.memory.read_str(s)
                })
                .collect();
            assert_eq!(got[0], "prog.exe");
            assert_eq!(got[1], "data");
            assert_eq!(got[2], "*\\*");
            let mut mid = vec![got[3].clone(), got[4].clone()];
            mid.sort();
            assert_eq!(mid, vec!["wt/a", "wt/test"]);
            assert_eq!(got.pop().unwrap(), "wt/*");

            // Adding a new file and calling again picks up the new entry.
            std::fs::write(dir.join("wt").join("b"), b"3").unwrap();
            assert_eq!(__getmainargs(&mut ctx, argc_p, argv_p, envp_p, 1, 0), 0);
            assert_eq!(ctx.memory.read::<u32>(argc_p), 7);
        },
    );
}
