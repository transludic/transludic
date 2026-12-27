//! The jump-table scan and switch cases that start with a zero byte (jump_table.rs is_case;
//! deusex-web issue 2979). 00 /r is `add r/m8, r8` (Intel SDM vol. 2A, ADD), so a case can
//! start with one; the scan took the zero for padding, ended an unbounded table there and
//! left the cases after it to the interpreter. Each test lays a switch out by its encodings
//! and compares the blocks discovery finds (start -> the addresses of its instructions).
//!
//! And tables a call reads: their words are functions, a switch's are not.

//! And tables a call reads: their words are functions, a switch's are not.

use super::tests_tables::{Layout, discover, gather, layout, module};
use crate::State;

/// A switch on eax over four cases, its table at 0x1040, zeros after it:
///   1010: 40 / c3                inc eax; ret             case 0
///   1018: <case 1>               up to 8 bytes
///   1020: 48 / c3                dec eax; ret             case 2
///   1028: f7 d8 / c3             neg eax; ret             case 3
///   1030: c3                     ret                      the default (bounded by cmp only)
///   1040: 10 10 00 00  18 10 00 00  20 10 00 00  28 10 00 00
/// The index is bounded in the dispatch's own block, which tells the scan the table's length:
///   1000: 83 e0 03               and eax, 3
///   1003: ff 24 85 40 10 00 00   jmp [eax*4 + 0x1040]
/// or guarded on an unrelated memory value, which doesn't (the scan then reads until a word is
/// not code):
///   1000: 83 3a 03               cmp dword [edx], 3
///   1003: 77 2b                  ja 0x1030                (0x1005 + 0x2b)
///   1005: ff 24 85 40 10 00 00   jmp [eax*4 + 0x1040]
/// Returns the blocks and the cases the dispatch was found to reach.
fn switch(known_length: bool, case1: &[u8]) -> (Layout, Vec<u32>) {
    let dispatch: &[u8] = if known_length {
        &[0x83, 0xe0, 0x03, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0]
    } else {
        &[
            0x83, 0x3a, 0x03, 0x77, 0x2b, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0,
        ]
    };
    let default: &[u8] = if known_length { &[] } else { &[0xc3] };
    let state = module(
        0x1000..0x3000,
        &[
            (0x1000, dispatch),
            (0x1010, &[0x40, 0xc3]),
            (0x1018, case1),
            (0x1020, &[0x48, 0xc3]),
            (0x1028, &[0xf7, 0xd8, 0xc3]),
            (0x1030, default),
            (
                0x1040,
                &[
                    0x10, 0x10, 0, 0, 0x18, 0x10, 0, 0, 0x20, 0x10, 0, 0, 0x28, 0x10, 0, 0,
                ],
            ),
        ],
    );
    let (state, got) = discover(state, &[0x1000], &[]);
    let jmp = if known_length { 0x1003 } else { 0x1005 };
    (got, state.jump_targets[&jmp].clone())
}

/// The blocks of the dispatch and of cases 0, 2 and 3 (`rest`: whether 2 and 3 were found).
fn blocks(known_length: bool, rest: bool) -> Layout {
    let mut want = if known_length {
        layout(&[(0x1000, &[0x1000, 0x1003])])
    } else {
        layout(&[
            (0x1000, &[0x1000, 0x1003]),
            (0x1005, &[0x1005]),
            (0x1030, &[0x1030]),
        ])
    };
    want.extend(layout(&[(0x1010, &[0x1010, 0x1011])]));
    if rest {
        want.extend(layout(&[
            (0x1020, &[0x1020, 0x1021]),
            (0x1028, &[0x1028, 0x102a]),
        ]));
    }
    want
}

/// add [0x5000], bl (00 1d 00 50 00 00: ModRM 1d is mod 00, reg 011 bl, r/m 101 disp32), ret.
const ADD_MEM: [u8; 7] = [0x00, 0x1d, 0x00, 0x50, 0, 0, 0xc3];

/// Case 1 starts with add [mem], bl: it is a case like the others, with the table's length
/// known and not, and the cases after it are found. The zero words after the table end the
/// unbounded scan: four cases, no more.
#[test]
fn case_that_starts_with_a_zero_byte() {
    for known_length in [true, false] {
        let (got, cases) = switch(known_length, &ADD_MEM);
        let mut want = blocks(known_length, true);
        want.extend(layout(&[(0x1018, &[0x1018, 0x101e])]));
        assert_eq!(got, want, "length known: {known_length}");
        assert_eq!(cases, [0x1010, 0x1018, 0x1020, 0x1028]);
    }
}

/// An entry that points at zeros (padding, a zeroed gap) is no case. Without the table's
/// length the scan ends there, as it did; with it, the entry is skipped and the rest are
/// read.
#[test]
fn entry_at_zero_fill_is_not_a_case() {
    let (got, cases) = switch(false, &[]);
    assert_eq!(got, blocks(false, false));
    assert_eq!(cases, [0x1010]);
    let (got, cases) = switch(true, &[]);
    assert_eq!(got, blocks(true, true));
    assert_eq!(cases, [0x1010, 0x1020, 0x1028]);
}

/// Two zero bytes are add [eax], al (00 00), and what padding looks like. Followed by code
/// (here ret) they start a case only when the table's length says the entry is one.
#[test]
fn two_zero_bytes_need_a_known_length() {
    let (got, cases) = switch(true, &[0, 0, 0xc3]);
    let mut want = blocks(true, true);
    want.extend(layout(&[(0x1018, &[0x1018, 0x101a])]));
    assert_eq!(got, want);
    assert_eq!(cases, [0x1010, 0x1018, 0x1020, 0x1028]);
    let (got, cases) = switch(false, &[0, 0, 0xc3]);
    assert_eq!(got, blocks(false, false));
    assert_eq!(cases, [0x1010]);
}

/// A zero byte and a nonzero one that are not code end the unbounded scan as before:
/// - 00 01 00 00 / 00 02 00 00: the dwords 0x100 and 0x200; as code, add [ecx], al and then
///   an instruction that starts with a zero byte again;
/// - add [0x5000], bl followed by ff ff: ff /7 is no instruction (SDM vol. 2, opcode map,
///   group 5), which fails the test every scanned address has to pass (looks_like_code).
#[test]
fn zero_byte_that_does_not_start_code_ends_the_scan() {
    for case1 in [
        &[0x00, 0x01, 0, 0, 0x00, 0x02, 0, 0][..],
        &[0x00, 0x1d, 0x00, 0x50, 0, 0, 0xff, 0xff],
    ] {
        let (got, cases) = switch(false, case1);
        assert_eq!(got, blocks(false, false), "{case1:x?}");
        assert_eq!(cases, [0x1010]);
    }
}

/// 64-bit code: a switch on ecx whose table at 0x1040 holds offsets from the table:
///   1000: 83 f9 02               cmp ecx, 2
///   1003: 77 2b                  ja 0x1030                (0x1005 + 0x2b)
///   1005: 48 8d 05 34 00 00 00   lea rax, [0x1040]        (0x100c + 0x34)
///   100c: 48 63 14 88            movsxd rdx, dword [rax + rcx*4]
///   1010: 48 01 c2 / ff e2       add rdx, rax; jmp rdx    the sum in either register
///      or 48 01 d0 / ff e0       add rax, rdx; jmp rax
///   1018: ff c1 / c3             inc ecx; ret             case 0
///   1020: ff c9 / c3             dec ecx; ret             case 1
///   1028: f7 d9 / c3             neg ecx; ret             case 2
///   1030: c3                     ret                      the default
///   1040: d8 ff ff ff  e0 ff ff ff  e8 ff ff ff
/// libcurl in ioquake3.x86_64.exe adds the entry to the table's address: those
/// switches' cases weren't found, and 64-bit code has no interpreter to run them.
#[test]
fn a_table_of_offsets_with_the_sum_in_either_register() {
    for add_jmp in [
        [0x48, 0x01, 0xc2, 0xff, 0xe2],
        [0x48, 0x01, 0xd0, 0xff, 0xe0],
    ] {
        let mut state = module(
            0x1000..0x3000,
            &[
                (0x1000, &[0x83, 0xf9, 0x02, 0x77, 0x2b]),
                (0x1005, &[0x48, 0x8d, 0x05, 0x34, 0, 0, 0]),
                (0x100c, &[0x48, 0x63, 0x14, 0x88]),
                (0x1010, &add_jmp),
                (0x1018, &[0xff, 0xc1, 0xc3]),
                (0x1020, &[0xff, 0xc9, 0xc3]),
                (0x1028, &[0xf7, 0xd9, 0xc3]),
                (0x1030, &[0xc3]),
                (
                    0x1040,
                    &[
                        0xd8, 0xff, 0xff, 0xff, 0xe0, 0xff, 0xff, 0xff, 0xe8, 0xff, 0xff, 0xff,
                    ],
                ),
            ],
        );
        let crate::Module::Windows(m) = &mut state.module else {
            unreachable!()
        };
        m.bits = 64;
        let (state, got) = discover(state, &[0x1000], &[]);
        assert_eq!(
            got,
            layout(&[
                (0x1000, &[0x1000, 0x1003]),
                (0x1005, &[0x1005, 0x100c, 0x1010, 0x1013]),
                (0x1018, &[0x1018, 0x101a]),
                (0x1020, &[0x1020, 0x1022]),
                (0x1028, &[0x1028, 0x102a]),
                (0x1030, &[0x1030]),
            ])
        );
        assert_eq!(state.jump_targets[&0x1013], [0x1018, 0x1020, 0x1028]);
    }
}

/// 64-bit code: a zero-extending `mov ecx, ecx` or `movzx edx, dl` between the bounds check
/// and the table load preserves the table's length, so an adjacent table entry right after the
/// 3-entry table at 0x1040 (pointing at 0x1038) is NOT read as a fourth case.
#[test]
fn x64_switch_bounds_survive_zero_extension() {
    // Variant 1: `cmp ecx, 2; ja 0x1030; mov ecx, ecx; lea rax, [0x1040]; movsxd rdx, [rax+rcx*4]; add rdx, rax; jmp rdx`
    // Variant 2: `cmp dl, 2; ja 0x1030; movzx ecx, dl; lea rax, [0x1040]; movsxd rdx, [rax+rcx*4]; add rax, rdx; jmp rax`
    let variants: &[(&[u8], &[u8], u32)] = &[
        (
            &[0x83, 0xf9, 0x02, 0x77, 0x2b], // 1000..1005: cmp ecx, 2; ja 0x1030
            &[
                0x89, 0xc9, // 1005: mov ecx, ecx
                0x48, 0x8d, 0x05, 0x32, 0, 0, 0, // 1007..100e: lea rax, [0x1040]
                0x48, 0x63, 0x14, 0x88, // 100e: movsxd rdx, dword [rax + rcx*4]
                0x48, 0x01, 0xc2, // 1012: add rdx, rax
                0xff, 0xe2, // 1015: jmp rdx
            ],
            0x1015,
        ),
        (
            &[0x80, 0xfa, 0x02, 0x77, 0x2b], // 1000..1005: cmp dl, 2; ja 0x1030
            &[
                0x0f, 0xb6, 0xca, // 1005: movzx ecx, dl
                0x48, 0x8d, 0x05, 0x31, 0, 0, 0, // 1008..100f: lea rax, [0x1040]
                0x48, 0x63, 0x14, 0x88, // 100f: movsxd rdx, dword [rax + rcx*4]
                0x48, 0x01, 0xd0, // 1013: add rax, rdx
                0xff, 0xe0, // 1016: jmp rax
            ],
            0x1016,
        ),
    ];

    // Table at 0x1040 has 3 valid entries (0x1018, 0x1020, 0x1028) immediately followed by a
    // 4th entry from an adjacent table (offset -8 -> 0x1038, which holds valid code `nop; ret`).
    // Without the bound, discovery would read that 4th entry and invent a bogus case at 0x1038.
    let table: [u8; 16] = [
        0xd8, 0xff, 0xff, 0xff, // 0x1018 - 0x1040
        0xe0, 0xff, 0xff, 0xff, // 0x1020 - 0x1040
        0xe8, 0xff, 0xff, 0xff, // 0x1028 - 0x1040
        0xf8, 0xff, 0xff, 0xff, // 0x1038 - 0x1040 (adjacent table!)
    ];

    for &(cmp_ja, body, jmp_ip) in variants {
        let mut state = module(
            0x1000..0x3000,
            &[
                (0x1000, cmp_ja),
                (0x1005, body),
                (0x1018, &[0xff, 0xc1, 0xc3]),
                (0x1020, &[0xff, 0xc9, 0xc3]),
                (0x1028, &[0xf7, 0xd9, 0xc3]),
                (0x1030, &[0xc3]),
                (0x1038, &[0x90, 0xc3]),
                (0x1040, &table),
            ],
        );
        let crate::Module::Windows(m) = &mut state.module else {
            unreachable!()
        };
        m.bits = 64;
        let (state, got) = discover(state, &[0x1000], &[]);
        assert_eq!(state.jump_targets[&jmp_ip], [0x1018, 0x1020, 0x1028]);
        assert!(
            !got.contains_key(&0x1038),
            "adjacent table entry 0x1038 must not be read past the bound"
        );
    }
}

/// --scan-immediates makes the words of a table in data that a call reads functions of their
/// own (recover_tables), one that other code jumps to as well; those of a jmp's table stay
/// labels.
///   1000: ff 14 85 00 50 00 00   call [eax*4 + 0x5000]    (ff 24 85: jmp)
///   1007: c3                     ret
///   1010: b9 01 00 00 00 / eb 01 mov ecx, 1; jmp 0x1018   function 0
///   1018: 40 / c3                inc eax; ret             function 1
///   5000: 10 10 00 00  18 10 00 00
#[test]
fn a_called_tables_words_are_functions() {
    for (modrm, functions) in [(0x14, &[0x1010, 0x1018][..]), (0x24, &[])] {
        let mut state = module(
            0x1000..0x3000,
            &[
                (0x1000, &[0xff, modrm, 0x85, 0x00, 0x50, 0, 0, 0xc3]),
                (0x1010, &[0xb9, 1, 0, 0, 0, 0xeb, 0x01, 0xcc, 0x40, 0xc3]),
            ],
        );
        state.mem.reserve("data".into(), 0x5000, 0x1000);
        state
            .mem
            .write_bytes(0x5000, &[0x10, 0x10, 0, 0, 0x18, 0x10, 0, 0]);
        let mut g = gather(&mut state, &[0x1000], &[]);
        g.scan_immediates = true;
        state.gather(g);
        assert_eq!(state.entries, functions, "{modrm:x}");
    }
}

/// Pre-shifted indirect-call tables (`shl reg, 2; call [reg + table]`, across a bounds check,
/// via `lea`/`add` scaling, and `mov reg, [reg + table]; call reg`) are discovered and their
/// targets marked taken, while an unscaled or overwritten register is not.
#[test]
fn preshifted_called_table_is_discovered() {
    // Table at 0x1040 -> [0x1010, 0x1018].
    let table: &[u8] = &[0x10, 0x10, 0, 0, 0x18, 0x10, 0, 0];
    let f0: &[u8] = &[0xf8, 0xc3]; // clc; ret
    let f1: &[u8] = &[0xf9, 0xc3]; // stc; ret

    // 1. Same block: and edx, 1; shl edx, 2; call [edx + 0x1040]; ret
    //    83 e2 01 | c1 e2 02 | ff 92 40 10 00 00 | c3
    let same_block: &[u8] = &[
        0x83, 0xe2, 0x01, 0xc1, 0xe2, 0x02, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
    ];
    let state = module(
        0x1000..0x3000,
        &[
            (0x1000, same_block),
            (0x1010, f0),
            (0x1018, f1),
            (0x1040, table),
        ],
    );
    let (state, _) = discover(state, &[0x1000], &[]);
    assert_eq!(state.jump_targets.get(&0x1006), Some(&vec![0x1010, 0x1018]));
    assert!(state.taken.contains(&0x1010) && state.taken.contains(&0x1018));

    // 2. Across a bounds-check branch: shl esi, 2; cmp esi, 4; ja +7 (0x100f); call [esi + 0x1040]; ret
    //    c1 e6 02 | 83 fe 04 | 77 06 | ff 96 40 10 00 00 | c3
    let cross_block: &[u8] = &[
        0xc1, 0xe6, 0x02, 0x83, 0xfe, 0x04, 0x77, 0x06, 0xff, 0x96, 0x40, 0x10, 0, 0, 0xc3,
    ];
    let state = module(
        0x1000..0x3000,
        &[
            (0x1000, cross_block),
            (0x1010, f0),
            (0x1018, f1),
            (0x1040, table),
        ],
    );
    let (state, _) = discover(state, &[0x1000], &[]);
    assert_eq!(state.jump_targets.get(&0x1008), Some(&vec![0x1010, 0x1018]));

    // 3. Double add + mov reg, [reg + table]; call reg:
    //    01 db | 01 db | 8b 83 40 10 00 00 | ff d0 | c3
    let add_mov_call: &[u8] = &[
        0x01, 0xdb, 0x01, 0xdb, 0x8b, 0x83, 0x40, 0x10, 0, 0, 0xff, 0xd0, 0xc3,
    ];
    let state = module(
        0x1000..0x3000,
        &[
            (0x1000, add_mov_call),
            (0x1010, f0),
            (0x1018, f1),
            (0x1040, table),
        ],
    );
    let (state, _) = discover(state, &[0x1000], &[]);
    assert_eq!(state.jump_targets.get(&0x100a), Some(&vec![0x1010, 0x1018]));

    // 4. Negative: `shl edx, 2; inc edx; call [edx + 0x1040]; ret` kills scaling -> NOT discovered.
    //    c1 e2 02 | 42 | ff 92 40 10 00 00 | c3
    let killed: &[u8] = &[0xc1, 0xe2, 0x02, 0x42, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3];
    let state = module(
        0x1000..0x3000,
        &[
            (0x1000, killed),
            (0x1010, f0),
            (0x1018, f1),
            (0x1040, table),
        ],
    );
    let (state, _) = discover(state, &[0x1000], &[]);
    assert!(!state.jump_targets.contains_key(&0x1004));
}

/// H85: four ways `pass_state` + `track32_table` must not invent false scaled-by-4 facts or
/// treat `track32_table`-discovered lists as complete for indirect jumps:
/// 1. First jump into a block without facts stores an empty state so a later jump with `shl`
///    cannot attach `scaled` to the join block.
/// 2. A call of translated code drops facts on `eax`, `ecx`, `edx` (while callee-saved `esi`
///    survives).
/// 3. A second scale (`shl reg, 2`, `add reg, reg`, `lea`, `imul`, or triple shift) and
///    non-4 stride (`lea eax, [ecx+ecx*4]; shl eax, 2`) drop the x4 fact.
/// 4. Indirect jumps (`jmp [reg+table]`, `mov r, [...+table]; jmp r`) are never placed in
///    `jump_targets` as complete jump lists, even when their targets are discovered and taken.
#[test]
fn h85_preshifted_table_soundness() {
    let table: &[u8] = &[0x30, 0x10, 0, 0, 0x38, 0x10, 0, 0];
    let f0: &[u8] = &[0xf8, 0xc3]; // clc; ret
    let f1: &[u8] = &[0xf9, 0xc3]; // stc; ret

    // 1. First jump without facts merges with second jump that scales edx:
    //    1000: test eax, eax; jz 0x1010
    //    1004: shl edx, 2; jmp 0x1020
    //    1010: jmp 0x1020                    (decoded before 1004 in BFS, empty facts!)
    //    1020: call [edx + 0x1040]; ret
    let state = module(
        0x1000..0x3000,
        &[
            (
                0x1000,
                &[0x85, 0xc0, 0x74, 0x0c, 0xc1, 0xe2, 0x02, 0xeb, 0x17],
            ),
            (0x1010, &[0xeb, 0x0e]),
            (0x1020, &[0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3]),
            (0x1030, f0),
            (0x1038, f1),
            (0x1040, table),
        ],
    );
    let (state, _) = discover(state, &[0x1000], &[]);
    assert!(
        !state.jump_targets.contains_key(&0x1020),
        "first-jump empty facts must prevent second jump from attaching scaled[edx]"
    );

    // 2. Call of translated code (0x1050: ret) drops facts on eax, ecx, edx; preserves esi.
    let call_cases: &[(&str, &[u8], bool)] = &[
        (
            "eax",
            &[
                0xc1, 0xe0, 0x02, 0xe8, 0x48, 0, 0, 0, 0xff, 0x90, 0x40, 0x10, 0, 0, 0xc3,
            ],
            false,
        ),
        (
            "ecx",
            &[
                0xc1, 0xe1, 0x02, 0xe8, 0x48, 0, 0, 0, 0xff, 0x91, 0x40, 0x10, 0, 0, 0xc3,
            ],
            false,
        ),
        (
            "edx",
            &[
                0xc1, 0xe2, 0x02, 0xe8, 0x48, 0, 0, 0, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
            ],
            false,
        ),
        (
            "esi",
            &[
                0xc1, 0xe6, 0x02, 0xe8, 0x48, 0, 0, 0, 0xff, 0x96, 0x40, 0x10, 0, 0, 0xc3,
            ],
            true,
        ),
    ];
    for &(name, code, expect_found) in call_cases {
        let state = module(
            0x1000..0x3000,
            &[
                (0x1000, code),
                (0x1030, f0),
                (0x1038, f1),
                (0x1040, table),
                (0x1050, &[0xc3]),
            ],
        );
        let (state, _) = discover(state, &[0x1000], &[]);
        assert_eq!(
            state.jump_targets.contains_key(&0x1008),
            expect_found,
            "translated call clobber check for {name}"
        );
    }

    // 3. Second scale or >4 stride drops x4 fact.
    let rescale_cases: &[(&str, &[u8], u32)] = &[
        (
            "shl2+shl2",
            &[
                0xc1, 0xe2, 0x02, 0xc1, 0xe2, 0x02, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x1006,
        ),
        (
            "shl2+add",
            &[
                0xc1, 0xe2, 0x02, 0x01, 0xd2, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x1005,
        ),
        (
            "shl2+lea4",
            &[
                0xc1, 0xe2, 0x02, 0x8d, 0x14, 0x95, 0, 0, 0, 0, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x100a,
        ),
        (
            "shl2+imul4",
            &[
                0xc1, 0xe2, 0x02, 0x6b, 0xd2, 0x04, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x1006,
        ),
        (
            "shl2+shl1+shl2",
            &[
                0xc1, 0xe2, 0x02, 0xd1, 0xe2, 0xc1, 0xe2, 0x02, 0xff, 0x92, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x1008,
        ),
        (
            "stride20_lea_shl2",
            &[
                0x8d, 0x04, 0x89, 0xc1, 0xe0, 0x02, 0xff, 0x90, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x1006,
        ),
    ];
    for &(name, code, call_ip) in rescale_cases {
        let state = module(
            0x1000..0x3000,
            &[(0x1000, code), (0x1030, f0), (0x1038, f1), (0x1040, table)],
        );
        let (state, _) = discover(state, &[0x1000], &[]);
        assert!(
            !state.jump_targets.contains_key(&call_ip),
            "rescale case {name} must drop scaled-by-4"
        );
    }

    // 4. Indirect jumps via track32_table are never treated as complete jump_targets.
    let jmp_cases: &[(&str, &[u8], u32, bool)] = &[
        // 20-byte strided record: lea eax, [ecx+ecx*4]; shl eax, 2; jmp [eax + 0x1040]
        (
            "stride20_jmp",
            &[
                0x8d, 0x04, 0x89, 0xc1, 0xe0, 0x02, 0xff, 0xa0, 0x40, 0x10, 0, 0,
            ],
            0x1006,
            false,
        ),
        // Pre-shifted jump: shl edx, 2; jmp [edx + 0x1040]
        (
            "preshifted_jmp",
            &[0xc1, 0xe2, 0x02, 0xff, 0xa2, 0x40, 0x10, 0, 0],
            0x1003,
            true,
        ),
        // Register-loaded jump: mov eax, [edx*4 + 0x1040]; jmp eax
        (
            "reg_loaded_jmp",
            &[0x8b, 0x04, 0x95, 0x40, 0x10, 0, 0, 0xff, 0xe0],
            0x1007,
            true,
        ),
    ];
    for &(name, code, jmp_ip, expect_discovered) in jmp_cases {
        let state = module(
            0x1000..0x3000,
            &[(0x1000, code), (0x1030, f0), (0x1038, f1), (0x1040, table)],
        );
        let (state, _) = discover(state, &[0x1000], &[]);
        assert!(
            !state.jump_targets.contains_key(&jmp_ip),
            "{name} must not be trusted as a complete jump_targets list"
        );
        if expect_discovered {
            assert!(
                state.blocks.contains_key(&0x1030) && state.blocks.contains_key(&0x1038),
                "{name} should still discover targets"
            );
            assert!(
                state.taken.contains(&0x1030) && state.taken.contains(&0x1038),
                "{name} targets must stay taken for runtime dispatch"
            );
        }
    }
}

/// H90: only jump tables in read-only sections count as complete for indirect jumps; a table
/// in a writable section (e.g. `.data`) still discovers its statically initialized targets and
/// marks them `taken`, while leaving `jump_targets` absent so regflow/func/kept stay sound.
/// Indirect calls through a writable table keep discovering targets for `callflags`.
#[test]
fn h90_writable_jump_table_is_not_complete() {
    let table: &[u8] = &[0x30, 0x10, 0, 0, 0x38, 0x10, 0, 0];
    let f0: &[u8] = &[0xf8, 0xc3];
    let f1: &[u8] = &[0xf9, 0xc3];

    let make = |dispatch: &[u8], writable: bool| {
        let mut state = module(
            0x1000..0x3000,
            &[(0x1000, dispatch), (0x1030, f0), (0x1038, f1)],
        );
        state.mem.reserve(".data".into(), 0x5000, 0x1000);
        state.mem.write_bytes(0x5000, table);
        if writable {
            let crate::Module::Windows(m) = &mut state.module else {
                unreachable!()
            };
            m.writable.push(0x5000..0x6000);
        }
        discover(state, &[0x1000], &[])
    };

    // jmp [eax*4 + 0x5000]
    let jmp_code: &[u8] = &[0xff, 0x24, 0x85, 0x00, 0x50, 0, 0];
    let (ro, _) = make(jmp_code, false);
    assert_eq!(ro.jump_targets.get(&0x1000), Some(&vec![0x1030, 0x1038]));

    let (rw, _) = make(jmp_code, true);
    assert!(
        !rw.jump_targets.contains_key(&0x1000),
        "writable jump table must not be marked complete"
    );
    assert!(rw.blocks.contains_key(&0x1030) && rw.blocks.contains_key(&0x1038));
    assert!(rw.taken.contains(&0x1030) && rw.taken.contains(&0x1038));

    // call [eax*4 + 0x5000]; ret in a writable section still discovers targets for callflags.
    let call_code: &[u8] = &[0xff, 0x14, 0x85, 0x00, 0x50, 0, 0, 0xc3];
    let (rw_call, _) = make(call_code, true);
    assert_eq!(
        rw_call.jump_targets.get(&0x1000),
        Some(&vec![0x1030, 0x1038])
    );
    assert!(rw_call.taken.contains(&0x1030) && rw_call.taken.contains(&0x1038));
}

fn windows(state: &mut State) -> &mut crate::WindowsModule {
    let crate::Module::Windows(m) = &mut state.module else {
        unreachable!()
    };
    m
}

/// `and eax, 1; jmp [eax*4 + table]`: whole in read-only memory, not in memory the program can
/// write to.
#[test]
fn a_writable_table_with_a_known_index_may_have_other_cases() {
    for writable in [false, true] {
        let mut state = module(
            0x1000..0x3000,
            &[
                (0x1000, &[0x83, 0xe0, 1, 0xff, 0x24, 0x85, 0, 0x50, 0, 0]),
                (0x1030, &[0xf8, 0xc3]),
                (0x1038, &[0xf9, 0xc3]),
            ],
        );
        state.mem.reserve(".data".into(), 0x5000, 0x1000);
        (state.mem).write_bytes(0x5000, &[0x30, 0x10, 0, 0, 0x38, 0x10, 0, 0]);
        windows(&mut state)
            .writable
            .extend(writable.then_some(0x5000..0x6000));
        assert_eq!(whole(state, 0x1003), !writable);
    }
}

/// A table's case that is found only when the index's bound is known (the entry before it is no
/// code) has a jump of its own through a table the program can write to. That jump may have other
/// cases too, and what the table holds counts as entered from anywhere.
#[test]
fn a_jump_found_with_a_table_s_bound_may_have_other_cases() {
    let table: Vec<u8> = [0x1040u32, 0x1200, 0x1060, 0x1040]
        .iter()
        .flat_map(|t| t.to_le_bytes())
        .collect();
    // 1000: and eax, 3; test ebx, ebx; jz 1008
    // 1007: nop
    // 1008: nop; jmp [eax*4 + 0x1100]
    let first = [
        0x83, 0xe0, 3, 0x85, 0xdb, 0x74, 1, 0x90, 0x90, 0xff, 0x24, 0x85, 0, 0x11, 0, 0,
    ];
    // 1060: cmp ecx, 1; ja 106c
    // 1065: jmp [ecx*4 + 0x5000]
    // 106c: ret
    let second = [
        0x83, 0xf9, 1, 0x77, 7, 0xff, 0x24, 0x8d, 0, 0x50, 0, 0, 0xc3,
    ];
    let mut state = module(
        0x1000..0x3000,
        &[
            (0x1000, &first),
            (0x1040, &[0xf8, 0xc3]),
            (0x1050, &[0xf8, 0xc3]),
            (0x1058, &[0xf9, 0xc3]),
            (0x1060, &second),
            (0x1100, &table),
        ],
    );
    state.mem.reserve(".data".into(), 0x5000, 0x1000);
    (state.mem).write_bytes(0x5000, &[0x50, 0x10, 0, 0, 0x58, 0x10, 0, 0]);
    windows(&mut state).writable.push(0x5000..0x6000);
    let (state, _) = discover(state, &[0x1000], &[]);
    assert!(state.blocks.contains_key(&0x1065), "the case was not found");
    assert!(state.incomplete_jumps.contains(&0x1065));
    assert!(state.taken.contains(&0x1050) && state.taken.contains(&0x1058));
}

/// Whether discovery finds that the jump at `jmp` has no other cases than its table's.
fn whole(state: State, jmp: u32) -> bool {
    let (state, _) = discover(state, &[0x1000], &[]);
    state.jump_targets.contains_key(&jmp) && !state.incomplete_jumps.contains(&jmp)
}

/// Two ways to `jmp [ecx*4 + 0x1100]`, one behind `and ecx, 3`, the other behind `and ecx, 7`: a
/// table of eight is whole only if every entry is a case and none can be written to.
/// 1000: test eax, eax; jz 1010        1005: and ecx, 7; jmp 1020
/// 1010: and ecx, 3; jmp 1020
#[test]
fn a_table_two_masks_bound_needs_all_entries_of_the_wider() {
    let case = |n: u32| 0x1040 + 8 * n;
    // (entry 6, what the program can write to, whole)
    let table = 0x1100;
    let tries = [
        (case(6), None, true),
        // Nothing but zeros there.
        (0x1200, None, false),
        (case(6), Some(table + 24..table + 28), false),
        (case(6), Some(table + 32..table + 36), true),
    ];
    for (six, writable, want) in tries {
        let entries: Vec<u8> = (0..8)
            .flat_map(|n| if n == 6 { six } else { case(n) }.to_le_bytes())
            .collect();
        let mut code: Vec<(u32, &[u8])> = vec![
            (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0x90]),
            (0x1005, &[0x83, 0xe1, 7, 0xeb, 0x16]),
            (0x1010, &[0x83, 0xe1, 3, 0xeb, 0x0b]),
            (0x1020, &[0xff, 0x24, 0x8d, 0, 0x11, 0, 0]),
            (table, &entries),
        ];
        code.extend((0..8).map(|n| (case(n), &[0x40u8, 0xc3][..])));
        let mut state = module(0x1000..0x3000, &code);
        windows(&mut state).writable.extend(writable.clone());
        assert_eq!(whole(state, 0x1020), want, "{six:x} {writable:x?}");
    }
}

/// `and eax, 3; jmp [eax*4 + 0x1100]`, entry 0 of the table an address no case starts at. Where no
/// code can be, that is no case: below 64 KB and, unless the exe takes more, from 2 GB on. In a
/// DOS program there can be code anywhere.
#[test]
fn an_entry_is_no_case_where_windows_gives_no_memory() {
    let headers = 0x6000;
    let (exe, large, dll, dos) = (0, 1, 2, 3);
    for (entry, whole_in) in [
        (0x500u32, &[exe, large, dll][..]),
        (0x9000_403a, &[exe]),
        (0x20_0000, &[]),
        // In the code, and nothing but zeros.
        (0x1200, &[]),
        (0x1030, &[exe, large, dll, dos]),
    ] {
        for kind in [exe, large, dll, dos] {
            let entries: Vec<u8> = [entry, 0x1030, 0x1038, 0x1030]
                .iter()
                .flat_map(|t| t.to_le_bytes())
                .collect();
            let mut state = module(
                0x1000..0x3000,
                &[
                    (0x1000, &[0x83, 0xe0, 3, 0xff, 0x24, 0x85, 0, 0x11, 0, 0]),
                    (0x1030, &[0xf8, 0xc3]),
                    (0x1038, &[0xf9, 0xc3]),
                    (0x1100, &entries),
                ],
            );
            state.mem.reserve("exe header".into(), headers, 0x1000);
            state.mem.write_bytes(headers + 0x3c, &[0x80, 0, 0, 0]);
            let flags = if kind == large { 0x122u16 } else { 0x102 };
            (state.mem).write_bytes(headers + 0x80 + 0x16, &flags.to_le_bytes());
            let m = windows(&mut state);
            m.headers = headers..headers + 0x400;
            m.is_dll = kind == dll;
            m.flat_dos = kind == dos;
            let want = whole_in.contains(&kind);
            assert_eq!(whole(state, 0x1003), want, "{entry:x}, kind {kind}");
        }
    }
}

/// The loader writes to the import table wherever it is; nothing says which of a DOS program's
/// data is written to.
#[test]
fn a_table_among_imports_or_in_dos_data_may_have_other_cases() {
    for (import, dos, want) in [
        (None, false, true),
        (Some(0x5004), false, false),
        (Some(0x5008), false, true),
        (None, true, false),
    ] {
        let mut state = module(
            0x1000..0x3000,
            &[
                (0x1000, &[0x83, 0xe0, 1, 0xff, 0x24, 0x85, 0, 0x50, 0, 0]),
                (0x1030, &[0xf8, 0xc3]),
                (0x1038, &[0xf9, 0xc3]),
            ],
        );
        state.mem.reserve(".rdata".into(), 0x5000, 0x1000);
        (state.mem).write_bytes(0x5000, &[0x30, 0x10, 0, 0, 0x38, 0x10, 0, 0]);
        let m = windows(&mut state);
        m.flat_dos = dos;
        m.imports.extend(import.map(|iat_addr| crate::Import {
            dll: "kernel32".into(),
            func: "Sleep".into(),
            iat_addr,
            addr: 0,
            data: false,
            module: false,
        }));
        assert_eq!(whole(state, 0x1003), want, "{import:x?}, DOS {dos}");
    }
}

/// H96 + H103: `cmp reg, limit` bounds survive the conditional branch that follows them
/// (`ja`/`jae`/`jbe`, without falsely truncating on `je`), and for a scaled index whose limit is
/// not a multiple of 4 (`cmp esi, 7`), the entry count is `(limit / 4) + 1 = 2`, not 8.
/// Under H103, discovery scans cross-block-bounded tables unbounded (as `main` does) so a later
/// unbounded path can never miss cases, then narrows `jump_targets` to the verified bound once
/// all branches to the dispatch block are known.
#[test]
fn h96_cmp_bound_survives_branch_and_scales_accurately() {
    // 2 real entries (0x1018, 0x1020) followed immediately by 6 entries pointing to adjacent
    // code at 0x1028: once all branches to the dispatch block are known, `jump_targets` is
    // bounded to `[0x1018, 0x1020]`, excluding the adjacent table's `0x1028`.
    let mut table = Vec::new();
    for target in [
        0x1018u32, 0x1020, 0x1028, 0x1028, 0x1028, 0x1028, 0x1028, 0x1028,
    ] {
        table.extend(target.to_le_bytes());
    }
    let cases: &[(&str, &[u8], u32, &[u32])] = &[
        // cmp eax, 1; ja 0x1030; jmp [eax*4 + 0x1040] -> inclusive bound 2 on fallthrough
        (
            "cmp_ja",
            &[
                0x83, 0xf8, 0x01, 0x77, 0x2b, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0,
            ],
            0x1005,
            &[0x1018, 0x1020],
        ),
        // cmp eax, 2; jae 0x1030; jmp [eax*4 + 0x1040] -> strict bound 2 on fallthrough
        (
            "cmp_jae",
            &[
                0x83, 0xf8, 0x02, 0x73, 0x2b, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0,
            ],
            0x1005,
            &[0x1018, 0x1020],
        ),
        // cmp eax, 1; jbe 0x1008; ret; cc cc; jmp [eax*4 + 0x1040] -> bound 2 on taken edge
        (
            "cmp_jbe",
            &[
                0x83, 0xf8, 0x01, 0x76, 0x03, 0xc3, 0xcc, 0xcc, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0,
            ],
            0x1008,
            &[0x1018, 0x1020],
        ),
        // cmp eax, 0; je 0x1030; jmp [eax*4 + 0x1040] -> non-range `je` must NOT truncate to 1
        (
            "cmp_je_no_truncate",
            &[
                0x83, 0xf8, 0x00, 0x74, 0x2b, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0,
            ],
            0x1005,
            &[0x1018, 0x1020, 0x1028],
        ),
        // shl esi, 2; cmp esi, 7; ja 0x1030; call [esi + 0x1040]; ret -> (7/4)+1 = 2, NOT 8!
        (
            "scaled_non_mult4_limit",
            &[
                0xc1, 0xe6, 0x02, 0x83, 0xfe, 0x07, 0x77, 0x28, 0xff, 0x96, 0x40, 0x10, 0, 0, 0xc3,
            ],
            0x1008,
            &[0x1018, 0x1020],
        ),
    ];

    for &(name, code, dispatch_ip, want_targets) in cases {
        let state = module(
            0x1000..0x3000,
            &[
                (0x1000, code),
                (0x1018, &[0x40, 0xc3]),
                (0x1020, &[0x48, 0xc3]),
                (0x1028, &[0x90, 0xc3]),
                (0x1030, &[0xc3]),
                (0x1040, &table),
            ],
        );
        let (state, _) = discover(state, &[0x1000], &[]);
        assert_eq!(
            state.jump_targets.get(&dispatch_ip).map(Vec::as_slice),
            Some(want_targets),
            "case {name}"
        );
    }
}

/// H103: a bound arriving from another block must never truncate a jump-table scan when another
/// path to the dispatch block is discovered later with a weaker/no bound, nor falsely mark the
/// table complete. Same-block bounds and cross-block bounds where every incoming path agrees
/// still apply cleanly.
#[test]
fn h103_cross_block_bound_does_not_truncate_later_unbounded_path() {
    let cases8: [u32; 8] = [
        0x1040, 0x1048, 0x1050, 0x1058, 0x1060, 0x1068, 0x1070, 0x1078,
    ];
    let mut table8 = Vec::new();
    for t in cases8 {
        table8.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3]; // inc eax; ret

    // Helper: assemble `jmp [ecx*4 + 0x1100]` (ff 24 8d 00 11 00 00).
    let dispatch: &[u8] = &[0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0];

    let build = |entry: &[u8], path1: &[u8], path2: &[u8], disp: &[u8]| {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, entry),
            (0x1010, path1),
            (0x1018, path2),
            (0x1020, disp),
            (0x1100, &table8),
        ];
        for &c in &cases8 {
            chunks.push((c, case_body));
        }
        let state = module(0x1000..0x3000, &chunks);
        discover(state, &[0x1000], &[])
    };

    // 1. Path 1 (`and ecx, 3; jmp 0x1020`) reaches 0x1020 BEFORE Path 2 (`mov ecx, [0x5000];
    //    jmp 0x1020`, one hop behind fallthrough 0x1004 -> 0x1018):
    //      1000: test eax, eax; jz 0x1010       (85 c0 74 0c)
    //      1004: jmp 0x1018                     (eb 12)
    //      1010: and ecx, 3; jmp 0x1020         (83 e1 03 eb 0b)
    //      1018: mov ecx, [0x5000]; jmp 0x1020  (8b 0d 00 50 00 00 eb 00)
    let (state, _) = build(
        &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12],
        &[0x83, 0xe1, 0x03, 0xeb, 0x0b],
        &[0x8b, 0x0d, 0x00, 0x50, 0, 0, 0xeb, 0x00],
        dispatch,
    );
    for &c in &cases8 {
        assert!(
            state.blocks.contains_key(&c),
            "case {c:#x} must be discovered (not cut to 4 by Path 1's cross-block bound)"
        );
        assert!(
            state.taken.contains(&c),
            "incomplete cross-block table case {c:#x} must remain taken"
        );
    }
    assert!(
        !state.jump_targets.contains_key(&0x1020),
        "dispatch with weakened cross-block bound must not be marked complete"
    );

    // 2. Mismatched cross-block bounds: Path 1 `and ecx, 3; jmp 0x1020`, Path 2 `and ecx, 7;
    //    jmp 0x1020` (83 e1 07 eb 03). All 8 entries must be discovered, not cut to 4.
    let (state, _) = build(
        &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12],
        &[0x83, 0xe1, 0x03, 0xeb, 0x0b],
        &[0x83, 0xe1, 0x07, 0xeb, 0x03],
        dispatch,
    );
    for &c in &cases8 {
        assert!(
            state.blocks.contains_key(&c),
            "mismatched bounds: case {c:#x} must be discovered"
        );
    }
    // The larger one is the jump's (ranges.rs): the table is whole.
    assert_eq!(
        state.jump_targets.get(&0x1020).map(Vec::as_slice),
        Some(&cases8[..])
    );
    assert!(!state.incomplete_jumps.contains(&0x1020));

    // 3. Both paths agree on `and ecx, 3; jmp 0x1020` and 0x1020 is not taken: once all
    //    branches are known, the verified shorter 4-entry table applies.
    let (state, _) = build(
        &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12],
        &[0x83, 0xe1, 0x03, 0xeb, 0x0b],
        &[0x83, 0xe1, 0x03, 0xeb, 0x03],
        dispatch,
    );
    assert_eq!(
        state.jump_targets.get(&0x1020).map(Vec::as_slice),
        Some(&cases8[..4])
    );

    // 4. Same-block bound (`and ecx, 3; jmp [ecx*4 + 0x1100]` at 0x1020): proved inside the
    //    dispatch block itself, so even with an unbounded incoming Path 2 it bounds to 4.
    let same_block_disp: &[u8] = &[0x83, 0xe1, 0x03, 0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0];
    let (state, _) = build(
        &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12],
        &[0xeb, 0x0e],
        &[0x8b, 0x0d, 0x00, 0x50, 0, 0, 0xeb, 0x00],
        same_block_disp,
    );
    assert_eq!(
        state.jump_targets.get(&0x1023).map(Vec::as_slice),
        Some(&cases8[..4])
    );
    for &c in &cases8[4..] {
        assert!(
            !state.blocks.contains_key(&c),
            "same-block bound should not read past entry 3 ({c:#x})"
        );
    }
}

/// H103: a case label reached through a jump table (32-bit and 64-bit) records an empty incoming
/// edge state so a bound from an ordinary branch to the same label never stays on it, in either
/// discovery order.
#[test]
fn h103_jump_table_target_clears_edge_bound() {
    let cases8: [u32; 8] = [
        0x1040, 0x1048, 0x1050, 0x1058, 0x1060, 0x1068, 0x1070, 0x1078,
    ];
    let mut t2 = Vec::new();
    for t in cases8 {
        t2.extend(t.to_le_bytes());
    }
    let t1: [u8; 8] = [0x20, 0x10, 0, 0, 0x30, 0x10, 0, 0]; // [0x1020, 0x1030]
    let case_body: &[u8] = &[0x40, 0xc3];
    // 0x1020 (case label C): jmp [ecx*4 + 0x1140]
    let c_disp: &[u8] = &[0xff, 0x24, 0x8d, 0x40, 0x11, 0, 0];
    // jmp [edx*4 + 0x1100]
    let t1_disp: &[u8] = &[0xff, 0x24, 0x95, 0x00, 0x11, 0, 0];

    // Order A (32-bit): normal branch (`and ecx, 3; jmp 0x1020` at 0x1010) decodes 0x1020 BEFORE
    // jump table T1 (behind hop 0x1004 -> 0x1018) is scanned.
    let mut chunks_a: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12]), // test eax,eax; jz 1010; jmp 1018
        (0x1010, &[0x83, 0xe1, 0x03, 0xeb, 0x0b]),       // and ecx, 3; jmp 1020
        (0x1018, t1_disp),                               // jmp [edx*4 + 0x1100]
        (0x1020, c_disp),                                // C: jmp [ecx*4 + 0x1140]
        (0x1030, &[0xc3]),                               // T1 case 1
        (0x1100, &t1),
        (0x1140, &t2),
    ];
    for &c in &cases8 {
        chunks_a.push((c, case_body));
    }
    let (state_a, _) = discover(module(0x1000..0x3000, &chunks_a), &[0x1000], &[]);
    for &c in &cases8 {
        assert!(
            state_a.blocks.contains_key(&c),
            "order A: T2 case {c:#x} must be discovered"
        );
    }
    assert!(
        !state_a.jump_targets.contains_key(&0x1020),
        "order A: C reached by T1 must not keep normal branch's bound"
    );

    // Order B (32-bit): jump table T1 (at 0x1010) scans BEFORE normal branch (`and ecx, 3; jmp
    // 0x1020` behind hop 0x1004 -> 0x1018). T1's empty edge state blocks the later bound.
    let mut chunks_b: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12]),
        (0x1010, t1_disp),                         // jmp [edx*4 + 0x1100]
        (0x1018, &[0x83, 0xe1, 0x03, 0xeb, 0x03]), // and ecx, 3; jmp 1020
        (0x1020, c_disp),                          // C: jmp [ecx*4 + 0x1140]
        (0x1030, &[0xc3]),
        (0x1100, &t1),
        (0x1140, &t2),
    ];
    for &c in &cases8 {
        chunks_b.push((c, case_body));
    }
    let (state_b, _) = discover(module(0x1000..0x3000, &chunks_b), &[0x1000], &[]);
    for &c in &cases8 {
        assert!(
            state_b.blocks.contains_key(&c),
            "order B: T2 case {c:#x} must be discovered"
        );
    }

    // 64-bit (`scan_rel_jump_table` at jump_table.rs:217): T1 targets C=0x1030; an ordinary
    // branch `and ecx, 1; jmp 0x1030` also targets C=0x1030. Because T1 records an empty edge
    // state on 0x1030, the normal branch's bound of 2 does not stay on 0x1030 and all 4 entries
    // of C's x64 relative table T2 (at 0x1140) are discovered.
    let cases4: [u32; 4] = [0x1060, 0x1068, 0x1070, 0x1078];
    let mut t1_64 = Vec::new();
    for target in [0x1030u32, 0x1050] {
        t1_64.extend(target.wrapping_sub(0x1100).to_le_bytes());
    }
    let mut t2_64 = Vec::new();
    for target in cases4 {
        t2_64.extend(target.wrapping_sub(0x1140).to_le_bytes());
    }
    let mut chunks64: Vec<(u32, &[u8])> = vec![
        // 1000: test eax, eax; jz 0x1010; jmp 0x1022
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x1c]),
        // 1010: lea rax, [rip -> 0x1100]; movsxd rdx, [rax+rdx*4]; add rdx, rax; jmp rdx
        (
            0x1010,
            &[
                0x48, 0x8d, 0x05, 0xe9, 0x00, 0x00, 0x00, // 1010..1017: lea rax, [0x1100]
                0x48, 0x63, 0x14, 0x90, // 1017..101b: movsxd rdx, [rax+rdx*4]
                0x48, 0x01, 0xc2, // 101b..101e: add rdx, rax
                0xff, 0xe2, // 101e..1020: jmp rdx
            ],
        ),
        // 1022: and ecx, 1; jmp 0x1030
        (0x1022, &[0x83, 0xe1, 0x01, 0xeb, 0x09]),
        // 1030 (C): lea rax, [rip -> 0x1140]; movsxd rdx, [rax+rcx*4]; add rdx, rax; jmp rdx
        (
            0x1030,
            &[
                0x48, 0x8d, 0x05, 0x09, 0x01, 0x00, 0x00, // 1030..1037: lea rax, [0x1140]
                0x48, 0x63, 0x14, 0x88, // 1037..103b: movsxd rdx, [rax+rcx*4]
                0x48, 0x01, 0xc2, // 103b..103e: add rdx, rax
                0xff, 0xe2, // 103e..1040: jmp rdx
            ],
        ),
        (0x1050, &[0xc3]),
        (0x1100, &t1_64),
        (0x1140, &t2_64),
    ];
    for &c in &cases4 {
        chunks64.push((c, &[0xff, 0xc0, 0xc3])); // inc eax; ret
    }
    let mut state64 = module(0x1000..0x3000, &chunks64);
    let crate::Module::Windows(m) = &mut state64.module else {
        unreachable!()
    };
    m.bits = 64;
    let (state64, _) = discover(state64, &[0x1000], &[]);
    assert_eq!(
        state64.jump_targets.get(&0x103e).map(Vec::as_slice),
        Some(&cases4[..]),
        "64-bit jump table target must clear normal branch's bound so all 4 cases are found"
    );
}

/// H119: when an intermediate block sits between a later unbounded path and the dispatch
/// block (`1010: and ecx, 3; jmp 1020`, `1020: test edx, edx; je 1030` -> fallthrough
/// `1024: jmp [ecx*4+T]`, later `1018: mov ecx, [mem]; jmp 1020`), `1020` does not set a bound
/// itself so `1024` must NOT be cut to 4 entries or marked complete.
#[test]
fn h119_indirect_pred_cannot_verify_cross_block_bound() {
    let cases8: [u32; 8] = [
        0x1040, 0x1048, 0x1050, 0x1058, 0x1060, 0x1068, 0x1070, 0x1078,
    ];
    let mut table8 = Vec::new();
    for t in cases8 {
        table8.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3]; // inc eax; ret

    // 1000: test eax, eax; jz 0x1010; jmp 0x1018   (85 c0 74 0c eb 12)
    // 1010: and ecx, 3; jmp 0x1020                 (83 e1 03 eb 0b)  [decoded first -> 1020 -> 1024]
    // 1018: mov ecx, [0x5000]; jmp 0x1020          (8b 0d 00 50 00 00 eb 00) [decoded later!]
    // 1020: test edx, edx; je 0x1030               (85 d2 74 0c)     [falls through to 1024]
    // 1024: jmp [ecx*4 + 0x1100]                   (ff 24 8d 00 11 00 00)
    // 1030: ret                                    (c3)
    let mut chunks: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12]),
        (0x1010, &[0x83, 0xe1, 0x03, 0xeb, 0x0b]),
        (0x1018, &[0x8b, 0x0d, 0x00, 0x50, 0, 0, 0xeb, 0x00]),
        (
            0x1020,
            &[0x85, 0xd2, 0x74, 0x0c, 0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0],
        ),
        (0x1030, &[0xc3]),
        (0x1100, &table8),
    ];
    for c in cases8 {
        chunks.push((c, case_body));
    }
    let (state, _) = discover(module(0x1000..0x3000, &chunks), &[0x1000], &[]);
    for c in cases8 {
        assert!(
            state.blocks.contains_key(&c),
            "H119: case {c:#x} must be discovered"
        );
        assert!(
            state.taken.contains(&c),
            "H119: incomplete table case {c:#x} must remain taken"
        );
    }
    assert!(
        !state.jump_targets.contains_key(&0x1024),
        "H119: dispatch behind intermediate block 0x1020 must not be cut to 4 or marked complete: {:?}",
        state.jump_targets.get(&0x1024)
    );
}

/// H120: a later jump into the middle of a block (`A: inc eax; X: inc ebx; jmp [ecx*4+T]`,
/// where `A` was initially decoded with cross-block bound 4 and later code jumps to `X`
/// unbounded) splits `A` at `X`, replaces `A`'s stale cross-block record, and does not cut the
/// table to 4 entries. Also covers splitting a same-block-bounded block (`A: and ecx, 3; X: jmp`).
#[test]
fn h120_split_block_clears_stale_cross_block_bound() {
    let cases8: [u32; 8] = [
        0x1040, 0x1048, 0x1050, 0x1058, 0x1060, 0x1068, 0x1070, 0x1078,
    ];
    let mut table8 = Vec::new();
    for t in cases8 {
        table8.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];

    // 1. Cross-block bound on A=0x1020 (`inc eax; X=0x1021: inc ebx; 0x1022: jmp [ecx*4+0x1100]`),
    //    later jump from 0x1018 enters X=0x1021 unbounded.
    //    1000: test eax, eax; jz 0x1010; jmp 0x1018
    //    1010: and ecx, 3; jmp 0x1020
    //    1018: mov ecx, [0x5000]; jmp 0x1021   (8b 0d 00 50 00 00 eb 01)
    let mut chunks: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12]),
        (0x1010, &[0x83, 0xe1, 0x03, 0xeb, 0x0b]),
        (0x1018, &[0x8b, 0x0d, 0x00, 0x50, 0, 0, 0xeb, 0x01]),
        (0x1020, &[0x40, 0x43, 0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0]),
        (0x1100, &table8),
    ];
    for c in cases8 {
        chunks.push((c, case_body));
    }
    let (state, _) = discover(module(0x1000..0x3000, &chunks), &[0x1000], &[]);
    for c in cases8 {
        assert!(
            state.blocks.contains_key(&c),
            "H120 (cross-block split): case {c:#x} must be discovered"
        );
    }
    assert_eq!(
        state.jump_targets.get(&0x1022).map(Vec::as_slice),
        Some(&cases8[..]),
        "H120: split block X must not retain stale 4-entry bound from A"
    );

    // 2. Same-block bound on A=0x1020 (`and ecx, 3; X=0x1023: jmp [ecx*4+0x1100]`), later jump
    //    from 0x1018 enters X=0x1023 unbounded. X must re-scan unbounded and discover all 8 cases.
    //    1010: jmp 0x1020                       (eb 0e)
    //    1018: mov ecx, [0x5000]; jmp 0x1023    (8b 0d 00 50 00 00 eb 03)
    //    1020: and ecx, 3; jmp [ecx*4+0x1100]   (83 e1 03 ff 24 8d 00 11 00 00)
    let mut chunks2: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x12]),
        (0x1010, &[0xeb, 0x0e]),
        (0x1018, &[0x8b, 0x0d, 0x00, 0x50, 0, 0, 0xeb, 0x03]),
        (
            0x1020,
            &[0x83, 0xe1, 0x03, 0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0],
        ),
        (0x1100, &table8),
    ];
    for c in cases8 {
        chunks2.push((c, case_body));
    }
    let (state2, _) = discover(module(0x1000..0x3000, &chunks2), &[0x1000], &[]);
    assert_eq!(
        state2.jump_targets.get(&0x1023).map(Vec::as_slice),
        Some(&cases8[..]),
        "H120: split same-block dispatch X must re-scan unbounded and discover all 8 cases"
    );
}

/// H157: when a block originally decoded `mov eax, [ecx*4 + T]; L: call eax` and recorded `T`
/// in `jump_table_of[L]`, a later branch jumping directly to `L` splits the block so `L` now
/// decodes only `call eax` with no known table; `clear_jump_dispatch(L)` must clear the stale
/// `jump_targets[L]` record so `callflags` does not treat `T` as the only callees of `L`.
#[test]
fn h157_split_block_clears_stale_table_on_plain_indirect_call() {
    let cases2: [u32; 2] = [0x1040, 0x1048];
    let mut table2 = Vec::new();
    for t in cases2 {
        table2.extend(t.to_le_bytes());
    }
    // 1000: test edx, edx; jz 0x1010; jmp 0x1020
    // 1010: mov eax, [ecx*4 + 0x1100] (8b 04 8d 00 11 00 00) -> 7 bytes, so L = 0x1017
    // 1017: call eax (ff d0); ret (c3)
    // 1020: mov eax, [0x5000] (a1 00 50 00 00); jmp 0x1017 (eb f0)
    let chunks: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xd2, 0x74, 0x0c, 0xeb, 0x1a]),
        (
            0x1010,
            &[0x8b, 0x04, 0x8d, 0x00, 0x11, 0, 0, 0xff, 0xd0, 0xc3],
        ),
        (0x1020, &[0xa1, 0x00, 0x50, 0, 0, 0xeb, 0xf0]),
        (0x1100, &table2),
        (0x1040, &[0x40, 0xc3]),
        (0x1048, &[0x43, 0xc3]),
    ];
    let (state, _) = discover(module(0x1000..0x3000, &chunks), &[0x1000], &[]);
    assert_eq!(
        state.jump_targets.get(&0x1017),
        None,
        "H157: split block starting at L=0x1017 (`call eax`) must clear stale jump_targets record"
    );
}

/// H123: an unbounded scan that stops early at a non-code hole (e.g. unused slot 0) must
/// remember only the slots actually read, so a later switch on the same table with a known
/// length (`and eax, 7`) rescans and discovers the cases behind the hole (32-bit and 64-bit).
#[test]
fn h123_unbounded_stop_at_hole_does_not_block_later_known_len_scan() {
    let cases7: [u32; 7] = [0x1048, 0x1050, 0x1058, 0x1060, 0x1068, 0x1070, 0x1078];
    let mut table8 = Vec::new();
    table8.extend(0u32.to_le_bytes()); // slot 0 unused (non-code)
    for t in cases7 {
        table8.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];

    // 32-bit: 0x1010 scans unbounded first (stops at slot 0, slots_read = 0); 0x1020 has
    // same-block `and eax, 7` (known_len = 8 > 0) and must rescan slots 0..8.
    let mut chunks: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x1a]), // test eax,eax; jz 1010; jmp 1020
        (0x1010, &[0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0]), // jmp [ecx*4 + 0x1100] (unbounded)
        (
            0x1020,
            &[0x83, 0xe0, 0x07, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0],
        ), // and eax, 7; jmp [eax*4 + 0x1100]
        (0x1100, &table8),
    ];
    for c in cases7 {
        chunks.push((c, case_body));
    }
    let (state, _) = discover(module(0x1000..0x3000, &chunks), &[0x1000], &[]);
    assert_eq!(
        state.jump_targets.get(&0x1023).map(Vec::as_slice),
        Some(&cases7[..]),
        "H123 (32-bit): known_len scan must rescan past slot-0 hole after unbounded scan stopped at 0"
    );

    // 64-bit: same scenario with `scan_rel_jump_table`: slot 0 is 0 (points to table 0x1100,
    // which fails `is_case` because it starts with 00 00 00 00), slots 1..3 are valid cases.
    let cases3: [u32; 3] = [0x1060, 0x1068, 0x1070];
    let mut table4_64 = Vec::new();
    table4_64.extend(0u32.to_le_bytes()); // slot 0 -> 0x1100 (zeros, non-code)
    for t in cases3 {
        table4_64.extend(t.wrapping_sub(0x1100).to_le_bytes());
    }
    let mut chunks64: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c, 0xeb, 0x1a]), // jz 0x1010; jmp 0x1020
        // 0x1010: unbounded x64 switch on 0x1100
        (
            0x1010,
            &[
                0x48, 0x8d, 0x05, 0xe9, 0x00, 0x00, 0x00, // lea rax, [0x1100]
                0x48, 0x63, 0x14, 0x88, // movsxd rdx, [rax + rcx*4]
                0x48, 0x01, 0xc2, // add rdx, rax
                0xff, 0xe2, // jmp rdx (0x101e)
            ],
        ),
        // 0x1020: bounded x64 switch (`and ecx, 3`) on 0x1100
        (
            0x1020,
            &[
                0x83, 0xe1, 0x03, // and ecx, 3
                0x48, 0x8d, 0x05, 0xd6, 0x00, 0x00, 0x00, // lea rax, [0x1100] (0x102a + 0xd6)
                0x48, 0x63, 0x14, 0x88, // movsxd rdx, [rax + rcx*4]
                0x48, 0x01, 0xc2, // add rdx, rax
                0xff, 0xe2, // jmp rdx (0x1031)
            ],
        ),
        (0x1100, &table4_64),
    ];
    for c in cases3 {
        chunks64.push((c, &[0xff, 0xc0, 0xc3]));
    }
    let mut state64 = module(0x1000..0x3000, &chunks64);
    let crate::Module::Windows(m) = &mut state64.module else {
        unreachable!()
    };
    m.bits = 64;
    let (state64, _) = discover(state64, &[0x1000], &[]);
    assert_eq!(
        state64.jump_targets.get(&0x1031).map(Vec::as_slice),
        Some(&cases3[..]),
        "H123 (64-bit): known_len rel-table scan must rescan past slot-0 hole"
    );
}

/// H122: in 64-bit code, two switches share one `lea r15, [__ImageBase]` loaded at the
/// function's start, where the second switch sits in a block `T` that is also a case of the
/// first switch. Merging the switch block's known register addresses (without bounds) into
/// each case label preserves `r15` in `T` (while still clearing path-specific bounds from an
/// ordinary branch), in both discovery orders and when `T` is reached only through the first
/// switch.
#[test]
fn h122_x64_switch_preserves_image_base_reg_across_case_label() {
    let base: u32 = 0x1000;
    let t_block: u32 = 0x1040;
    let s1_other: u32 = 0x1050;
    let s2_cases: [u32; 4] = [0x1060, 0x1068, 0x1070, 0x1078];

    let mut t1 = Vec::new();
    for target in [t_block, s1_other] {
        t1.extend(target.wrapping_sub(base).to_le_bytes());
    }
    t1.extend(0xffff_ffffu32.to_le_bytes()); // sentinel: base - 1 = 0x0fff (outside code)
    let mut t2 = Vec::new();
    for target in s2_cases {
        t2.extend(target.wrapping_sub(base).to_le_bytes());
    }
    t2.extend(0xffff_ffffu32.to_le_bytes());

    // S1 (table at 0x1100 = r15 + 0x100):
    //   movsxd rax, dword [r15 + rcx*4 + 0x100]; add rax, r15; jmp rax  (13 bytes, jmp at +11)
    let s1_code: &[u8] = &[
        0x49, 0x63, 0x84, 0x8f, 0x00, 0x01, 0, 0, 0x4c, 0x01, 0xf8, 0xff, 0xe0,
    ];
    // S2 at T=0x1040 (table at 0x1140 = r15 + 0x140, NO `lea r15` here!):
    //   movsxd rax, dword [r15 + rdx*4 + 0x140]; add rax, r15; jmp rax  (13 bytes, jmp at 0x104b)
    let s2_code: &[u8] = &[
        0x49, 0x63, 0x84, 0x97, 0x40, 0x01, 0, 0, 0x4c, 0x01, 0xf8, 0xff, 0xe0,
    ];

    // Order A: S1 (0x1010) decoded BEFORE T (0x1040), while an ordinary branch (0x1028) also
    // jumps to T with `and edx, 1`. S1 must keep r15=0x1000 on T while clearing `and edx, 1`
    // so S2 is recognized and discovers all 4 cases (not 0 and not cut to 2).
    //   0x1000: lea r15, [rip -> 0x1000]  (4c 8d 3d f9 ff ff ff)
    //   0x1007: test eax, eax; jz 0x1010  (85 c0 74 05)
    //   0x100b: jmp 0x1028                (eb 1b)
    //   0x1010: S1                        (jmp rax at 0x101b)
    //   0x1028: and edx, 1; jmp 0x1040    (83 e2 01 eb 13)
    //   0x1040: T (S2)                    (jmp rax at 0x104b)
    let run_order = |label: &str, entry: &[u8], s1_addr: u32, branch_addr: Option<(u32, &[u8])>| {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, entry),
            (s1_addr, s1_code),
            (t_block, s2_code),
            (s1_other, &[0xc3]),
            (0x1100, &t1),
            (0x1140, &t2),
        ];
        if let Some((addr, bytes)) = branch_addr {
            chunks.push((addr, bytes));
        }
        for c in s2_cases {
            chunks.push((c, &[0xff, 0xc0, 0xc3]));
        }
        let mut state = module(0x1000..0x3000, &chunks);
        let crate::Module::Windows(m) = &mut state.module else {
            unreachable!()
        };
        m.bits = 64;
        let (state, _) = discover(state, &[0x1000], &[]);
        assert_eq!(
            state.jump_targets.get(&(s1_addr + 11)).map(Vec::as_slice),
            Some(&[t_block, s1_other][..]),
            "{label}: S1 targets"
        );
        assert_eq!(
            state.jump_targets.get(&(t_block + 11)).map(Vec::as_slice),
            Some(&s2_cases[..]),
            "{label}: S2 in T must recognize r15 and discover all 4 cases"
        );
    };

    // Order A: S1 decoded first (jz -> 0x1010), ordinary bounded branch decoded second (0x1028 -> T).
    run_order(
        "order A (S1 before T)",
        &[
            0x4c, 0x8d, 0x3d, 0xf9, 0xff, 0xff, 0xff, // lea r15, [0x1000]
            0x85, 0xc0, 0x74, 0x05, // test eax, eax; jz 0x1010
            0xeb, 0x1b, // jmp 0x1028
        ],
        0x1010,
        Some((0x1028, &[0x83, 0xe2, 0x01, 0xeb, 0x13])), // and edx, 1; jmp 0x1040
    );

    // Order B: ordinary branch reaches T first (jz -> 0x1040), S1 decoded second (0x1020).
    //   0x1000: lea r15, [0x1000]; test eax, eax; jz 0x1040 (74 35); jmp 0x1020 (eb 13)
    run_order(
        "order B (T before S1)",
        &[
            0x4c, 0x8d, 0x3d, 0xf9, 0xff, 0xff, 0xff, // lea r15, [0x1000]
            0x85, 0xc0, 0x74, 0x35, // test eax, eax; jz 0x1040
            0xeb, 0x13, // jmp 0x1020
        ],
        0x1020,
        None,
    );

    // Order C: T reached ONLY as a case of S1 (no ordinary branch to T at all).
    run_order(
        "order C (T via S1 only)",
        &[
            0x4c, 0x8d, 0x3d, 0xf9, 0xff, 0xff, 0xff, // lea r15, [0x1000]
            0xeb, 0x07, // jmp 0x1010
        ],
        0x1010,
        None,
    );
}

/// Two back-to-back unbounded 32-bit jump tables (as VC 7.1 emits in d3simd 0x42c810): T1's
/// forward scan must not bleed into T2 and T2's backward scan must not bleed into T1,
/// regardless of discovery order. Also checks three consecutive unbounded tables.
#[test]
fn adjacent_unbounded_tables_do_not_bleed_in_either_order() {
    let cases1: [u32; 4] = [0x1040, 0x1048, 0x1050, 0x1058];
    let cases2: [u32; 8] = [
        0x1060, 0x1068, 0x1070, 0x1078, 0x1080, 0x1088, 0x1090, 0x1098,
    ];
    let cases3: [u32; 3] = [0x10a0, 0x10a8, 0x10b0];
    let case_body: &[u8] = &[0x40, 0xc3]; // inc eax; ret

    let mut tables12 = Vec::new();
    for t in cases1.into_iter().chain(cases2) {
        tables12.extend(t.to_le_bytes());
    }
    // 0x1000: jmp [eax*4 + 0x1100]  (T1: 4 entries at 0x1100..0x1110)
    // 0x1010: jmp [ecx*4 + 0x1110]  (T2: 8 entries at 0x1110..0x1130)
    let disp1: &[u8] = &[0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    let disp2: &[u8] = &[0xff, 0x24, 0x8d, 0x10, 0x11, 0, 0];

    for entries in [[0x1000, 0x1010], [0x1010, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> =
            vec![(0x1000, disp1), (0x1010, disp2), (0x1100, &tables12)];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        assert_eq!(
            state.jump_targets.get(&0x1000).map(Vec::as_slice),
            Some(&cases1[..]),
            "order {entries:x?}: T1 must not bleed forward into T2"
        );
        assert_eq!(
            state.jump_targets.get(&0x1010).map(Vec::as_slice),
            Some(&cases2[..]),
            "order {entries:x?}: T2 must not bleed backward into T1"
        );
    }

    // Three back-to-back unbounded tables discovered in reverse order (T3, T2, T1).
    let mut tables123 = tables12;
    for t in cases3 {
        tables123.extend(t.to_le_bytes());
    }
    // 0x1020: jmp [edx*4 + 0x1130]  (T3: 3 entries at 0x1130..0x113c)
    let disp3: &[u8] = &[0xff, 0x24, 0x95, 0x30, 0x11, 0, 0];
    let mut chunks: Vec<(u32, &[u8])> = vec![
        (0x1000, disp1),
        (0x1010, disp2),
        (0x1020, disp3),
        (0x1100, &tables123),
    ];
    for c in cases1.into_iter().chain(cases2).chain(cases3) {
        chunks.push((c, case_body));
    }
    let (state, _) = discover(
        module(0x1000..0x3000, &chunks),
        &[0x1020, 0x1010, 0x1000],
        &[],
    );
    assert_eq!(
        state.jump_targets.get(&0x1000).map(Vec::as_slice),
        Some(&cases1[..])
    );
    assert_eq!(
        state.jump_targets.get(&0x1010).map(Vec::as_slice),
        Some(&cases2[..])
    );
    assert_eq!(
        state.jump_targets.get(&0x1020).map(Vec::as_slice),
        Some(&cases3[..])
    );
}

/// Bounded T1 immediately followed by unbounded T2 (as VC 7.1 emits in d3simd 0x42bb40):
/// T2's backward scan stops at T1's forward range for both same-block and cross-block bounds
/// on T1, in either discovery order.
#[test]
fn bounded_table_stops_following_unbounded_tables_backward_scan() {
    let cases1: [u32; 4] = [0x1040, 0x1048, 0x1050, 0x1058];
    let cases2: [u32; 8] = [
        0x1060, 0x1068, 0x1070, 0x1078, 0x1080, 0x1088, 0x1090, 0x1098,
    ];
    let case_body: &[u8] = &[0x40, 0xc3];

    let mut tables12 = Vec::new();
    for t in cases1.into_iter().chain(cases2) {
        tables12.extend(t.to_le_bytes());
    }
    let disp2: &[u8] = &[0xff, 0x24, 0x8d, 0x10, 0x11, 0, 0];

    // Variant A: T1 has a same-block bound (`and eax, 3; jmp [eax*4 + 0x1100]`).
    let same_block_t1: &[u8] = &[0x83, 0xe0, 0x03, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    // Variant B: T1 has a cross-block bound (`cmp eax, 3; ja 0x1030; jmp [eax*4 + 0x1100]`).
    let cross_block_t1: &[u8] = &[
        0x83, 0xf8, 0x03, 0x77, 0x2b, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0,
    ];

    for (label, disp1, jmp1_ip) in [
        ("same-block", same_block_t1, 0x1003u32),
        ("cross-block", cross_block_t1, 0x1005u32),
    ] {
        for entries in [[0x1000, 0x1010], [0x1010, 0x1000]] {
            let mut chunks: Vec<(u32, &[u8])> = vec![
                (0x1000, disp1),
                (0x1010, disp2),
                (0x1030, &[0xc3]),
                (0x1100, &tables12),
            ];
            for c in cases1.into_iter().chain(cases2) {
                chunks.push((c, case_body));
            }
            let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
            assert_eq!(
                state.jump_targets.get(&jmp1_ip).map(Vec::as_slice),
                Some(&cases1[..]),
                "{label} order {entries:x?}: T1 targets"
            );
            assert_eq!(
                state.jump_targets.get(&0x1010).map(Vec::as_slice),
                Some(&cases2[..]),
                "{label} order {entries:x?}: T2 must not bleed backward into bounded T1"
            );
        }
    }
}

/// Genuine backward-indexed tables (no preceding table, negative-indexed alias for the end of
/// a forward table as in MSVC memcpy, and centered negative+positive tables) keep all of their
/// backward entries.
#[test]
fn genuine_backward_indexed_table_keeps_its_entries() {
    let cases4: [u32; 4] = [0x1040, 0x1048, 0x1050, 0x1058];
    let case_body: &[u8] = &[0x40, 0xc3];
    let mut table4 = Vec::new();
    for t in cases4 {
        table4.extend(t.to_le_bytes());
    }
    // Code right at 0x1110 (the table's end): mov eax, [ebp+8]; ret (not a code address).
    let after_table: &[u8] = &[0x8b, 0x45, 0x08, 0xc3];

    // 1. Standalone negative-indexed table (`sub ecx, 4; jmp [ecx*4 + 0x1110]`).
    let mut chunks: Vec<(u32, &[u8])> = vec![
        (
            0x1000,
            &[0x83, 0xe9, 0x04, 0xff, 0x24, 0x8d, 0x10, 0x11, 0, 0],
        ),
        (0x1100, &table4),
        (0x1110, after_table),
    ];
    for c in cases4 {
        chunks.push((c, case_body));
    }
    let (state, _) = discover(module(0x1000..0x3000, &chunks), &[0x1000], &[]);
    assert_eq!(
        state.jump_targets.get(&0x1003).map(Vec::as_slice),
        Some(&cases4[..]),
        "standalone backward-indexed table must keep all 4 entries"
    );

    // 2. Negative-indexed alias sharing the end of a forward table (MSVC memcpy pattern):
    //    0x1000: jmp [edx*4 + 0x1100]  (forward: 0x1100..0x1110)
    //    0x1010: sub ecx, 4; jmp [ecx*4 + 0x1110]  (backward: 0x110c..0x1100)
    let mut chunks_alias: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0xff, 0x24, 0x95, 0x00, 0x11, 0, 0]),
        (
            0x1010,
            &[0x83, 0xe9, 0x04, 0xff, 0x24, 0x8d, 0x10, 0x11, 0, 0],
        ),
        (0x1100, &table4),
        (0x1110, after_table),
    ];
    for c in cases4 {
        chunks_alias.push((c, case_body));
    }
    let (state, _) = discover(
        module(0x1000..0x3000, &chunks_alias),
        &[0x1000, 0x1010],
        &[],
    );
    assert_eq!(
        state.jump_targets.get(&0x1000).map(Vec::as_slice),
        Some(&cases4[..])
    );
    assert_eq!(
        state.jump_targets.get(&0x1013).map(Vec::as_slice),
        Some(&cases4[..]),
        "backward alias at end of forward table must keep all 4 entries"
    );

    // 3. Centered table (`jmp [eax*4 + 0x1108]`, entries at 0x1100..0x1110, no preceding table).
    let mut chunks_mid: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0xff, 0x24, 0x85, 0x08, 0x11, 0, 0]),
        (0x1100, &table4),
    ];
    for c in cases4 {
        chunks_mid.push((c, case_body));
    }
    let (state, _) = discover(module(0x1000..0x3000, &chunks_mid), &[0x1000], &[]);
    assert_eq!(
        state.jump_targets.get(&0x1000).map(Vec::as_slice),
        Some(&cases4[..]),
        "centered table with no preceding table must keep both backward and forward entries"
    );
}

/// 64-bit back-to-back unbounded relative jump tables (`scan_rel_jump_table`): T1 stops at T2
/// in either discovery order.
#[test]
fn x64_adjacent_unbounded_rel_tables_do_not_bleed() {
    let cases1: [u32; 3] = [0x1040, 0x1048, 0x1050];
    let cases2: [u32; 3] = [0x1060, 0x1068, 0x1070];
    let mut tables = Vec::new();
    for t in cases1 {
        tables.extend(t.wrapping_sub(0x1100).to_le_bytes());
    }
    for t in cases2 {
        tables.extend(t.wrapping_sub(0x110c).to_le_bytes());
    }
    // 0x1000: lea rax, [rip -> 0x1100]; movsxd rdx, [rax+rcx*4]; add rdx, rax; jmp rdx
    let disp1: &[u8] = &[
        0x48, 0x8d, 0x05, 0xf9, 0x00, 0x00, 0x00, // 0x1007 + 0xf9 = 0x1100
        0x48, 0x63, 0x14, 0x88, 0x48, 0x01, 0xc2, 0xff, 0xe2, // jmp rdx at 0x100e
    ];
    // 0x1020: lea rax, [rip -> 0x110c]; movsxd rdx, [rax+rcx*4]; add rdx, rax; jmp rdx
    let disp2: &[u8] = &[
        0x48, 0x8d, 0x05, 0xe5, 0x00, 0x00, 0x00, // 0x1027 + 0xe5 = 0x110c
        0x48, 0x63, 0x14, 0x88, 0x48, 0x01, 0xc2, 0xff, 0xe2, // jmp rdx at 0x102e
    ];

    for entries in [[0x1000, 0x1020], [0x1020, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> =
            vec![(0x1000, disp1), (0x1020, disp2), (0x1100, &tables)];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, &[0xff, 0xc0, 0xc3]));
        }
        // Without trimming, T1 (base 0x1100) reading T2's offsets (base 0x110c) would
        // compute 0x1054, 0x105c, 0x1064; place valid code there so T1 actually bleeds
        // into T2 during raw scanning and must be trimmed at 0x110c.
        for bogus in [0x1054u32, 0x105c, 0x1064] {
            chunks.push((bogus, &[0x90, 0xc3]));
        }
        let mut state = module(0x1000..0x3000, &chunks);
        let crate::Module::Windows(m) = &mut state.module else {
            unreachable!()
        };
        m.bits = 64;
        let (state, _) = discover(state, &entries, &[]);
        assert_eq!(
            state.jump_targets.get(&0x100e).map(Vec::as_slice),
            Some(&cases1[..]),
            "x64 order {entries:x?}: T1 must not bleed into T2"
        );
        assert_eq!(
            state.jump_targets.get(&0x102e).map(Vec::as_slice),
            Some(&cases2[..]),
            "x64 order {entries:x?}: T2 targets"
        );
        assert!(
            state.incomplete_jumps.contains(&0x100e),
            "x64 order {entries:x?}: unbounded trimmed T1 must be marked incomplete"
        );
    }
}

/// H181 (overlapping interior table): `jmp [eax*4 + T]` (8 cases) beside `jmp [ecx*4 + T + 8]`.
/// When bounded, `T` keeps all 8 cases and stays complete; when unbounded, suspected trimming at
/// `T + 8` MUST mark the jump incomplete (never silently dropping cases 2..8 under a complete
/// list) while still discovering all 8 case blocks, in both orders of discovery.
#[test]
fn h181_overlapping_interior_table_both_orders() {
    let cases8: [u32; 8] = [
        0x1040, 0x1048, 0x1050, 0x1058, 0x1060, 0x1068, 0x1070, 0x1078,
    ];
    let mut table8 = Vec::new();
    for t in cases8 {
        table8.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];
    let disp_inner: &[u8] = &[0xff, 0x24, 0x8d, 0x08, 0x11, 0, 0]; // jmp [ecx*4 + 0x1108]

    // 1. Unbounded outer jump at 0x1000 beside interior jump at 0x1020.
    let disp_outer_unb: &[u8] = &[0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    for entries in [[0x1000, 0x1020], [0x1020, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, disp_outer_unb),
            (0x1020, disp_inner),
            (0x1100, &table8),
        ];
        for c in cases8 {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        for c in cases8 {
            assert!(
                state.blocks.contains_key(&c),
                "H181a unbounded order {entries:x?}: case {c:#x} must be discovered"
            );
        }
        assert!(
            state.incomplete_jumps.contains(&0x1000),
            "H181a unbounded order {entries:x?}: trimmed outer switch must be marked incomplete"
        );
        assert!(
            state.incomplete_jumps.contains(&0x1020),
            "H181a unbounded order {entries:x?}: trimmed interior switch must be marked incomplete"
        );
    }

    // 2. Bounded outer jump (`and eax, 7; jmp [eax*4 + 0x1100]`) beside interior jump at 0x1020.
    let disp_outer_bnd: &[u8] = &[0x83, 0xe0, 0x07, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    for entries in [[0x1000, 0x1020], [0x1020, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, disp_outer_bnd),
            (0x1020, disp_inner),
            (0x1100, &table8),
        ];
        for c in cases8 {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        assert_eq!(
            state.jump_targets.get(&0x1003).map(Vec::as_slice),
            Some(&cases8[..]),
            "H181a bounded order {entries:x?}: proven bound must keep all 8 cases"
        );
        assert!(
            !state.incomplete_jumps.contains(&0x1003),
            "H181a bounded order {entries:x?}: proven bound must remain complete"
        );
    }
}

/// H181 (biased base `T2 - 4` right behind `T1`): when a 1-based table `T2 - 4` starts at `T1`'s
/// last slot, a bounded `T1` keeps all of its cases complete, while an unbounded `T1` trimmed at
/// `T2 - 4` MUST be marked incomplete (so the last case dispatches safely) in both orders.
#[test]
fn h181_biased_base_behind_table_both_orders() {
    let cases1: [u32; 4] = [0x1040, 0x1048, 0x1050, 0x1058];
    let cases2: [u32; 3] = [0x1060, 0x1068, 0x1070];
    let mut tables = Vec::new();
    for t in cases1.into_iter().chain(cases2) {
        tables.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];
    // T1 = 0x1100..0x1110, T2 = 0x1110..0x111c; biased base T2 - 4 = 0x110c (T1's last slot).
    let disp_biased: &[u8] = &[0xff, 0x24, 0x8d, 0x0c, 0x11, 0, 0];

    // 1. Unbounded T1.
    let disp1_unb: &[u8] = &[0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    for entries in [[0x1000, 0x1020], [0x1020, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, disp1_unb),
            (0x1020, disp_biased),
            (0x1100, &tables),
        ];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        assert!(
            state.blocks.contains_key(&cases1[3]),
            "H181b unbounded order {entries:x?}: T1's last case must be discovered"
        );
        assert!(
            state.incomplete_jumps.contains(&0x1000),
            "H181b unbounded order {entries:x?}: trimmed T1 must be marked incomplete"
        );
    }

    // 2. Bounded T1 (`and eax, 3; jmp [eax*4 + 0x1100]`).
    let disp1_bnd: &[u8] = &[0x83, 0xe0, 0x03, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    for entries in [[0x1000, 0x1020], [0x1020, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, disp1_bnd),
            (0x1020, disp_biased),
            (0x1100, &tables),
        ];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        assert_eq!(
            state.jump_targets.get(&0x1003).map(Vec::as_slice),
            Some(&cases1[..]),
            "H181b bounded order {entries:x?}: bounded T1 must keep all 4 cases"
        );
        assert!(
            !state.incomplete_jumps.contains(&0x1003),
            "H181b bounded order {entries:x?}: bounded T1 must remain complete"
        );
    }
}

/// H182 (negative index behind adjacent table): `sub ecx, 4; jmp [ecx*4 + T2]` with `T1` right
/// before `T2` and valid forward cases at `T2`. All real targets in `T1` stay discovered, and
/// `T2`'s jump is marked incomplete whenever its backward slots were trimmed against `T1`, in
/// both orders of discovery.
#[test]
fn h182_negative_index_after_adjacent_table_both_orders() {
    let cases1: [u32; 4] = [0x1040, 0x1048, 0x1050, 0x1058];
    let cases2: [u32; 4] = [0x1060, 0x1068, 0x1070, 0x1078];
    let mut tables = Vec::new();
    for t in cases1.into_iter().chain(cases2) {
        tables.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];
    // 0x1000: and eax, 3; jmp [eax*4 + 0x1100]  (T1 = 0x1100..0x1110)
    let disp1: &[u8] = &[0x83, 0xe0, 0x03, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0];
    // 0x1020: sub ecx, 4; jmp [ecx*4 + 0x1110]  (T2 = 0x1110..0x1120; negative index reads T1)
    let disp2: &[u8] = &[0x83, 0xe9, 0x04, 0xff, 0x24, 0x8d, 0x10, 0x11, 0, 0];

    for entries in [[0x1000, 0x1020], [0x1020, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> =
            vec![(0x1000, disp1), (0x1020, disp2), (0x1100, &tables)];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        for c in cases1.into_iter().chain(cases2) {
            assert!(
                state.blocks.contains_key(&c),
                "H182 order {entries:x?}: case {c:#x} must be discovered"
            );
        }
        assert!(
            !state.incomplete_jumps.contains(&0x1003),
            "H182 order {entries:x?}: bounded T1 stays complete"
        );
        assert!(
            state.incomplete_jumps.contains(&0x1023),
            "H182 order {entries:x?}: trimmed negative-index jump at T2 must be marked incomplete"
        );
    }
}

/// H183 + H193 (leading non-code slot `{0, C1..C4}` with verified cross-block bound):
/// `T1 = {0, C1..C4}` must NEVER be emptied by trimming against its own first valid slot `T1+4`
/// (H183), and after cross-block bound resolution runs before trimming, `T1` stops an adjacent
/// unbounded `T2` from bleeding backward into `C1..C4` (H193), in both orders of discovery.
#[test]
fn h183_h193_leading_non_code_slot_table_both_orders() {
    let cases1: [u32; 4] = [0x1050, 0x1058, 0x1060, 0x1068];
    let cases2: [u32; 2] = [0x1070, 0x1078];
    let mut tables = Vec::new();
    tables.extend(0u32.to_le_bytes()); // slot 0: non-code hole at 0x1100
    for t in cases1.into_iter().chain(cases2) {
        tables.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];
    // 0x1000: cmp eax, 4; ja 0x1040 -> fallthrough 0x1005: jmp [eax*4 + 0x1100] (cross-block bound 5)
    let disp1: &[u8] = &[
        0x83, 0xf8, 0x04, 0x77, 0x3b, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0,
    ];
    // 0x1030: unbounded jmp [ecx*4 + 0x1114] immediately behind T1 (0x1100..0x1114)
    let disp2: &[u8] = &[0xff, 0x24, 0x8d, 0x14, 0x11, 0, 0];

    for entries in [[0x1000, 0x1030], [0x1030, 0x1000]] {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, disp1),
            (0x1030, disp2),
            (0x1040, &[0xc3]),
            (0x1100, &tables),
        ];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        assert_eq!(
            state.jump_targets.get(&0x1005).map(Vec::as_slice),
            Some(&cases1[..]),
            "H183 order {entries:x?}: leading-hole table with verified bound must keep C1..C4"
        );
        assert!(
            !state.incomplete_jumps.contains(&0x1005),
            "H183 order {entries:x?}: verified cross-block bound must stay complete"
        );
        assert_eq!(
            state.jump_targets.get(&0x1030).map(Vec::as_slice),
            Some(&cases2[..]),
            "H193 order {entries:x?}: T2 must not bleed backward into T1's C1..C4"
        );
        assert!(
            state.incomplete_jumps.contains(&0x1030),
            "H193 order {entries:x?}: trimmed unbounded T2 must be marked incomplete"
        );
    }
}

/// H192: when a bounded jump and an unbounded jump share `T1` immediately before `T2`, the
/// bounded jump stays complete with its exact targets and the unbounded jump is trimmed and
/// marked incomplete, identically in every discovery order.
#[test]
fn h192_shared_table_bounded_and_unbounded_order_independent() {
    let cases1: [u32; 3] = [0x1050, 0x1058, 0x1060];
    let cases2: [u32; 3] = [0x1070, 0x1078, 0x1080];
    let mut tables = Vec::new();
    for t in cases1.into_iter().chain(cases2) {
        tables.extend(t.to_le_bytes());
    }
    let case_body: &[u8] = &[0x40, 0xc3];
    // 0x1000: cmp eax, 2; ja 0x1040 -> 0x1005: jmp [eax*4 + 0x1100] (bounded 3)
    let disp1_bnd: &[u8] = &[
        0x83, 0xf8, 0x02, 0x77, 0x3b, 0xff, 0x24, 0x85, 0x00, 0x11, 0, 0,
    ];
    // 0x1018: jmp [ecx*4 + 0x1100] (unbounded on same T1)
    let disp1_unb: &[u8] = &[0xff, 0x24, 0x8d, 0x00, 0x11, 0, 0];
    // 0x1028: jmp [edx*4 + 0x110c] (T2)
    let disp2: &[u8] = &[0xff, 0x24, 0x95, 0x0c, 0x11, 0, 0];

    for entries in [
        [0x1000, 0x1018, 0x1028],
        [0x1018, 0x1000, 0x1028],
        [0x1028, 0x1018, 0x1000],
    ] {
        let mut chunks: Vec<(u32, &[u8])> = vec![
            (0x1000, disp1_bnd),
            (0x1018, disp1_unb),
            (0x1028, disp2),
            (0x1040, &[0xc3]),
            (0x1100, &tables),
        ];
        for c in cases1.into_iter().chain(cases2) {
            chunks.push((c, case_body));
        }
        let (state, _) = discover(module(0x1000..0x3000, &chunks), &entries, &[]);
        assert_eq!(
            state.jump_targets.get(&0x1005).map(Vec::as_slice),
            Some(&cases1[..]),
            "H192 order {entries:x?}: bounded jump keeps exact T1"
        );
        assert!(
            !state.incomplete_jumps.contains(&0x1005),
            "H192 order {entries:x?}: bounded jump stays complete"
        );
        assert_eq!(
            state.jump_targets.get(&0x1018).map(Vec::as_slice),
            Some(&cases1[..]),
            "H192 order {entries:x?}: unbounded jump on T1 stops at T2"
        );
        assert!(
            state.incomplete_jumps.contains(&0x1018),
            "H192 order {entries:x?}: unbounded jump on T1 is marked incomplete"
        );
    }
}

/// Trailing non-code slots read under a known length that extend into a writable section must
/// disqualify the table from being treated as a complete read-only jump table (`jump_table.rs`).
#[test]
fn writable_trailing_non_code_slots_rejected_as_incomplete() {
    let cases2: [u32; 2] = [0x1040, 0x1048];
    let mut table4 = Vec::new();
    for t in cases2 {
        table4.extend(t.to_le_bytes());
    }
    table4.extend(0u32.to_le_bytes());
    table4.extend(0u32.to_le_bytes());

    // 0x1000: and eax, 3; jmp [eax*4 + 0x1ff8] -> slots 0..2 in RO 0x1ff8..0x2000,
    // slots 2..4 (non-code 0s) in writable 0x2000..0x2008.
    let disp: &[u8] = &[0x83, 0xe0, 0x03, 0xff, 0x24, 0x85, 0xf8, 0x1f, 0, 0];
    let mut state = module(
        0x1000..0x2000,
        &[
            (0x1000, disp),
            (0x1040, &[0x40, 0xc3]),
            (0x1048, &[0x40, 0xc3]),
        ],
    );
    state.mem.reserve("data".into(), 0x2000, 0x1000);
    state.mem.write_bytes(0x1ff8, &table4);
    let crate::Module::Windows(m) = &mut state.module else {
        unreachable!()
    };
    m.writable.push(0x2000..0x3000);
    let (state, _) = discover(state, &[0x1000], &[]);
    assert!(
        !state.jump_targets.contains_key(&0x1003),
        "table whose trailing non-code slots lie in writable memory must not count as complete"
    );
}
