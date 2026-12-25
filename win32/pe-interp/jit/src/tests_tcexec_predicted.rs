//! A call through a pointer whose targets a profile predicted (llvm_body.rs `call_predicted`):
//! the target is compared with each, and a predicted one is called by its body with the
//! registers in host registers, as a direct call is. Any other target goes through the
//! runtime. Compared with the interpreter on a hit, on both kinds of miss and at the depth
//! bound (deusex-web issue 3023).

use crate::calls::X86_64_CHECKED;
use crate::tests_tcexec_body::{at, link_predicted, link_predicted_row, none};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b};
use iced_x86::code_asm::*;
use std::collections::HashMap;

/// The caller loads the target from memory, so only the prediction knows it. Function 1 is
/// predicted, 2 is lowered and isn't, 3 stayed in Rust mode.
#[test]
fn a_predicted_call_is_direct() {
    let _serial = crate::tests_exec::serial();
    let make = || {
        let caller = b(|a| {
            a.mov(ebx, dword_ptr(DATA))?;
            a.push(ecx)?;
            a.call(ebx)?;
            a.add(eax, edx)?;
            a.pop(ecx)?;
            a.ret()
        });
        let predicted = b(|a| {
            a.add(edx, eax)?;
            a.xor(ah, dl)?;
            a.mov(esi, dword_ptr(esp + 4))?;
            a.ret()
        });
        let other = b(|a| {
            a.sub(edx, ecx)?;
            a.lea(edi, dword_ptr(edi + edx * 2 + 3))?;
            a.ret()
        });
        let rust = b(|a| {
            a.imul_2(edx, eax)?;
            a.ret()
        });
        (vec![caller, predicted, other], vec![rust])
    };
    let (funs, rust) = make();
    let Some(mut l) = link_predicted(
        "body_predicted",
        funs,
        rust,
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
    ) else {
        return;
    };
    // One call of the predicted body, made in the caller, with no native depth check.
    let direct = format!("@tr_{:x}(", at(1));
    let text = &l.text[0];
    let calls: Vec<&str> = (text.lines())
        .filter(|l| l.contains(" call ") && l.contains(&direct))
        .collect();
    assert_eq!(calls.len(), 1, "{text}");
    assert!(text.contains(&format!("i32 {}, label %", at(1))), "{text}");
    assert!(!text.contains("@tcir_max_depth"), "{text}");
    for target in [at(1), at(2), at(3)] {
        let to = move |ctx: &mut runtime::Context| ctx.memory.write::<u32>(DATA, target);
        l.run(DONE, to);
    }
    // On the explicit finite-depth checked row, the bound still refuses every target.
    let (funs, rust) = make();
    let mut lc = link_predicted_row(
        "body_predicted_checked",
        funs,
        rust,
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
        &X86_64_CHECKED,
    )
    .unwrap();
    for target in [at(1), at(2), at(3)] {
        let to = move |ctx: &mut runtime::Context| ctx.memory.write::<u32>(DATA, target);
        lc.run(DONE, to);
        unsafe { *lc.m.limit = 2 };
        lc.run(target, to);
        unsafe { *lc.m.limit = 9 };
    }
}

/// Recursion through a pointer: each level calls the predicted body, its own.
#[test]
fn predicted_recursion() {
    let _serial = crate::tests_exec::serial();
    let outer = b(|a| {
        a.mov(dword_ptr(DATA), at(1))?;
        a.call(at(1) as u64)?;
        a.test(eax, eax)?;
        a.ret()
    });
    let fib = b(|a| {
        let mut small = a.create_label();
        a.and(ecx, 7)?;
        a.cmp(ecx, 2)?;
        a.jb(small)?;
        a.push(ecx)?;
        a.dec(ecx)?;
        a.call(dword_ptr(DATA))?;
        a.mov(ecx, dword_ptr(esp))?;
        a.mov(dword_ptr(esp), eax)?;
        a.sub(ecx, 2)?;
        a.call(dword_ptr(DATA))?;
        a.pop(edx)?;
        a.add(eax, edx)?;
        a.ret()?;
        a.set_label(&mut small)?;
        a.mov(eax, ecx)?;
        a.ret()
    });
    let Some(mut l) = link_predicted(
        "body_predicted_recursion",
        vec![outer, fib],
        vec![],
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
    ) else {
        return;
    };
    // In the body for the function's start, one for each call.
    let direct = format!("@tr_{:x}(", at(1));
    let calls = (l.text[1].lines())
        .skip_while(|l| !(l.starts_with("define ") && l.contains(&direct)))
        .take_while(|l| *l != "}")
        .filter(|l| l.contains(" call ") && l.contains(&direct))
        .count();
    assert_eq!(calls, 2, "{}", l.text[1]);
    l.run(DONE, none);
    assert_eq!(l.ctx.depth, 2);
}
