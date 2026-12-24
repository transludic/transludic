//! Kept entries (kept.rs) from discovery's address-taken set (gather/taken.rs): which blocks of
//! a function stay enterable by address, on one small program that has each case.
//!
//! ```text
//! A 401000  mov ecx, 3
//!   401005  call B                     ; loop head: only A's own branch reaches it
//!   40100a  dec ecx / jnz 401005       ; return address
//!   40100d  cmp eax, 1 / ja 401020
//!   401012  jmp [eax*4 + 401040]       ; table of two labels, recognised
//!   401020  push 401030 / pop eax / jmp 401030
//!   401028  inc eax / jmp 401030       ; label 0: only the table names it
//!   40102b  dec eax / jmp 401030       ; label 1: a word in data names it too
//!   401030  ret                        ; pushed as a value
//!   401040  dd 401028, 40102b
//! B 401100  xor eax, eax / ret
//! C 401200  test eax, eax / jz 401206  ; exported
//!   401204  inc eax / nop
//!   401206  jmp eax                    ; nothing resolves it
//! data 403000  dd 40102b
//! ```
//!
//! Where kept.rs keeps more than a short statement of the rules would, a test says so:
//! - a return address belongs to the function dispatch has for it, which needn't be the one
//!   the call is in (`reasons_cross_chunks`);
//! - every way from one chunk of a split function into another makes its target an entry: a
//!   taken branch, the side not taken, a label of a jump table (`reasons_cross_chunks`);
//! - every code address written as an immediate is taken, promoted to a function start or not
//!   (`taken_is_what_values_name`: the pushed 401030).

use std::collections::BTreeSet;

use super::func;
use super::kept::{self, Kept, Returns};
use crate::gather::{EntryPoint, Gather};
use crate::{IP, Module, State, WindowsModule};

const A: u32 = 0x401000;
const B: u32 = 0x401100;
const C: u32 = 0x401200;

/// The program, loaded as a module with relocations (`relocs`) or without.
fn program(relocs: bool) -> State {
    program_with(relocs, &[])
}

/// D 401300: call B / inc eax / ret. Nothing loops, so a resume at 401305 can finish in the
/// interpreter.
const D: (u32, &[u8]) = (0x401300, &[0xe8, 0xfb, 0xfd, 0xff, 0xff, 0x40, 0xc3]);

/// E: a loop around a call, whose return address has the loop's branch back two blocks on.
///
/// ```text
/// E 401400  mov ecx, 3
///   401405  call B
///   40140a  inc eax / test eax, eax / jz 401413   ; return address
///   40140f  dec ecx / jnz 401405
///   401412  nop
///   401413  ret
/// ```
const E: (u32, &[u8]) = (
    0x401400,
    &[
        0xb9, 3, 0, 0, 0, // mov ecx, 3
        0xe8, 0xf6, 0xfc, 0xff, 0xff, // call 401100
        0x40, 0x85, 0xc0, 0x74, 0x04, // inc eax; test eax, eax; jz 401413
        0x49, 0x75, 0xf3, // dec ecx; jnz 401405
        0x90, // nop
        0xc3, // ret
    ],
);

/// The program with more functions (start, bytes), each exported.
fn program_with(relocs: bool, more: &[(u32, &[u8])]) -> State {
    let mut state = State::default();
    let reloc_code = if relocs {
        vec![
            (0x401040, 0x401028),
            (0x401044, 0x40102b),
            (0x403000, 0x40102b),
        ]
    } else {
        Vec::new()
    };
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: A,
        code_memory: 0x401000..0x402000,
        exports: [C].into_iter().chain(more.iter().map(|f| f.0)).collect(),
        reloc_entries: if relocs { vec![0x40102b] } else { Vec::new() },
        reloc_pointers: if relocs {
            vec![0x401028, 0x40102b]
        } else {
            Vec::new()
        },
        reloc_code,
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);
    state.mem.reserve("data".into(), 0x403000, 0x1000);
    state.mem.write_bytes(0x401000, &[0xcc; 0x300]);
    let a: &[(u32, &[u8])] = &[
        (0x401000, &[0xb9, 3, 0, 0, 0]),                      // mov ecx, 3
        (0x401005, &[0xe8, 0xf6, 0, 0, 0]),                   // call 401100
        (0x40100a, &[0x49, 0x75, 0xf8]),                      // dec ecx; jnz 401005
        (0x40100d, &[0x83, 0xf8, 0x01, 0x77, 0x0e]),          // cmp eax, 1; ja 401020
        (0x401012, &[0xff, 0x24, 0x85, 0x40, 0x10, 0x40, 0]), // jmp [eax*4+401040]
        (0x401020, &[0x68, 0x30, 0x10, 0x40, 0, 0x58, 0xeb, 0x08]), // push 401030; pop eax; jmp
        (0x401028, &[0x40, 0xeb, 0x05]),                      // inc eax; jmp 401030
        (0x40102b, &[0x48, 0xeb, 0x02]),                      // dec eax; jmp 401030
        (0x401030, &[0xc3]),                                  // ret
        (0x401100, &[0x31, 0xc0, 0xc3]),                      // xor eax, eax; ret
        (0x401200, &[0x85, 0xc0, 0x74, 0x02]),                // test eax, eax; jz 401206
        (0x401204, &[0x40, 0x90]),                            // inc eax; nop
        (0x401206, &[0xff, 0xe0]),                            // jmp eax
    ];
    for (at, bytes) in a.iter().chain(more) {
        state.mem.write_bytes(*at, bytes);
    }
    state.mem.write::<u32>(0x401040, 0x401028);
    state.mem.write::<u32>(0x401044, 0x40102b);
    state.mem.write::<u32>(0x401048, 0);
    state.mem.write::<u32>(0x403000, 0x40102b);
    // As main.rs seeds discovery: exports and code pointers stored in data as entry points,
    // code pointers stored in code as candidates.
    let Module::Windows(m) = &state.module else {
        unreachable!()
    };
    let entry_points = m
        .exports
        .iter()
        .chain(&m.reloc_entries)
        .map(|&a| EntryPoint::Single(IP::Flat(a)))
        .collect();
    let candidates = m.reloc_pointers.clone();
    state.gather(Gather {
        scan_memory: !relocs,
        entry_points,
        candidates,
        ..Default::default()
    });
    state
}

fn kept_of(state: &State, limit: Option<usize>) -> (func::Partition, Kept) {
    kept_with(state, limit, Returns::All)
}

fn kept_with(state: &State, limit: Option<usize>, returns: Returns) -> (func::Partition, Kept) {
    let part = func::partition_selected(
        &state.blocks,
        &state.jump_targets,
        A,
        &state.entries,
        |_| false,
        limit,
    );
    let kept = Kept::new(
        &part,
        &state.blocks,
        &state.taken,
        &state.resolved_indirect,
        returns,
        &|ins, k| ins[k].iced.mnemonic() == iced_x86::Mnemonic::Int3,
    );
    (part, kept)
}

/// A function that can be left in the interpreter keeps an entry in each of its loops.
#[test]
fn loops_of_a_function_with_a_trap() {
    // xor eax, eax; l: inc eax; m: dec ecx; jnz m; dec edx; jnz l; test eax, eax; jz e;
    // int3 (or nop); e: ret
    let code = |trap: u8| {
        vec![
            0x31, 0xc0, 0x40, 0x49, 0x75, 0xfd, 0x4a, 0x75, 0xf9, 0x85, 0xc0, 0x74, 0x01, trap,
            0xc3,
        ]
    };
    const F: u32 = 0x401500;
    for (trap, list) in [(0x90, vec![F]), (0xcc, vec![F, F + 2, F + 3])] {
        let code = code(trap);
        let state = program_with(true, &[(F, &code)]);
        let (_, k) = kept_of(&state, None);
        assert_eq!(k.list(F), list, "{trap:x}");
        assert_eq!(k.stats.loops, list.len() - 1);
        if trap == 0xcc {
            assert_eq!(k.why(F + 2), kept::LOOP);
        }
    }
}

/// The address-taken set: what is written down as a value outside recognised jump tables,
/// from relocations or, without them, from the memory scan.
#[test]
fn taken_is_what_values_name() {
    for relocs in [true, false] {
        let state = program(relocs);
        assert_eq!(
            state.jump_targets.get(&0x401012),
            Some(&vec![0x401028, 0x40102b]),
            "the switch's table is recognised (relocs {relocs})"
        );
        // The start, label 1 (the word in data), the pushed address, the export. Not label 0,
        // whose only name is its table word, and not B: a direct call's target.
        assert_eq!(state.taken, [A, 0x40102b, 0x401030, C], "relocs {relocs}");
    }
}

/// A code address is taken whichever instruction carries it, with no relocation, no scan and
/// no --scan-immediates to point it out. A branch's target and a switch's label aren't.
#[test]
fn taken_whatever_carries_it() {
    const F: u32 = 0x401500;
    const T: u32 = F + 0x40;
    let at = T.to_le_bytes();
    let with = |head: &[u8], tail: &[u8]| [head, &at, tail].concat();
    let carriers: [(&str, Vec<u8>, bool); 9] = [
        ("push", with(&[0x68], &[]), true),
        ("mov eax", with(&[0xb8], &[]), true),
        ("mov [esp+4]", with(&[0xc7, 0x44, 0x24, 0x04], &[]), true),
        ("mov [ecx]", with(&[0xc7, 0x01], &[]), true),
        ("add eax", with(&[0x05], &[]), true),
        ("cmp ecx", with(&[0x81, 0xf9], &[]), true),
        ("lea eax, [T]", with(&[0x8d, 0x05], &[]), true),
        ("lea eax, [ecx*4+T]", with(&[0x8d, 0x04, 0x8d], &[]), true),
        ("jz", vec![0x0f, 0x84, 0x3a, 0, 0, 0], false),
    ];
    for (name, mut code, taken) in carriers {
        // The carrier; jz T (T is a block); ret. T: ret.
        let next = code.len() as u32 + 6;
        code.extend([0x0f, 0x84]);
        code.extend((0x40 - next).to_le_bytes());
        code.push(0xc3);
        code.resize(0x40, 0xcc);
        code.push(0xc3);
        let state = program_with(true, &[(F, &code)]);
        assert!(state.blocks.contains_key(&T), "{name}");
        assert_eq!(state.taken.contains(&T), taken, "{name}");
    }
}

#[test]
fn lists_per_function() {
    for relocs in [true, false] {
        let state = program(relocs);
        let (part, k) = kept_of(&state, None);
        let entries: Vec<u32> = part.funcs.iter().map(|f| f.entry).collect();
        assert_eq!(entries, [A, B, C]);
        // A: its start, the return address of its call, and the two blocks a value names. The
        // loop head, the switch and label 0 are reached by A's own branches only.
        assert_eq!(k.list(A), [A, 0x40100a, 0x40102b, 0x401030]);
        assert_eq!(k.mid(A).count(), 3);
        // B is entered at its start only: no second copy.
        assert_eq!(k.list(B), [B]);
        assert_eq!(k.mid(B).count(), 0);
        // C's indirect jump may land on any of its blocks.
        assert_eq!(k.list(C), [C, 0x401204, 0x401206]);
        let s = k.stats;
        assert_eq!((s.funcs, s.blocks, s.kept), (3, 13, 8));
        assert_eq!((s.start, s.returns, s.taken), (3, 1, 4));
        assert_eq!((s.whole_funcs, s.whole_only, s.single), (1, 2, 1));
        // B: a call from another function names it.
        assert_eq!(s.outside, 1);
        for pc in [A, 0x40100a, 0x40102b, 0x401030, B, C, 0x401206] {
            assert_eq!(k.need(&part, pc), Ok(()), "{pc:x}");
        }
        // Not translated code: dispatch's business.
        assert_eq!(k.need(&part, 0x500000), Ok(()));
        for pc in [0x401005, 0x40100d, 0x401012, 0x401020, 0x401028] {
            assert!(!k.keeps(pc), "{pc:x}");
            let e = k.need(&part, pc).unwrap_err();
            assert!(
                e.contains("401000") && e.contains("not entered there"),
                "{e}"
            );
        }
    }
}

/// A backend's list for a function must hold all of K; it may hold more.
#[test]
fn backend_list_is_checked() {
    let state = program(true);
    let (_, k) = kept_of(&state, None);
    let mut cases: BTreeSet<u32> = k.list(A).iter().copied().collect();
    cases.insert(0x401005);
    assert_eq!(k.need_all(A, &cases), Ok(()));
    cases.remove(&0x40100a);
    let e = k.need_all(A, &cases).unwrap_err();
    assert!(e.contains("0x401000") && e.contains("0x40100a"), "{e}");
}

/// A function split into chunks: a branch from one chunk to another leaves through dispatch,
/// so its target is an entry of the chunk that owns it.
#[test]
fn chunk_jumps_are_entries() {
    for (limit, crossed) in [(2, true), (3, false)] {
        chunks_of(limit, crossed);
    }
}

/// `crossed`: the loop's branch back goes from one chunk to another.
fn chunks_of(limit: usize, crossed: bool) {
    let state = program(true);
    let (part, k) = kept_of(&state, Some(limit));
    assert!(part.split.values().any(|&f| f == A), "A is split");
    let mut crossing = 0;
    for f in &part.funcs {
        for &b in &f.blocks {
            let ins = func::instrs(&state.blocks[&b]).unwrap();
            let (succ, _) = func::edges(ins, &part.jump_targets);
            for t in succ {
                if !f.blocks.contains(&t) {
                    crossing += 1;
                    assert_eq!(k.need(&part, t), Ok(()), "{b:x} -> {t:x}");
                }
            }
        }
    }
    assert!(crossing >= 2, "{crossing} branches cross chunks");
    // The loop head is an entry when the branch back comes from another chunk. In chunks of
    // three the whole loop is in the first one, with the block before it.
    assert_eq!(part.owner[&0x401005] != part.owner[&0x40100a], crossed);
    assert_eq!(k.keeps(0x401005), crossed);
    // Every list is its function's own blocks, sorted, with the start among them.
    for f in &part.funcs {
        let l = k.list(f.entry);
        assert!(l.contains(&f.entry) && l.is_sorted());
        assert!(l.iter().all(|a| part.owner[a] == f.entry));
    }
}

/// With no interpreter to run a dropped pc in, every block stays an entry.
#[test]
fn every_block_when_nothing_may_be_dropped() {
    let state = program(true);
    let (part, _) = kept_of(&state, None);
    let k = Kept::every(&part);
    assert_eq!(k.stats.kept, k.stats.blocks);
    assert_eq!(k.list(A).len(), 9);
    assert!(part.owner.keys().all(|&a| k.need(&part, a).is_ok()));
}

/// kept.map lists each function with its kept blocks and why.
#[test]
fn map_file() {
    let state = program(true);
    let (part, k) = kept_of(&state, None);
    let dir = std::env::temp_dir().join(format!("tc-kept-map-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    k.write(dir.to_str().unwrap(), &part).unwrap();
    let text = std::fs::read_to_string(dir.join("kept.map")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    // An `e`: no cycle of the function can be reached from the block.
    let want = "# theseus kept entries 1\n\
                F 0x401000 9 4\nk 0x401000 st\nk 0x40100a r\nk 0x40102b te\nk 0x401030 te\n\
                F 0x401100 1 1\nk 0x401100 soe\n\
                F 0x401200 3 3\nk 0x401200 stwe\nk 0x401204 we\nk 0x401206 we\n";
    assert_eq!(text, want);
    assert_eq!(kept::START | kept::TAKEN, 9);
}

/// Return addresses are entries by policy. A's one is inside its loop, so it stays wherever
/// a loop counts; one in straight-line code is dropped then (D below).
#[test]
fn return_addresses_by_policy() {
    let state = program_with(true, &[D]);
    let lists = |r: Returns| {
        let (_, k) = kept_with(&state, None, r);
        (k.list(A).to_vec(), k.list(0x401300).to_vec(), k.stats)
    };
    let (a, d, s) = lists(Returns::All);
    assert_eq!(a, [A, 0x40100a, 0x40102b, 0x401030]);
    assert_eq!(d, [D.0, 0x401305]);
    // A has a loop; C's blocks only lead to its unresolved jump; B and D are straight-line.
    assert_eq!(s.loop_funcs, 1);
    // (kept blocks, functions entered anywhere but their start). All: A, C and D are. With
    // loops counting, D is entered at its start only. With none, A still is entered at the
    // two blocks a value names.
    assert_eq!(s.by_returns, [(10, 3), (9, 2), (9, 2), (8, 2)]);
    // D's return address has `inc eax; ret` after it.
    assert_eq!((s.tail_max, s.tail_total), (2, 2));
    for r in [Returns::LoopFuncs, Returns::BeforeLoops] {
        let (a, d, s2) = lists(r);
        assert_eq!(a, [A, 0x40100a, 0x40102b, 0x401030], "{r:?}");
        assert_eq!(d, [0x401300], "{r:?}");
        assert_eq!(s2.by_returns, s.by_returns);
    }
    let (a, d, _) = lists(Returns::None);
    assert_eq!(a, [A, 0x40102b, 0x401030]);
    assert_eq!(d, [0x401300]);
    // The dropped ones are named in the map, so a tool can tell them from blocks nothing
    // enters.
    let (part, k) = kept_with(&state, None, Returns::BeforeLoops);
    assert!(!k.keeps(0x401305) && k.need(&part, 0x401305).is_err());
    let dir = std::env::temp_dir().join(format!("tc-kept-map-d-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    k.write(dir.to_str().unwrap(), &part).unwrap();
    let text = std::fs::read_to_string(dir.join("kept.map")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let want = "F 0x401300 2 1\nk 0x401300 ste\nd 0x401305 re\n";
    assert!(text.contains(want), "{text}");
}

/// Reasons are found over all functions and then given to the function dispatch has for the
/// block. Split into chunks of two blocks, A's call (in the chunk of its start) returns to a
/// block that begins the next chunk, and every way from one chunk into another makes its
/// target an entry there.
#[test]
fn reasons_cross_chunks() {
    let state = program(true);
    let (part, k) = kept_of(&state, Some(2));
    let chunk = |b: u32| part.owner[&b];
    // The call at 401005 and its return address are in different chunks.
    assert_eq!((chunk(0x401005), chunk(0x40100a)), (A, 0x40100a));
    assert_ne!(k.why(0x40100a) & kept::RETURN, 0);
    assert!(k.list(0x40100a).contains(&0x40100a) && !k.list(A).contains(&0x40100a));
    // A taken branch into the middle of another chunk: the loop's branch back, and `ja`.
    for (from, to) in [(0x40100a, 0x401005), (0x40100d, 0x401020)] {
        assert_ne!(chunk(from), chunk(to));
        assert_ne!(chunk(to), to, "{to:x} is not what its chunk starts with");
        assert_eq!(k.why(to), kept::OUTSIDE, "{from:x} -> {to:x}");
    }
    // The side not taken (`ja` at 40100d falls into the switch's block, the next chunk) and a
    // label of the jump table (label 1, in a later chunk than the switch).
    assert_ne!(chunk(0x40100d), chunk(0x401012));
    assert_ne!(k.why(0x401012) & kept::OUTSIDE, 0);
    assert_ne!(chunk(0x401012), chunk(0x40102b));
    assert_eq!(k.why(0x40102b), kept::OUTSIDE | kept::TAKEN);
    // Whole, only the return address and the two named blocks were entries (lists_per_function).
    let (_, whole) = kept_of(&state, None);
    assert_eq!(
        whole.why(0x401005) | whole.why(0x401020) | whole.why(0x401012),
        0
    );
}

/// "A cycle can be reached from it" looks at the whole function. Split in two, E has its call
/// and the return address in the first chunk and the loop's branch back in the second: no
/// chunk has a cycle of its own, and the return address still stays an entry.
#[test]
fn cycles_through_sibling_chunks() {
    let state = program_with(true, &[E]);
    let (part, k) = kept_with(&state, Some(3), Returns::BeforeLoops);
    assert_eq!(part.split.get(&0x40140f), Some(&E.0), "E is split in two");
    assert_eq!(part.owner[&0x40140a], E.0);
    // Its start, the call (the second chunk branches back to it), the return address.
    assert_eq!(k.list(E.0), [E.0, 0x401405, 0x40140a]);
    assert_eq!(k.why(0x40140a), kept::RETURN);
    // The second chunk: its start (the first falls into it) and the `ret` the first jumps to.
    assert_eq!(k.list(0x40140f), [0x40140f, 0x401413]);
    assert_eq!(
        k.stats.loop_funcs, 2,
        "A and E; a split function counts once"
    );
    // Whole, the same holds; with no return address kept it goes.
    let (_, whole) = kept_with(&state, None, Returns::BeforeLoops);
    assert_eq!(whole.list(E.0), [E.0, 0x40140a]);
    let (_, none) = kept_with(&state, Some(3), Returns::None);
    assert_eq!(none.list(E.0), [E.0, 0x401405]);
}

/// Code that names a block the lists leave out: the build stops with the address.
#[test]
fn a_gap_in_the_rules_stops_the_build() {
    let dir = std::env::temp_dir().join(format!("tc-kept-gap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // B: jmp to A's return address, which is an entry, then to its loop head, which isn't.
    for (to, fails) in [(0x40100au32, false), (0x401005, true)] {
        let mut state = program(true);
        let (part, kept) = kept_of(&state, None);
        let b = part.funcs.iter().find(|f| f.entry == B).unwrap();
        let mut code = vec![0xe9];
        code.extend(to.wrapping_sub(B + 5).to_le_bytes());
        let iced = iced_x86::Decoder::with_ip(32, &code, B as u64, 0).decode();
        let ty = crate::BlockType::Instrs(vec![crate::Instr {
            ip: IP::Flat(B),
            iced,
            hint: None,
        }]);
        state.blocks.insert(B, crate::Block { name: None, ty });
        let mut cg = super::CodeGen::new(&state, false, false, false);
        cg.kept = Some(kept);
        let r = cg.try_ir(b, &part, &state.blocks);
        let ir = super::tcir::Ir {
            regions: vec![r.unwrap_or_else(|e| panic!("not lowered: {e:?}"))],
            ..Default::default()
        };
        let done = cg.finish_ir(dir.to_str().unwrap(), &ir, &part);
        match done {
            Ok(()) => assert!(!fails, "{to:x}"),
            Err(e) => assert!(fails && format!("{e}").contains("0x401005"), "{to:x}: {e}"),
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
