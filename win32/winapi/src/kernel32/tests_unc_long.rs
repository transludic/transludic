//! GetLongPathNameA of \\<computer name>\C$\<short components> (issue 2462). Once GetShortPathName
//! returned real 8.3 names, Wine's path.c test_GetLongPathNameA failed at 1220/1230/1239 ("Wrong
//! length 31, expected 39"): the UNC path came back as given. Expected values: path.c 1186-1240
//! (todo_wine there, so Windows' behaviour): the admin share of this computer is walked as the
//! drive path it names, the short components coming back long; the length counts the
//! terminating zero when the buffer is too small and not on success; a too-small buffer is not
//! touched. Other hosts keep Wine's as-given result (kernelbase/file.c GetLongPathNameW).

use super::*;
use crate::test_util::{context, in_own_process};

const NAME: u32 = 0x2000;
const OUT: u32 = 0x2400;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

#[test]
fn local_admin_share_expands_short_components() {
    in_own_process(
        concat!(
            module_path!(),
            "::local_admin_share_expands_short_components"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32unclong");
            std::fs::create_dir_all(dir.join("Long Directory")).unwrap();
            std::fs::write(dir.join("Long Directory/longfilename.tmp"), b"x").unwrap();

            let host = super::COMPUTER_NAME;
            put_a(&mut ctx, NAME, "C:\\Long Directory\\longfilename.tmp");
            assert!(GetShortPathNameA(&mut ctx, NAME, OUT, 260) > 0);
            let short = ctx.memory.read_str(OUT).to_string();
            assert_eq!(short, "C:\\LONGDI~1\\LONGFI~1.TMP");

            let unc_short = format!("\\\\{host}\\C$\\LONGDI~1\\LONGFI~1.TMP");
            let longpath = format!("\\\\{host}\\C$\\Long Directory\\longfilename.tmp");
            let explength = longpath.len() as u32 + 1;
            put_a(&mut ctx, NAME, &unc_short);
            // path.c 1210, 1222: the size needed, zero included.
            assert_eq!(GetLongPathNameA(&mut ctx, NAME, 0, 0), explength);
            ctx.memory.write::<u8>(OUT, 0);
            // 1226-1231: a buffer of the short path's length is too small and stays untouched.
            let small = unc_short.len() as u32;
            assert_eq!(GetLongPathNameA(&mut ctx, NAME, OUT, small), explength);
            assert_eq!(ctx.memory.read::<u8>(OUT), 0);
            // 1233-1240: success gives the long path, its length without the zero.
            assert_eq!(
                GetLongPathNameA(&mut ctx, NAME, OUT, explength),
                explength - 1
            );
            assert!(ctx.memory.read_str(OUT).eq_ignore_ascii_case(&longpath));

            // Another host's share is returned as given (Wine's FIXME path).
            let other = "\\\\otherhost\\C$\\LONGDI~1";
            put_a(&mut ctx, NAME, other);
            assert_eq!(
                GetLongPathNameA(&mut ctx, NAME, OUT, 260),
                other.len() as u32
            );
            assert_eq!(ctx.memory.read_str(OUT), other);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
