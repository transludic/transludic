// provenance: clean (recorded rows of a review probe, winapi's doom_rev_plain.wine.txt)
//! VarBstrFromDate against further recorded rows:
//! "# oleaut32: build_module Loaded L"C:\\windows\\system32\\oleaut32.dll" ...: builtin".

use super::*;
use crate::recorded3625::row;
use crate::test_util::in_own_process;

const REV: &str = include_str!("../../../winapi/src/user32/testdata/doom_rev_plain.wine.txt");
const OUT: u32 = 0x1_0000;

#[test]
fn dates_that_round_to_midnight_and_the_nls_flag_as_recorded() {
    in_own_process(
        concat!(
            module_path!(),
            "::dates_that_round_to_midnight_and_the_nls_flag_as_recorded"
        ),
        || {
            let ctx = &mut crate::test_util::context_of(0x4_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x1_0000);
            let mut wrong = Vec::new();
            for (label, date, flags) in [
                ("1.000001", 1.000001, 0),
                ("40000.999995", 40000.999995, 0),
                ("0.25 LOCALE_USE_NLS", 0.25, 0x1000_0000),
            ] {
                ctx.memory.write::<u32>(OUT, 0);
                let hr = VarBstrFromDate(ctx, date, 0x409, flags, OUT);
                assert_eq!(hr, 0, "{label}");
                let at = ctx.memory.read::<u32>(OUT);
                let len = ctx.memory.read::<u32>(at - 4) / 2;
                let units: Vec<u16> = (0..len)
                    .map(|i| ctx.memory.read::<u16>(at + 2 * i))
                    .collect();
                let got = format!("{hr:x} \"{}\"", String::from_utf16_lossy(&units));
                let want = row(REV, &format!("VarBstrFromDate {label}"));
                if got != want {
                    wrong.push(format!("{label}: {got}, recorded {want}"));
                }
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}
