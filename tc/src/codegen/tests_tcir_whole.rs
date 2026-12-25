//! tc --target native (deusex-web issue 2970): a function of more than func::MAX_FUNC_BLOCKS
//! blocks that the IR takes stays one function; one it refuses goes to rustc in chunks, as
//! without the option.

use super::tcir::Selection;
use super::{CodeGen, Target, func};
use crate::{EntryPoint, Gather, IP, Module, State, WindowsModule};

const START: u32 = 0x1000;
/// The second function of `large`.
const SECOND: u32 = 0x2000;
const CALLEE: u32 = 0x4000;
const TABLES: u32 = 0x5000;
const NATIVE: Option<Target> = Some(Target::Native);
/// jne over arpl ax, ax: the IR doesn't take it.
const REFUSED: &[u8] = &[0x75, 0x02, 0x63, 0xc0];

/// `code` at each address, and what tc discovers from there.
fn discover(code: &[(u32, Vec<u8>)]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: START,
            code_memory: START..0x6000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), START, 0x5000);
    state.mem.write_bytes(CALLEE, &[0xc3]);
    for (at, bytes) in code {
        state.mem.write_bytes(*at, bytes);
    }
    let starts = code.iter().map(|&(at, _)| at).filter(|&at| at < CALLEE);
    state.gather(Gather {
        entry_points: starts.map(|at| EntryPoint::Single(IP::Flat(at))).collect(),
        ..Default::default()
    });
    state
}

/// Functions at START and SECOND, one for each of `lasts`, of over 600 blocks: 150 times
/// `jne +1; inc eax`, a call to CALLEE, `jmp [table + ecx*4]` through a table of two arms, one
/// among the first 150 times, one past the jump, and 150 times more; then `last` and a ret.
fn large(lasts: &[&[u8]]) -> State {
    let mut all = Vec::new();
    for ((start, table), last) in [(START, TABLES), (SECOND, TABLES + 0x100)]
        .iter()
        .zip(lasts)
    {
        let mut code = [0x75, 0x01, 0x40].repeat(150);
        code.push(0xe8);
        code.extend((CALLEE - (start + code.len() as u32 + 4)).to_le_bytes());
        // cmp ecx, 1; ja over the jump
        code.extend([0x83, 0xf9, 0x01, 0x77, 0x07, 0xff, 0x24, 0x8d]);
        code.extend(table.to_le_bytes());
        let arms = [start + 3 * 100, start + code.len() as u32];
        code.extend([0x75, 0x01, 0x40].repeat(150));
        code.extend(*last);
        code.push(0xc3);
        all.push((*start, code));
        all.push((*table, arms.iter().flat_map(|a| a.to_le_bytes()).collect()));
    }
    discover(&all)
}

fn all() -> Selection {
    Selection {
        all: true,
        ..Default::default()
    }
}

fn entries(part: &func::Partition) -> Vec<u32> {
    part.funcs.iter().map(|f| f.entry).collect()
}

/// Each block of the function has its row in FUNCS (Partition::owner) naming a function that
/// holds it.
fn check_rows(part: &func::Partition) {
    for (b, o) in &part.owner {
        let f = part.funcs.iter().find(|f| f.entry == *o).unwrap();
        assert!(f.blocks.contains(b), "{b:#x} in {o:#x}");
    }
}

#[test]
fn a_large_ir_function_stays_whole() {
    let state = large(&[&[]]);
    let cg = CodeGen::new(&state, false, true, false);
    let part = cg.partition(Some(&all()), NATIVE, false, None);
    assert!(part.split.is_empty());
    assert_eq!(entries(&part), [START, CALLEE]);
    let f = &part.funcs[0];
    assert!(f.blocks.len() > 600, "{} blocks", f.blocks.len());
    check_rows(&part);
    // Every block is an entry of the one region, so its row can be entered: the call's return
    // address, both arms of the table.
    let r = cg.try_ir(f, &part, &state.blocks).unwrap();
    assert!(!r.split);
    let ir: Vec<u32> = r.entries.iter().map(|&(pc, _)| pc).collect();
    assert!(f.blocks.iter().all(|b| ir.contains(b)));
    assert!(super::tcir::chunk_siblings(START, &part).is_none());

    // Chunks: for no target or wasm, with TC_KEEP_FUNCS, with an explicit limit, in Rust mode,
    // and for a function TC_IR_SKIP names by its entry or by a block inside it.
    let skip = |pc| Selection {
        skip: [pc].into(),
        ..all()
    };
    let max = Some(func::MAX_FUNC_BLOCKS);
    for (k, p) in [
        cg.partition(Some(&all()), None, false, None),
        cg.partition(Some(&all()), Some(Target::Wasm), false, None),
        cg.partition(Some(&all()), NATIVE, true, None),
        cg.partition(Some(&all()), NATIVE, false, max),
        cg.partition(None, NATIVE, false, None),
        cg.partition(Some(&skip(START)), NATIVE, false, None),
        cg.partition(Some(&skip(START + 300)), NATIVE, false, None),
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(p.split.len(), 2, "{k}");
        assert!(p.split.values().all(|&e| e == START), "{k}");
        check_rows(p);
    }
}

#[test]
fn a_large_function_the_ir_refuses_is_split() {
    // The first is refused, the second taken.
    let state = large(&[REFUSED, &[]]);
    let cg = CodeGen::new(&state, false, true, false);
    let part = cg.partition(Some(&all()), NATIVE, false, None);
    check_rows(&part);
    let split = cg.partition(Some(&all()), None, false, None);
    let chunks = |p: &func::Partition, of| {
        let of_it = p
            .funcs
            .iter()
            .filter(|f| p.split.get(&f.entry) == Some(&of));
        of_it
            .map(|f| (f.entry, f.blocks.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(chunks(&part, START).len(), 2);
    assert_eq!(chunks(&part, START), chunks(&split, START));
    assert_eq!(chunks(&part, SECOND), []);
    assert_eq!(chunks(&split, SECOND).len(), 2);
    let tried: Vec<bool> = part
        .funcs
        .iter()
        .map(|f| cg.try_ir(f, &part, &state.blocks).is_ok())
        .collect();
    // The two chunks (only the one with the arpl is Rust's), SECOND, CALLEE.
    assert_eq!(tried, [true, false, true, true]);
}

/// A compact switch (func::compact_switch) is whole for any target, refused or not.
#[test]
fn a_refused_compact_switch_stays_whole() {
    // cmp ecx, 599; ja over the jump; jmp [TABLES + ecx*4]; 600 arms of a ret
    let mut code = vec![0x81, 0xf9, 0x57, 0x02, 0, 0, 0x77, 0x07, 0xff, 0x24, 0x8d];
    code.extend(TABLES.to_le_bytes());
    code.extend(REFUSED);
    let arms = START + code.len() as u32;
    code.extend([0xc3; 600]);
    let table = (0..600).flat_map(|k| (arms + k).to_le_bytes()).collect();
    let state = discover(&[(START, code), (TABLES, table)]);
    let cg = CodeGen::new(&state, false, true, false);
    for target in [None, NATIVE] {
        let part = cg.partition(Some(&all()), target, false, None);
        assert!(part.split.is_empty());
        assert_eq!(entries(&part), [START]);
        assert!(part.funcs[0].blocks.len() > 600);
        assert!(cg.try_ir(&part.funcs[0], &part, &state.blocks).is_err());
    }
}

/// tc --target wasm reaches the IR's text: the bound on nested calls, read before each call, is
/// a plain load there. The text for native is the one for every target. A crate that wasn't
/// translated for wasm doesn't build for it, and says which option it lacks.
#[test]
fn a_wasm_target_reads_shared_words_plainly() {
    // call 0x1010; inc eax; call 0x1010; ret, and a ret there
    let mut code = vec![0xe8, 0x0b, 0, 0, 0, 0x40, 0xe8, 0x05, 0, 0, 0, 0xc3];
    code.resize(0x10, 0xcc);
    code.push(0xc3);
    let state = discover(&[(START, code)]);
    let d = std::env::temp_dir().join(format!("tc-ir-target-{}", std::process::id()));
    let text = |target| {
        let mut cg = CodeGen::new(&state, false, true, false);
        let part = cg.partition(Some(&all()), target, false, None);
        let regions = part.funcs.iter();
        let ir = super::tcir::Ir {
            regions: regions
                .map(|f| cg.try_ir(f, &part, &state.blocks).unwrap())
                .collect(),
            ..Default::default()
        };
        cg.finish_ir(d.to_str().unwrap(), &ir, &part, target)
            .unwrap();
        let refusals = cg
            .buf
            .matches("#[cfg(target_arch = \"wasm32\")]\ncompile_error!(")
            .count();
        let named = cg.buf.matches("with tc --target wasm\");\n").count();
        let want = usize::from(target != Some(Target::Wasm));
        assert_eq!((refusals, named), (want, want), "{target:?}: {}", cg.buf);
        std::fs::read_to_string(d.join(format!("ir/t_{START:x}.ll"))).unwrap()
    };
    let (portable, native, wasm) = (text(None), text(NATIVE), text(Some(Target::Wasm)));
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(portable, native);
    let atomic = "load atomic volatile i32, ptr @tcir_max_depth monotonic, align 4";
    let plain = "load volatile i32, ptr @tcir_max_depth, align 4";
    let atomic_par = "load atomic i8, ptr @tcir_parallel monotonic, align 1";
    let plain_par = "load volatile i8, ptr @tcir_parallel, align 1";
    assert!(portable.contains(atomic), "{portable}");
    assert_eq!(
        portable
            .replace(atomic, plain)
            .replace(atomic_par, plain_par),
        wasm
    );
}
