//! The jump-table scan and switch cases that start with a zero byte (jump_table.rs is_case;
//! deusex-web issue 2979). 00 /r is `add r/m8, r8` (Intel SDM vol. 2A, ADD), so a case can
//! start with one; the scan took the zero for padding, ended an unbounded table there and
//! left the cases after it to the interpreter. Each test lays a switch out by its encodings
//! and compares the blocks discovery finds (start -> the addresses of its instructions).

//! And tables a call reads: their words are functions, a switch's are not.

use super::tests_tables::{Layout, discover, gather, layout, module};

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
/// or in the block before, which doesn't (the scan then reads until a word is not code):
///   1000: 83 f8 03               cmp eax, 3
///   1003: 77 2b                  ja 0x1030                (0x1005 + 0x2b)
///   1005: ff 24 85 40 10 00 00   jmp [eax*4 + 0x1040]
/// Returns the blocks and the cases the dispatch was found to reach.
fn switch(known_length: bool, case1: &[u8]) -> (Layout, Vec<u32>) {
    let dispatch: &[u8] = if known_length {
        &[0x83, 0xe0, 0x03, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0]
    } else {
        &[
            0x83, 0xf8, 0x03, 0x77, 0x2b, 0xff, 0x24, 0x85, 0x40, 0x10, 0, 0,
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
