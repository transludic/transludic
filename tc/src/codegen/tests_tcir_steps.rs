//! tc IR mode's interpreter steps (tcir_steps.rs; deusex-web issue 2958): which functions are
//! lowered with them, where they leave the compiled code, and what tc reports.

use super::CodeGen;
use super::kept::{LOOP, OUTSIDE, START, STEP, TAKEN};
use super::tcir_steps::{Kind, Reach, Site, Steps, list, mark_reach, stops_warning};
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

/// A flat DOS module steps instructions IR doesn't lower (R14/H516: verr and verw are stepped
/// against the DOS host's descriptor table, while unsupported ones like arpl stop), while still
/// lowering DOS-specific forms directly without a step (sldt: the DOS host's report,
/// front_dos.rs).
#[test]
fn ir_steps_in_dos_code() {
    let s = module(on(&[]), true);
    let (r, sites) = lower(&s, 0x1000).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1002, 0x100b]));
    assert_eq!(sites.len(), 2);
    assert!(sites.iter().all(|s| s.kind == Kind::Step));
    assert_eq!(stops_warning(&sites), None);
    let (r, sites) = lower(&s, 0x1020).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((traps(&r), sites), (BTreeSet::new(), Vec::new()));
}

/// Flat DOS steps both `verr` and `verw` (H516) with return entries kept after each step, while
/// leaving unsupported protected-mode instructions like `arpl` as `Kind::Stops`.
#[test]
fn flat_dos_verr_and_verw_are_stepped() {
    let mut s = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            code_memory: 0x1000..0x2000,
            entry_point: 0x1000,
            flat_dos: true,
            ..Default::default()
        }),
        ir_steps: on(&[]),
        ..Default::default()
    };
    s.mem.reserve("code".into(), 0x1000, 0x1000);
    // 1000: 0f 00 e2  verr dx
    // 1003: 0f 00 ea  verw dx
    // 1006: c3        ret
    // 1010: 63 c8     arpl ax, cx
    // 1012: c3        ret
    s.mem
        .write_bytes(0x1000, &[0x0f, 0x00, 0xe2, 0x0f, 0x00, 0xea, 0xc3]);
    s.mem.write_bytes(0x1010, &[0x63, 0xc8, 0xc3]);
    let entry = |a| EntryPoint::Single(IP::Flat(a));
    s.gather(Gather {
        entry_points: vec![entry(0x1000), entry(0x1010)],
        ..Default::default()
    });
    let (r, mut sites) = lower(&s, 0x1000).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1000, 0x1003]));
    assert_eq!(
        sites.iter().map(|s| (s.at, s.kind)).collect::<Vec<_>>(),
        [(0x1000, Kind::Step), (0x1003, Kind::Step)]
    );
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
    mark_reach(&mut sites, &s.module, &part, &s.blocks);
    assert_eq!(stops_warning(&sites), None);
    let cg = CodeGen::new(&s, false, true, false);
    let kept = cg.kept_entries(&part, &s.blocks);
    let list: Vec<_> = kept
        .list(0x1000)
        .iter()
        .map(|&a| (a, kept.why(a)))
        .collect();
    assert_eq!(
        list,
        vec![(0x1000, START | TAKEN), (0x1003, STEP), (0x1006, STEP),]
    );
    let (_, arpl_sites) = lower(&s, 0x1010).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        arpl_sites
            .iter()
            .map(|s| (s.at, s.kind))
            .collect::<Vec<_>>(),
        [(0x1010, Kind::Stops)]
    );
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
        reach: Reach::Found,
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
            "1000 1002 0f00e0 step loop found verr ax",
            "1020 1020 0f00c0 stops - found sldt eax"
        ]
    );
}

/// The function is entered again after each step and, since the interpreter goes on after one
/// while the direction flag is set, at its loop's head; at no other block but the call's return.
/// One whose instruction stops the program gets no entry for it.
#[test]
fn ir_steps_keep_the_way_back() {
    let kept = |steps| {
        let s = state(steps);
        let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
        let cg = CodeGen::new(&s, false, true, false);
        let k = cg.kept_entries(&part, &s.blocks);
        [0x1000, 0x1020, 0x1030].map(|f| {
            let list = k.list(f).iter();
            list.map(|&a| (a, k.why(a))).collect::<Vec<_>>()
        })
    };
    let entry = START | TAKEN;
    let called = START | OUTSIDE;
    let want = [
        vec![
            (0x1000, entry),
            (0x1002, LOOP),
            (0x1005, STEP),
            (0x100e, STEP),
        ],
        vec![(0x1020, called)],
        vec![(0x1030, entry)],
    ];
    assert_eq!(kept(on(&[])), want);
    let plain = [
        vec![(0x1000, entry)],
        vec![(0x1020, called)],
        vec![(0x1030, entry)],
    ];
    assert_eq!(kept(None), plain);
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

/// Data behind a call that doesn't return, taken for code (bc's yyparse calls its fatal error
/// function, and a table follows): the function is lowered whole, in the blocks it has without
/// that data, and leaves the compiled code only at the data's two instructions (the runtime
/// steps lock adc; the program would stop at arpl).
///   1000: 33 c0               xor eax, eax
///   1002: 85 c9               test ecx, ecx
///   1004: 75 06               jne 0x100c
///   1006: 40                  inc eax
///   1007: 3b c1               cmp eax, ecx
///   1009: 72 fb               jb 0x1006
///   100b: c3                  ret
///   100c: e8 1f 00 00 00      call 0x1030
///   1011: f0 10 04 01         lock adc [ecx+eax], al      (data)
///   1015: 63 c8               arpl ax, cx                 (data)
///   1017: c3                  ret                         (data)
///   1030: eb fe               jmp 0x1030
#[test]
fn ir_steps_data_behind_a_call_that_does_not_return() {
    let mut code = vec![
        0x33, 0xc0, 0x85, 0xc9, 0x75, 0x06, 0x40, 0x3b, 0xc1, 0x72, 0xfb, 0xc3, 0xe8, 0x1f, 0x00,
        0x00, 0x00,
    ];
    let module = |code: &[u8]| {
        let mut s = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                code_memory: 0x1000..0x2000,
                entry_point: 0x1000,
                ..Default::default()
            }),
            ir_steps: on(&[]),
            ..Default::default()
        };
        s.mem.reserve("code".into(), 0x1000, 0x1000);
        s.mem.write_bytes(0x1000, code);
        s.mem.write_bytes(0x1030, &[0xeb, 0xfe]);
        s.gather(Gather {
            entry_points: vec![EntryPoint::Single(IP::Flat(0x1000))],
            ..Default::default()
        });
        s
    };
    // The code alone, a ret where the data is.
    code.push(0xc3);
    let clean = module(&code);
    let (plain, sites) = lower(&clean, 0x1000).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(sites.is_empty());
    code.pop();
    code.extend([0xf0, 0x10, 0x04, 0x01, 0x63, 0xc8, 0xc3]);
    let s = module(&code);
    let (r, mut sites) = lower(&s, 0x1000).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1011, 0x1015]));
    // The real code: the same blocks, with the same operations.
    let real = |r: &ir::Region| {
        let own = r.blocks.iter().filter(|b| b.pc < 0x1011);
        own.map(|b| (b.pc, b.ops.len())).collect::<Vec<_>>()
    };
    assert_eq!(real(&r), real(&plain));
    // The entry point's calls and jumps lead to both; the build log names the one that stops.
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
    mark_reach(&mut sites, &s.module, &part, &s.blocks);
    let seen: Vec<_> = sites.iter().map(|s| (s.at, s.kind, s.reach)).collect();
    assert_eq!(
        seen,
        [
            (0x1011, Kind::Step, Reach::Direct),
            (0x1015, Kind::Stops, Reach::Direct)
        ]
    );
    let warning = stops_warning(&sites).expect("a warning");
    assert!(
        warning.contains("STOPS at 1 instructions") && warning.contains("1015 arpl"),
        "{warning}"
    );
}

/// How the translator came to a site: 0x1000 (the entry point) calls 0x1020 (sldt); nothing but
/// a relocated pointer leads to 0x1030 when that is stepped, and nothing at all without it. Only
/// sites that stop the program in code the entry point reaches are named in the build log.
#[test]
fn ir_steps_reach() {
    let mut s = state(on(&[0x1030]));
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
    let mut sites: Vec<Site> = [0x1000, 0x1020, 0x1030]
        .iter()
        .flat_map(|&f| lower(&s, f).unwrap_or_else(|e| panic!("{e:?}")).1)
        .collect();
    let reach = |s: &State, sites: &mut Vec<Site>| {
        mark_reach(sites, &s.module, &part, &s.blocks);
        sites.iter().map(|s| (s.at, s.reach)).collect::<Vec<_>>()
    };
    let direct = [
        (0x1002, Reach::Direct),
        (0x100b, Reach::Direct),
        (0x1020, Reach::Direct),
    ];
    let got = reach(&s, &mut sites);
    assert_eq!(got[..3], direct);
    assert_eq!(got[3..], [(0x1030, Reach::Found)]);
    let warning = stops_warning(&sites).expect("a warning");
    assert!(warning.contains("STOPS at 1 instructions"), "{warning}");
    if let Module::Windows(m) = &mut s.module {
        m.reloc_entries = vec![0x1030];
        m.entry_point = 0x1030;
    }
    assert_eq!(reach(&s, &mut sites)[3], (0x1030, Reach::Direct));
    // The sldt isn't reached now: nothing to warn of.
    assert_eq!(stops_warning(&sites), None);
    if let Module::Windows(m) = &mut s.module {
        m.entry_point = 0x1000;
    }
    assert_eq!(reach(&s, &mut sites)[3], (0x1030, Reach::Pointer));
}

/// An SSSE3 instruction (66 0f 38 00 c1: pshufb xmm0, xmm1), which cpuid tells programs the
/// processor lacks, is an invalid opcode where it runs, and no gap the build log names; with and
/// without tc --sse it leaves the compiled code.
#[test]
fn ir_steps_of_an_extension_cpuid_does_not_report() {
    let mut s = state(on(&[]));
    s.mem
        .write_bytes(0x1800, &[0x66, 0x0f, 0x38, 0x00, 0xc1, 0xc3]);
    s.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(0x1800))],
        ..Default::default()
    });
    let (r, mut sites) = lower(&s, 0x1800).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(traps(&r), BTreeSet::from([0x1800]));
    let want = if crate::codegen::sse() {
        Kind::NoCpu
    } else {
        Kind::NoSse
    };
    assert_eq!(sites.iter().map(|s| s.kind).collect::<Vec<_>>(), [want]);
    if let Module::Windows(m) = &mut s.module {
        m.entry_point = 0x1800;
    }
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
    mark_reach(&mut sites, &s.module, &part, &s.blocks);
    assert_eq!(sites[0].reach, Reach::Direct);
    assert_eq!(stops_warning(&sites), None);
}
