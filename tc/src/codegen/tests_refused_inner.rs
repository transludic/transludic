//! A block inside a function whose address stands in the image is a way into the function:
//! code can call it through a pointer. What the block reads its caller's callers must hand over,
//! and what its function returns must all be there (deusex-web issue 3445).

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type R = Result<(), IcedError>;

/// f: a block that ends in a jump over the next one, then the block with the address, which does
/// `inner`; between them `first`, by which nothing `inner` reads is read at f's start.
fn f(a: &mut CodeAssembler, e: &Env, first: Body, inner: Body) -> R {
    let mut l = a.create_label();
    first(a, e)?;
    a.test(al, 1)?;
    a.je(l)?;
    a.mov(dword_ptr(RESULT + 0x10), eax)?;
    a.set_label(&mut l)?;
    inner(a, e)?;
    a.ret()?;
    e.labels.borrow_mut().push(l);
    Ok(())
}

/// Calls the block. The word at esi + 0xc0 is 0 in every run, which tc doesn't know: without it
/// the call is a direct one to tc. The table holds the address.
fn call(a: &mut CodeAssembler, e: &Env) -> R {
    a.mov(eax, dword_ptr(esi + 0xc0))?;
    a.call(dword_ptr(eax + e.table))
}

/// f's direct caller, which overwrites everything f returns.
fn direct(a: &mut CodeAssembler, e: &Env) -> R {
    a.call(e.at[1] as u64)?;
    a.mov(eax, 1)?;
    a.mov(ecx, 2)?;
    a.mov(edx, 3)?;
    a.pxor(mm2, mm2)?;
    a.emms()?;
    a.cmp(eax, ecx)?;
    a.ret()
}

/// Calls the function that calls the block, with a value of its own in the register.
fn outer(a: &mut CodeAssembler, e: &Env, r: AsmRegister32) -> R {
    a.push(r)?;
    a.imul_3(r, edx, 77)?;
    a.call(e.at[3] as u64)?;
    a.pop(r)?;
    a.ret()
}

/// The first function, f, its direct caller, and the function `outer` calls.
type Fns = [Body; 4];
const NOTHING: Body = |_, _| Ok(());

macro_rules! reads {
    ($r:expr) => {
        [
            |a, e| outer(a, e, $r),
            |a, e| {
                f(
                    a,
                    e,
                    |a, _| a.mov($r, dword_ptr(esp)),
                    |a, _| a.mov(dword_ptr(RESULT), $r),
                )
            },
            direct,
            |a, e| {
                a.mov(eax, dword_ptr(DATA + 0xc0))?;
                a.call(dword_ptr(eax + e.table))?;
                a.ret()
            },
        ]
    };
}

/// Runs the kind as on the CPU.
fn check(kind: &str) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    in_child("inner::child", &[("TC_REFUSED_KIND", kind)]);
}

macro_rules! kinds {
    ($($name:ident: $fns:expr;)*) => {
        const KINDS: &[(&str, Fns)] = &[$((stringify!($name), $fns)),*];
        $(
            #[test]
            fn $name() {
                check(stringify!($name));
            }
        )*
    };
}
kinds! {
    a_block_in_the_image_returns_registers: [
        |a, e| {
            call(a, e)?;
            a.mov(dword_ptr(edi), eax)?;
            a.mov(dword_ptr(edi + 4), ecx)?;
            a.mov(dword_ptr(edi + 8), edx)?;
            a.ret()
        },
        |a, e| f(a, e, NOTHING, |a, _| {
            a.mov(eax, dword_ptr(esi + 4))?;
            a.mov(ecx, dword_ptr(esi + 8))?;
            a.mov(edx, dword_ptr(esi + 12))
        }),
        direct,
        |a, _| a.ret(),
    ];
    a_block_in_the_image_returns_a_vector_register: [
        |a, e| {
            call(a, e)?;
            a.movq(mmword_ptr(edi), mm2)?;
            a.emms()?;
            a.ret()
        },
        |a, e| f(a, e, NOTHING, |a, _| a.movq(mm2, mmword_ptr(esi))),
        direct,
        |a, _| a.ret(),
    ];
    a_block_in_the_image_reads_ebx: reads!(ebx);
    a_block_in_the_image_reads_esi: reads!(esi);
    a_block_in_the_image_reads_edi: reads!(edi);
    a_block_in_the_image_reads_ebp: reads!(ebp);
}

#[test]
#[ignore = "the tests above run it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let kind = std::env::var("TC_REFUSED_KIND").unwrap();
    let &(_, fns) = KINDS.iter().find(|k| k.0 == kind).unwrap();
    let mut p = program(vec![case("case", &[], &fns)]);
    p.scan_memory = true;
    translate(&p, &out).unwrap();
    // wasm has one body for both ways in, and no test runs it here. (The other kinds may leave
    // out ecx, which no caller of theirs reads.)
    let file = out.join(format!("ir/t_{:x}.ll-wasm32", p.at[0][1]));
    let wasm = std::fs::read_to_string(file).unwrap();
    let left: Vec<&str> = (wasm.lines())
        .filter(|l| kind.ends_with("_registers") && l.contains("insertvalue"))
        .filter(|l| l.contains("i32 undef"))
        .collect();
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let l = load(&out);
        assert!(
            p.at[0].iter().all(|a| l.owner[a].is_some()),
            "{kind}: not compiled"
        );
        let bad = run_all(&p, l);
        assert!(bad.is_empty(), "{kind}\n{}", bad.join("\n"));
    }
    assert!(
        left.is_empty(),
        "{kind}: wasm's return leaves out\n{}",
        left.join("\n")
    );
}
