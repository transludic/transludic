//! A jump table with an entry the scan took for no case (gather/jump_table.rs `is_case`): the
//! interpreter runs that case, and tc doesn't know what it reads and changes. So what the function
//! reads and changes isn't known either, in the function itself and in its callers (deusex-web
//! issue 3429). Each case here has one, whose start looks like text to the scan: arguments pushed
//! before a call, the last of them the address of data. With the table's length known the scan
//! goes on after the entry, without it the table ends there.

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type R = Result<(), IcedError>;

/// Jumps by ecx to one of four cases. `dispatch` is what comes right before the jump; case 1 does
/// `missed`, the others `found`.
fn switch(
    a: &mut CodeAssembler,
    e: &Env,
    known: bool,
    dispatch: Body,
    missed: Body,
    found: Body,
) -> R {
    let mut l = [(); 4].map(|_| a.create_label());
    if known {
        a.and(ecx, 3)?;
    }
    dispatch(a, e)?;
    a.jmp(dword_ptr(ecx * 4 + e.table))?;
    for (n, l) in l.iter_mut().enumerate() {
        a.set_label(l)?;
        if n == 1 {
            // 50 51 52 53 55 68 20 20 20 00: nine printable bytes and a zero.
            for r in [eax, ecx, edx, ebx, ebp] {
                a.push(r)?;
            }
            a.push(0x20_2020)?;
            a.lea(esp, dword_ptr(esp + 24))?;
            missed(a, e)?;
        } else {
            found(a, e)?;
        }
        a.mov(eax, 10 * n as u32)?;
        a.ret()?;
    }
    e.labels.borrow_mut().extend(l);
    Ok(())
}

fn nothing(_: &mut CodeAssembler, _: &Env) -> R {
    Ok(())
}

/// The caller, then the function with the table with its length known and not (None: the shape
/// needs an unknown one), then the function the missed case calls, if it does.
struct Shape {
    kind: &'static str,
    caller: Body,
    known: Option<Body>,
    unknown: Body,
    callee: Option<Body>,
}

/// The two forms of a function with a table.
macro_rules! table {
    ($dispatch:expr, $missed:expr, $found:expr) => {
        (
            Some((|a, e| switch(a, e, true, $dispatch, $missed, $found)) as Body),
            (|a, e| switch(a, e, false, $dispatch, $missed, $found)) as Body,
        )
    };
}

fn shapes() -> Vec<Shape> {
    let shape = |kind, caller, (known, unknown): (Option<Body>, Body), callee| Shape {
        kind,
        caller,
        known,
        unknown,
        callee,
    };
    vec![
        shape(
            "vector_read",
            |a, e| {
                a.movq(mm2, mmword_ptr(esi))?;
                a.paddd(mm2, mm2)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.emms()?;
                a.ret()
            },
            table!(nothing, |a, _| a.movq(mmword_ptr(edi), mm2), nothing),
            None,
        ),
        shape(
            "vector_changed",
            |a, e| {
                a.movq(mm2, mmword_ptr(esi))?;
                a.paddd(mm2, mm2)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.movq(mmword_ptr(edi), mm2)?;
                a.emms()?;
                a.ret()
            },
            table!(nothing, |a, _| a.movq(mm2, mmword_ptr(esi + 8)), nothing),
            None,
        ),
        shape(
            "register_read",
            |a, e| {
                a.imul_3(edx, edx, 77)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.mov(edx, eax)?;
                a.ret()
            },
            table!(nothing, |a, _| a.mov(dword_ptr(edi), edx), nothing),
            None,
        ),
        // Registers no function called through a pointer is taken to read: ebx and esi. With esp
        // where the function was entered, the jump looks like a tail call through a pointer.
        shape(
            "ebx_read",
            |a, e| {
                a.push(ebx)?;
                a.imul_3(ebx, edx, 77)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.pop(ebx)?;
                a.ret()
            },
            table!(nothing, |a, _| a.mov(dword_ptr(edi), ebx), nothing),
            None,
        ),
        shape(
            "esi_read",
            |a, e| {
                a.push(esi)?;
                a.imul_3(esi, edx, 77)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.pop(esi)?;
                a.ret()
            },
            table!(nothing, |a, _| a.mov(dword_ptr(edi), esi), nothing),
            None,
        ),
        shape(
            "register_changed",
            |a, e| {
                a.imul_3(edx, edx, 77)?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.mov(dword_ptr(edi), edx)?;
                a.ret()
            },
            table!(nothing, |a, _| a.mov(edx, dword_ptr(esi + 8)), nothing),
            None,
        ),
        // An argument on the stack. The caller changes it in place, so that it is worth a
        // register there.
        shape(
            "argument_read",
            |a, e| {
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.push(edx)?;
                a.add(dword_ptr(esp), 5)?;
                a.call(e.at[1] as u64)?;
                a.pop(ecx)?;
                a.mov(dword_ptr(edi + 4), ecx)?;
                a.ret()
            },
            table!(
                nothing,
                |a, _| {
                    a.mov(edx, dword_ptr(esp + 4))?;
                    a.mov(dword_ptr(edi), edx)
                },
                nothing
            ),
            None,
        ),
        // The comparison before the jump, read by the case.
        shape(
            "flags_of_the_function",
            |a, e| {
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.ret()
            },
            table!(
                |a, _| a.cmp(eax, dword_ptr(esi + 4)),
                |a, _| {
                    a.sbb(edx, edx)?;
                    a.mov(dword_ptr(edi), edx)
                },
                nothing
            ),
            None,
        ),
        // The caller's comparison: the bound of a known length would write over it.
        shape(
            "flags_of_the_caller",
            |a, e| {
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.cmp(eax, dword_ptr(esi + 4))?;
                a.call(e.at[1] as u64)?;
                a.ret()
            },
            (
                None,
                table!(
                    nothing,
                    |a, _| {
                        a.sbb(edx, edx)?;
                        a.mov(dword_ptr(edi), edx)
                    },
                    nothing
                )
                .1,
            ),
            None,
        ),
        shape(
            "flags_returned",
            |a, e| {
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.sbb(edx, edx)?;
                a.mov(dword_ptr(edi), edx)?;
                a.ret()
            },
            table!(nothing, |a, _| a.stc(), |a, _| a.test(ecx, ecx)),
            None,
        ),
        // The caller's value on the x87 stack, changed in place.
        shape(
            "x87_changed",
            |a, e| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            },
            table!(nothing, |a, _| a.fchs(), nothing),
            None,
        ),
        // The caller's value, taken off the stack by every case.
        shape(
            "x87_taken",
            |a, e| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.fld(qword_ptr(esi + 0x88))?;
                a.mov(ecx, eax)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            },
            table!(nothing, |a, _| a.fstp(qword_ptr(edi + 8)), |a, _| a
                .fstp(st0)),
            None,
        ),
        // What a function returns in a register only the missed case reads.
        shape(
            "call_from_the_case",
            |a, e| {
                a.mov(ecx, eax)?;
                a.call(e.at[2] as u64)?;
                a.and(ecx, 3)?;
                a.call(e.at[1] as u64)?;
                a.ret()
            },
            table!(
                nothing,
                |a, e| {
                    a.call(e.at[2] as u64)?;
                    a.mov(dword_ptr(edi), edx)
                },
                |a, _| a.xor(edx, edx)
            ),
            Some(|a, _| {
                a.imul_3(edx, ecx, 77)?;
                a.ret()
            }),
        ),
    ]
}

/// Runs the shape `kind` as on the CPU, with the table's length known and not.
fn check(kind: &str) {
    // in_child names its folder by the child and the process: one at a time.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    in_child("table::child", &[("TC_REFUSED_KIND", kind)]);
}

#[test]
#[ignore = "the tests below run it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let kind = std::env::var("TC_REFUSED_KIND").unwrap();
    let s = shapes().into_iter().find(|s| s.kind == kind).unwrap();
    // Zeros, no entries, on both sides of each table.
    let between = || case("between", &[], &[|a, _| a.ret()]);
    let mut v = vec![between()];
    for (name, f) in [("known", s.known), ("unknown", Some(s.unknown))] {
        let Some(f) = f else { continue };
        let fns: Vec<Body> = [s.caller, f].into_iter().chain(s.callee).collect();
        v.extend([case(name, &[], &fns), between()]);
    }
    let p = program(v);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let l = load(&out);
    for (k, c) in p
        .cases
        .iter()
        .enumerate()
        .filter(|(_, c)| c.name != "between")
    {
        assert!(
            p.at[k].iter().all(|a| l.owner[a].is_some()),
            "{}: not compiled",
            c.name
        );
        let at = (TABLES - IMAGE) as usize + 0x10 * k + 4;
        let missed = u32::from_le_bytes(p.image[at..at + 4].try_into().unwrap());
        assert!(
            !l.owner.contains_key(&missed),
            "{}: case 1 was found",
            c.name
        );
    }
    let bad = run_all(&p, l);
    assert!(bad.is_empty(), "{kind}\n{}", bad.join("\n"));
}

macro_rules! tests {
    ($($name:ident: $kind:literal,)*) => {$(
        #[test]
        fn $name() {
            check($kind);
        }
    )*};
}
tests! {
    a_missed_case_reads_the_callers_vector_register: "vector_read",
    a_missed_case_changes_the_callers_vector_register: "vector_changed",
    a_missed_case_reads_the_callers_register: "register_read",
    a_missed_case_reads_the_callers_ebx: "ebx_read",
    a_missed_case_reads_the_callers_esi: "esi_read",
    a_missed_case_changes_the_callers_register: "register_changed",
    a_missed_case_reads_an_argument: "argument_read",
    a_missed_case_reads_the_functions_flags: "flags_of_the_function",
    a_missed_case_reads_the_callers_flags: "flags_of_the_caller",
    a_missed_case_returns_flags: "flags_returned",
    a_missed_case_changes_the_callers_x87_value: "x87_changed",
    a_missed_case_takes_the_callers_x87_value: "x87_taken",
    a_missed_case_calls_a_function_for_a_register: "call_from_the_case",
}
