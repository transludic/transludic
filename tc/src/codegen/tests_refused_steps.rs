//! A loop with an instruction left to an interpreter step (tcir_steps.rs; deusex-web issue 2958):
//! the runtime runs that instruction alone, and everything else runs as compiled code. The address
//! after it must be an entry for that (kept.rs): a dropped one is the interpreter's, which runs on
//! to the next entry, with the right result, so only the counter tells.

use super::tests_tcexec_refused_cases::Body;
use super::*;
use crate::codegen::Steps;
use iced_x86::IcedError;
use iced_x86::code_asm::{ax, dword_ptr, eax, ecx, edi, edx};

/// verr of a null selector clears ZF (Intel SDM vol. 2, VERR/VERW), and the runtime steps it.
fn verr_in_a_loop(a: &mut CodeAssembler, _: &Env) -> Result<(), IcedError> {
    let mut again = a.create_label();
    let mut readable = a.create_label();
    let mut next = a.create_label();
    a.mov(ecx, 5)?;
    a.xor(edx, edx)?;
    a.xor(eax, eax)?;
    a.set_label(&mut again)?;
    a.verr(ax)?;
    a.je(readable)?;
    a.add(edx, ecx)?;
    a.jmp(next)?;
    a.set_label(&mut readable)?;
    a.add(edx, 0x1000)?;
    a.set_label(&mut next)?;
    a.dec(ecx)?;
    a.jne(again)?;
    a.mov(dword_ptr(edi), edx)?;
    a.ret()
}

#[test]
fn a_step_comes_back_to_compiled_code() {
    in_child("steps::step_child", &[]);
}

#[test]
#[ignore = "a_step_comes_back_to_compiled_code runs it, with tc's environment"]
fn step_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let p = program(vec![Case {
        name: "a_step_in_a_loop",
        fns: vec![verr_in_a_loop as Body],
        alone: &[],
        jumps: &[],
        flags: false,
        import: None,
        known_wrong: None,
        undefined_flags: None,
    }]);
    translate_with(&p, &out, Some(Steps::default())).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let list = std::fs::read_to_string(out.join("ir/steps.txt")).unwrap();
    let sites = list.lines().filter(|l| !l.starts_with('#')).count();
    assert_eq!(sites, 1, "the function is lowered with one step: {list}");
    let l = load(&out);
    assert!(l.owner[&p.at[0][0]].is_some(), "the function is compiled");
    let bad = run_all(&p, l);
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    // 5 steps in each run; none of them went on in the interpreter.
    assert_eq!(
        runtime::interp_api::dropped_entries(),
        0,
        "{:x?}",
        l.dropped
    );
    assert!(
        !l.dropped.is_empty(),
        "no block of it is dropped: nothing is tested"
    );
}
