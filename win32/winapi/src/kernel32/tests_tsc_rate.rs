//! cpu_info::TSC_MHZ against runtime's rdtsc, without a clock: the platform's time source counts
//! nanoseconds (runtime::set_tsc_source), and what rdtsc makes of one second of it must be
//! TSC_MHZ million ticks.

use super::TSC_MHZ;
use crate::test_util::in_own_process;

const SECOND_NS: u64 = 1_000_000_000;

#[test]
fn a_second_of_the_source_is_tsc_mhz_million_ticks() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_second_of_the_source_is_tsc_mhz_million_ticks"
        ),
        || {
            // The source can be set once in a process.
            runtime::set_tsc_source(|| SECOND_NS);
            runtime::tsc_resync();
            assert_eq!(
                runtime::rdtsc(),
                u64::from(TSC_MHZ).saturating_mul(1_000_000)
            );
        },
    );
}
