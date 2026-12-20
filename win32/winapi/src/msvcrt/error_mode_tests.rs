//! _set_error_mode (issue 2171). source=native-ms: the expected values are the lines deusex-web's
//! tools/wineprobe/msvcrt_set_error_mode.c printed with Microsoft's msvcrt.dll 6.00.8797.0
//! (undyingdemo; probes/msvcrt_set_error_mode.native.txt). Wine's builtin msvcrt
//! (probes/msvcrt_set_error_mode.wine.txt) stores 4, -1 and 16 unchecked; Microsoft's refuses
//! them with -1 and keeps the mode, and that is what we follow.

use super::tests::ctx;
use super::*;
use crate::test_util::in_own_process;

const MS600: &str = include_str!("probes/msvcrt_set_error_mode.native.txt");
const WINE: &str = include_str!("probes/msvcrt_set_error_mode.wine.txt");

/// The probe's `_set_error_mode(<mode>)=<ret> errno=<errno>` lines, in order.
fn calls(probe: &str) -> Vec<(i32, i32, i32)> {
    probe
        .lines()
        .filter_map(|l| l.strip_prefix("_set_error_mode("))
        .map(|l| {
            let (mode, rest) = l.split_once(")=").unwrap();
            let (ret, errno) = rest.split_once(" errno=").unwrap();
            (
                mode.parse().unwrap(),
                ret.parse().unwrap(),
                errno.parse().unwrap(),
            )
        })
        .collect()
}

/// Every call in Microsoft's probe, replayed in order from the initial mode (each line depends
/// on the mode the previous ones left).
#[test]
fn set_error_mode_matches_native_ms() {
    in_own_process(
        concat!(module_path!(), "::set_error_mode_matches_native_ms"),
        || {
            assert!(MS600.contains("export _set_error_mode: yes"));
            let mut ctx = ctx();
            let rows = calls(MS600);
            assert_eq!(rows.len(), 15, "probe rows");
            for (mode, want, want_errno) in rows {
                set_errno(&mut ctx, 0);
                assert_eq!(
                    _set_error_mode(&mut ctx, mode),
                    want,
                    "_set_error_mode({mode})"
                );
                assert_eq!(
                    errno_value(&mut ctx),
                    want_errno,
                    "_set_error_mode({mode}) errno"
                );
            }
            assert_eq!(error_mode(), _OUT_TO_DEFAULT);
        },
    );
}

/// A refused value leaves errno as it was (Microsoft's returns -1 with errno untouched, not
/// EINVAL), and leaves the mode as it was.
#[test]
fn set_error_mode_refusal_keeps_mode_and_errno() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_error_mode_refusal_keeps_mode_and_errno"
        ),
        || {
            let mut ctx = ctx();
            assert_eq!(_set_error_mode(&mut ctx, _OUT_TO_MSGBOX), _OUT_TO_DEFAULT);
            set_errno(&mut ctx, ENOENT);
            for bad in [4, -1, 16, i32::MIN, i32::MAX] {
                assert_eq!(_set_error_mode(&mut ctx, bad), -1, "{bad}");
                assert_eq!(errno_value(&mut ctx), ENOENT, "{bad}: errno");
                assert_eq!(_set_error_mode(&mut ctx, _REPORT_ERRMODE), _OUT_TO_MSGBOX);
            }
        },
    );
}

/// Where Wine differs: its builtin stores the out-of-range values. The Wine probe must show
/// that, so a later Wine change that matches Microsoft's is noticed here.
#[test]
fn set_error_mode_wine_differs_on_invalid_values() {
    let wine = calls(WINE);
    let ms = calls(MS600);
    assert_eq!(wine.len(), ms.len());
    let differing: Vec<i32> = wine
        .iter()
        .zip(&ms)
        .filter(|(w, m)| w != m)
        .map(|(w, _)| w.0)
        .collect();
    assert_eq!(differing, [4, 3, -1, 3, 3, 0]);
}
