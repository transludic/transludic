//! A loop with an instruction left to an interpreter step (tcir_steps.rs; deusex-web issue 2958):
//! the runtime runs that instruction alone, and everything else runs as compiled code. The address
//! after it must be an entry for that (kept.rs): a dropped one is the interpreter's, which runs on
//! to the next entry, with the right result, so only the counter tells.

use super::tests_tcexec_refused_cases::Body;
use super::*;
use crate::codegen::Steps;
use iced_x86::IcedError;
use iced_x86::code_asm::{ax, dword_ptr, eax, ecx, edi, edx, qword_ptr, xmm0, xmm1};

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
    translate_with(&p, &out, Some(Steps::default()), true).unwrap();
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

/// SSE with an XMM operand, and the forms that need none.
fn sse_forms(a: &mut CodeAssembler, _: &Env) -> Result<(), IcedError> {
    a.addps(xmm0, xmm1)?;
    a.ldmxcsr(dword_ptr(edi))?;
    a.stmxcsr(dword_ptr(edi))?;
    a.cvttss2si(eax, dword_ptr(edi))?;
    a.cvtss2si(eax, dword_ptr(edi))?;
    a.cvttsd2si(eax, qword_ptr(edi))?;
    a.cvtsd2si(eax, qword_ptr(edi))?;
    a.ret()
}

/// Without tc --sse the program's cpuid shows no SSE, so every SSE instruction is an invalid
/// opcode there (Intel SDM vol. 2, #UD "If CPUID.01H:EDX.SSE[bit 25] = 0"): none is lowered, each
/// is a step that raises it, and the module says so to the runtime, whose XMM registers can be
/// there for another reason (runtime exe.rs `no_sse`).
#[test]
fn without_sse_every_sse_form_is_left_to_a_step() {
    in_child("steps::no_sse_child", &[]);
}

#[test]
#[ignore = "without_sse_every_sse_form_is_left_to_a_step runs it, with tc's environment"]
fn no_sse_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let p = program(vec![Case {
        name: "sse_forms",
        fns: vec![sse_forms as Body],
        alone: &[],
        jumps: &[],
        flags: false,
        import: None,
        known_wrong: None,
        undefined_flags: None,
    }]);
    let says_so = |out: &Path| {
        let files = std::fs::read_dir(out.join("src")).unwrap();
        files
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .any(|t| t.contains("runtime::no_sse();"))
    };
    let (plain, sse) = (out.join("plain"), out.join("sse"));
    translate_with(&p, &plain, Some(Steps::default()), false).unwrap();
    let list = std::fs::read_to_string(plain.join("ir/steps.txt")).unwrap();
    let sites: Vec<&str> = list.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(sites.len(), 7, "{list}");
    assert!(sites.iter().all(|l| l.contains(" no-sse ")), "{list}");
    assert!(says_so(&plain));
    translate_with(&p, &sse, Some(Steps::default()), true).unwrap();
    assert!(!says_so(&sse));
}
