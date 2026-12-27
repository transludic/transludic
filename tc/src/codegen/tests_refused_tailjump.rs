//! A jump through a table tc doesn't follow to its end is the function's own code, not a tail
//! call: a table in a writable section, an index multiplied before the jump, an address loaded
//! first, a table whose own address is in a register. A case nobody found, and a case another one
//! falls into (which is no function's start), read the caller's registers, which no function called
//! through a pointer is taken to read (deusex-web issue 3429).

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type R = Result<(), IcedError>;

/// The jump to case ecx, 0 to 3.
fn dispatch(a: &mut CodeAssembler, e: &Env, form: &str) -> R {
    a.and(ecx, 3)?;
    match form {
        "multiplied" => {
            a.mov(eax, ecx)?;
            a.shl(eax, 2)?;
            a.jmp(dword_ptr(eax + e.table))
        }
        "loaded" => {
            a.mov(eax, dword_ptr(ecx * 4 + e.table))?;
            a.jmp(eax)
        }
        // The word is 0 in every run, which tc doesn't know: nor the table.
        "based" => {
            a.mov(eax, dword_ptr(DATA + 0xc0))?;
            a.add(eax, e.table)?;
            a.jmp(dword_ptr(eax + ecx * 4))
        }
        _ => a.jmp(dword_ptr(ecx * 4 + e.table)),
    }
}

/// The function with the table. `missed`: case 1's start looks like text to the scan, as in
/// tests_refused_table.rs; if not, case 0 falls into it.
fn switch(a: &mut CodeAssembler, e: &Env, form: &str, missed: bool, r: AsmRegister32) -> R {
    let mut l = [(); 4].map(|_| a.create_label());
    dispatch(a, e, form)?;
    for (n, l) in l.iter_mut().enumerate() {
        a.set_label(l)?;
        match (n, missed) {
            (0, false) => {
                a.mov(r, dword_ptr(edi + 8))?;
                continue;
            }
            (1, true) => {
                // 50 51 52 53 55 68 20 20 20 00: nine printable bytes and a zero.
                for r in [eax, ecx, edx, ebx, ebp] {
                    a.push(r)?;
                }
                a.push(0x20_2020)?;
                a.lea(esp, dword_ptr(esp + 24))?;
            }
            _ => {}
        }
        if n == 1 {
            a.mov(dword_ptr(edi), r)?;
        }
        a.mov(eax, 10 * n as u32)?;
        a.ret()?;
    }
    e.labels.borrow_mut().extend(l);
    Ok(())
}

/// The caller, which only passes `r` on.
fn caller(a: &mut CodeAssembler, e: &Env, r: AsmRegister32) -> R {
    a.push(r)?;
    a.imul_3(r, edx, 77)?;
    a.mov(ecx, eax)?;
    a.call(e.at[1] as u64)?;
    a.pop(r)?;
    a.ret()
}

/// Runs the kind as on the CPU.
fn check(kind: &str) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    in_child("tailjump::child", &[("TC_REFUSED_KIND", kind)]);
}

macro_rules! kinds {
    ($($name:ident: $form:literal, $missed:literal, $r:expr;)*) => {
        const KINDS: &[(&str, &str, Body, Body)] = &[$((
            stringify!($name),
            $form,
            |a, e| caller(a, e, $r),
            |a, e| switch(a, e, $form, $missed, $r),
        )),*];
        $(
            #[test]
            fn $name() {
                check(stringify!($name));
            }
        )*
    };
}
kinds! {
    a_missed_case_of_a_writable_table_reads_ebx: "writable", true, ebx;
    a_missed_case_of_a_writable_table_reads_esi: "writable", true, esi;
    a_missed_case_of_a_multiplied_index_reads_ebx: "multiplied", true, ebx;
    a_missed_case_of_a_multiplied_index_reads_esi: "multiplied", true, esi;
    a_missed_case_at_a_loaded_address_reads_ebx: "loaded", true, ebx;
    a_missed_case_at_a_loaded_address_reads_esi: "loaded", true, esi;
    a_missed_case_of_a_table_in_a_register_reads_ebx: "based", true, ebx;
    a_missed_case_of_a_table_in_a_register_reads_esi: "based", true, esi;
    a_case_fallen_into_of_a_writable_table_reads_ebx: "writable", false, ebx;
    a_case_fallen_into_of_a_writable_table_reads_esi: "writable", false, esi;
    a_case_fallen_into_of_a_multiplied_index_reads_ebx: "multiplied", false, ebx;
    a_case_fallen_into_of_a_multiplied_index_reads_esi: "multiplied", false, esi;
    a_case_fallen_into_at_a_loaded_address_reads_ebx: "loaded", false, ebx;
    a_case_fallen_into_at_a_loaded_address_reads_esi: "loaded", false, esi;
}

#[test]
#[ignore = "the tests above run it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let kind = std::env::var("TC_REFUSED_KIND").unwrap();
    let &(_, form, caller, f) = KINDS.iter().find(|k| k.0 == kind).unwrap();
    // Zeros, no entries, on both sides of the table.
    let between = || case("between", &[], &[|a, _| a.ret()]);
    let mut p = program(vec![between(), case("case", &[], &[caller, f]), between()]);
    if form == "writable" {
        #[allow(clippy::single_range_in_vec_init)] // one range of addresses, not its numbers
        {
            p.writable = vec![TABLES..CODE];
        }
    }
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let l = load(&out);
    assert!(
        p.at[1].iter().all(|a| l.owner[a].is_some()),
        "{kind}: not compiled"
    );
    let at = (TABLES - IMAGE) as usize + 0x10 + 4;
    let case1 = u32::from_le_bytes(p.image[at..at + 4].try_into().unwrap());
    assert_eq!(
        l.owner.contains_key(&case1),
        !kind.contains("missed"),
        "{kind}: was case 1 found?"
    );
    let bad = run_all(&p, l);
    assert!(bad.is_empty(), "{kind}\n{}", bad.join("\n"));
}
