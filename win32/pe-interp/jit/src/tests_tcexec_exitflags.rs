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

/// Whether the optimized IR stores to the flags word at `st + 52`.
fn stores_flags(ll: &str) -> bool {
    let to = format!(", i64 {}", ir::S_FLAGS);
    let mut ptrs: Vec<&str> = Vec::new();
    for line in ll.lines() {
        let t = line.trim();
        if t.ends_with(&to)
            && let Some((lhs, _)) = t.split_once(" = getelementptr")
        {
            ptrs.push(lhs.trim());
        }
    }
    ll.lines().any(|line| {
        let t = line.trim();
        t.starts_with("store ")
            && ptrs
                .iter()
                .any(|p| t.contains(&format!("ptr {p},")) || t.ends_with(&format!("ptr {p}")))
    })
}

/// Direct and indirect tail jumps: non-reading direct targets and entry-ESP pointer tail calls
/// drop arithmetic flags; flag-reading targets, indirect returns (`pop ecx; jmp ecx`) and
/// unknown scaled-index jumps keep them.
#[test]
fn tc_flags_at_tail_jumps() {
    let target = CODE + 0x800;
    // sub eax, ebx; jmp target
    let mut direct = vec![0x29, 0xd8, 0xe9];
    direct.extend(target.wrapping_sub(CODE + 7).to_le_bytes());
    // sub eax, ebx; jmp eax  (ESP == entry ESP -> pointer tail call)
    let ptr_tail = [0x29, 0xd8, 0xff, 0xe0];
    // push ebp; mov ebp, esp; sub eax, ebx; pop ebp; jmp [ecx+4]  (ESP == entry ESP)
    let frame_tail = [0x55, 0x89, 0xe5, 0x29, 0xd8, 0x5d, 0xff, 0x61, 0x04];
    // sub eax, ebx; pop ecx; jmp ecx  (ESP == entry ESP + 4 -> indirect return, keep flags)
    let ind_ret = [0x29, 0xd8, 0x59, 0xff, 0xe1];
    // sub eax, ebx; jmp [edx*4 + 0x9000]  (scaled index without known table -> keep flags)
    let mut unk_table = vec![0x29, 0xd8, 0xff, 0x24, 0x95];
    unk_table.extend(0x9000u32.to_le_bytes());
    for (what, code, reads, built, stores) in [
        (
            "direct tail, non-reader",
            &direct[..],
            Some(&[][..]),
            false,
            false,
        ),
        (
            "direct tail, reader",
            &direct[..],
            Some(&[target][..]),
            true,
            true,
        ),
        (
            "pointer tail at entry esp",
            &ptr_tail[..],
            Some(&[][..]),
            false,
            false,
        ),
        (
            "frame pointer tail at entry esp",
            &frame_tail[..],
            Some(&[][..]),
            false,
            false,
        ),
        (
            "pop+jmp indirect return",
            &ind_ret[..],
            Some(&[][..]),
            true,
            true,
        ),
        (
            "unknown scaled-index jump",
            &unk_table[..],
            Some(&[][..]),
            true,
            true,
        ),
    ] {
        let Some(ll) = module(code, &[], &[], reads, false, "tc_flags_at_tail_jumps") else {
            return;
        };
        assert_eq!(builds_word(&ll), built, "{what} (ctpop):\n{ll}");
        assert_eq!(stores_flags(&ll), stores, "{what} (st+52):\n{ll}");
    }
}

/// `rep movsd` and `div`: when arithmetic flags are dead afterwards, nothing builds them; when
/// a following `jc` reads CF, CF (`icmp ult`) IS built so the branch sees the exact carry.
#[test]
fn tc_flags_at_rep_and_div() {
    // sub eax, ebx; rep movsd; xor eax, eax; ret
    let rep_dead = [0x29, 0xd8, 0xf3, 0xa5, 0x31, 0xc0, 0xc3];
    // sub eax, ebx; rep movsd; jc +3; xor eax, eax; ret; ret
    let rep_live = [0x29, 0xd8, 0xf3, 0xa5, 0x72, 0x03, 0x31, 0xc0, 0xc3, 0xc3];
    // sub ecx, ebx; div esi; add eax, 1; ret
    let div_dead = [0x29, 0xd9, 0xf7, 0xf6, 0x83, 0xc0, 0x01, 0xc3];
    // sub ecx, ebx; div esi; jc +3; xor eax, eax; ret; ret
    let div_live = [0x29, 0xd9, 0xf7, 0xf6, 0x72, 0x03, 0x31, 0xc0, 0xc3, 0xc3];
    let has_cf =
        |ll: &str| ll.contains("icmp ult i32 %e0, %e3") || ll.contains("icmp ult i32 %e1, %e3");
    for (what, code, leaders, needs_cf) in [
        (
            "rep movsd, flags dead",
            &rep_dead[..],
            &[CODE + 4][..],
            false,
        ),
        (
            "rep movsd, jc reads CF",
            &rep_live[..],
            &[CODE + 4, CODE + 6, CODE + 9][..],
            true,
        ),
        ("div, flags dead", &div_dead[..], &[][..], false),
        (
            "div, jc reads CF",
            &div_live[..],
            &[CODE + 6, CODE + 9][..],
            true,
        ),
    ] {
        let Some(ll) = module(
            code,
            leaders,
            &[],
            Some(&[]),
            false,
            "tc_flags_at_rep_and_div",
        ) else {
            return;
        };
        assert!(!builds_word(&ll), "{what} should not compute PF:\n{ll}");
        assert_eq!(has_cf(&ll), needs_cf, "{what} (CF):\n{ll}");
    }
}

/// Loop with a jump table and a `div`: no `llvm.ctpop` in optimized text (portable, x86-64
/// body, wasm32 body), and no flag store on the loop or jump-table default arm.
#[test]
fn tc_flags_loop_table_and_div_have_no_flag_store() {
    const TABLE: u32 = 0x9000;
    // head (CODE):
    //   cmp edx, 1          ; 83 fa 01
    //   ja done             ; 77 0c  (target = CODE + 17)
    //   jmp [edx*4 + TABLE] ; ff 24 95 <TABLE>  (5..12)
    // arm0 (CODE + 12):
    //   div esi             ; f7 f6  (12..14)
    //   dec ecx             ; 49     (14..15)
    //   jnz head            ; 75 ef  (15..17, target = CODE)
    // done (CODE + 17):
    //   xor eax, eax        ; 31 c0
    //   ret                 ; c3
    let mut code = vec![0x83, 0xfa, 0x01, 0x77, 0x0c, 0xff, 0x24, 0x95];
    code.extend(TABLE.to_le_bytes());
    code.extend([0xf7, 0xf6, 0x49, 0x75, 0xef, 0x31, 0xc0, 0xc3]);
    let leaders = [CODE + 5, CODE + 12, CODE + 17];
    let jumps = [(CODE + 5, vec![CODE + 12, CODE + 17])];
    let blocks = blocks_of(&code, CODE, &leaders);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_jumps(jumps.into_iter().collect())
        .with_call_reads(HashSet::new(), false);
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let (ll_port, _) = llvm::module_tc_linked(
        &r,
        &Default::default(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    let Some(opt_port) = optimized(&ll_port, "tc_flags_loop_port") else {
        return;
    };
    assert!(!builds_word(&opt_port), "portable ctpop:\n{opt_port}");

    let by_pc = [(r.pc, &r)].into_iter().collect();
    for (label, row) in [
        ("x86_64", &crate::calls::X86_64),
        ("aarch64", &crate::calls::ARM64),
        ("wasm32", &crate::calls::WASM32),
    ] {
        let mut plan = llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
        plan.registers = Some(row);
        plan.return_flags(Default::default());
        plan.read_flags(Default::default());
        let ll_body =
            llvm::module_tc_body(&r, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &plan, row);
        if let Some(opt_body) = optimized(&ll_body, &format!("tc_flags_loop_{label}")) {
            assert!(!builds_word(&opt_body), "{label} ctpop:\n{opt_body}");
            // Jump-table default arm (`b1_stay`) must not store st+52.
            if let Some(stay) = opt_body.split("b1_stay").nth(1) {
                let arm = stay.split("\n\n").next().unwrap_or("");
                assert!(
                    !arm.contains("i64 52"),
                    "{label} jump-table default stores flags:\n{arm}"
                );
            }
        }
    }
}

/// Guard before an instruction whose bytes were rewritten: `cmp eax, ebx; <guarded nop>; jc taken`
/// must hand the exact flags to the interpreter so it takes the same branch.
#[test]
fn tc_flags_preserved_at_guard() {
    // cmp eax, ebx; nop; jc +5; mov eax, 1; ret; mov eax, 2; ret
    let code = [
        0x39, 0xd8, // cmp eax, ebx (CODE)
        0x90, // nop (CODE + 2, guarded)
        0x72, 0x06, // jc CODE + 11 (CODE + 3)
        0xb8, 1, 0, 0, 0, 0xc3, // mov eax, 1; ret (CODE + 5)
        0xb8, 2, 0, 0, 0, 0xc3, // mov eax, 2; ret (CODE + 11)
    ];
    let blocks = blocks_of(&code, CODE, &[CODE + 5, CODE + 11]);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let check = front::ByteCheck {
        addr: CODE + 2,
        size: 1,
        mask: 0xff,
        val: 0x90,
    };
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_checks([(CODE + 2, vec![check])].into_iter().collect())
        .with_call_reads(HashSet::new(), false);
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    // The guard exit must keep non-zero flags so the interpreter sees CF from `cmp`.
    let guard_flags = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .find_map(|op| match op {
            ir::Op::BrIf(_, ir::Target::Out(x)) | ir::Op::Br(ir::Target::Out(x))
                if x.kind == ir::EXIT_GUARD =>
            {
                Some(x.flags)
            }
            _ => None,
        })
        .expect("guard exit present");
    assert_ne!(guard_flags, 0, "guard exit must keep live flags");
    let (ll, _) = llvm::module_tc_linked(
        &r,
        &Default::default(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    let Some(opt) = optimized(&ll, "tc_flags_preserved_at_guard") else {
        return;
    };
    assert!(stores_flags(&opt), "guard exit must store st+52:\n{opt}");
}
