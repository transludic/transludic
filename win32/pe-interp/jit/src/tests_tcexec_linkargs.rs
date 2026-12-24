//! Stack arguments passed to a linked `_fast` entry as words (llvm_args.rs). While guests take
//! turns the callee uses the caller's word; parallel guests read the guest stack. A word the
//! caller or the callee changed is read from the stack in both modes. Compared with the
//! interpreter and with what the bodies compute.

use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DONE, SPAN, b, check_linked_call, install_leaf, load_modules, stubs,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::BTreeSet;

const TARGET: u32 = CODE + SPAN;

const VALUES: [u32; 8] = [
    0,
    1,
    0x55,
    0x8000_0000,
    0xffff_ffff,
    0x1234_5678,
    0x0000_7f80,
    0xcafe_f00d,
];

/// `test edx,edx; jz push; xor eax,edx; push: push eax; push ecx`, with `patch`:
/// `mov byte [esp+1],0x77`; then `call TARGET; add edi,eax; ret`.
fn caller(patch: bool) -> Asm {
    b(move |a| {
        let mut push = a.create_label();
        a.test(edx, edx)?;
        a.jz(push)?;
        a.xor(eax, edx)?;
        a.set_label(&mut push)?;
        a.push(eax)?;
        a.push(ecx)?;
        if patch {
            a.mov(byte_ptr(esp + 1), 0x77)?;
        }
        a.call(TARGET as u64)?;
        a.add(edi, eax)?;
        a.ret()
    })
}

/// The label a branch operand (`label %name`) names.
fn label(operand: &str) -> &str {
    operand.strip_prefix("label %").unwrap_or_else(|| {
        panic!("not a label: {operand}");
    })
}

/// The block named `name`, up to and including its branch.
fn block<'a>(ll: &'a str, name: &str) -> &'a str {
    let (_, rest) = ll.split_once(&format!("\n{name}:\n")).unwrap();
    let (body, _) = rest.split_once("\n  br ").unwrap();
    body
}

/// How many arguments the callee takes as a word. Checks each: the word while guests take turns
/// (tcir_parallel is 0), else a volatile read of the guest stack.
fn argument_sites(ll: &str) -> usize {
    assert_eq!(
        ll.matches("%serial_args = icmp eq i8 %parallel_args, 0\n")
            .count(),
        1,
        "{ll}"
    );
    let mut sites = 0;
    for l in ll.lines().filter(|l| l.contains("br i1 %serial_args, ")) {
        let mut to = l.trim().split(", ").skip(1);
        let (serial, shared) = (label(to.next().unwrap()), label(to.next().unwrap()));
        assert!(serial.contains("_arg_ready"), "the wrong way round: {l}");
        assert!(shared.contains("_arg_read"), "{l}");
        assert!(!shared.contains("_arg_ready"), "the wrong way round: {l}");
        assert!(
            block(ll, shared).contains(" = load volatile i"),
            "a parallel guest reads its argument\n{ll}"
        );
        let (_, join) = ll.split_once(&format!("\n{serial}:\n")).unwrap();
        let phi = join.lines().next().unwrap();
        assert!(
            phi.contains(&format!("phi i32 [ %word{sites}, ")),
            "the caller's word: {phi}"
        );
        sites += 1;
    }
    sites
}

/// Link the two functions and run them in both modes, also with the call blocked by the depth
/// limit. `words` arguments are passed as words, and `want` is the callee's result, given the
/// two pushed values (the last pushed first).
fn check(name: &str, patch: bool, callee: Asm, words: usize, want: impl Fn(u32, u32) -> u32) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = [
        install_leaf(&mut ctx, CODE, caller(patch)),
        install_leaf(&mut ctx, TARGET, callee),
    ];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let [caller, callee] = [&regions[0], &regions[1]]
        .map(|r| llvm::module_tc_linked(r, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &plan).0);
    assert!(
        caller.contains("call { i32, i32 } @t_1200_fast("),
        "{caller}"
    );
    assert_eq!(argument_sites(&callee), words, "{callee}");
    let Some(m) = load_modules(&[&caller, &callee, &stubs(&BTreeSet::new())], name, &[CODE]) else {
        return;
    };
    for (limit, end) in [(2, TARGET), (3, DONE)] {
        for parallel in [0, 1] {
            unsafe {
                *m.limit = limit;
                *m.parallel = parallel;
            }
            for (i, value) in VALUES.into_iter().enumerate() {
                let (first, second, flip) = (value, value.rotate_left(16), i as u32 % 2);
                let fallback = check_linked_call(&mut ctx, &m, CODE, end, |ctx| {
                    ctx.cpu.regs.eax = second;
                    ctx.cpu.regs.ecx = first;
                    ctx.cpu.regs.edx = flip;
                });
                assert!(!fallback, "{name}: the call left the linked code");
                if end == DONE {
                    assert_eq!(
                        ctx.cpu.regs.eax,
                        want(first, second ^ flip),
                        "{name}: {first:#x}, {second:#x}, parallel {parallel}"
                    );
                }
            }
        }
    }
}

#[test]
fn linked_arguments_follow_the_mode() {
    let callee = b(|a| {
        a.movzx(eax, byte_ptr(esp + 4))?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.ret_1(8)
    });
    check("linkargs_mode", false, callee, 2, |x, y| {
        (x & 0xff).wrapping_add(y)
    });
}

#[test]
fn linked_callee_overwrites_its_argument() {
    // One byte: lowering forwards a whole word to the second read, and no load is left.
    let callee = b(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.mov(byte_ptr(esp + 5), 0x77)?;
        a.add(eax, dword_ptr(esp + 4))?;
        a.ret_1(8)
    });
    check("linkargs_overwrite", false, callee, 1, |x, _| {
        x.wrapping_add((x & !0xff00) | 0x7700)
    });
}

#[test]
fn linked_caller_changes_a_pushed_byte() {
    let callee = b(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.ret_1(8)
    });
    check("linkargs_partial", true, callee, 1, |x, y| {
        ((x & !0xff00) | 0x7700).wrapping_add(y)
    });
}
