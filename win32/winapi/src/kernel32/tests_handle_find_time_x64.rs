//! tests_handle_find_time.rs's functions from 64-bit code: an 8-byte *phModule, a HANDLE in
//! rax, arguments past the fourth on the stack.

use super::tests_handle_find_time::*;
use super::*;
use crate::test_util::{call_win64, context, in_own_process};
use runtime::Context;

const NAME: u32 = 0x2000;
const DATA: u32 = 0x3000;
const MODULE: u32 = 0x2800;

#[test]
fn module_handle_is_eight_bytes() {
    in_own_process(
        concat!(module_path!(), "::module_handle_is_eight_bytes"),
        || {
            let mut ctx = with_image();
            let get = |ctx: &mut Context, wrapper, flags: u64, name: u32| {
                ctx.memory
                    .write::<[u64; 2]>(MODULE, [0xcccc_cccc_cccc_cccc; 2]);
                let args = [flags, u64::from(name), u64::from(MODULE)];
                let ok = call_win64(ctx, wrapper, &args);
                let [module, after] = ctx.memory.read::<[u64; 2]>(MODULE);
                assert_eq!(after, 0xcccc_cccc_cccc_cccc);
                (ok, module)
            };
            for wrapper in [GetModuleHandleExA_win64, GetModuleHandleExW_win64] {
                assert_eq!(get(&mut ctx, wrapper, 0, 0), (1, u64::from(BASE)));
                assert_eq!(
                    get(&mut ctx, wrapper, 4, BASE + 0x1234),
                    (1, u64::from(BASE))
                );
                assert_eq!(get(&mut ctx, wrapper, 4, 0x0eef_dead), (0, 0));
                assert_eq!(GetLastError(&mut ctx), 126);
                assert_eq!(get(&mut ctx, wrapper, 3, 0), (0, 0));
                assert_eq!(GetLastError(&mut ctx), 87);
            }
        },
    );
}

#[test]
fn find_first_file_ex_a() {
    in_own_process(concat!(module_path!(), "::find_first_file_ex_a"), || {
        let mut ctx = context();
        init_state(BASE, 0..0);
        let dir = one_file("winapi-findex-x64");
        put(&mut ctx, NAME, "longfile*");
        // lpFileName, fInfoLevelId, lpFindFileData, fSearchOp, lpSearchFilter, flags.
        let mut args = [u64::from(NAME), 1, u64::from(DATA), 0, 0, 0];
        let h = call_win64(&mut ctx, FindFirstFileExA_win64, &args);
        assert_ne!(h, u64::MAX);
        assert_eq!(text(&ctx, DATA + 44), "longfilename.data");
        assert_eq!(call_win64(&mut ctx, FindClose_win64, &[h]), 1);
        // The sixth argument: an unknown flag.
        args[5] = 8;
        assert_eq!(
            call_win64(&mut ctx, FindFirstFileExA_win64, &args),
            u64::MAX,
            "INVALID_HANDLE_VALUE, sign-extended"
        );
        assert_eq!(GetLastError(&mut ctx), 87);
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn time_functions() {
    let mut ctx = context();
    let before = call_win64(&mut ctx, GetTickCount64_win64, &[]);
    assert_eq!(
        call_win64(&mut ctx, QueryUnbiasedInterruptTime_win64, &[DATA.into()]),
        1
    );
    assert!(ctx.memory.read::<u64>(DATA) >= before * 10_000);
    put_zone(
        &mut ctx,
        &Zone {
            bias: -600,
            standard: date(10, 5, 3),
            standard_bias: 0,
            daylight: date(3, 5, 2),
            daylight_bias: -60,
        },
    );
    ctx.memory
        .write::<[u16; 8]>(UTC, [2004, 3, 0, 27, 16, 0, 0, 0]);
    let args = [ZONE, UTC, LOCAL].map(u64::from);
    assert_eq!(
        call_win64(&mut ctx, SystemTimeToTzSpecificLocalTime_win64, &args),
        1
    );
    assert_eq!(
        ctx.memory.read::<[u16; 8]>(LOCAL),
        [2004, 3, 0, 28, 3, 0, 0, 0]
    );
    for wrapper in [
        GetUserDefaultUILanguage_win64,
        GetSystemDefaultUILanguage_win64,
    ] {
        assert_eq!(call_win64(&mut ctx, wrapper, &[]), 0x409);
    }
}
