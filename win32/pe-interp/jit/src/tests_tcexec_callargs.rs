//! Every call of a compiled function in a test's modules passes the arguments its definition
//! takes (deusex-web issue 2942). LLVM accepts a call through an opaque pointer whose arguments
//! don't match, so opt and llc don't report one, and running it is undefined: `check` compares
//! the text before a test's module is compiled or run (the loaders of tests_tcexec_fns.rs and
//! tests_tcexec.rs call it). It also names a function that is called but not in the module, a
//! value defined twice (issues 2949, 2946) and a function that a module has twice (issue 2965),
//! which opt reports without saying what is missing.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, SPAN, b, check_linked_call, install_leaf, interp_until, load, stubs,
};
use crate::{ir, llvm};

/// The first word of each argument in the list that starts after an opening parenthesis: its type.
fn arguments(text: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let (mut depth, mut from) = (0, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' if depth == 0 => {
                args.push(&text[from..i]);
                break;
            }
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                args.push(&text[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    args.into_iter()
        .filter_map(|a| a.split_whitespace().next())
        .collect()
}

/// What the names of compiled functions and of their helpers start with: a function and its other
/// bodies, a loop's copy of a helper, the helpers of a profiled call in the same module and in
/// another one, and a function's entries for the dispatcher and for a profiled call.
const PREFIXES: [&str; 7] = [
    "@t_", "@tcip_", "@tcig_", "@tcipa_", "@tg_", "@tgp_", "@tgd_",
];

/// Each use of a name that starts with one of `PREFIXES`: the word before it that says what it is
/// (define, declare or call), the name and the arguments' types. A line that defines or declares
/// a function has that one name.
fn uses(module: &str) -> Vec<(&str, &str, Vec<&str>)> {
    let mut found = Vec::new();
    let mut at = 0;
    for line in module.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let word = line.split_whitespace().next().unwrap_or_default();
        if word.starts_with(';') {
            continue;
        }
        let kind = match word {
            "define" | "declare" => word,
            _ => "call",
        };
        let mut names: Vec<usize> = PREFIXES
            .iter()
            .flat_map(|prefix| line.match_indices(prefix))
            .map(|(i, _)| i)
            .collect();
        names.sort();
        if kind != "call" {
            names.truncate(1);
        }
        for i in names {
            let name = &module[start + i + 1..];
            let len = name
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(name.len());
            if let Some(list) = name[len..].strip_prefix('(') {
                found.push((kind, &name[..len], arguments(list)));
            }
        }
    }
    found
}

/// The values and labels that a function of the module defines more than once: opt refuses it.
pub(crate) fn defined_twice(ll: &str) -> Vec<&str> {
    let mut twice = Vec::new();
    for function in ll.split("\ndefine ").skip(1) {
        let mut seen = BTreeSet::new();
        for line in function.lines().take_while(|line| *line != "}") {
            let value = line.trim_start().split_once(" = ").map(|(name, _)| name);
            let name = value.filter(|name| name.starts_with('%'));
            let name = name.or_else(|| line.strip_suffix(':'));
            twice.extend(name.filter(|name| !seen.insert(*name)));
        }
    }
    twice
}

/// The calls whose arguments aren't the ones their function takes, in count or in type, or whose
/// function the module doesn't have, the declarations that differ from another module's
/// definition, the functions a module defines or declares more than once (its calls aren't
/// compared then), and the values defined twice; and how many calls were compared.
fn mismatches(modules: &[&str]) -> (Vec<String>, usize) {
    let (mut bad, mut calls) = (Vec::new(), 0);
    let mut own = Vec::new();
    // The definitions another module can link to.
    let mut public = HashMap::new();
    for text in modules {
        let twice = defined_twice(text).into_iter();
        bad.extend(twice.map(|name| format!("a function defines {name} twice")));
        let uses = uses(text);
        let mut signatures = HashMap::new();
        let mut again = BTreeSet::new();
        for (_, name, args) in uses.iter().filter(|(kind, ..)| *kind != "call") {
            if signatures.insert(*name, args.clone()).is_some() {
                again.insert(*name);
            }
        }
        let internal = |name: &str| {
            let it = format!(" @{name}(");
            (text.lines()).any(|line| line.starts_with("define internal ") && line.contains(&it))
        };
        for (kind, name, args) in &uses {
            if *kind == "define" && !internal(name) {
                public.insert(*name, args.clone());
            }
        }
        // opt: "invalid redefinition of function".
        let twice = again.iter();
        bad.extend(twice.map(|name| format!("a module defines or declares @{name} twice")));
        own.push((uses, signatures, again));
    }
    for (uses, signatures, again) in &own {
        for (kind, name, args) in uses {
            if again.contains(name) {
                continue;
            }
            let want = match *kind {
                "call" => signatures.get(name),
                "declare" => public.get(name),
                _ => None,
            };
            if *kind == "call" && want.is_none() {
                bad.push(format!(
                    "a call of @{name}, which its module neither defines nor declares"
                ));
            }
            calls += usize::from(*kind == "call" && want.is_some());
            if let Some(want) = want
                && want != args
            {
                bad.push(format!(
                    "a {kind} of @{name} has {} arguments {args:?}, the function takes {} {want:?}",
                    args.len(),
                    want.len()
                ));
            }
        }
    }
    (bad, calls)
}

/// Fails if `modules` has one of the mistakes that `mismatches` finds.
pub(crate) fn check(name: &str, modules: &[&str]) {
    let (bad, _) = mismatches(modules);
    assert!(bad.is_empty(), "{name}: {}", bad.join("; "));
}

/// The comparison itself, on a call without the third of five arguments (issue 2942's), one with
/// another type, a declaration that differs from the other module's definition, a call of a
/// function that isn't there (issue 2949's), a value and a label defined twice, and the same for
/// the names of profiled calls, with a function that a module has twice (issue 2965's).
#[test]
fn argument_mismatches_are_found() {
    let caller = "\
; call i64 @t_1200(ptr %st)
declare i64 @t_1400(ptr, ptr, i32) nounwind
define internal i64 @t_1200(ptr noalias %st, ptr %regs, ptr %checked, ptr %mem, i32 %pc) {
  ret i64 0
}
define i64 @t_1000(ptr %st, ptr %mem, i32 %pc) {
  %a = call i64 @t_1200(ptr %st, ptr %r, ptr %checked, ptr %mem, i32 4608)
  %b = tail call { i32, i32 } @t_1300_fast({ i32, i32 } %x, <4 x float> %y)
  ret i64 %a
}
declare { i32, i32 } @t_1300_fast({ i32, i32 }, <4 x float>)
";
    let own = "define i64 @t_1400(ptr %st, ptr %mem, i32 %pc) {\n  ret i64 0\n}\n";
    assert_eq!(mismatches(&[caller, own]), (vec![], 2));
    for (from, to, what) in [
        (
            "ptr %checked, ptr %mem, i32 4608",
            "ptr %mem, i32 4608",
            "a call of @t_1200 has 4 arguments",
        ),
        (
            "i32 4608)",
            "i64 4608)",
            "a call of @t_1200 has 5 arguments",
        ),
        (
            "@t_1400(ptr, ptr, i32)",
            "@t_1400(ptr, i32)",
            "a declare of @t_1400 has 2 arguments",
        ),
        (
            "= call i64 @t_1200(",
            "= call i64 @tcip_1200(",
            "a call of @tcip_1200, which its module neither defines",
        ),
        ("  %b = tail", "  %a = tail", "a function defines %a twice"),
        (
            "  %b = tail",
            "one:\none:\n  %b = tail",
            "a function defines one twice",
        ),
    ] {
        assert_eq!(caller.matches(from).count(), 1, "{from}");
        let (bad, _) = mismatches(&[&caller.replace(from, to), own]);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].starts_with(what), "{bad:?}");
    }
    // A profiled call's helpers and a function's entries (codex 6b48c018b, dc09548f6).
    let caller = "\
define weak i32 @tcipa_1200(ptr %st, ptr %mem, i32 %pc, i64 %next) {
  ret i32 0
}
declare i32 @tcig_1200(ptr, i32)
define i64 @t_1000(ptr %st, ptr %mem, i32 %pc) {
  %a = call i32 @tcipa_1200(ptr %st, ptr %mem, i32 4608, i64 -1)
  %b = call i32 @tcig_1200(ptr %st, i32 4608)
  ret i64 0
}
";
    let provider = "\
declare i64 @t_1200_ret(ptr, ptr, i32, i64)
define i32 @tg_1200(ptr %st, ptr %mem, i32 %pc) {
  %r = tail call i32 @tgd_1200(ptr %st, ptr %mem, i32 %pc, i64 -1)
  ret i32 %r
}
define hidden i32 @tgp_1200(ptr %st, ptr %mem, i64 %cont) {
  %r = tail call i32 @tgd_1200(ptr %st, ptr %mem, i32 4608, i64 %cont)
  ret i32 %r
}
define internal i32 @tgd_1200(ptr %st, ptr %mem, i32 %pc, i64 %cont) alwaysinline {
  %x = call i64 @t_1200_ret(ptr %st, ptr %mem, i32 %pc, i64 %cont)
  ret i32 0
}
";
    let support = "\
declare hidden i32 @tgp_1200(ptr,ptr,i64)
define i32 @tcipa_1200(ptr %s, ptr %m,i32 %t,i64 %n) {
  %r = call i32 inttoptr (i64 4096 to ptr)(ptr %s,ptr %m,i32 %t,i64 %n,ptr @tgp_1200)
  ret i32 %r
}
define i32 @tcig_1200(ptr %st, i32 %target) {
  ret i32 0
}
";
    assert_eq!(mismatches(&[caller, provider, support]), (vec![], 5));
    for (module, from, to, what) in [
        (
            0,
            "ptr %mem, i32 4608, i64 -1)",
            "ptr %mem, i32 4608)",
            "a call of @tcipa_1200 has 3 arguments",
        ),
        (
            0,
            "@tcig_1200(ptr %st, i32 4608)",
            "@tcig_1200(ptr %st, ptr %mem, i32 4608)",
            "a call of @tcig_1200 has 3 arguments",
        ),
        (
            1,
            "i32 %pc, i64 -1)",
            "i32 %pc)",
            "a call of @tgd_1200 has 3 arguments",
        ),
        (
            2,
            "@tgp_1200(ptr,ptr,i64)",
            "@tgp_1200(ptr,i64)",
            "a declare of @tgp_1200 has 2 arguments",
        ),
        (
            1,
            "@t_1200_ret(ptr, ptr, i32, i64)",
            "@t_1200_ret(ptr, ptr, i32)",
            "a call of @t_1200_ret has 4 arguments",
        ),
        // Issue 2965: the loop's copy of a helper and a profiled call's helper had one name.
        (
            0,
            "declare i32 @tcig_1200(ptr, i32)",
            "declare i32 @tcig_1200(ptr, i32)\ndeclare i32 @tcipa_1200(ptr, i32)",
            "a module defines or declares @tcipa_1200 twice",
        ),
        (
            1,
            "declare i64 @t_1200_ret(ptr, ptr, i32, i64)",
            "declare i64 @t_1200_ret(ptr, ptr, i32, i64)\ndeclare i64 @tgd_1200(ptr)",
            "a module defines or declares @tgd_1200 twice",
        ),
    ] {
        let mut modules = [caller.to_string(), provider.into(), support.into()];
        assert_eq!(modules[module].matches(from).count(), 1, "{from}");
        modules[module] = modules[module].replace(from, to);
        let (bad, _) = mismatches(&[&modules[0], &modules[1], &modules[2]]);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].starts_with(what), "{bad:?}");
    }
}

const WRAPPER: u32 = CODE + SPAN;
const GUARDED: u32 = WRAPPER + SPAN;
const PLAIN: u32 = GUARDED + SPAN;
/// What GUARDED calls when EDX isn't 0.
const NESTED: u32 = PLAIN + SPAN;
const OTHER: u32 = NESTED + SPAN;
/// PLAIN, GUARDED, PLAIN, GUARDED.
const TABLE: u32 = DATA + 0x400;

thread_local! {
    /// The runtime's dispatches of GUARDED.
    static DISPATCHED: Cell<u32> = const { Cell::new(0) };
}

/// Every function, as the runtime has it: the interpreter.
fn method(ctx: &mut Context, pc: u32) -> u32 {
    if pc == GUARDED {
        DISPATCHED.set(DISPATCHED.get() + 1);
    }
    interp_until(ctx, pc, 1000, None).unwrap()
}

unsafe extern "C" fn cached<const PC: u32>(st: *mut u8) -> u32 {
    unsafe { runtime::tcir::cached_leaf(st, PC, method) }
}

/// A loop calls GUARDED through a table, and a wrapper that calls GUARDED itself and then looks
/// at its result: both are inlined. GUARDED's private copy clears the loop's record of checked
/// targets (`%checked`) before its nested call, so whoever calls that copy must pass the record:
/// the wrapper didn't. The second wrapper calls something else, which shows that GUARDED's copy
/// takes the record in this loop. The end values follow from the ADDs and INCs (Intel SDM vol.
/// 2A), and the whole state is compared with the interpreter.
#[test]
fn a_wrapper_calls_the_loops_guarded_callback() {
    let _serial = crate::tests_exec::serial();
    for direct in [false, true] {
        let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
        let caller = install_leaf(
            &mut ctx,
            CODE,
            b(|a| {
                let mut again = a.create_label();
                a.set_label(&mut again)?;
                a.call(dword_ptr(ebx * 4 + TABLE))?;
                a.call(WRAPPER as u64)?;
                a.dec(ebx)?;
                a.jns(again)?;
                // More calls than a loop that is entered directly has.
                for _ in 0..7 {
                    a.call(OTHER as u64)?;
                }
                a.ret()
            }),
        );
        let wrapper = install_leaf(
            &mut ctx,
            WRAPPER,
            b(move |a| {
                let mut zero = a.create_label();
                a.call(if direct { GUARDED } else { NESTED } as u64)?;
                a.test(eax, eax)?;
                a.jz(zero)?;
                a.inc(eax)?;
                a.set_label(&mut zero)?;
                a.ret()
            }),
        );
        let guarded = install_leaf(
            &mut ctx,
            GUARDED,
            b(|a| {
                let mut skip = a.create_label();
                a.test(edx, edx)?;
                a.jz(skip)?;
                a.call(NESTED as u64)?;
                a.set_label(&mut skip)?;
                a.add(ecx, 1)?;
                a.ret()
            }),
        );
        let plain = install_leaf(
            &mut ctx,
            PLAIN,
            b(|a| {
                a.add(ebp, 1)?;
                a.ret()
            }),
        );
        install_leaf(
            &mut ctx,
            NESTED,
            b(|a| {
                a.add(esi, eax)?;
                a.ret()
            }),
        );
        install_leaf(
            &mut ctx,
            OTHER,
            b(|a| {
                a.add(edi, 1)?;
                a.ret()
            }),
        );
        for (i, pc) in [PLAIN, GUARDED, PLAIN, GUARDED].into_iter().enumerate() {
            ctx.memory.write::<u32>(TABLE + 4 * i as u32, pc);
        }
        let regions = [caller, wrapper, guarded, plain];
        let plan = llvm::Indirect::new(&regions, ctx.memory.bytes, |_| true);
        assert_eq!(plan.targets(), BTreeSet::from([GUARDED, PLAIN]));
        let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let (ll, _) = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, false, &plan);
        // Or the module isn't the one with the bug.
        assert!(ll.contains("%checked = alloca i32"), "{ll}");
        let copy = |pc: u32| {
            let define = format!("define internal i64 @t_{pc:x}(");
            ll.lines()
                .find(|l| l.starts_with(&define))
                .unwrap_or_else(|| panic!("{pc:#x} isn't inlined\n{ll}"))
        };
        copy(WRAPPER);
        let takes = copy(GUARDED).contains("ptr %checked");
        assert!(takes || direct, "{}", copy(GUARDED));
        let calls = |text: &str| text.matches(&format!("call i64 @t_{GUARDED:x}")).count();
        let body = ll.split_once(copy(WRAPPER)).unwrap().1;
        let body = body.split_once("\n}").unwrap().0;
        assert_eq!(calls(body) != 0, direct, "{ll}");

        let mut support = stubs(&BTreeSet::from([WRAPPER, GUARDED, NESTED, OTHER]));
        for (pc, f) in [
            (GUARDED, cached::<GUARDED> as *const ()),
            (PLAIN, cached::<PLAIN> as *const ()),
        ] {
            support += &format!(
                "define i32 @tcic_{pc:x}(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
                f as usize
            );
        }
        // The loader compares the arguments, before anything runs.
        let Some(m) = load(&ll, &support, "callback_wrapper", &[CODE]) else {
            return;
        };
        ctx.funcs = &[
            (WRAPPER, method),
            (GUARDED, method),
            (PLAIN, method),
            (NESTED, method),
            (OTHER, method),
        ];
        for nested in [0, 1] {
            ctx.func_cache.fill((0, None));
            DISPATCHED.set(0);
            check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                let r = &mut ctx.cpu.regs;
                (r.eax, r.ecx, r.edx, r.ebx) = (7, 100, nested, 3);
                (r.esi, r.edi, r.ebp) = (0, 0, 0);
            });
            let r = &ctx.cpu.regs;
            // Four trips: the wrapper's INC in each, GUARDED through the table in two, and by the
            // wrapper in all four if it calls it.
            let guarded = if direct { 6 } else { 2 };
            assert_eq!(
                (r.eax, r.ecx, r.edi, r.ebp),
                (11, 100 + guarded, 7, 2),
                "direct {direct}, EDX {nested}"
            );
            // Only the first call through the table wasn't inlined.
            assert_eq!(DISPATCHED.get(), 1, "direct {direct}, EDX {nested}");
        }
    }
}
