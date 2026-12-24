//! callflags.rs on made-up modules: who stores the flags it returns with, and the calls after
//! which none may be read.

use super::func::{Func, Partition};
use super::tcir::Ir;
use super::{CodeGen, callflags};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// `marks` of functions given as their entry and blocks; every function's address is in the
/// image, so each may be called through a pointer.
fn marks(code: &[(u32, &[(u32, &[u8])])]) -> Result<BTreeSet<u32>, String> {
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut blocks = HashMap::new();
    let mut funcs = Vec::new();
    let mut owner = BTreeMap::new();
    for &(entry, body) in code {
        for &(pc, bytes) in body {
            let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
                .into_iter()
                .map(|iced| Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            let block = Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            };
            blocks.insert(pc, block);
            owner.insert(pc, entry);
        }
        funcs.push(Func {
            entry,
            blocks: body.iter().map(|c| c.0).collect(),
        });
    }
    let part = Partition {
        jump_targets: HashMap::new(),
        emitted_blocks: blocks.len(),
        funcs,
        owner,
        split: HashMap::new(),
    };
    let cg = CodeGen::new(&state, false, false, false);
    let mut ir = Ir::default();
    for f in &part.funcs {
        let r = cg.try_ir(f, &part, &blocks);
        ir.regions
            .push(r.unwrap_or_else(|e| panic!("{:x} not lowered: {e:?}", f.entry)));
    }
    let image: Vec<u8> = code.iter().flat_map(|f| f.0.to_le_bytes()).collect();
    let exports: Vec<u32> = code.iter().map(|f| f.0).collect();
    callflags::marks(&ir, &part, &blocks, &image, &exports)
}

const ADD: u32 = 0x1000;
const ADD_CODE: &[(u32, &[u8])] = &[(ADD, &[0x83, 0xc0, 0x01, 0xc3])]; // add eax, 1; ret
const READER: u32 = 0x1020;
const PASSER: u32 = 0x1040;

/// `call to; jc; ret; ret` at READER.
fn reader(to: u32) -> Vec<u8> {
    let mut b = vec![0xe8];
    b.extend(to.wrapping_sub(READER + 5).to_le_bytes());
    b
}

fn with_reader(to: u32, body: &[(u32, &[u8])]) -> Result<BTreeSet<u32>, String> {
    let call = reader(to);
    marks(&[
        (ADD, ADD_CODE),
        (
            READER,
            &[
                (READER, &call),
                (READER + 5, &[0x72, 0x01]),
                (READER + 7, &[0xc3]),
                (READER + 8, &[0xc3]),
            ],
        ),
        (PASSER, body),
    ])
}

#[test]
fn a_direct_caller_that_reads_marks_the_callee() {
    // PASSER: ret.
    let m = with_reader(ADD, &[(PASSER, &[0xc3])]).unwrap();
    assert_eq!(m, [ADD].into(), "neither exported nor taken functions");
    // PASSER: call ADD; ret, and READER reads what it returns with.
    let pass: &[(u32, &[u8])] = &[
        (PASSER, &[0xe8, 0xbb, 0xff, 0xff, 0xff]),
        (PASSER + 5, &[0xc3]),
    ];
    assert_eq!(with_reader(PASSER, pass).unwrap(), [ADD, PASSER].into());
    assert_eq!(with_reader(ADD, pass).unwrap(), [ADD].into());
    // PASSER: jmp ADD.
    let jump: &[(u32, &[u8])] = &[(PASSER, &[0xe9, 0xbb, 0xff, 0xff, 0xff])];
    assert!(with_reader(PASSER, jump).unwrap().contains(&ADD));
}

#[test]
fn the_direction_flag_is_always_stored() {
    let m = marks(&[
        (ADD, ADD_CODE),
        (READER, &[(READER, &[0xfd, 0xc3])]), // std; ret
        (PASSER, &[(PASSER, &[0xfc, 0xc3])]), // cld; ret
    ]);
    assert_eq!(m.unwrap(), [READER, PASSER].into());
}

/// PASSER calls or jumps through eax; its caller reads the flags or doesn't.
#[test]
fn flags_after_a_call_through_a_pointer_fail_the_build() {
    // call eax; jc: reads them itself.
    let own: &[(u32, &[u8])] = &[
        (PASSER, &[0xff, 0xd0]),
        (PASSER + 2, &[0x72, 0x01]),
        (PASSER + 4, &[0xc3]),
        (PASSER + 5, &[0xc3]),
    ];
    let e = with_reader(ADD, own).unwrap_err();
    assert!(
        e.contains("function 0x1040") && e.contains("at 0x1040,"),
        "{e}"
    );
    // call eax; ret and jmp eax: wrong only where the caller reads.
    let passes: &[(u32, &[u8])] = &[(PASSER, &[0x90, 0xff, 0xd0]), (PASSER + 3, &[0xc3])];
    let jumps: &[(u32, &[u8])] = &[(PASSER, &[0x90, 0xff, 0xe0])];
    for body in [passes, jumps] {
        assert_eq!(with_reader(ADD, body).unwrap(), [ADD].into());
        let e = with_reader(PASSER, body).unwrap_err();
        assert!(e.contains("at 0x1041,"), "{e}");
        assert_eq!(e.lines().count(), 1, "{e}");
    }
    // call eax; add eax, 1; jc: its own flags.
    let sets: &[(u32, &[u8])] = &[
        (PASSER, &[0xff, 0xd0]),
        (PASSER + 2, &[0x83, 0xc0, 0x01, 0x72, 0x01]),
        (PASSER + 7, &[0xc3]),
        (PASSER + 8, &[0xc3]),
    ];
    assert_eq!(with_reader(ADD, sets).unwrap(), [ADD].into());
}
