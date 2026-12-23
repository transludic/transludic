//! x87 precision control is opt-in (user, 2026-12-21; runtime fpu_pc.rs): by default PC = 24 is
//! ignored, computed at 53 bits and reported once, while RC still applies; THESEUS_X87_PC=1
//! (`set_x87_pc(true)`) rounds to 24 bits as the hardware does.
//!
//! An integration test, so its own process: the setting is global, and the unit tests of PC = 24
//! turn it on.

use std::sync::Mutex;

static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn notice(kind: &'static str, area: &'static str, what: &str) {
    SEEN.lock().unwrap().push(format!("{kind} {area}: {what}"));
}

/// 1/3 under PC = 24, RC nearest (fldcw 0x007f), as the host x87 computes it (x87oracle fdiv 07f
/// 3ff0000000000000 4008000000000000: m64=3fd5555560000000).
const THIRD_PC24: u64 = 0x3fd5_5555_6000_0000;
/// 1/3 at 53 bits, as the host x87 computes it with PC = 53: RC nearest (fdiv 27f: m64=
/// 3fd5555555555555) and RC up (fdiv a7f: m64=3fd5555555555556).
const THIRD_53: u64 = 0x3fd5_5555_5555_5555;
const THIRD_53_UP: u64 = 0x3fd5_5555_5555_5556;

#[test]
fn precision_control_is_ignored_by_default_and_reported() {
    runtime::set_x87_notice(notice);
    assert!(!runtime::x87_pc_on(), "off by default");
    assert!(
        runtime::x87_cw_plain(0x007f),
        "PC 24, RC nearest computes as plain"
    );
    assert_eq!(runtime::x87_div(0x007f, 1.0, 3.0).to_bits(), THIRD_53);
    assert_eq!(runtime::x87_mul(0x007f, 1.0 / 3.0, 1.0).to_bits(), THIRD_53);
    // RC still applies: PC 24 with RC up rounds up at 53 bits.
    assert_eq!(runtime::x87_div(0x087f, 1.0, 3.0).to_bits(), THIRD_53_UP);
    runtime::note_control(0x007f);
    runtime::note_control(0x007f);
    let seen = SEEN.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "reported once: {seen:?}");
    assert!(
        seen[0].starts_with("differs x87: ") && seen[0].contains("ignored"),
        "{seen:?}"
    );

    // Opted in: the hardware's 24-bit result.
    let _pc = runtime::x87_pc_scope(true);
    assert!(!runtime::x87_cw_plain(0x007f));
    assert_eq!(runtime::x87_div(0x007f, 1.0, 3.0).to_bits(), THIRD_PC24);
}
