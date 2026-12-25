//! A function that reads the flags it is entered with gets its caller's, whichever way the direct
//! call to it is emitted: with the registers in host registers, or through the CPU state, as in the
//! modules ARM64 compiles. Those have a way of their own for most shapes of caller and callee; each
//! case here is one that the shared cases don't have.

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::code_asm::{dword_ptr, eax, ecx, edi, edx};

fn shapes() -> Vec<Case> {
    let cases: &[(&'static str, &[Body])] = &[
        // One block, called once: called, not copied into the caller.
        (
            "flags_into_a_lone_call",
            &[
                |a, e| {
                    let mut borrow = a.create_label();
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.test(eax, eax)?;
                    a.jnz(borrow)?;
                    a.mov(eax, 7)?;
                    a.set_label(&mut borrow)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, _| {
                    a.sbb(eax, eax)?;
                    a.and(eax, 0x11)?;
                    a.ret()
                },
            ],
        ),
        // Each level reads the flags of the one above.
        (
            "flags_down_a_recursion",
            &[
                |a, e| {
                    a.xor(edx, edx)?;
                    a.mov(eax, 3)?;
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), edx)?;
                    a.ret()
                },
                |a, e| {
                    let mut done = a.create_label();
                    a.adc(edx, 0x10)?;
                    a.sub(eax, 1)?;
                    a.jz(done)?;
                    a.cmp(eax, 2)?;
                    a.call(e.at[1] as u64)?;
                    a.set_label(&mut done)?;
                    a.ret()
                },
            ],
        ),
        // A helper that calls on one path only, in a loop: copied into its caller, its own call
        // through the runtime.
        (
            "flags_through_a_helper",
            &[
                |a, e| {
                    let mut again = a.create_label();
                    a.xor(edx, edx)?;
                    a.mov(ecx, 4)?;
                    a.set_label(&mut again)?;
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.sub(ecx, 1)?;
                    a.jnz(again)?;
                    a.mov(dword_ptr(edi), edx)?;
                    a.ret()
                },
                |a, e| {
                    let mut below = a.create_label();
                    a.jb(below)?;
                    a.cmp(ecx, 4)?;
                    a.call(e.at[2] as u64)?;
                    a.set_label(&mut below)?;
                    a.ret()
                },
                |a, _| {
                    a.adc(edx, 0x100)?;
                    a.ret()
                },
            ],
        ),
        // Wrappers, copied into their caller with the function at their end.
        (
            "flags_down_a_chain",
            &[
                |a, e| {
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    a.push(edx)?;
                    a.call(e.at[2] as u64)?;
                    a.pop(edx)?;
                    a.ret()
                },
                |a, _| {
                    a.sbb(eax, eax)?;
                    a.ret()
                },
            ],
        ),
        // The comparison is made in the round before.
        (
            "flags_of_the_last_round",
            &[
                |a, e| {
                    let mut again = a.create_label();
                    let mut end = a.create_label();
                    a.xor(edx, edx)?;
                    a.mov(ecx, 5)?;
                    a.set_label(&mut again)?;
                    a.call(e.at[1] as u64)?;
                    a.sub(ecx, 1)?;
                    a.jz(end)?;
                    a.cmp(ecx, 3)?;
                    a.jmp(again)?;
                    a.set_label(&mut end)?;
                    a.mov(dword_ptr(edi), edx)?;
                    a.ret()
                },
                |a, _| {
                    a.adc(edx, 0x10)?;
                    a.ret()
                },
            ],
        ),
    ];
    let of = |&(name, fns): &(_, &[Body])| case(name, &[], fns);
    cases.iter().map(of).collect()
}

#[test]
fn a_direct_callee_gets_the_flags_it_reads() {
    for target in [HOST, "riscv64gc-unknown-linux-gnu"] {
        in_child("flags::child", &[("TC_REFUSED_TARGET", target)]);
    }
}

#[test]
#[ignore = "a_direct_callee_gets_the_flags_it_reads runs it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let mut v = cases();
    v.retain(|c| c.name.starts_with("flags_") && c.undefined_flags.is_none());
    v.extend(shapes());
    let p = program(v);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let bad = run_all(&p, load(&out));
    let target = std::env::var("TC_REFUSED_TARGET");
    assert!(bad.is_empty(), "{target:?}:\n{}", bad.join("\n"));
}
