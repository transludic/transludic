//! InitCommonControls registers no class and says so (faked!), by name and by ordinal.

use super::*;

#[test]
fn init_common_controls_is_logged() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::init_common_controls_is_logged"),
        || {
            let mut ctx = crate::test_util::context();
            let hits = || {
                crate::faked::snapshot()
                    .iter()
                    .filter(|(_, _, what, _)| what.starts_with("InitCommonControls:"))
                    .map(|(.., n)| *n)
                    .sum::<u64>()
            };
            assert_eq!(hits(), 0);
            InitCommonControls(&mut ctx);
            assert_eq!(hits(), 1);
            ordinal17(&mut ctx);
            assert_eq!(hits(), 2);
        },
    );
}
