//! `push L; ret`: a return that isn't the function's own but goes on at L, a function by itself
//! (called directly too). What L reads there is the first function's caller's.

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type R = Result<(), IcedError>;

/// Reads its first argument, then goes on at the function at `e.at[3]`.
fn always(a: &mut CodeAssembler, e: &Env) -> R {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.mov(dword_ptr(edi), eax)?;
    a.push(e.at[3])?;
    a.ret()
}

/// The same for odd eax; else it returns by itself.
fn sometimes(a: &mut CodeAssembler, e: &Env) -> R {
    let mut go = a.create_label();
    a.test(al, 1)?;
    a.jne(go)?;
    a.ret()?;
    a.set_label(&mut go)?;
    always(a, e)
}

/// The caller, which changes the second argument in place, so that it is worth a register there;
/// the function between; one that calls the last directly; the last, which reads the second
/// argument.
fn functions(between: Body) -> [Body; 4] {
    [
        |a, e| {
            a.push(edx)?;
            a.add(dword_ptr(esp), 5)?;
            a.push(ecx)?;
            a.call(e.at[1] as u64)?;
            a.pop(ecx)?;
            a.pop(edx)?;
            a.mov(dword_ptr(edi + 8), edx)?;
            a.ret()
        },
        between,
        |a, e| {
            a.push(edx)?;
            a.push(ecx)?;
            a.call(e.at[3] as u64)?;
            a.add(esp, 8)?;
            a.ret()
        },
        |a, _| {
            a.mov(eax, dword_ptr(esp + 8))?;
            a.mov(dword_ptr(edi + 4), eax)?;
            a.ret()
        },
    ]
}

#[test]
fn code_returned_to_reads_an_argument() {
    in_child("elsewhere::child", &[]);
}

#[test]
#[ignore = "the test above runs it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let p = program(vec![
        case("always", &[], &functions(always)),
        case("sometimes", &[], &functions(sometimes)),
    ]);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let l = load(&out);
    for (c, at) in p.cases.iter().zip(&p.at) {
        let compiled = at.iter().all(|a| l.owner[a].is_some());
        assert!(compiled, "{}: not compiled", c.name);
    }
    let bad = run_all(&p, l);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
