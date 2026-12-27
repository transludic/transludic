//! Calls through a table of records whose later records tc doesn't read (deusex-web issue 3429).
//! StarCraft has one at 004e6a9c, (function, function, number) each, called at 00497aad and
//! 00497ad1: tc's scan ends at the first number, so it knows the first record's two functions
//! only. A call goes to a function of the second record here, which tc compiled too, as another
//! function whose address the program takes. One that reads the flags it is entered with gets what
//! they last were, as after any call through a pointer: tests_callflags.rs has the warning.

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type R = Result<(), IcedError>;

fn one(a: &mut CodeAssembler, _: &Env) -> R {
    a.mov(eax, 1)?;
    a.ret()
}

/// The case `kind`: the caller, the first record's functions and the second record's.
fn shape(kind: &str) -> [Body; 4] {
    match kind {
        "flags_returned" => [
            |a, e| {
                a.mov(ecx, eax)?;
                a.and(ecx, 1)?;
                a.lea(ecx, dword_ptr(ecx + ecx * 2))?;
                a.call(dword_ptr(ecx * 4 + e.table))?;
                a.sbb(edx, edx)?;
                a.mov(dword_ptr(edi), edx)?;
                a.ret()
            },
            |a, _| {
                a.clc()?;
                a.ret()
            },
            |a, _| {
                a.clc()?;
                a.ret()
            },
            |a, _| {
                a.stc()?;
                a.ret()
            },
        ],
        // A vector register each way and an argument on the stack.
        "values" => [
            |a, e| {
                a.movq(mm2, mmword_ptr(esi))?;
                a.paddd(mm2, mm2)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 1)?;
                a.lea(ecx, dword_ptr(ecx + ecx * 2))?;
                a.push(edx)?;
                a.add(dword_ptr(esp), 5)?;
                a.call(dword_ptr(ecx * 4 + e.table))?;
                a.pop(ecx)?;
                a.mov(dword_ptr(edi + 4), ecx)?;
                a.movq(mmword_ptr(edi + 8), mm2)?;
                a.emms()?;
                a.ret()
            },
            one,
            one,
            |a, _| {
                a.movq(mmword_ptr(edi + 0x10), mm2)?;
                a.movq(mm2, mmword_ptr(esi + 8))?;
                a.mov(eax, dword_ptr(esp + 4))?;
                a.mov(dword_ptr(edi), eax)?;
                a.ret()
            },
        ],
        // The caller's value on the x87 stack, changed in place.
        "x87" => [
            |a, e| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.mov(ecx, eax)?;
                a.and(ecx, 1)?;
                a.lea(ecx, dword_ptr(ecx + ecx * 2))?;
                a.call(dword_ptr(ecx * 4 + e.table))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            },
            one,
            one,
            |a, _| {
                a.fchs()?;
                a.ret()
            },
        ],
        _ => panic!("{kind}"),
    }
}

/// The result of the case `kind`, run as on the CPU: `stops`: at the call, with this message.
fn check(kind: &str, stops: Option<&str>) {
    // in_child names its folder by the child and the process: one at a time.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let stops = stops.unwrap_or_default();
    let env = [("TC_REFUSED_KIND", kind), ("TC_REFUSED_STOPS", stops)];
    in_child("tablecall::child", &env);
}

#[test]
#[ignore = "the tests below run it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let kind = std::env::var("TC_REFUSED_KIND").unwrap();
    let stops = std::env::var("TC_REFUSED_STOPS").unwrap();
    let mut p = program(vec![case("records", &[], &shape(&kind))]);
    let at = &p.at[0];
    let words = [at[1], at[2], 1, at[3]].map(u32::to_le_bytes).concat();
    let table = (TABLES - IMAGE) as usize;
    p.image[table..table + 16].copy_from_slice(&words);
    let caller = &p.image[(at[0] - IMAGE) as usize..(at[1] - IMAGE) as usize];
    let call = iced_x86::Decoder::with_ip(32, caller, at[0] as u64, 0)
        .into_iter()
        .find(|i| i.flow_control() == iced_x86::FlowControl::IndirectCall)
        .unwrap()
        .ip32();
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let l = load(&out);
    assert!(p.at[0].iter().all(|a| l.owner[a].is_some()), "not compiled");
    let _ = runtime::take_failure();
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_all(&p, l)));
    if !stops.is_empty() {
        assert!(run.is_err(), "didn't stop: {:?}", run.unwrap());
        let (what, pc) = runtime::take_failure().unwrap();
        assert_eq!((what, pc), (&stops[..], call));
        return;
    }
    let bad = run.unwrap();
    assert!(bad.is_empty(), "{kind}\n{}", bad.join("\n"));
}

/// The function didn't mark its flags as returned: the program stops rather than use others.
#[test]
fn a_function_of_a_later_record_returns_flags() {
    check("flags_returned", Some("ret-flags"));
}

#[test]
fn a_function_of_a_later_record_shares_registers_and_arguments() {
    check("values", None);
}

#[test]
fn a_function_of_a_later_record_changes_the_callers_x87_value() {
    check("x87", None);
}
