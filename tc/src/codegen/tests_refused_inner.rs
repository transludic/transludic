//! Any block is a way into its function: code can call it through a pointer, whether or not its
//! address stands in the image. What the block reads its caller's callers must hand over, and what
//! its function returns must all be there (deusex-web issue 3445). An address that isn't in the
//! image, or only where tc doesn't take it for one, has no entry: the interpreter runs it.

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

/// As `f`, in one block: the address stands before an instruction in its middle.
fn whole(a: &mut CodeAssembler, e: &Env, first: Body, inner: Body) -> R {
    let mut l = a.create_label();
    first(a, e)?;
    a.mov(dword_ptr(RESULT + 0x10), 5)?;
    a.set_label(&mut l)?;
    inner(a, e)?;
    a.ret()?;
    e.labels.borrow_mut().push(l);
    Ok(())
}

/// A switch whose table's length is known; each case does `inner`.
fn switch(a: &mut CodeAssembler, e: &Env, first: Body, inner: Body) -> R {
    first(a, e)?;
    a.and(eax, 3)?;
    a.jmp(dword_ptr(eax * 4 + e.table))?;
    for _ in 0..4 {
        let mut l = a.create_label();
        a.set_label(&mut l)?;
        inner(a, e)?;
        a.ret()?;
        e.labels.borrow_mut().push(l);
    }
    Ok(())
}

/// A switch with two cases, its table (`child` writes it) right in front of the harness's. Its
/// index is 2, which tc doesn't know: the first case of the other table.
fn runs_on(a: &mut CodeAssembler, e: &Env) -> R {
    a.mov(eax, dword_ptr(DATA + 0xc0))?;
    a.mov(eax, dword_ptr(eax * 4 + e.table - 12))?;
    a.jmp(dword_ptr(eax * 4 + e.table - 8))?;
    a.ret()?;
    a.nop()?;
    a.ret()
}

/// Calls the block. The word at esi + 0xc0 is 0 in every run, which tc doesn't know: without it
/// the call is a direct one to tc. The table holds the address.
fn call(a: &mut CodeAssembler, e: &Env) -> R {
    a.mov(eax, dword_ptr(esi + 0xc0))?;
    a.call(dword_ptr(eax + e.table))
}

/// A pointer that tc takes for code, being told it is an entry point: `v` + 0x10000 reads as an
/// instruction of two bytes and `add [eax], eax`.
fn pointer(a: &mut CodeAssembler, v: u32) -> R {
    a.dd(&[v])?;
    a.ret()
}

/// `v`, an address that isn't in the image, in eax. tc doesn't know the word at DATA + 0xc0.
fn computed(a: &mut CodeAssembler, v: u32) -> R {
    a.mov(eax, v - 0x1234)?;
    a.add(eax, 0x1234)?;
    a.add(eax, dword_ptr(DATA + 0xc0))
}

/// Where a test puts code: no block of tc's.
const COPY: u32 = DATA + 0x180;

/// Copies 0x40 bytes of the code at `from` there. The test changes a byte of the copy, so that tc's
/// code isn't run for it (runtime/src/code_copy.rs), behind the first 16, so that the interpreter
/// knows it for code.
fn copies(a: &mut CodeAssembler, from: u32) -> R {
    a.push(esi)?;
    a.push(edi)?;
    a.mov(esi, from)?;
    a.mov(edi, COPY)?;
    a.mov(ecx, 0x40)?;
    a.rep().movsb()?;
    a.pop(edi)?;
    a.pop(esi)
}

/// 20 bytes of code: what the test changes stands behind them.
fn in_front(a: &mut CodeAssembler) -> R {
    a.mov(dword_ptr(RESULT + 0x10), 5)?;
    a.mov(dword_ptr(RESULT + 0x14), 6)
}

/// Hands the function that calls the code a value in ebx, and reads none back. No block of these
/// modules reads ebx before it writes it, so tc has to take it from what isn't a block.
fn gives_ebx(a: &mut CodeAssembler, e: &Env) -> R {
    a.imul_3(ebx, edx, 77)?;
    a.call(e.at[3] as u64)?;
    a.mov(ebx, 1)?;
    a.ret()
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

/// The first function, f, its direct caller, and the function `outer` calls. What follows isn't run.
type Fns = &'static [Body];
const NOTHING: Body = |_, _| Ok(());

macro_rules! reads {
    ($r:expr) => {
        reads!($r, f)
    };
    ($r:expr, $f:ident) => {
        &[
            |a, e| outer(a, e, $r),
            |a, e| {
                $f(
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

/// Runs the kind as on the CPU, in a module without relocations (unless its name says that it needs
/// them) and in one with them (unless it has no address to relocate).
fn check(kind: &str) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let without = (!kind.contains("a_relocated_")).then_some("");
    let with = (!in_no_image(kind)).then_some("all");
    for relocated in without.into_iter().chain(with) {
        let modes = [
            ("TC_REFUSED_KIND", kind),
            ("TC_REFUSED_RELOCATED", relocated),
        ];
        in_child("inner::child", &modes);
    }
}

/// The block's address isn't in the image.
fn in_no_image(kind: &str) -> bool {
    kind.contains("a_computed_address")
}

/// The three registers a pointer's caller may read, all of them kept.
fn returned(a: &mut CodeAssembler, e: &Env) -> R {
    call(a, e)?;
    keep(a)
}

fn keep(a: &mut CodeAssembler) -> R {
    a.mov(dword_ptr(edi), eax)?;
    a.mov(dword_ptr(edi + 4), ecx)?;
    a.mov(dword_ptr(edi + 8), edx)?;
    a.ret()
}

fn three(a: &mut CodeAssembler, _: &Env) -> R {
    a.mov(eax, dword_ptr(esi + 4))?;
    a.mov(ecx, dword_ptr(esi + 8))?;
    a.mov(edx, dword_ptr(esi + 12))
}

/// Calls `v`, which isn't in the image, with a number and the address of where it is pushed.
fn hands_an_address(a: &mut CodeAssembler, v: u32) -> R {
    a.push(edx)?;
    a.push(esp)?;
    computed(a, v)?;
    a.call(eax)?;
    a.add(esp, 8)?;
    a.mov(dword_ptr(edi), eax)?;
    a.ret()
}

/// Reads its second argument through the first, writes it, and reads it so again.
fn reads_what_it_wrote(a: &mut CodeAssembler, _: &Env) -> R {
    a.mov(ecx, dword_ptr(esp + 4))?;
    a.mov(eax, dword_ptr(ecx))?;
    a.mov(dword_ptr(esp + 8), 0x55)?;
    a.imul_3(eax, eax, 3)?;
    a.add(eax, dword_ptr(ecx))?;
    a.ret()
}

/// `$f`'s block returns them.
macro_rules! returns {
    ($f:ident) => {
        &[
            returned,
            |a, e| $f(a, e, NOTHING, three),
            direct,
            |a, _| a.ret(),
        ]
    };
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
    a_block_in_the_image_returns_registers: returns!(f);
    a_block_in_the_image_returns_a_vector_register: &[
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
    a_block_with_its_address_in_the_code_section_reads_ebx: reads!(ebx);
    a_block_with_its_address_in_the_code_section_returns_registers: returns!(f);
    a_block_with_its_address_at_a_section_s_end_reads_ebx: reads!(ebx);
    a_block_with_its_address_at_a_section_s_end_returns_registers: returns!(f);
    a_block_with_its_address_in_a_relocated_table_taken_for_code_reads_ebx: &[
        |a, e| outer(a, e, ebx),
        |a, e| f(a, e, |a, _| a.mov(ebx, dword_ptr(esp)), |a, _| a.mov(dword_ptr(RESULT), ebx)),
        direct,
        |a, e| {
            a.mov(eax, dword_ptr(DATA + 0xc0))?;
            a.call(dword_ptr(eax + e.at[4]))?;
            a.ret()
        },
        |a, e| pointer(a, e.at[1] + 12),
    ];
    a_block_with_its_address_in_a_relocated_table_taken_for_code_returns_registers: &[
        |a, e| {
            a.mov(eax, dword_ptr(esi + 0xc0))?;
            a.call(dword_ptr(eax + e.at[4]))?;
            a.mov(dword_ptr(edi), eax)?;
            a.mov(dword_ptr(edi + 4), ecx)?;
            a.mov(dword_ptr(edi + 8), edx)?;
            a.ret()
        },
        |a, e| f(a, e, NOTHING, three),
        direct,
        |a, _| a.ret(),
        |a, e| pointer(a, e.at[1] + 9),
    ];
    the_middle_of_a_block_reads_ebx: reads!(ebx, whole);
    the_middle_of_a_block_returns_registers: returns!(whole);
    the_middle_of_a_block_returns_a_callees_registers: &[
        returned,
        |a, e| whole(a, e, NOTHING, |a, e| a.call(e.at[3] as u64)),
        direct,
        |a, e| {
            three(a, e)?;
            a.ret()
        },
    ];
    a_case_called_through_the_switch_s_table_reads_ebx: reads!(ebx, switch);
    a_case_called_through_the_switch_s_table_returns_registers: returns!(switch);
    a_case_that_the_table_in_front_runs_into_reads_ebx: &[
        |a, e| outer(a, e, ebx),
        |a, e| {
            switch(a, e, |a, _| a.mov(ebx, dword_ptr(esp)), |a, _| {
                a.mov(dword_ptr(RESULT), ebx)
            })
        },
        direct,
        runs_on,
    ];
    a_case_that_the_table_in_front_runs_into_returns_registers: &[
        |a, e| {
            a.call(e.at[3] as u64)?;
            keep(a)
        },
        |a, e| switch(a, e, NOTHING, three),
        direct,
        runs_on,
    ];
    a_block_at_a_computed_address_reads_ebx: &[
        |a, e| outer(a, e, ebx),
        |a, e| f(a, e, |a, _| a.mov(ebx, dword_ptr(esp)), |a, _| a.mov(dword_ptr(RESULT), ebx)),
        direct,
        |a, e| {
            computed(a, e.at[1] + 12)?;
            a.call(eax)?;
            a.ret()
        },
    ];
    a_block_at_a_computed_address_returns_registers: &[
        |a, e| {
            computed(a, e.at[1] + 9)?;
            a.call(eax)?;
            keep(a)
        },
        |a, e| f(a, e, NOTHING, three),
        direct,
    ];
    a_block_at_a_computed_address_returns_a_vector_register: &[
        |a, e| {
            computed(a, e.at[1] + 9)?;
            a.call(eax)?;
            a.movq(mmword_ptr(edi), mm2)?;
            a.emms()?;
            a.ret()
        },
        |a, e| f(a, e, NOTHING, |a, _| a.movq(mm2, mmword_ptr(esi))),
        direct,
    ];
    a_block_s_middle_at_a_computed_address_reads_ebx: &[
        gives_ebx,
        |a, e| whole(a, e, |a, _| a.mov(ebx, dword_ptr(esp)), |a, _| a.mov(dword_ptr(RESULT), ebx)),
        direct,
        |a, e| {
            computed(a, e.at[1] + 13)?;
            a.call(eax)?;
            a.ret()
        },
    ];
    a_copy_of_code_reads_ebx: &[
        |a, e| {
            // The last function's: its mov stores ebx there, not edx.
            copies(a, e.at[4])?;
            a.xor(byte_ptr(COPY + 21), 0x15 ^ 0x1d)?;
            gives_ebx(a, e)
        },
        |a, _| a.ret(),
        direct,
        |a, _| {
            computed(a, COPY)?;
            a.call(eax)?;
            a.ret()
        },
        |a, _| {
            in_front(a)?;
            a.mov(dword_ptr(RESULT), edx)?;
            a.ret()
        },
    ];
    a_function_at_a_computed_address_reads_ebx: &[
        |a, e| outer(a, e, ebx),
        |a, _| {
            a.mov(dword_ptr(RESULT), ebx)?;
            a.ret()
        },
        direct,
        |a, e| {
            computed(a, e.at[1])?;
            a.call(eax)?;
            a.ret()
        },
    ];
    a_function_at_a_computed_address_returns_registers: &[
        |a, e| {
            computed(a, e.at[1])?;
            a.call(eax)?;
            keep(a)
        },
        |a, e| {
            three(a, e)?;
            a.ret()
        },
        direct,
    ];
    a_function_at_a_computed_address_returns_a_vector_register: &[
        |a, e| {
            computed(a, e.at[1])?;
            a.call(eax)?;
            a.movq(mmword_ptr(edi), mm2)?;
            a.emms()?;
            a.ret()
        },
        |a, _| {
            a.movq(mm2, mmword_ptr(esi))?;
            a.ret()
        },
        direct,
    ];
    a_function_at_a_computed_address_returns_a_tail_callee_s_registers: &[
        |a, e| {
            computed(a, e.at[1])?;
            a.call(eax)?;
            keep(a)
        },
        |a, e| a.jmp(e.at[3] as u64),
        direct,
        |a, e| {
            three(a, e)?;
            a.ret()
        },
        |a, e| {
            a.call(e.at[3] as u64)?;
            a.mov(eax, 1)?;
            a.mov(ecx, 2)?;
            a.mov(edx, 3)?;
            a.ret()
        },
    ];
    a_function_at_a_computed_address_reads_its_argument_through_a_pointer: &[
        |a, e| hands_an_address(a, e.at[1]),
        reads_what_it_wrote,
        direct,
    ];
    a_function_that_a_refused_one_calls_at_a_computed_address_reads_its_argument_through_a_pointer: &[
        |a, e| {
            a.call(e.at[3] as u64)?;
            a.ret()
        },
        reads_what_it_wrote,
        direct,
        |a, e| {
            // Not in the IR, so in the interpreter.
            a.lock().not(dword_ptr(edi + 8))?;
            hands_an_address(a, e.at[1])
        },
    ];
    a_function_at_a_computed_address_leaves_ecx_to_code_without_a_block: &[
        |a, e| {
            // The last function, copied into the data. Its mov at 21 stores ecx there, not edx, so
            // no compiled code reads ecx.
            copies(a, e.at[3])?;
            a.xor(byte_ptr(COPY + 22), 0x17 ^ 0x0f)?;
            a.mov(eax, COPY)?;
            a.add(eax, dword_ptr(DATA + 0xc0))?;
            a.call(eax)?;
            a.ret()
        },
        |a, _| {
            // ecx comes back as it was.
            a.push(ecx)?;
            a.mov(ecx, dword_ptr(esi + 8))?;
            a.imul_2(ecx, dword_ptr(esi + 4))?;
            a.mov(dword_ptr(edi + 0x20), ecx)?;
            a.pop(ecx)?;
            a.ret()
        },
        direct,
        |a, e| {
            // What GCC makes of a call to a function it knows to leave ecx alone.
            a.imul_3(ecx, edx, 77)?;
            computed(a, e.at[1])?;
            a.call(eax)?;
            a.mov(dword_ptr(edi), edx)?;
            a.ret()
        },
    ];
}

#[test]
#[ignore = "the tests above run it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let kind = std::env::var("TC_REFUSED_KIND").unwrap();
    let &(_, fns) = KINDS.iter().find(|k| k.0 == kind).unwrap();
    let mut p = program(vec![case("case", &[], fns)]);
    p.scan_memory = true;
    // The functions, the table's entries, the table.
    let table = &p.image[(TABLES - IMAGE) as usize..][..16];
    let entries = table
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w));
    let block = entries.clone().next().unwrap();
    let mut addresses: Vec<u32> = entries.chain(p.at[0].iter().copied()).collect();
    addresses.extend(TABLES - 16..TABLES + 16);
    if kind.contains("table_taken_for_code") || in_no_image(&kind) {
        // The table alone names the block, not the harness's.
        p.image[(TABLES - IMAGE) as usize..][..16].fill(0);
    }
    if kind.contains("the_table_in_front") {
        let table = (TABLES - IMAGE) as usize;
        let at = p.at[0][3];
        let code = &p.image[(at - IMAGE) as usize..];
        let jump = code.windows(3).position(|w| w == [0xff, 0x24, 0x85]);
        let case = at + jump.unwrap() as u32 + 7;
        addresses.extend([case, case + 1]);
        for (n, v) in [2, case, case + 1].into_iter().enumerate() {
            p.image[table - 12 + 4 * n..][..4].copy_from_slice(&v.to_le_bytes());
        }
    }
    if in_no_image(&kind) {
        let at = match kind.starts_with("a_block") {
            true => block,
            false => p.at[0][1],
        };
        let there = |v: u32| p.image.windows(4).any(|w| w == v.to_le_bytes());
        assert!(!there(at) && there(at - 0x1234), "{kind}");
    }
    if kind.contains("the_code_section") {
        p.code = IMAGE;
    }
    if kind.contains("a_section_s_end") {
        p.end = Some(TABLES + 4);
    }
    if std::env::var("TC_REFUSED_RELOCATED").unwrap() == "all" {
        let words = crate::gather::words_in(&p.image, IMAGE..CODE + 0x1000);
        p.relocated = (words.filter(|(_, v)| addresses.contains(v)))
            .map(|(at, v)| (IMAGE + at, v))
            .collect();
        assert!(!p.relocated.is_empty());
    }
    translate(&p, &out).unwrap();
    // wasm has one body for both ways in, and no test runs it here.
    let file = out.join(format!("ir/t_{:x}.ll-wasm32", p.at[0][1]));
    let wasm = std::fs::read_to_string(file).unwrap();
    let left: Vec<&str> = (wasm.lines())
        .filter(|l| l.contains("insertvalue"))
        .filter(|l| l.contains("i32 undef"))
        .collect();
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let l = load(&out);
        let refused = kind.contains("a_refused_one").then(|| p.at[0][3]);
        for a in &p.at[0] {
            let compiled = l.owner.get(a).is_some_and(|o| o.is_some());
            assert_eq!(compiled, Some(*a) != refused, "{kind}: {a:x}");
        }
        let bad = run_all(&p, l);
        assert!(bad.is_empty(), "{kind}\n{}", bad.join("\n"));
    }
    assert!(
        left.is_empty(),
        "{kind}: wasm's return leaves out\n{}",
        left.join("\n")
    );
}

/// The address one byte into an instruction is no way in, though the image holds it: no row in the
/// code map, and without the interpreter going there stops the program and says so.
#[test]
fn an_address_inside_an_instruction_stops() {
    in_child("inner::inside_child", &[]);
}

#[test]
#[ignore = "the test above runs it, with tc's environment"]
fn inside_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let fns: Fns = reads!(ebx, whole);
    let mut p = program(vec![case("case", &[], fns)]);
    let word = (TABLES - IMAGE) as usize;
    p.image[word] += 1;
    let at = u32::from_le_bytes(p.image[word..][..4].try_into().unwrap());
    stops(&p, &out, at);
}

/// As taken.rs says: without relocations, no way in at an address that stands only in a
/// table of pointers which tc took for code. In the middle of a block it has no row: the same stop.
#[test]
fn the_middle_of_a_block_with_its_address_in_a_table_taken_for_code_stops() {
    in_child("inner::table_child", &[]);
}

#[test]
#[ignore = "the test above runs it, with tc's environment"]
fn table_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let fns: Fns = &[
        |a, e| outer(a, e, ebx),
        |a, e| {
            let read = |a: &mut CodeAssembler, _: &Env| a.mov(ebx, dword_ptr(esp));
            whole(a, e, read, |a, _| a.mov(dword_ptr(RESULT), ebx))
        },
        direct,
        |a, e| {
            a.mov(eax, dword_ptr(DATA + 0xc0))?;
            a.call(dword_ptr(eax + e.at[4]))?;
            a.ret()
        },
        |a, e| pointer(a, e.at[1] + 13),
    ];
    let mut p = program(vec![case("case", &[], fns)]);
    let word = (TABLES - IMAGE) as usize;
    let at = u32::from_le_bytes(p.image[word..][..4].try_into().unwrap());
    p.image[word..][..16].fill(0);
    let table = (p.at[0][4] - IMAGE) as usize;
    assert_eq!(p.image[table..][..4], at.to_le_bytes());
    stops(&p, &out, at);
}

/// Going to `at` without the interpreter.
fn stops(p: &Program, out: &Path, at: u32) {
    translate(p, out).unwrap();
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let l = load(out);
        assert!(l.owner[&p.at[0][1]].is_some(), "not compiled");
        assert!(!l.owner.contains_key(&at) && !l.dropped.contains(&at));
        let memory = runtime::Memory::leak_new(SIZE);
        memory.bytes[IMAGE as usize..][..p.image.len()].copy_from_slice(&p.image);
        let funcs = l.ir_funcs.unwrap();
        let mut ctx = Context::new(CPU::default(), 0, 0, memory, runtime::CodeMap::EMPTY, funcs);
        runtime::interp_api::set_enabled(false);
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ctx.dispatch(at)));
        let said = stopped.expect_err("it went on");
        let said = said.downcast_ref::<String>().unwrap();
        assert!(said.contains(&format!("unknown addr {at:x}")), "{said}");
    }
}
