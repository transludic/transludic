//! The x86-64 or ARM64 module that carries what a program has once (llvm.rs `tcir_enter_table`): its own
//! function may call through a register or through the import table, and so declare the stubs
//! `@tr_via` and `@tr_via_iat` that are defined there. LLVM refuses a module that declares and
//! defines one function ("invalid redefinition of function 'tr_via'"). The wasm form
//! has no shared text, and none of its modules names a stub.

use crate::calls::{ARM64, Row, WASM32, X86_64};
use crate::llvm;
use crate::tests_ir::tool;
use crate::tests_tcexec_body::at;
use crate::tests_tcexec_fns::{CODE, DATA, b, install_leaf};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{HashMap, HashSet};

/// opt's parser and verifier on `ll`: what it says of a module it refuses.
fn refused(ll: &str, name: &str) -> Option<String> {
    let opt = tool("opt")?;
    let src = std::env::temp_dir().join(format!("theseus-first-{}-{name}.ll", std::process::id()));
    std::fs::write(&src, ll).unwrap();
    let out = std::process::Command::new(opt)
        .args(["-passes=verify", "-disable-output"])
        .arg(&src)
        .output()
        .unwrap();
    std::fs::remove_file(&src).unwrap();
    (!out.status.success()).then(|| String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The names that lines of `ll` starting with `word` give.
fn names<'a>(ll: &'a str, word: &str) -> HashSet<&'a str> {
    (ll.lines())
        .filter(|line| line.starts_with(word))
        .map(|line| line.split_once('@').unwrap().1.split_once('(').unwrap().0)
        .collect()
}

/// A function with an indirect call of each kind asked for, as the first of two functions.
/// `(the function's module, its form for `row`)`.
fn body(register: bool, import: bool, row: &'static Row) -> String {
    let caller = b(move |a| {
        if register {
            a.mov(ebx, dword_ptr(DATA + 4))?;
            a.call(ebx)?;
        }
        if import {
            a.call(dword_ptr(DATA))?;
        }
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = [
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), b(|a| a.ret())),
    ];
    assert_eq!(regions[0].pc, CODE);
    let by_pc: HashMap<u32, _> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(row);
    if import {
        // The last call of the function is the import's.
        let calls = regions[0].blocks.iter().filter_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => Some(c.exit.at),
            _ => None,
        });
        plan.iat_calls
            .insert(calls.max().unwrap(), (0x7000_0048, 0));
    }
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    llvm::module_tc_body(&regions[0], &by_pc, &resolve, &plan, row)
}

const FORMS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

/// The finished module loads, and declares nothing that it defines; every other line of the
/// function's module is still there, in its order.
#[test]
fn the_first_module_may_call_the_stubs_it_defines() {
    let bodies = [at(0), at(1)].map(|pc| format!("tr_{pc:x}"));
    let cases = [&X86_64, &ARM64].map(|row| FORMS.map(|(r, i)| (row, r, i)));
    for (row, register, import) in cases.into_iter().flatten() {
        let own = body(register, import, row);
        let stubs = names(&own, "declare ");
        assert_eq!(stubs.contains("tr_via"), register || import, "{own}");
        assert_eq!(stubs.contains("tr_via_iat"), import, "{own}");
        // The import table's stub is there when any function of the program calls an import.
        for table in [None, Some("tcir_iat_1000")] {
            if import && table.is_none() {
                continue;
            }
            let whole =
                llvm::tcir_enter_table(row, "tcir_bodies_1000", &bodies, table, &own, false);
            let name = format!("{}-{register}-{import}-{}", row.arch, table.is_some());
            assert_eq!(refused(&whole, &name), None, "{name}\n{whole}");
            let (has, wants) = (names(&whole, "define "), names(&whole, "declare "));
            assert_eq!(has.intersection(&wants).next(), None, "{name}\n{whole}");
            assert!(has.contains("tcir_enter") && has.contains("tr_via"));
            assert_eq!(has.contains("tr_via_iat"), table.is_some());
            let kept: String = (own.split_inclusive('\n'))
                .filter(|l| !(l.starts_with("declare ") && l.contains("@tr_via")))
                .collect();
            assert!(whole.starts_with(&kept), "{name}\n{whole}");
            if !register && !import {
                assert!(
                    whole.starts_with(&own),
                    "{name}: a module without a call changed"
                );
            }
        }
    }
}

/// A table or any other global that a function's module declares goes the same way as the stubs,
/// and a name that only starts like one that is defined stays declared.
#[test]
fn every_shared_symbol_loses_its_declaration() {
    let bodies = [format!("tr_{:x}", at(0))];
    let more = "declare i64 @tcir_enter(ptr, ptr, i32, ptr)\n\
                @tcir_bodies_1000 = external constant [1 x i32]\n\
                @tcir_bodies_10000 = external constant [1 x i32]\n\
                declare i64 @tcir_enter_other(ptr)\n";
    let own = body(true, true, &X86_64) + more;
    let table = Some("tcir_iat_1000");
    let whole = llvm::tcir_enter_table(&X86_64, "tcir_bodies_1000", &bodies, table, &own, false);
    assert_eq!(refused(&whole, "shared"), None, "{whole}");
    assert!(
        !whole.contains("declare i64 @tcir_enter(")
            && !whole.contains("@tcir_bodies_1000 = external")
    );
    for stays in more.lines().skip(2) {
        assert!(whole.contains(stays), "{stays}\n{whole}");
    }
}

/// llvm_check.rs names a function that a finished module declares and defines, and a global.
#[test]
fn a_symbol_declared_and_defined_is_found() {
    for (declared, defined, name) in [
        (
            "declare i64 @tcir_enter(ptr)",
            "define weak_odr i64 @tcir_enter(ptr %st) {\n  ret i64 0\n}",
            "tcir_enter",
        ),
        (
            "@tcir_bodies_1000 = external constant [1 x i32]",
            "@tcir_bodies_1000 = dso_local constant [1 x i32] [\n  i32 0\n], align 4",
            "tcir_bodies_1000",
        ),
    ] {
        let both = format!("{declared}\n{defined}\n");
        let (bad, _) = llvm::check::mismatches(&[&both]);
        let want = format!("a module defines or declares @{name} twice");
        assert_eq!(bad, [want]);
        assert!(tool("opt").is_none() || refused(&both, name).is_some());
        for one in [declared, defined] {
            let (bad, _) = llvm::check::mismatches(&[&format!("{one}\n")]);
            assert!(bad.is_empty(), "{bad:?}");
        }
    }
}

/// The same functions for wasm: they reach an indirect target through the runtime, so their modules
/// neither declare nor define a stub, and each loads as it is.
#[test]
fn the_wasm_form_has_no_shared_stubs() {
    for (register, import) in FORMS {
        let own = body(register, import, &WASM32);
        let name = format!("{}-{register}-{import}", WASM32.arch);
        assert!(
            !own.contains("@tr_via") && !own.contains("@tcir_enter"),
            "{own}"
        );
        let (has, wants) = (names(&own, "define "), names(&own, "declare "));
        assert_eq!(has.intersection(&wants).next(), None, "{name}\n{own}");
        assert_eq!(refused(&own, &name), None, "{name}\n{own}");
    }
}
