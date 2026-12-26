//! IR address-list format (`parse_list`), invariant-failure reporting, and `flag-reads.txt`
//! emission when tc stops on cross-call flag reads.

use super::CodeGen;
use super::tcir::parse_list;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::HashSet;

#[test]
fn address_list_format() {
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

fn translate_module(
    name: &str,
    code: &[(u32, &[u8])],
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
    cg.break_ir = break_ir.iter().copied().collect();
    let r = cg.gen_blocks(d.to_str().unwrap());
    let read = |n: &str| std::fs::read_to_string(d.join("ir").join(n)).unwrap_or_default();
    let mut ll: Vec<String> = std::fs::read_dir(d.join("ir"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".ll"))
        .collect();
    ll.sort();
    let reads = read("flag-reads.txt");
    let reads = reads.lines().filter(|l| !l.starts_with('#'));
    let files = Files {
        ll,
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
    /// flag-reads.txt's rows.
    flag_reads: Vec<String>,
}

/// A function whose IR breaks an invariant stops tc, after the last function: the error names all
/// of them.
#[test]
fn every_wrong_function_is_named() {
    let ret: &[u8] = &[0xb8, 1, 0, 0, 0, 0xc3]; // mov eax, 1; ret
    let code = [(0x1000, ret), (0x2000, ret), (0x3000, ret)];
    let module = WindowsModule {
        bits: 32,
        ..Default::default()
    };
    let two = "tc IR: 2 functions break an invariant of the IR: 1000 3000";
    let got = translate_module("wrong", &code, &[0x3000, 0x1000], module);
    assert_eq!(got, (Err(two.into()), Files::default()));
}

/// flag-reads.txt has every call after which flags are read, by how the call finds its callee; a
/// flag a direct callee doesn't write is told apart; unlowered functions are in it too; `direct`
/// or `pointer` at the end where an export or a relocated address leads to the call. The two
/// through pointers stop tc, and the lists are there all the same.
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
        (0x1080, &calls[1]), // unlowered (arpl at 0x1087)
        (0x1085, &[0x72, 0x03]),
        (0x1087, &[0x63, 0xc0, 0xc3]),
        (0x108a, RET),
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
    let (r, got) = translate_module("lists", &code, &[], module);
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
        ll: vec![],
        flag_reads: rows.map(String::from).to_vec(),
    };
    assert_eq!(got, want);
}
