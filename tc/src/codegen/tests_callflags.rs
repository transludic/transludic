//! callflags.rs on made-up modules: who stores the flags it returns with, and the calls after
//! which none may be read.

use super::func::{Func, Partition};
use super::tcir::Ir;
use super::{CodeGen, Steps, callflags};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Code<'a> = &'a [(u32, &'a [(u32, &'a [u8])])];

/// `marks` of functions given as their entry and blocks; every function's address is in the
/// image, so each may be called through a pointer.
fn marks(code: Code) -> Result<BTreeSet<u32>, String> {
    marks_of(code, &[], &[])
}

/// `split`: chunk -> the function it was split from. `rust`: functions IR mode left alone.
fn marks_of(code: Code, split: &[(u32, u32)], rust: &[u32]) -> Result<BTreeSet<u32>, String> {
    marks_with(code, split, rust, None).map(|m| m.returned)
}

/// The blocks and partition of functions given as their entry and blocks.
fn module(code: Code, split: &[(u32, u32)], module: &Module) -> (HashMap<u32, Block>, Partition) {
    let mut blocks = HashMap::new();
    let mut funcs = Vec::new();
    let mut owner = BTreeMap::new();
    for &(entry, body) in code {
        for &(pc, bytes) in body {
            let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
                .into_iter()
                .map(|iced| Instr {
                    ip: module.local_addr(iced.ip32()),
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
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        emitted_blocks: blocks.len(),
        funcs,
        owner,
        split: split.iter().copied().collect(),
    };
    (blocks, part)
}

/// func::flag_modes' (entry, ret) of `code`.
fn modes(code: Code) -> callflags::CallReads {
    let m = Module::Windows(WindowsModule {
        bits: 32,
        ..Default::default()
    });
    let (blocks, part) = module(code, &[], &m);
    match super::func::flag_modes(&part, &blocks, &Default::default()) {
        super::flaglive::CallFlags::Readers { entry, ret } => (entry, ret),
        _ => unreachable!(),
    }
}

/// `steps`: IR mode's interpreter steps, with the marks they add.
fn marks_with(
    code: Code,
    split: &[(u32, u32)],
    rust: &[u32],
    steps: Option<Steps>,
) -> Result<callflags::Marks, String> {
    marks_tables(code, split, rust, steps, &[], &[])
}

/// `tables`: the calls through a table and the targets the scan read there; `whole`: those of them
/// that are known to go nowhere else.
fn marks_tables(
    code: Code,
    split: &[(u32, u32)],
    rust: &[u32],
    steps: Option<Steps>,
    tables: &[(u32, &[u32])],
    whole: &[u32],
) -> Result<callflags::Marks, String> {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ir_steps: steps,
        ..Default::default()
    };
    // The steps' list has their code bytes.
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    for &(pc, bytes) in code.iter().flat_map(|f| f.1) {
        state.mem.write_bytes(pc, bytes);
    }
    let (blocks, mut part) = module(code, split, &state.module);
    (part.jump_targets).extend(tables.iter().map(|(at, to)| (*at, to.to_vec())));
    let mut cg = CodeGen::new(&state, false, false, false);
    // Lowered as tc does: by flag_modes' sets (front::Formed::with_call_reads).
    if let super::flaglive::CallFlags::Readers { entry, ret } =
        super::func::flag_modes(&part, &blocks, &Default::default())
    {
        cg.ir_call_flags = Some((entry, ret));
    }
    let mut ir = Ir::default();
    for f in part.funcs.iter().filter(|f| !rust.contains(&f.entry)) {
        let r = cg.try_ir(f, &part, &blocks);
        ir.regions
            .push(r.unwrap_or_else(|e| panic!("{:x} not lowered: {e:?}", f.entry)));
        ir.steps.extend(cg.step_sites(f, &part, &blocks));
    }
    let image: Vec<u8> = code.iter().flat_map(|f| f.0.to_le_bytes()).collect();
    let exports: Vec<u32> = code.iter().map(|f| f.0).collect();
    let flags = cg.ir_call_flags.as_ref();
    callflags::marks(
        &ir,
        &part,
        &blocks,
        &image,
        &exports,
        None,
        &HashMap::new(),
        flags,
        &whole.iter().copied().collect(),
    )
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

/// A jump to who knows where isn't a read of the flags: a virtual call and then a virtual
/// call in tail position, whose stack depth the first one leaves unknown.
#[test]
fn a_jump_through_a_pointer_reads_nothing() {
    // push esi; call eax; pop esi; jmp edx.
    let calls: &[(u32, &[u8])] = &[
        (PASSER, &[0x56, 0xff, 0xd0]),
        (PASSER + 3, &[0x5e, 0xff, 0xe2]),
    ];
    assert_eq!(with_reader(ADD, calls).unwrap(), [ADD].into());
    // call PASSER; pop esi; jmp edx, and PASSER: call eax; ret.
    const OUTER: u32 = 0x1080;
    let direct: &[(u32, &[u8])] = &[
        (OUTER, &[0x56, 0xe8, 0xba, 0xff, 0xff, 0xff]),
        (OUTER + 6, &[0x5e, 0xff, 0xe2]),
    ];
    let open: &[(u32, &[u8])] = &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0xc3])];
    marks(&[(OUTER, direct), (PASSER, open)]).unwrap();
    // push eax; ret after the call: a jump through a pointer too, which doesn't refuse.
    let pushed: &[(u32, &[u8])] = &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0x50, 0xc3])];
    assert_eq!(with_reader(ADD, pushed).unwrap(), [ADD].into());
    // call eax; pushfd; pop eax; ret: the start of a test for `cpuid`.
    let word: &[(u32, &[u8])] = &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0x9c, 0x58, 0xc3])];
    assert_eq!(with_reader(ADD, word).unwrap(), [ADD].into());
}

/// Chunks of a split function are one function: what the next chunk reads counts, and nothing
/// else about the jump there does.
#[test]
fn the_scan_follows_chunks() {
    const NEXT: u32 = PASSER + 0x10;
    // jmp NEXT after `call eax`; or the call's return address is where the next chunk starts.
    let jumps: &[(u32, &[u8])] = &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0xeb, 0x0c])];
    let falls: &[(u32, &[u8])] = &[(NEXT - 2, &[0xff, 0xd0])];
    for (first, chunk) in [(PASSER, jumps), (NEXT - 2, falls)] {
        let with = |next: &[(u32, &[u8])]| {
            marks_of(&[(first, chunk), (NEXT, next)], &[(NEXT, first)], &[])
        };
        // cmp eax, 1; jc; ret; ret, then the same without the cmp.
        let ret = (NEXT + 0x20, &[0xc3u8][..]);
        with(&[
            (NEXT, &[0x83, 0xf8, 0x01, 0x72, 0x1b]),
            (NEXT + 5, &[0xc3]),
            ret,
        ])
        .unwrap();
        let e = with(&[(NEXT, &[0x72, 0x1e]), (NEXT + 2, &[0xc3]), ret]).unwrap_err();
        let at = chunk[0].0;
        assert!(
            e.contains(&format!(
                "CF are read after the call through a pointer or into Windows at {at:#x},"
            )),
            "{e}"
        );
    }
}

/// READER reads what a split function returns with, whose second chunk jumps to ADD.
#[test]
fn a_need_goes_through_a_split_function() {
    const NEXT: u32 = PASSER + 0x10;
    let call = reader(PASSER);
    let m = marks_of(
        &[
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
            (PASSER, &[(PASSER, &[0xeb, 0x0e])]),
            (NEXT, &[(NEXT, &[0xe9, 0xab, 0xff, 0xff, 0xff])]),
        ],
        &[(NEXT, PASSER)],
        &[],
    );
    assert_eq!(m.unwrap(), [ADD, PASSER, NEXT].into());
}

/// Every chunk of a split function reads the flags it is entered with (from its siblings, in
/// the middle of anything) and stores them at its returns.
#[test]
fn a_chunk_reads_and_returns_the_flags() {
    const NEXT: u32 = PASSER + 0x10;
    // PASSER: sub eax, 1; jmp NEXT. NEXT: ret.
    let code: Code = &[
        (PASSER, &[(PASSER, &[0x83, 0xe8, 0x01, 0xeb, 0x0b])]),
        (NEXT, &[(NEXT, &[0xc3])]),
    ];
    let m = marks_with(code, &[(PASSER, PASSER), (NEXT, PASSER)], &[], None).unwrap();
    assert_eq!(m.read, [PASSER, NEXT].into());
    assert_eq!(m.returned, [PASSER, NEXT].into());
}

/// A function in Rust mode returns no flags: a lowered caller that reads them fails the build.
#[test]
fn flags_of_a_function_that_was_not_lowered() {
    let call = reader(ADD);
    // jc; ret; ret, and mov eax, ecx; ret.
    let reads: &[(u32, &[u8])] = &[
        (READER, &call),
        (READER + 5, &[0x72, 0x01]),
        (READER + 7, &[0xc3]),
        (READER + 8, &[0xc3]),
    ];
    let ignores: &[(u32, &[u8])] = &[(READER, &call), (READER + 5, &[0x89, 0xc8, 0xc3])];
    let e = marks_of(&[(ADD, ADD_CODE), (READER, reads)], &[], &[ADD]).unwrap_err();
    assert!(
        e.contains("call of 0x1000, which IR mode didn't lower, at 0x1020,"),
        "{e}"
    );
    marks_of(&[(ADD, ADD_CODE), (READER, ignores)], &[], &[ADD]).unwrap();
}

/// Nor does one that is reached by a jump, whoever was called: the reader's callee is lowered.
#[test]
fn flags_of_a_function_that_returns_for_a_lowered_one() {
    let call = reader(PASSER);
    let reads: &[(u32, &[u8])] = &[
        (READER, &call),
        (READER + 5, &[0x72, 0x01]),
        (READER + 7, &[0xc3]),
        (READER + 8, &[0xc3]),
    ];
    // nop (or the call would be resolved to ADD); jmp ADD.
    let jumps: &[(u32, &[u8])] = &[(PASSER, &[0x90, 0xe9, 0xba, 0xff, 0xff, 0xff])];
    let code: Code = &[(ADD, ADD_CODE), (READER, reads), (PASSER, jumps)];
    assert_eq!(marks_of(code, &[], &[]).unwrap(), [ADD, PASSER].into());
    let e = marks_of(code, &[], &[ADD]).unwrap_err();
    assert!(
        e.contains("CF are read after the return of a function IR mode didn't lower at 0x1003,"),
        "{e}"
    );
    // Into Windows from there: jmp eax.
    let open: Code = &[
        (ADD, &[(ADD, &[0x83, 0xc0, 0x01, 0xff, 0xe0])]),
        (READER, reads),
        (PASSER, jumps),
    ];
    let e = marks_of(open, &[], &[ADD]).unwrap_err();
    assert!(
        e.contains("jump through a pointer or into Windows at 0x1003,"),
        "{e}"
    );
    // A split function whose second chunk returns: nop; jmp NEXT, and ret.
    const NEXT: u32 = PASSER + 0x10;
    let split: Code = &[
        (READER, reads),
        (PASSER, &[(PASSER, &[0x90, 0xeb, 0x0d])]),
        (NEXT, &[(NEXT, &[0xc3])]),
    ];
    marks_of(split, &[(NEXT, PASSER)], &[]).unwrap();
    let e = marks_of(split, &[(NEXT, PASSER)], &[NEXT]).unwrap_err();
    assert!(e.contains("didn't lower at 0x1050,"), "{e}");
}

/// Rust mode drops the flags at every call: a reader in it doesn't fail the build. Its lowered
/// callee stores the flags it returns with all the same (flag_modes runs before the lowering
/// and doesn't know who stays in Rust mode): one store, and none once Rust mode is gone.
#[test]
fn a_reader_in_rust_mode_is_left_alone() {
    let call = reader(ADD);
    let reads: &[(u32, &[u8])] = &[
        (READER, &call),
        (READER + 5, &[0x72, 0x01]),
        (READER + 7, &[0xc3]),
        (READER + 8, &[0xc3]),
    ];
    let code: Code = &[(ADD, ADD_CODE), (READER, reads)];
    assert_eq!(marks_of(code, &[], &[READER]).unwrap(), [ADD].into());
    assert_eq!(marks_of(code, &[], &[ADD, READER]).unwrap(), [].into());
}

/// A block two functions share has one of them as its owner: a jump there from the other isn't
/// a jump into the owner, whose own returns nobody's flags are read after.
#[test]
fn a_shared_block_belongs_to_each_function_it_is_in() {
    const SHARED: (u32, &[u8]) = (0x1060, &[0x5e, 0xc3]); // pop esi; ret
    let call = reader(ADD);
    let m = marks(&[
        // add eax, 1; jmp SHARED
        (ADD, &[(ADD, &[0x83, 0xc0, 0x01, 0xeb, 0x5b]), SHARED]),
        (
            READER,
            &[
                (READER, &call),
                (READER + 5, &[0x72, 0x01]),
                (READER + 7, &[0xc3]),
                (READER + 8, &[0xc3]),
            ],
        ),
        // call eax; jmp SHARED
        (
            PASSER,
            &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0xeb, 0x1c]), SHARED],
        ),
    ]);
    assert!(m.unwrap().contains(&ADD));
}

/// A callee that leaves the flags alone doesn't define them: `jc` reads what `call eax` left.
#[test]
fn a_read_behind_a_callee_that_passes_the_flags_on() {
    const KEEPS: u32 = 0x1060;
    let body: &[(u32, &[u8])] = &[
        (PASSER, &[0xff, 0xd0]),
        (PASSER + 2, &[0xe8, 0x19, 0x00, 0x00, 0x00]),
        (PASSER + 7, &[0x72, 0x01]),
        (PASSER + 9, &[0xc3]),
        (PASSER + 10, &[0xc3]),
    ];
    // mov eax, 1; ret, and add eax, 1; ret.
    let keeps: Code = &[
        (PASSER, body),
        (KEEPS, &[(KEEPS, &[0xb8, 1, 0, 0, 0, 0xc3])]),
    ];
    let sets: Code = &[
        (PASSER, body),
        (KEEPS, &[(KEEPS, &[0x83, 0xc0, 0x01, 0xc3])]),
    ];
    let e = marks(keeps).unwrap_err();
    assert!(e.contains("or into Windows at 0x1040,"), "{e}");
    marks(sets).unwrap();
}

/// An adc left to an interpreter step takes its carry from the CPU state: whoever sets it
/// stores it there, as for one the IR lowers. In the callee of the function that calls ADD, in
/// that function itself, and behind a function that only hands the flags on.
#[test]
fn a_step_reads_the_flags_a_call_returns() {
    const ADC: u32 = 0x1060;
    let call = |at: u32, to: u32| [&[0xe8][..], &to.wrapping_sub(at + 5).to_le_bytes()].concat();
    let adc: &[(u32, &[u8])] = &[(ADC, &[0x83, 0xd0, 0x00]), (ADC + 3, &[0xc3])]; // adc eax, 0; ret
    let step = |at: u32| {
        Some(Steps {
            forced: [at].into(),
        })
    };
    // READER: call ADD; call `to`; ret. PASSER: call ADC; ret.
    for to in [ADC, PASSER] {
        let (first, second) = (call(READER, ADD), call(READER + 5, to));
        let pass = call(PASSER, ADC);
        let code: Code = &[
            (ADD, ADD_CODE),
            (
                READER,
                &[
                    (READER, &first),
                    (READER + 5, &second),
                    (READER + 10, &[0xc3]),
                ],
            ),
            (PASSER, &[(PASSER, &pass), (PASSER + 5, &[0xc3])]),
            (ADC, adc),
        ];
        for steps in [None, step(ADC)] {
            let m = marks_with(code, &[], &[], steps).unwrap();
            assert!(m.returned.contains(&ADD), "{to:x}: {m:?}");
            assert_eq!(m.read, [PASSER, ADC].into(), "{to:x}");
        }
    }
    // PASSER: call ADD; adc eax, 0; ret.
    let first = call(PASSER, ADD);
    let code: Code = &[
        (ADD, ADD_CODE),
        (
            PASSER,
            &[
                (PASSER, &first),
                (PASSER + 5, &[0x83, 0xd0, 0x00]),
                (PASSER + 8, &[0xc3]),
            ],
        ),
    ];
    for steps in [None, step(PASSER + 5)] {
        let m = marks_with(code, &[], &[], steps).unwrap();
        assert_eq!(m.returned, [ADD].into());
        assert_eq!(m.read, [].into());
    }
}

/// `call eax; jc` fails the build in a function with an instruction the runtime steps (verr),
/// and is let go in one with an instruction it doesn't (sldt): data taken for code.
#[test]
fn a_function_that_stops_the_program_builds() {
    let with = |first: &[u8]| {
        let code: Code = &[(
            PASSER,
            &[
                (PASSER, first),
                (PASSER + 3, &[0xff, 0xd0]),
                (PASSER + 5, &[0x72, 0x01]),
                (PASSER + 7, &[0xc3]),
                (PASSER + 8, &[0xc3]),
            ],
        )];
        marks_with(code, &[], &[], Some(Steps::default())).map(|_| ())
    };
    let e = with(&[0x0f, 0x00, 0xe0]).unwrap_err();
    assert!(e.contains("call through a pointer"), "{e}");
    assert_eq!(with(&[0x0f, 0x00, 0xc0]), Ok(()));
}

/// gawk 0x41aba4: `push ebp; mov ebp, esp; sub esp, 0xc`, a call, then `cmp; jae`. The sub
/// sets every flag, so the function reads none it is entered with, and no caller hands it
/// any. The callee in Rust mode or lowered, the second function marks are taken from.
#[test]
fn a_function_that_sets_the_flags_first_reads_none_at_entry() {
    const FRAME: u32 = PASSER;
    let call = [&[0xe8][..], &ADD.wrapping_sub(FRAME + 11).to_le_bytes()].concat();
    let first = [&[0x55, 0x89, 0xe5, 0x83, 0xec, 0x0c][..], &call].concat();
    let body: &[(u32, &[u8])] = &[
        (FRAME, &first),
        (FRAME + 11, &[0x39, 0xce, 0x73, 0x01]), // cmp esi, ecx; jae
        (FRAME + 15, &[0xc3]),
        (FRAME + 16, &[0xc3]),
    ];
    let code: Code = &[(ADD, ADD_CODE), (FRAME, body)];
    for rust in [&[ADD][..], &[]] {
        let m = marks_with(code, &[], rust, None).unwrap();
        assert_eq!(m.read, [].into(), "{rust:x?}");
        assert_eq!(m.returned, [].into(), "{rust:x?}");
    }
}

/// A direct call into the middle of a function (review 3.2, case 5): its function returns the
/// flags the caller reads, and the block there takes those the call hands it.
#[test]
fn a_call_into_the_middle_of_a_function() {
    const G: u32 = 0x1060;
    const MID: u32 = G + 5;
    // G: mov eax, 1, then MID: add eax, 1; ret. READER calls MID and reads CF.
    let g: &[(u32, &[u8])] = &[(G, &[0xb8, 1, 0, 0, 0]), (MID, &[0x83, 0xc0, 0x01, 0xc3])];
    let call = reader(MID);
    let reads: &[(u32, &[u8])] = &[
        (READER, &call),
        (READER + 5, &[0x72, 0x01]),
        (READER + 7, &[0xc3]),
        (READER + 8, &[0xc3]),
    ];
    let code: Code = &[(G, g), (READER, reads)];
    assert!(marks(code).unwrap().contains(&G));
    assert!(modes(code).1.contains(&G));
    // MID: adc eax, 0; ret, and PASSER: cmp eax, 1; call MID; ret: the call hands CF.
    let g: &[(u32, &[u8])] = &[(G, &[0xb8, 1, 0, 0, 0]), (MID, &[0x83, 0xd0, 0x00, 0xc3])];
    let call = [
        &[0x83, 0xf8, 0x01, 0xe8][..],
        &MID.wrapping_sub(PASSER + 8).to_le_bytes(),
    ]
    .concat();
    let passer: &[(u32, &[u8])] = &[(PASSER, &call), (PASSER + 8, &[0xc3])];
    let (entry, _) = modes(&[(G, g), (PASSER, passer)]);
    assert!(entry.contains(&MID), "{entry:x?}");
}

/// A rule, no fault that was fixed: at a trap after a call (review 3.2, case 4) the handler's
/// context isn't a reader (callflags.rs: natively it holds the callee's flags too, and nothing looks); an
/// instruction the program rewrites is (smc.rs), and a step reads what its instruction does
/// (a_step_reads_the_flags_a_call_returns).
#[test]
fn a_trap_after_a_call_reads_no_flags() {
    let call = reader(ADD);
    // call ADD; ud2.
    let traps: &[(u32, &[u8])] = &[(READER, &call), (READER + 5, &[0x0f, 0x0b])];
    assert_eq!(
        marks(&[(ADD, ADD_CODE), (READER, traps)]).unwrap(),
        [].into()
    );
}

/// A pointer-called function that reads arithmetic flags at its entry before writing them warns
/// naming the function and the flag instead of failing the build; a directly called one builds
/// without that warning and is marked in `read`.
#[test]
fn a_pointer_called_function_reading_flags_warns_instead_of_failing() {
    const ADC: u32 = 0x1060;
    let adc: &[(u32, &[u8])] = &[(ADC, &[0x83, 0xd0, 0x00, 0xc3])]; // adc eax, 0; ret
    let ind_caller: &[(u32, &[u8])] = &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0xc3])]; // call eax; ret
    let m = marks_with(
        &[(ADD, ADD_CODE), (ADC, adc), (PASSER, ind_caller)],
        &[],
        &[],
        None,
    )
    .unwrap();
    assert!(
        m.warnings
            .iter()
            .any(|w| w.contains("function 0x1060") && w.contains("CF are read at entry")),
        "{:?}",
        m.warnings
    );
    // Direct caller setting CF first: builds fine, warns nothing, and marks ADC as reading entry
    // flags.
    let mut call = vec![0x83, 0xc0, 0x01, 0xe8]; // add eax, 1; call ADC
    call.extend(ADC.wrapping_sub(PASSER + 8).to_le_bytes());
    let caller: &[(u32, &[u8])] = &[(PASSER, &call), (PASSER + 8, &[0xc3])];
    let m = marks_with(
        &[(ADD, ADD_CODE), (ADC, adc), (PASSER, caller)],
        &[],
        &[],
        None,
    )
    .unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    assert!(m.read.contains(&ADC), "{m:?}");
}

/// A function that reads the flags at its entry, and that no table lists, in a module that only
/// calls through tables: a table may go on after what the scan read of it (deusex-web issue
/// 3429; StarCraft's at 004e6a9c does), and nothing hands the call's flags over. Run without the
/// warning, `cmp eax, m; call [table+ecx*4]` with `sbb edx, edx` in such a function gave edx 0
/// where the CPU has ffffffff. The caller reads the flags its listed targets return, as Red
/// Alert's at 005a88aa does: the program is built.
#[test]
fn a_function_in_no_table_reading_flags_warns() {
    const CLC: u32 = 0x1060;
    const STC: u32 = 0x1070;
    const ADC: u32 = 0x1080;
    // call [eax*4+0x10e0]; jc +1; ret; ret, four times.
    const CALLERS: [u32; 4] = [0x1090, 0x10a0, 0x10b0, 0x10c0];
    let blocks = CALLERS.map(|at| -> [(u32, &[u8]); 4] {
        [
            (at, &[0xff, 0x14, 0x85, 0xe0, 0x10, 0, 0]),
            (at + 7, &[0x72, 0x01]),
            (at + 9, &[0xc3]),
            (at + 10, &[0xc3]),
        ]
    });
    let warnings = |callers: usize, whole: &[u32]| {
        let mut code: Vec<(u32, &[(u32, &[u8])])> = vec![
            (CLC, &[(CLC, &[0xf8, 0xc3])]),
            (STC, &[(STC, &[0xf9, 0xc3])]),
            (ADC, &[(ADC, &[0x83, 0xd0, 0x00, 0xc3])]), // adc eax, 0; ret
        ];
        code.extend((0..callers).map(|n| (CALLERS[n], &blocks[n][..])));
        let tables: Vec<(u32, &[u32])> = (CALLERS[..callers].iter())
            .map(|&at| (at, &[CLC, STC][..]))
            .collect();
        let m = marks_tables(&code, &[], &[], None, &tables, whole).unwrap();
        assert_eq!(
            m.pointer_flag_calls,
            CALLERS[..callers].iter().copied().collect()
        );
        m.warnings
    };
    let one = warnings(1, &[]);
    assert_eq!(one.len(), 1, "{one:?}");
    assert!(
        one[0].starts_with("function 0x1080: the flags CF are read at entry")
            && one[0].ends_with("calls through a table at 0x1090"),
        "{one:?}"
    );
    let four = warnings(4, &[]);
    assert!(
        four.len() == 1 && four[0].ends_with("at 0x1090, 0x10a0, 0x10b0 and 1 more"),
        "{four:?}"
    );
    assert!(warnings(0, &[]).is_empty());
    // Only those that may go elsewhere are named.
    let two = warnings(4, &[CALLERS[0], CALLERS[2]]);
    assert!(
        two.len() == 1 && two[0].ends_with("calls through a table at 0x10a0, 0x10c0"),
        "{two:?}"
    );
    assert!(warnings(4, &CALLERS).is_empty());
}

/// A call through a discovered table whose targets are lowered and define the read flags is
/// accepted and marks the call site, its resume PC, and every table target; targets that leave
/// a read flag undefined, are unlowered, or read entry flags are refused; table calls whose
/// returned flags are unread get no ESP-mark instrumentation.
#[test]
fn flags_from_a_called_table_marks_callees_and_call() {
    const GOOD: u32 = 0x1060;
    const BAD: u32 = 0x1070;
    const UNDEF: u32 = 0x1080;
    const ENTRY_READ: u32 = 0x1090;
    const CALLER: u32 = 0x10a0;

    let run = |caller_blocks: &[(u32, &[u8])],
               targets: &[u32],
               rust: &[u32]|
     -> (Result<callflags::Marks, String>, callflags::CallReads) {
        let code: Code = &[
            (GOOD, &[(GOOD, &[0xf8, 0xc3])]),                         // clc; ret
            (BAD, &[(BAD, &[0xf9, 0xc3])]),                           // stc; ret
            (UNDEF, &[(UNDEF, &[0xb8, 1, 0, 0, 0, 0xc3])]),           // mov eax, 1; ret
            (ENTRY_READ, &[(ENTRY_READ, &[0x83, 0xd0, 0x00, 0xc3])]), // adc eax, 0; ret
            (CALLER, caller_blocks),
        ];
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x1000, 0x1000);
        for &(pc, bytes) in code.iter().flat_map(|f| f.1) {
            state.mem.write_bytes(pc, bytes);
        }
        let (blocks, mut part) = module(code, &[], &state.module);
        part.jump_targets.insert(CALLER, targets.to_vec());
        let modes = match super::func::flag_modes(&part, &blocks, &Default::default()) {
            super::flaglive::CallFlags::Readers { entry, ret } => (entry, ret),
            _ => unreachable!(),
        };
        let mut cg = CodeGen::new(&state, false, false, false);
        cg.ir_call_flags = Some(modes.clone());
        let mut ir = Ir::default();
        for f in part.funcs.iter().filter(|f| !rust.contains(&f.entry)) {
            let r = cg.try_ir(f, &part, &blocks);
            ir.regions
                .push(r.unwrap_or_else(|e| panic!("{:x} not lowered: {e:?}", f.entry)));
        }
        let image: Vec<u8> = code.iter().flat_map(|f| f.0.to_le_bytes()).collect();
        let exports: Vec<u32> = code.iter().map(|f| f.0).collect();
        let res = callflags::marks(
            &ir,
            &part,
            &blocks,
            &image,
            &exports,
            None,
            &HashMap::new(),
            cg.ir_call_flags.as_ref(),
            &Default::default(),
        );
        (res, modes)
    };

    // CALLER: call [eax*4 + 0x10e0] (7 bytes); jc +1; ret; ret
    let call_read_cf: &[(u32, &[u8])] = &[
        (CALLER, &[0xff, 0x14, 0x85, 0xe0, 0x10, 0, 0]),
        (CALLER + 7, &[0x72, 0x01]),
        (CALLER + 9, &[0xc3]),
        (CALLER + 10, &[0xc3]),
    ];

    // 1. Accepted: GOOD and BAD both define CF.
    let (res, (_, ret_modes)) = run(call_read_cf, &[GOOD, BAD], &[]);
    let m = res.unwrap();
    assert!(m.returned.contains(&GOOD) && m.returned.contains(&BAD));
    assert!(ret_modes.contains(&GOOD) && ret_modes.contains(&BAD));
    assert_eq!(m.pointer_flag_calls, BTreeSet::from([CALLER]));
    assert_eq!(
        m.pointer_flag_resumes,
        BTreeMap::from([(CALLER + 7, CALLER)])
    );
    assert_eq!(m.pointer_returned, BTreeSet::from([GOOD, BAD]));

    // 2. Refused: target UNDEF leaves CF undefined.
    let err = run(call_read_cf, &[GOOD, UNDEF], &[]).0.unwrap_err();
    assert!(err.contains("0x1080") && err.contains("undefined"), "{err}");

    // 3. Refused: target BAD is not lowered.
    let err = run(call_read_cf, &[GOOD, BAD], &[BAD]).0.unwrap_err();
    assert!(
        err.contains("0x1070") && err.contains("didn't lower"),
        "{err}"
    );

    // 4. Refused: target ENTRY_READ reads CF at entry.
    let err = run(call_read_cf, &[GOOD, ENTRY_READ], &[]).0.unwrap_err();
    assert!(
        err.contains("0x1090") && err.contains("read at entry of a pointer-called"),
        "{err}"
    );

    // 5. Dead flags after table call: zero pointer_flag_calls / pointer_returned overhead.
    let call_dead: &[(u32, &[u8])] = &[
        (CALLER, &[0xff, 0x14, 0x85, 0xe0, 0x10, 0, 0]),
        (CALLER + 7, &[0xb8, 1, 0, 0, 0, 0xc3]),
    ];
    let m = run(call_dead, &[GOOD, BAD], &[]).0.unwrap();
    assert!(m.pointer_flag_calls.is_empty());
    assert!(m.pointer_flag_resumes.is_empty());
    assert!(m.pointer_returned.is_empty());
}
