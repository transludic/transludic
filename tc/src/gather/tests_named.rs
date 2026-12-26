//! Which addresses a 32-bit Windows program has written down, and what they open: the middle of a
//! block, the cases of a switch (taken.rs; deusex-web issue 3445). The code is laid out by its x86
//! encodings; every word a test means is in it, and no other function's.

use std::ops::Range;

use super::{EntryPoint, Gather, IP, Traverse, words_in};
use crate::{Module, State, WindowsModule};

const NOPS: [u8; 3] = [0x90; 3];

/// Code at 0x401000 and data at 0x404000, 0x1000 bytes each, holding `pieces`.
fn program(pieces: &[(u32, &[u8])]) -> State {
    program_in(0x40_1000..0x40_2000, 0x40_4000..0x40_5000, pieces)
}

fn program_in(code: Range<u32>, data: Range<u32>, pieces: &[(u32, &[u8])]) -> State {
    let mut state = State::default();
    let size = |r: &Range<u32>| r.end - r.start;
    state.mem.reserve(".text".into(), code.start, size(&code));
    state.mem.reserve(".data".into(), data.start, size(&data));
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        entry_point: code.start,
        code_memory: code,
        initialized_data: vec![data],
        ..Default::default()
    });
    for (at, bytes) in pieces {
        state.mem.write_bytes(*at, bytes);
    }
    state
}

/// The kinds of module, without relocations or with them, and how many bytes further on something is.
fn kinds() -> impl Iterator<Item = (bool, u32)> {
    [false, true]
        .into_iter()
        .flat_map(|k| (0..4).map(move |n| (k, n)))
}

/// If `relocated`, every word that holds an address of the program is a relocated one.
fn relocate(state: &mut State, relocated: bool) {
    let words = |a, b| words_in(&state.mem.bytes, a..b).collect();
    let (code, data) = (words(0x40_1000, 0x40_2000), words(0x40_4000, 0x40_5000));
    if let (true, Module::Windows(m)) = (relocated, &mut state.module) {
        (m.reloc_code, m.reloc_data) = (code, data);
        // None may name anything here.
        m.reloc_data.push((0x40_4ff0, 0x40_4000));
    }
}

/// Of `watched`, the starts of blocks, and those whose address is taken.
fn found(state: &State, entries: &[u32], watched: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (blocks, taken, _) = found_and_logged(state, entries, watched);
    (blocks, taken)
}

type Found = (Vec<u32>, Vec<u32>, Vec<(u32, u32)>);

/// `found`, and the words in decoded code that the log names, with what they point at.
fn found_and_logged(state: &State, entries: &[u32], watched: &[u32]) -> Found {
    let entries = entries.iter().map(|&a| EntryPoint::Single(IP::Flat(a)));
    let g = Gather {
        entry_points: entries.collect(),
        ..Default::default()
    };
    let mut t = Traverse::new(state, &g);
    t.discover();
    let taken = t.taken();
    let of = |known: &dyn Fn(&u32) -> bool| watched.iter().copied().filter(|a| known(a)).collect();
    (
        of(&|a| t.blocks.contains_key(a)),
        of(&|a| taken.contains(a)),
        t.words_in_code(&taken),
    )
}

/// 401000: mov eax, 1
/// 401005: inc eax
/// 401006: inc eax
/// 401007: ret
const BLOCK: [u8; 8] = [0xb8, 0x01, 0x00, 0x00, 0x00, 0x40, 0x40, 0xc3];
const IN_BLOCK: [u32; 7] = [
    0x40_1001, 0x40_1002, 0x40_1003, 0x40_1004, 0x40_1005, 0x40_1006, 0x40_1007,
];

/// 401020: mov ecx, `v`; ret
fn load(v: u32) -> Vec<u8> {
    [&[0xb9], &v.to_le_bytes()[..], &[0xc3]].concat()
}

/// Wherever the word is, relocated or aligned: others would split loops where numbers and letters
/// read as addresses (taken.rs). A whole operand does at any alignment.
#[test]
fn an_address_in_a_block_splits_it_there() {
    let places = [
        ("in data", 0x40_4004u32),
        ("between code", 0x40_1804),
        ("at the end of the data", 0x40_4ffc - 3),
        ("at the end of the code", 0x40_1ffc - 3),
    ];
    let split = vec![0x40_1005];
    for (relocated, n) in kinds() {
        let entries = [0x40_1000, 0x40_1020 + n];
        let what = |place: &str| format!("{place} + {n}, relocated: {relocated}");
        for (place, at) in places {
            let word = 0x40_1005u32.to_le_bytes();
            let other = load(7);
            let mut p = program(&[(0x40_1000, &BLOCK), (entries[1], &other), (at + n, &word)]);
            relocate(&mut p, relocated);
            let found = found(&p, &entries, &IN_BLOCK);
            let is = match relocated || (at + n) % 4 == 0 {
                true => split.clone(),
                false => vec![],
            };
            assert_eq!(found, (is.clone(), is), "{}", what(place));
        }
        // A whole operand.
        let mut p = program(&[(0x40_1000, &BLOCK), (entries[1], &load(0x40_1005))]);
        relocate(&mut p, relocated);
        let found = found(&p, &entries, &IN_BLOCK);
        assert_eq!(
            found,
            (split.clone(), split.clone()),
            "{}",
            what("an operand")
        );
    }
}

/// The address of a block that is one without the word counts at any alignment:
///   401020: jmp 0x401005
#[test]
fn an_address_that_starts_a_block_is_taken_wherever_it_is() {
    for (relocated, n) in kinds() {
        for (word, taken) in [(0x40_1005u32, vec![0x40_1005]), (0x40_1003, vec![])] {
            let jump = [0xeb, (0x05 - 0x22 - n as i32) as u8];
            let mut p = program(&[
                (0x40_1000, &BLOCK),
                (0x40_1020 + n, &jump),
                (0x40_4004 + n, &word.to_le_bytes()),
            ]);
            relocate(&mut p, relocated);
            let found = found(&p, &[0x40_1000, 0x40_1020 + n], &IN_BLOCK);
            assert_eq!(
                found,
                (vec![0x40_1005], taken),
                "{n}, relocated: {relocated}"
            );
        }
    }
}

/// Resources hold offsets, pictures and text: nothing in them is an address, but the same word just
/// outside is one. It would split a block, open one that is there (the jump's target), or open the
/// cases of a table.
#[test]
fn a_word_in_the_resources_names_nothing() {
    let jump = [0xeb, (0x05i8 - 0x22) as u8];
    let switch = [0x83, 0xe0, 0x01, 0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00];
    let cases = [0x40_1050u32, 0x40_1060];
    let watched = [0x40_1005, 0x40_1006, 0x40_1050, 0x40_1060];
    let named = [0x40_1006u32, 0x40_1005, 0x40_1100]
        .map(u32::to_le_bytes)
        .concat();
    for (at, counts) in [
        (0x40_41f4, true),
        (0x40_4200, false),
        (0x40_42f4, false),
        (0x40_4300, true),
    ] {
        let mut p = program(&[
            (0x40_1000, &BLOCK),
            (0x40_1020, &jump),
            (0x40_1040, &switch),
            (cases[0], &[0xc3]),
            (cases[1], &[0xc3]),
            (0x40_1100, &cases.map(u32::to_le_bytes).concat()),
            (at, &named),
        ]);
        let Module::Windows(m) = &mut p.module else {
            unreachable!()
        };
        m.resources = Some(0x40_4200..0x40_4300);
        let (blocks, taken) = found(&p, &[0x40_1000, 0x40_1020, 0x40_1040], &watched);
        let all = watched.to_vec();
        let is = match counts {
            true => (all.clone(), all),
            false => (vec![0x40_1005, 0x40_1050, 0x40_1060], vec![]),
        };
        assert_eq!((blocks, taken), is, "{at:x}");
    }
}

/// The end of a type's name reads as an address ("a@@" and its zero as 0x404061), and names
/// nothing: neither where a block starts (the jump's target) nor in the middle of one (0x406161, the
/// end of "aa@"). The rule is the name's alone: something else that ends so is an address, and so is
/// one right behind the name, or behind a text of eight characters, which has no zero.
///   40405c: mov eax, 1
///   404061: inc eax
///   404062: inc eax
///   404063: ret
///   404080: jmp 0x404061
///   40615c: the same block
#[test]
fn a_type_s_name_names_nothing() {
    let (block, code, data) = (0x40_4061u32, 0x40_4000..0x40_7000, 0x40_8000..0x40_9000);
    let other = 0x40_6161u32;
    let run = |at: u32, bytes: &[u8], relocated: Option<u32>, data: Range<u32>| {
        let pieces: [(u32, &[u8]); 4] = [
            (block - 5, &BLOCK),
            (0x40_4080, &[0xeb, 0xdf]),
            (other - 5, &BLOCK),
            (at, bytes),
        ];
        let mut p = program_in(code.clone(), 0x40_8000..0x40_9000, &pieces);
        let Module::Windows(m) = &mut p.module else {
            unreachable!()
        };
        m.reloc_code.extend(relocated.map(|at| (at, block)));
        m.initialized_data = vec![data];
        let watched = [block, block + 1, other, other + 1];
        found(&p, &[block - 5, 0x40_4080, other - 5], &watched).1
    };
    let join = |text: &[u8], v: u32| [text, &v.to_le_bytes()].concat();
    let text = |s: &str| [s.as_bytes(), &[0]].concat();
    for at in 0x40_8100..0x40_8104u32 {
        let is = |bytes: &[u8], v: Vec<u32>| {
            assert_eq!(run(at, bytes, None, data.clone()), v, "{at:x}: {bytes:x?}");
        };
        for kind in ["V", "U", "T", "W"] {
            is(&text(&format!(".?A{kind}a@@")), vec![]);
            is(&text(&format!(".?A{kind}?$list@Hb@std@@a@@")), vec![]);
        }
        // No name: another kind or start, a byte that isn't text, one "@" (0x406161 is in the
        // middle of a block, which only an aligned word splits).
        for no in [".?AXa@@", ".?BVa@@", "?AVa@@", ".?AV a@@", ".?AV\x7fa@@"] {
            is(&text(no), vec![block]);
        }
        let aligned = |word: u32, v: u32| if word % 4 == 0 { vec![v] } else { vec![] };
        is(&text(".?AVaa@"), aligned(at + 4, other));
        // Behind the zero, and in the next aligned word, which is a pointer's usual place.
        for name in [".?AVa@@", ".?AVab@@", ".?AVabc@@", ".?AVabcd@@"] {
            let mut name = text(name);
            is(&join(&name, block), vec![block]);
            is(
                &join(&name, block + 1),
                aligned(at + name.len() as u32, block + 1),
            );
            while (at as usize + name.len()) % 4 != 0 {
                name.push(0);
            }
            is(&join(&name, block + 1), vec![block + 1]);
        }
        // Behind eight characters without a zero.
        for field in [b"TESTNAME", b"??AVab@@"] {
            is(&join(field, block), vec![block]);
            is(&join(field, block + 1), aligned(at + 8, block + 1));
        }
        // A relocated word is an address wherever it is.
        let name = text(".?AVa@@");
        assert_eq!(run(at, &name, Some(at + 4), data.clone()), [block]);
        // The name must be in the initialized data, and all of it.
        for part in [data.start..at + 7, at + 1..data.end, 0x40_9000..0x40_a000] {
            assert_eq!(run(at, &name, None, part), [block]);
        }
    }
}

/// No instruction starts there, so no block does, and nothing leads to the bytes.
#[test]
fn an_address_inside_an_instruction_opens_nothing() {
    for (relocated, n) in kinds() {
        for v in 0x40_1001..=0x40_1004u32 {
            let mut p = program(&[
                (0x40_1000, &BLOCK),
                (0x40_1020 + n, &load(v)),
                (0x40_4004 + n, &v.to_le_bytes()),
            ]);
            relocate(&mut p, relocated);
            let is = found(&p, &[0x40_1000, 0x40_1020 + n], &IN_BLOCK);
            assert_eq!(is, (vec![], vec![]), "{v:x}, {n}, relocated: {relocated}");
        }
    }
}

/// The relocations name each word that holds an address: another that looks like one is a number,
/// at any alignment.
#[test]
fn with_relocations_only_a_relocated_word_names_an_address() {
    for n in 0..4 {
        let mut p = program(&[
            (0x40_1000, &BLOCK),
            (0x40_1020 + n, &load(0x40_1005)),
            (0x40_4004 + n, &0x40_1005u32.to_le_bytes()),
            (0x40_4010 + n, &0x40_1006u32.to_le_bytes()),
        ]);
        // A module may have relocations of which none names code.
        for (code, data, is) in [
            (vec![(0x40_4010 + n, 0x40_1006)], vec![], vec![0x40_1006]),
            (vec![], vec![(0x40_4020, 0x40_4000)], vec![]),
        ] {
            let Module::Windows(m) = &mut p.module else {
                unreachable!()
            };
            (m.reloc_code, m.reloc_data) = (code, data);
            let found = found(&p, &[0x40_1000, 0x40_1020 + n], &IN_BLOCK);
            assert_eq!(found, (is.clone(), is), "{n}");
        }
    }
}

/// A table of pointers that was taken for code. Its relocated words count. Without relocations their
/// bytes are those of instructions, and don't (the known limit in taken.rs); aligned, the log has them.
///   401010: 30 10                xor [eax], dl     (the table: 0x401030)
///   401012: 40                   inc eax
///   401013: 00 90 90 90 90 90    add [eax - 0x6f6f6f70], dl
///   401019: c3                   ret
///   40102b: b8 01 00 00 00       mov eax, 1
///   401030: 40                   inc eax
///   401031: c3                   ret
#[test]
fn a_table_of_pointers_taken_for_code_counts_where_it_is_relocated() {
    let table = [0x30, 0x10, 0x40, 0x00, 0x90, 0x90, 0x90, 0x90, 0x90, 0xc3];
    let block = [0xb8, 0x01, 0x00, 0x00, 0x00, 0x40, 0xc3];
    for (relocated, at) in kinds().map(|(k, n)| (k, 0x40_1010 + n)) {
        let is = if relocated { vec![0x40_1030] } else { vec![] };
        let aligned = !relocated && at == 0x40_1010;
        let logged = if aligned {
            vec![(at, 0x40_1030)]
        } else {
            vec![]
        };
        let mut p = program(&[(0x40_1000, &[0xc3]), (at, &table), (0x40_102b, &block)]);
        relocate(&mut p, relocated);
        let found = found_and_logged(&p, &[0x40_1000, at, 0x40_102b], &[0x40_1030]);
        assert_eq!(
            found,
            (is.clone(), is, logged),
            "{at:x}, relocated: {relocated}"
        );
    }
}

/// The two cases of a switch that stays in its table, whose second entry is never read:
///   401000: 83 e0 02                and eax, 2
///   401003: ff 24 85 0c 10 40 00    jmp [eax*4 + 0x40100c]
///   40100c: 0x401020, `second`, 0x401030
///   401018: 0x401040, which only a jump out of this table reads
///   401020: ret
///   401030: ret
/// at 0x401040, `other`, a function that may use the table; and in data, `word`. The same in both
/// kinds of module, and wherever the three are: up to two bytes further for the switch, three for
/// the others.
fn switch(second: u32, other: &[u8], word: u32) -> Vec<u32> {
    let jump = [
        0x90, 0x90, 0x83, 0xe0, 0x02, 0xff, 0x24, 0x85, 0x0c, 0x10, 0x40, 0x00,
    ];
    let cases = [0x40_1020, 0x40_1030];
    let mut all = Vec::new();
    for (relocated, n) in kinds() {
        let table = [0x40_1020, second, 0x40_1030, 0x40_1040 + n].map(u32::to_le_bytes);
        let mut p = program(&[
            (0x40_1000, &jump[2 - n.min(2) as usize..]),
            (0x40_100c, &table.concat()),
            (0x40_1020, &[0xc3]),
            (0x40_1030, &[0xc3]),
            (0x40_1040 + n, other),
            (0x40_4004 + n, &word.to_le_bytes()),
        ]);
        relocate(&mut p, relocated);
        let (blocks, taken) = found(&p, &[0x40_1000, 0x40_1040 + n], &cases);
        assert_eq!(blocks, cases);
        all.push((taken, relocated, n));
    }
    let first = all[0].0.clone();
    assert!(all.iter().all(|(taken, ..)| *taken == first), "{all:x?}");
    first
}

/// 401040: mov eax, [`at`]; ret
fn read(at: u32) -> Vec<u8> {
    [&[0xa1], &at.to_le_bytes()[..], &[0xc3]].concat()
}

const NONE: [u32; 0] = [];

#[test]
fn a_switch_s_table_that_other_code_names_opens_its_cases() {
    let both = [0x40_1020, 0x40_1030];
    assert_eq!(switch(0x40_1030, &[0xc3], 0), NONE);
    // Behind an entry that is no address, too, the words are the table's.
    assert_eq!(switch(0, &[0xc3], 0), NONE);
    // The table, and an address inside it.
    for at in [0x40_100c, 0x40_1010, 0x40_1015] {
        assert_eq!(switch(0x40_1030, &read(at), 0), both, "an operand, {at:x}");
        assert_eq!(
            switch(0x40_1030, &load(at), 0),
            both,
            "an immediate, {at:x}"
        );
        assert_eq!(
            switch(0x40_1030, &[0xc3], at),
            both,
            "a word in data, {at:x}"
        );
    }
    // What is before and after it.
    for at in [0x40_100b, 0x40_1018] {
        assert_eq!(switch(0x40_1030, &read(at), 0), NONE, "an operand, {at:x}");
        assert_eq!(
            switch(0x40_1030, &[0xc3], at),
            NONE,
            "a word in data, {at:x}"
        );
    }
}

/// The same where the table is in a data section:
///   401003: ff 24 85 00 41 40 00    jmp [eax*4 + 0x404100]
#[test]
fn a_switch_s_table_in_data_is_the_switch_s_own() {
    let jump = [0x83, 0xe0, 0x01, 0xff, 0x24, 0x85, 0x00, 0x41, 0x40, 0x00];
    let cases = [0x40_1020u32, 0x40_1030];
    for (relocated, n) in kinds() {
        for (word, is) in [(0u32, vec![]), (0x40_4104, cases.to_vec())] {
            let mut p = program(&[
                (0x40_1000, &[&NOPS[..n as usize], &jump].concat()),
                (0x40_1020, &[0xc3]),
                (0x40_1030, &[0xc3]),
                (0x40_4004 + n, &word.to_le_bytes()),
                (0x40_4100, &cases.map(u32::to_le_bytes).concat()),
            ]);
            relocate(&mut p, relocated);
            let found = found(&p, &[0x40_1000], &cases);
            assert_eq!(found, (cases.to_vec(), is), "{n}, relocated: {relocated}");
        }
    }
}

/// The jump's own operand is no other use of the table, wherever the jump is, whether the word is
/// relocated or not and the index known or not:
///   and eax, 1              (or shr eax, 1)
///   jmp [eax*4 + 0x401100]
#[test]
fn a_switch_s_own_jump_opens_none_of_its_cases() {
    let cases = [0x40_1020u32, 0x40_1030];
    let index: [&[u8]; 2] = [&[0x83, 0xe0, 0x01], &[0xd1, 0xe8]];
    for ((relocated, nops), index) in kinds().flat_map(|k| index.map(|i| (k, i))) {
        let jump = [0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00];
        let code = [&NOPS[..nops as usize], index, &jump].concat();
        let mut p = program(&[
            (0x40_1000, &code),
            (0x40_1020, &[0xc3]),
            (0x40_1030, &[0xc3]),
            (0x40_1100, &cases.map(u32::to_le_bytes).concat()),
        ]);
        relocate(&mut p, relocated);
        let found = found(&p, &[0x40_1000], &cases);
        assert_eq!(
            found,
            (cases.to_vec(), vec![]),
            "{nops}, {index:x?}, relocated: {relocated}"
        );
    }
}

/// Another switch's jump, whose table lies in this one's, behind a word that is no address (so a
/// jump whose index isn't known can't be thought to read the whole):
///   401040: 83 e0 01                and eax, 1    (or not)
///   401043: ff 24 85 14 10 40 00    jmp [eax*4 + 0x401014]
#[test]
fn another_switch_in_the_table_opens_its_cases_only_if_incomplete() {
    let jump = [0xff, 0x24, 0x85, 0x14, 0x10, 0x40, 0x00];
    let complete = [&[0x83, 0xe0, 0x01], &jump[..]].concat();
    assert_eq!(switch(0, &complete, 0), NONE);
    assert_eq!(switch(0, &jump, 0), [0x40_1020, 0x40_1030]);
}

/// The same with other code that names the table of the first: its cases behind the start of the other's
/// table are opened too, whether the word in between is an address or not.
///   401040: a1 0c 10 40 00          mov eax, [0x40100c]
///   401045: 83 e0 01                and eax, 1
///   401048: ff 24 85 14 10 40 00    jmp [eax*4 + 0x401014]
#[test]
fn a_table_that_other_code_names_opens_its_cases_behind_another_table() {
    let jump = [0x83, 0xe0, 0x01, 0xff, 0x24, 0x85, 0x14, 0x10, 0x40, 0x00];
    let other = [&[0xa1, 0x0c, 0x10, 0x40, 0x00], &jump[..]].concat();
    for second in [0, 0x40_1020] {
        assert_eq!(
            switch(second, &other, 0),
            [0x40_1020, 0x40_1030],
            "{second:x}"
        );
    }
}

/// Five switches, each of two cases, and a table of each: four without a gap between them, the last
/// behind four bytes that are no address.
///   401200, 401208, 401210, 401218, 401224
/// `index` is what the second one does to its index. Which switches' cases are open: the same in both
/// kinds of module, and wherever the jumps' operands are.
fn neighbours(index: &[u8]) -> Vec<usize> {
    let all: Vec<_> = kinds()
        .map(|(k, n)| (neighbours_at(index, k, n), k, n))
        .collect();
    let first = all[0].0.clone();
    assert!(all.iter().all(|(open, ..)| *open == first), "{all:x?}");
    first
}

fn neighbours_at(index: &[u8], relocated: bool, nops: u32) -> Vec<usize> {
    let mask = [0x83, 0xe0, 0x01];
    let tables = [0x40_1200u32, 0x40_1208, 0x40_1210, 0x40_1218, 0x40_1224];
    let entry = |n: usize| 0x40_1000 + 0x40 * n as u32;
    let cases = |n: usize| [entry(n) + 0x20, entry(n) + 0x30];
    let mut pieces = Vec::new();
    for (n, t) in tables.into_iter().enumerate() {
        let index = if n == 1 { index } else { &mask[..] };
        // jmp [eax*4 + t]
        let code = [
            &NOPS[..nops as usize],
            index,
            &[0xff, 0x24, 0x85],
            &t.to_le_bytes(),
        ]
        .concat();
        pieces.push((entry(n), code));
        pieces.push((t, cases(n).map(u32::to_le_bytes).concat()));
        pieces.extend(cases(n).map(|a| (a, vec![0xc3])));
    }
    let pieces: Vec<(u32, &[u8])> = pieces.iter().map(|(a, b)| (*a, &b[..])).collect();
    let entries: Vec<u32> = (0..5).map(entry).collect();
    let all: Vec<u32> = (0..5).flat_map(cases).collect();
    let mut p = program(&pieces);
    relocate(&mut p, relocated);
    let (blocks, taken) = found(&p, &entries, &all);
    assert_eq!(blocks, all);
    (0..5)
        .filter(|&n| cases(n).iter().all(|c| taken.contains(c)))
        .collect()
}

/// A jump that may read on behind its table, or in front of it, reaches the cases of the switches
/// whose tables are there.
#[test]
fn an_incomplete_table_opens_the_cases_of_its_neighbours() {
    // and eax, 1
    assert_eq!(neighbours(&[0x83, 0xe0, 0x01]), [0usize; 0]);
    // shr eax, 3: nothing in front of the table.
    assert_eq!(neighbours(&[0xc1, 0xe8, 0x03]), [2, 3]);
    // shr eax, 1 and shr eax, 2: the index is no less than 0, but 0x3fffffff * 4 is -4.
    assert_eq!(neighbours(&[0xd1, 0xe8]), [0, 2, 3]);
    assert_eq!(neighbours(&[0xc1, 0xe8, 0x02]), [0, 2, 3]);
    assert_eq!(neighbours(&[]), [0, 2, 3]);
}

/// A switch's table that a pass has for code (the nop at 0x4010ff runs into it): its address names
/// the table, not an instruction there.
///   401100: 20 10          and [eax], dl      (0x401020, 0x401030)
///   401102: 40             inc eax
///   401103: 00 30          add [eax], dh
///   401105: 10 40 00       adc [eax + 0], al
///   401108: c3             ret
#[test]
fn the_address_of_a_table_taken_for_code_splits_nothing() {
    let jump = [0x83, 0xe0, 0x01, 0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00];
    let table = [0x90, 0x20, 0x10, 0x40, 0x00, 0x30, 0x10, 0x40, 0x00, 0xc3];
    for (relocated, n) in kinds() {
        for (operand, word) in [(0x40_1100, 0u32), (0, 0x40_1100), (0x40_1102, 0x40_1105)] {
            let mut p = program(&[
                (0x40_1000, &[&NOPS[..n as usize], &jump].concat()),
                (0x40_1020, &[0xc3]),
                (0x40_1030, &[0xc3]),
                (0x40_1040 + n, &load(operand)),
                (0x40_10ff, &table),
                (0x40_4004 + n, &word.to_le_bytes()),
            ]);
            relocate(&mut p, relocated);
            let entries = [0x40_1000, 0x40_10ff, 0x40_1040 + n];
            let watched = [0x40_1100, 0x40_1102, 0x40_1103, 0x40_1105];
            let found = found(&p, &entries, &watched);
            assert_eq!(found, (vec![], vec![]), "{n}, relocated: {relocated}");
        }
    }
}
