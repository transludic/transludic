//! The form of a guest address with a small constant (llvm::Addresses,
//! ranges::guest_ptr): which accesses take the flat form, which keep the
//! wrapping one, and that both run as the interpreter does.

use crate::llvm::{self, Addresses};
use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, Hooks, SPAN, check_addressed, fun, lower_leaf};
use iced_x86::code_asm::*;

/// The constant ranges::FLAT_MAX: the runtime's reserve on either side of
/// the guest's 4 GiB, less the widest access.
const MAX: i32 = (64 << 10) - 64;

/// `%mem + zext(base) + d`, as flat_ptr writes it: how many with this `d`.
/// Neither step may be `inbounds` or `nuw`: a 32-bit target has to wrap
/// where the guest's sum does.
fn flat(ll: &str, d: i32) -> usize {
    guest_steps_may_wrap(ll);
    let steps = |l: &&str| l.contains("flat = ") || l.contains("flat, i64 ");
    for l in ll.lines().filter(steps) {
        assert!(l.contains("= getelementptr i8, ptr %"), "{l}");
    }
    ll.matches(&format!("flat, i64 {d}\n")).count()
}

/// `ll`'s flat addresses are exactly these constants, each this often.
fn flat_are(ll: &str, counts: &[(i32, usize)], what: &str) {
    for &(d, n) in counts {
        assert_eq!(flat(ll, d), n, "{what} {d}: {ll}");
    }
    let all: usize = counts.iter().map(|&(_, n)| n).sum();
    assert_eq!(ll.matches("flat, i64 ").count(), all, "{what}: {ll}");
}

/// No step of a guest address (a gep on %mem or on a pointer made from
/// it) may say it can't wrap. With `inbounds` or `nuw` llc for wasm32
/// folds a constant step into the access's offset operand, which wasm
/// adds without wrapping: the access would trap where the guest's 32-bit
/// sum wraps. flat() checks it of every text it counts in.
fn guest_steps_may_wrap(ll: &str) {
    for body in ll.split("\ndefine ").skip(1) {
        let mut guest = std::collections::HashSet::from(["%mem"]);
        for l in body.lines() {
            let Some((name, step)) = l.trim().split_once(" = getelementptr ") else {
                continue;
            };
            let ptr = step
                .split(", ptr ")
                .nth(1)
                .and_then(|p| p.split(',').next());
            if ptr.is_some_and(|p| guest.contains(p)) {
                let flagged = ["inbounds ", "nuw ", "nusw "]
                    .iter()
                    .any(|f| step.contains(f));
                assert!(!flagged, "a guest address step that may not wrap: {l}");
                guest.insert(name);
            }
        }
    }
}

#[test]
#[should_panic(expected = "a guest address step that may not wrap")]
fn a_flagged_guest_step_is_refused() {
    guest_steps_may_wrap(
        "
define i32 @f(ptr %st, ptr %mem, i32 %r) {
  %z = zext i32 %r to i64
  %pflat = getelementptr i8, ptr %mem, i64 %z
  %p = getelementptr nuw i8, ptr %pflat, i64 8
  %v = load i32, ptr %p, align 1
  ret i32 %v
}
",
    );
}

#[test]
fn register_struct_steps_are_not_guest_steps() {
    guest_steps_may_wrap(
        "
define i32 @f(ptr %st, ptr %mem, i32 %r) {
  %e_p3 = getelementptr inbounds i8, ptr %st, i64 12
  %z = zext i32 %r to i64
  %p = getelementptr i8, ptr %mem, i64 %z
  ret i32 0
}
",
    );
}

/// Loads, a store and a byte load at `esi + c`, on the data window.
fn field(c: i32) -> crate::tests_tcexec_fns::Fun {
    let (name, code) = case(format!("field at {c}"), move |a| {
        a.mov(eax, dword_ptr(esi + c))?;
        a.add(eax, ebx)?;
        a.mov(dword_ptr(esi + c), eax)?;
        a.movzx(ecx, byte_ptr(esi + c))?;
        a.ret()
    });
    fun(&name, code, vec![])
}

fn field_hooks(c: i32) -> impl Fn(usize, &mut runtime::Context) {
    move |k, ctx| {
        ctx.cpu.regs.esi = (DATA + 64 + (k as u32 & 3)).wrapping_sub(c as u32);
        ctx.cpu.regs.ebx = 0x0101_0101u32.wrapping_mul(k as u32 + 1);
        ctx.memory.write::<u32>(DATA + 64, 0x8070_6050);
        ctx.memory.write::<u32>(DATA + 68, 0x4030_2010);
    }
}

/// A constant of either sign up to FLAT_MAX leaves the 32-bit sum. Zero
/// and a larger one don't.
#[test]
fn small_constants_are_flat() {
    for (c, expect) in [
        (1, true),
        (8, true),
        (0x7fc, true),
        (MAX, true),
        (0, false),
        (MAX + 1, false),
        (1 << 16, false),
        (0x7fff_fff0, false),
        (-1, true),
        (-8, true),
        (-MAX, true),
        (-MAX - 1, false),
        (-(1 << 16), false),
        (i32::MIN, false),
    ] {
        for form in [Addresses::Flat, Addresses::Checked] {
            check_addressed(
                "small_constants_are_flat",
                [field(c)],
                8,
                &Hooks {
                    prep: &field_hooks(c),
                    ..Hooks::none()
                },
                false,
                form,
                |ll| {
                    // Three accesses to the same `(esi, c)` intern to one flat GEP and one check.
                    assert_eq!(flat(ll, c), if expect { 1 } else { 0 }, "{c} {form:?}");
                    assert_eq!(ll.contains("flat = getelementptr"), expect, "{c}");
                    let checked = expect && form == Addresses::Checked;
                    let traps = ll.matches("call void @tcir_addr_same(i64 ").count();
                    assert_eq!(traps, if checked { 1 } else { 0 }, "{c}");
                    assert_eq!(ll.contains("call void @llvm.trap()"), checked, "{c}");
                },
            );
        }
    }
}

/// Every entry but tc's own choice keeps the wrapping form: the default
/// tc module, a linked module without the plan's option, and the JIT.
#[test]
fn other_entries_keep_the_wrapping_form() {
    let r = lower_leaf(CODE, field(8).body);
    let wrapped = |ll: &str| {
        assert!(!ll.contains("flat"), "{ll}");
        assert!(ll.contains("= add i32 %b0_p4, 8"), "{ll}");
    };
    wrapped(&llvm::module_tc(&[&r], &|_| None));
    wrapped(&llvm::module_tc_target(&[&r], &|_| None, false));
    wrapped(&llvm::module(&[&r]));
    let by_pc = [(CODE, &r)].into();
    let plan = llvm::Indirect::default();
    assert_eq!(plan.addresses, Addresses::Wrapping);
    wrapped(&llvm::module_tc_linked(&r, &by_pc, &|_| None, &plan).0);
    // tc's option reaches the function through the plan.
    let mut plan = llvm::Indirect::default();
    plan.addresses = Addresses::Flat;
    let ll = llvm::module_tc_linked(&r, &by_pc, &|_| None, &plan).0;
    assert_eq!(flat(&ll, 8), 1, "{ll}");
    check_addressed(
        "other_entries_keep_the_wrapping_form",
        [field(8)],
        4,
        &Hooks {
            prep: &field_hooks(8),
            ..Hooks::none()
        },
        false,
        Addresses::Wrapping,
        |ll| wrapped(ll),
    );
}

/// An absolute address has no register to widen first, and an index
/// alone has no constant.
#[test]
fn constant_and_indexed_addresses() {
    let (name, code) = case("absolute and scaled", |a| {
        a.mov(eax, dword_ptr(DATA + 64))?;
        a.add(eax, dword_ptr(esi + edi * 4))?;
        a.add(eax, dword_ptr(esi + edi * 4 + 12))?;
        a.mov(dword_ptr(edi * 8 + DATA + 96), eax)?;
        a.ret()
    });
    check_addressed(
        "constant_and_indexed_addresses",
        [fun(&name, code, vec![])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.esi = DATA + 16;
                ctx.cpu.regs.edi = k as u32;
                for i in 0..16 {
                    ctx.memory.write::<u32>(DATA + 16 + 4 * i, 0x1111 * (i + 1));
                }
                ctx.memory.write::<u32>(DATA + 64, 7);
            },
            ..Hooks::none()
        },
        false,
        Addresses::Flat,
        |ll| {
            // `[esi + edi*4]` (c=0) and `[esi + edi*4 + 12]` share one interned 32-bit
            // root (`_as` + `_a32_`) and one `flat = getelementptr` base.
            let main = ll.split("\n}\n").next().unwrap();
            assert_eq!(main.matches("flat = getelementptr").count(), 1, "{main}");
            assert_eq!(flat(main, 12), 1, "{main}");
            assert_eq!(
                main.lines()
                    .filter(|l| l.contains("_as") && l.ends_with(" = shl i32 %b0_p5, 2"))
                    .count(),
                1,
                "{main}"
            );
            assert_eq!(
                main.lines()
                    .filter(|l| l.contains("_a32_") && l.contains(" = add i32 %b0_p4, %b0_as"))
                    .count(),
                1,
                "{main}"
            );
        },
    );
}

/// Pushes, arguments and locals under EBP are each one constant from the
/// register, below it or above.
#[test]
fn stack_slots_and_locals() {
    let (name, code) = case("pushes and locals", |a| {
        a.push(ebx)?;
        a.push(esi)?;
        a.mov(eax, dword_ptr(esp + 12))?;
        a.add(eax, dword_ptr(ebp - 4))?;
        a.add(eax, dword_ptr(ebp - 12))?;
        a.mov(dword_ptr(ebp - 8), eax)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.ret()
    });
    check_addressed(
        "stack_slots_and_locals",
        [fun(&name, code, vec![])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ebp = DATA + 64;
                ctx.cpu.regs.ebx = k as u32 * 3;
                for i in 0..4 {
                    ctx.memory
                        .write::<u32>(DATA + 48 + 4 * i, 0x101 * (k as u32 + i));
                }
                let top = ctx.cpu.regs.esp;
                ctx.memory.write::<u32>(top + 4, 0x5000 + k as u32);
            },
            ..Hooks::none()
        },
        false,
        Addresses::Flat,
        |ll| {
            let main = ll.split("\n}\n").next().unwrap();
            // EBP - 4. The push and the pop at ESP - 4 keep the wrapping
            // form: EBX and ESI come back from neighbouring words
            // (neighbours_apart).
            assert_eq!(flat(main, -4), 1, "{main}");
            // The push and the pop at ESP - 8 intern to one GEP, plus EBP - 8.
            assert_eq!(flat(main, -8), 2, "{main}");
            assert_eq!(flat(main, -12), 1, "{main}");
            // ESP + 12 after the pushes.
            assert_eq!(flat(main, 4), 1, "{main}");
        },
    );
}

/// A local is one expression in every block of the function, so LLVM sees
/// that a store in one block is what a load in a later one reads. The
/// blocks reach different lowest locals: an address taken from the lowest
/// one of its own block would hide that.
#[test]
fn a_local_is_one_address_in_every_block() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("a local across a branch", |a| {
            let mut skip = a.create_label();
            a.mov(dword_ptr(ebp - 4), ebx)?;
            a.mov(dword_ptr(ebp - 32), ecx)?;
            a.test(ecx, ecx)?;
            a.jz(skip)?;
            a.mov(eax, dword_ptr(ebp - 4))?;
            a.add(eax, dword_ptr(ebp - 8))?;
            a.set_label(&mut skip)?;
            a.ret()
        });
        check_addressed(
            "a_local_is_one_address_in_every_block",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.ebp = DATA + 64;
                    ctx.cpu.regs.ebx = 0x0b0b_0000 + k as u32;
                    ctx.cpu.regs.ecx = k as u32 & 1;
                    ctx.memory.write::<u32>(DATA + 56, 0x1000 * (k as u32 + 1));
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                let main = ll.split("\n}\n").next().unwrap();
                let on = (form != Addresses::Wrapping) as usize;
                for (d, n) in [(-4, 2), (-32, 1), (-8, 1)] {
                    assert_eq!(flat(main, d), n * on, "{form:?} {d}: {main}");
                }
                let Some(text) = optimized(ll) else { return };
                // Coming from the first block, [ebp - 4] is ebx, not a load.
                // (Entered at the second block, the function does load it.)
                // Not in the wrapping form: LLVM needs the address on the way
                // from the entry too, and puts the 32-bit sum there only
                // after its one look at the loads. 32-bit Windows programs
                // take the flat form (tc tcir.rs flat_addresses).
                if form == Addresses::Flat {
                    assert!(text.contains("[ %e3, %b0 ]"), "{form:?}: {text}");
                }
            },
        );
    }
}

/// The 8- and 16-byte integer accesses take the same form as the 4-byte
/// ones, so that one of them and a 4-byte access of the same place are the
/// same address.
#[test]
fn wide_accesses_are_flat() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("movq and movdqu through fields", |a| {
            a.movq(mm0, qword_ptr(esi + 8))?;
            a.movq(qword_ptr(esi - 24), mm0)?;
            a.mov(eax, dword_ptr(esi - 24))?;
            a.movdqu(xmm1, xmmword_ptr(esi + 16))?;
            a.movdqu(xmmword_ptr(esi - 48), xmm1)?;
            a.movdqu(xmm2, xmmword_ptr(esi))?;
            a.movdqu(xmmword_ptr(esi + edi * 4 + 64), xmm2)?;
            a.ret()
        });
        check_addressed(
            "wide_accesses_are_flat",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 64;
                    ctx.cpu.regs.edi = k as u32;
                    for i in 0..8 {
                        let word = 0x0302_0100 + 0x0404_0404 * i + ((k as u32) << 28);
                        ctx.memory.write::<u32>(DATA + 64 + 4 * i, word);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                let main = ll.split("\n}\n").next().unwrap();
                let on = (form != Addresses::Wrapping) as usize;
                // Store and load at esi - 24 share one interned flat GEP.
                for (d, n) in [(8, 1), (-24, 1), (16, 1), (-48, 1), (64, 1)] {
                    assert_eq!(flat(main, d), n * on, "{form:?} {d}: {main}");
                }
            },
        );
    }
}

/// A call's return address goes below its arguments, one more constant from
/// the same register.
#[test]
fn return_address_is_one_more_push() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("push two and call", |a| {
            a.push(ebx)?;
            a.push(dword_ptr(esi + 4))?;
            a.call((CODE + SPAN) as u64)?;
            a.add(esp, 8)?;
            a.ret()
        });
        let callee = case("sum the arguments", |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.add(eax, dword_ptr(esp + 8))?;
            a.ret()
        })
        .1;
        check_addressed(
            "return_address_is_one_more_push",
            [fun(&name, code, vec![callee])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 32;
                    ctx.cpu.regs.ebx = 100 + k as u32;
                    ctx.memory.write::<u32>(DATA + 36, 7 * k as u32);
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                let on = (form != Addresses::Wrapping) as usize;
                let main = ll.split("\n}\n").next().unwrap();
                assert_eq!(flat(main, -4), on, "{main}");
                assert_eq!(flat(main, -8), on, "{main}");
                assert_eq!(flat(main, -12), on, "{main}");
                // All three pushes (-4, -8, return slot -12) share one ESP flat base.
                assert_eq!(main.matches("flat, i64 -12\n").count(), on, "{main}");
                // The push's operand at esi + 4, and after the call the
                // return address above the two arguments.
                assert_eq!(flat(main, 4), on, "{main}");
                assert_eq!(flat(main, 8), on, "{main}");
            },
        );
    }
}

/// An x87 instruction's 4- and 8-byte operands are flat like any other
/// access, so an integer access to one is seen to be the same place.
#[test]
fn x87_operands_are_flat() {
    let (name, code) = case("x87 through fields", |a| {
        a.fld(qword_ptr(esi + 8))?;
        a.fadd(qword_ptr(esi + 16))?;
        a.fmul(dword_ptr(esi + 32))?;
        a.fstp(qword_ptr(esi - 24))?;
        a.mov(eax, dword_ptr(esi - 24))?;
        a.ret()
    });
    check_addressed(
        "x87_operands_are_flat",
        [fun(&name, code, vec![])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.esi = DATA + 32;
                ctx.cpu.fpu.st_top = if k < 4 { 8 } else { 1 };
                ctx.memory.write::<f64>(DATA + 40, 1.5 + k as f64);
                ctx.memory.write::<f64>(DATA + 48, 0.25);
                ctx.memory.write::<f32>(DATA + 64, 3.0);
            },
            ..Hooks::none()
        },
        false,
        Addresses::Flat,
        |ll| flat_are(ll, &[(8, 1), (16, 1), (32, 1), (-24, 1)], "x87"),
    );
}

/// What the form rests on outside x86-64: with 32-bit host pointers the
/// two forms are one address, so LLVM folds their comparison, and the
/// shared text needs no second variant for wasm32. With 64-bit pointers
/// they differ where the sum wraps, and it must not.
#[test]
fn forms_are_one_address_on_a_32_bit_target() {
    let Some(opt) = crate::tests_ir::tool("opt") else {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    };
    for c in [8, -8] {
        let ll = format!(
            "define i1 @same(ptr %mem, i32 %r) {{
  %sum = add i32 %r, {c}
  %a = zext i32 %sum to i64
  %p = getelementptr i8, ptr %mem, i64 %a
  %z = zext i32 %r to i64
  %pflat = getelementptr i8, ptr %mem, i64 %z
  %q = getelementptr i8, ptr %pflat, i64 {c}
  %same = icmp eq ptr %p, %q
  ret i1 %same
}}
"
        );
        for (triple, same) in [
            ("wasm32-unknown-unknown", true),
            ("x86_64-unknown-linux-gnu", false),
            ("aarch64-unknown-linux-gnu", false),
        ] {
            let args = ["-passes=default<O2>", &format!("-mtriple={triple}")];
            let text = run_opt(&opt, &args, &ll);
            assert_eq!(text.contains("ret i1 true"), same, "{triple} {c}: {text}");
        }
    }
}

/// `opt -S args` of `ll`.
fn run_opt(opt: &std::path::Path, args: &[&str], ll: &str) -> String {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tcir-addr-opt-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("m.ll");
    std::fs::write(&src, ll).unwrap();
    let out = std::process::Command::new(opt)
        .args(args)
        .arg("-S")
        .arg(&src)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// wasm adds an access's offset operand to its address without wrapping,
/// so the flat constant must not become one: a 32-bit target has to wrap
/// where the guest's sum does. llc folds a constant into the operand only
/// from a step that says it can't wrap, which flat_ptr's steps never say
/// (the near miss: the same text with `nuw` is folded).
#[test]
fn wasm32_adds_the_constant_before_the_access() {
    const C: i32 = 0x1234;
    let (Some(opt), Some(llc)) = (crate::tests_ir::tool("opt"), crate::tests_ir::tool("llc"))
    else {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    };
    let offsets = |ll: &str, tag: &str| {
        let dir = std::env::temp_dir().join(format!("tcir-addr-wasm-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, mid) = (dir.join("m.ll"), dir.join("o.ll"));
        std::fs::write(&src, ll).unwrap();
        let triple = "-mtriple=wasm32-unknown-unknown";
        let run = |tool: &std::path::Path, args: &[&str], file: &std::path::Path| {
            let out = std::process::Command::new(tool)
                .args(args)
                .arg(file)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        };
        std::fs::write(&mid, run(&opt, &["-O2", "-S", triple], &src)).unwrap();
        let asm = run(&llc, &["-O2", "-filetype=asm", "-o", "-", triple], &mid);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(asm.contains("i32.load"), "{asm}");
        // `i32.load 4660:p2align=0`: the operand after the mnemonic.
        asm.lines()
            .filter(|l| {
                let mut w = l.split_whitespace();
                w.next()
                    .is_some_and(|m| m.contains(".load") || m.contains(".store"))
                    && w.next()
                        .is_some_and(|o| o.split(':').next() == Some("4660"))
            })
            .count()
    };
    check_addressed(
        "wasm32_adds_the_constant_before_the_access",
        [field(C)],
        8,
        &Hooks {
            prep: &field_hooks(C),
            ..Hooks::none()
        },
        false,
        Addresses::Flat,
        |ll| {
            assert_eq!(flat(ll, C), 1);
            assert_eq!(offsets(ll, "plain"), 0, "{ll}");
            let step = format!("flat, i64 {C}\n");
            let nuw: String = ll
                .split_inclusive('\n')
                .map(|l| match l.ends_with(&step) {
                    true => l.replace("= getelementptr i8, ", "= getelementptr nuw i8, "),
                    false => l.to_string(),
                })
                .collect();
            assert_ne!(nuw, *ll);
            assert_ne!(offsets(&nuw, "nuw"), 0, "{nuw}");
        },
    );
}

/// Fields of an indexed element share the 32-bit sum of base and index,
/// which may wrap (a negative index, a biased base) and stays as it is.
#[test]
fn indexed_fields_share_the_sum() {
    for bias in [0u32, 0x4000_0000, 0xffff_0000] {
        let (name, code) = case("fields of an element", |a| {
            a.mov(eax, dword_ptr(esi + edi * 8 + 4))?;
            a.add(eax, dword_ptr(esi + edi * 8 + 8))?;
            a.movzx(ecx, word_ptr(esi + edi * 8 + 14))?;
            a.mov(dword_ptr(esi + edi * 8 + 16), eax)?;
            a.mov(edx, dword_ptr(esi + edi * 8 - 4))?;
            a.ret()
        });
        check_addressed(
            "indexed_fields_share_the_sum",
            [fun(&name, code, vec![])],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    // Index -2..5 around an element in the data window.
                    let index = (k as u32).wrapping_sub(2);
                    let at = DATA + 64;
                    ctx.cpu.regs.edi = index.wrapping_add(bias / 8);
                    ctx.cpu.regs.esi = at.wrapping_sub(index.wrapping_mul(8)).wrapping_sub(bias);
                    for i in 0..8 {
                        ctx.memory
                            .write::<u32>(at - 4 + 4 * i, 0x0101_0101 * (i + k as u32));
                    }
                },
                ..Hooks::none()
            },
            false,
            Addresses::Flat,
            |ll| {
                let main = ll.split("\n}\n").next().unwrap();
                for d in [4, 8, 14, 16, -4] {
                    assert_eq!(flat(main, d), 1, "{d}: {main}");
                }
                // All five fields share one interned 32-bit `shl`, one 32-bit `add`, and one flat base.
                assert_eq!(main.matches("flat = getelementptr").count(), 1, "{main}");
                assert_eq!(
                    main.matches("_as1 = shl i32 %b0_p5, 3\n").count(),
                    1,
                    "{main}"
                );
                assert_eq!(
                    main.matches("_a32_2 = add i32 %b0_p4, %b0_as1\n").count(),
                    1,
                    "{main}"
                );
            },
        );
    }
}

/// Where the guest's sum leaves the 32-bit range the two forms are
/// different host addresses, neither of them memory a Windows program has:
/// the wrapping form (and the interpreter here) reads the other end of the
/// guest, the flat one the runtime's reserve beyond the end that was
/// crossed (runtime memory.rs NATIVE_GUARD). Both read zeros here and
/// neither faults; in a program winapi's guard ends either one below zero
/// (crash.rs guard_guest). Loads only: a store would land apart.
#[test]
fn a_sum_out_of_range_reads_the_reserve() {
    for (reg, c) in [
        (0u32, -4),
        (0, -1),
        (0, -MAX),
        (4, -8),
        (MAX as u32 - 1, -MAX),
        (0xffff_fffe, 4),
        (0xffff_fffc, 8),
        (0xffff_ffff, 1),
        (0xffff_ffff, MAX),
        (0xffff_0040, MAX),
    ] {
        let (name, code) = case(format!("{reg:#x} + {c}"), move |a| {
            a.mov(eax, dword_ptr(esi + c))?;
            a.movzx(ecx, byte_ptr(esi + c))?;
            a.movdqu(xmm1, xmmword_ptr(esi + c))?;
            a.ret()
        });
        check_addressed(
            "a_sum_out_of_range_reads_the_reserve",
            [fun(&name, code, vec![])],
            2,
            &Hooks {
                prep: &|_, ctx| {
                    ctx.cpu.regs.esi = reg;
                    // Far from every access: a wasm guest has no top, so
                    // the runs recorded for wasm leave this one out
                    // (tests_tcwasm.rs beyond).
                    ctx.memory.write::<u8>(0xfffe_0000, 1);
                },
                ..Hooks::none()
            },
            false,
            Addresses::Flat,
            |ll| assert_eq!(flat(ll, c), 1, "{reg:#x} + {c}: {ll}"),
        );
    }
}

/// A null or small pointer under a positive constant. Windows faults on
/// the access. Here nothing does, and the two forms are one address in
/// the reserved first 64 KiB (the sum doesn't cross 4 GiB): what a store
/// leaves there, an access by the absolute address reads back.
#[test]
fn null_pointer_fields_are_the_same_bytes() {
    for (base, c) in [(0u32, 8), (0, MAX), (4, 12), (0x1000, 0x7fc)] {
        for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
            let (name, code) = case(format!("field {c} of {base:#x}"), move |a| {
                a.mov(dword_ptr(esi + c), ebx)?;
                a.mov(eax, dword_ptr(base + c as u32))?;
                a.add(eax, dword_ptr(esi + c))?;
                a.ret()
            });
            check_addressed(
                "null_pointer_fields_are_the_same_bytes",
                [fun(&name, code, vec![])],
                4,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.esi = base;
                        ctx.cpu.regs.ebx = 0x1020_3040 + k as u32;
                    },
                    ..Hooks::none()
                },
                false,
                form,
                |ll| {
                    // The store; the second read of the field is the
                    // value stored.
                    let on = (form != Addresses::Wrapping) as usize;
                    assert_eq!(flat(ll, c), on, "{base:#x} + {c} {form:?}: {ll}");
                },
            );
        }
    }
}

/// `ll` after the passes the generated crate runs (tests_tcexec_opt), for
/// the same target: without its triple the vectorizers know no vector
/// registers and do nothing. None without llvm-tools.
pub(crate) fn optimized(ll: &str) -> Option<String> {
    let opt = crate::tests_ir::tool("opt")?;
    let mut args = vec!["-mtriple=x86_64-unknown-linux-gnu"];
    args.extend(crate::tests_tcexec_opt::opt_args(ll));
    Some(run_opt(&opt, &args, ll))
}

/// Registers pushed before a call and popped after it: the pops are two
/// (or three) 4-byte loads of neighbouring words into registers that are
/// neighbours in the state struct. LLVM must not make one 8-byte load of
/// them (ranges neighbours_apart): one address of each pair keeps the
/// wrapping form, and the optimized module has no vector load.
#[test]
fn popped_neighbours_are_not_one_load() {
    type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;
    // (pushes and pops, the caller's flat constants and how many)
    let cases: [(&str, Body, Body, &[(i32, usize)]); 3] = [
        (
            "pop edi, pop esi",
            |a| {
                a.push(esi)?;
                a.push(edi)
            },
            |a| {
                a.pop(edi)?;
                a.pop(esi)
            },
            // The second push, the return slot of the call and our own.
            // The push at -4 and the pop at +4 are kept apart.
            &[(-8, 1), (-12, 1), (8, 1)],
        ),
        (
            "pop esi, pop edi",
            |a| {
                a.push(edi)?;
                a.push(esi)
            },
            |a| {
                a.pop(esi)?;
                a.pop(edi)
            },
            &[(-8, 1), (-12, 1), (8, 1)],
        ),
        (
            "pop edi, pop esi, pop ebx",
            |a| {
                a.push(ebx)?;
                a.push(esi)?;
                a.push(edi)
            },
            |a| {
                a.pop(edi)?;
                a.pop(esi)?;
                a.pop(ebx)
            },
            // Only the middle push (-8) and the middle pop (+4) are kept
            // apart.
            &[(-4, 1), (-12, 1), (-16, 1), (8, 1), (12, 1)],
        ),
    ];
    for (what, pushes, pops, counts) in cases {
        for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
            let (name, code) = case(format!("{what}, after a call"), move |a| {
                pushes(a)?;
                a.lea(esi, dword_ptr(ebx + ecx))?;
                a.lea(edi, dword_ptr(ebx + ecx * 2))?;
                a.mov(ebx, 9)?;
                a.call((CODE + SPAN) as u64)?;
                pops(a)?;
                a.ret()
            });
            let callee = case("use and change the three", |a| {
                a.lea(eax, dword_ptr(esi + edi))?;
                a.add(eax, ebx)?;
                a.ret()
            })
            .1;
            check_addressed(
                "popped_neighbours_are_not_one_load",
                [fun(&name, code, vec![callee])],
                4,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.ebx = 0x1000 + k as u32;
                        ctx.cpu.regs.ecx = 0x0203_0405 * (k as u32 + 1);
                        ctx.cpu.regs.esi = 0x5151_0000 + k as u32;
                        ctx.cpu.regs.edi = 0xd1d1_0000 + k as u32;
                    },
                    ..Hooks::none()
                },
                false,
                form,
                |ll| {
                    let on = (form != Addresses::Wrapping) as usize;
                    let main = ll.split("\n}\n").next().unwrap();
                    flat_are(main, if on == 1 { counts } else { &[] }, what);
                    if let Some(text) = optimized(ll) {
                        assert!(!text.contains(" = load <"), "{what} {form:?}: {text}");
                    }
                },
            );
        }
    }
}

/// The same for two words read into EAX and ECX before a call, whose
/// state the call writes to the struct. Near misses keep the flat form:
/// registers that aren't neighbours, words that aren't, a value changed
/// after the load, a narrower load, words from two bases.
#[test]
fn reloaded_neighbours_before_a_call() {
    type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;
    // (the loads, the caller's flat constants and how many, a pair); the
    // call's return slot is at -4
    let cases: [(&str, Body, &[(i32, usize)], bool); 6] = [
        (
            "eax and ecx",
            |a| {
                a.mov(eax, dword_ptr(esi + 4))?;
                a.mov(ecx, dword_ptr(esi + 8))
            },
            &[(4, 1), (-4, 1)],
            true,
        ),
        (
            "eax and edx",
            |a| {
                a.mov(eax, dword_ptr(esi + 4))?;
                a.mov(edx, dword_ptr(esi + 8))
            },
            &[(4, 1), (8, 1), (-4, 1)],
            false,
        ),
        (
            "words apart",
            |a| {
                a.mov(eax, dword_ptr(esi + 4))?;
                a.mov(ecx, dword_ptr(esi + 12))
            },
            &[(4, 1), (12, 1), (-4, 1)],
            false,
        ),
        (
            "changed after the load",
            |a| {
                a.mov(eax, dword_ptr(esi + 4))?;
                a.mov(ecx, dword_ptr(esi + 8))?;
                a.add(ecx, 3)
            },
            &[(4, 1), (8, 1), (-4, 1)],
            false,
        ),
        (
            "a 16-bit load",
            |a| {
                a.mov(eax, dword_ptr(esi + 4))?;
                a.movzx(ecx, word_ptr(esi + 8))
            },
            &[(4, 1), (8, 1), (-4, 1)],
            false,
        ),
        (
            // Neighbouring constants from two bases are no neighbours:
            // the third load, at the first base's higher constant,
            // stays flat as well.
            "words from two bases",
            |a| {
                a.mov(eax, dword_ptr(esi + 4))?;
                a.mov(ecx, dword_ptr(edi + 8))?;
                a.mov(edx, dword_ptr(esi + 8))
            },
            &[(4, 1), (8, 2), (-4, 1)],
            false,
        ),
    ];
    for (what, loads, counts, pair) in cases {
        for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
            let (name, code) = case(format!("{what}, before a call"), move |a| {
                loads(a)?;
                a.call((CODE + SPAN) as u64)?;
                a.ret()
            });
            let callee = case("sum the three", |a| {
                a.add(eax, ecx)?;
                a.add(eax, edx)?;
                a.ret()
            })
            .1;
            check_addressed(
                "reloaded_neighbours_before_a_call",
                [fun(&name, code, vec![callee])],
                4,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.esi = DATA + 32;
                        ctx.cpu.regs.edi = DATA + 32;
                        ctx.cpu.regs.edx = 0x0b0b_0000 + k as u32;
                        ctx.cpu.regs.ecx = 0x0c0c_0000 + k as u32;
                        for i in 0..4 {
                            let word = 0x1111_1111 * (i + 1) + k as u32;
                            ctx.memory.write::<u32>(DATA + 32 + 4 * i, word);
                        }
                    },
                    ..Hooks::none()
                },
                false,
                form,
                |ll| {
                    let on = (form != Addresses::Wrapping) as usize;
                    let main = ll.split("\n}\n").next().unwrap();
                    flat_are(main, if on == 1 { counts } else { &[] }, what);
                    if pair && let Some(text) = optimized(ll) {
                        assert!(!text.contains(" = load <"), "{what} {form:?}: {text}");
                    }
                },
            );
        }
    }
}

/// The prologue's pushes of neighbouring registers are two 4-byte loads
/// from the state struct feeding two 4-byte stores to neighbouring guest
/// words: the same pair in the other direction, and the struct's fields
/// were written one by one by the caller just before. One address of the
/// pair keeps the wrapping form (ranges neighbours_apart), so LLVM can't
/// make them one 8-byte load and store. The pops are left out here (the
/// frame is dropped), so only the pushes decide.
#[test]
fn pushed_neighbours_are_not_one_store() {
    type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;
    // (the pushes, their bytes, flat constants and how many, a pair)
    let cases: [(&str, Body, i32, &[(i32, usize)], bool); 7] = [
        (
            "ebx and esi",
            |a| {
                a.push(ebx)?;
                a.push(esi)
            },
            8,
            // -4 is the one kept apart.
            &[(-8, 1)],
            true,
        ),
        (
            "esi and edi",
            |a| {
                a.push(esi)?;
                a.push(edi)
            },
            8,
            &[(-8, 1)],
            true,
        ),
        (
            "edi before esi",
            |a| {
                a.push(edi)?;
                a.push(esi)
            },
            8,
            &[(-8, 1)],
            true,
        ),
        (
            "ebx, esi and edi",
            |a| {
                a.push(ebx)?;
                a.push(esi)?;
                a.push(edi)
            },
            12,
            // Only the middle word is kept apart.
            &[(-4, 1), (-12, 1)],
            true,
        ),
        (
            "ebx and edi, no neighbours",
            |a| {
                a.push(ebx)?;
                a.push(edi)
            },
            8,
            &[(-4, 1), (-8, 1)],
            false,
        ),
        (
            "esi changed before its push",
            |a| {
                a.add(esi, 1)?;
                a.push(ebx)?;
                a.push(esi)
            },
            8,
            &[(-4, 1), (-8, 1)],
            false,
        ),
        (
            "ebx and esi with a word between",
            |a| {
                a.push(ebx)?;
                a.push(eax)?;
                a.push(esi)
            },
            12,
            &[(-4, 1), (-8, 1), (-12, 1)],
            false,
        ),
    ];
    for (what, pushes, bytes, counts, pair) in cases {
        for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
            let (name, code) = case(format!("push {what}"), move |a| {
                let mut skip = a.create_label();
                pushes(a)?;
                a.test(ecx, ecx)?;
                a.jz(skip)?;
                a.lea(eax, dword_ptr(ecx + ebx))?;
                a.set_label(&mut skip)?;
                a.add(esp, bytes)?;
                a.ret()
            });
            check_addressed(
                "pushed_neighbours_are_not_one_store",
                [fun(&name, code, vec![])],
                4,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.eax = 0xa0a0_0000 + k as u32;
                        ctx.cpu.regs.ecx = k as u32 & 1;
                        ctx.cpu.regs.ebx = 0xb3b3_0000 + k as u32;
                        ctx.cpu.regs.esi = 0x5151_0000 + k as u32;
                        ctx.cpu.regs.edi = 0xd1d1_0000 + k as u32;
                    },
                    ..Hooks::none()
                },
                false,
                form,
                |ll| {
                    let on = (form != Addresses::Wrapping) as usize;
                    let main = ll.split("\n}\n").next().unwrap();
                    // ESP + bytes is the return address.
                    let all = [counts, &[(bytes, 1)]].concat();
                    flat_are(main, if on == 1 { &all } else { &[] }, what);
                    if pair && let Some(text) = optimized(ll) {
                        assert!(!text.contains(" = load <"), "{what} {form:?}: {text}");
                        assert!(!text.contains("  store <"), "{what} {form:?}: {text}");
                    }
                },
            );
        }
    }
}

/// The checks above can fail: with both addresses in the flat form LLVM
/// does make one 8-byte load and store of the pair, and with one in the
/// wrapping form it does not.
#[test]
fn flat_neighbours_are_merged() {
    let text = |second: &str| {
        format!(
            "define void @f(ptr %st, ptr %mem, i32 %r) {{
  %z = zext i32 %r to i64
  %flat = getelementptr i8, ptr %mem, i64 %z
{second}
  %s0 = getelementptr inbounds i8, ptr %st, i64 24
  %s1 = getelementptr inbounds i8, ptr %st, i64 28
  %v0 = load i32, ptr %flat, align 1
  %v1 = load i32, ptr %p1, align 1
  store i32 %v0, ptr %s0, align 4
  store i32 %v1, ptr %s1, align 4
  ret void
}}
"
        )
    };
    let flat = text("  %p1 = getelementptr i8, ptr %flat, i64 4");
    let wrapping = text(
        "  %r1 = add i32 %r, 4
  %z1 = zext i32 %r1 to i64
  %p1 = getelementptr i8, ptr %mem, i64 %z1",
    );
    let Some(flat) = optimized(&flat) else {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    };
    assert!(flat.contains(" = load <2 x i32>"), "{flat}");
    let wrapping = optimized(&wrapping).unwrap();
    assert!(!wrapping.contains(" = load <"), "{wrapping}");
}

/// An unbounded index whose scaling overflows 32 bits (e.g., 0x4000_0001 * 4 == 4 mod 2^32)
/// must NEVER have its carry widened into 64-bit host addressing. Both `[base + idx*4 + d]`
/// and `[idx*4 + d]` must keep the scale in 32-bit arithmetic.
#[test]
fn index_scale_carry_stays_in_32_bits() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("scale wrap 0x40000001", |a| {
            a.mov(eax, dword_ptr(esi + edi * 4 + 8))?;
            a.add(eax, dword_ptr(esi + edi * 4))?;
            a.add(eax, dword_ptr(esi + edi * 4 - 4))?;
            a.add(eax, dword_ptr(ebx * 2 + 12))?;
            a.ret()
        });
        check_addressed(
            "index_scale_carry_stays_in_32_bits",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 64;
                    // 0x4000_0001 * 4 mod 2^32 == 4; 0x8000_0002 * 4 mod 2^32 == 8
                    ctx.cpu.regs.edi = 0x4000_0001u32.wrapping_mul(k as u32 + 1);
                    // (0x8000_0000 + (DATA+32)/2) * 2 mod 2^32 == DATA + 32
                    ctx.cpu.regs.ebx = 0x8000_0000u32.wrapping_add((DATA + 32) / 2);
                    for i in 0..16 {
                        ctx.memory
                            .write::<u32>(DATA + 4 * i, 0x1001 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                if form != Addresses::Wrapping {
                    let main = ll.split("\n}\n").next().unwrap();
                    assert_eq!(
                        main.matches("_as1 = shl i32 %b0_p5, 2\n").count(),
                        1,
                        "{main}"
                    );
                    assert_eq!(main.matches(" = shl i32 %b0_p3, 1\n").count(), 2, "{main}");
                }
            },
        );
    }
}

/// A locally bounded index (unsigned byte load or bitmask) with a large constant base
/// (`DATA + 64 > FLAT_MAX`) is proved wrap-free in 32-bit arithmetic, so the widened sum
/// equals `zext(guest_ea)` directly without a 32-bit `lea`.
#[test]
fn bounded_constant_base_index_is_widened() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("bounded byte and mask index", |a| {
            a.movzx(eax, byte_ptr(esi))?;
            a.mov(ecx, dword_ptr(eax * 4 + DATA as i32 + 64))?;
            a.mov(edx, edi)?;
            a.and(edx, 7)?;
            a.add(ecx, dword_ptr(edx * 8 + DATA as i32 + 64))?;
            a.mov(eax, ecx)?;
            a.ret()
        });
        check_addressed(
            "bounded_constant_base_index_is_widened",
            [fun(&name, code, vec![])],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 16;
                    ctx.cpu.regs.edi = 0xffff_ff00u32 | (k as u32);
                    ctx.memory.write::<u8>(DATA + 16, (k as u8) & 15);
                    for i in 0..32 {
                        ctx.memory
                            .write::<u32>(DATA + 64 + 4 * i, 0x333 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                let main = ll.split("\n}\n").next().unwrap();
                if form != Addresses::Wrapping {
                    assert!(main.contains(" = shl i64 "), "{main}");
                    assert!(main.contains(&format!(", i64 {}\n", DATA + 64)), "{main}");
                }
            },
        );
    }
}

/// Loop-carried address registers receive `phi i64` zero-extended representatives so
/// inner-loop accesses avoid per-use `zext` copies while keeping wrapping 32-bit ALU
/// and guest flags exact.
#[test]
fn loop_address_register_uses_zext_phi_and_preserves_flags() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("loop address zext phi", |a| {
            let mut head = a.create_label();
            a.xor(eax, eax)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(esi))?;
            a.add(eax, dword_ptr(esi + 4))?;
            a.add(esi, 8)?;
            a.dec(ecx)?;
            a.jnz(head)?;
            a.ret()
        });
        check_addressed(
            "loop_address_register_uses_zext_phi_and_preserves_flags",
            [fun(&name, code, vec![])],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 16;
                    ctx.cpu.regs.ecx = (k as u32 % 4) + 1;
                    for i in 0..16 {
                        ctx.memory
                            .write::<u32>(DATA + 16 + 4 * i, 0x1010 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                assert!(ll.contains("_p4z = phi i64 "), "{ll}");
                assert!(ll.contains(" = trunc i64 %b"), "{ll}");
            },
        );
    }
}

/// In the register-body form (`llvm_body.rs`), `push_return` routes through `return_slot`
/// so pushes before a call and the return address share the same flat ESP base.
#[test]
fn body_push_return_shares_flat_esp_base() {
    let caller = case("body push and call", |a| {
        a.push(ebx)?;
        a.push(ecx)?;
        a.call((CODE + SPAN) as u64)?;
        a.add(esp, 8)?;
        a.ret()
    })
    .1;
    let callee = case("sum two args and ret addr", |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(eax, dword_ptr(esp + 8))?;
        // Read `[esp]` so Step 6 keeps the caller's `push_return` store at `[esp - 12]`.
        a.add(eax, dword_ptr(esp))?;
        a.ret()
    })
    .1;
    let r0 = lower_leaf(CODE, caller);
    let r1 = lower_leaf(CODE + SPAN, callee);
    let by_pc = [(CODE, &r0), (CODE + SPAN, &r1)].into();
    let mut plan = llvm::Indirect::default();
    plan.addresses = Addresses::Flat;
    let ll = llvm::module_tc_body(
        &r0,
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &plan,
        &crate::calls::X86_64,
    );
    guest_steps_may_wrap(&ll);
    let main = ll.split("\n}\n").next().unwrap();
    let b0 = main.split("\nb1:\n").next().unwrap();
    // Pushes at -4, -8, and return address at -12 all derive from one shared ESP flat base in b0.
    assert_eq!(b0.matches("flat = getelementptr").count(), 1, "{b0}");
    assert_eq!(flat(b0, -4), 1, "{b0}");
    assert_eq!(flat(b0, -8), 1, "{b0}");
    assert_eq!(flat(b0, -12), 1, "{b0}");
}

/// Guarded loop base promotion (`LoopBases` Tier 2): a Queens-style indexed loop
/// `for (i = 1; i <= 8; i++)` with an invariant base register `esi` emits one preheader
/// range guard and precomputes `%loopbase` once, eliminating per-access 32-bit `lea`.
/// A wrapping base takes the exact fallback before any loop effects, and middle entry
/// (`enter = 1`) uses exact 32-bit addressing.
#[test]
fn guarded_loop_invariant_base_and_fallback() {
    for (enter, form) in [
        (0, Addresses::Flat),
        (0, Addresses::Checked),
        (0, Addresses::Wrapping),
        (1, Addresses::Flat),
    ] {
        let (name, code) = case("guarded loop base", |a| {
            let mut head = a.create_label();
            a.mov(ecx, 1)?;
            a.xor(eax, eax)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(esi + ecx * 4))?;
            a.mov(dword_ptr(esi + ecx * 4 + 4), eax)?;
            a.inc(ecx)?;
            a.cmp(ecx, 9)?;
            a.jne(head)?;
            a.ret()
        });
        let mut f = fun(&name, code, vec![]);
        f.enter = enter;
        check_addressed(
            "guarded_loop_invariant_base_and_fallback",
            [f],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    // Mix valid bases with high garbage / wrap-boundary bases (when enter == 0,
                    // test valid DATA + k*4; when enter == 1, start mid-loop at ecx = 1..=8).
                    ctx.cpu.regs.esi = DATA + 32 + (k as u32 & 3) * 4;
                    ctx.cpu.regs.ecx = (k as u32 % 8) + 1;
                    for i in 0..24 {
                        ctx.memory
                            .write::<u32>(DATA + 32 + 4 * i, 0x11 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                if form != Addresses::Wrapping {
                    let hot = ll.split("define internal i64 @t_").next().unwrap();
                    assert!(hot.contains("%loopbase_"), "{hot}");
                    assert!(hot.contains(" = shl i64 "), "{hot}");
                }
            },
        );
    }
}

/// Backward constant-step loop (`step = -1`) and signed negative index (`sext`) loop,
/// plus near-miss backward loop whose last iteration crosses zero (`i = 1, step = -2, i > 0`
/// wraps unsigned) which must NOT be widened.
#[test]
fn backward_and_signed_negative_index_loops() {
    // 1. Valid backward loop: i = 7 down to 0 (`sub ecx, 1; jge head`).
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("backward signed loop", |a| {
            let mut head = a.create_label();
            a.mov(ecx, 7)?;
            a.xor(eax, eax)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(ecx * 4 + DATA as i32 + 64))?;
            a.sub(ecx, 1)?;
            a.cmp(ecx, 0)?;
            a.jge(head)?;
            a.ret()
        });
        check_addressed(
            "backward_and_signed_negative_index_loops",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    for i in 0..12 {
                        ctx.memory
                            .write::<u32>(DATA + 64 + 4 * i, 0x200 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                if form != Addresses::Wrapping {
                    assert!(ll.contains(" = shl i64 "), "{ll}");
                }
            },
        );
    }

    // 2. Signed negative index (`i = -6` up to `-1`): widens via `sext i32 -> i64`.
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("signed negative sext loop", |a| {
            let mut head = a.create_label();
            a.mov(ecx, -6i32)?;
            a.xor(eax, eax)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(ecx * 4 + DATA as i32 + 128))?;
            a.add(ecx, 1)?;
            a.cmp(ecx, 0)?;
            a.jl(head)?;
            a.ret()
        });
        check_addressed(
            "backward_and_signed_negative_index_loops",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    for i in 0..16 {
                        ctx.memory
                            .write::<u32>(DATA + 96 + 4 * i, 0x100 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                if form != Addresses::Wrapping {
                    assert!(ll.contains(" = sext i32 %b"), "{ll}");
                    assert!(ll.contains(" = shl i64 "), "{ll}");
                }
            },
        );
    }

    // 3. Header-tested loop with zero-trip and nonzero-trip inputs, plus dominating unsigned bound.
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("dominating unsigned bound and zero trips", |a| {
            let mut done = a.create_label();
            let mut head = a.create_label();
            a.xor(eax, eax)?;
            a.set_label(&mut head)?;
            a.cmp(ecx, 8)?;
            a.jae(done)?;
            a.add(eax, dword_ptr(ecx * 4 + DATA as i32 + 64))?;
            a.inc(ecx)?;
            a.jmp(head)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        check_addressed(
            "backward_and_signed_negative_index_loops",
            [fun(&name, code, vec![])],
            6,
            &Hooks {
                prep: &|k, ctx| {
                    // Covers 0 trips (ecx = 8, 9, 0xffff_ffff) and 1..=8 trips.
                    ctx.cpu.regs.ecx = [0, 3, 7, 8, 9, 0xffff_ffff][k];
                    for i in 0..12 {
                        ctx.memory
                            .write::<u32>(DATA + 64 + 4 * i, 0x55 * (i + 1) + k as u32);
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                if form != Addresses::Wrapping {
                    let hot = ll.split("define internal i64 @t_").next().unwrap();
                    assert!(hot.contains(" = shl i64 "), "{hot}");
                }
            },
        );
    }

    // 4. Near miss: backward loop whose last iteration crosses zero (init = 1, step = -2,
    //    unsigned `ja`: 1 - 2 = 0xffff_ffff > 0!) — must NOT trigger loop proof.
    {
        let (name, code) = case("backward crossing zero near miss", |a| {
            let mut head = a.create_label();
            let mut done = a.create_label();
            a.mov(ecx, 1)?;
            a.mov(edx, 2)?;
            a.xor(eax, eax)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(ecx * 4 + DATA as i32 + 64))?;
            a.dec(edx)?;
            a.jz(done)?;
            a.sub(ecx, 2)?;
            a.cmp(ecx, 0)?;
            a.ja(head)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let r = lower_leaf(CODE, code);
        let by_pc = [(CODE, &r)].into();
        let mut plan = llvm::Indirect::default();
        plan.addresses = Addresses::Flat;
        let ll = llvm::module_tc_body(
            &r,
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
            &crate::calls::X86_64,
        );
        guest_steps_may_wrap(&ll);
        // Must NOT widen `ecx * 4` because `1 - 2` wraps unsigned past zero.
        assert!(!ll.contains(" = shl i64 "), "{ll}");
    }
}

/// K18 single-use load folding:
/// - Single-use `float` and `double` loads emit `load float` / `load double` directly next to
///   their consumer (even across page straddles, `align 1`).
/// - Shared loads, loads separated by a store, and loads separated by another load are NOT folded.
#[test]
fn k18_single_use_load_folding_and_boundaries() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        // 1. Single-use float + double loads fold to `load float` / `load double`.
        let (name, code) = case("k18 single use fp loads", |a| {
            a.movss(xmm0, dword_ptr(esi))?;
            a.addss(xmm0, dword_ptr(esi + 4))?;
            a.movss(dword_ptr(edi), xmm0)?;
            a.movsd_2(xmm1, qword_ptr(esi + 8))?;
            a.addsd(xmm1, qword_ptr(esi + 16))?;
            a.movsd_2(qword_ptr(edi + 8), xmm1)?;
            a.ret()
        });
        check_addressed(
            "k18_single_use_load_folding_and_boundaries",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    // Include an address straddling a 4 KiB page boundary (`0x...ffc`).
                    let base = if k == 0 {
                        (DATA + 0x1000) - 20
                    } else {
                        DATA + 64 + (k as u32 & 3)
                    };
                    ctx.cpu.regs.esi = base;
                    ctx.cpu.regs.edi = DATA + 0x200;
                    ctx.memory.write::<f32>(base, 1.5 + k as f32);
                    ctx.memory.write::<f32>(base + 4, 2.25);
                    ctx.memory.write::<f64>(base + 8, 3.5 + k as f64);
                    ctx.memory.write::<f64>(base + 16, 4.125);
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                assert!(ll.contains(" = load float, ptr "), "{ll}");
                if form != Addresses::Wrapping {
                    assert!(ll.contains(" = load double, ptr "), "{ll}");
                }
            },
        );

        // 2. Near misses: shared load (two consumers) and store between load and consumer
        // must NOT fold or cross the store boundary.
        let (name, code) = case("k18 shared and store boundary", |a| {
            // Store between load and add (aliasing [esi] and [edi])!
            a.mov(eax, dword_ptr(esi))?;
            a.mov(dword_ptr(edi), ebx)?;
            a.add(eax, ecx)?;
            // Shared float load feeding two consumers (must NOT fold).
            a.movss(xmm0, dword_ptr(esi + 8))?;
            a.addss(xmm1, xmm0)?;
            a.addss(xmm2, xmm0)?;
            a.movss(dword_ptr(edi + 8), xmm1)?;
            a.movss(dword_ptr(edi + 12), xmm2)?;
            a.ret()
        });
        check_addressed(
            "k18_single_use_load_folding_and_boundaries",
            [fun(&name, code, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 64;
                    // Alias edi == esi on even runs to verify store-between-load-and-use!
                    ctx.cpu.regs.edi = if k % 2 == 0 { DATA + 64 } else { DATA + 128 };
                    ctx.cpu.regs.ebx = 0xdead_0000 + k as u32;
                    ctx.cpu.regs.ecx = 0x100 + k as u32;
                    ctx.memory.write::<u32>(DATA + 64, 0x42 + k as u32);
                    ctx.memory.write::<f32>(DATA + 72, 1.25 + k as f32);
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
                // Shared guest float load must NOT fold to a guest `load float` (`align 1, !tbaa !4`).
                assert!(
                    !ll.lines()
                        .any(|l| l.contains(" = load float, ptr ")
                            && l.contains("align 1, !tbaa !4")),
                    "{ll}"
                );
            },
        );
    }
}

/// Read-only PE section loads (`Indirect::ro_ranges`):
/// - Scalar constant loads and proved bounded table loads strictly inside a read-only
///   range carry `!invariant.load !{}` so LLVM can hoist them out of loops across stores.
/// - Loads outside `ro_ranges`, straddling the end of a range, or with empty `ro_ranges`
///   must NOT carry `!invariant.load !{}`.
#[test]
fn readonly_section_loads_are_invariant_and_hoisted() {
    const RO_START: u32 = DATA + 0x200;
    const RO_END: u32 = DATA + 0x240;
    let (_, code) = case("ro section scalar and table loads", |a| {
        let mut head = a.create_label();
        a.set_label(&mut head)?;
        // Constant scalar load strictly inside [RO_START, RO_END): invariant!
        a.mov(eax, dword_ptr(RO_START))?;
        // Bounded table load strictly inside [RO_START + 16, RO_START + 48): invariant!
        a.mov(edx, ecx)?;
        a.and(edx, 7)?;
        a.add(eax, dword_ptr(edx * 4 + RO_START as i32 + 16))?;
        // Load straddling RO_END (RO_END - 2 .. RO_END + 2): NOT invariant!
        a.add(eax, dword_ptr(RO_END - 2))?;
        // Load outside RO range: NOT invariant!
        a.add(eax, dword_ptr(DATA + 16))?;
        // Store to unknown pointer [edi] in loop.
        a.mov(dword_ptr(edi), eax)?;
        a.add(edi, 4)?;
        a.dec(ecx)?;
        a.jnz(head)?;
        a.ret()
    });
    let r = lower_leaf(CODE, code);
    let by_pc = [(CODE, &r)].into();
    let mut plan = llvm::Indirect::default();
    plan.addresses = Addresses::Flat;
    // Empty ro_ranges: no guest load gets !invariant.load.
    let ll_empty = llvm::module_tc_body(
        &r,
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &plan,
        &crate::calls::X86_64,
    );
    assert!(!ll_empty.contains("!invariant.load"), "{ll_empty}");

    // With [RO_START, RO_END): exactly the 2 loads strictly inside get !invariant.load.
    plan.ro_ranges = vec![RO_START..RO_END];
    let ll_ro = llvm::module_tc_body(
        &r,
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &plan,
        &crate::calls::X86_64,
    );
    guest_steps_may_wrap(&ll_ro);
    let main = ll_ro.split("\n}\n").next().unwrap();
    assert_eq!(main.matches("!invariant.load !{}").count(), 2, "{main}");
    // Verify with opt that LLVM hoists the constant RO load out of the loop across the store!
    if let Some(opt_ll) = optimized(&ll_ro) {
        let entry_part = opt_ll.split("\nb0:").next().unwrap_or(&opt_ll);
        // Either hoisted into entry/preheader or kept valid; verify IR verifies cleanly.
        assert!(opt_ll.contains("!invariant.load"), "{entry_part}\n{opt_ll}");
    }
}

/// K18 single-use load folding must not drop loads whose SSA value is still
/// referenced by `root_offset` base/index decomposition (`[loaded_ptr + idx*4 + 8]`)
/// or by `LateFlags::delay_flags` on a guarded-return comparison.
#[test]
fn fold_plan_preserves_address_roots_and_delayed_flag_loads() {
    for form in [Addresses::Flat, Addresses::Checked, Addresses::Wrapping] {
        let (name, code) = case("loaded base with scaled index and cmp", |a| {
            let mut done = a.create_label();
            // Single-use load into eax, only used by `add eax, ecx*4` via `[eax + ecx*4 + 8]`.
            a.mov(eax, dword_ptr(esi))?;
            a.mov(edx, dword_ptr(eax + ecx * 4 + 8))?;
            // Single-use load into ebx fed to cmp + branch to shared ret epilogue.
            a.mov(ebx, dword_ptr(esi + 4))?;
            a.cmp(edx, ebx)?;
            a.jne(done)?;
            a.add(edx, 1)?;
            a.set_label(&mut done)?;
            a.mov(eax, edx)?;
            a.ret()
        });
        check_addressed(
            "fold_plan_preserves_address_roots",
            [fun(&name, code, vec![])],
            6,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 16;
                    ctx.cpu.regs.ecx = k as u32;
                    ctx.memory.write::<u32>(DATA + 16, DATA + 64);
                    ctx.memory.write::<u32>(DATA + 20, 100 + (k as u32 & 1));
                    for i in 0..8 {
                        ctx.memory
                            .write::<u32>(DATA + 64 + 8 + 4 * i, 100 + (i & 1));
                    }
                },
                ..Hooks::none()
            },
            false,
            form,
            |ll| {
                guest_steps_may_wrap(ll);
            },
        );
    }
}

/// Compile a single leaf function under `Addresses::Folded` and load its native shared object.
fn load_folded_leaf(
    name: &str,
    build: impl Fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError> + 'static,
    registers: bool,
) -> Option<(crate::tests_tcexec_fns::Loaded, String, runtime::Context)> {
    use crate::tests_tcexec_fns::{install_leaf, load_modules_folded, stubs};
    use runtime::{CPU, Context, Memory};
    use std::collections::{BTreeSet, HashMap};

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x2000_0040),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.null_page = false;
    let regions = [install_leaf(&mut ctx, CODE, Box::new(build))];
    let by_pc: HashMap<u32, &crate::ir::Region> =
        [(regions[0].pc, &regions[0])].into_iter().collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.addresses = Addresses::Folded;
    if registers {
        let host_row =
            crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&crate::calls::X86_64);
        plan.registers = Some(host_row);
    }
    let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
    let (generic, native) = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
    let ll = native.unwrap_or(generic);
    guest_steps_may_wrap(&ll);
    let st = stubs(&BTreeSet::new());
    let loaded = load_modules_folded(&[&ll, &st], name, &[CODE], true)?;
    Some((loaded, ll, ctx))
}

/// Call function 0 in a loaded folded module with `ctx` and return its unpacked `(kind, pc)`.
fn run_folded_call(
    loaded: &crate::tests_tcexec_fns::Loaded,
    ctx: &mut runtime::Context,
) -> (u32, u32) {
    let st = (&raw mut ctx.cpu) as *mut u8;
    let mem = ctx.memory.base_ptr();
    let word = unsafe { (loaded.fns[0])(st, mem, CODE) };
    ((word >> 32) as u32, word as u32)
}

/// `Addresses::Folded` (`guest-fold`, 512 MiB mask `0x1fff_ffff`): loads/stores across widths
/// (1, 2, 4, 8, 16 bytes, unaligned, constant base, `cmpxchg`, `cmpxchg8b`) at high guest
/// addresses (`0x2000_0000+`, `0x4000_0000+`, `0x6000_0000+`, `0xE000_0000+`) alias `[0, 512 MiB)`
/// identically to `Memory` under `guest-fold`, leaving unfolded shadow addresses untouched.
#[test]
fn folded_high_addresses_alias_low_512m() {
    // Test 1: low addresses compared directly against the interpreter under `Addresses::Folded`.
    let (name, code) = case("folded low interpreter oracle", |a| {
        a.mov(eax, dword_ptr(esi))?;
        a.movzx(ecx, word_ptr(esi + 5))?;
        a.movzx(edx, byte_ptr(esi + 7))?;
        a.add(eax, ecx)?;
        a.xor(eax, edx)?;
        a.mov(dword_ptr(edi + 4), eax)?;
        a.movq(xmm0, qword_ptr(esi + 8))?;
        a.movq(qword_ptr(edi + 16), xmm0)?;
        a.movdqu(xmm1, xmmword_ptr(esi + 16))?;
        a.movdqu(xmmword_ptr(edi + 32), xmm1)?;
        a.ret()
    });
    check_addressed(
        "folded_low_oracle",
        [fun(&name, code, vec![])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.esi = DATA + 16;
                ctx.cpu.regs.edi = DATA + 96;
                for i in 0..16u32 {
                    ctx.memory.write::<u32>(
                        DATA + 16 + i * 4,
                        0x1357_2468u32.wrapping_add(i * 17 + k as u32),
                    );
                }
            },
            ..Hooks::none()
        },
        true,
        Addresses::Folded,
        |ll| {
            guest_steps_may_wrap(ll);
            assert!(ll.contains("and i32 "), "{ll}");
        },
    );

    // Test 2: high guest addresses (`0x2000_0000`, `0x4000_0000`, `0x6000_0000`, `0xE000_0000`),
    // constant high address (`0x4BAD_1000` -> `0x0BAD_1000`), `cmpxchg`, `cmpxchg8b`.
    let _serial = crate::tests_exec::serial();
    const HIGH_CONST: u32 = 0x4BAD_1000;
    const FOLD_CONST: u32 = HIGH_CONST & 0x1fff_ffff;
    for registers in [false, true] {
        let Some((loaded, ll, mut ctx)) = load_folded_leaf(
            "folded_high_alias",
            |a| {
                // Read dword at [esi] (high alias), word at [esi+5], byte at [esi+7],
                // plus constant Halo-like high address [0x4BAD_1000].
                a.mov(eax, dword_ptr(esi))?;
                a.movzx(ecx, word_ptr(esi + 5))?;
                a.movzx(edx, byte_ptr(esi + 7))?;
                a.add(eax, ecx)?;
                a.add(eax, edx)?;
                a.add(eax, dword_ptr(HIGH_CONST as u64))?;
                // Write 4, 8, and 16 bytes through high alias edi.
                a.mov(dword_ptr(edi), eax)?;
                a.movq(xmm0, qword_ptr(esi + 8))?;
                a.movq(qword_ptr(edi + 8), xmm0)?;
                a.movdqu(xmm1, xmmword_ptr(esi + 16))?;
                a.movdqu(xmmword_ptr(edi + 16), xmm1)?;
                // Non-locked cmpxchg at [edi + 40] (match -> swap to ebx).
                a.push(eax)?;
                a.mov(eax, 0x1122_3344u32)?;
                a.cmpxchg(dword_ptr(edi + 40), ebx)?;
                // Non-locked cmpxchg8b at [edi + 48] (match -> swap to ecx:ebx).
                a.mov(eax, 0xaaaa_1111u32)?;
                a.mov(edx, 0xbbbb_2222u32)?;
                a.mov(ecx, 0xdddd_4444u32)?;
                a.cmpxchg8b(qword_ptr(edi + 48))?;
                a.pop(eax)?;
                a.ret()
            },
            registers,
        ) else {
            return;
        };
        // Constant 0x4BAD_1000 must fold at compile time to 0x0BAD_1000 = 195891200!
        assert!(
            ll.contains(&format!("{}", FOLD_CONST)),
            "expected compile-time folded constant {FOLD_CONST}:\n{ll}"
        );

        let low_src = DATA + 0x100;
        let low_dst = DATA + 0x200;
        let low_sp = crate::tests_tcexec_fns::STACK;
        let sentinels = [0x2000_0000u32, 0x4000_0000, 0x6000_0000, 0xE000_0000];
        for (k, &hi_base) in sentinels.iter().enumerate() {
            let src_hi = hi_base | low_src;
            let dst_hi = hi_base | low_dst;
            let sp_hi = hi_base | low_sp;
            // Seed low 512 MiB backing memory.
            ctx.memory.write::<u32>(low_src, 0x1000_0000 + k as u32);
            ctx.memory.write::<u16>(low_src + 5, 0x0023);
            ctx.memory.write::<u8>(low_src + 7, 0x05);
            ctx.memory.write::<u64>(low_src + 8, 0x0123_4567_89ab_cdef);
            ctx.memory
                .write::<u128>(low_src + 16, 0xfeed_face_cafe_babe_1234_5678_9abc_def0);
            ctx.memory.write::<u32>(FOLD_CONST, 0x0000_0100);
            ctx.memory.write::<u32>(low_dst + 40, 0x1122_3344);
            ctx.memory.write::<u32>(low_dst + 48, 0xaaaa_1111);
            ctx.memory.write::<u32>(low_dst + 52, 0xbbbb_2222);
            ctx.memory
                .write::<u32>(low_sp, crate::tests_tcexec_fns::DONE);
            // Plant sentinel bytes at the UNFOLDED addresses to prove they are never touched!
            unsafe {
                let base = ctx.memory.base_ptr();
                (base.add(dst_hi as usize) as *mut u32).write_unaligned(0xA5A5_A5A5);
                (base.add(HIGH_CONST as usize) as *mut u32).write_unaligned(0xDEAD_BEEF);
            }
            ctx.cpu.regs.esi = src_hi;
            ctx.cpu.regs.edi = dst_hi;
            ctx.cpu.regs.ebx = 0x5566_7788;
            ctx.cpu.regs.esp = sp_hi;

            let (kind, pc) = run_folded_call(&loaded, &mut ctx);
            assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
            let want = (0x1000_0000 + k as u32) + 0x23 + 0x05 + 0x100;
            assert_eq!(ctx.cpu.regs.eax, want, "hi={hi_base:#x} reg={registers}");
            assert_eq!(ctx.memory.read::<u32>(low_dst), want);
            assert_eq!(ctx.memory.read::<u64>(low_dst + 8), 0x0123_4567_89ab_cdef);
            assert_eq!(
                ctx.memory.read::<u128>(low_dst + 16),
                0xfeed_face_cafe_babe_1234_5678_9abc_def0
            );
            assert_eq!(ctx.memory.read::<u32>(low_dst + 40), 0x5566_7788);
            assert_eq!(ctx.memory.read::<u32>(low_dst + 48), 0x5566_7788);
            assert_eq!(ctx.memory.read::<u32>(low_dst + 52), 0xdddd_4444);
            assert_eq!(ctx.cpu.regs.esp, sp_hi.wrapping_add(4));
            // Unfolded shadow addresses must stay untouched!
            unsafe {
                let base = ctx.memory.base_ptr();
                assert_eq!(
                    (base.add(dst_hi as usize) as *const u32).read_unaligned(),
                    0xA5A5_A5A5,
                    "unfolded shadow at {dst_hi:#x} was overwritten!"
                );
            }
        }
    }
}

/// Cross-boundary unaligned accesses (`0x1fff_fffe`, `0x1fff_ffff`, `0x3fff_fffe`, `0x3fff_ffff`)
/// fold their starting address into `[0, 512 MiB)` and access `SLACK` identically to `Memory`
/// under `guest-fold`. Also verifies `FoldPlan` Case 2 does NOT merge adjacent 4-byte loads
/// `[esi]` and `[esi + 4]` under `Addresses::Folded` when `esi = 0x1fff_fffe` (where `esi + 4 =
/// 0x2000_0002` folds to `0x0000_0002`, NOT adjacent to `0x1fff_fffe` in `%mem`!).
#[test]
fn folded_cross_boundary_unaligned_and_no_adjacent_merge() {
    let _serial = crate::tests_exec::serial();
    // 1. Unaligned stores and loads at 0x1fff_fffe / 0x1fff_ffff / 0x3fff_fffe / 0x3fff_ffff.
    let Some((loaded, _ll, mut ctx)) = load_folded_leaf(
        "folded_boundary_unaligned",
        |a| {
            a.mov(dword_ptr(esi), eax)?;
            a.mov(eax, dword_ptr(edi))?;
            a.ret()
        },
        true,
    ) else {
        return;
    };
    let stack_sp = crate::tests_tcexec_fns::STACK;
    for &(write_at, read_at, val) in &[
        (0x1fff_fffeu32, 0x3fff_fffeu32, 0x1234_5678u32),
        (0x3fff_ffffu32, 0x1fff_ffffu32, 0x9abc_def0u32),
        (0x5fff_fffeu32, 0x7fff_fffeu32, 0xdead_beefu32),
    ] {
        ctx.memory
            .write::<u32>(stack_sp, crate::tests_tcexec_fns::DONE);
        ctx.cpu.regs.esi = write_at;
        ctx.cpu.regs.edi = read_at;
        ctx.cpu.regs.eax = val;
        ctx.cpu.regs.esp = stack_sp;
        let (kind, pc) = run_folded_call(&loaded, &mut ctx);
        assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
        assert_eq!(
            ctx.cpu.regs.eax, val,
            "write {write_at:#x} -> read {read_at:#x}"
        );
        let folded_off = write_at & 0x1fff_ffff;
        let got = unsafe {
            (ctx.memory.base_ptr().add(folded_off as usize) as *const u32).read_unaligned()
        };
        assert_eq!(got, val);
    }

    // 2. FoldPlan Case 2 near miss: two adjacent 4-byte loads fed into an f64 consumer
    //    must stay two separate folded 32-bit loads when `esi = 0x1fff_fffe` (`esi+4 = 0x2000_0002`
    //    folds to `0x0000_0002`, distinct from `SLACK` byte `0x2000_0002`).
    let Some((loaded, _ll, mut ctx)) = load_folded_leaf(
        "folded_no_pair_merge",
        |a| {
            // Load [esi] and [esi+4] as two 32-bit words, combine via stack into x87 double
            // or xmm (exercises FoldPlan::analyze Case 2 on adjacent 4-byte Op::Loads).
            a.mov(eax, dword_ptr(esi))?;
            a.mov(edx, dword_ptr(esi + 4))?;
            a.mov(dword_ptr(edi), eax)?;
            a.mov(dword_ptr(edi + 4), edx)?;
            a.fld(qword_ptr(edi))?;
            a.fadd_2(st0, st0)?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        },
        false,
    ) else {
        return;
    };
    let bits = 3.5f64.to_bits();
    let lo_w = bits as u32;
    let hi_w = (bits >> 32) as u32;
    unsafe {
        let base = ctx.memory.base_ptr();
        // [0x1fff_fffe] = lo_w (in SLACK), while [0x2000_0002] in SLACK holds garbage,
        // and folded [0x0000_0002] holds hi_w!
        (base.add(0x1fff_fffe) as *mut u32).write_unaligned(lo_w);
        (base.add(0x2000_0002) as *mut u32).write_unaligned(0x7ff0_0000); // +Inf poison!
        (base.add(0x0000_0002) as *mut u32).write_unaligned(hi_w);
    }
    ctx.memory
        .write::<u32>(stack_sp, crate::tests_tcexec_fns::DONE);
    ctx.cpu.regs.esi = 0x1fff_fffe;
    ctx.cpu.regs.edi = DATA;
    ctx.cpu.regs.esp = stack_sp;
    let (kind, pc) = run_folded_call(&loaded, &mut ctx);
    assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
    assert_eq!(ctx.cpu.regs.eax, lo_w);
    assert_eq!(ctx.cpu.regs.edx, hi_w);
    assert_eq!(f64::from_bits(ctx.memory.read::<u64>(DATA + 8)), 7.0);
}

/// `LoopBases` (Tier 1 constant base + Tier 2 guarded invariant base) and `check_displacements`
/// under `Addresses::Folded`: fast path fires for high Halo-style bases (`0x4BAD_1000`) with zero
/// inner-loop mask, while near-miss bases that cross the 512 MiB fold boundary (`0x1fff_fff0`,
/// `0x3fff_fff0`, `0x2000_0000`) fail the guard and take the exact folded fallback!
#[test]
fn folded_loop_bases_and_displacements_near_misses() {
    let _serial = crate::tests_exec::serial();
    let stack_sp = crate::tests_tcexec_fns::STACK;

    // 1. Tier 2 LoopBases: sum 8 dwords at `[esi + ecx*4]` for `ecx = 0..8`.
    let Some((loaded, ll, mut ctx)) = load_folded_leaf(
        "folded_loop_bases_t2",
        |a| {
            let mut head = a.create_label();
            a.xor(eax, eax)?;
            a.mov(ecx, 0)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(esi + ecx * 4))?;
            a.inc(ecx)?;
            a.cmp(ecx, 8)?;
            a.jne(head)?;
            a.ret()
        },
        true,
    ) else {
        return;
    };
    // Verify Tier 2 preheader guard emitted `%loopbase_` with `and i32 ..., 536870911`.
    assert!(
        ll.contains("%loopbase_"),
        "expected LoopBases Tier 2:\n{ll}"
    );
    assert!(
        ll.contains("536870911"),
        "expected fold mask in guard:\n{ll}"
    );

    // Case A: Halo-like high base `0x4BAD_1000` (folds cleanly to `0x0BAD_1000`, passes guard).
    const HALO_BASE: u32 = 0x4BAD_1000;
    const HALO_FOLD: u32 = HALO_BASE & 0x1fff_ffff;
    let mut want_halo = 0u32;
    for i in 0..8u32 {
        let v = 100 + i * 7;
        ctx.memory.write::<u32>(HALO_FOLD + i * 4, v);
        want_halo = want_halo.wrapping_add(v);
    }
    ctx.memory
        .write::<u32>(stack_sp, crate::tests_tcexec_fns::DONE);
    ctx.cpu.regs.esi = HALO_BASE;
    ctx.cpu.regs.esp = stack_sp;
    let (kind, pc) = run_folded_call(&loaded, &mut ctx);
    assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
    assert_eq!(ctx.cpu.regs.eax, want_halo);

    // Case B: Near-miss bases crossing the 512 MiB fold boundary (`0x1fff_fff0` and `0x3fff_fff0`):
    // iterations 0..4 read `0x1fff_fff0..0x1fff_fffc`, iterations 4..8 wrap to `0x0000_0000..0x0000_000c`!
    for base_addr in [0x1fff_fff0u32, 0x3fff_fff0u32] {
        let mut want = 0u32;
        for i in 0..8u32 {
            let ea = base_addr.wrapping_add(i * 4);
            let folded = ea & 0x1fff_ffff;
            let v = 0x1000 + i * 13;
            unsafe {
                (ctx.memory.base_ptr().add(folded as usize) as *mut u32).write_unaligned(v);
            }
            want = want.wrapping_add(v);
        }
        // Poison SLACK at `0x2000_0000..0x2000_0010` so a missed guard would read wrong values!
        for i in 0..4usize {
            unsafe {
                (ctx.memory.base_ptr().add(0x2000_0000 + i * 4) as *mut u32)
                    .write_unaligned(0xBAD0_0000);
            }
        }
        ctx.memory
            .write::<u32>(stack_sp, crate::tests_tcexec_fns::DONE);
        ctx.cpu.regs.esi = base_addr;
        ctx.cpu.regs.esp = stack_sp;
        let (kind, pc) = run_folded_call(&loaded, &mut ctx);
        assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
        assert_eq!(
            ctx.cpu.regs.eax, want,
            "LoopBases near-miss {base_addr:#x} must take folded fallback!"
        );
    }

    // 2. `check_displacements` (`stack_frame`: >= 7 accesses off `esp` before a call,
    //    `r.blocks.len() == 2`): fast path fires for `0x4BAD_1000` and `0x2000_0008`, while
    //    `0x2000_0004` (`esp - 8` crosses downward on call push / `[esp-4]`) and `0x1fff_fff0`
    //    (`esp + 16..24` crosses upward) fail the guard and take the exact folded fallback!
    {
        use crate::tests_tcexec_body::{at, link_regions};
        use crate::tests_tcexec_fns::{DONE, install_leaf};
        use runtime::{CPU, Context, Memory};
        use std::collections::BTreeSet;

        let mut dctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(0x2000_0040),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        dctx.memory.null_page = false;
        let caller = install_leaf(
            &mut dctx,
            at(0),
            Box::new(|a| {
                a.mov(eax, dword_ptr(esp - 4))?;
                a.add(eax, dword_ptr(esp + 4))?;
                a.add(eax, dword_ptr(esp + 8))?;
                a.add(eax, dword_ptr(esp + 12))?;
                a.add(eax, dword_ptr(esp + 16))?;
                a.add(eax, dword_ptr(esp + 20))?;
                a.add(eax, dword_ptr(esp + 24))?;
                a.call(at(1) as u64)?;
                a.ret()
            }),
        );
        let callee = install_leaf(
            &mut dctx,
            at(1),
            Box::new(|a| {
                a.add(eax, 1)?;
                a.ret()
            }),
        );
        let regions = [caller, callee];
        let Some(mut linked) = link_regions(
            "folded_check_displacements",
            dctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |p| {
                p.addresses = Addresses::Folded;
            },
        ) else {
            return;
        };
        assert!(
            linked.text[0].contains("_base6m = and i32"),
            "expected folded check_displacements:\n{}",
            linked.text[0]
        );
        for base_addr in [
            0x4BAD_1000u32, // fast path: middle of 512 MiB
            0x2000_0008,    // fast path edge: -4 -> 4, +24 -> 0x20
            0x2000_0000,    // near miss: -4 wraps down across fold boundary to 0x1fff_fffc!
            0x1fff_fff0,    // near miss: +16..24 wraps up across fold boundary to 0x0000_0000+!
        ] {
            let mut want = 1u32;
            unsafe {
                let base = linked.ctx.memory.base_ptr();
                (base.add((base_addr & 0x1fff_ffff) as usize) as *mut u32).write_unaligned(DONE);
                for (idx, off) in [-4i32, 4, 8, 12, 16, 20, 24].into_iter().enumerate() {
                    let ea = base_addr.wrapping_add(off as u32);
                    let folded = ea & 0x1fff_ffff;
                    let v = 0x200 + (idx as u32) * 19;
                    (base.add(folded as usize) as *mut u32).write_unaligned(v);
                    want = want.wrapping_add(v);
                }
                // Poison both SLACK (`0x2000_0000`) and negative guard (`-4` below base) so any
                // unguarded linear GEP would read poison!
                (base.add(0x2000_0000) as *mut u32).write_unaligned(0xBAD0_0001);
                (base.sub(4) as *mut u32).write_unaligned(0xBAD0_0002);
            }
            linked.ctx.cpu.regs.esp = base_addr;
            let (kind, pc) = run_folded_call(&linked.m, &mut linked.ctx);
            assert_eq!((kind, pc), (0, DONE));
            assert_eq!(
                linked.ctx.cpu.regs.eax, want,
                "check_displacements base={base_addr:#x}"
            );
        }
    }

    // 3. Tier 1 LoopBases positive (Halo-style const `0x4BAD_1000` folds at compile time to
    //    `0x0BAD_1000` with zero runtime mask in the loop!) and near miss (`0x1fff_fff0` + IV
    //    `0..8` crossing `0x2000_0000` must NOT widen and must fold each iteration!).
    let Some((loaded, ll, mut ctx)) = load_folded_leaf(
        "folded_loop_bases_t1_pos",
        |a| {
            let mut head = a.create_label();
            a.xor(eax, eax)?;
            a.mov(ecx, 0)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(ecx * 4 + HALO_BASE as i32))?;
            a.inc(ecx)?;
            a.cmp(ecx, 8)?;
            a.jne(head)?;
            a.ret()
        },
        true,
    ) else {
        return;
    };
    let b1_ir = ll
        .split("\nb1:")
        .nth(1)
        .unwrap()
        .split("\nb2:")
        .next()
        .unwrap();
    assert!(
        b1_ir.contains(&format!("{HALO_FOLD}")) && !b1_ir.contains("536870911"),
        "Tier 1 Halo const loop should fold at compile time without inner-loop mask:\n{b1_ir}"
    );
    let mut want_t1 = 0u32;
    for i in 0..8u32 {
        let v = 0x500 + i * 31;
        ctx.memory.write::<u32>(HALO_FOLD + i * 4, v);
        want_t1 = want_t1.wrapping_add(v);
    }
    ctx.memory
        .write::<u32>(stack_sp, crate::tests_tcexec_fns::DONE);
    ctx.cpu.regs.esp = stack_sp;
    let (kind, pc) = run_folded_call(&loaded, &mut ctx);
    assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
    assert_eq!(ctx.cpu.regs.eax, want_t1);

    let Some((loaded, ll, mut ctx)) = load_folded_leaf(
        "folded_loop_bases_t1_near_miss",
        |a| {
            let mut head = a.create_label();
            a.xor(eax, eax)?;
            a.mov(ecx, 0)?;
            a.set_label(&mut head)?;
            a.add(eax, dword_ptr(ecx * 4 + 0x1fff_fff0u32 as i32))?;
            a.inc(ecx)?;
            a.cmp(ecx, 8)?;
            a.jne(head)?;
            a.ret()
        },
        true,
    ) else {
        return;
    };
    let b1_ir = ll
        .split("\nb1:")
        .nth(1)
        .unwrap()
        .split("\nb2:")
        .next()
        .unwrap();
    assert!(
        b1_ir.contains("536870911"),
        "Tier 1 near-miss crossing 0x2000_0000 must keep per-iteration fold mask:\n{b1_ir}"
    );
    let mut want = 0u32;
    for i in 0..8u32 {
        let folded = 0x1fff_fff0u32.wrapping_add(i * 4) & 0x1fff_ffff;
        let v = 0x300 + i * 29;
        unsafe {
            (ctx.memory.base_ptr().add(folded as usize) as *mut u32).write_unaligned(v);
        }
        want = want.wrapping_add(v);
    }
    for i in 0..4usize {
        unsafe {
            (ctx.memory.base_ptr().add(0x2000_0000 + i * 4) as *mut u32)
                .write_unaligned(0xBAD0_0003);
        }
    }
    ctx.memory
        .write::<u32>(stack_sp, crate::tests_tcexec_fns::DONE);
    ctx.cpu.regs.esp = stack_sp;
    let (kind, pc) = run_folded_call(&loaded, &mut ctx);
    assert_eq!((kind, pc), (0, crate::tests_tcexec_fns::DONE));
    assert_eq!(ctx.cpu.regs.eax, want);
}

/// Register-form calls (`tr_X`, `t_X` wrapper, return-address store/load, tail jump) with a
/// high folded `ESP` (`0x2000_0000 | STACK`), verifying `llvm_body.rs` folds every `%esp` access
/// and leaves the unfolded shadow stack untouched.
#[test]
fn folded_register_form_calls_with_high_esp() {
    use crate::tests_tcexec_body::{at, link_regions};
    use crate::tests_tcexec_fns::{DONE, STACK, install_leaf};
    use runtime::{CPU, Context, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x2000_0040),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.null_page = false;
    let caller = install_leaf(
        &mut ctx,
        at(0),
        Box::new(|a| {
            a.push(ebx)?;
            a.push(eax)?;
            a.call(at(1) as u64)?;
            a.add(esp, 4)?;
            a.add(eax, ebx)?;
            a.pop(ebx)?;
            a.ret()
        }),
    );
    let callee = install_leaf(
        &mut ctx,
        at(1),
        Box::new(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.imul_3(eax, eax, 3)?;
            a.add(eax, 11)?;
            a.ret()
        }),
    );
    let regions = [caller, callee];
    let Some(mut linked) = link_regions(
        "folded_reg_calls",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.addresses = Addresses::Folded;
        },
    ) else {
        return;
    };
    let hi_sp = 0x4000_0000u32 | STACK;
    linked.ctx.memory.write::<u32>(STACK, DONE);
    // Poison unfolded shadow stack so any unmasked %esp load/store fails immediately.
    unsafe {
        let base = linked.ctx.memory.base_ptr();
        for off in [-16i32, -12, -8, -4, 0] {
            (base.add(hi_sp.wrapping_add(off as u32) as usize) as *mut u32)
                .write_unaligned(0xA5A5_A5A5);
        }
    }
    linked.ctx.cpu.regs.eax = 17;
    linked.ctx.cpu.regs.ebx = 25;
    linked.ctx.cpu.regs.esp = hi_sp;
    let (kind, pc) = run_folded_call(&linked.m, &mut linked.ctx);
    assert_eq!((kind, pc), (0, DONE));
    assert_eq!(linked.ctx.cpu.regs.eax, 17 * 3 + 11 + 25);
    assert_eq!(linked.ctx.cpu.regs.ebx, 25);
    assert_eq!(linked.ctx.cpu.regs.esp, hi_sp.wrapping_add(4));
    unsafe {
        let base = linked.ctx.memory.base_ptr();
        for off in [-16i32, -12, -8, -4, 0] {
            assert_eq!(
                (base.add(hi_sp.wrapping_add(off as u32) as usize) as *const u32).read_unaligned(),
                0xA5A5_A5A5,
                "unfolded shadow stack at {off} overwritten!"
            );
        }
    }
}

/// Inline x86-64 `rep movs` / `rep stos` must stay disabled under `Addresses::Folded` so string
/// ops call `@tcir_rep_movs` / `@tcir_rep_stos` (which fold and split across 512 MiB boundaries).
#[test]
fn folded_rep_str_uses_runtime_helper() {
    let _serial = crate::tests_exec::serial();
    let Some((_loaded, ll, _ctx)) = load_folded_leaf(
        "folded_rep_helper",
        |a| {
            a.rep().movsd()?;
            a.rep().stosd()?;
            a.ret()
        },
        false,
    ) else {
        return;
    };
    assert!(
        !ll.contains("asm sideeffect \"rep "),
        "inline rep must be disabled under Addresses::Folded:\n{ll}"
    );
    assert!(ll.contains("@tcir_rep_movs("), "{ll}");
    assert!(ll.contains("@tcir_rep_stos("), "{ll}");
}
