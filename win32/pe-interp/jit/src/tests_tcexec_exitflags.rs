//! The flags at a function's ways out (deusex-web ticket 3098, design 01-flags-at-exits): a
//! call to a function that reads no flags at its entry, a call through a pointer and a jump
//! table's other addresses take none (front::Formed::need), so nothing builds the flags word
//! for them; a call to a function that reads them still hands the whole word.

use std::collections::HashSet;

use crate::tests_tcexec_fns::{CODE, blocks_of};
use crate::tests_tcexec_rep::optimized;
use crate::{front, ir, llvm};

/// The optimized module of the function in `code` at CODE, its blocks starting at `leaders`
/// too, with the jump table `jumps`, the callees that read flags `reads` (None: as the JIT and
/// DOS programs, every way out reads all) and whether a caller reads the flags it returns.
fn module(
    code: &[u8],
    leaders: &[u32],
    jumps: &[(u32, Vec<u32>)],
    reads: Option<&[u32]>,
    returns: bool,
    name: &str,
) -> Option<String> {
    let blocks = blocks_of(code, CODE, leaders);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_jumps(jumps.iter().cloned().collect());
    let f = match reads {
        Some(r) => f.with_call_reads(r.iter().copied().collect::<HashSet<u32>>(), returns),
        None => f,
    };
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let (ll, _) = llvm::module_tc_linked(
        &r,
        &Default::default(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    optimized(&ll, name)
}

/// PF is the one flag only the word needs (`llvm.ctpop`): built for a way out that reads the
/// flags, and for none else here.
fn builds_word(ll: &str) -> bool {
    ll.contains("llvm.ctpop")
}

/// `sub eax, ebx; call <callee>; mov eax, ecx; ret`.
#[test]
fn tc_flags_at_calls() {
    // call dword [esi]
    let pointer = [0x29, 0xd8, 0xff, 0x16, 0x89, 0xc8, 0xc3];
    let callee = CODE + 0x800;
    let mut direct = vec![0x29, 0xd8, 0xe8];
    direct.extend(callee.wrapping_sub(CODE + 7).to_le_bytes());
    direct.extend([0x89, 0xc8, 0xc3]);
    for (what, code, next, reads, built) in [
        ("pointer, the JIT's rule", &pointer[..], 4, None, true),
        ("pointer", &pointer[..], 4, Some(&[callee][..]), false),
        ("direct, reads none", &direct[..], 7, Some(&[][..]), false),
        (
            "direct, reads them",
            &direct[..],
            7,
            Some(&[callee][..]),
            true,
        ),
    ] {
        let Some(ll) = module(code, &[CODE + next], &[], reads, false, "tc_flags_at_calls") else {
            return;
        };
        assert_eq!(builds_word(&ll), built, "{what}:\n{ll}");
    }
}

/// `cmp edx, 5; ja out; jmp [edx*4 + table]`, each arm and `out` writing the flags before its
/// ret: only `ja` reads the compare's, unless the table's other addresses are taken to.
#[test]
fn tc_flags_at_a_jump_table() {
    const TABLE: u32 = 0x9000;
    let mut code = vec![0x83, 0xfa, 0x05, 0x77, 0x0e, 0xff, 0x24, 0x95];
    code.extend(TABLE.to_le_bytes());
    // arm 0: xor eax, eax; ret. arm 1: or eax, 1; ret. out: xor eax, eax; ret.
    code.extend([0x31, 0xc0, 0xc3, 0x83, 0xc8, 0x01, 0xc3, 0x31, 0xc0, 0xc3]);
    let arms = vec![CODE + 12, CODE + 15];
    for (what, reads, table, built) in [
        ("the JIT's rule", None, arms.clone(), true),
        ("every target a block", Some(&[][..]), arms.clone(), false),
        // A target that isn't one of the function's blocks may read them.
        (
            "a target elsewhere",
            Some(&[][..]),
            vec![CODE + 12, CODE + 0x800],
            true,
        ),
    ] {
        let jumps = [(CODE + 5, table)];
        let Some(ll) = module(
            &code,
            &arms,
            &jumps,
            reads,
            false,
            "tc_flags_at_a_jump_table",
        ) else {
            return;
        };
        assert_eq!(builds_word(&ll), built, "{what}:\n{ll}");
    }
}

/// `sub eax, ebx; ret`: the return hands the flags back only when a caller reads them.
#[test]
fn tc_flags_at_a_return() {
    let code = [0x29, 0xd8, 0xc3];
    for (what, reads, returns, built) in [
        ("the JIT's rule", None, false, true),
        ("a caller reads them", Some(&[][..]), true, true),
        ("no caller reads them", Some(&[][..]), false, false),
    ] {
        let Some(ll) = module(&code, &[], &[], reads, returns, "tc_flags_at_a_return") else {
            return;
        };
        assert_eq!(builds_word(&ll), built, "{what}:\n{ll}");
    }
}

/// `sub ecx, ebx; div esi; ret`: a divide error's handler isn't handed the flags.
#[test]
fn tc_flags_at_a_divide() {
    let code = [0x29, 0xd9, 0xf7, 0xf6, 0xc3];
    for (what, reads, built) in [
        ("the JIT's rule", None, true),
        ("tc's", Some(&[][..]), false),
    ] {
        let Some(ll) = module(&code, &[], &[], reads, false, "tc_flags_at_a_divide") else {
            return;
        };
        assert_eq!(builds_word(&ll), built, "{what}:\n{ll}");
    }
}
