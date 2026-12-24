//! Discovery in flat DOS programs (flat_dos.rs; deusex-web ticket 2852): data that Duke
//! Nukem 3D's code points at or calls over is not decoded as code. The bytes are the
//! program's, cut to what the test needs and moved to 0x1000; the blocks expected follow from
//! the encodings.

use super::tests_tables::{Layout, discover, layout, module};
use crate::Module;

fn dos(flat: bool, pieces: &[(u32, &[u8])]) -> crate::State {
    let mut state = module(0x1000..0x3000, pieces);
    if let Module::Windows(m) = &mut state.module {
        m.flat_dos = flat;
    }
    state
}

/// ret at 0x1000, the entry point; `hit` at 0x1100, a scan candidate.
fn scan_hit(flat: bool, hit: &[u8]) -> Layout {
    discover(
        dos(flat, &[(0x1000, &[0xc3]), (0x1100, hit)]),
        &[0x1000],
        &[0x1100],
    )
    .1
}

/// "con" and a zero byte, the device name the start-up code opens, then code (0x48ecb0): arpl
/// [edi+0x6e], bp first.
const NAME: [u8; 11] = [
    0x63, 0x6f, 0x6e, 0, 0xfb, 0x83, 0xe4, 0xfc, 0x89, 0xe3, 0xc3,
];
/// Dwords 1, 0, 10, 11 (0x4808b0): add [eax], eax; add [eax], al. A ret ends them here.
const DWORDS: [u8; 17] = [1, 0, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 11, 0, 0, 0, 0xc3];
/// A table of words and the padding after it (0x414b88): add eax, 0x06000500 and five more
/// instructions, then add [eax], al. A ret ends them here.
const WORDS: [u8; 28] = [
    5, 0, 5, 0, 6, 0, 6, 0, 7, 0, 7, 0, 6, 0, 5, 0, 0x8d, 0x80, 0, 0, 0, 0, 0x8b, 0xd2, 0x53, 0xa1,
    0x34, 0xc3,
];

#[test]
fn scan_hits_on_data_are_not_code() {
    for data in [&NAME[..], &DWORDS, &WORDS] {
        assert_eq!(scan_hit(true, data), layout(&[(0x1000, &[0x1000])]));
        // The other tests of a scan hit take each of them.
        assert!(scan_hit(false, data).contains_key(&0x1100), "{data:02x?}");
    }
}

/// Code with zero bytes in it, and with data after its first branch, is still taken: add
/// [esi], al (00 06); add [eax], cl (00 08); add eax, 0 (05 and four zero bytes); ret; zeros.
#[test]
fn scan_hit_on_code_with_zero_bytes_is_code() {
    let code = [0, 6, 0, 8, 5, 0, 0, 0, 0, 0xc3, 0, 0, 0, 0];
    // A first zero byte is padding to a scan, so the hit is on the nop before it.
    let hit: Vec<u8> = [0x90].into_iter().chain(code).collect();
    let want = layout(&[
        (0x1000, &[0x1000]),
        (0x1100, &[0x1100, 0x1101, 0x1103, 0x1105, 0x110a]),
    ]);
    assert_eq!(scan_hit(true, &hit), want);
}

/// `call 0x1040` with a table after it (0x498113 and its callee 0x4981c8).
///   1000: 90                nop
///   1001: e8 3a 00 00 00    call 0x1040                  (0x1006 + 0x3a)
///   1006: zeros, then the dword 1: add [eax], al ...
///   1040: <callee>
fn call_over(flat: bool, callee: &[u8]) -> Layout {
    let caller = [0x90, 0xe8, 0x3a, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0xc3];
    discover(
        dos(flat, &[(0x1000, &caller), (0x1040, callee)]),
        &[0x1000],
        &[],
    )
    .1
}

/// pop edi (5f); ret (c3) returns to the caller's caller with edi at the table: nothing after
/// the call is code. A callee that puts the address back (push edi, 57), one that returns
/// past an argument (pop edi; ret 4) and one that pops into esp do come back or are left alone.
#[test]
fn data_after_a_call_that_takes_its_return_address() {
    let only = layout(&[(0x1000, &[0x1000, 0x1001]), (0x1040, &[0x1040, 0x1041])]);
    assert_eq!(call_over(true, &[0x5f, 0xc3]), only);
    assert!(call_over(false, &[0x5f, 0xc3]).contains_key(&0x1006));
    for callee in [
        &[0xc3][..],
        &[0x5f, 0x57, 0xc3],
        &[0x5f, 0xc2, 4, 0],
        &[0x5c, 0xc3],
    ] {
        assert!(
            call_over(true, callee).contains_key(&0x1006),
            "{callee:02x?}"
        );
    }
}

/// A switch whose table follows it at once, read backwards too (0x4961ca): the last four bytes
/// of `jmp cs:[ebx*4 + 0x1010]` are the table's own address, so the word before the table
/// names it as a case.
///   1007: 90                          nop
///   1008: 2e ff 24 9d 10 10 00 00     jmp cs:[ebx*4 + 0x1010]
///   1010: 20 10 00 00  21 10 00 00    the table: 0x1020, 0x1021
///   1018: zeros
///   1020: 40 / 1021: c3               inc eax / ret
#[test]
fn table_named_by_its_own_jump_is_not_a_case() {
    let code = [
        0x90, 0x2e, 0xff, 0x24, 0x9d, 0x10, 0x10, 0, 0, 0x20, 0x10, 0, 0, 0x21, 0x10, 0, 0,
    ];
    let state = || dos(true, &[(0x1007, &code), (0x1020, &[0x40, 0xc3])]);
    let (_, got) = discover(state(), &[0x1007], &[]);
    let want = layout(&[
        (0x1007, &[0x1007, 0x1008]),
        (0x1020, &[0x1020]),
        (0x1021, &[0x1021]),
    ]);
    assert_eq!(got, want);
}
