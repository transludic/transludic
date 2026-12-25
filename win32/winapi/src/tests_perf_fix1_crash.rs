//! P31: a fault just below guest address 0 must be reported as a guest memory fault even when
//! guest address 0 starts on a host page boundary.

use super::Guard;

#[test]
fn guarded_addresses_for_either_start() {
    const PAGE: usize = 0x7f12_3456_7000;
    const LEN: usize = 0x1000_0000;
    for past in [0, 16] {
        let base = PAGE + past;
        let guard = Guard::new(base, LEN);
        let at = |a: usize| guard.guest_address(a);
        let top = |below: usize| Some((1u64 << 32).wrapping_sub(below as u64) as u32);
        // Whole pages of the 64 KiB before address 0: all 16, or 15.
        let first = PAGE - 0x1_0000 + if past == 0 { 0 } else { 0x1000 };
        assert_eq!(at(first), top(base - first), "{past}");
        assert_eq!(at(first - 1), None, "{past}");
        assert_eq!(at(base - 32), Some(0xffff_ffe0), "{past}");
        assert_eq!(at(PAGE - 1), top(past + 1), "{past}");
        // The null page, and what shares a host page with it.
        for a in [PAGE, base, base + 0xfff] {
            assert_eq!(at(a), None, "{past}: {a:x}");
        }
        // The guest memory and 64 KiB more are left alone, up to the next page.
        let end = PAGE + LEN + 0x1_0000 + if past == 0 { 0 } else { 0x1000 };
        assert_eq!(at(end - 1), None, "{past}");
        assert_eq!(at(end), Some((end - base) as u32), "{past}");
        let last = PAGE + (1 << 32);
        assert_eq!(at(last - 1), top(past + 1), "{past}");
        assert_eq!(at(last), None, "{past}");
    }
}
