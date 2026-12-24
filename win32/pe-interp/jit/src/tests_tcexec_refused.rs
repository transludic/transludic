//! The functions tc's analyses refuse (tests_tcexec_refused_cases.rs, deusex-web issue 3010),
//! each compiled alone and the case's other functions interpreted, against the interpreter and
//! the host's CPU. Their recorded runs are the wasm corpus's too.

use std::cell::RefCell;
use std::collections::BTreeMap;

use runtime::Context;

use crate::tests_tcexec_fns::{CODE, Fun, Hooks, Labels, Out, SPAN, b, check_target, fun};
use crate::tests_tcexec_refused_cases::{
    Body, DATA, DATA_LEN, DONE, Env, RUNS, STACK_END, STACK_LO, cases, start,
};
use crate::tests_tcexec_refused_cpu::{Regs, differences, run};

/// The functions entered with `depth` x87 values, and each one's address and whether its flags
/// count, by its name.
fn alone(depth: usize) -> (Vec<Fun>, BTreeMap<String, (u32, bool)>) {
    let (mut funs, mut at) = (Vec::new(), BTreeMap::new());
    let mut free = CODE;
    for c in cases() {
        let known = c.alone.iter().all(|&(_, d)| d < 2);
        assert!(known, "{}: no test here for that x87 depth", c.name);
        for &(entry, _) in c.alone.iter().filter(|(_, d)| *d == depth) {
            // The harness's layout: the function, then the callees it is given.
            let order: Vec<usize> = std::iter::once(entry)
                .chain((0..c.fns.len()).filter(|&n| n != entry))
                .collect();
            let mut env = Env {
                at: vec![0; c.fns.len()],
                table: DATA + 0x400 + 0x10 * funs.len() as u32,
                labels: Labels::default(),
                import: 0,
            };
            for &n in &order {
                env.at[n] = free;
                free += SPAN;
            }
            let asm = |n: usize| {
                let (f, env): (Body, Env) = (c.fns[n], env.clone());
                b(move |a| f(a, &env))
            };
            let name = format!("{}/{entry}", c.name);
            let mut f = fun(
                &name,
                asm(entry),
                order[1..].iter().map(|&n| asm(n)).collect(),
            );
            // Assembled once to see whether it has a jump table.
            (f.body)(&mut iced_x86::code_asm::CodeAssembler::new(32).unwrap()).unwrap();
            if !env.labels.borrow().is_empty() {
                f.table = Some((env.table, env.labels.clone()));
            }
            f.leaves = c.jumps.contains(&entry);
            at.insert(name, (env.at[entry], c.flags));
            funs.push(f);
        }
    }
    (funs, at)
}

fn check(name: &str, depth: usize) {
    let (funs, at) = alone(depth);
    // What the run at hand starts from.
    let first: RefCell<(Vec<u8>, Regs)> = RefCell::default();
    let prep = |k: usize, ctx: &mut Context| {
        let s = start(&mut ctx.memory.bytes, k, depth);
        let r = &mut ctx.cpu.regs;
        [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = s.gpr;
        let f = &mut ctx.cpu.fpu;
        *f = Default::default();
        f.control = s.cw;
        for x in s.st.iter().rev() {
            f.push(*x);
        }
        *first.borrow_mut() = (ctx.memory.bytes.to_vec(), s);
    };
    let oracle = |name: &str, _: usize, c: &Out, _: &Out| {
        let (mem, regs) = &*first.borrow();
        let (entry, flags) = at[name];
        let mut mem = mem.clone();
        // Elsewhere than on x86-64 Linux the interpreter alone is the oracle.
        let Some(cpu) = run(&mut mem, entry, DONE, regs) else {
            return Vec::new();
        };
        let [eax, ecx, edx, ebx, esi, edi, esp, ebp] = c.regs;
        let (top, bits, cw, _) = c.fpu;
        let got = Regs {
            gpr: [eax, ecx, edx, ebx, esp, ebp, esi, edi],
            flags: c.flags,
            cw,
            st: (top..8).map(|n| f64::from_bits(bits[n])).collect(),
        };
        let windows = (DATA..DATA + DATA_LEN).chain(STACK_LO..STACK_END);
        assert_eq!(
            windows.clone().count(),
            c.mem.len(),
            "the harness's windows"
        );
        let bytes = windows.zip(c.mem.iter().copied());
        let mut bad = differences(&got, bytes, &cpu, &mem, STACK_LO..STACK_END, flags);
        if c.ret != DONE {
            bad.push(format!("returned to {:#x}", c.ret));
        }
        bad
    };
    let hooks = Hooks {
        prep: &prep,
        oracle: &oracle,
    };
    check_target(name, funs, RUNS, &hooks, false, false, |_| {});
}

#[test]
fn tc_refused() {
    check("tc_refused", 0);
}

/// The functions that find a value on the x87 stack.
#[test]
fn tc_refused_with_x87_value() {
    check("tc_refused_with_x87_value", 1);
}
