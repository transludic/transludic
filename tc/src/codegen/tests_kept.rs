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
use super::kept::{self, Kept};
use crate::gather::{EntryPoint, Gather};
use crate::{IP, Module, State, WindowsModule};

const A: u32 = 0x401000;
const B: u32 = 0x401100;
const C: u32 = 0x401200;

/// The program, loaded as a module with relocations (`relocs`) or without.
fn program(relocs: bool) -> State {
    program_with(relocs, &[])
}

/// D 401300: call B / inc eax / ret.
const D: (u32, &[u8]) = (0x401300, &[0xe8, 0xfb, 0xfd, 0xff, 0xff, 0x40, 0xc3]);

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

pub(super) fn kept_of(state: &State, limit: Option<usize>) -> (func::Partition, Kept) {
    kept_with(state, limit, true)
}

fn kept_with(state: &State, limit: Option<usize>, returns: bool) -> (func::Partition, Kept) {
    let cg = super::CodeGen::new(state, false, false, false);
    let part = cg.partition(false, None, limit);
    let kept = Kept::new(
        &part,
        &state.blocks,
        &state.taken,
        &state.resolved_indirect,
        returns,
        &|ins, k| match ins[k].iced.mnemonic() {
            iced_x86::Mnemonic::Int3 => kept::Leaves::Interpreter,
            _ => kept::Leaves::No,
        },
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

/// The words of a table a call reads are functions' addresses, not a switch's labels: one that
/// other code also jumps to, so that it lies inside that code's function, stays an entry. The
/// same table read by a jmp is a switch in one function, entered at its start only.
#[test]
fn a_called_tables_functions_are_taken() {
    const F: u32 = 0x401500;
    const J: u32 = F + 0x30;
    const H: u32 = F + 0x38;
    // F: call [eax*4+F+20] (/2; jmp: /4); ret. J: mov ecx, 1; jmp H. H: inc eax; ret.
    let code = |modrm: u8| {
        let mut c = vec![0xff, modrm, 0x85];
        c.extend((F + 0x20).to_le_bytes());
        c.push(0xc3);
        c.resize(0x20, 0xcc);
        c.extend([J, H, 0].map(u32::to_le_bytes).concat());
        c.resize(0x30, 0xcc);
        c.extend([0xb9, 1, 0, 0, 0, 0xeb, 0x01, 0xcc, 0x40, 0xc3]);
        c
    };
    // With relocations and without: neither lists the table here, the call alone names them.
    for relocs in [true, false] {
        let state = program_with(relocs, &[(F, &code(0x14))]);
        assert_eq!(state.jump_targets.get(&F), Some(&vec![J, H]));
        let (_, k) = kept_of(&state, None);
        assert_eq!(k.list(J), [J, H], "relocs {relocs}");
        assert_eq!(k.why(H), kept::TAKEN);

        let state = program_with(relocs, &[(F, &code(0x24))]);
        let (_, k) = kept_of(&state, None);
        assert_eq!(k.list(F), [F], "relocs {relocs}");
        assert_eq!((k.why(J), k.why(H)), (0, 0));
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
    let want = "# theseus kept entries 1\n\
                F 0x401000 9 4\nk 0x401000 st\nk 0x40100a r\nk 0x40102b t\nk 0x401030 t\n\
                F 0x401100 1 1\nk 0x401100 so\n\
                F 0x401200 3 3\nk 0x401200 stw\nk 0x401204 w\nk 0x401206 w\n";
    assert_eq!(text, want);
    assert_eq!(kept::START | kept::TAKEN, 9);
}

/// Without return addresses, a function keeps what has another reason: A the two blocks a
/// value names, D its start.
#[test]
fn without_return_addresses() {
    let state = program_with(true, &[D]);
    let (_, k) = kept_with(&state, None, true);
    assert_eq!(k.list(A), [A, 0x40100a, 0x40102b, 0x401030]);
    assert_eq!(k.list(D.0), [D.0, 0x401305]);
    let (part, k) = kept_with(&state, None, false);
    assert_eq!(k.list(A), [A, 0x40102b, 0x401030]);
    assert_eq!(k.list(D.0), [D.0]);
    assert!(!k.keeps(0x401305) && k.need(&part, 0x401305).is_err());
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
        let done = cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None);
        match done {
            Ok(()) => assert!(!fails, "{to:x}"),
            Err(e) => assert!(fails && format!("{e}").contains("0x401005"), "{to:x}: {e}"),
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The same for an address that only a pushed return names (`push T; ret`): no call or jump of
/// B's leads there, so what the module says it hands out is all the build has. The portable
/// form is checked against a list that has T, so it is the register form's word that counts.
#[test]
fn a_pushed_return_to_a_block_the_lists_leave_out_stops_the_build() {
    let dir = std::env::temp_dir().join(format!("tc-kept-push-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A's return address, which is an entry, and its loop head, which isn't.
    for (to, fails) in [(0x40100au32, false), (0x401005, true)] {
        let mut state = program(true);
        let (part, kept) = kept_of(&state, None);
        assert_eq!(kept.keeps(to), !fails);
        state.taken.push(to);
        state.taken.sort();
        let (_, wider) = kept_of(&state, None);
        assert!(wider.keeps(to));
        let b = part.funcs.iter().find(|f| f.entry == B).unwrap();
        let mut code = vec![0x68];
        code.extend(to.to_le_bytes());
        code.push(0xc3);
        let mut decoder = iced_x86::Decoder::with_ip(32, &code, B as u64, 0);
        let instrs = decoder
            .iter()
            .map(|iced| crate::Instr {
                ip: IP::Flat(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        let ty = crate::BlockType::Instrs(instrs);
        state.blocks.insert(B, crate::Block { name: None, ty });
        let mut cg = super::CodeGen::new(&state, false, false, false);
        cg.kept = Some(kept);
        cg.wasm_kept = Some(wider);
        let r = cg.try_ir(b, &part, &state.blocks);
        let ir = super::tcir::Ir {
            regions: vec![r.unwrap_or_else(|e| panic!("not lowered: {e:?}"))],
            ..Default::default()
        };
        match cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None) {
            Ok(()) => assert!(!fails, "{to:x}"),
            Err(e) => assert!(
                fails && format!("{e}").contains("0x401005 is handed to function 0x401000"),
                "{to:x}: {e}"
            ),
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Code in a data section that lies between two code sections (Module::in_data_section).
/// What a direct call leads to there is a function like any other: lowered, called by its
/// address, and entered at its start and where a stored word names a block of it, so none of
/// it is left to the interpreter. A stored word alone makes no code there.
///
/// ```text
///   401000  call 402000
///   401005  ret
///   402000  xor eax, eax               ; .rdata
///   402002  inc eax / dec ecx / jnz 402002
///   402006  ret
///   402100  xor eax, eax / ret         ; only the word at 404004 names it
/// data 404000  dd 402002, 402100
/// ```
#[test]
fn a_direct_call_into_a_data_section_calls_a_kept_function() {
    use crate::ir;
    const F: u32 = 0x402000;
    for relocs in [true, false] {
        let words = [(0x404000, F + 2), (0x404004, F + 0x100)];
        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x400000,
            entry_point: A,
            code_memory: 0x401000..0x404000,
            data_in_code: std::iter::once(0x402000..0x403000).collect(),
            reloc_code: if relocs { words.to_vec() } else { Vec::new() },
            ..Default::default()
        });
        for (name, at) in [("code", A), ("rdata", F), ("code2", 0x403000)] {
            state.mem.reserve(name.into(), at, 0x1000);
        }
        state.mem.reserve("data".into(), 0x404000, 0x1000);
        state
            .mem
            .write_bytes(A, &[0xe8, 0xfb, 0x0f, 0x00, 0x00, 0xc3]);
        state
            .mem
            .write_bytes(F, &[0x31, 0xc0, 0x40, 0x49, 0x75, 0xfc, 0xc3]);
        state.mem.write_bytes(F + 0x100, &[0x31, 0xc0, 0xc3]);
        for (at, v) in words {
            state.mem.write::<u32>(at, v);
        }
        state.gather(Gather {
            scan_memory: !relocs,
            entry_points: vec![EntryPoint::Single(IP::Flat(A))],
            ..Default::default()
        });
        let blocks: BTreeSet<u32> = state.blocks.keys().copied().collect();
        assert_eq!(blocks, [A, A + 5, F, F + 2, F + 6].into(), "{relocs}");

        let (part, kept) = kept_of(&state, None);
        let funcs: BTreeSet<u32> = part.funcs.iter().map(|f| f.entry).collect();
        assert_eq!(funcs, [A, F].into(), "{relocs}");
        assert_eq!(kept.list(F), [F, F + 2], "{relocs}");
        assert_eq!(kept.why(F + 2), kept::TAKEN, "{relocs}");

        let cg = super::CodeGen::new(&state, false, false, false);
        let lowered = |entry: u32| {
            let f = part.funcs.iter().find(|f| f.entry == entry).unwrap();
            cg.try_ir(f, &part, &state.blocks)
                .unwrap_or_else(|e| panic!("{entry:x} not lowered: {e:?}"))
        };
        lowered(F);
        let caller = lowered(A);
        let calls: Vec<_> = (caller.blocks.iter())
            .flat_map(|b| b.ops.iter().map(move |op| (b, op)))
            .filter_map(|(b, op)| match op {
                ir::Op::Call(c) => Some((&b.ops[c.exit.pc as usize], c.exit.next)),
                _ => None,
            })
            .collect();
        assert_eq!(calls, [(&ir::Op::Const(F), A + 5)], "{relocs}");
    }
}

/// Code-Size Step 7B: with `returns = false` (`X86_64.resumes_at_returns == false`), ordinary
/// return addresses are dropped, while `_setjmp*` import calls (`SETJMP`), dataflow-proved
/// linked-in `setjmp` (`add_return_sites`), and stack-switch callees keep their return entries.
#[test]
fn setjmp_and_stack_switch_returns_kept_without_ordinary_returns() {
    assert!(!crate::calls::X86_64.resumes_at_returns);
    assert!(!crate::calls::ARM64.resumes_at_returns);
    assert!(crate::calls::X86_64_CHECKED.resumes_at_returns);

    let mut state = program_with(true, &[D]);
    // Add a direct call to a linked-in callee D inside A (already calls B at 0x401005 -> ret 0x40100a).
    let (part, mut k) = kept_with(&state, None, false);
    // Ordinary return addresses 0x40100a (in A) and 0x401305 (in D) are dropped.
    assert!(!k.keeps(0x40100a));
    assert!(!k.keeps(0x401305));
    // Marking B as a proved linked-in setjmp keeps its call return site 0x40100a (and D's 0x401305).
    let added = k.add_return_sites(&part, &state.blocks, &BTreeSet::from([B]), kept::SETJMP);
    assert_eq!(added, 2);
    assert_eq!(k.why(0x40100a), kept::SETJMP);
    assert_eq!(k.why(0x401305), kept::SETJMP);
    assert_eq!(k.stats.setjmp, 2);

    // Also test an external `_setjmp3` import hint on a call instruction directly in `Kept::new`.
    let blk = state.blocks.get_mut(&D.0).unwrap();
    if let crate::BlockType::Instrs(ins) = &mut blk.ty {
        ins.last_mut().unwrap().hint = Some("_setjmp3".to_string());
    }
    let (_, k2) = kept_with(&state, None, false);
    assert!(!k2.keeps(0x40100a), "ordinary call in A stays dropped");
    assert_eq!(
        k2.why(0x401305),
        kept::SETJMP,
        "_setjmp3 import call keeps its return address even with returns=false"
    );
}

/// Wasm32 depth-refusal recovery (`Kept::for_wasm`, H33):
/// - Nested loop where the inner loop contains a call keeps BOTH outer and inner loop headers
///   (`LOOP`), so a depth refusal / timer tick inside the inner loop re-enters compiled code on
///   the next inner iteration.
/// - Nested loop where only the outer loop contains a call keeps ONLY the outer loop header;
///   the inner call-free compute loop stays single-entry.
/// - Loop-only function without calls keeps NO loop header.
/// - Non-recursive caller keeps NO return address.
/// - Self-recursive and mutually recursive functions keep their call return addresses (`RETURN`).
#[test]
fn wasm_keeps_call_loop_headers_and_recursive_returns() {
    use iced_x86::code_asm::*;

    const LEAF: u32 = 0x401000;
    const NESTED: u32 = 0x401100;
    const NO_CALL_LOOP: u32 = 0x401200;
    const SELF_REC: u32 = 0x401300;
    const MUT_A: u32 = 0x401400;
    const MUT_B: u32 = 0x401500;
    const NESTED_COMPUTE_INNER: u32 = 0x401600;

    let asm = |base: u32, f: fn(&mut CodeAssembler) -> Result<(), IcedError>| -> Vec<u8> {
        let mut a = CodeAssembler::new(32).unwrap();
        f(&mut a).unwrap();
        a.assemble(base as u64).unwrap()
    };

    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: NESTED,
        code_memory: 0x401000..0x402000,
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);

    // LEAF: xor eax, eax; ret
    let c_leaf = asm(LEAF, |a| {
        a.xor(eax, eax)?;
        a.ret()
    });
    // NESTED: outer loop -> inner loop -> call LEAF -> inner back -> outer back -> ret
    let c_nested = asm(NESTED, |a| {
        let (mut outer, mut inner) = (a.create_label(), a.create_label());
        a.mov(ebx, 3)?;
        a.set_label(&mut outer)?;
        a.mov(ecx, 2)?;
        a.set_label(&mut inner)?;
        a.call(LEAF as u64)?;
        a.dec(ecx)?;
        a.jnz(inner)?;
        a.dec(ebx)?;
        a.jnz(outer)?;
        a.ret()
    });
    // NESTED_COMPUTE_INNER: outer loop calls LEAF, inner loop has NO calls.
    let c_nested_compute = asm(NESTED_COMPUTE_INNER, |a| {
        let (mut outer, mut inner) = (a.create_label(), a.create_label());
        a.mov(ebx, 3)?;
        a.set_label(&mut outer)?;
        a.call(LEAF as u64)?;
        a.mov(ecx, 4)?;
        a.set_label(&mut inner)?;
        a.inc(eax)?;
        a.dec(ecx)?;
        a.jnz(inner)?;
        a.dec(ebx)?;
        a.jnz(outer)?;
        a.ret()
    });
    // NO_CALL_LOOP: loop without any calls -> no loop header needed for Wasm depth refusal.
    let c_nocall = asm(NO_CALL_LOOP, |a| {
        let mut lp = a.create_label();
        a.mov(ecx, 5)?;
        a.set_label(&mut lp)?;
        a.inc(eax)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.ret()
    });
    // SELF_REC: self-recursive -> keeps return address of recursive call.
    let c_self = asm(SELF_REC, |a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(SELF_REC as u64)?;
        a.inc(eax)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    // MUT_A <-> MUT_B: mutually recursive SCC -> both keep their call return addresses.
    let c_mut_a = asm(MUT_A, |a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(MUT_B as u64)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let c_mut_b = asm(MUT_B, |a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(MUT_A as u64)?;
        a.set_label(&mut done)?;
        a.ret()
    });

    for (addr, bytes) in [
        (LEAF, &c_leaf),
        (NESTED, &c_nested),
        (NESTED_COMPUTE_INNER, &c_nested_compute),
        (NO_CALL_LOOP, &c_nocall),
        (SELF_REC, &c_self),
        (MUT_A, &c_mut_a),
        (MUT_B, &c_mut_b),
    ] {
        state.mem.write_bytes(addr, bytes);
    }
    state.gather(Gather {
        entry_points: [
            LEAF,
            NESTED,
            NESTED_COMPUTE_INNER,
            NO_CALL_LOOP,
            SELF_REC,
            MUT_A,
            MUT_B,
        ]
        .into_iter()
        .map(|a| EntryPoint::Single(IP::Flat(a)))
        .collect(),
        ..Default::default()
    });

    let part = func::partition(&state.blocks, &state.jump_targets, NESTED, &[]);
    let native = Kept::new(
        &part,
        &state.blocks,
        &[],
        &std::collections::HashMap::new(),
        false,
        &|_, _| kept::Leaves::No,
    );
    // Native keeps ONLY function starts here!
    for f in [
        LEAF,
        NESTED,
        NESTED_COMPUTE_INNER,
        NO_CALL_LOOP,
        SELF_REC,
        MUT_A,
        MUT_B,
    ] {
        assert_eq!(
            native.list(f),
            [f],
            "native must keep only start for {f:#x}"
        );
    }

    let wasm = native.for_wasm(&part, &state.blocks);
    // 1. NESTED: inner loop calls LEAF, so BOTH outer and inner loop headers are kept (`LOOP`).
    let nested_blocks: Vec<u32> = part
        .funcs
        .iter()
        .find(|f| f.entry == NESTED)
        .unwrap()
        .blocks
        .iter()
        .copied()
        .collect();
    assert!(nested_blocks.len() >= 5, "{nested_blocks:x?}");
    let outer_head = nested_blocks[1];
    let inner_head = nested_blocks[2];
    let call_ret = nested_blocks[3];
    assert_eq!(
        wasm.why(outer_head) & kept::LOOP,
        kept::LOOP,
        "outer loop header containing a call must be kept on wasm"
    );
    assert_eq!(
        wasm.why(inner_head) & kept::LOOP,
        kept::LOOP,
        "inner loop header containing a call must be kept on wasm (H33): {:x?}",
        wasm.list(NESTED)
    );
    assert!(
        !wasm.keeps(call_ret),
        "non-recursive call return {call_ret:#x} must NOT be kept on wasm"
    );

    // 2. NESTED_COMPUTE_INNER: outer loop calls LEAF, followed immediately by a call-free inner
    //    compute loop: both outer and inner loop headers are kept (`LOOP`) on wasm so a timer
    //    tick at `call LEAF` re-enters compiled code at the inner loop header (H104), while the
    //    call return address itself (`mov ecx, 4`) stays unkept.
    let compute_blocks: Vec<u32> = part
        .funcs
        .iter()
        .find(|f| f.entry == NESTED_COMPUTE_INNER)
        .unwrap()
        .blocks
        .iter()
        .copied()
        .collect();
    assert!(compute_blocks.len() >= 5, "{compute_blocks:x?}");
    let c_outer = compute_blocks[1];
    let c_call_ret = compute_blocks[2];
    let c_inner = compute_blocks[3];
    assert_eq!(
        wasm.why(c_outer) & kept::LOOP,
        kept::LOOP,
        "outer loop header with call must be kept"
    );
    assert_eq!(
        wasm.why(c_inner) & kept::LOOP,
        kept::LOOP,
        "post-call call-free inner compute loop header {c_inner:#x} must be kept (H104): {:x?}",
        wasm.list(NESTED_COMPUTE_INNER)
    );
    assert!(
        !wasm.keeps(c_call_ret),
        "non-recursive call return {c_call_ret:#x} stays unkept when loop header is kept"
    );

    // 3. NO_CALL_LOOP: loop without calls keeps ONLY start.
    assert_eq!(wasm.list(NO_CALL_LOOP), [NO_CALL_LOOP]);

    // 4. SELF_REC, MUT_A, MUT_B: recursive functions keep their call return addresses!
    for rec in [SELF_REC, MUT_A, MUT_B] {
        let rets: Vec<u32> = wasm
            .list(rec)
            .iter()
            .copied()
            .filter(|&a| wasm.why(a) & kept::RETURN != 0)
            .collect();
        assert_eq!(
            rets.len(),
            1,
            "recursive function {rec:#x} must keep its call return address: {:x?}",
            wasm.list(rec)
        );
    }
}

/// H41: `.ll-aarch64` must validate handed-out PCs against the native `kept` list (like
/// `.ll-x86_64`), never against `wasm_kept`.
#[test]
fn h41_aarch64_checks_native_kept_not_wasm_kept() {
    let state = program(true);
    let (part, native) = kept_with(&state, None, false);
    let wasm = native.for_wasm(&part, &state.blocks);
    // 0x401005 is A's call-containing loop header: absent from native `kept`, present in `wasm`.
    assert!(!native.keeps(0x401005));
    assert!(wasm.keeps(0x401005));

    for name in ["t_401000.ll-x86_64", "t_401000.ll-aarch64"] {
        let chosen = super::tcir::target_kept_for(name, Some(&native), Some(&wasm)).unwrap();
        assert!(
            chosen.need(&part, 0x401005).is_err(),
            "{name} must reject wasm-only loop header 0x401005"
        );
    }
    for name in ["t_401000.ll-wasm32", "t_401000.ll"] {
        let chosen = super::tcir::target_kept_for(name, Some(&native), Some(&wasm)).unwrap();
        assert_eq!(
            chosen.need(&part, 0x401005),
            Ok(()),
            "{name} must accept wasm loop header 0x401005"
        );
    }
}

/// H43: iterative Tarjan SCC handles deep call graphs without overflowing the Rust stack and
/// accurately detects self-loops and multi-node cycles.
#[test]
fn h43_iterative_tarjan_handles_deep_call_chain() {
    use std::collections::BTreeMap;

    const DEPTH: u32 = 12_000;
    let mut calls_in: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for i in 0..DEPTH {
        calls_in.insert(i, BTreeSet::from([i + 1]));
    }
    // 3-node cycle at the bottom: DEPTH -> DEPTH+1 -> DEPTH+2 -> DEPTH.
    calls_in.insert(DEPTH, BTreeSet::from([DEPTH + 1]));
    calls_in.insert(DEPTH + 1, BTreeSet::from([DEPTH + 2]));
    calls_in.insert(DEPTH + 2, BTreeSet::from([DEPTH]));
    // Independent self-recursive node.
    const SELF_NODE: u32 = 99_999;
    calls_in.insert(SELF_NODE, BTreeSet::from([SELF_NODE]));

    let rec = kept::recursive_groups(&calls_in);
    assert_eq!(
        rec,
        BTreeSet::from([DEPTH, DEPTH + 1, DEPTH + 2, SELF_NODE])
    );
}

/// H45: only `_EH_prolog` / `__EH_prolog` establish `ebp = call_esp - 4`; `_EH_prolog3*` and
/// `__SEH_prolog*` still link an EH frame (`links_eh_frame`) without assuming `-4`.
#[test]
fn h45_eh_prolog_ebp_offset_only_for_eh_prolog() {
    for name in [
        "_EH_prolog",
        "__EH_prolog",
        "winapi::msvcrt::_EH_prolog",
        "msvcrt___EH_prolog",
    ] {
        assert!(func::links_eh_frame(name), "{name}");
        assert_eq!(func::eh_prolog_ebp_offset(name), Some(-4), "{name}");
    }
    for name in [
        "_EH_prolog3",
        "_EH_prolog3_catch",
        "_EH_prolog3_GS",
        "__SEH_prolog",
        "__SEH_prolog4",
        "__SEH_prolog4_GS",
    ] {
        assert!(func::links_eh_frame(name), "{name}");
        assert_eq!(func::eh_prolog_ebp_offset(name), None, "{name}");
    }
}

/// H104 (`Kept::for_wasm`): call-free loops reachable from an unkept call return address keep
/// their outermost loop header (`LOOP`), while:
/// - inner nested call-free loops behind that kept outer header stay single-entry;
/// - call-free loops strictly before a call stay single-entry;
/// - multiple calls converging on one call-free loop add only one entry (the loop header), not
///   each return address.
#[test]
fn h104_wasm_keeps_outermost_post_call_loop_header() {
    use iced_x86::code_asm::*;

    const LEAF: u32 = 0x401000;
    const PRE_CALL_LOOP: u32 = 0x401100;
    const NESTED_2D_AFTER_CALL: u32 = 0x401200;
    const MULTI_CALL_ONE_LOOP: u32 = 0x401300;

    let asm = |base: u32, f: fn(&mut CodeAssembler) -> Result<(), IcedError>| -> Vec<u8> {
        let mut a = CodeAssembler::new(32).unwrap();
        f(&mut a).unwrap();
        a.assemble(base as u64).unwrap()
    };

    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: PRE_CALL_LOOP,
        code_memory: 0x401000..0x402000,
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);

    let c_leaf = asm(LEAF, |a| {
        a.xor(eax, eax)?;
        a.ret()
    });
    // PRE_CALL_LOOP: call-free loop BEFORE a call -> return address cannot reach the loop.
    let c_pre = asm(PRE_CALL_LOOP, |a| {
        let mut lp = a.create_label();
        a.mov(ecx, 10)?;
        a.set_label(&mut lp)?;
        a.inc(eax)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.call(LEAF as u64)?;
        a.ret()
    });
    // NESTED_2D_AFTER_CALL: call LEAF -> outer_y -> inner_x -> jnz inner_x -> jnz outer_y -> ret.
    let c_2d = asm(NESTED_2D_AFTER_CALL, |a| {
        let (mut outer_y, mut inner_x) = (a.create_label(), a.create_label());
        a.call(LEAF as u64)?;
        a.mov(ebx, 4)?;
        a.set_label(&mut outer_y)?;
        a.mov(ecx, 8)?;
        a.set_label(&mut inner_x)?;
        a.inc(eax)?;
        a.dec(ecx)?;
        a.jnz(inner_x)?;
        a.dec(ebx)?;
        a.jnz(outer_y)?;
        a.ret()
    });
    // MULTI_CALL_ONE_LOOP: two calls on separate branches converging into one call-free loop.
    let c_multi = asm(MULTI_CALL_ONE_LOOP, |a| {
        let (mut alt, mut join, mut lp) = (a.create_label(), a.create_label(), a.create_label());
        a.test(edx, edx)?;
        a.jz(alt)?;
        a.call(LEAF as u64)?;
        a.jmp(join)?;
        a.set_label(&mut alt)?;
        a.call(LEAF as u64)?;
        a.set_label(&mut join)?;
        a.mov(ecx, 16)?;
        a.set_label(&mut lp)?;
        a.inc(eax)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.ret()
    });

    for (addr, bytes) in [
        (LEAF, &c_leaf),
        (PRE_CALL_LOOP, &c_pre),
        (NESTED_2D_AFTER_CALL, &c_2d),
        (MULTI_CALL_ONE_LOOP, &c_multi),
    ] {
        state.mem.write_bytes(addr, bytes);
    }
    state.gather(Gather {
        entry_points: [
            LEAF,
            PRE_CALL_LOOP,
            NESTED_2D_AFTER_CALL,
            MULTI_CALL_ONE_LOOP,
        ]
        .into_iter()
        .map(|a| EntryPoint::Single(IP::Flat(a)))
        .collect(),
        ..Default::default()
    });

    let part = func::partition(&state.blocks, &state.jump_targets, PRE_CALL_LOOP, &[]);
    let native = Kept::new(
        &part,
        &state.blocks,
        &[],
        &std::collections::HashMap::new(),
        false,
        &|_, _| kept::Leaves::No,
    );
    let wasm = native.for_wasm(&part, &state.blocks);

    // 1. PRE_CALL_LOOP: loop precedes the call -> NOT kept!
    assert_eq!(
        wasm.list(PRE_CALL_LOOP),
        [PRE_CALL_LOOP],
        "pre-call loop must stay single-entry"
    );

    // 2. NESTED_2D_AFTER_CALL: ONLY outer_y is kept (LOOP); call return and inner_x stay unkept!
    let blocks_2d: Vec<u32> = part
        .funcs
        .iter()
        .find(|f| f.entry == NESTED_2D_AFTER_CALL)
        .unwrap()
        .blocks
        .iter()
        .copied()
        .collect();
    assert!(blocks_2d.len() >= 5, "{blocks_2d:x?}");
    let ret_2d = blocks_2d[1];
    let outer_y = blocks_2d[2];
    let inner_x = blocks_2d[3];
    assert_eq!(wasm.why(outer_y) & kept::LOOP, kept::LOOP);
    assert!(!wasm.keeps(ret_2d), "call return stays unkept");
    assert!(
        !wasm.keeps(inner_x),
        "inner 2D loop header {inner_x:#x} behind kept outer header stays single-entry: {:x?}",
        wasm.list(NESTED_2D_AFTER_CALL)
    );

    // 3. MULTI_CALL_ONE_LOOP: keeps ONLY start + the single shared loop header (2 entries total).
    assert_eq!(
        wasm.list(MULTI_CALL_ONE_LOOP).len(),
        2,
        "two calls feeding one loop must keep only 1 extra entry (the loop header): {:x?}",
        wasm.list(MULTI_CALL_ONE_LOOP)
    );
}

/// Executed H33/H104 verification: a call immediately before a call-free `N`-iteration compute
/// loop (`N = 10, 100, 1000`). On a depth refusal unwinding to the call's return address:
/// - without H104 (neither return address nor loop header kept): interpreter executes `3*N + 2`
///   instructions (grows linearly with `N`: 32, 302, 3002);
/// - with H104 (`Kept::for_wasm` keeps the call-free loop header): interpreter executes `1`
///   instruction (`mov ecx, N`, O(1) independent of `N`), then re-enters compiled code at the
///   loop header with exact result `eax == N*(N+1)/2`.
#[test]
fn h104_executed_post_call_loop_steps_independent_of_n() {
    use iced_x86::code_asm::*;
    use runtime::{CPU, CodeMap, Context, FuncFn, Memory};

    const CODE: u32 = 0x10000;
    const LEAF: u32 = 0x10000;
    const CALLER: u32 = 0x10100;
    const DONE: u32 = 0xdead_0000;

    fn compiled_loop_body(ctx: &mut Context, _entry: u32) -> u32 {
        // Compiled equivalent of `lp: add eax, ecx; dec ecx; jnz lp; ret`.
        let mut cnt = ctx.cpu.regs.ecx;
        let mut acc = ctx.cpu.regs.eax;
        loop {
            acc = acc.wrapping_add(cnt);
            cnt = cnt.wrapping_sub(1);
            if cnt == 0 {
                break;
            }
        }
        ctx.cpu.regs.eax = acc;
        ctx.cpu.regs.ecx = cnt;
        ctx.pop32()
    }

    for n in [10u32, 100, 1000] {
        let mut a = CodeAssembler::new(32).unwrap();
        a.xor(eax, eax).unwrap();
        a.ret().unwrap();
        let leaf_bytes = a.assemble(LEAF as u64).unwrap();

        let mut a = CodeAssembler::new(32).unwrap();
        let mut lp = a.create_label();
        a.call(LEAF as u64).unwrap();
        a.mov(ecx, n).unwrap(); // call return address (1 instruction before loop header)
        a.set_label(&mut lp).unwrap();
        a.add(eax, ecx).unwrap(); // 3 instructions per loop iteration
        a.dec(ecx).unwrap();
        a.jnz(lp).unwrap();
        a.ret().unwrap();
        let caller_bytes = a.assemble(CALLER as u64).unwrap();

        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits: 32,
            image_base: CODE,
            entry_point: CALLER,
            code_memory: CODE..CODE + 0x1000,
            ..Default::default()
        });
        state.mem.reserve("code".into(), CODE, 0x1000);
        state.mem.write_bytes(LEAF, &leaf_bytes);
        state.mem.write_bytes(CALLER, &caller_bytes);
        state.gather(Gather {
            entry_points: vec![
                EntryPoint::Single(IP::Flat(CALLER)),
                EntryPoint::Single(IP::Flat(LEAF)),
            ],
            ..Default::default()
        });

        let part = func::partition(&state.blocks, &state.jump_targets, CALLER, &[]);
        let native = Kept::new(
            &part,
            &state.blocks,
            &[],
            &std::collections::HashMap::new(),
            false,
            &|_, _| kept::Leaves::No,
        );
        let wasm = native.for_wasm(&part, &state.blocks);
        let blocks: Vec<u32> = part
            .funcs
            .iter()
            .find(|f| f.entry == CALLER)
            .unwrap()
            .blocks
            .iter()
            .copied()
            .collect();
        let call_ret = blocks[1];
        let loop_head = blocks[2];
        assert!(!native.keeps(call_ret) && !native.keeps(loop_head));
        assert!(!wasm.keeps(call_ret) && wasm.keeps(loop_head));

        // Helper: step interpreter from `call_ret` until hitting a kept entry (or DONE), counting
        // exact interpreted x86 instructions.
        let count_interp_steps = |kept_set: &Kept| -> (u64, u32, u32) {
            let mut mem = Memory::leak_new(1 << 20);
            mem[LEAF..][..leaf_bytes.len()].copy_from_slice(&leaf_bytes);
            mem[CALLER..][..caller_bytes.len()].copy_from_slice(&caller_bytes);
            let mut ctx = Context::new(CPU::default(), 0, 0, mem, CodeMap::EMPTY, CodeMap::EMPTY);
            ctx.cpu.regs.esp = 0x80000;
            ctx.push32(DONE);
            let mut pc = call_ret;
            let mut steps = 0u64;
            while pc != DONE && !kept_set.keeps(pc) {
                let bytes = &ctx.memory.bytes[pc as usize..pc as usize + 15];
                let instr = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0).decode();
                pc = match runtime::interp_api::step_instr(&mut ctx, &instr) {
                    runtime::interp_api::Flow::Next => instr.next_ip32(),
                    runtime::interp_api::Flow::Jump(t)
                    | runtime::interp_api::Flow::Call(t)
                    | runtime::interp_api::Flow::Ret(t) => t,
                    _ => panic!("no fault and no 16-bit call in this loop"),
                };
                steps += 1;
            }
            if pc == loop_head {
                pc = compiled_loop_body(&mut ctx, pc);
            }
            (steps, pc, ctx.cpu.regs.eax)
        };

        let want_sum = n * (n + 1) / 2;
        // Without H104 (`native` kept): interpreter runs the whole loop (3*N + 2 steps).
        let (steps_without, pc_without, sum_without) = count_interp_steps(&native);
        assert_eq!(pc_without, DONE);
        assert_eq!(sum_without, want_sum);
        assert_eq!(steps_without, 3 * u64::from(n) + 2, "N={n}");

        // With H104 (`wasm` kept): interpreter runs ONLY 1 step (`mov ecx, N`) independent of N!
        let (steps_with, pc_with, sum_with) = count_interp_steps(&wasm);
        assert_eq!(pc_with, DONE);
        assert_eq!(sum_with, want_sum);
        assert_eq!(steps_with, 1, "H104 must be O(1) independent of N={n}");

        // Also execute end-to-end through `runtime::interp_api::dropped` + `Context::dispatch`
        // using the `Kept::for_wasm` code map to verify live handoff to compiled `loop_head`.
        let mut mem = Memory::leak_new(1 << 20);
        mem[LEAF..][..leaf_bytes.len()].copy_from_slice(&leaf_bytes);
        mem[CALLER..][..caller_bytes.len()].copy_from_slice(&caller_bytes);
        let rows: Vec<(u32, FuncFn)> = blocks
            .iter()
            .map(|&b| {
                if b == loop_head && wasm.keeps(b) {
                    (b, compiled_loop_body as FuncFn)
                } else {
                    (b, runtime::interp_api::dropped as FuncFn)
                }
            })
            .collect();
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            mem,
            CodeMap::EMPTY,
            CodeMap::made(&rows),
        );
        ctx.cpu.regs.esp = 0x80000;
        ctx.push32(DONE);
        let pc = ctx.dispatch(call_ret);
        assert_eq!(pc, DONE);
        assert_eq!(ctx.cpu.regs.eax, want_sum);
        assert_eq!(ctx.cpu.regs.ecx, 0);
    }
}

/// Engine regression (qbench / qbench_asm): `enter_mid_with_spill` (range-guard bailout from
/// `tr_X` to internal `@tm_X` at an unkept loop header) must not emit `EXIT_UNWIND | pc` handing
/// that unkept block to dispatch, and `Kept::new` must keep resolved indirect call/jump targets.
#[test]
fn enter_mid_bailout_does_not_hand_unkept_pc_to_dispatch() {
    use iced_x86::code_asm::*;

    const FN: u32 = 0x401000;
    // Descending byte-lookup loop (`ByteBases`: 2 byte loads, 1 byte store, count in 4..=16)
    // that emits a preheader wrap guard calling `enter_mid` into `@tm_401000` at the unkept loop
    // header.
    let mut a = CodeAssembler::new(32).unwrap();
    let mut lp = a.create_label();
    a.mov(ecx, 8).unwrap();
    a.set_label(&mut lp).unwrap();
    a.movzx(eax, byte_ptr(edx + ecx)).unwrap();
    a.movzx(eax, byte_ptr(ebx + eax)).unwrap();
    a.mov(byte_ptr(edi + ecx), al).unwrap();
    a.dec(ecx).unwrap();
    a.jnz(lp).unwrap();
    a.ret().unwrap();
    let code = a.assemble(FN as u64).unwrap();

    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: FN,
        code_memory: 0x401000..0x402000,
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);
    state.mem.write_bytes(FN, &code);
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(FN))],
        ..Default::default()
    });

    let part = func::partition(&state.blocks, &state.jump_targets, FN, &[]);
    let native = Kept::new(
        &part,
        &state.blocks,
        &[],
        &std::collections::HashMap::new(),
        false,
        &|_, _| kept::Leaves::No,
    );
    // Single-entry native function: loop header is NOT in `native`.
    assert_eq!(native.list(FN), [FN]);
    let wasm = native.for_wasm(&part, &state.blocks);

    let cg = super::CodeGen::new(&state, false, false, false);
    let r = cg
        .try_ir(&part.funcs[0], &part, &state.blocks)
        .expect("lower range-guarded loop");
    let regions = vec![r];
    let resolve = |t: u32| part.owner.get(&t).map(|o| format!("tcc_{o:x}"));
    let mut plan = crate::llvm::Indirect::default();
    plan.registers = Some(&crate::calls::X86_64);
    plan.kept = Some(
        part.funcs
            .iter()
            .map(|f| (f.entry, native.list(f.entry).iter().copied().collect()))
            .collect(),
    );
    plan.kept_wasm = Some(
        part.funcs
            .iter()
            .map(|f| (f.entry, wasm.list(f.entry).iter().copied().collect()))
            .collect(),
    );

    let mut saw_x64_mid = false;
    let mut x64_ll = String::new();
    for (name, ll) in super::tcir::modules_for(&regions, &resolve, plan, None) {
        let target_kept = super::tcir::target_kept_for(&name, Some(&native), Some(&wasm)).unwrap();
        if name.ends_with(".ll-x86_64") {
            if ll.contains("@tm_401000(") {
                saw_x64_mid = true;
            }
            x64_ll = ll.clone();
        }
        for pc in crate::llvm::handed(&ll) {
            assert_eq!(
                target_kept.need(&part, pc),
                Ok(()),
                "{name} handed unkept pc {pc:#x}"
            );
        }
    }
    assert!(
        saw_x64_mid,
        "test function should trigger a range-guard @tm_401000 bailout:\n{x64_ll}"
    );

    // Also verify `Kept::new` keeps a `constflow`-resolved intra-function indirect call target
    // even when not in `taken`.
    let mut a2 = CodeAssembler::new(32).unwrap();
    let mut sub = a2.create_label();
    a2.call(eax).unwrap();
    a2.ret().unwrap();
    a2.set_label(&mut sub).unwrap();
    a2.inc(eax).unwrap();
    a2.ret().unwrap();
    let code2 = a2.assemble(FN as u64).unwrap();
    let mut s2 = State::default();
    s2.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: FN,
        code_memory: 0x401000..0x402000,
        ..Default::default()
    });
    s2.mem.reserve("code".into(), 0x401000, 0x1000);
    s2.mem.write_bytes(FN, &code2);
    // `call eax` is 2 bytes (ff d0), `ret` is 1 byte (c3), so `sub` is at FN + 3.
    let sub_pc = FN + 3;
    s2.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(FN)),
            EntryPoint::Single(IP::Flat(sub_pc)),
        ],
        ..Default::default()
    });
    let part2 = func::partition(&s2.blocks, &s2.jump_targets, FN, &[]);
    let resolved = std::collections::HashMap::from([(FN, sub_pc)]);
    let kept2 = Kept::new(&part2, &s2.blocks, &[], &resolved, false, &|_, _| {
        kept::Leaves::No
    });
    assert!(
        kept2.keeps(sub_pc),
        "resolved indirect call target {sub_pc:#x} must be kept"
    );
}

/// Engine regression (q3b.exe under `--target native`): portable `.ll` is still emitted under
/// `Target::Native` and folds self-recursion (`llvm_recurrence::leaf_redirect`), handing out the
/// recursive call's return address via `EXIT_UNWIND`. `wasm_kept` must still be computed under
/// `Target::Native` so portable `.ll` validates against `wasm_kept` while `.ll-x86_64` validates
/// against native `kept`.
#[test]
fn target_native_portable_ll_validates_against_wasm_kept() {
    use iced_x86::code_asm::*;

    const REC: u32 = 0x401000;
    const LEAF: u32 = 0x401040;

    let mut a = CodeAssembler::new(32).unwrap();
    let mut done = a.create_label();
    a.test(ecx, ecx).unwrap();
    a.jz(done).unwrap();
    a.dec(ecx).unwrap();
    a.call(REC as u64).unwrap();
    a.call(LEAF as u64).unwrap();
    a.set_label(&mut done).unwrap();
    a.ret().unwrap();
    let c_rec = a.assemble(REC as u64).unwrap();

    let mut a = CodeAssembler::new(32).unwrap();
    a.inc(eax).unwrap();
    a.ret().unwrap();
    let c_leaf = a.assemble(LEAF as u64).unwrap();

    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: REC,
        code_memory: 0x401000..0x402000,
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);
    state.mem.write_bytes(REC, &c_rec);
    state.mem.write_bytes(LEAF, &c_leaf);
    state.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(REC)),
            EntryPoint::Single(IP::Flat(LEAF)),
        ],
        ..Default::default()
    });

    let part = func::partition(&state.blocks, &state.jump_targets, REC, &[]);
    let native = Kept::new(
        &part,
        &state.blocks,
        &[],
        &std::collections::HashMap::new(),
        false,
        &|_, _| kept::Leaves::No,
    );
    let wasm = native.for_wasm(&part, &state.blocks);

    let cg = super::CodeGen::new(&state, false, false, false);
    let regions: Vec<_> = part
        .funcs
        .iter()
        .map(|f| cg.try_ir(f, &part, &state.blocks).unwrap())
        .collect();
    let resolve = |t: u32| part.owner.get(&t).map(|o| format!("tcc_{o:x}"));
    let mut plan = crate::llvm::Indirect::default();
    plan.registers = Some(&crate::calls::X86_64);
    plan.kept = Some(
        part.funcs
            .iter()
            .map(|f| (f.entry, native.list(f.entry).iter().copied().collect()))
            .collect(),
    );
    plan.kept_wasm = Some(
        part.funcs
            .iter()
            .map(|f| (f.entry, wasm.list(f.entry).iter().copied().collect()))
            .collect(),
    );

    let mut saw_portable_ret = false;
    for (name, ll) in
        super::tcir::modules_for(&regions, &resolve, plan, Some(crate::Target::Native))
    {
        let target_kept = super::tcir::target_kept_for(&name, Some(&native), Some(&wasm)).unwrap();
        for pc in crate::llvm::handed(&ll) {
            if name == "t_401000.ll" && pc != REC && pc != LEAF {
                saw_portable_ret = true;
                assert!(
                    !native.keeps(pc),
                    "recursive return {pc:#x} is absent from native kept"
                );
            }
            assert_eq!(
                target_kept.need(&part, pc),
                Ok(()),
                "{name} handed unkept pc {pc:#x}"
            );
        }
    }
    assert!(
        saw_portable_ret,
        "portable t_401000.ll should hand out recursive return address via leaf_redirect"
    );
}

/// R9 (`qbench_asm.exe`): when function F2's unbounded switch table sits immediately behind
/// function F1's switch table, F2's backward scan must not bleed into F1's internal (unkept)
/// case labels — otherwise IR codegen for F2 hands an unkept PC to F1 and fails with
/// `"kept entries: 0x... is handed to function 0x..., which is not entered there"`.
#[test]
fn r9_adjacent_switch_tables_across_functions_pass_kept_entries_check() {
    const F1: u32 = 0x401000;
    const F1_DEF: u32 = 0x401018;
    const F1_C0: u32 = 0x401020;
    const F1_C1: u32 = 0x401028;
    const F2: u32 = 0x401050;
    const F2_C0: u32 = 0x401060;
    const F2_C1: u32 = 0x401068;
    const T1: u32 = 0x401100;
    const T2: u32 = 0x401108;

    let mut tables = Vec::new();
    for target in [F1_C0, F1_C1, F2_C0, F2_C1] {
        tables.extend(target.to_le_bytes());
    }

    // F1 (0x401000): cmp eax, 1 (3B); ja 0x401018 (2B, next=0x401005, rel=0x13);
    //                jmp [eax*4 + 0x401100] (7B)
    let f1_code: &[u8] = &[
        0x83, 0xf8, 0x01, 0x77, 0x13, 0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00,
    ];
    // F2 (0x401050): unbounded switch `jmp [ecx*4 + 0x401108]` immediately behind T1
    let f2_code: &[u8] = &[0xff, 0x24, 0x8d, 0x08, 0x11, 0x40, 0x00];
    let case_body: &[u8] = &[0x40, 0xc3]; // inc eax; ret

    for entries in [[F1, F2], [F2, F1]] {
        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x400000,
            entry_point: entries[0],
            code_memory: 0x401000..0x402000,
            reloc_code: vec![(T1, F1_C0), (T1 + 4, F1_C1), (T2, F2_C0), (T2 + 4, F2_C1)],
            ..Default::default()
        });
        state.mem.reserve("code".into(), 0x401000, 0x1000);
        state.mem.write_bytes(F1, f1_code);
        state.mem.write_bytes(F1_DEF, &[0x31, 0xc0, 0xc3]); // xor eax, eax; ret
        state.mem.write_bytes(F1_C0, case_body);
        state.mem.write_bytes(F1_C1, case_body);
        state.mem.write_bytes(F2, f2_code);
        state.mem.write_bytes(F2_C0, case_body);
        state.mem.write_bytes(F2_C1, case_body);
        state.mem.write_bytes(T1, &tables);

        state.gather(Gather {
            entry_points: entries
                .into_iter()
                .map(|a| EntryPoint::Single(IP::Flat(a)))
                .collect(),
            ..Default::default()
        });

        assert_eq!(
            state.jump_targets.get(&F2).map(Vec::as_slice),
            Some(&[F2_C0, F2_C1][..]),
            "order {entries:x?}: F2's adjacent table T2 must not bleed backward into F1's cases"
        );
        assert!(
            state.incomplete_jumps.contains(&F2),
            "order {entries:x?}: trimmed unbounded F2 must be marked incomplete"
        );
        assert!(
            !state.incomplete_jumps.contains(&(F1 + 5)),
            "order {entries:x?}: bounded F1 must remain complete"
        );

        let cg = super::CodeGen::new(&state, false, false, false);
        let part = cg.partition(true, Some(super::Target::Native), None);
        assert!(
            part.incomplete_jumps.contains(&F2),
            "order {entries:x?}: real partition must carry incomplete_jumps for F2"
        );
        assert_eq!(
            part.jump_targets.get(&F2).map(Vec::as_slice),
            Some(&[F2_C0, F2_C1][..]),
            "order {entries:x?}: real partition must keep F2's trimmed jump_targets intact"
        );
        let native = Kept::new(
            &part,
            &state.blocks,
            &state.taken,
            &state.resolved_indirect,
            false,
            &|_, _| kept::Leaves::No,
        );
        let wasm = native.for_wasm(&part, &state.blocks);
        // H251: F2's backward scan spilled into unrelated function F1's switch table and was
        // trimmed away; trimmed targets stay unkept (handled by runtime dispatch / interpreter
        // if ever reached), never forcing a spurious `tm_*` second body on F1.
        assert!(
            !native.keeps(F1_C0) && !native.keeps(F1_C1),
            "order {entries:x?}: trimming unrelated F1's slots off F2 must not force mid-entries on F1"
        );

        let regions: Vec<_> = part
            .funcs
            .iter()
            .map(|f| cg.try_ir(f, &part, &state.blocks).unwrap())
            .collect();
        let resolve = |t: u32| part.owner.get(&t).map(|o| format!("tcc_{o:x}"));
        let mut plan = crate::llvm::Indirect::default();
        plan.registers = Some(&crate::calls::X86_64);
        plan.kept = Some(
            part.funcs
                .iter()
                .map(|f| (f.entry, native.list(f.entry).iter().copied().collect()))
                .collect(),
        );
        plan.kept_wasm = Some(
            part.funcs
                .iter()
                .map(|f| (f.entry, wasm.list(f.entry).iter().copied().collect()))
                .collect(),
        );
        for (name, ll) in super::tcir::modules_for(&regions, &resolve, plan, None) {
            let target_kept =
                super::tcir::target_kept_for(&name, Some(&native), Some(&wasm)).unwrap();
            for pc in crate::llvm::handed(&ll) {
                assert_eq!(
                    target_kept.need(&part, pc),
                    Ok(()),
                    "order {entries:x?}: {name} handed unkept pc {pc:#x}"
                );
            }
        }
    }
}

/// R9 / H214: a jump-table target owned by another function and unkept there is kept locally
/// when it is already in this function's own `f.blocks` (H214), and only omitted to the runtime
/// dispatcher when it lies outside `f.blocks` (R9 defensive guard).
#[test]
fn r9_cross_function_unkept_jump_table_arm_dispatches_cleanly() {
    const F1: u32 = 0x401000;
    const F1_DEF: u32 = 0x401018;
    const F1_C0: u32 = 0x401020;
    const F1_C1: u32 = 0x401028;
    const F2: u32 = 0x401050;
    const F2_C0: u32 = 0x401060;
    const T1: u32 = 0x401100;
    const T2: u32 = 0x401120;

    let mut t1 = Vec::new();
    for target in [F1_C0, F1_C1] {
        t1.extend(target.to_le_bytes());
    }
    let mut t2 = Vec::new();
    for target in [F2_C0, F1_C0] {
        t2.extend(target.to_le_bytes());
    }
    let f1_code: &[u8] = &[
        0x83, 0xf8, 0x01, 0x77, 0x13, 0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00,
    ];
    let f2_code: &[u8] = &[0xff, 0x24, 0x8d, 0x20, 0x11, 0x40, 0x00];
    let case_body: &[u8] = &[0x40, 0xc3];

    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: F1,
        code_memory: 0x401000..0x402000,
        reloc_code: vec![(T1, F1_C0), (T1 + 4, F1_C1), (T2, F2_C0), (T2 + 4, F1_C0)],
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);
    state.mem.write_bytes(F1, f1_code);
    state.mem.write_bytes(F1_DEF, &[0x31, 0xc0, 0xc3]);
    state.mem.write_bytes(F1_C0, case_body);
    state.mem.write_bytes(F1_C1, case_body);
    state.mem.write_bytes(F2, f2_code);
    state.mem.write_bytes(F2_C0, case_body);
    state.mem.write_bytes(T1, &t1);
    state.mem.write_bytes(T2, &t2);

    state.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(F1)),
            EntryPoint::Single(IP::Flat(F2)),
        ],
        ..Default::default()
    });

    // F2's jump table lists F1_C0 (owned by F1 and unkept in F1), and partition includes F1_C0
    // in F2.blocks.
    let mut part = func::partition(&state.blocks, &state.jump_targets, F1, &[F1, F2]);
    assert_eq!(part.owner.get(&F1_C0), Some(&F1));
    assert_eq!(part.owner.get(&F2_C0), Some(&F2));
    assert!(
        part.jump_targets
            .get(&F2)
            .is_some_and(|ts| ts.contains(&F1_C0)),
        "setup: F2's jump table should include cross-function block F1_C0"
    );
    let f2 = part.funcs.iter().find(|f| f.entry == F2).unwrap();
    assert!(
        f2.blocks.contains(&F1_C0),
        "setup: partition puts shared switch case F1_C0 inside F2.blocks"
    );

    let native = Kept::new(
        &part,
        &state.blocks,
        &state.taken,
        &state.resolved_indirect,
        false,
        &|_, _| kept::Leaves::No,
    );
    let wasm = native.for_wasm(&part, &state.blocks);
    assert!(
        !native.keeps(F1_C0),
        "setup: F1_C0 must be unkept in F1 so a direct handoff would fail kept.need"
    );

    let mut cg = super::CodeGen::new(&state, false, false, false);
    cg.kept = Some(native.clone());
    cg.wasm_kept = Some(wasm.clone());

    // Part 1 (H214): because F1_C0 is in F2.blocks, F2 lowers it as a local block (no incomplete
    // fallback and no cross-function handoff).
    let regions: Vec<_> = part
        .funcs
        .iter()
        .map(|f| cg.try_ir(f, &part, &state.blocks).unwrap())
        .collect();
    let f2_region = regions.iter().find(|r| r.pc == F2).unwrap();
    assert!(
        f2_region.blocks.iter().any(|b| b.pc == F1_C0),
        "H214: F2 must emit F1_C0 locally when F1_C0 is in F2.blocks"
    );
    let has_incomplete = f2_region.blocks.iter().flat_map(|b| &b.ops).any(|op| {
        matches!(
            op,
            crate::ir::Op::Br(crate::ir::Target::Out(x)) if x.incomplete
        )
    });
    assert!(
        !has_incomplete,
        "H214: F2 must not drop its own local block F1_C0 to an incomplete fallback"
    );

    let resolve = |t: u32| part.owner.get(&t).map(|o| format!("tcc_{o:x}"));
    let make_plan = |p: &func::Partition| {
        let mut plan = crate::llvm::Indirect::default();
        plan.registers = Some(&crate::calls::X86_64);
        plan.kept = Some(
            p.funcs
                .iter()
                .map(|f| (f.entry, native.list(f.entry).iter().copied().collect()))
                .collect(),
        );
        plan.kept_wasm = Some(
            p.funcs
                .iter()
                .map(|f| (f.entry, wasm.list(f.entry).iter().copied().collect()))
                .collect(),
        );
        plan
    };
    for (name, ll) in super::tcir::modules_for(&regions, &resolve, make_plan(&part), None) {
        let target_kept = super::tcir::target_kept_for(&name, Some(&native), Some(&wasm)).unwrap();
        for pc in crate::llvm::handed(&ll) {
            assert_ne!(pc, F1_C0, "{name} must keep F1_C0 local, not hand it off");
            assert_eq!(
                target_kept.need(&part, pc),
                Ok(()),
                "{name} handed unkept pc {pc:#x}"
            );
        }
    }

    // Part 2 (R9 defensive guard): if F1_C0 is NOT in F2.blocks and is unkept in F1, F2 must omit
    // F1_C0 from its inline compare chain and mark the fallback exit incomplete with flags live.
    part.funcs
        .iter_mut()
        .find(|f| f.entry == F2)
        .unwrap()
        .blocks
        .remove(&F1_C0);
    let regions_outside: Vec<_> = part
        .funcs
        .iter()
        .map(|f| cg.try_ir(f, &part, &state.blocks).unwrap())
        .collect();
    let f2_outside = regions_outside.iter().find(|r| r.pc == F2).unwrap();
    let fallback_exit = f2_outside
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .find_map(|op| match op {
            crate::ir::Op::Br(crate::ir::Target::Out(x)) if x.incomplete => Some(x),
            _ => None,
        })
        .expect(
            "R9: F2 must emit an incomplete fallback when an unkept target is outside f.blocks",
        );
    assert_ne!(
        fallback_exit.flags, 0,
        "incomplete fallback exit must preserve flags"
    );
    for (name, ll) in super::tcir::modules_for(&regions_outside, &resolve, make_plan(&part), None) {
        let target_kept = super::tcir::target_kept_for(&name, Some(&native), Some(&wasm)).unwrap();
        for pc in crate::llvm::handed(&ll) {
            assert_ne!(
                pc, F1_C0,
                "{name} must dispatch unkept outside F1_C0 instead of handing it directly"
            );
            assert_eq!(
                target_kept.need(&part, pc),
                Ok(()),
                "{name} handed unkept pc {pc:#x}"
            );
        }
    }
}

/// H214: two functions reaching the same bounded `jmp [eax*4+T]` switch block share the switch
/// and all of its cases in `f.blocks`, while only the first function owns the cases. The
/// non-owner must keep every case in its own `f.blocks` locally (never dropping them to an
/// unkept runtime dispatch).
#[test]
fn h214_shared_switch_keeps_local_cases_for_non_owner() {
    const F1: u32 = 0x401000;
    const F2: u32 = 0x401010;
    const SW: u32 = 0x401020;
    const DEF: u32 = 0x401038;
    const C0: u32 = 0x401040;
    const C1: u32 = 0x401048;
    const T: u32 = 0x401100;

    // F1: inc eax; jmp SW (+0x1d from 0x401003)
    let f1_code: &[u8] = &[0x40, 0xeb, 0x1d];
    // F2: dec eax; jmp SW (+0x0d from 0x401013)
    let f2_code: &[u8] = &[0x48, 0xeb, 0x0d];
    // SW (0x401020): cmp eax, 1 (3B); ja DEF (0x401038, +0x13 from 0x401025);
    //                jmp [eax*4 + T] (7B)
    let sw_code: &[u8] = &[
        0x83, 0xf8, 0x01, 0x77, 0x13, 0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00,
    ];
    let mut table = Vec::new();
    for target in [C0, C1] {
        table.extend(target.to_le_bytes());
    }

    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: F1,
        code_memory: 0x401000..0x402000,
        reloc_code: vec![(T, C0), (T + 4, C1)],
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);
    state.mem.write_bytes(F1, f1_code);
    state.mem.write_bytes(F2, f2_code);
    state.mem.write_bytes(SW, sw_code);
    state.mem.write_bytes(DEF, &[0x31, 0xc0, 0xc3]);
    state.mem.write_bytes(C0, &[0xb8, 1, 0, 0, 0, 0xc3]);
    state.mem.write_bytes(C1, &[0xb8, 2, 0, 0, 0, 0xc3]);
    state.mem.write_bytes(T, &table);

    state.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(F1)),
            EntryPoint::Single(IP::Flat(F2)),
        ],
        ..Default::default()
    });

    let mut cg = super::CodeGen::new(&state, false, false, false);
    let part = cg.partition(true, Some(super::Target::Native), None);
    assert_eq!(part.owner.get(&C0), Some(&F1));
    assert_eq!(part.owner.get(&C1), Some(&F1));
    let f2 = part.funcs.iter().find(|f| f.entry == F2).unwrap();
    assert!(f2.blocks.contains(&C0) && f2.blocks.contains(&C1));

    let native = Kept::new(
        &part,
        &state.blocks,
        &state.taken,
        &state.resolved_indirect,
        false,
        &|_, _| kept::Leaves::No,
    );
    let wasm = native.for_wasm(&part, &state.blocks);
    assert!(!native.keeps(C0) && !native.keeps(C1));

    cg.kept = Some(native.clone());
    cg.wasm_kept = Some(wasm.clone());
    let regions: Vec<_> = part
        .funcs
        .iter()
        .map(|f| cg.try_ir(f, &part, &state.blocks).unwrap())
        .collect();
    let f2_region = regions.iter().find(|r| r.pc == F2).unwrap();
    assert!(
        f2_region.blocks.iter().any(|b| b.pc == C0) && f2_region.blocks.iter().any(|b| b.pc == C1),
        "H214: non-owner F2 must keep both shared switch cases in its own IR"
    );
    assert!(
        !f2_region
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, crate::ir::Op::Br(crate::ir::Target::Out(x)) if x.incomplete)),
        "H214: bounded shared switch in F2 must stay complete"
    );

    let resolve = |t: u32| part.owner.get(&t).map(|o| format!("tcc_{o:x}"));
    let mut plan = crate::llvm::Indirect::default();
    plan.registers = Some(&crate::calls::X86_64);
    plan.kept = Some(
        part.funcs
            .iter()
            .map(|f| (f.entry, native.list(f.entry).iter().copied().collect()))
            .collect(),
    );
    plan.kept_wasm = Some(
        part.funcs
            .iter()
            .map(|f| (f.entry, wasm.list(f.entry).iter().copied().collect()))
            .collect(),
    );
    for (name, ll) in super::tcir::modules_for(&regions, &resolve, plan, None) {
        let target_kept = super::tcir::target_kept_for(&name, Some(&native), Some(&wasm)).unwrap();
        for pc in crate::llvm::handed(&ll) {
            assert_ne!(pc, C0);
            assert_ne!(pc, C1);
            assert_eq!(target_kept.need(&part, pc), Ok(()), "{name} -> {pc:#x}");
        }
    }
}

/// H251 / H262-H264: targets trimmed off an unbounded jump table by `trim_adjacent_tables` stay
/// trimmed — `incomplete_jumps` keeps the fallback exit to the runtime dispatcher / interpreter
/// reachable, without re-attaching trimmed arms into `jump_targets` (which would create phantom
/// backward edges / loop heads in the same function) and without marking trimmed targets `OUTSIDE`
/// in `Kept::new`. All checks go through `CodeGen::partition`.
#[test]
fn h251_trimmed_switch_targets_stay_incomplete_without_attach() {
    const F: u32 = 0x401000;
    const J1: u32 = 0x401000; // jmp [eax*4 + T]
    const C0: u32 = 0x401010; // inc eax; jmp J2 (joins into J2 from a lower address!)
    const C1: u32 = 0x401018; // dec eax; ret
    const J2: u32 = 0x401020; // jmp [ecx*4 + T + 8]
    const C2: u32 = 0x401030; // inc ecx; ret
    const C3: u32 = 0x401038; // dec ecx; ret
    const T: u32 = 0x401100;

    let mut table = Vec::new();
    for target in [C0, C1, C2, C3] {
        table.extend(target.to_le_bytes());
    }
    let j1_code: &[u8] = &[0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00];
    let c0_code: &[u8] = &[0x40, 0xeb, 0x0d]; // inc eax; jmp 0x401020 (+0x0d from 0x401013)
    let c1_code: &[u8] = &[0x48, 0xc3]; // dec eax; ret
    let j2_code: &[u8] = &[0xff, 0x24, 0x8d, 0x08, 0x11, 0x40, 0x00];
    let c2_code: &[u8] = &[0x41, 0xc3]; // inc ecx; ret
    let c3_code: &[u8] = &[0x49, 0xc3]; // dec ecx; ret

    // Part 1: same function F reaches two adjacent unbounded switches J1 and J2, with J1's case
    // C0 at a lower address joining into J2. Trimming keeps J1 -> [C0, C1] and J2 -> [C2, C3],
    // marks both in `incomplete_jumps`, creates NO phantom loop heads at C0/C1, and marks NO
    // trimmed case as `OUTSIDE` in `Kept::new`.
    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: F,
        code_memory: 0x401000..0x402000,
        reloc_code: vec![(T, C0), (T + 4, C1), (T + 8, C2), (T + 12, C3)],
        ..Default::default()
    });
    state.mem.reserve("code".into(), 0x401000, 0x1000);
    state.mem.write_bytes(J1, j1_code);
    state.mem.write_bytes(C0, c0_code);
    state.mem.write_bytes(C1, c1_code);
    state.mem.write_bytes(J2, j2_code);
    state.mem.write_bytes(C2, c2_code);
    state.mem.write_bytes(C3, c3_code);
    state.mem.write_bytes(T, &table);
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(F))],
        ..Default::default()
    });

    assert!(state.incomplete_jumps.contains(&J1));
    assert!(state.incomplete_jumps.contains(&J2));

    let cg = super::CodeGen::new(&state, false, false, false);
    let part = cg.partition(true, Some(super::Target::Native), None);
    assert!(part.incomplete_jumps.contains(&J1));
    assert!(part.incomplete_jumps.contains(&J2));
    assert_eq!(
        part.jump_targets.get(&J1).map(Vec::as_slice),
        Some(&[C0, C1][..]),
        "H251: J1 must keep only its trimmed targets [C0, C1]"
    );
    assert_eq!(
        part.jump_targets.get(&J2).map(Vec::as_slice),
        Some(&[C2, C3][..]),
        "H251: J2 must not attach J1's lower-address cases [C0, C1]"
    );
    let f = part.funcs.iter().find(|f| f.entry == F).unwrap();
    assert!(
        func::loop_heads(f, &part, &state.blocks).is_empty(),
        "H251: J2 must not turn J1's lower-address cases into phantom loop heads"
    );
    let native = Kept::new(
        &part,
        &state.blocks,
        &state.taken,
        &state.resolved_indirect,
        false,
        &|_, _| kept::Leaves::No,
    );
    for c in [C0, C1, C2, C3] {
        assert!(
            !native.keeps(c),
            "H251: trimmed internal switch case {c:#x} must stay unkept"
        );
    }
    // H262: inspect each switch block's lowered IR branches separately (not pooled across jumps).
    let r = cg.try_ir(f, &part, &state.blocks).unwrap();
    let block_direct_targets = |pc: u32| -> std::collections::BTreeSet<u32> {
        let b = r.blocks.iter().find(|b| b.pc == pc).unwrap();
        b.ops
            .iter()
            .filter_map(|op| match op {
                crate::ir::Op::Br(crate::ir::Target::Block(e))
                | crate::ir::Op::BrIf(_, crate::ir::Target::Block(e)) => {
                    Some(r.blocks[e.to as usize].pc)
                }
                _ => None,
            })
            .collect()
    };
    let block_has_incomplete_exit = |pc: u32| -> bool {
        let b = r.blocks.iter().find(|b| b.pc == pc).unwrap();
        b.ops.iter().any(|op| {
            matches!(
                op,
                crate::ir::Op::Br(crate::ir::Target::Out(x)) if x.incomplete
            )
        })
    };
    assert_eq!(
        block_direct_targets(J1),
        [C0, C1].into_iter().collect(),
        "H251/H262: J1 must branch directly only to [C0, C1]"
    );
    assert_eq!(
        block_direct_targets(J2),
        [C2, C3].into_iter().collect(),
        "H251/H262: J2 must branch directly only to [C2, C3]"
    );
    assert!(
        block_has_incomplete_exit(J1) && block_has_incomplete_exit(J2),
        "H251: both trimmed switches must keep a reachable incomplete fallback exit"
    );

    // Part 2: two separate functions F1 (jmp [eax*4+T]) and F2 (jmp [ecx*4+T+8]) with adjacent
    // tables in memory. Both go through the real `CodeGen::partition` path.
    let mut s2 = State::default();
    s2.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: J1,
        code_memory: 0x401000..0x402000,
        reloc_code: vec![(T, C0), (T + 4, C1), (T + 8, C2), (T + 12, C3)],
        ..Default::default()
    });
    s2.mem.reserve("code".into(), 0x401000, 0x1000);
    s2.mem.write_bytes(J1, j1_code);
    s2.mem.write_bytes(J2, j2_code);
    for (c, bytes) in [(C0, c1_code), (C1, c1_code), (C2, c2_code), (C3, c3_code)] {
        s2.mem.write_bytes(c, bytes);
    }
    s2.mem.write_bytes(T, &table);
    s2.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(J1)),
            EntryPoint::Single(IP::Flat(J2)),
        ],
        ..Default::default()
    });
    let cg2 = super::CodeGen::new(&s2, false, false, false);
    let part2 = cg2.partition(true, Some(super::Target::Native), None);
    assert!(part2.incomplete_jumps.contains(&J1));
    assert!(part2.incomplete_jumps.contains(&J2));
    assert_eq!(
        part2.jump_targets.get(&J1).map(Vec::as_slice),
        Some(&[C0, C1][..])
    );
    assert_eq!(
        part2.jump_targets.get(&J2).map(Vec::as_slice),
        Some(&[C2, C3][..])
    );
    let native2 = Kept::new(
        &part2,
        &s2.blocks,
        &s2.taken,
        &s2.resolved_indirect,
        false,
        &|_, _| kept::Leaves::No,
    );
    for c in [C0, C1, C2, C3] {
        assert!(
            !native2.keeps(c),
            "H251 separate-function tables: trimmed target {c:#x} must stay unkept"
        );
    }

    // Part 2b: split function (via real `CodeGen::partition` with a small chunk limit) where J1
    // and J2 live in sibling chunks: trimmed targets in sibling chunks are NOT marked OUTSIDE.
    let part_split = cg.partition(false, None, Some(3));
    assert!(
        part_split.funcs.len() >= 2 && !part_split.split.is_empty(),
        "limit=3 must split F into multiple chunks"
    );
    let native_split = Kept::new(
        &part_split,
        &state.blocks,
        &state.taken,
        &state.resolved_indirect,
        false,
        &|_, _| kept::Leaves::No,
    );
    for c in [C0, C1, C2, C3] {
        assert!(
            !native_split.keeps(c),
            "H251 split-function: trimmed target {c:#x} in sibling chunk must not be marked OUTSIDE"
        );
    }

    // Part 3: when both adjacent switches are bounded, neither is incomplete and internal cases
    // stay unkept.
    const B1: u32 = 0x401000;
    const B2: u32 = 0x401020;
    const BDEF: u32 = 0x401038;
    const BC0: u32 = 0x401040;
    const BC1: u32 = 0x401048;
    const BC2: u32 = 0x401050;
    const BC3: u32 = 0x401058;
    let mut btable = Vec::new();
    for target in [BC0, BC1, BC2, BC3] {
        btable.extend(target.to_le_bytes());
    }
    let mut s3 = State::default();
    s3.module = Module::Windows(WindowsModule {
        bits: 32,
        image_base: 0x400000,
        entry_point: B1,
        code_memory: 0x401000..0x402000,
        reloc_code: vec![(T, BC0), (T + 4, BC1), (T + 8, BC2), (T + 12, BC3)],
        ..Default::default()
    });
    s3.mem.reserve("code".into(), 0x401000, 0x1000);
    // B1 (0x401000): cmp eax, 1; ja BDEF (+0x33 from 0x401005); jmp [eax*4 + T]
    s3.mem.write_bytes(
        B1,
        &[
            0x83, 0xf8, 0x01, 0x77, 0x33, 0xff, 0x24, 0x85, 0x00, 0x11, 0x40, 0x00,
        ],
    );
    // B2 (0x401020): cmp ecx, 1; ja BDEF (+0x13 from 0x401025); jmp [ecx*4 + T + 8]
    s3.mem.write_bytes(
        B2,
        &[
            0x83, 0xf9, 0x01, 0x77, 0x13, 0xff, 0x24, 0x8d, 0x08, 0x11, 0x40, 0x00,
        ],
    );
    s3.mem.write_bytes(BDEF, &[0x31, 0xc0, 0xc3]);
    for c in [BC0, BC1, BC2, BC3] {
        s3.mem.write_bytes(c, c2_code);
    }
    s3.mem.write_bytes(T, &btable);
    s3.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(B1)),
            EntryPoint::Single(IP::Flat(B2)),
        ],
        ..Default::default()
    });
    assert!(s3.incomplete_jumps.is_empty());
    let cg3 = super::CodeGen::new(&s3, false, false, false);
    let part3 = cg3.partition(true, Some(super::Target::Native), None);
    assert!(part3.incomplete_jumps.is_empty());
    let native3 = Kept::new(
        &part3,
        &s3.blocks,
        &s3.taken,
        &s3.resolved_indirect,
        false,
        &|_, _| kept::Leaves::No,
    );
    for c in [BC0, BC1, BC2, BC3] {
        assert!(
            !native3.keeps(c),
            "bounded adjacent tables must keep internal case {c:#x} unkept"
        );
    }
}
