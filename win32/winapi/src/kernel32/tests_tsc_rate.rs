//! The speed a program reads (~MHz), the rate rdtsc counts at and the speed it measures with
//! rdtsc against QueryPerformanceCounter are one number, for a program of each step of
//! cpu_info's table. No wall clock: the platform's time source is the virtual clock
//! (THESEUS_VCLOCK=1), which stands still until it is moved.

use super::mhz;
use super::tests_program_year::load_program;
use crate::kernel32::{QueryPerformanceCounter, QueryPerformanceFrequency};
use crate::test_util::in_own_process_with_env;
use runtime::Context;

const NAME: u32 = 0x40_1000; // in the test exe's image
const OUT: u32 = 0x40_1100;

fn counter(ctx: &mut Context) -> u64 {
    assert!(QueryPerformanceCounter(ctx, crate::Ptr::new(OUT)));
    ctx.memory.read::<u64>(OUT)
}

fn frequency(ctx: &mut Context) -> u64 {
    assert!(QueryPerformanceFrequency(ctx, crate::Ptr::new(OUT)));
    ctx.memory.read::<u64>(OUT)
}

/// HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0, ~MHz.
fn registry_mhz(ctx: &mut Context) -> u32 {
    let put = |ctx: &mut Context, s: &[u8]| {
        assert!(crate::guest::write_bytes(&mut ctx.memory, NAME, s));
    };
    put(ctx, b"HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0");
    let r = crate::advapi32::RegOpenKeyExA(ctx, 0x8000_0002, NAME, 0, 0x2_0019, OUT);
    assert_eq!(r, 0);
    let key = ctx.memory.read::<u32>(OUT);
    put(ctx, b"~MHz\0");
    ctx.memory.write::<u32>(OUT + 4, 4);
    let r = crate::advapi32::RegQueryValueExA(ctx, key, NAME, 0, 0, OUT, OUT + 4);
    assert_eq!(r, 0);
    ctx.memory.read::<u32>(OUT)
}

fn one_speed(test: &str, stamp: u32, want: u32) {
    in_own_process_with_env(test, &[("THESEUS_VCLOCK", "1")], || {
        let mut ctx = load_program(stamp);
        let ctx = &mut ctx;
        assert_eq!(mhz(), want);
        assert_eq!(registry_mhz(ctx), want);
        let hz = u64::from(want) * 1_000_000;
        // A counter query moves the clock by QUERY_NS and then reads it: with the advance, whole
        // seconds from one query to the next, so neither count is rounded.
        let f = frequency(ctx);
        for seconds in [1u64, 10, 100 * 86_400] {
            let (q1, t1) = (counter(ctx), runtime::rdtsc());
            let ns = seconds * 1_000_000_000 - host::vclock::QUERY_NS;
            host::vclock::advance(std::time::Duration::from_nanos(ns));
            let (q2, t2) = (counter(ctx), runtime::rdtsc());
            assert_eq!(t2 - t1, seconds * hz, "{seconds} s");
            assert_eq!(q2 - q1, seconds * f, "{seconds} s");
            let measured = u128::from(t2 - t1) * u128::from(f) / u128::from(q2 - q1);
            assert_eq!(measured, u128::from(hz), "{seconds} s");
        }
        // The counter is the clock's nanoseconds at that rate, and never stands still.
        let ns = host::vclock::now_ns();
        assert_eq!(runtime::tsc_state().1, ns / 1000 * u64::from(want));
        let mut last = runtime::rdtsc();
        for i in 0..200 {
            if i % 50 == 0 {
                runtime::tsc_resync();
            }
            if i % 70 == 0 {
                host::vclock::advance(std::time::Duration::from_micros(1));
            }
            let t = runtime::rdtsc();
            assert!(t > last, "{last} -> {t}");
            last = t;
        }
    });
}

/// 1 June 2003.
const Y2003: u32 = 1_054_425_600;

/// The frame port 3DAh is on, in ns; its first 1,400,000 are the retrace (bit 3, with bit 0).
const FRAME: u64 = 16_666_667;
const RETRACE: u32 = 0x09;

fn advance(ns: u64) {
    host::vclock::advance(std::time::Duration::from_nanos(ns));
}

/// Move the clock to `ns` after a frame's start.
fn to_phase(ns: u64) {
    advance((ns + FRAME - host::vclock::now_ns() % FRAME) % FRAME);
}

/// 32 reads of rdtsc and the port in any mix read the source for both: a wait on one clock
/// passes on the other. A resync does it for both at once.
#[test]
fn a_wait_on_one_clock_passes_on_the_other() {
    in_own_process_with_env(
        concat!(module_path!(), "::a_wait_on_one_clock_passes_on_the_other"),
        &[("THESEUS_VCLOCK", "1")],
        || {
            let _ctx = load_program(Y2003);
            // A wait for the retrace, timed with rdtsc.
            runtime::tsc_resync();
            let t1 = runtime::rdtsc();
            advance(16_000_000);
            for _ in 0..32 {
                runtime::port_in(0x3da);
            }
            let t2 = runtime::rdtsc();
            assert!(t2 - t1 >= 48_000_000, "{}", t2 - t1);

            // The reverse. (At 3000 ticks a us the times below are at 16,466,666 and 2,100,000.)
            to_phase(16_600_000);
            runtime::tsc_resync();
            assert_eq!(runtime::port_in(0x3da), 0);
            advance(766_667);
            for _ in 0..32 {
                runtime::rdtsc();
            }
            assert_eq!(runtime::port_in(0x3da), RETRACE);

            // Any mix.
            runtime::tsc_resync();
            let t1 = runtime::rdtsc();
            to_phase(5_000_000);
            for _ in 0..16 {
                runtime::port_in(0x3da);
                runtime::rdtsc();
            }
            assert_eq!(runtime::port_in(0x3da), 0);
            assert!(runtime::rdtsc() - t1 >= 3 * 4_000_000);

            // The first read after a resync, of each.
            for _ in 0..2 {
                to_phase(700_000);
                runtime::tsc_resync();
                assert_eq!(runtime::port_in(0x3da), RETRACE);
                let t1 = runtime::rdtsc();
                to_phase(8_000_000);
                runtime::tsc_resync();
                assert!(runtime::rdtsc() - t1 >= 3 * 7_000_000);
                assert_eq!(runtime::port_in(0x3da), 0);
            }
        },
    );
}

/// The restored state is in ticks; the port's clock is at the moment they were read at.
#[test]
fn a_restored_port_clock_is_at_the_same_moment() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::a_restored_port_clock_is_at_the_same_moment"
        ),
        &[("THESEUS_VCLOCK", "1")],
        || {
            let _ctx = load_program(Y2003);
            runtime::set_tsc_frozen(true);
            for (ns, want) in [(1_000_000, RETRACE), (6_000_000, 0)] {
                runtime::set_tsc_state((1, 3 * (5 * FRAME + ns)));
                assert_eq!(runtime::port_in(0x3da), want, "{ns}");
            }
        },
    );
}

/// Idle time in cycles is at the same rate: a second and the clock query's 1000 ns.
#[test]
fn idle_cycles_are_the_processors() {
    const LEN: u32 = 0x40_1200;
    const CYCLES: u32 = 0x40_1300;
    in_own_process_with_env(
        concat!(module_path!(), "::idle_cycles_are_the_processors"),
        &[("THESEUS_VCLOCK", "1")],
        || {
            let mut ctx = load_program(Y2003);
            let mut query = |ex: bool| {
                ctx.memory.write::<u32>(LEN, 64);
                let ok = if ex {
                    crate::kernel32::QueryIdleProcessorCycleTimeEx(&mut ctx, 0, LEN, CYCLES)
                } else {
                    crate::kernel32::QueryIdleProcessorCycleTime(&mut ctx, LEN, CYCLES)
                };
                assert!(ok);
                ctx.memory.read::<u64>(CYCLES)
            };
            for ex in [false, true] {
                let before = query(ex);
                advance(1_000_000_000);
                assert_eq!(query(ex) - before, 3_000_003_000);
            }
        },
    );
}

macro_rules! step {
    ($name:ident, $stamp:expr, $mhz:expr) => {
        #[test]
        fn $name() {
            one_speed(
                concat!(module_path!(), "::", stringify!($name)),
                $stamp,
                $mhz,
            );
        }
    };
}

// 1 June of the year (`date -u -d '<year>-06-01' +%s`).
step!(one_speed_without_a_date, 0, 1000);
step!(one_speed_in_2000, 959_817_600, 1000);
step!(one_speed_in_2001, 991_353_600, 1500);
step!(one_speed_in_2002, 1_022_889_600, 2000);
step!(one_speed_in_2003, Y2003, 3000);
