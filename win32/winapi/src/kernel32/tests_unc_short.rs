//! GetShortPathName of a UNC path (issue 2510): the admin-share walk tests_unc_long pins
//! (Wine's path.c 1208-1240) is GetLongPathName's only. Wine's GetShortPathNameW
//! (dlls/kernelbase/file.c) has no UNC case and no test pins Windows' answer, so a UNC path keeps
//! main's behaviour, returned as given, declared with a soft faked!: this pins that declared
//! behaviour, not an oracle value.
// provenance: clean (declared behaviour, see above)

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
fn short_path_of_the_admin_share_is_as_given() {
    in_own_process(
        concat!(
            module_path!(),
            "::short_path_of_the_admin_share_is_as_given"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32uncshort");
            std::fs::create_dir_all(dir.join("Long Directory")).unwrap();
            std::fs::write(dir.join("Long Directory/longfilename.tmp"), b"x").unwrap();

            let host = super::COMPUTER_NAME;
            for unc in [
                format!("\\\\{host}\\C$\\Long Directory\\longfilename.tmp"),
                "\\\\otherhost\\C$\\Long Directory".to_string(),
            ] {
                put_a(&mut ctx, NAME, &unc);
                assert_eq!(
                    GetShortPathNameA(&mut ctx, NAME, OUT, 260),
                    unc.len() as u32,
                    "{unc}"
                );
                assert_eq!(ctx.memory.read_str(OUT), unc);
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
