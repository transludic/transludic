//! tc IR mode's interpreter steps (tcir_steps.rs; deusex-web issue 2958): which functions are
//! lowered with them, where they leave the compiled code, and what tc reports.

use super::CodeGen;
use super::tcir_steps::{Kind, Site, Steps, list};
use crate::gather::{EntryPoint, Gather, IP};
use crate::{Module, State, WindowsModule, ir};
use std::collections::BTreeSet;

/// A function whose loop has an instruction the IR doesn't lower and the runtime steps (verr),
/// and one with an instruction neither takes (sldt), by their encodings:
///   1000: 33 c9               xor ecx, ecx
///   1002: 0f 00 e0            verr ax
///   1005: 75 01               jne 0x1008
///   1007: 41                  inc ecx
///   1008: 4a                  dec edx
///   1009: 75 f7               jne 0x1002
///   100b: 0f 00 e1            verr cx
///   100e: e8 0d 00 00 00      call 0x1020
///   1013: c3                  ret
///   1020: 0f 00 c0            sldt eax
///   1023: 83 c0 01            add eax, 1
///   1026: c3                  ret
///   1030: 83 c0 02            add eax, 2
///   1033: c3                  ret
fn state(steps: Option<Steps>) -> State {
    module(steps, false)
}

fn module(steps: Option<Steps>, flat_dos: bool) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            code_memory: 0x1000..0x2000,
            entry_point: 0x1000,
            flat_dos,
            ..Default::default()
        }),
        ir_steps: steps,
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    state.mem.write_bytes(
        0x1000,
        &[
            0x33, 0xc9, 0x0f, 0x00, 0xe0, 0x75, 0x01, 0x41, 0x4a, 0x75, 0xf7, 0x0f, 0x00, 0xe1,
            0xe8, 0x0d, 0x00, 0x00, 0x00, 0xc3,
        ],
    );
    let sldt = [0x0f, 0x00, 0xc0, 0x83, 0xc0, 0x01, 0xc3];
    state.mem.write_bytes(0x1020, &sldt);
    state.mem.write_bytes(0x1030, &[0x83, 0xc0, 0x02, 0xc3]);
    let entry = |a| EntryPoint::Single(IP::Flat(a));
    state.gather(Gather {
        entry_points: vec![entry(0x1000), entry(0x1030)],
        ..Default::default()
    });
    state
}

/// What try_ir says of the function at `entry`.
fn lower(state: &State, entry: u32) -> Result<(ir::Region, Vec<Site>), (&'static str, u32)> {
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let f = part.funcs.iter().find(|f| f.entry == entry);
    let f = f.unwrap_or_else(|| panic!("no function {entry:#x}"));
    let cg = CodeGen::new(state, false, true, false);
    match cg.try_ir(f, &part, &state.blocks) {
        Ok(r) => Ok((r, cg.step_sites(f, &part, &state.blocks))),
        Err((why, at)) => Err((why, at.map_or(0, |a| a.0))),
    }
}

/// Where `r` leaves for a step.
fn traps(r: &ir::Region) -> BTreeSet<u32> {
    let mut v = BTreeSet::new();
    for op in r.blocks.iter().flat_map(|b| &b.ops) {
        if let ir::Op::Br(ir::Target::Out(e)) = op
            && e.kind == ir::EXIT_TRAP
        {
            v.insert(e.at);
        }
    }
    v
}

fn on(forced: &[u32]) -> Option<Steps> {
    Some(Steps {
        forced: forced.iter().copied().collect(),
    })
}

/// A DOS program's code gets no step: its functions are refused, for the instruction.
#[test]
fn ir_steps_none_in_dos_code() {
    let s = module(on(&[]), true);
    assert_eq!(lower(&s, 0x1000).err(), Some(("unsupported", 0x1002)));
    assert_eq!(lower(&s, 0x1020).err(), Some(("unsupported", 0x1020)));
}

/// Both are lowered: out of the compiled code at each such instruction, and in again after it.
/// tc says which one is in a loop, and which would stop the program.
#[test]
fn ir_steps_lower_the_function() {
    let s = state(on(&[]));
    let (r, sites) = lower(&s, 0x1000).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1002, 0x100b]));
    let entries: BTreeSet<u32> = r.entries.iter().map(|e| e.0).collect();
    // The branch targets, the code after a branch or a call, and 0x1005 and 0x100e, after the
    // steps.
    let want = [
        0x1000, 0x1002, 0x1005, 0x1007, 0x1008, 0x100b, 0x100e, 0x1013,
    ];
    assert_eq!(entries, BTreeSet::from(want));
    let site = |func, at, text: &str, bytes: &[u8], kind, in_loop| Site {
        func,
        at,
        text: text.into(),
        bytes: bytes.to_vec(),
        kind,
        in_loop,
    };
    let verrs = [
        site(
            0x1000,
            0x1002,
            "verr ax",
            &[0x0f, 0x00, 0xe0],
            Kind::Step,
            true,
        ),
        site(
            0x1000,
            0x100b,
            "verr cx",
            &[0x0f, 0x00, 0xe1],
            Kind::Step,
            false,
        ),
    ];
    assert_eq!(sites, verrs);
    let (r, sites) = lower(&s, 0x1020).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1020]));
    let sldt = site(
        0x1020,
        0x1020,
        "sldt eax",
        &[0x0f, 0x00, 0xc0],
        Kind::Stops,
        false,
    );
    assert_eq!(sites, [sldt.clone()]);
    let text = list(&[verrs[0].clone(), sldt]);
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        lines,
        [
            "1000 1002 0f00e0 step loop verr ax",
            "1020 1020 0f00c0 stops - sldt eax"
        ]
    );
}

/// A function without such an instruction is lowered to the same IR as without steps, though
/// the module has some.
#[test]
fn ir_steps_leave_the_others_alone() {
    let text = |steps| {
        let s = state(steps);
        let (r, sites) = lower(&s, 0x1030).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(sites.is_empty());
        format!("{r:?}")
    };
    let plain = text(None);
    assert_eq!(text(on(&[])), plain);
    assert_eq!(text(on(&[0x1007])), plain);
}

/// TC_IR_STEP: instructions the IR lowers are stepped where asked, the function's first one
/// and one in the middle of a block.
#[test]
fn ir_steps_forced() {
    let s = state(on(&[0x1030]));
    let (r, sites) = lower(&s, 0x1030).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1030]));
    let at: Vec<_> = sites.iter().map(|s| (s.at, s.kind)).collect();
    assert_eq!(at, [(0x1030, Kind::Forced)]);
    let s = state(on(&[0x1023]));
    let (r, _) = lower(&s, 0x1020).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1020, 0x1023]));
}

/// A step whose block discovery didn't end (asked for after it) would come back to an address
/// without compiled code: the function stays in Rust mode.
#[test]
fn ir_steps_need_the_split() {
    let mut s = state(None);
    s.ir_steps = on(&[]);
    assert_eq!(
        lower(&s, 0x1000).err(),
        Some(("step inside a block", 0x1002))
    );
}
