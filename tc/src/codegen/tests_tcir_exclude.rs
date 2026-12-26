//! TC_IR_SKIP: the list's format, which functions it holds back in Rust mode (logged and counted
//! as "excluded"), and that an entry which holds nothing back is an error, not silence.

use super::CodeGen;
use super::func::{Func, Partition};
use super::tcir::{EXCLUDED, Ir, Selection, parse_list};
use crate::layout::{Layout, LayoutModule};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn sel(all: bool, list: &[u32], skip: &[u32]) -> Selection {
    Selection {
        all,
        list: list.iter().copied().collect(),
        skip: skip.iter().copied().collect(),
    }
}

/// Functions of one block each; `split`: chunk -> the function it is a part of.
fn part(entries: &[u32], split: &[(u32, u32)]) -> Partition {
    Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: entries
            .iter()
            .map(|&entry| Func {
                entry,
                blocks: BTreeSet::from([entry, entry + 4]),
            })
            .collect(),
        owner: entries
            .iter()
            .flat_map(|&e| [(e, e), (e + 4, e)])
            .collect::<BTreeMap<_, _>>(),
        emitted_blocks: 2 * entries.len(),
        split: split.iter().copied().collect(),
    }
}

#[test]
fn skip_list_format() {
    let l =
        parse_list("# invalid IR, until tc is fixed\n13efb3e\n0x401000  # with 0x\n\n  00402000\n");
    assert_eq!(l, Ok(HashSet::from([0x13efb3e, 0x40_1000, 0x40_2000])));
    assert_eq!(parse_list(""), Ok(HashSet::new()));
    assert_eq!(parse_list("# only a comment\n\n"), Ok(HashSet::new()));
    // A line that isn't an address is an error that names it: a name such as the .ll file's
    // isn't taken for one, nor is an address over 32 bits cut short.
    let e = parse_list("401000\nt_402000\n").unwrap_err();
    assert!(e.starts_with("t_402000: "), "{e}");
    let e = parse_list("100000000").unwrap_err();
    assert!(e.starts_with("100000000: "), "{e}");
}

#[test]
fn skip_holds_back_only_what_tc_ir_picks() {
    let p = part(&[0x1000, 0x2000, 0x3000, 0x4000], &[]);
    let wants = |s: &Selection| {
        let e = [0x1000, 0x2000, 0x3000, 0x4000];
        e.map(|e| (s.wants(e, &p), s.excludes(e, &p)))
    };
    let (ir, held, rust) = ((true, false), (false, true), (false, false));
    // TC_IR=all: every function is tried but the listed one, which is excluded.
    assert_eq!(wants(&sel(true, &[], &[0x2000])), [ir, held, ir, ir]);
    // TC_IR=<file>: a function outside the file was never to be tried, so the skip list
    // doesn't exclude it (0x3000), and it isn't counted.
    let s = sel(false, &[0x1000, 0x2000], &[0x2000, 0x3000]);
    assert_eq!(wants(&s), [ir, held, rust, rust]);
    // No skip list: nothing is excluded.
    assert_eq!(wants(&sel(true, &[], &[])), [ir; 4]);
    // The reason is one word: the summary's "stayed Rust" map and unlowered.txt's second
    // column carry it as written.
    assert!(!EXCLUDED.contains(char::is_whitespace));
}

/// The log line's two numbers: a split function is one matched entry and as many excluded
/// functions as it has chunks; an entry of another module isn't matched here.
#[test]
fn report_counts_entries_and_functions() {
    let p = part(
        &[0x1000, 0x2000, 0x3000],
        &[(0x1000, 0x1000), (0x2000, 0x1000)],
    );
    let s = sel(true, &[], &[0x1000, 0x9000]);
    let ir = Ir {
        unlowered: [0x1000, 0x2000, 0x3000]
            .iter()
            .filter(|&&e| s.excludes(e, &p))
            .map(|&e| (e, EXCLUDED, None))
            .collect(),
        ..Default::default()
    };
    let line = "tc IR: TC_IR_SKIP: 1 of 2 entries matched here, 2 functions excluded";
    assert_eq!(s.report(&p, &ir).as_deref(), Some(line));
    assert_eq!(sel(true, &[], &[]).report(&p, &Ir::default()), None);
}

/// An entry that starts no function is reported with why; one in another module isn't this one's.
#[test]
fn unmatched_entries_are_reported() {
    let p = part(&[0x1000, 0x2000], &[]);
    let of = |skip: &[u32], l| sel(true, &[], skip).unmatched(&p, l);
    assert!(of(&[], None).is_empty());
    assert!(of(&[0x1000, 0x2000], None).is_empty());
    let block = "2004 (a block of function 2000, not its entry)";
    assert_eq!(
        of(&[0x9000, 0x1000, 0x2004], None),
        [block, "9000 (no function starts there)"]
    );
    let module = |stem: &str, base| LayoutModule {
        file: String::new(),
        win_path: String::new(),
        stem: stem.into(),
        base,
        size: 0x2000,
        exports: HashMap::new(),
        ordinals: HashMap::new(),
        imports: Vec::new(),
        smc: false,
    };
    let layout = Layout {
        modules: vec![module("a", 0x1000), module("b", 0x8000)],
        bits: 32,
        builtins: HashMap::new(),
        layer: Default::default(),
    };
    // 0x9000 is module b's to check; 0x3000 and 0xa000 (just past a and b) are nobody's.
    assert_eq!(
        of(
            &[0x1000, 0x2004, 0x2ffc, 0x3000, 0x9000, 0xa000],
            Some(&(layout, 0))
        ),
        [
            block,
            "2ffc (no function starts there)",
            "3000 (in no module of the layout)",
            "a000 (in no module of the layout)"
        ]
    );
}

/// Translate `code` (each entry's bytes: straight blocks) with a selection, as tc does.
fn translate(name: &str, code: &[(u32, &[u8])], sel: &Selection) -> (Result<(), String>, Files) {
    translate_breaking(name, code, sel, &[])
}

/// `translate`, with the IR of the functions in `break_ir` broken after they are lowered.
fn translate_breaking(
    name: &str,
    code: &[(u32, &[u8])],
    sel: &Selection,
    break_ir: &[u32],
) -> (Result<(), String>, Files) {
    let module = WindowsModule {
        bits: 32,
        ..Default::default()
    };
    translate_module(name, code, sel, break_ir, module)
}

fn translate_module(
    name: &str,
    code: &[(u32, &[u8])],
    sel: &Selection,
    break_ir: &[u32],
    module: WindowsModule,
) -> (Result<(), String>, Files) {
    let mut state = State {
        module: Module::Windows(module),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x4000);
    for &(at, bytes) in code {
        state.mem.write_bytes(at, bytes);
        let instrs: Vec<Instr> =
            iced_x86::Decoder::with_ip(32, bytes, at as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        let ty = BlockType::Instrs(instrs);
        state.blocks.insert(at, Block { name: None, ty });
    }
    let d = std::env::temp_dir().join(format!("tc-exclude-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("src")).unwrap();
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.ir_select = Some(sel);
    cg.break_ir = break_ir.iter().copied().collect();
    let r = cg.gen_blocks(d.to_str().unwrap());
    let read = |n: &str| std::fs::read_to_string(d.join("ir").join(n)).unwrap_or_default();
    let mut ll: Vec<String> = std::fs::read_dir(d.join("ir"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        // One a function: one that jumps into another chunk has an .ll-x86_64 beside it.
        .filter(|n| n.ends_with(".ll"))
        .collect();
    ll.sort();
    let excluded = read("unlowered.txt")
        .lines()
        .filter_map(|l| Some(l.strip_suffix(" excluded - -")?.to_string()))
        .collect();
    let reads = read("flag-reads.txt");
    let reads = reads.lines().filter(|l| !l.starts_with('#'));
    let files = Files {
        ll,
        excluded,
        // Without the instruction.
        flag_reads: reads
            .map(|l| l.split(' ').take(10).collect::<Vec<_>>().join(" "))
            .collect(),
    };
    std::fs::remove_dir_all(&d).unwrap();
    (r.map(|_| ()).map_err(|e| e.to_string()), files)
}

#[derive(Debug, PartialEq, Default)]
struct Files {
    ll: Vec<String>,
    /// unlowered.txt's rows with the reason "excluded".
    excluded: Vec<String>,
    /// flag-reads.txt's rows.
    flag_reads: Vec<String>,
}

fn files(ll: &[&str], excluded: &[&str]) -> Files {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    Files {
        ll: own(ll),
        excluded: own(excluded),
        ..Default::default()
    }
}

/// Through the function loop: the listed function gets no .ll and a row that says so, the others
/// are untouched, and an entry that matches nothing stops tc before it writes anything.
#[test]
fn a_listed_function_stays_rust() {
    let ret: &[u8] = &[0xb8, 1, 0, 0, 0, 0xc3]; // mov eax, 1; ret
    let code = [(0x1000, ret), (0x2000, ret), (0x3000, ret)];
    let run = |n: &str, skip: &[u32]| translate(n, &code, &sel(true, &[], skip));
    let all = files(&["t_1000.ll", "t_2000.ll", "t_3000.ll"], &[]);
    assert_eq!(run("none", &[]), (Ok(()), all));
    let one = files(&["t_1000.ll", "t_3000.ll"], &["2000"]);
    assert_eq!(run("one", &[0x2000]), (Ok(()), one));
    let e = "TC_IR_SKIP: 1 entries match no function: 2001 (no function starts there)";
    assert_eq!(
        run("bad", &[0x2001, 0x3000]),
        (Err(e.into()), Files::default())
    );
}

/// A function too big to compile as one is split into chunks (func.rs MAX_FUNC_BLOCKS), each a
/// function to codegen: listing the function holds back all of them.
#[test]
fn a_listed_function_stays_rust_whole() {
    let mut code: Vec<(u32, &[u8])> = (0..600)
        .map(|k| (0x1000 + 3 * k, &[0x90u8, 0xeb, 0][..])) // nop; jmp to the next block
        .collect();
    code.push((0x1000 + 3 * 600, &[0xc3]));
    code.push((0x3000, &[0xc3]));
    let run = |n: &str, skip: &[u32]| translate(n, &code, &sel(true, &[], skip)).1;
    let whole = run("split", &[]);
    assert_eq!(whole.ll.len(), 3, "two chunks and 0x3000: {whole:?}");
    assert!(whole.ll.contains(&"t_1000.ll".to_string()));
    let held = run("split-skip", &[0x1000]);
    assert_eq!(held.ll, ["t_3000.ll"]);
    assert_eq!(held.excluded.len(), 2, "{held:?}");
}

/// A function whose IR breaks an invariant stops tc, after the last function: the error names all
/// of them. What TC_IR_SKIP holds back isn't checked.
#[test]
fn every_wrong_function_is_named() {
    let ret: &[u8] = &[0xb8, 1, 0, 0, 0, 0xc3]; // mov eax, 1; ret
    let code = [(0x1000, ret), (0x2000, ret), (0x3000, ret)];
    let run = |n: &str, skip: &[u32], bad: &[u32]| {
        translate_breaking(n, &code, &sel(true, &[], skip), bad)
    };
    let two = "tc IR: 2 functions break an invariant of the IR: 1000 3000";
    let got = run("wrong", &[], &[0x3000, 0x1000]);
    assert_eq!(got, (Err(two.into()), Files::default()));
    let one = files(&["t_2000.ll", "t_3000.ll"], &["1000"]);
    assert_eq!(run("wrong-skip", &[0x1000], &[0x1000]), (Ok(()), one));
}

/// flag-reads.txt has every call after which flags are read, by how the call finds its callee; a
/// flag a direct callee doesn't write is told apart; functions in Rust mode are in it too; `direct` or
/// `pointer` at the end where an export or a relocated address leads to the call. The two through
/// pointers stop tc (they are IR mode's), and the lists are there all the same.
#[test]
fn a_module_that_stops_tc_has_its_lists() {
    let call = |at: u32, to: u32| [&[0xe8][..], &to.wrapping_sub(at + 5).to_le_bytes()].concat();
    let calls = [
        call(0x1020, 0x1000),
        call(0x1080, 0x1010),
        call(0x10a0, 0x1000),
        call(0x10c0, 0x10a0),
    ];
    const JC: &[u8] = &[0x72, 0x01];
    const RET: &[u8] = &[0xc3];
    let code: Vec<(u32, &[u8])> = vec![
        (0x1000, &[0x83, 0xc0, 0x01, 0xc3]), // add eax, 1; ret
        (0x1010, RET),
        (0x1020, &calls[0]),
        (0x1025, JC),
        (0x1027, RET),
        (0x1028, RET),
        (0x1040, &[0xff, 0xd0]), // call eax; je
        (0x1042, &[0x74, 0x01]),
        (0x1044, RET),
        (0x1045, RET),
        (0x1060, &[0xff, 0x14, 0x85, 0, 0x10, 0, 0]), // call [eax*4 + 0x1000]
        (0x1067, JC),
        (0x1069, RET),
        (0x106a, RET),
        (0x1080, &calls[1]), // stays in Rust mode
        (0x1085, JC),
        (0x1087, RET),
        (0x1088, RET),
        (0x10a0, &calls[2]), // returns 0x1000's flags to 0x10c0, which reads them
        (0x10a5, RET),
        (0x10c0, &calls[3]),
        (0x10c5, JC),
        (0x10c7, RET),
        (0x10c8, RET),
        (0x10e0, &[0xff, 0xd0]), // no flags read: add eax, 1 writes them first
        (0x10e2, &[0x83, 0xc0, 0x01, 0xc3]),
    ];
    let module = WindowsModule {
        bits: 32,
        exports: vec![0x1040, 0x10c0],
        reloc_entries: vec![0x1060],
        ..Default::default()
    };
    let (r, got) = translate_module("lists", &code, &sel(true, &[], &[0x1080]), &[], module);
    let e = r.unwrap_err();
    assert_eq!(e.lines().count(), 2, "{e}");
    for at in ["0x1040", "0x1060"] {
        let what = format!("read after the call through a pointer or into Windows at {at}");
        assert!(e.contains(&what), "{e}");
    }
    let rows = [
        "1020 1020 direct 1000 CF - here ir - found",
        "1040 1040 pointer - ZF - here ir - direct",
        "1060 1060 table - CF - here ir - pointer",
        "1080 1080 direct 1010 CF CF here rust - found",
        "10a0 10a0 direct 1000 CF - caller ir - direct",
        "10c0 10c0 direct 10a0 CF - here ir - direct",
    ];
    let want = Files {
        flag_reads: rows.map(String::from).to_vec(),
        ..files(&[], &["1080"])
    };
    assert_eq!(got, want);
}
