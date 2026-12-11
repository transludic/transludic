//! IniFileMapping faked! scope (review of k32minor-fixes bbad2084, traces/review-verdicts/k32minor-fixes
//! in deusex-web): a game's own .ini reads report nothing; win.ini does. Fails on main b6fe2142.

use super::*;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

/// Whether a faked! line naming IniFileMapping has been counted.
fn ini_mapping_faked() -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, _, what, n)| what.contains("IniFileMapping") && *n > 0)
}

// provenance: clean (expected behaviour: Windows' IniFileMapping key maps win.ini and
// system.ini to the registry by default; a program's own .ini is a plain file there too)
/// Reading a game's own .ini reports no IniFileMapping difference (strict mode would
/// stop the game); win.ini does.
#[test]
fn own_ini_files_report_no_ini_file_mapping() {
    in_own_process(
        concat!(module_path!(), "::own_ini_files_report_no_ini_file_mapping"),
        || {
            let mut ctx = context();
            let dir = std::env::temp_dir().join(format!("winapi-k32ini-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Game\0");
            put_a(&mut ctx, 0x2100, b"Key\0");
            put_a(&mut ctx, 0x2200, b"Value\0");
            // (".\\": a bare name is in the Windows directory, PROFILE_Open.)
            put_a(&mut ctx, 0x2300, b".\\settings.ini\0");
            put_a(&mut ctx, 0x2400, b"\0");
            // (The file itself: main's WritePrivateProfileStringA doesn't write yet, issue 1134.)
            std::fs::write(dir.join("settings.ini"), b"[Game]\r\nKey=Value\r\n").unwrap();
            assert_eq!(
                GetPrivateProfileStringA(&mut ctx, 0x2000, 0x2100, 0x2400, 0x3000, 32, 0x2300),
                5
            );
            assert!(!ini_mapping_faked());
            put_a(&mut ctx, 0x2300, b"win.ini\0");
            GetPrivateProfileStringA(&mut ctx, 0x2000, 0x2100, 0x2400, 0x3000, 32, 0x2300);
            assert!(ini_mapping_faked());
        },
    );
}
