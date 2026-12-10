//! CompareString's sort locale and what it reports through the faked registry.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

/// The faked line for a locale compared with the default sort.
const DEFAULT_SORT_FAKE: &str = "CompareString: a locale with no section of its own in the sort table compares with the default sort";

fn faked_default_sort() -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, _, what, _)| *what == DEFAULT_SORT_FAKE)
}

// provenance: clean (expected behaviour: Microsoft's sort table has a section for Czech,
// 0x0405; a locale sorting with its own section is Windows' behaviour, nothing faked)
/// CompareStringW in Czech (a locale whose section Microsoft's sort table has) isn't reported
/// as falling back to the default sort; nor is en-US.
#[test]
fn locale_with_a_sort_section_isnt_faked() {
    in_own_process(
        concat!(module_path!(), "::locale_with_a_sort_section_isnt_faked"),
        || {
            let mut ctx = context();
            for (i, u) in "ch".encode_utf16().chain([0]).enumerate() {
                ctx.memory.write::<u16>(0x2000 + 2 * i as u32, u);
            }
            for (i, u) in "h".encode_utf16().chain([0]).enumerate() {
                ctx.memory.write::<u16>(0x2100 + 2 * i as u32, u);
            }
            for lcid in [0x0405u32, 0x0409] {
                let r = CompareStringW(
                    &mut ctx,
                    lcid,
                    0,
                    Ptr::new(0x2000),
                    -1,
                    Ptr::new(0x2100),
                    -1,
                );
                assert_ne!(r, 0, "lcid {lcid:#x}");
            }
            assert!(!faked_default_sort());
        },
    );
}
