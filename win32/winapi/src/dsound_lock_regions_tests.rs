//! Lock/Unlock keep the locked regions as Windows does (issue 1338).
//!
//! Adapted from Wine's dlls/dsound/tests/dsound.c test_lock (LGPL, attribution only: these are
//! test expectations). The expected values are Windows' (the todo_wine lines count), not Wine's,
//! which keeps only a byte count. One divergence: a zero-length Lock (dsound.c:1912) stays DS_OK
//! with the cursor pointer, as Wine, for Galaxy (see `zero_length_lock_kept`).

use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context, in_own_process};

const DATA: u32 = 0x4000;
const THIS: u32 = 0x7100_0001;
const DUMMY: u32 = 0xdead_beef;

/// For the last four, as Wine's test_lock_one: -1 expect NULL (pointer only), -2 expect it left
/// unchanged, -3 pass NULL as the argument; >= 0 that size, or that offset from the start.
#[allow(clippy::too_many_arguments)]
pub(super) fn lock_one(
    ctx: &mut Context,
    line: u32,
    at: u32,
    amt: u32,
    flags: DSBLOCK,
    exp: u32,
    p1: i64,
    s1: i64,
    p2: i64,
    s2: i64,
) {
    let (pp1, ps1, pp2, ps2) = (0x2000u32, 0x2004u32, 0x2008u32, 0x200cu32);
    ctx.memory.write::<u32>(pp1, DUMMY);
    ctx.memory.write::<u32>(pp2, DUMMY);
    ctx.memory.write::<u32>(ps1, 12345);
    ctx.memory.write::<u32>(ps2, 12345);
    let arg = |e: i64, p: u32| if e == -3 { 0 } else { p };
    let hr = IDirectSoundBuffer::Lock(
        ctx,
        THIS,
        at,
        amt,
        arg(p1, pp1),
        arg(s1, ps1),
        arg(p2, pp2),
        arg(s2, ps2),
        flags,
    );
    assert_eq!(hr, exp, "dsound.c:{line}: Lock returned {hr:#x}");
    let ptr = |e: i64| match e {
        e if e >= 0 => DATA + e as u32,
        -1 => 0,
        _ => DUMMY,
    };
    let size = |e: i64| if e <= -2 { 12345 } else { e as u32 };
    assert_eq!(ctx.memory.read::<u32>(pp1), ptr(p1), "dsound.c:{line}: buf");
    assert_eq!(
        ctx.memory.read::<u32>(ps1),
        size(s1),
        "dsound.c:{line}: bufsize"
    );
    assert_eq!(
        ctx.memory.read::<u32>(pp2),
        ptr(p2),
        "dsound.c:{line}: buf2"
    );
    assert_eq!(
        ctx.memory.read::<u32>(ps2),
        size(s2),
        "dsound.c:{line}: bufsize2"
    );
}

/// As Wine's test_unlock_one: -2 passes 0xdeadbeef, other negatives NULL.
pub(super) fn unlock_one(
    ctx: &mut Context,
    line: u32,
    p1: i64,
    s1: u32,
    p2: i64,
    s2: u32,
    exp: u32,
) {
    let ptr = |e: i64| match e {
        -2 => DUMMY,
        e if e < 0 => 0,
        e => DATA + e as u32,
    };
    let hr = IDirectSoundBuffer::Unlock(ctx, THIS, ptr(p1), s1, ptr(p2), s2);
    assert_eq!(hr, exp, "dsound.c:{line}: Unlock returned {hr:#x}");
}

pub(super) fn with_buffer(name: &str, f: impl FnOnce(&mut Context)) {
    in_own_process(name, || {
        let mut ctx = context();
        init();
        // 48000 bytes, as test_lock's 0.5 s of 48 kHz mono 16-bit.
        lock().buffers.insert(THIS, buffer(48000, 1, 16));
        f(&mut ctx);
        lock().buffers.remove(&THIS);
    });
}

const OK: u32 = DS_OK;
const INVAL: u32 = DSERR_INVALIDPARAM;
const NONE: DSBLOCK = DSBLOCK::empty();
const ENTIRE: DSBLOCK = DSBLOCK::ENTIREBUFFER;

/// dsound.c:1903-1937: in-range locks, wrapping, and the out-pointers' checks.
#[test]
fn lock_ranges_and_out_pointers() {
    with_buffer(
        concat!(module_path!(), "::lock_ranges_and_out_pointers"),
        |c| {
            lock_one(c, 1903, 24000, 0, ENTIRE, OK, 24000, 24000, 0, 24000);
            unlock_one(c, 1904, 24000, 24000, 0, 24000, OK);
            lock_one(c, 1905, 0, 48000, NONE, OK, 0, 48000, -3, -3);
            unlock_one(c, 1906, 0, 48000, -3, 0, OK);
            lock_one(c, 1907, 0, 48000, NONE, OK, 0, 48000, -1, 0);
            unlock_one(c, 1908, 0, 48000, -3, 0, OK);
            lock_one(c, 1909, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
            unlock_one(c, 1910, 24000, 24000, 0, 24000, OK);
            // 1912 (zero length) is the divergence below.
            lock_one(c, 1913, 48000, 0, NONE, INVAL, -1, 0, -1, 0);
            lock_one(c, 1914, 48000, 12000, NONE, INVAL, -1, 0, -1, 0);
            lock_one(c, 1915, 48008, 8, NONE, INVAL, -1, 0, -1, 0);
            lock_one(c, 1916, 0, 48008, NONE, INVAL, -1, 0, -1, 0);
            // Only one of buf/size.
            lock_one(c, 1919, 0, 48000, NONE, INVAL, -3, -2, -2, -2);
            lock_one(c, 1920, 0, 48000, NONE, INVAL, -1, -3, -2, -2);
            lock_one(c, 1921, 0, 48000, NONE, OK, 0, 48000, -3, 0);
            unlock_one(c, 1922, 0, 48000, -1, 0, OK);
            lock_one(c, 1923, 0, 48000, NONE, OK, 0, 48000, -1, -3);
            unlock_one(c, 1924, 0, 48000, -1, 0, OK);
            // Only one of buf/size, needs both buffers.
            lock_one(c, 1927, 24000, 48000, NONE, INVAL, -3, -2, -2, -2);
            lock_one(c, 1928, 24000, 48000, NONE, INVAL, -1, -3, -2, -2);
            lock_one(c, 1929, 24000, 48000, NONE, OK, 24000, 24000, -3, 24000);
            unlock_one(c, 1930, 24000, 24000, 0, 24000, OK);
            lock_one(c, 1931, 24000, 48000, NONE, OK, 24000, 24000, 0, -3);
            unlock_one(c, 1932, 24000, 24000, 0, 24000, OK);
            // Misaligned size and pointer.
            lock_one(c, 1935, 0, 1, NONE, OK, 0, 1, -1, 0);
            unlock_one(c, 1936, 0, 1, -1, 0, OK);
            lock_one(
                c,
                1939,
                12345,
                48000,
                NONE,
                OK,
                12345,
                48000 - 12345,
                0,
                12345,
            );
            unlock_one(c, 1940, 12345, 48000 - 12345, 0, 12345, OK);
        },
    );
}

/// dsound.c:1943-1993: a locked region can't be locked again; Unlock takes regions by their start
/// pointer (sizes ignored), one pointer at a time, and refuses one that isn't locked.
#[test]
fn lock_regions_tracked() {
    with_buffer(concat!(module_path!(), "::lock_regions_tracked"), |c| {
        // Already locked, or unlock with wrong arguments.
        lock_one(c, 1943, 0, 0, ENTIRE, OK, 0, 48000, -1, 0);
        lock_one(c, 1944, 0, 0, ENTIRE, INVAL, -1, 0, -1, 0);
        unlock_one(c, 1945, 0, 0, -1, 0, OK);
        unlock_one(c, 1946, 0, 0, -1, 0, INVAL);
        unlock_one(c, 1947, 0, 0, -1, 0, INVAL);
        // Dual buffer; one buffer unlocked at a time.
        lock_one(c, 1950, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
        lock_one(c, 1951, 24000, 48000, NONE, INVAL, -1, 0, -1, 0);
        unlock_one(c, 1953, 24000, 24000, -1, 0, OK);
        unlock_one(c, 1954, 0, 24000, -1, 0, OK);
        // Sizes are ignored when unlocking.
        lock_one(c, 1957, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
        unlock_one(c, 1958, 24000, 48000, -1, 0, OK);
        unlock_one(c, 1959, 0, 0xDEAD_BEEF, -1, 0, OK);
        unlock_one(c, 1961, 24000, 24000, -1, 0, INVAL);
        unlock_one(c, 1962, 0, 24000, -1, 0, INVAL);
        // Unlock in "wrong" order, in the buf2 position.
        lock_one(c, 1965, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
        unlock_one(c, 1966, -1, 0, 24000, 0, OK);
        unlock_one(c, 1967, -1, 0, 0, 0, OK);
        lock_one(c, 1970, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
        unlock_one(c, 1971, -1, 0, 24000, 24000, OK);
        unlock_one(c, 1972, -1, 0, 0, 24000, OK);
        // A valid pointer then a wrong one unlocks the valid one; the opposite order doesn't.
        lock_one(c, 1975, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
        unlock_one(c, 1976, -2, 0, 24000, 24000, INVAL);
        unlock_one(c, 1977, 24000, 0, -2, 0, INVAL);
        unlock_one(c, 1978, 0, 0, -1, 0, OK);
        // The same pointer twice is invalid the second time.
        lock_one(c, 1981, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
        unlock_one(c, 1982, 0, 0, 0, 0, INVAL);
        unlock_one(c, 1983, 24000, 0, -1, 0, OK);
        // Separate pieces.
        lock_one(c, 1986, 0, 12000, NONE, OK, 0, 12000, -1, 0);
        lock_one(c, 1987, 12000, 12000, NONE, OK, 12000, 12000, -1, 0);
        lock_one(c, 1988, 24000, 12000, NONE, OK, 24000, 12000, -1, 0);
        lock_one(c, 1989, 36000, 12000, NONE, OK, 36000, 12000, -1, 0);
        unlock_one(c, 1990, 0, 0, 12000, 0, OK);
        unlock_one(c, 1991, 24000, 0, 36000, 0, OK);
        assert!(!is_locked(THIS));
    });
}

/// Divergence from Windows (dsound.c:1912 refuses a zero-length Lock with DSERR_INVALIDPARAM):
/// Galaxy, Deus Ex's sound library, locks 0 bytes and mixes into the pointer it gets, so it gets
/// DS_OK and the cursor, as under Wine (buffer.c IDirectSoundBufferImpl_Lock). Its Unlock is fine,
/// and it doesn't block a lock over the same place.
#[test]
fn zero_length_lock_kept() {
    with_buffer(concat!(module_path!(), "::zero_length_lock_kept"), |c| {
        lock_one(c, 1912, 24000, 0, NONE, OK, 24000, 0, -1, 0);
        lock_one(c, 0, 24000, 0, NONE, OK, 24000, 0, -1, 0);
        lock_one(c, 0, 0, 48000, NONE, OK, 0, 48000, -1, 0);
        unlock_one(c, 0, 24000, 0, -1, 0, OK);
        unlock_one(c, 0, 0, 48000, -1, 0, OK);
        assert!(!is_locked(THIS));
    });
}

/// Issue 1270: a duplicate shares the original's samples, so a region locked on either keeps the
/// other "locked" for SetFX (Wine: buffer.c lockedbytes lives on the shared buffer).
#[test]
fn duplicate_shares_locked_state() {
    with_buffer(
        concat!(module_path!(), "::duplicate_shares_locked_state"),
        |c| {
            let dup = THIS + 0x10;
            lock().buffers.insert(dup, buffer(48000, 1, 16));
            assert!(!is_locked(dup));
            lock_one(c, 0, 0, 100, NONE, OK, 0, 100, -1, 0);
            assert!(is_locked(dup));
            unlock_one(c, 0, 0, 100, -1, 0, OK);
            assert!(!is_locked(dup));
            lock().buffers.remove(&dup);
        },
    );
}

/// Review of 1338 (a): a wrapping Lock with both second out-pointers NULL hands out only the
/// first region, so only that one is locked (Wine counts lockedbytes through a non-NULL
/// audiobytes2): after its Unlock the whole buffer locks again.
#[test]
fn wrap_without_second_pointers_locks_first_only() {
    with_buffer(
        concat!(
            module_path!(),
            "::wrap_without_second_pointers_locks_first_only"
        ),
        |c| {
            lock_one(c, 0, 24000, 48000, NONE, OK, 24000, 24000, -3, -3);
            unlock_one(c, 0, 24000, 24000, -1, 0, OK);
            assert!(!is_locked(THIS));
            lock_one(c, 0, 0, 0, ENTIRE, OK, 0, 48000, -1, 0);
            unlock_one(c, 0, 0, 48000, -1, 0, OK);
        },
    );
}

/// Review of 1338 (b): Galaxy's empty region at an offset doesn't take the Unlock meant for a
/// real region starting there, and an empty region alone isn't "locked" (SetFX).
#[test]
fn empty_region_never_shadows_a_real_one() {
    with_buffer(
        concat!(module_path!(), "::empty_region_never_shadows_a_real_one"),
        |c| {
            lock_one(c, 0, 24000, 0, NONE, OK, 24000, 0, -1, 0);
            assert!(!is_locked(THIS), "an empty region locks nothing");
            lock_one(c, 0, 24000, 100, NONE, OK, 24000, 100, -1, 0);
            unlock_one(c, 0, 24000, 100, -1, 0, OK);
            assert!(!is_locked(THIS), "the real region was the one unlocked");
            lock_one(c, 0, 24000, 100, NONE, OK, 24000, 100, -1, 0);
            unlock_one(c, 0, 24000, 100, -1, 0, OK);
        },
    );
}

/// Review of 1270 (d): a duplicate shares the original's regions for Lock's overlap check and
/// for Unlock too (Wine: lockedbytes on the shared buffer).
#[test]
fn duplicate_shares_regions() {
    with_buffer(concat!(module_path!(), "::duplicate_shares_regions"), |c| {
        let dup = THIS + 0x10;
        lock().buffers.insert(dup, buffer(48000, 1, 16));
        lock_one(c, 0, 0, 100, NONE, OK, 0, 100, -1, 0);
        let (pp, ps) = (0x2000u32, 0x2004u32);
        let hr = IDirectSoundBuffer::Lock(c, dup, 50, 100, pp, ps, 0, 0, NONE);
        assert_eq!(hr, INVAL, "overlaps the original's region");
        let hr = IDirectSoundBuffer::Unlock(c, dup, DATA, 100, 0, 0);
        assert_eq!(hr, OK, "the duplicate unlocks the shared region");
        assert!(!is_locked(THIS));
        assert!(!is_locked(dup));
        lock().buffers.remove(&dup);
    });
}
