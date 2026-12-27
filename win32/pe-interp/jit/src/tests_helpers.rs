//! The helper table (helpers.rs): a row for every runtime function compiled code calls and none
//! for one that isn't there, and each row's words are what the function reads and writes.

use std::collections::BTreeSet;

use runtime::{CPU, Context, Flags, Memory, tcir as t};

use crate::helpers::*;
use crate::tests_tcexec_fns::{DATA, Out, init, out};
use crate::tests_tcgeneric::runtime_sigs;

/// The functions a source declares in LLVM text: up to a `{` where the name goes on with a
/// formatted number.
fn declared(text: &str) -> BTreeSet<(String, bool)> {
    let mut found = BTreeSet::new();
    for (i, _) in text.match_indices("declare ") {
        let line = text[i..].split(['\n', '\\']).next().unwrap();
        let Some((_, name)) = line.split_once('@') else {
            continue;
        };
        let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let end = name.find(|c| !ident(c)).unwrap_or(name.len());
        let (name, rest) = name.split_at(end);
        if ["tcir_", "tcic_", "jit_"]
            .iter()
            .any(|p| name.starts_with(p))
        {
            found.insert((name.to_string(), rest.starts_with('{')));
        }
    }
    found
}

#[test]
fn every_declared_function_has_a_row() {
    assert_eq!(
        declared("\"declare i32 @tcir_a(ptr)\\ndeclare void @tcir_b_{n}(ptr)\"\ndeclare i32 @f()"),
        [("tcir_a".to_string(), false), ("tcir_b_".to_string(), true)].into()
    );
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = declared(crate::llvm::HEADER);
    assert!(all.len() > 20);
    for f in std::fs::read_dir(src).unwrap() {
        let f = f.unwrap();
        let name = f.file_name().into_string().unwrap();
        if name.starts_with("llvm") && name.ends_with(".rs") {
            all.extend(declared(&std::fs::read_to_string(f.path()).unwrap()));
        }
    }
    for (name, open) in &all {
        let name = if *open {
            format!("{name}1")
        } else {
            name.clone()
        };
        row(&name).unwrap();
    }
    // And no row for a function nothing declares.
    let known = |r: &Row, open: bool| all.contains(&(r.name.to_string(), open));
    for r in ROWS {
        assert!(known(r, false), "{} isn't declared anywhere", r.name);
    }
    for r in FAMILIES {
        assert!(known(r, true), "{} isn't declared anywhere", r.name);
    }
}

#[test]
fn rows_and_the_runtimes_functions_agree() {
    let sigs = runtime_sigs();
    for name in sigs.keys() {
        row(name).unwrap();
    }
    for r in ROWS.iter().filter(|r| r.name.starts_with("tcir_")) {
        assert!(sigs.contains_key(r.name), "{} isn't the runtime's", r.name);
    }
    let names: Vec<_> = ROWS.iter().map(|r| r.name).collect();
    assert!(names.is_sorted_by(|a, b| a < b), "one row a name, in order");
    for r in ROWS.iter().chain(FAMILIES) {
        let takes_state = r.name.starts_with("jit_")
            || sigs
                .get(r.name)
                .is_some_and(|(_, p)| p.first() == Some(&"ptr"));
        assert!(takes_state || (r.reads, r.writes) == (0, 0), "{r:?}");
        assert!(!r.guest || (r.reads, r.writes) == (ALL, ALL), "{r:?}");
    }
    assert!(row("tcir_new").is_err());
    assert!(row("tcic_").is_err());
    assert_eq!(row("tcic_401000").unwrap().reads, 0);
}

/// `Out`'s parts by the table's words.
fn split(o: &Out) -> Vec<(Words, Vec<u128>)> {
    let mut v: Vec<_> = (0..8).map(|k| (1 << k, vec![o.regs[k] as u128])).collect();
    v.push((FLAGS, vec![o.flags as u128]));
    let (top, st, control, cc) = &o.fpu;
    let mut x: Vec<u128> = st.iter().map(|b| *b as u128).collect();
    x.extend([*top as u128, *control as u128, *cc as u128]);
    v.push((X87, x));
    v.push((MMX, o.mmx.iter().map(|b| *b as u128).collect()));
    v.push((XMM, o.xmm.to_vec()));
    v
}

/// Another value in `word`.
fn disturb(ctx: &mut Context, word: Words) {
    let r = &mut ctx.cpu.regs;
    match word {
        EAX => r.eax ^= 0x5a5a_5a5a,
        ECX => r.ecx ^= 1,
        EDX => r.edx ^= 0x5a5a_5a5a,
        EBX => r.ebx ^= 0x5a5a_5a5a,
        ESI => r.esi ^= 0x40,
        EDI => r.edi ^= 0x40,
        ESP => r.esp ^= 0x5a5a_5a5a,
        EBP => r.ebp ^= 0x5a5a_5a5a,
        FLAGS => ctx.cpu.flags ^= Flags::DF | Flags::CF | Flags::ZF,
        X87 => {
            let f = &mut ctx.cpu.fpu;
            f.st = f.st.map(|v| if v == 3.0 { 4.0 } else { 3.0 });
            f.control ^= 0x0c00;
            f.cc ^= 0x4000;
        }
        MMX => ctx.cpu.mmx.mm0 ^= 0x5a5a_5a5a,
        XMM => ctx.cpu64.xmm[1] ^= 0x5a5a_5a5a,
        _ => unreachable!(),
    }
}

type Call = Box<dyn Fn(&mut Context) -> u64>;

/// Each helper that is given the state and runs no guest code, over its forms.
fn cases() -> Vec<(&'static str, Call)> {
    fn st(ctx: &mut Context) -> *mut u8 {
        let whole = std::ptr::from_mut(ctx).cast::<u8>();
        unsafe { whole.add(std::mem::offset_of!(Context, cpu)) }
    }
    let mut v: Vec<(&'static str, Call)> = Vec::new();
    macro_rules! case {
        ($name:literal, |$st:ident| $e:expr) => {
            v.push((
                $name,
                Box::new(move |ctx| {
                    let $st = st(ctx);
                    #[allow(clippy::unit_arg)]
                    unsafe {
                        Value::word($e)
                    }
                }),
            ))
        };
    }
    for size in [1, 2, 4] {
        case!("tcir_rep_movs", |st| t::tcir_rep_movs(st, size, 3));
        case!("tcir_rep_stos", |st| t::tcir_rep_stos(st, size));
        case!("tcir_xchg", |st| t::tcir_xchg(st, size, DATA, 77));
        case!("tcir_locked", |st| t::tcir_locked(st, 0, size, DATA, 77));
        case!("tcir_cmpxchg", |st| t::tcir_cmpxchg(st, size, DATA, 0, 7));
    }
    case!("tcir_cmpxchg8b", |st| t::tcir_cmpxchg8b(st, DATA, 0, 7));
    case!("tcir_maskmov", |st| t::tcir_maskmov(st, DATA, 7, !0));
    case!("tcir_ldmxcsr", |st| t::tcir_ldmxcsr(st, 0x1f80));
    case!("tcir_stmxcsr", |st| t::tcir_stmxcsr(st));
    case!("tcir_recursion_room", |st| t::tcir_recursion_room(st));
    case!("tcir_left", |st| t::tcir_left(st, 1));
    case!("tcir_real_in", |st| {
        runtime::tcir_real::tcir_real_in(st, 0x3da, 8)
    });
    case!("tcir_real_out", |st| {
        runtime::tcir_real::tcir_real_out(st, 0x80, 8, 0)
    });
    case!("tcir_vga_read_1", |st| {
        runtime::tcir_dos::tcir_vga_read_1(st, DATA)
    });
    case!("tcir_vga_read_2", |st| {
        runtime::tcir_dos::tcir_vga_read_2(st, DATA)
    });
    case!("tcir_vga_read_4", |st| {
        runtime::tcir_dos::tcir_vga_read_4(st, DATA)
    });
    case!("tcir_vga_write_1", |st| {
        runtime::tcir_dos::tcir_vga_write_1(st, DATA, 77)
    });
    case!("tcir_vga_write_2", |st| {
        runtime::tcir_dos::tcir_vga_write_2(st, DATA, 77)
    });
    case!("tcir_vga_write_4", |st| {
        runtime::tcir_dos::tcir_vga_write_4(st, DATA, 77)
    });
    // Every ir::FpuImage.
    for op in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18] {
        case!("tcir_fpu_image", |st| t::tcir_fpu_image(st, op, DATA + 16));
    }
    v
}

trait Value {
    fn word(self) -> u64;
}
impl Value for () {
    fn word(self) -> u64 {
        0
    }
}
impl Value for u32 {
    fn word(self) -> u64 {
        self.into()
    }
}
impl Value for u64 {
    fn word(self) -> u64 {
        self
    }
}

/// A word a row leaves out may hold anything and comes back as it was; one it names is read, or
/// written, by some form of the helper.
#[test]
fn rows_say_what_the_functions_do() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // k 3 has values on the x87 stack.
    let mut run = |f: &Call, other: Option<Words>| {
        init(&mut ctx, 3);
        ctx.cpu.regs.ecx = 3;
        for w in other {
            disturb(&mut ctx, w);
        }
        let start = split(&out(&ctx, 0));
        let r = f(&mut ctx);
        let end = out(&ctx, 0);
        (start, split(&end), (r, end.mem))
    };
    let mut seen = std::collections::BTreeMap::new();
    for (name, f) in cases() {
        let row = row(name).unwrap();
        let (reads, writes) = seen.entry(row.name).or_insert((0, 0));
        let (start, end, result) = run(&f, None);
        for ((w, a), (_, b)) in start.iter().zip(&end) {
            if a != b {
                assert!(row.writes & w != 0, "{name} writes word {w:#x}");
                *writes |= w;
            }
        }
        for word in (0..12).map(|k| 1 << k) {
            let (start, other, r) = run(&f, Some(word));
            let same = r == result
                && (end.iter().zip(&other).zip(&start))
                    .all(|(((w, a), (_, b)), (_, s))| a == b || (*w == word && b == s));
            if !same {
                assert!(row.reads & word != 0, "{name} reads word {word:#x}");
                *reads |= word;
            }
        }
    }
    for r in ROWS.iter().chain(FAMILIES).filter(|r| !r.guest) {
        let state = runtime_sigs()
            .iter()
            .any(|(n, (_, p))| n.starts_with(r.name) && p.first() == Some(&"ptr"));
        let seen = seen.get(r.name).copied();
        assert_eq!(seen.is_some(), state, "{}: a case for each", r.name);
        assert_eq!(seen.unwrap_or((0, 0)), (r.reads, r.writes), "{}", r.name);
    }
}
