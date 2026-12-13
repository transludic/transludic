//! The _mbctype data export (deusex-web issue 1586): Wine's msvcrt string test reads it with
//! GetProcAddress (string.c:5039) and checks it after _setmbcp. Each check prints the lines
//! tools/wineprobe/msvcrt_mbctype.c prints and finds them in the output of Microsoft's
//! msvcrt.dll 6.00 run natively (probes/msvcrt_mbctype.native.txt).

use super::tests::ctx;
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_mbctype.native.txt");

/// The probe's dump of the table at `t`: a header line and eight rows of 32 bytes.
fn dump(c: &mut runtime::Context, t: u32, what: &str) {
    let eof = c.memory.read::<u8>(t);
    super::tests::wine_in(
        MS0,
        &format!("{what}: _getmbcp={} eof={eof:02x}", _getmbcp(c)),
    );
    for row in (0..256u32).step_by(32) {
        let mut line = format!("{what} {row:02x}:");
        for j in 0..32 {
            let b = c.memory.read::<u8>(t + row + j + 1);
            line.push_str(&format!(" {b:02x}"));
        }
        super::tests::wine_in(MS0, &line);
    }
}

#[test]
fn mbctype_follows_setmbcp() {
    in_own_process(concat!(module_path!(), "::mbctype_follows_setmbcp"), || {
        let mut c = ctx();
        assert!(crate::is_data_export("msvcrt", "_mbctype"));
        let t = data_export(&mut c, "_mbctype").expect("msvcrt exports _mbctype");
        dump(&mut c, t, "initial");
        for cp in [1252, 1250, 437, 850, 932, 936, 949, 950, 65001, 0, -3] {
            let r = _setmbcp(&mut c, cp);
            dump(&mut c, t, &format!("cp{cp}(r={r})"));
        }
    });
}

/// A program that imports _mbctype only after _setmbcp sees the page it set.
#[test]
fn mbctype_imported_after_setmbcp() {
    in_own_process(
        concat!(module_path!(), "::mbctype_imported_after_setmbcp"),
        || {
            let mut c = ctx();
            let r = _setmbcp(&mut c, 932);
            let t = data_export(&mut c, "_mbctype").expect("msvcrt exports _mbctype");
            dump(&mut c, t, &format!("cp932(r={r})"));
        },
    );
}
