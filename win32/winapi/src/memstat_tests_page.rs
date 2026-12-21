//! memstat's page size comes from the host (sysconf), not a hard-coded 4096: Apple silicon
//! macOS and iOS use 16 KB pages, and mincore reports one byte per host page (ticket 2693).
use super::*;

#[test]
fn page_is_sysconf_pagesize() {
    // SAFETY: sysconf only reads a system constant.
    let want = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    assert!(want > 0);
    assert_eq!(page(), want as usize);
    assert!(page().is_power_of_two());
}

#[test]
fn pages_counts_in_host_pages() {
    // A host-page-aligned buffer of 3 host pages, one touched with a nonzero byte.
    let p = page();
    let mut v = vec![0u8; 4 * p];
    let off = v.as_ptr().align_offset(p);
    let buf = &mut v[off..off + 3 * p];
    buf[p + 7] = 1;
    let (res, nz) = pages(buf);
    assert!(res <= 3, "resident {res} of 3 host pages");
    assert_eq!(nz, 1);
}
