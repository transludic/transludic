//! Verify the optimized loop and its recovery edges against the interpreter.

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Fun, Hooks, check_ir, check_target, fun};
use crate::tests_tcexec_parallel::{copies, sites};
use iced_x86::code_asm::*;

#[path = "tests_tcexec_addr.rs"]
mod addr;

/// A result no consumer takes (a kind compiled code never returns), where a test plants "this
/// path must not run". Not -1: that is EXIT_KEPT for pc 0, a return.
const REFUSED: u64 = runtime::exit_kind::pack(runtime::exit_kind::EXIT_CHUNK, 0);

#[test]
fn signed_vector_copy_prefix() {
    for (step, extra) in [(16, false), (8, false), (16, true)] {
        let (name, code) = case("signed vector transfer", move |a| {
            let mut head = a.create_label();
            a.set_label(&mut head)?;
            a.movups(xmm3, xmmword_ptr(ecx + eax))?;
            a.movups(xmmword_ptr(edx + eax), xmm3)?;
            if extra {
                a.inc(esi)?;
            }
            a.add(eax, step)?;
            a.jl(head)?;
            a.ret()
        });
        let starts = [-161i32, -144, -143, -33, -32, -17, -16, -1, 0, 17, i32::MAX];
        let offsets = [0i32, 1, 7, 16, -1, -17, 192];
        check_ir(
            "signed_vector_copy_prefix",
            vec![fun(&name, code, vec![])],
            starts.len() * offsets.len(),
            &Hooks {
                prep: &|k, ctx| {
                    let src = DATA + 35;
                    let iv = starts[k % starts.len()] as u32;
                    // The bases can wrap even when the actual streams fit.
                    ctx.cpu.regs.eax = iv;
                    ctx.cpu.regs.ecx = src.wrapping_sub(iv);
                    ctx.cpu.regs.edx = ctx
                        .cpu
                        .regs
                        .ecx
                        .wrapping_add_signed(offsets[k / starts.len()]);
                },
                ..Hooks::none()
            },
            false,
            |ll| assert_eq!(ll.contains("copy16"), step == 16 && !extra),
        );
    }
}

#[test]
fn carried_word_bit_test() {
    for (native, bits) in [(false, 31), (true, 31), (true, 7)] {
        let (name, code) = case("test and toggle a variable bit", move |a| {
            let mut done = a.create_label();
            a.mov(ecx, edx)?;
            a.and(ecx, bits)?;
            a.mov(eax, 1)?;
            a.shl(eax, cl)?;
            a.test(dword_ptr(esi), eax)?;
            a.jz(done)?;
            a.xor(dword_ptr(esi), eax)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        check_target(
            "carried_word_bit_test",
            [fun(&name, code, vec![])],
            64,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.edx = 0xffff_ffe0 | (k as u32 & 31);
                    ctx.cpu.regs.esi = DATA + 3;
                    ctx.memory
                        .write::<u32>(DATA + 3, if k < 32 { 0 } else { u32::MAX });
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| assert_eq!(ll.contains("btsl "), native && bits == 31),
        );
    }
}

#[test]
fn linked_field_prediction() {
    const DISP: i32 = 0x10_0100;
    for (same, enter) in [(true, 0), (true, 1), (false, 0)] {
        let (name, code) = case("move through links", move |a| {
            let mut again = a.create_label();
            a.xor(ebp, ebp)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(esi + DISP))?;
            a.mov(edx, dword_ptr(eax + 8))?;
            a.mov(dword_ptr(esi + DISP + if same { 0 } else { 4 }), edx)?;
            a.mov(byte_ptr(edi), bl)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let mut f = fun(&name, code, vec![]);
        f.enter = enter;
        check_ir(
            "linked_field_prediction",
            vec![f],
            32,
            &Hooks {
                prep: &|k, ctx| {
                    // Both scheduler modes, wrapped displacements and
                    // unaligned links. A byte store can redirect the
                    // traversal after we saved a different successor.
                    let i = k / 2;
                    let field = DATA + 16 + (i & 1) as u32;
                    let node = DATA + 96 + (i & 1) as u32;
                    let other = node + 32;
                    let redirect = node + 64;
                    ctx.cpu.regs.esi = field.wrapping_sub(DISP as u32);
                    ctx.cpu.regs.edi = if i & 2 == 0 { field } else { DATA + 64 };
                    ctx.cpu.regs.ebx = redirect;
                    ctx.cpu.regs.ecx = [1, 2, 5, 17][i / 4];
                    ctx.memory.write::<u32>(field, node);
                    ctx.memory.write::<u32>(node + 8, other);
                    ctx.memory.write::<u32>(other + 8, node);
                    ctx.memory.write::<u32>(redirect + 8, redirect);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("_link = alloca i32"), same);
                if same {
                    assert!(ll.contains("guess = load i32, ptr %b"));
                    assert!(ll.contains("hit = icmp eq i32"));
                }
            },
        );
    }
}

#[test]
fn carried_link_prediction() {
    const DISP: i32 = 0x10_0100;
    for (matching, enter) in [(true, 0), (true, 1), (false, 0)] {
        let (name, code) = case("read ahead through links", move |a| {
            let mut again = a.create_label();
            let mut done = a.create_label();
            a.xor(ebp, ebp)?;
            a.set_label(&mut again)?;
            a.test(ecx, ecx)?;
            a.jz(done)?;
            a.mov(eax, dword_ptr(esi + DISP))?;
            a.mov(ebx, dword_ptr(eax + if matching { 8 } else { 12 }))?;
            a.lea(esi, dword_ptr(eax + (8 - DISP)))?;
            a.mov(byte_ptr(edi), dl)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let mut f = fun(&name, code, vec![]);
        f.enter = enter;
        check_ir(
            "carried_link_prediction",
            vec![f],
            32,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    let first = DATA + 96 + (i & 1) as u32;
                    let second = first + 32;
                    let third = first + 64;
                    ctx.cpu.regs.esi = (first + 8).wrapping_sub(DISP as u32);
                    ctx.cpu.regs.ecx = [1, 2, 5, 17][i / 4];
                    // A stale incoming register may not be a valid
                    // pointer. A byte store can invalidate it again.
                    ctx.cpu.regs.ebx = u32::MAX - 16;
                    ctx.cpu.regs.edi = if i & 2 == 0 { second + 8 } else { DATA + 64 };
                    ctx.cpu.regs.edx = third;
                    ctx.memory.write::<u32>(first + 8, second);
                    ctx.memory.write::<u32>(second + 8, first);
                    ctx.memory.write::<u32>(third + 8, third);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert!(!ll.contains("_link = alloca i32"));
                assert_eq!(ll.contains("hit = icmp eq i32"), matching);
            },
        );
    }
}

#[test]
fn indexed_dword_loop_entries() {
    for (start, enter) in [(8, 0), (8, 1), (8, 2), (8, 3), (16, 0), (9, 0)] {
        let (name, code) = case("conditional indexed update", move |a| {
            let mut top = a.create_label();
            let mut skip = a.create_label();
            a.mov(ecx, start)?;
            a.set_label(&mut top)?;
            a.mov(eax, dword_ptr(ecx + DATA as i32 + 16))?;
            a.test(eax, eax)?;
            a.jz(skip)?;
            // This store aliases the next iteration's load.
            a.xor(dword_ptr(ecx + DATA as i32 + 12), eax)?;
            a.set_label(&mut skip)?;
            a.sub(ecx, 4)?;
            a.cmp(ecx, -4)?;
            a.jg(top)?;
            a.ret()
        });
        let mut f = fun(&name, code, vec![]);
        f.enter = enter;
        check_ir(
            "indexed_dword_loop_entries",
            vec![f],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    // Side entries need not have the primary trip count.
                    ctx.cpu.regs.ecx = k as u32 * 4;
                    for i in 0..12 {
                        ctx.memory.write::<u32>(DATA + 4 * i, (k as u32 + i) & 3);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(
                    ll.matches("!llvm.loop !16").count(),
                    usize::from(start == 8)
                );
                if start == 8 {
                    let (hot, resume) = ll.split_once("define internal i64").unwrap();
                    assert!(hot.contains("!llvm.loop !16"));
                    assert!(resume.contains("switch i32 %pc_in"));
                }
            },
        );
    }
}

#[test]
fn counted_loop_displacements() {
    let (name, code) = case("the third trip can wrap a displaced address", |a| {
        let mut again = a.create_label();
        a.fld1()?;
        a.mov(ecx, 3)?;
        a.lea(edx, ptr(eax + 0x10000))?;
        a.set_label(&mut again)?;
        for j in 0..5u32 {
            a.fadd(qword_ptr(eax + 0x10000 + 8 * j))?;
            a.fadd(qword_ptr(edx + 8 * j))?;
        }
        a.fst(qword_ptr(edi))?;
        a.add(edi, 8)?;
        a.sub(eax, 0xa000)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    check_ir(
        "counted_loop_displacements",
        vec![fun(&name, code, vec![])],
        3,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                let start = [DATA, 0x14000, 0x12000][k];
                ctx.cpu.regs.eax = start;
                for i in 0..3 {
                    for j in 0..5 {
                        ctx.memory
                            .write::<f64>(start + 0x10000 - i * 0xa000 + j * 8, (i + j) as f64);
                    }
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("mul i64 %range"));
            assert!(hot.contains("_base0, i64 65544"));
            assert!(!hot.contains("_base0fits"));
        },
    );
}

#[test]
fn counted_x87_streams() {
    let (name, code) = case("independent x87 streams and a live accumulator", |a| {
        let mut again = a.create_label();
        a.fld1()?;
        a.set_label(&mut again)?;
        for j in 0..4u32 {
            a.fadd(qword_ptr(esi + 0x10000 + 8 * j))?;
            a.fadd(qword_ptr(edi + 8 * j))?;
            a.fst(qword_ptr(edi + 8 * j))?;
        }
        a.add(esi, 16)?;
        a.add(edi, 32)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    check_ir(
        "counted_x87_streams",
        vec![fun(&name, code, vec![])],
        18,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = if k < 12 { 8 } else { 5 };
                ctx.cpu.fpu.control = if k / 6 == 1 { 0x0e7f } else { 0x027f };
                ctx.cpu.regs.ecx = [1, 3][k % 2];
                // Valid and distinct, wrapping, or overlapping by one lane.
                let src = [DATA, 0xfff0, DATA + 0xf8][k / 2 % 3];
                ctx.cpu.regs.esi = src.wrapping_sub(0x10000);
                for j in 0..12 {
                    ctx.memory.write::<f64>(src + 8 * j, 0.25 + j as f64);
                    ctx.memory
                        .write::<f64>(DATA + 0x100 + 8 * j, 1.0 + j as f64);
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("stream4fits = icmp ule i64"));
            assert!(hot.contains("stream5fits = icmp ule i64"));
            assert!(hot.contains("_base4, i64 65560"));
            assert!(!hot.contains("_base5fits"));
        },
    );
}

#[test]
fn counted_loop_unsigned_division() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    let (name, code) = case("nonfaulting constant division inside an x87 loop", |a| {
        let mut again = a.create_label();
        a.mov(ebx, 3)?;
        a.set_label(&mut again)?;
        a.xor(edx, edx)?;
        a.mov(ecx, 11)?;
        a.div(ecx)?;
        a.mov(dword_ptr(esi), edx)?;
        a.fild(dword_ptr(esi))?;
        a.fstp(qword_ptr(edi))?;
        a.add(edi, 8)?;
        a.dec(ebx)?;
        a.jnz(again)?;
        a.call((CODE + SPAN) as u64)?;
        a.ret()
    });
    let callee = case("read the final remainder", |a| {
        a.mov(ebx, edx)?;
        a.ret()
    })
    .1;
    check_ir(
        "counted_loop_unsigned_division",
        vec![fun(&name, code, vec![callee])],
        16,
        &Hooks::none(),
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("urem i64"));
            assert!(!ll.contains("call i32 @tcir_divide_error"));
            assert!(hot.contains("%valid_top = icmp eq"));
            assert!(!hot.contains("call void @x87_slow_"));
        },
    );
}

#[test]
fn unsigned_division_quotient_boundary() {
    let (name, code) = case("high word below divisor, then equal", |a| {
        a.mov(edx, 10)?;
        a.mov(ecx, 11)?;
        a.div(ecx)?;
        a.mov(dword_ptr(edi), eax)?;
        a.mov(edx, 11)?;
        a.div(ecx)?;
        a.ret()
    });
    check_ir(
        "unsigned_division_quotient_boundary",
        vec![fun(&name, code, vec![])],
        16,
        &Hooks::none(),
        false,
        |ll| {
            assert_eq!(ll.matches("call i32 @tcir_divide_error").count(), 1);
        },
    );
}

#[test]
fn x87_status_parity_branch() {
    // C0 xor C2 is ordered less-than. Including TOP in the parity test
    // makes this depend on an additional bit, so retain the integer chain.
    for (name, mask) in [("x87_parity", 5), ("x87_parity_top", 13)] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.fld1()?;
            a.set_label(&mut again)?;
            a.fld(dword_ptr(esi))?;
            a.add(esi, 4)?;
            a.fcomp_2(st0, st1)?;
            a.fnstsw(ax)?;
            a.test(ah, mask)?;
            a.jnp(again)?;
            a.ret()
        });
        check_ir(
            name,
            vec![fun(name, code, vec![])],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = if k < 4 { 8 } else { 5 };
                    ctx.cpu.fpu.control = 0x027f;
                    let first = [-1.0f32, 1.0, 2.0, f32::NAN][k % 4];
                    let base = ctx.cpu.regs.esi;
                    ctx.memory.write::<f32>(base, first);
                    ctx.memory.write::<f32>(base + 4, 0.0);
                    ctx.memory.write::<f32>(base + 8, 2.0);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("fcmp olt double"));
                assert_eq!(
                    hot.lines()
                        .any(|l| l.contains("br i1") && l.contains("lt,")),
                    mask == 5
                );
            },
        );
    }
}

fn word_fill(stride: i32) -> Fun {
    let (name, code) = case("fill from a word", move |a| {
        let mut again = a.create_label();
        a.mov(eax, edi)?;
        a.set_label(&mut again)?;
        a.mov(ebp, dword_ptr(edx))?;
        a.mov(dword_ptr(eax), ebp)?;
        a.add(eax, stride)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.test(ebp, ebp)?;
        a.ret()
    });
    fun(&name, code, vec![])
}

#[test]
fn counted_word_fill() {
    for (name, step) in [("continuous", 4), ("holes", 8)] {
        check_ir(
            name,
            vec![word_fill(step)],
            80,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    let dst = DATA + 64 + (i / 10) as u32 % 2;
                    // Both scheduler modes, aligned and unaligned destinations,
                    // short tails, partial aliases and a read in the scalar tail.
                    let offsets = [-4, -3, -1, 0, 1, 15, 17, 31, 32, 256];
                    ctx.cpu.regs.ecx = if i < 20 { 9 } else { (i - 19) as u32 };
                    ctx.cpu.regs.edi = dst;
                    ctx.cpu.regs.edx = dst.wrapping_add_signed(offsets[i % 10]);
                    ctx.memory.write::<u32>(ctx.cpu.regs.edx, 0xabad_cafe);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("store volatile <4 x i32>"), step == 4);
                if step == 4 {
                    assert!(ll.contains("load volatile i32,"));
                    assert!(ll.contains("store volatile i32 "));
                    assert!(ll.contains("load atomic i8, ptr @tcir_parallel"));
                }
            },
        );
    }
}

#[test]
fn word_fill_guards() {
    for wrap in [false, true] {
        check_target(
            if wrap { "fill_wrap" } else { "fill_shared" },
            [word_fill(4)],
            2,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.ecx = 9;
                    ctx.cpu.regs.edi = DATA + 64;
                    // A one-byte overlap on the serial run. The second run
                    // would be safe to widen except that guests run in parallel.
                    ctx.cpu.regs.edx = if !wrap && k == 0 { DATA + 95 } else { DATA };
                },
                ..Hooks::none()
            },
            false,
            false,
            |ll| {
                let branch = ll
                    .lines()
                    .find(|l| l.contains("_fill") && l.contains("can, label %"))
                    .unwrap();
                let read = branch
                    .split("label %")
                    .nth(1)
                    .unwrap()
                    .trim_end_matches(", ");
                let tag = read.strip_suffix("read").unwrap().to_owned();
                // Any attempt to take the vector path must fail, even if
                // repeating the same store happens to give the right bytes.
                *ll = ll.replace(&format!("label %{tag}read,"), "label %unexpected,");
                *ll = ll.replace(
                    &format!("\n{tag}read:\n"),
                    &format!("\nunexpected:\n  ret i64 {REFUSED}\n{tag}read:\n"),
                );
                if wrap {
                    // Test a wrap at 4 GiB without mapping 4 GiB. Substitute
                    // only the checked destination. The scalar one stays valid.
                    let start = ll
                        .lines()
                        .find(|l| l.contains(&format!("{tag}out = zext i32")))
                        .unwrap();
                    *ll = ll.replace(start, &format!("  %{tag}out = zext i32 -16 to i64"));
                }
            },
        );
    }
}

#[test]
fn counted_conditional_exchange() {
    for (name, second) in [("exchange_words", true), ("one_store", false)] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            let mut step = a.create_label();
            a.mov(ebx, esi)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(esi + 4))?;
            a.mov(edx, dword_ptr(esi))?;
            a.cmp(edx, eax)?;
            a.jle(step)?;
            a.mov(dword_ptr(esi), eax)?;
            if second {
                a.mov(dword_ptr(esi + 4), edx)?;
            }
            a.set_label(&mut step)?;
            a.add(esi, 4)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        check_ir(
            name,
            vec![fun(name, code, vec![])],
            36,
            &Hooks {
                prep: &|k, ctx| {
                    let base = DATA + 64 + k as u32 % 4;
                    ctx.cpu.regs.ecx = (k / 2 + 1) as u32;
                    ctx.cpu.regs.esi = base;
                    for i in 0..=18 {
                        let words = [i32::MIN, 7, -9, i32::MAX, 7, 7];
                        ctx.memory
                            .write::<i32>(base + 4 * i, words[(i as usize + k) % words.len()]);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("!llvm.loop !6"), second);
                assert_eq!(ll.contains("!tc.exchange "), second);
            },
        );
    }
}

#[test]
fn indexed_exchange_requires_the_previous_word_on_both_paths() {
    for (name, step, dst, side) in [
        ("exchange_restarts", 1, 4, false),
        ("unequal_stride", 2, 4, false),
        ("wrong_destination", 1, 8, false),
        ("extra_predecessor", 1, 4, true),
    ] {
        let (_, code) = case(name, move |a| {
            let mut outer = a.create_label();
            let mut again = a.create_label();
            let mut advance = a.create_label();
            a.mov(ebx, 2)?;
            a.set_label(&mut outer)?;
            a.xor(edx, edx)?;
            a.mov(ecx, esi)?;
            if side {
                a.test(ecx, ecx)?;
                a.je(advance)?;
            }
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(edx * 4 + DATA as i32 + 4))?;
            a.mov(edi, dword_ptr(edx * 4 + DATA as i32))?;
            a.cmp(edi, eax)?;
            a.jle(advance)?;
            a.mov(dword_ptr(edx * 4 + DATA as i32), eax)?;
            a.mov(dword_ptr(edx * 4 + DATA as i32 + dst), edi)?;
            a.set_label(&mut advance)?;
            a.add(edx, step)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.dec(ebx)?;
            a.jnz(outer)?;
            a.ret()
        });
        check_ir(
            name,
            vec![fun(name, code, vec![])],
            32,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = (k / 2 + 1) as u32;
                    for i in 0..36 {
                        let words = [7, 7, i32::MIN, 9, i32::MAX, -1];
                        ctx.memory
                            .write::<i32>(DATA + 4 * i, words[(i as usize + k / 2) % words.len()]);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(
                    ll.contains("!tc.exchange "),
                    step == 1 && dst == 4 && !side,
                    "{name}"
                );
                if let Some((_, cold)) =
                    ll.split_once("_windows(ptr %st, ptr %mem, i32 %pc_in) noinline")
                {
                    assert!(!cold.contains("!tc.exchange "));
                }
            },
        );
    }
}

#[test]
fn counted_private_products() {
    use crate::tests_tcexec_fns::{CODE, SPAN, assemble, b, blocks_of};
    use crate::{front, ir, llvm};

    let lower = |at, body: &crate::tests_exec::Asm| {
        let code = assemble(body, at, "counted_private_products");
        let blocks = blocks_of(&code, at, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let (r, _) = front::tcfn::lower(&front::tcfn::form(at, &refs).unwrap());
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        r
    };
    let target = CODE + SPAN;
    for (name, hint, step, gather) in [
        ("word_product", 5, 0, false),
        ("gathered_product", 5, 0, true),
        ("word_gap", 5, 4, false),
        ("long_product", 64, 0, false),
    ] {
        let caller = b(move |a| {
            a.push(hint)?;
            a.call(target as u64)?;
            a.lea(esp, ptr(esp + 4))?;
            a.ret()
        });
        let leaf = b(move |a| {
            let mut again = a.create_label();
            a.mov(ecx, dword_ptr(esp + 4))?;
            // The argument is a hint only. EBX adjusts it before the loop.
            a.add(ecx, ebx)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(esi))?;
            if gather {
                a.movzx(eax, al)?;
                a.mov(eax, dword_ptr(edx + eax))?;
            }
            a.imul_2(eax, dword_ptr(esi + edi))?;
            a.add(ebp, eax)?;
            a.add(esi, 4)?;
            if step != 0 {
                a.add(edi, step)?;
            }
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let root = lower(CODE, &caller);
        let body = lower(target, &leaf);
        let (linked, _) = llvm::module_tc_linked(
            &root,
            &[(target, &body)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            false,
            &Default::default(),
        );
        let fast = step == 0 && hint == 5;
        assert_eq!(copies(&linked, "product"), usize::from(fast));
        assert_eq!(linked.contains("llvm.loop.unroll.full"), fast);
        check_target(
            name,
            vec![fun(name, caller, vec![leaf])],
            96,
            &Hooks {
                prep: &|k, ctx| {
                    // Both scheduling modes, mismatched counts, coincident
                    // and overlapping inputs, and either stream crossing zero.
                    let k = k / 2;
                    let unaligned = DATA + 33;
                    let (x, y) = match k / 8 {
                        0 => (unaligned, unaligned),
                        1 => (unaligned, unaligned + 2),
                        2 => (u32::MAX - 15, DATA),
                        3 => (DATA, u32::MAX - 15),
                        4 => (u32::MAX - 12, u32::MAX - 7),
                        _ => (DATA, DATA + 64),
                    };
                    let n = [1u32, 4, 5, 5, 6, 8, 9, 5][k % 8];
                    ctx.cpu.regs.ebx = n.wrapping_sub(hint as u32);
                    ctx.cpu.regs.edx = DATA + 80;
                    ctx.cpu.regs.esi = x;
                    ctx.cpu.regs.edi = y.wrapping_sub(x);
                    for i in 0..n {
                        ctx.memory
                            .write::<u32>(x.wrapping_add(i * 4), (i + 1).wrapping_mul(0x80000013));
                        ctx.memory
                            .write::<u32>(y.wrapping_add(i * (4 + step as u32)), i.wrapping_sub(5));
                    }
                },
                ..Hooks::none()
            },
            false,
            false,
            |ll| *ll = linked,
        );
    }
}

#[test]
fn counted_indirect_dot_product() {
    for (name, store) in [("gather_product", false), ("gather_store", true)] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.xor(ebp, ebp)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(esi))?;
            a.mov(eax, dword_ptr(eax + edi))?;
            a.imul_2(eax, dword_ptr(edx + esi))?;
            a.add(ebp, eax)?;
            if store {
                a.mov(dword_ptr(esi + 128), ebp)?;
            }
            a.add(esi, 4)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        check_ir(
            name,
            vec![fun(name, code, vec![])],
            36,
            &Hooks {
                prep: &|k, ctx| {
                    let base = DATA + 256 + k as u32 % 4;
                    ctx.cpu.regs.ecx = (k / 2 + 1) as u32;
                    ctx.cpu.regs.esi = base;
                    // Wrap both additions. Some runs gather from the table itself.
                    ctx.cpu.regs.edx = 0u32.wrapping_sub(128);
                    ctx.cpu.regs.edi = DATA + 300;
                    let source = if k % 3 == 0 { base } else { DATA + 16 };
                    for i in 0..18 {
                        ctx.memory
                            .write::<u32>(base + 4 * i, (source + i).wrapping_sub(DATA + 300));
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| assert_eq!(ll.contains("!llvm.loop !6"), !store),
        );
    }
}

#[test]
fn counted_reduction_preserves_final_state() {
    for (name, step) in [("contiguous", 8), ("stride_gap", 12)] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.mov(edx, 0x12345678)?;
            a.set_label(&mut again)?;
            a.xor(edx, dword_ptr(esi - 4))?;
            a.xor(edx, ebx)?;
            a.lea(eax, ptr(ebx + 1))?;
            a.xor(edx, eax)?;
            a.mov(eax, dword_ptr(esi))?;
            a.xor(edx, eax)?;
            a.add(esi, step)?;
            a.add(ebx, 2)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.xor(ebp, ebp)?;
            a.ret()
        });
        check_ir(
            name,
            vec![fun(name, code, vec![])],
            32,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.ecx = k as u32 + 1;
                    ctx.cpu.regs.esi = DATA + 4 + k as u32 % 4;
                    ctx.cpu.regs.ebx = u32::MAX - k as u32;
                },
                ..Hooks::none()
            },
            false,
            |ll| assert_eq!(ll.contains("_reduce"), step == 8),
        );
    }
}

// These inputs fit their address bounds and start with the expected TOP
// and control word. Return an invalid exit from the fallback so the oracle
// also detects an accidental handoff to it in either scheduler mode.
fn check_fixed(name: &str, case: Fun, runs: usize, hooks: &Hooks, inspect: impl FnOnce(&str)) {
    check_target(name, [case], runs, hooks, false, false, |ll| {
        inspect(ll);
        let signature = "_windows(ptr %st, ptr %mem, i32 %pc_in) noinline cold {";
        let start = ll.find(signature).unwrap() + signature.len();
        let end = start + ll[start..].find("\n}").unwrap();
        ll.replace_range(start..end, &format!("\n  ret i64 {REFUSED}"));
    });
}

#[test]
fn counted_loop_memory_overlap() {
    // The second pointer starts well above the first. Only the ascending
    // version stays disjoint. With -32 the last trip overwrites half of [eax].
    for (name, stride) in [("apart", 32), ("toward", -32)] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.lea(edx, ptr(eax + 68))?;
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(eax))?;
            a.fadd(qword_ptr(eax + 8))?;
            a.fst(qword_ptr(edx))?;
            a.fadd(qword_ptr(eax))?;
            for j in 1..=3u32 {
                a.fadd(qword_ptr(eax + 8 * j))?;
                a.fst(qword_ptr(edx + 8 * j))?;
            }
            a.fstp(qword_ptr(edx + 32))?;
            a.add(edx, stride)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        check_fixed(
            name,
            fun(name, code, vec![]),
            8,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.eax = DATA;
                    for i in 0..4 {
                        ctx.memory
                            .write::<f64>(DATA + 8 * i, (k as u32 + i + 1) as f64);
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("mul i64 %range"));
                assert_eq!(copies(hot, "range"), usize::from(stride > 0));
                assert_eq!(
                    hot.matches("src = load volatile double").count(),
                    if stride > 0 { 6 } else { 0 }
                );
                assert_eq!(
                    hot.matches("src = load double").count(),
                    if stride > 0 { 4 } else { 6 }
                );
            },
        );
    }
}

#[test]
fn recursive_x87_paths() {
    let (name, code) = case("recursive comparisons with early return", |a| {
        let mut entry = a.create_label();
        let mut done = a.create_label();
        a.set_label(&mut entry)?;
        for i in 0..6u32 {
            a.fld1()?;
            a.fld(dword_ptr(esi + 4 * i))?;
            a.fadd(dword_ptr(esi + 24))?;
            a.fcomp_2(st0, st1)?;
            a.fstp(qword_ptr(edi))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jnp(done)?;
        }
        a.dec(ecx)?;
        a.jz(done)?;
        a.call(entry)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "recursive_x87_paths",
        vec![fun(&name, code, vec![])],
        16,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = 3;
                ctx.cpu.fpu.st_top = if k < 8 { 8 } else { 5 };
                ctx.cpu.fpu.control = if k == 7 { 0x007f } else { 0x027f };
                ctx.memory.write::<f32>(DATA + 24, 0.25);
                for i in 0..6u32 {
                    let value = if i == k as u32 % 8 { 0.5 } else { 1.5 };
                    ctx.memory.write::<f32>(DATA + 4 * i, value);
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("%vst = getelementptr inbounds i8, ptr %st"));
            // Only RET remains after recursion. The returned TOP and
            // control word are never used for another fixed operation.
            assert_eq!(hot.matches("pc_rc = and i32").count(), 1);
            assert!(!hot.contains("empty = icmp eq i32"));
            assert!(!hot.contains("rest = tail call i64 @t_1000_windows"));
            assert!(!hot.contains("call void @x87_slow_"));
        },
    );
}

#[test]
fn primary_loop_with_multiple_calls() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    let (name, code) = case("resume after either call in a loop", |a| {
        let mut again = a.create_label();
        a.mov(ecx, 4)?;
        a.set_label(&mut again)?;
        a.call((CODE + SPAN) as u64)?;
        a.add(ebx, eax)?;
        a.call((CODE + SPAN) as u64)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let callee = case("adjust accumulator", |a| {
        a.add(eax, ecx)?;
        a.ret()
    })
    .1;
    check_ir(
        "primary_loop_with_multiple_calls",
        vec![fun(&name, code, vec![callee])],
        8,
        &Hooks::none(),
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(!hot.contains("switch i32 %pc_in"));
            assert!(hot.contains("tail call i64 @t_1000_windows"));
        },
    );
}

#[test]
fn paired_word_scan() {
    for (signed, inclusive, modified, counted) in [
        (true, true, false, false),
        (true, false, false, false),
        (false, true, false, false),
        (false, false, false, false),
        (true, true, true, false),
        (true, true, false, true),
    ] {
        let (name, code) = case("short-circuit pair of word tests", move |a| {
            let mut head = a.create_label();
            let mut latch = a.create_label();
            let mut hit = a.create_label();
            a.mov(ecx, esi)?;
            a.mov(edx, edi)?;
            a.set_label(&mut head)?;
            a.cmp(dword_ptr(ecx), 0)?;
            a.je(latch)?;
            a.cmp(dword_ptr(edx), 0)?;
            a.jne(hit)?;
            a.set_label(&mut latch)?;
            a.inc(eax)?;
            a.add(ecx, 4)?;
            a.add(edx, 4)?;
            if modified {
                a.inc(ebp)?;
            }
            a.cmp(eax, ebx)?;
            match (signed, inclusive) {
                (true, true) => a.jle(head)?,
                (true, false) => a.jl(head)?,
                (false, true) => a.jbe(head)?,
                (false, false) => a.jb(head)?,
            }
            a.ret()?;
            a.set_label(&mut hit)?;
            a.xor(ebx, ebx)?;
            a.ret()
        });
        let mut f = fun(&name, code, vec![]);
        f.count = counted.then_some(0);
        check_ir(
            "paired_word_scan",
            vec![f],
            384,
            &Hooks {
                prep: &|k, ctx| {
                    // The harness alternates serial and parallel mode.
                    let k = k / 2;
                    let (index, limit) = match k / 16 {
                        0 => (0, 29),
                        1 => (u32::MAX - 10, 20), // crosses signed zero
                        2 => (0x7fff_fff0, 0x8000_0007),
                        3 => (3, 19),
                        4 => (5, 5),
                        6 => (0x8000_0000, 0x7fff_ffff),
                        7 => (0, u32::MAX),
                        9 | 10 => (0, 35), // two vectors followed by a tail
                        _ => (0, 31),
                    };
                    let a = match k / 16 {
                        3 => DATA + 0x1000 - 64,
                        4 => DATA + 0x1000 - 1,
                        5 => DATA + 0x1000 - 67,
                        8 => u32::MAX - 12, // first pointer would wrap inside a vector
                        11 => DATA + 0x1000 - 63, // one byte short of a vector
                        _ => DATA + (k as u32 & 3),
                    };
                    let b = if k / 16 == 5 {
                        u32::MAX - 15 // second pointer wraps inside a vector
                    } else {
                        DATA + 0x100
                    };
                    let hit = k as u32 % 16 + if matches!(k / 16, 9 | 10) { 16 } else { 0 };
                    ctx.cpu.regs.eax = index;
                    ctx.cpu.regs.ebx = limit;
                    ctx.cpu.regs.esi = a;
                    ctx.cpu.regs.edi = b;
                    for i in 0..36 {
                        let left = match k / 16 {
                            8 => false,
                            10 => i == hit, // first vector empty
                            _ => i == hit || i % 3 == 1,
                        };
                        // Even an inclusive maximum bound terminates on a hit.
                        let right = i >= hit && (k / 16 >= 6 || hit != 15);
                        ctx.memory.write::<u32>(
                            a.wrapping_add(4 * i),
                            if left { 0x8000_0000 } else { 0 },
                        );
                        ctx.memory
                            .write::<u32>(b.wrapping_add(4 * i), u32::from(right));
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let vector = !modified && !counted;
                assert_eq!(
                    ll.contains("load <16 x i32>"),
                    vector,
                    "{name}: {signed} {inclusive}"
                );
                assert_eq!(sites(ll).iter().any(|s| s.kind == "words"), vector);
                assert_eq!(ll.contains("call i32 @llvm.cttz.i32"), vector);
            },
        );
    }
}

#[test]
fn zero_byte_scan() {
    let (name, code) = case("find NUL and preserve the high bytes of ecx", |a| {
        let mut again = a.create_label();
        a.mov(eax, esi)?;
        a.set_label(&mut again)?;
        a.mov(cl, byte_ptr(eax))?;
        a.inc(eax)?;
        a.test(cl, cl)?;
        a.jnz(again)?;
        a.sub(eax, esi)?;
        a.ret()
    });
    check_ir(
        "zero_byte_scan",
        vec![fun(&name, code, vec![])],
        64,
        &Hooks {
            prep: &|k, ctx| {
                let start = DATA + (k % 16) as u32;
                ctx.cpu.regs.esi = start;
                ctx.cpu.regs.ecx = 0xdeadbeef;
                let len = [0, 1, 17, 79][k / 16];
                for i in DATA..start {
                    ctx.memory.write::<u8>(i, 0);
                }
                for i in 0..len {
                    ctx.memory.write::<u8>(start + i, (i + 128) as u8);
                }
                ctx.memory.write::<u8>(start + len, 0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("call i32 @llvm.cttz.i32"), "{ll}");
            assert!(ll.contains("load <16 x i8>"));
        },
    );
}

#[test]
fn scan_with_counter() {
    let (name, code) = case("scan has a live loop-carried count", |a| {
        let mut again = a.create_label();
        a.mov(eax, esi)?;
        a.set_label(&mut again)?;
        a.mov(cl, byte_ptr(eax))?;
        a.inc(eax)?;
        a.inc(ebx)?;
        a.test(cl, cl)?;
        a.jnz(again)?;
        a.sub(eax, esi)?;
        a.ret()
    });
    check_ir(
        "scan_with_counter",
        vec![fun(&name, code, vec![])],
        2,
        &Hooks {
            prep: &|_, ctx| {
                ctx.memory.write::<u32>(DATA, 0x0003_0201);
            },
            ..Hooks::none()
        },
        false,
        |ll| assert!(!ll.contains("@llvm.cttz.i32")),
    );
}

#[test]
fn zero_byte_copy() {
    let (name, code) = case(
        "copy through the first NUL with a fixed displacement",
        |a| {
            let mut again = a.create_label();
            a.mov(eax, esi)?;
            a.mov(edx, edi)?;
            a.sub(edx, eax)?;
            a.set_label(&mut again)?;
            a.mov(cl, byte_ptr(eax))?;
            a.mov(byte_ptr(edx + eax), cl)?;
            a.inc(eax)?;
            a.test(cl, cl)?;
            a.jnz(again)?;
            a.sub(eax, esi)?;
            a.ret()
        },
    );
    check_ir(
        "zero_byte_copy",
        vec![fun(&name, code, vec![])],
        64,
        &Hooks {
            prep: &|k, ctx| {
                let src = DATA + 64 + (k % 16) as u32;
                let (dst, len) = match k / 16 {
                    0 => (DATA + 256, 64 + (k % 16) as u32),
                    1 => (src - 3, 47),
                    2 => (src, 38),
                    _ => (src + 15, 12),
                };
                ctx.cpu.regs.esi = src;
                ctx.cpu.regs.edi = dst;
                ctx.cpu.regs.ecx = 0xdeadbeef;
                for i in 0..len {
                    ctx.memory.write::<u8>(src + i, (i + 128) as u8);
                }
                ctx.memory.write::<u8>(src + len, 0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("store <16 x i8>"));
            let sites = crate::tests_tcexec_parallel::sites(ll);
            assert_eq!(sites.iter().filter(|s| s.kind == "copy").count(), 1);
            assert!(!ll.contains("@llvm.cttz.i32"));
        },
    );
}

#[test]
fn counted_loop_single_base() {
    // The last trip can wrap the base but still address valid memory
    // through its positive displacement. Resume at the first guest trip.
    let (name, code) = case("single affine base in a long loop", |a| {
        let mut again = a.create_label();
        a.fld1()?;
        a.mov(ecx, 16)?;
        a.set_label(&mut again)?;
        for j in 0..6u32 {
            a.fadd(qword_ptr(eax + 0x2000 + 8 * j))?;
        }
        a.sub(eax, 0x100)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    check_ir(
        "counted_loop_single_base",
        vec![fun(&name, code, vec![])],
        2,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                let start = [DATA, 0xe00][k];
                ctx.cpu.regs.eax = start;
                for i in 0..16 {
                    for j in 0..6 {
                        ctx.memory
                            .write::<f64>(start + 0x2000 - i * 0x100 + j * 8, (i + j) as f64);
                    }
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("mul i64 %range"));
            assert!(!hot.contains("_base0fits"));
        },
    );
}

#[test]
fn counted_byte_loop() {
    let (name, code) = case("counted read-only byte walk with a remainder", |a| {
        let mut again = a.create_label();
        a.fld1()?;
        a.mov(ecx, 19)?;
        a.set_label(&mut again)?;
        for j in 0..6u32 {
            a.movzx(edx, byte_ptr(eax + j))?;
            a.add(edi, edx)?;
        }
        a.add(eax, 6)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fadd(qword_ptr(esi))?;
        a.ret()
    });
    check_ir(
        "counted_byte_loop",
        vec![fun(&name, code, vec![])],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.eax = DATA;
                ctx.cpu.regs.esi = DATA + 128;
                for i in 0..114 {
                    ctx.memory.write::<u8>(DATA + i, (i * 3) as u8);
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| assert!(ll.contains("!llvm.loop !10")),
    );
}

#[test]
fn counted_byte_product() {
    for variant in 0..6 {
        let bytes = if variant == 1 { 7 } else { 6 };
        let off = if variant == 1 { 0x100000u32 } else { 0 };
        let (name, code) = case("counted byte products and live carry", move |a| {
            let mut again = a.create_label();
            a.fld1()?;
            a.mov(ecx, 19)?;
            a.set_label(&mut again)?;
            for i in 0..bytes {
                if variant == 4 {
                    a.movsx(edx, byte_ptr(eax + i))?;
                } else {
                    let j = if variant == 5 { bytes - 1 - i } else { i };
                    a.movzx(edx, byte_ptr(eax + (off + j)))?;
                }
                if variant == 2 && i == 1 {
                    a.and(edi, edx)?;
                } else {
                    a.xor(edi, edx)?;
                }
                if variant == 3 && i == 3 {
                    a.imul_2(edi, ebx)?;
                } else {
                    a.imul_3(edi, edi, [31, -61, 65539, 17][(i % 4) as usize])?;
                }
            }
            a.lea(eax, ptr(eax + bytes))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fadd(qword_ptr(esi))?;
            a.ret()
        });
        check_ir(
            "counted_byte_product",
            vec![fun(&name, code, vec![])],
            64,
            &Hooks {
                prep: &|k, ctx| {
                    let total = 19 * bytes;
                    let base = match k % 4 {
                        0 => DATA,
                        1 => DATA + 7,
                        2 => DATA - 3,
                        _ => (1 << 20) - total, // last byte of guest memory
                    };
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = if k % 13 == 0 { 0x007f } else { 0x027f };
                    ctx.cpu.flags = runtime::Flags::OF | runtime::Flags::CF | runtime::Flags::DF;
                    ctx.cpu.regs.esi = DATA + 256;
                    ctx.cpu.regs.eax = base.wrapping_sub(off);
                    ctx.cpu.regs.edi = [u32::MAX, 0, 1, 0x8000_0000][(k / 3) % 4];
                    for i in 0..total {
                        let v = match k / 4 {
                            0 => 0,
                            1 => 255,
                            2 => 1 + (i.wrapping_mul(171) % 255) as u8,
                            3 => u8::from(i == 0 || i == total - 1),
                            n if i / bytes % 3 == 0 && i % bytes == n as u32 % bytes => 0x80,
                            _ => 0,
                        };
                        ctx.memory.write::<u8>(base + i, v);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (hot, ordinary) = ll.split_once("define internal").unwrap();
                assert_eq!(
                    hot.contains("_zero_bytes"),
                    variant < 2 || variant == 5,
                    "variant {variant}"
                );
                assert!(!ordinary.contains("_zero_bytes"));
                assert_eq!(hot.contains("word = bitcast <4 x i8>"), variant < 2);
                assert_eq!(hot.matches(" = load i8, ptr ").count(), bytes as usize);
            },
        );
    }
}

#[test]
fn primary_wrapper_stack_offsets() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    let (name, code) = case("stack stores and loads on both sides of esp", |a| {
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.mov(eax, dword_ptr(esp + 16))?;
        a.mov(ecx, dword_ptr(esp + 20))?;
        a.mov(edx, dword_ptr(esp + 24))?;
        a.push(eax)?;
        a.push(edx)?;
        a.call((CODE + SPAN) as u64)?;
        a.add(esp, 8)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.ret()
    });
    let callee = case("read arguments", |a| {
        a.add(ecx, dword_ptr(esp + 4))?;
        a.add(ecx, dword_ptr(esp + 8))?;
        a.ret()
    })
    .1;
    check_ir(
        "primary_wrapper_stack_offsets",
        vec![fun(&name, code, vec![callee])],
        8,
        &Hooks::none(),
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("_base6fits"));
            assert!(hot.contains("tail call i64 @t_1000_windows"));
        },
    );
}

#[test]
fn counted_loop_invariant_spill() {
    // Cover both sides of the envelope, including one-byte overlaps at
    // the first store and at the final store of the last trip.
    for (name, moving, clobber) in [
        ("fixed_spill", false, false),
        ("moving_spill", true, false),
        ("changed_spill", false, true),
    ] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 16)?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(edi + 8))?;
            a.fadd(qword_ptr(eax + 8))?;
            a.fst(qword_ptr(eax))?;
            a.fadd(qword_ptr(edi + 8))?;
            a.fadd(qword_ptr(eax + 8))?;
            if clobber {
                a.fst(qword_ptr(edi + 8))?;
            }
            a.fstp(qword_ptr(eax + 16))?;
            a.fld(qword_ptr(edi + 8))?;
            a.fstp(qword_ptr(eax + 8))?;
            if moving {
                a.add(edi, 1)?;
            }
            a.add(eax, 24)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let offsets = [-8, -7, 0, 16, 376, 383, 384];
        check_fixed(
            name,
            fun(name, code, vec![]),
            2 * offsets.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.eax = DATA + 32;
                    ctx.cpu.regs.edi = (DATA + 24).wrapping_add_signed(offsets[k / 2]);
                    for i in 0..60 {
                        ctx.memory.write::<f64>(DATA + i * 8, (i + 1) as f64);
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                let guarded = !moving && !clobber;
                assert_eq!(hot.contains("_apart = icmp uge"), guarded);
                // Even without spill reuse, the second [eax+8] load was
                // forwarded on the serial path.
                assert_eq!(copies(hot, "range"), 1);
                assert_eq!(hot.matches("src = load volatile double").count(), 5);
                assert_eq!(
                    hot.matches("src = load double").count(),
                    if guarded { 2 } else { 4 }
                );
            },
        );
    }
}

#[test]
fn counted_x87_scalar_load() {
    for (name, single, moving, clobber) in [
        ("scalar_f32", true, false, false),
        ("scalar_f64", false, false, false),
        ("moving_scalar", false, true, false),
        ("changed_scalar", true, false, true),
    ] {
        let size = if single { 4 } else { 8 };
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            for j in 0..4i32 {
                if single {
                    a.fld(dword_ptr(ebx + 16))?;
                    a.fmul(dword_ptr(esi + 4 * j))?;
                    a.fadd(dword_ptr(edi + 4 * j))?;
                    a.fstp(dword_ptr(edi + 4 * j))?;
                } else {
                    a.fld(qword_ptr(ebx + 16))?;
                    a.fmul(qword_ptr(esi + 8 * j))?;
                    a.fadd(qword_ptr(edi + 8 * j))?;
                    a.fstp(qword_ptr(edi + 8 * j))?;
                }
                if clobber && j == 1 {
                    a.mov(dword_ptr(ebx + 16), 0x40000000)?;
                }
            }
            if moving {
                a.add(ebx, size)?;
            }
            a.add(esi, 4 * size)?;
            a.add(edi, 4 * size)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        // Include a one-byte overlap on either end, an exact alias in
        // a later iteration and disjoint intervals on both sides.
        let offsets = [-size, 1 - size, 0, 4 * size, 12 * size - 1, 12 * size];
        check_fixed(
            name,
            fun(name, code, vec![]),
            2 * offsets.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.ebx = (DATA + 0xf0).wrapping_add_signed(offsets[k / 2]);
                    for j in 0..64 {
                        if single {
                            ctx.memory.write::<f32>(DATA + 8 * j, 2.0);
                            ctx.memory.write::<f32>(DATA + 8 * j + 4, 1.0);
                        } else {
                            ctx.memory.write::<f64>(DATA + 8 * j, 2.0);
                        }
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("_held = load"), !moving && !clobber);
                assert_eq!(copies(hot, "range"), usize::from(!moving && !clobber));
            },
        );
    }
}

#[test]
fn counted_x87_scalar_store() {
    for (name, single, reread) in [
        ("reduce_f32", true, false),
        ("reduce_f64", false, false),
        ("observed_store", false, true),
    ] {
        let size = if single { 4 } else { 8 };
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            if single {
                a.fld(dword_ptr(ebx + 16))?;
            } else {
                a.fld(qword_ptr(ebx + 16))?;
            }
            for j in 0..4i32 {
                if single {
                    a.fld(dword_ptr(esi + 4 * j))?;
                    a.fmul(dword_ptr(edi + 4 * j))?;
                    a.faddp(st1, st0)?;
                    a.fst(dword_ptr(ebx + 16))?;
                } else {
                    a.fld(qword_ptr(esi + 8 * j))?;
                    a.fmul(qword_ptr(edi + 8 * j))?;
                    a.faddp(st1, st0)?;
                    a.fst(qword_ptr(ebx + 16))?;
                }
                if reread && j == 1 {
                    a.fadd(qword_ptr(ebx + 16))?;
                }
            }
            a.fstp(st0)?;
            a.add(esi, 4 * size)?;
            a.add(edi, 4 * size)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        // Alias either stream, including one byte in its final element.
        // Each shape runs with and without the scheduler guard.
        let offsets = [
            size,
            12 * size - 1,
            12 * size,
            0x100 - size,
            0x101 - size,
            0x100 + 3 * size,
            0x100 + 12 * size - 1,
            0x100 + 12 * size,
        ];
        check_fixed(
            name,
            fun(name, code, vec![]),
            2 * offsets.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.ebx = DATA + offsets[k / 2] as u32 - 16;
                    for j in 0..64 {
                        if single {
                            ctx.memory.write::<f32>(DATA + 8 * j, 0.3);
                            ctx.memory.write::<f32>(DATA + 8 * j + 4, 1.0);
                        } else {
                            ctx.memory.write::<f64>(DATA + 8 * j, 0.3);
                        }
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(copies(hot, "range"), usize::from(!reread));
                assert_eq!(
                    hot.matches("apart = icmp ugt i64").count(),
                    if reread { 0 } else { 2 }
                );
                assert!(!hot.contains("_held = load"));
                let stores = hot
                    .lines()
                    .filter(|l| l.trim_start().starts_with("store ") && l.contains("!tbaa !4"))
                    .count();
                let ordinary = hot.matches("store volatile ").count();
                assert_eq!(ordinary, if reread { 0 } else { 4 });
                assert_eq!(stores - ordinary, if reread { 4 } else { 1 });
            },
        );
    }
}

#[test]
fn counted_x87_unrolled_inputs() {
    for (name, derived, observed) in [
        ("packed_f64", false, false),
        ("derived_f32", true, false),
        ("prior_output", false, true),
    ] {
        let size = if derived { 4 } else { 8 };
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            for j in 0..4i32 {
                if derived {
                    a.fld(dword_ptr(ebx))?;
                    if j == 1 {
                        a.fmul(dword_ptr(edi + edx + 4))?;
                    } else {
                        a.fmul(dword_ptr(esi + 4 * j))?;
                    }
                    a.fadd(dword_ptr(edi + 4 * j))?;
                    a.fstp(dword_ptr(edi + 4 * j))?;
                } else {
                    a.fld(qword_ptr(ebx))?;
                    a.fmul(qword_ptr(esi + 8 * j))?;
                    let k = if observed && j == 1 { 0 } else { j };
                    a.fadd(qword_ptr(edi + 8 * k))?;
                    a.fstp(qword_ptr(edi + 8 * j))?;
                }
            }
            a.add(esi, 4 * size)?;
            a.add(edi, 4 * size)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        // Disjoint, one byte of overlap at either end, a cascading
        // overlap within a trip and between trips, and a wrong index.
        let delta = [128, 1 - 4 * size, 4 * size - 1, size, 4 * size, 128];
        check_fixed(
            name,
            fun(name, code, vec![]),
            2 * delta.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.esi = DATA + 0x60;
                    ctx.cpu.regs.edi = ctx.cpu.regs.esi.wrapping_add_signed(delta[k / 2]);
                    ctx.cpu.regs.edx = ctx.cpu.regs.esi.wrapping_sub(ctx.cpu.regs.edi)
                        + if k / 2 + 1 == delta.len() { 4 } else { 0 };
                    ctx.cpu.regs.ebx = DATA + 0x18;
                    for j in 0..64 {
                        if derived {
                            ctx.memory.write::<f32>(DATA + 8 * j, 1.25);
                            ctx.memory.write::<f32>(DATA + 8 * j + 4, 2.0);
                        } else {
                            ctx.memory.write::<f64>(DATA + 8 * j, 1.25 + j as f64);
                        }
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("_group = and i1"), !observed);
                assert_eq!(hot.contains("_related = and i1"), derived);
                assert_eq!(hot.matches("load volatile ").count(), 12);
                assert_eq!(hot.matches("store volatile ").count(), 4);
            },
        );
    }
}

#[test]
fn fixed_stack_frame() {
    use crate::tests_tcexec_fns::{CODE, SPAN, STACK};
    for (name, split, call, start, slots) in [
        ("affine_frame", false, false, 5, 5),
        ("single_slot", false, false, 5, 1),
        ("small_prologue", false, false, 1, 5),
        ("different_esp", true, false, 5, 5),
        ("callee_pops", false, true, 5, 5),
    ] {
        let (_, body) = case(name, move |a| {
            let mut again = a.create_label();
            a.fld1()?;
            for i in 0..start {
                a.fadd(qword_ptr(esp + 0x4000 + i * 8))?;
            }
            a.fstp(qword_ptr(edi))?;
            if call {
                a.call((CODE + SPAN) as u64)?;
            }
            a.sub(esp, 0x2000)?;
            a.mov(ecx, 2)?;
            a.test(eax, eax)?;
            a.jz(again)?;
            if split {
                a.add(esp, 8)?;
            } else {
                a.inc(esi)?;
            }
            a.set_label(&mut again)?;
            a.fld1()?;
            for i in 0..slots {
                a.fadd(qword_ptr(esp + 0x6000 + i * 8))?;
            }
            a.fstp(qword_ptr(edi + 8))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.mov(esp, ebx)?;
            a.ret()
        });
        let callees = if call {
            vec![case("pop one argument", |a| a.ret_1(8)).1]
        } else {
            vec![]
        };
        check_ir(
            name,
            vec![fun(name, body, callees)],
            8,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x027f, 0x007f][k / 4];
                    ctx.cpu.regs.eax = (k % 2) as u32;
                    ctx.cpu.regs.ebx = STACK;
                    // The lower base wraps during SUB ESP. All guest
                    // addresses, including the return slots, remain valid.
                    ctx.cpu.regs.esp = [0x6000, 0x1000][k / 2 % 2];
                    for j in 0..6u32 {
                        let address = ctx.cpu.regs.esp + 0x4000 + j * 8;
                        ctx.memory.write::<f64>(address, j as f64 + 0.5);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (hot, slow) = ll
                    .split_once("define internal i64 @t_1000_windows")
                    .unwrap();
                assert!(hot.contains("%primary = icmp eq i32 %pc_in"));
                assert!(slow.contains("switch i32 %pc_in"));
                assert!(!slow.contains("_base6fits"));
                assert_eq!(
                    hot.matches("_base6fits = icmp").count(),
                    if split || call { 2 } else { 1 },
                    "{name}"
                );
                assert_eq!(
                    hot.contains("getelementptr i8, ptr %b0_base6, i64 -8192"),
                    !split && !call
                );
            },
        );
    }
}

#[test]
fn inherited_stack_and_double_pair() {
    for extra in [false, true] {
        let (name, body) = case("repeated double pair with a saved frame", move |a| {
            let mut again = a.create_label();
            a.sub(esp, 40)?;
            a.fld1()?;
            for i in 0..4 {
                a.fst(qword_ptr(esp + 8 * i))?;
            }
            a.fstp(qword_ptr(esp + 32))?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(esi))?;
            a.fadd(qword_ptr(esi + 8))?;
            a.fstp(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fsub(qword_ptr(esi))?;
            if extra {
                a.fadd(qword_ptr(esi + 4))?;
            }
            a.fadd(qword_ptr(esp + 8))?;
            a.fstp(qword_ptr(esi + 8))?;
            a.add(esi, edx)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.add(esp, 40)?;
            a.ret()
        });
        check_fixed(
            "inherited_stack_and_double_pair",
            fun(&name, body, vec![]),
            6,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + (k / 3) as u32;
                    ctx.cpu.regs.edx = [0, 8, 16][k % 3];
                    ctx.cpu.regs.ecx = 3;
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    for i in 0..6 {
                        ctx.memory
                            .write::<f64>(ctx.cpu.regs.esi + 8 * i, f64::from(i));
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("_base6low"));
                assert_eq!(hot.contains("_base4low"), extra);
            },
        );
    }
}

#[test]
fn inherited_stack_and_absolute() {
    use crate::tests_tcexec_fns::STACK;
    let (name, body) = case("inherited ESP guard with aliasing constants", |a| {
        let mut again = a.create_label();
        a.mov(ecx, 6)?;
        a.mov(eax, dword_ptr(esp))?;
        a.add(esp, 8)?;
        a.test(ebp, ebp)?;
        a.jz(again)?;
        a.inc(esi)?;
        a.set_label(&mut again)?;
        a.fld1()?;
        for j in 0..4u32 {
            a.fadd(qword_ptr(DATA + 32))?;
            a.fst(qword_ptr(esp + 8 * j))?;
        }
        a.fstp(qword_ptr(esp + 32))?;
        a.sub(ecx, 2)?;
        a.jnz(again)?;
        a.mov(esp, ebx)?;
        a.ret()
    });
    // The first store may cover all or only the last byte of the
    // absolute operand. Neither arm may leave the Fixed function.
    let offsets = [0, 8, 24, 31, 32, 40, 48, 56];
    check_fixed(
        "inherited_stack_and_absolute",
        fun(&name, body, vec![]),
        2 * offsets.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.ebx = STACK;
                ctx.cpu.regs.ebp = (k / 2 % 2) as u32;
                ctx.cpu.regs.esp = DATA + offsets[k / 2];
                for j in 0..16 {
                    ctx.memory.write::<f64>(DATA + 8 * j, 0.5 + j as f64);
                }
            },
            ..Hooks::none()
        },
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains(&format!("_base6low, {}", DATA + 40)));
            assert!(hot.contains("_separate = and i1"));
            assert!(hot.contains("!alias.scope") && hot.contains("!noalias"));
            // Parallel guests make each of the loop's accesses: four FADD m64, four FST and one FSTP.
            let ordered = crate::tests_tcexec_parallel::accesses(hot, "frame");
            assert_eq!(ordered, [(4, 5)], "{hot}");
            assert!(
                hot.lines()
                    .filter(|l| l.contains("volatile "))
                    .all(|l| !l.contains("!alias.scope") && !l.contains("!noalias"))
            );
        },
    );
}

#[test]
fn stationary_record_and_globals() {
    // The 24-byte record can fit in the gap between two globals. Exercise
    // both exactly adjacent and one-byte overlapping records in both modes.
    for moving in [false, true] {
        let (name, body) = case("record updates", move |a| {
            let mut again = a.create_label();
            a.xor(ecx, ecx)?;
            a.set_label(&mut again)?;
            for (disp, global) in [(-8, 32), (0, 88), (8, 32)] {
                a.fld(qword_ptr(eax + disp))?;
                a.fadd(qword_ptr(DATA + global))?;
                a.fstp(qword_ptr(eax + disp))?;
            }
            if moving {
                a.inc(eax)?;
            }
            a.inc(ecx)?;
            a.cmp(ecx, 5)?;
            a.jl(again)?;
            a.ret()
        });
        let offsets = [16, 17, 32, 47, 48, 56, 72, 73, 96, 103, 104];
        check_fixed(
            "stationary_record_and_globals",
            fun(&name, body, vec![]),
            2 * offsets.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.eax = DATA + offsets[k / 2];
                    for i in 0..16 {
                        ctx.memory.write::<f64>(DATA + i * 8, 0.3 + i as f64);
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(copies(hot, "range"), usize::from(!moving));
                if !moving {
                    assert!(hot.contains("_gap1apart"));
                    assert!(hot.contains("_low, 4294967272"));
                    assert!(hot.contains("!alias.scope"));
                    assert!(hot.contains("!noalias"));
                    assert!(hot.contains("store volatile double"));
                }
            },
        );
    }
}

#[test]
fn stationary_record_and_double_stream() {
    // The input can be on either side of the record, exactly adjacent,
    // or overlap a previous iteration's updated field by one byte.
    for moving_limit in [false, true] {
        let (name, body) = case("stream into record", move |a| {
            let mut again = a.create_label();
            a.mov(edx, eax)?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(edx))?;
            for offset in [-8, 0] {
                a.fadd(qword_ptr(ebx + offset))?;
                a.fst(qword_ptr(ebx + offset))?;
            }
            a.fadd(qword_ptr(ebx + 8))?;
            a.fstp(qword_ptr(ebx + 8))?;
            a.add(edx, 8)?;
            if moving_limit {
                a.add(ecx, 4)?;
            }
            a.cmp(edx, ecx)?;
            a.jne(again)?;
            a.ret()
        });
        let offsets = [0, 40, 41, 47, 48, 64, 65, 80, 87, 88, 96];
        check_fixed(
            "stationary_record_and_double_stream",
            fun(&name, body, vec![]),
            2 * offsets.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.ebx = DATA + 72;
                    ctx.cpu.regs.eax = DATA + offsets[k / 2];
                    ctx.cpu.regs.ecx = ctx.cpu.regs.eax + 24;
                    for i in 0..18 {
                        ctx.memory.write::<f64>(DATA + i * 8, 0.25 + i as f64);
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(copies(hot, "range"), usize::from(!moving_limit));
                if !moving_limit {
                    assert!(hot.contains("_forward = icmp ult i32"));
                    assert!(hot.contains("_tail = and i32"));
                    assert!(hot.contains("_before = icmp ule i32"));
                    assert!(hot.contains("_after = icmp ugt i32"));
                    assert!(hot.contains("!alias.scope"));
                    assert!(hot.contains("!noalias"));
                    assert!(hot.contains("store volatile double"));
                }
            },
        );
    }
}

#[test]
fn counted_loop_stack_and_absolute() {
    // Install a temporary stack in the compared data window. The last
    // absolute store and first ESP load can overlap by a single byte.
    let (name, body) = case("aliasing global and stack accumulators", |a| {
        let mut again = a.create_label();
        a.mov(ebp, esp)?;
        a.mov(esp, eax)?;
        a.mov(ecx, 16)?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(esp))?;
        a.fadd(qword_ptr(esp))?;
        a.fadd(qword_ptr(DATA + 32))?;
        a.fst(qword_ptr(DATA + 40))?;
        a.fadd(qword_ptr(esp + 8))?;
        a.fst(qword_ptr(esp + 16))?;
        a.fadd(qword_ptr(esp))?;
        a.fstp(qword_ptr(esp + 8))?;
        a.mov(edx, dword_ptr(DATA + 40))?;
        a.mov(dword_ptr(esp + 24), edx)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.mov(esp, ebp)?;
        a.ret()
    });
    let offsets = [0, 16, 32, 40, 47, 48, 57, 80];
    check_fixed(
        "counted_loop_stack_and_absolute",
        fun(&name, body, vec![]),
        2 * offsets.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.eax = DATA + offsets[k / 2];
                for i in 0..16 {
                    ctx.memory.write::<f64>(DATA + 8 * i, 0.5 + i as f64);
                }
            },
            ..Hooks::none()
        },
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(copies(hot, "range"), 1);
            assert!(hot.contains(&format!("_low, {}", DATA + 48)));
            assert!(hot.contains("_end, 4294967264"));
            assert!(hot.contains("call void @llvm.experimental.noalias.scope.decl("));
            for op in ["load double", "store double", "load i32"] {
                assert!(
                    hot.lines()
                        .any(|l| l.contains(op) && l.contains("!alias.scope"))
                );
            }
            for op in ["load double", "store double", "store i32"] {
                assert!(
                    hot.lines()
                        .any(|l| l.contains(op) && l.contains("!noalias"))
                );
            }
            assert!(
                hot.lines()
                    .filter(|l| l.contains("volatile "))
                    .all(|l| { !l.contains("!alias.scope") && !l.contains("!noalias") })
            );
        },
    );
}

#[test]
fn counted_x87_dot_product() {
    for spill in [false, true] {
        let (name, body) = case(
            "ordered dot product with wrapping displacements",
            move |a| {
                let mut again = a.create_label();
                a.fldz()?;
                a.set_label(&mut again)?;
                a.fld(qword_ptr(esi + 0x100000))?;
                a.add(esi, 8)?;
                a.fmul(qword_ptr(ebx))?;
                a.add(ebx, 8)?;
                a.dec(ecx)?;
                a.faddp(st1, st0)?;
                if spill {
                    a.fst(qword_ptr(edi))?;
                }
                a.jnz(again)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            },
        );
        check_ir(
            "counted_x87_dot_product",
            vec![fun(&name, body, vec![])],
            96,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    ctx.cpu.fpu.st_top = if i % 13 == 0 { 6 } else { 8 };
                    ctx.cpu.fpu.control = if i % 17 == 0 { 0x007f } else { 0x027f };
                    ctx.cpu.regs.esi = DATA.wrapping_sub(0x100000);
                    ctx.cpu.regs.ebx = DATA + [0, 8, 160][i % 3];
                    ctx.cpu.regs.edi = DATA + [32, 224, 352][(i / 3) % 3];
                    let n = 1 + (i % 17) as u32;
                    ctx.cpu.regs.ecx = n;
                    for j in 0..40 {
                        let value = match j % 5 {
                            0 => 2f64.powi(52),
                            1 => 0.25,
                            2 => -2f64.powi(52),
                            3 => -0.0,
                            _ => 3.75,
                        };
                        ctx.memory.write::<f64>(DATA + j * 8, value);
                    }
                    if i >= 32 {
                        ctx.memory
                            .write::<u64>(DATA + (n - 1) * 8, 0x7ff0_0000_0000_0055);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (hot, cold) = ll.split_once("define internal").unwrap();
                let addition = hot.lines().find(|l| l.contains(" = fadd double ")).unwrap();
                assert_eq!(addition.contains("quiet"), !spill, "{addition}");
                assert_eq!(hot.contains("!llvm.loop !10"), !spill);
                assert!(!cold.contains("!llvm.loop !10"));
            },
        );
    }
}

#[test]
fn append_growth_hint() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    // A different stride disqualifies an otherwise identical shared call.
    for (name, step, left, right, shifts) in [
        ("append_element", 8, 0, 0, (false, false)),
        ("strided_store", 12, 3, 3, (false, false)),
        ("signed_counts", 8, 3, 3, (false, false)),
        ("unsigned_counts", 8, 31, 31, (true, true)),
        ("different_shifts", 8, 3, 2, (false, false)),
        ("mixed_shifts", 8, 3, 3, (true, false)),
    ] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            let mut grow = a.create_label();
            let mut join = a.create_label();
            a.mov(ecx, 5)?;
            a.fld1()?;
            a.fstp(qword_ptr(DATA + 8))?;
            a.set_label(&mut again)?;
            a.fild(dword_ptr(DATA))?;
            a.fstp(qword_ptr(DATA + 16))?;
            a.test(edi, edi)?;
            a.je(grow)?;
            if left == 0 {
                a.cmp(esi, edx)?;
            } else {
                a.mov(eax, dword_ptr(DATA + 40))?;
                a.mov(ebx, edx)?;
                if shifts.0 {
                    a.shr(eax, left)?;
                } else {
                    a.sar(eax, left)?;
                }
                if shifts.1 {
                    a.shr(ebx, right)?;
                } else {
                    a.sar(ebx, right)?;
                }
                a.cmp(eax, ebx)?;
            }
            a.jae(grow)?;
            a.fld(qword_ptr(DATA + 16))?;
            a.fstp(qword_ptr(esi))?;
            a.add(esi, step)?;
            a.mov(dword_ptr(DATA + 24), esi)?;
            a.jmp(join)?;
            a.set_label(&mut grow)?;
            a.call((CODE + SPAN) as u64)?;
            a.mov(esi, dword_ptr(DATA + 24))?;
            a.set_label(&mut join)?;
            a.inc(dword_ptr(DATA))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let callee = case("expand capacity", |a| {
            // Keep the incoming flags observable on both failure edges.
            a.pushfd()?;
            a.pop(dword_ptr(DATA + 32))?;
            a.mov(edi, DATA + 64)?;
            a.mov(edx, DATA + 256)?;
            a.ret()
        })
        .1;
        check_ir(
            name,
            vec![fun(name, code, vec![callee])],
            16,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = if k < 4 { 8 } else { 6 };
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.flags = runtime::Flags::CF | runtime::Flags::DF;
                    ctx.cpu.regs.edi = if k % 4 == 0 { 0 } else { DATA + 64 };
                    ctx.cpu.regs.esi = DATA + 64;
                    if left == 0 {
                        ctx.cpu.regs.edx = DATA + [256, 64, 80, 63][k % 4];
                    } else {
                        let (a, b) = [
                            (0, 0),
                            (0, 7),
                            (7, 8),
                            (8, 7),
                            (0, u32::MAX),
                            (u32::MAX, 0),
                            (0x7fff_ffff, 0x8000_0000),
                            (0x8000_0000, 0x7fff_ffff),
                        ][k % 8];
                        ctx.memory.write::<u32>(DATA + 40, a);
                        ctx.cpu.regs.edx = b;
                    }
                    ctx.memory.write::<u32>(DATA, 25);
                    ctx.memory.write::<u32>(DATA + 24, DATA + 64);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(
                    ll.matches(", !prof !18").count(),
                    if step == 8 { 2 } else { 0 }
                );
                assert_eq!(ll.contains("!18 = "), step == 8);
                assert_eq!(ll.contains("_keep = and i32"), step == 8);
                assert_eq!(
                    ll.contains("span = or i32"),
                    step == 8 && left > 0 && left == right && shifts.0 == shifts.1
                );
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn counted_x87_scalar_add_store() {
    use crate::tests_tcexec_fns::{CODE, lower_leaf};
    let make = || {
        case("add to an unrolled reduction before its last store", |a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            for j in 0..4i32 {
                a.fld(qword_ptr(esi + 0x100000 + 8 * j))?;
                a.fmul(qword_ptr(edi + 8 * j))?;
                match j {
                    0 => a.fadd(qword_ptr(ebx))?,
                    3 => a.fadd_2(st0, st1)?,
                    _ => a.faddp(st1, st0)?,
                }
                if j == 3 {
                    a.fstp(qword_ptr(ebx))?;
                } else {
                    a.fst(qword_ptr(ebx))?;
                }
            }
            a.fstp(st0)?;
            a.add(esi, 32)?;
            a.add(edi, 32)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        })
    };
    let region = lower_leaf(CODE, make().1);
    let (portable, host) = crate::llvm::module_tc_linked(
        &region,
        &[(CODE, &region)].into(),
        &|_| None,
        false,
        &Default::default(),
    );
    assert!(host.unwrap().contains("asm \"addsd"));
    assert!(!portable.contains("asm \"addsd"));
    for native in [false, true] {
        let (name, code) = make();
        check_target(
            "counted_x87_scalar_add_store",
            [fun(&name, code, vec![])],
            96,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    ctx.cpu.fpu.st_top = if i == 1 { 6 } else { 8 };
                    ctx.cpu.fpu.control = if i == 2 { 0x007f } else { 0x027f };
                    ctx.cpu.regs.esi = DATA.wrapping_sub(0x100000);
                    ctx.cpu.regs.ebx = DATA + [128, 384, 40, 95, 264, 352][i % 6];
                    for j in 0..64 {
                        ctx.memory
                            .write::<f64>(DATA + 8 * j, (j as f64 + 1.0) * 0.125);
                    }
                    let bits = [
                        0x7ff0_0000_0000_1234u64,
                        0xfff8_0000_0000_0111,
                        (-0.0f64).to_bits(),
                        1,
                    ];
                    let v = bits[i / 12];
                    let pos = if (i / 6) % 2 == 0 { 10 } else { 11 };
                    ctx.memory.write::<u64>(DATA + 8 * pos, v);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let (hot, cold) = ll.split_once("define internal").unwrap();
                assert_eq!(copies(hot, "range"), 1);
                assert_eq!(hot.matches("asm \"addsd").count(), usize::from(native));
                assert!(!cold.contains("asm \"addsd"));
            },
        );
    }
}

#[test]
fn spilled_matrix_rows() {
    use crate::tests_tcexec_fns::STACK;
    for (shift, missing, overwrite, exact) in [
        (-8i32, false, false, false),
        (-8, false, false, true),
        (0x10_0000, false, false, false),
        (-8, true, false, false),
        (-8, false, true, false),
    ] {
        let (name, body) = case("two register and two spilled float rows", move |a| {
            let mut setup = a.create_label();
            let mut again = a.create_label();
            for _ in 0..4 {
                a.fld1()?;
            }
            if missing {
                a.mov(dword_ptr(esp - 24), edx)?;
            }
            a.jmp(setup)?;
            a.set_label(&mut setup)?;
            a.mov(dword_ptr(esp - 20), eax)?;
            if !missing {
                a.mov(dword_ptr(esp - 24), edx)?;
            }
            a.jmp(again)?;
            a.set_label(&mut again)?;
            for (j, acc) in [st1, st2, st3, st4].into_iter().enumerate() {
                if overwrite && j == 2 {
                    a.mov(dword_ptr(esp - 24), ebx)?;
                }
                for (k, row) in [ebx, ebp, eax, edx].into_iter().enumerate() {
                    if k >= 2 {
                        a.mov(row, dword_ptr(esp - (12 + 4 * k as i32)))?;
                    }
                    a.fld(dword_ptr(row + shift + 4 * j as i32))?;
                    a.fmul(dword_ptr(esi + 4 * k as i32))?;
                    a.fsubp(acc, st0)?;
                }
            }
            a.add(ebx, edi)?;
            a.add(ebp, edi)?;
            a.add(dword_ptr(esp - 20), edi)?;
            a.add(dword_ptr(esp - 24), edi)?;
            a.add(esi, 16)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            for _ in 0..4 {
                a.fstp(st0)?;
            }
            a.ret()
        });
        check_target(
            "spilled_matrix_rows",
            [fun(&name, body, vec![])],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    let input = |p: u32| p.wrapping_sub(shift as u32);
                    ctx.cpu.regs.esi = DATA;
                    ctx.cpu.regs.ebx = input(DATA + 65);
                    ctx.cpu.regs.ebp = input(DATA + 132);
                    // The input row can also include the pointer slots.
                    ctx.cpu.regs.eax = input(if shift < 0 && k / 2 % 3 == 0 {
                        STACK - 24
                    } else {
                        DATA + 209
                    });
                    ctx.cpu.regs.edx = input(DATA + 282);
                    ctx.cpu.regs.ecx = 1 + (k / 2 % 3) as u32;
                    ctx.cpu.regs.edi = [0, 4, 16][k / 6 % 3];
                    // Use one signaling NaN in default mode. In exact mode
                    // also test which payload wins a two-NaN operation.
                    for row in [DATA, DATA + 65, DATA + 132, DATA + 209, DATA + 282] {
                        for j in 0..12u32 {
                            let x = (row - DATA + j + k as u32) as f32 / -32.;
                            ctx.memory.write::<u32>(row + j * 4, x.to_bits());
                        }
                    }
                    if k / 2 % 2 == 0 {
                        ctx.memory.write::<u32>(DATA + 65, 0x7f80_0005);
                        if exact {
                            ctx.memory.write::<u32>(DATA, 0xffc0_0007);
                        }
                    }
                    ctx.cpu.fpu.control = if k >= 36 { 0x0e7f } else { 0x027f };
                },
                ..Hooks::none()
            },
            exact,
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(
                    sites(ll).iter().any(|s| s.kind == "rows"),
                    !exact && !missing && !overwrite
                );
                if !exact && !missing && !overwrite {
                    let (_, tail) = hot.split_once("_ordered:\n").unwrap();
                    let (ordered, scoped) = tail.split_once("_scoped:\n").unwrap();
                    let ordered_accesses: Vec<_> = ordered
                        .lines()
                        .filter(|line| line.contains("!tbaa !4"))
                        .collect();
                    assert!(ordered_accesses.len() >= 4 * 8);
                    assert!(
                        ordered_accesses
                            .iter()
                            .all(|line| line.contains(" volatile "))
                    );
                    assert!(!ordered.contains("_windows("));
                    assert!(scoped.contains("_row3, i64"));
                }
            },
        );
    }
}

fn memory_countdown(
    a: &mut CodeAssembler,
    saved: i32,
    other_delta: bool,
    overwrite: bool,
    bias: i32,
) -> Result<(), iced_x86::IcedError> {
    let mut reload = a.create_label();
    let mut again = a.create_label();
    a.mov(edi, dword_ptr(ebp + bias - 44))?;
    a.mov(ebx, edx)?;
    a.sub(ebx, esi)?;
    a.mov(dword_ptr(ebp + bias - 36), edi)?;
    a.lea(ecx, ptr(edx + 36))?;
    a.lea(eax, ptr(esi + 32))?;
    a.mov(
        dword_ptr(ebp + bias + saved),
        if other_delta { edi } else { ebx },
    )?;
    a.jmp(again)?;
    a.set_label(&mut reload)?;
    a.mov(ebx, dword_ptr(ebp + bias + saved))?;
    a.set_label(&mut again)?;
    a.fld(dword_ptr(eax - 16))?;
    a.add(eax, 32)?;
    a.fmul(dword_ptr(ecx - 20))?;
    a.add(ecx, 32)?;
    a.faddp(st4, st0)?;
    if saved == -32 {
        a.fld(dword_ptr(ebx + eax - 32))?;
    } else {
        a.fld(dword_ptr(eax + ebx - 32))?;
    }
    a.mov(ebx, dword_ptr(ebp + bias - 36))?;
    a.fmul(dword_ptr(eax - 32))?;
    a.dec(ebx)?;
    a.mov(dword_ptr(ebp + bias - 36), ebx)?;
    if overwrite {
        a.mov(dword_ptr(ebp + bias + saved), ebx)?;
    }
    a.faddp(st4, st0)?;
    for (offset, reg) in [(4, st3), (8, st2), (12, st1)] {
        for pos in [offset, offset + 16] {
            a.fld(dword_ptr(eax + (pos - 48)))?;
            a.fmul(dword_ptr(ecx + (pos - 52)))?;
            a.faddp(reg, st0)?;
        }
    }
    a.jnz(reload)
}

#[test]
fn counted_dot_inherited_base() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    // An extra EBP displacement in the setup block can share the earlier
    // bound unless the join also receives a different EBP. A high starting
    // EBP wraps every access back into the valid guest data window.
    for (bias, change, call, enter) in [
        (0, false, false, 0),
        (0, true, false, 0),
        (0, false, true, 0),
        (0x10_0000, false, false, 0),
        (0x10_0000, false, false, 1),
    ] {
        let (name, code) = case("guarded EBP in dot product setup", move |a| {
            let mut setup = a.create_label();
            for i in 0..5 {
                a.xor(edi, dword_ptr(ebp + bias + i * 4))?;
            }
            a.mov(dword_ptr(DATA + 348), edi)?;
            if call {
                a.call((CODE + SPAN) as u64)?;
            }
            for _ in 0..4 {
                a.fld1()?;
            }
            if change {
                a.test(eax, eax)?;
                a.jz(setup)?;
                a.lea(ebp, ptr(ebp + 4))?;
            }
            a.jmp(setup)?;
            a.set_label(&mut setup)?;
            memory_countdown(a, -32, false, false, bias)?;
            for j in 0..4 {
                a.fstp(qword_ptr(DATA + 384 + j * 8))?;
            }
            a.ret()
        });
        let callees = if call {
            vec![
                case("callee changes EBP", |a| {
                    a.lea(ebp, ptr(ebp + 4))?;
                    a.ret()
                })
                .1,
            ]
        } else {
            vec![]
        };
        let mut f = fun(&name, code, callees);
        f.enter = enter; // Entering at setup bypasses the first block's guard.
        check_ir(
            "counted_dot_inherited_base",
            vec![f],
            72,
            &Hooks {
                prep: &|k, ctx| {
                    let shifted = call || change && k % 2 == 1;
                    ctx.cpu.fpu.st_top = if enter == 0 { 8 } else { 4 };
                    ctx.cpu.fpu.st[4..].fill(1.0);
                    ctx.cpu.fpu.control = if k < 36 { 0x027f } else { 0x0e7f };
                    ctx.cpu.regs.eax = (k % 2) as u32;
                    ctx.cpu.regs.esi = DATA;
                    ctx.cpu.regs.edx = DATA + 160;
                    // Also exercise an overlap of just one byte and
                    // equality at the exclusive end of the later stream.
                    let trips = [1, 2, 4][k / 2 % 3];
                    let end = 160 + 16 + 32 * trips;
                    let cell = DATA + [8, 16, 181, 328, end - 1, end][k / 6 % 6];
                    ctx.cpu.regs.ebp =
                        (cell + 36 - 4 * u32::from(shifted)).wrapping_sub(bias as u32);
                    for i in 0..80 {
                        ctx.memory
                            .write::<f32>(DATA + i * 4, i as f32 * 0.0625 - 1.25);
                    }
                    ctx.memory.write::<u32>(cell - 8, trips);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("streamapart"));
                let disp = bias - 44;
                let shared = format!("getelementptr i8, ptr %b0_base7, i64 {disp}\n");
                assert_eq!(hot.contains(&shared), !change && !call);
                assert_eq!(hot.contains("streambelow = icmp ule i64"), !change && !call);
                assert_eq!(hot.contains("streamproved = phi i1"), !change && !call);
                if !change && !call && bias == 0 {
                    assert!(hot.contains("%b0_base7low = add i32 %b0_p7, -44"));
                }
            },
        );
    }
}

#[test]
fn counted_dot_with_spilled_trip_count() {
    use crate::tests_tcexec_fns::Labels;
    const TABLE: u32 = DATA + 0x400;
    for (saved, other_delta, overwrite, resume, tables) in [
        (-32, false, false, false, false),
        (-32, true, false, false, false),
        (-32, false, true, false, false),
        (-32, false, false, true, false),
        (-32, false, false, false, true),
        (-48, false, false, false, false),
        (-40, false, false, false, false),
        (-52, false, false, false, false),
        (-33, false, false, false, false),
    ] {
        let overlap = saved == -33;
        let suffix = matches!(saved, -40 | -52);
        let counted = !other_delta && !overwrite && !overlap;
        let labels = Labels::default();
        let cases = labels.clone();
        let (name, body) = case("two input streams and a memory countdown", move |a| {
            let mut setup = a.create_label();
            if tables {
                // Both switches list both arms, at different x87 depths.
                // A non-owner edge must resume, outside the counted loop.
                let mut first = a.create_label();
                let mut deeper = a.create_label();
                let mut second = a.create_label();
                let mut start = a.create_label();
                a.test(eax, eax)?;
                a.jnz(deeper)?;
                a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
                a.set_label(&mut first)?;
                a.jmp(start)?;
                a.set_label(&mut deeper)?;
                a.fld1()?;
                a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
                a.set_label(&mut second)?;
                a.fstp(st0)?;
                a.set_label(&mut start)?;
                cases.borrow_mut().extend([first, second]);
            }
            if resume {
                // An untouched x87 slot must survive the cold commit too.
                a.fld(qword_ptr(DATA + 448))?;
            }
            for _ in 0..4 {
                a.fld1()?;
            }
            a.jmp(setup)?;
            a.set_label(&mut setup)?;
            memory_countdown(a, saved, other_delta, overwrite, 0)?;
            if suffix {
                let mut dispatch = a.create_label();
                a.mov(edi, dword_ptr(DATA + 456))?;
                a.mov(ebx, dword_ptr(DATA + 460))?;
                a.jmp(dispatch)?;
                a.set_label(&mut dispatch)?;
                if saved == -52 {
                    // Changing the index invalidates the proof at entry.
                    a.inc(edi)?;
                }
                a.jmp(dword_ptr(ebx * 4 + TABLE as i32))?;
                for off in [12, 8, 4, 0] {
                    let mut arm = a.create_label();
                    a.set_label(&mut arm)?;
                    cases.borrow_mut().push(arm);
                    a.fld(dword_ptr(esi + edi * 4 + off))?;
                    a.fmul(dword_ptr(edx + edi * 4 + off))?;
                    a.faddp(st2, st0)?;
                }
                let mut end = a.create_label();
                a.set_label(&mut end)?;
                cases.borrow_mut().push(end);
            }
            if resume {
                // The displaced address wraps into DATA, forcing a
                // resume with all four accumulators and the last product.
                let mut done = a.create_label();
                a.lea(edi, ptr(edx - 0x10_0000))?;
                a.jmp(done)?;
                a.set_label(&mut done)?;
                for j in 0..5u32 {
                    a.xor(ebx, dword_ptr(edi + 0x10_0000 + j * 4))?;
                }
            }
            for j in 0..4 {
                a.fstp(qword_ptr(DATA + 384 + j * 8))?;
            }
            a.ret()
        });
        let mut f = fun(&name, body, vec![]);
        if tables || suffix {
            f.table = Some((TABLE, labels));
        }
        check_ir(
            "counted_dot_with_spilled_trip_count",
            vec![f],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    let count = [1, 2, 4][k / 2 % 3];
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = if k >= 36 { 0x0e7f } else { 0x027f };
                    ctx.cpu.regs.eax = (k / 2 % 2) as u32;
                    ctx.cpu.regs.esi = DATA;
                    // At -33 the saved difference overlaps the counter's
                    // high byte. Keep it zero so the guest loop stays short.
                    ctx.cpu.regs.edx = if overlap || k / 6 % 4 == 3 {
                        DATA
                    } else {
                        DATA + 160
                    };
                    let cell = [DATA + 340, DATA + 16, DATA + 181, DATA + 340][k / 6 % 4];
                    ctx.cpu.regs.ebp = cell + 36;
                    for i in 0..80 {
                        ctx.memory
                            .write::<f32>(DATA + i * 4, i as f32 * 0.125 - 2.25);
                    }
                    let bits = [0xfff8_1234_5678_9abc, (-0.0f64).to_bits(), 1][k / 2 % 3];
                    ctx.memory.write::<u64>(DATA + 448, bits);
                    if suffix {
                        // Both ordinary modulo arithmetic and a wrap in
                        // the suffix itself. Resume with four live sums.
                        // Exercise both input positions. Nearest arithmetic
                        // can propagate either quiet payload for two NaNs.
                        match k / 2 {
                            15 => ctx.memory.write::<u32>(DATA + 12, 0x7f80_4321),
                            16 => ctx.memory.write::<u32>(DATA + 160 + 8, 0xffc0_1234),
                            17 => {
                                ctx.memory.write::<u32>(DATA + 4, 0x7f80_4321);
                                ctx.memory.write::<u32>(DATA + 160 + 4, 0x7fc0_4321);
                            }
                            _ => {}
                        }
                        let origin = match k / 10 % 3 {
                            0 => 0,
                            1 => DATA + 8,
                            _ => ctx.cpu.regs.edx + 4,
                        };
                        let index = origin.wrapping_neg() >> 2;
                        ctx.memory.write::<u32>(DATA + 456, index);
                        ctx.memory.write::<u32>(DATA + 460, (k / 2 % 5) as u32);
                    }
                    // The initial trip count can overlap either input.
                    ctx.memory.write::<u32>(cell - 8, count);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("call void @x87_commit_slots6("), resume);
                if tables {
                    assert!(hot.contains("case"));
                }
                assert_eq!(hot.contains("streamapart"), counted);
                assert_eq!(hot.contains("%rem_fits"), saved == -40);
                if saved == -40 {
                    assert_eq!(hot.matches("i64 %rem_base").count(), 8);
                    // Every arm contains all its own loads, in guest order.
                    let loads = hot
                        .lines()
                        .filter(|l| {
                            l.contains("_row") && l.contains(", i64 ") && !l.contains("%rem_base")
                        })
                        .count();
                    assert_eq!(loads, 2 * (4 + 3 + 2 + 1));
                }
                assert_eq!(hot.contains("streamoffset = phi i64"), counted);
                if counted {
                    assert_eq!(hot.matches("z = add nuw i64 %b").count(), 2);
                    assert!(hot.contains("!alias.scope"));
                    assert!(hot.contains("!noalias"));
                    assert!(hot.contains("load volatile i32"));
                }
            },
        );
    }
}

#[test]
fn counted_dot_remainder_dispatch() {
    use crate::tests_tcexec_fns::{CODE, Labels, SPAN};
    const TABLE: u32 = DATA + 0x400;
    for different in [false, true] {
        let labels = Labels::default();
        let cases = labels.clone();
        let (name, code) = case(
            "dot suffix sharing a table with a shallower entry",
            move |a| {
                let mut main = a.create_label();
                let mut foreign = a.create_label();
                let mut setup = a.create_label();
                let mut dispatch = a.create_label();
                a.test(eax, eax)?;
                a.jz(main)?;
                a.fld1()?;
                a.jmp(dword_ptr(ecx * 4 + TABLE as i32))?;
                a.set_label(&mut foreign)?;
                cases.borrow_mut().push(foreign);
                a.lahf()?;
                a.seto(bl)?;
                a.ret()?;
                a.set_label(&mut main)?;
                for _ in 0..4 {
                    a.fld1()?;
                }
                a.jmp(setup)?;
                a.set_label(&mut setup)?;
                memory_countdown(a, -40, false, false, 0)?;
                a.mov(edi, dword_ptr(DATA + 456))?;
                a.mov(ebx, edi)?;
                a.jmp(dispatch)?;
                a.set_label(&mut dispatch)?;
                a.mov(ecx, dword_ptr(DATA + 460))?;
                a.sub(ecx, if different { ebx } else { edi })?;
                a.jmp(dword_ptr(ecx * 4 + TABLE as i32))?;
                for off in [12, 8, 4, 0] {
                    let mut arm = a.create_label();
                    a.set_label(&mut arm)?;
                    cases.borrow_mut().push(arm);
                    a.fld(dword_ptr(esi + edi * 4 + off))?;
                    a.fmul(dword_ptr(edx + edi * 4 + off))?;
                    a.faddp(st2, st0)?;
                }
                let mut end = a.create_label();
                a.set_label(&mut end)?;
                cases.borrow_mut().push(end);
                for i in 0..4 {
                    a.fstp(qword_ptr(DATA + 384 + i * 8))?;
                }
                a.ret()
            },
        );
        let (_, other) = case("unlisted target", |a| a.ret());
        let mut f = fun(&name, code, vec![other]);
        f.table = Some((TABLE, labels));
        f.leaves = true;
        check_ir(
            "counted_dot_remainder_dispatch",
            vec![f],
            64,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = if k >= 48 { 0x0e7f } else { 0x027f };
                    ctx.cpu.regs.eax = u32::from(k % 8 == 7);
                    ctx.cpu.regs.ecx = 0;
                    ctx.cpu.regs.esi = DATA;
                    ctx.cpu.regs.edx = DATA + 160;
                    ctx.cpu.regs.ebp = DATA + 376;
                    for i in 0..80 {
                        ctx.memory
                            .write::<f32>(DATA + i * 4, i as f32 * 0.125 - 3.5);
                    }
                    ctx.memory.write::<u32>(DATA + 332, 1 + k as u32 % 3);
                    let index = [0u32, 0x7fff_ffff, 0x4000_0001, u32::MAX][k / 8 % 4];
                    let left = if k % 8 == 6 { 2 } else { (k % 8 % 6) as u32 };
                    ctx.memory.write::<u32>(DATA + 456, index);
                    ctx.memory
                        .write::<u32>(DATA + 460, index.wrapping_add(left));
                    if k % 8 == 6 {
                        // Guest rewrote the table. The index and SUB flags
                        // must survive an unknown-PC exit, even when n wrapped.
                        ctx.memory.write::<u32>(TABLE + 4 * left, CODE + SPAN);
                    } else if k % 8 == 0 && k >= 32 {
                        // The first slot now points at a local target.
                        let dst = ctx.memory.read::<u32>(TABLE + 8);
                        ctx.memory.write::<u32>(TABLE, dst);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("rem_fits"));
                assert_eq!(hot.contains("_rem_index = sub i32"), !different);
            },
        );
    }
}

#[test]
fn counted_nested_x87_dot_product() {
    // A checked displacement wraps into DATA. The result can overlap
    // the next input or the seed by as little as one byte.
    for (terms, count, spill, full) in [
        (1, 8, false, true),
        (3, 5, false, true),
        (2, 33, false, false), // Would exceed the expansion cap.
        (2, 0, false, false),  // Dynamic trip count.
        (2, 5, true, false),   // An intermediate result is visible.
    ] {
        let (name, body) = case("dot products inside a column loop", move |a| {
            let mut outer = a.create_label();
            let mut inner = a.create_label();
            a.mov(edx, 6)?;
            a.set_label(&mut outer)?;
            a.mov(eax, esi)?;
            if count == 0 {
                a.mov(ecx, ebp)?;
            } else {
                a.mov(ecx, count)?;
            }
            a.fld(qword_ptr(DATA + 464))?;
            a.set_label(&mut inner)?;
            for j in 0..terms {
                a.fld(qword_ptr(eax + 0x100000 + j * 8))?;
                a.fmul(qword_ptr(ebx + j * 8))?;
                a.faddp(st1, st0)?;
                if spill {
                    a.fst(qword_ptr(edi))?;
                }
            }
            a.add(eax, 8)?;
            a.dec(ecx)?;
            a.jnz(inner)?;
            a.fstp(qword_ptr(edi))?;
            a.add(edi, 8)?;
            a.add(ebx, 8)?;
            a.dec(edx)?;
            a.jnz(outer)?;
            a.ret()
        });
        check_target(
            "counted_nested_x87_dot_product",
            vec![fun(&name, body, vec![])],
            if full { 64 } else { 8 },
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    ctx.cpu.fpu.st_top = if i == 1 { 6 } else { 8 };
                    ctx.cpu.fpu.control = if i == 2 { 0x007f } else { 0x027f };
                    ctx.cpu.regs.esi = DATA.wrapping_sub(0x100000);
                    ctx.cpu.regs.ebp = 5;
                    ctx.cpu.regs.ebx = DATA + 288;
                    ctx.cpu.regs.edi = DATA + [368, 8, 23, 288, 295, 304, 457, 464][i % 8];
                    for j in 0..64 {
                        ctx.memory
                            .write::<f64>(DATA + 8 * j, [0.25, 3.5, -0.0, -2.25][j as usize % 4]);
                    }
                    let bits = [
                        1.0f64.to_bits(),
                        0x7ff0_0000_0000_1234,
                        (-0.0f64).to_bits(),
                        1,
                    ];
                    ctx.memory.write::<u64>(DATA + 24, bits[i / 8]);
                },
                ..Hooks::none()
            },
            false,
            cfg!(target_arch = "x86_64"),
            |ll| {
                let (hot, rest) = ll.split_once("define internal").unwrap();
                assert_eq!(hot.contains("!tc.nested.dot !{}"), full);
                // The append branch weights use !18 in the same module.
                assert!(!ll.contains("!18 = !{}"));
                assert_eq!(hot.contains("!llvm.loop !16"), full);
                assert!(!rest.contains("!tc.nested.dot "));
                if full {
                    assert!(!hot.contains("asm \"addsd"));
                    assert_eq!(sites(ll).iter().filter(|s| s.kind == "dot").count(), 1);
                    let cold = rest.split("define internal").next().unwrap();
                    assert!(cold.contains("load volatile double"));
                    assert!(cold.contains("store volatile double"));
                }
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn counted_unrolled_dot_tail() {
    use crate::tests_tcexec_fns::{CODE, lower_leaf};
    let make = || {
        case("unrolled FADDP with overlapping inputs", |a| {
            let mut again = a.create_label();
            a.fld(qword_ptr(DATA + 352))?;
            a.set_label(&mut again)?;
            for j in 0..3 {
                a.fld(qword_ptr(esi + 0x100000 + j * 8))?;
                a.fmul(qword_ptr(ebx + j * 8))?;
                a.faddp(st1, st0)?;
            }
            a.add(esi, 24)?;
            a.add(ebx, 24)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        })
    };
    let region = lower_leaf(CODE, make().1);
    let (portable, host) = crate::llvm::module_tc_linked(
        &region,
        &[(CODE, &region)].into(),
        &|_| None,
        false,
        &Default::default(),
    );
    assert!(host.unwrap().contains("asm \"addsd"));
    assert!(!portable.contains("asm \"addsd"));
    for native in [false, true] {
        let (name, body) = make();
        check_target(
            "counted_unrolled_dot_tail",
            [fun(&name, body, vec![])],
            96,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    ctx.cpu.fpu.st_top = if i == 1 { 6 } else { 8 };
                    ctx.cpu.fpu.control = if i == 2 { 0x007f } else { 0x027f };
                    ctx.cpu.regs.esi = DATA.wrapping_sub(0x100000);
                    ctx.cpu.regs.ebx = DATA + [0, 16, 160][i % 3];
                    ctx.cpu.regs.edi = DATA + [0, 111, 352, 440][(i / 3) % 4];
                    ctx.cpu.regs.ecx = 5;
                    for j in 0..64 {
                        let x = [1., 0.125, 1., -3.5][j as usize % 4];
                        ctx.memory.write::<f64>(DATA + j * 8, x);
                    }
                    // A signaling input must leave a quiet product in
                    // the popped slot even after the sum is stored.
                    let bits = [
                        0x7ff0_0000_0000_00a5,
                        0xfff8_0000_0000_1234,
                        (-0.0f64).to_bits(),
                        1,
                    ];
                    ctx.memory.write::<u64>(DATA + 112, bits[i / 12]);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let (hot, cold) = ll.split_once("define internal").unwrap();
                assert_eq!(hot.matches("asm \"addsd").count(), usize::from(native));
                assert_eq!(
                    hot.matches(" = fadd double ").count(),
                    3 - usize::from(native)
                );
                assert!(!cold.contains("asm \"addsd"));
            },
        );
    }
}

#[test]
fn x87_reversed_comparison_status() {
    for offset in [0, 8] {
        let (name, body) = case("two-way floating comparison", move |a| {
            let mut again = a.create_label();
            let mut done = a.create_label();
            a.fld1()?;
            a.fstp(qword_ptr(edi + 64))?;
            a.mov(ecx, 2)?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(esi))?;
            a.fcomp(qword_ptr(edi))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jnp(done)?;
            a.fld(qword_ptr(edi))?;
            a.fcomp(qword_ptr(esi + offset))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jnp(done)?;
            a.add(esi, 8)?;
            a.add(edi, 8)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let snan = f64::from_bits(0x7ff0_0000_0000_0012);
        let pairs = [
            (-1.0, 1.0),
            (1.0, -1.0),
            (-0.0, 0.0),
            (snan, 2.0),
            (2.0, snan),
            (f64::NEG_INFINITY, -0.0),
            (3.0, f64::NAN),
            (f64::INFINITY, f64::INFINITY),
        ];
        check_ir(
            "x87_reversed_comparison_status",
            vec![fun(&name, body, vec![])],
            pairs.len() * 4,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = if k % 2 == 0 { 8 } else { 5 };
                    ctx.cpu.fpu.control = 0x027f;
                    let (a, b) = pairs[k / 4];
                    for i in 0..3 {
                        let (x, y) = if i == 0 && k % 4 < 2 {
                            (1.0, 1.0)
                        } else {
                            (a, b)
                        };
                        ctx.memory.write::<f64>(ctx.cpu.regs.esi + i * 8, x);
                        ctx.memory.write::<f64>(ctx.cpu.regs.edi + i * 8, y);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("saved = select i1"), offset == 0);
                assert_eq!(
                    hot.lines()
                        .any(|l| l.contains("lt, i32 256, i32 %") && l.ends_with("c1")),
                    offset == 0
                );
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn divide_x87_streams() {
    for (name, indexed, change) in [
        ("direct_divide", false, false),
        ("indexed_divide", true, false),
        ("changing_difference", true, true),
    ] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            for i in 0..8i32 {
                a.fld(qword_ptr(eax + i * 8 - 8))?;
                if i == 1 && indexed {
                    a.fdiv(qword_ptr(esi + eax))?;
                } else {
                    a.fdiv(qword_ptr(ebx + i * 8 - 24))?;
                }
                a.fstp(qword_ptr(eax + i * 8 - 8))?;
            }
            a.add(eax, 64)?;
            a.add(ebx, 64)?;
            if change {
                a.add(esi, 8)?;
            }
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        check_target(
            name,
            [fun(name, code, vec![])],
            144,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    let (dst, src) = [
                        (0, 224),
                        (192, 0),
                        (0, 192),
                        (0, 191),
                        (191, 0),
                        (8, 0),
                        (0, 8),
                        (0, 0),
                        (224, 0),
                    ][i % 9];
                    let (dst, src) = (DATA + dst, DATA + src);
                    ctx.cpu.fpu.st_top = if i == 2 { 5 } else { 8 };
                    ctx.cpu.fpu.control = if i == 1 { 0x0e7f } else { 0x027f };
                    ctx.cpu.regs.eax = dst + 8;
                    ctx.cpu.regs.ebx = src + 24;
                    ctx.cpu.regs.esi =
                        src.wrapping_sub(dst)
                            .wrapping_add(if i >= 54 { 8 } else { 0 });
                    for j in 0..64 {
                        ctx.memory
                            .write::<f64>(DATA + 8 * j, j as f64 * 0.5 - 3.125);
                    }
                    let bits = [
                        0x7ff0_0000_0000_1234u64,
                        0xfff8_0000_0000_0111,
                        (-0.0f64).to_bits(),
                        1,
                        0,
                        f64::INFINITY.to_bits(),
                        2.0f64.to_bits(),
                        3.0f64.to_bits(),
                    ];
                    ctx.memory.write::<u64>(src + 8, bits[i / 9]);
                    ctx.memory.write::<u64>(dst + 184, bits[i / 9]);
                },
                ..Hooks::none()
            },
            false,
            true,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("!llvm.loop !26"), !change, "{name}");
                assert_eq!(hot.contains("_same = icmp eq i32"), indexed && !change);
                if !change {
                    assert_eq!(copies(ll, "range"), 1);
                    assert_eq!(hot.matches("!alias.scope").count(), 16);
                    assert_eq!(hot.matches("!noalias").count(), 8);
                    assert!(hot.contains("_xfirst = icmp ult i64"));
                    assert!(hot.contains("load volatile double"));
                }
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn scaled_x87_updates() {
    use crate::tests_tcexec_fns::{CODE, lower_leaf};
    for (name, stride, shifted, in_memory, scale_first, folds) in [
        ("strided_update", 16, false, false, false, 4),
        ("local_update", 16, false, true, false, 4),
        ("gathered_update", 8, false, false, false, 0),
        ("different_dest", 16, true, false, false, 0),
        ("scale_first", 8, false, false, true, 0),
        ("scale_strided", 16, false, false, true, 4),
        ("scale_first_shifted", 8, true, false, true, 0),
    ] {
        let packed = scale_first && !shifted && stride == 8;
        let make = || {
            case(name, move |a| {
                let mut again = a.create_label();
                a.fld(qword_ptr(edx))?;
                a.mov(ecx, 3)?;
                a.set_label(&mut again)?;
                for j in 0..4i32 {
                    if scale_first {
                        a.fld(st0)?;
                        a.fmul(qword_ptr(esi + stride * j))?;
                    } else {
                        a.fld(qword_ptr(esi + stride * j))?;
                        a.fmul(qword_ptr(ebx))?;
                        a.fmul_2(st0, st1)?;
                    }
                    a.fadd(qword_ptr(edi + 8 * j))?;
                    a.fstp(qword_ptr(edi + 8 * j + if shifted { 8 } else { 0 }))?;
                }
                a.add(esi, 4 * stride)?;
                a.add(edi, 32)?;
                if in_memory {
                    a.dec(dword_ptr(eax))?;
                } else {
                    a.dec(ecx)?;
                }
                a.jnz(again)?;
                a.fstp(st0)?;
                a.ret()
            })
            .1
        };
        let region = lower_leaf(CODE, make());
        let (portable, host) = crate::llvm::module_tc_linked(
            &region,
            &[(CODE, &region)].into(),
            &|_| None,
            false,
            &Default::default(),
        );
        assert!(!portable.contains("asm \"addsd"));
        assert!(!portable.contains("asm \"addpd"));
        assert_eq!(
            host.as_deref()
                .unwrap_or_default()
                .matches("asm \"addsd")
                .count(),
            folds,
            "{name}"
        );
        for native in [false, true] {
            check_target(
                name,
                [fun(name, make(), vec![])],
                if packed { 108 } else { 48 },
                &Hooks {
                    prep: &|k, ctx| {
                        let i = k / 2;
                        ctx.cpu.fpu.st_top = if i == 1 { 5 } else { 8 };
                        ctx.cpu.fpu.control = if i == 2 { 0x0e7f } else { 0x027f };
                        // Include overlap in a later pair, one byte of
                        // overlap, exact adjacency, and either array first.
                        let (src, dst) = if packed {
                            [
                                (0, 256),
                                (0, 257),
                                (0, 8),
                                (0, 1),
                                (0, 95),
                                (0, 96),
                                (96, 0),
                                (0, 0),
                                (8, 0),
                            ][i % 9]
                        } else {
                            (0, [256, 257, 8, 256][i % 4])
                        };
                        let dst = DATA + dst;
                        ctx.cpu.regs.edi = dst;
                        ctx.cpu.regs.esi = DATA + src;
                        ctx.cpu.regs.edx = DATA + 432;
                        ctx.cpu.regs.eax = DATA + 448;
                        ctx.cpu.regs.ebx = if i % 4 == 3 { dst + 16 } else { DATA + 416 };
                        for j in 0..64 {
                            ctx.memory
                                .write::<f64>(DATA + 8 * j, j as f64 * 0.5 - 3.125);
                        }
                        ctx.memory.write::<u32>(DATA + 448, 3);
                        let bits = [
                            0x7ff0_0000_0000_1234u64,
                            0xfff8_0000_0000_0111,
                            (-0.0f64).to_bits(),
                            1,
                            0,
                            1.0f64.to_bits(),
                        ];
                        ctx.memory
                            .write::<u64>(dst + 16, bits[i / if packed { 9 } else { 4 }]);
                        if packed && i % 9 == 0 {
                            ctx.memory.write::<u64>(DATA + 8, bits[i / 9]);
                        }
                    },
                    ..Hooks::none()
                },
                false,
                native,
                |ll| {
                    let (hot, cold) = ll.split_once("define internal").unwrap();
                    assert_eq!(
                        hot.matches("asm \"addsd").count(),
                        if native { folds } else { 0 }
                    );
                    assert!(!cold.contains("asm \"addsd"));
                    assert!(!cold.contains("asm \"addpd"));
                    assert_eq!(
                        hot.matches("asm \"addpd").count(),
                        if native && packed { 2 } else { 0 }
                    );
                    if native && packed {
                        assert_eq!(crate::tests_tcexec_parallel::copies(ll, "range"), 1);
                        assert!(hot.contains("_xfirst = icmp ult i64"));
                        assert!(hot.contains("_yfirst = icmp ult i64"));
                    }
                },
            );
        }
    }
}

#[test]
fn bounded_copy_prefix() {
    // Use a wrapping frame displacement and a transfer crossing the low
    // byte of the pointer. A match expands to two output bytes.
    const D: i32 = 0x10_0000;
    for (extra, enter, counted) in [
        (false, 0, false),
        (false, 1, false),
        (true, 0, false),
        (false, 0, true),
    ] {
        let (name, code) = case("bounded copy with an escape byte", move |a| {
            let mut head = a.create_label();
            let mut write = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut head)?;
            a.cmp(ecx, dword_ptr(ebp + (D + 24)))?;
            a.jae(done)?;
            a.mov(edx, dword_ptr(ebp + (D - 8)))?;
            a.inc(dword_ptr(ebp + (D - 8)))?;
            a.mov(dl, byte_ptr(edx))?;
            a.inc(ecx)?;
            a.cmp(dl, 0x21)?;
            a.jne(write)?;
            a.mov(byte_ptr(eax), 0x26)?;
            a.inc(eax)?;
            a.inc(edi)?;
            a.set_label(&mut write)?;
            a.mov(ebx, dword_ptr(ebp + (D - 40)))?;
            if extra {
                a.inc(dword_ptr(ebp + (D - 12)))?;
            }
            a.mov(byte_ptr(eax), dl)?;
            a.inc(eax)?;
            a.inc(edi)?;
            a.cmp(edi, 64)?;
            a.jl(head)?;
            a.set_label(&mut done)?;
            a.test(ebx, ebx)?;
            a.ret()
        });
        let mut transfer = fun(&name, code, vec![]);
        transfer.enter = enter; // also enter at the read, bypassing the length check
        transfer.count = counted.then_some(0);
        check_ir(
            "bounded_copy_prefix",
            vec![transfer],
            72,
            &Hooks {
                prep: &|k, ctx| {
                    let k = k / 2; // each case in both scheduler modes
                    let frame = if k == 28 { DATA + 10 } else { DATA + 176 };
                    let src = match k {
                        26 => frame - 16, // read through the updated cursor
                        27 => DATA - 8,   // source crosses a page
                        _ => DATA + 240,
                    };
                    let dst = match k {
                        19 => src - 1,
                        20 => src,
                        21 => src + 1,
                        22 => src + 16, // the next group depends on this one
                        23 => frame - 40,
                        24 => frame - 8 - 15,
                        25 => frame + 24 - 15,
                        29 => DATA - 12,
                        _ => DATA + 352,
                    };
                    let size = match k {
                        0..=10 => [0, 1, 15, 16, 17, 31, 32, 47, 63, 64, 65][k],
                        23..=25 => 16,
                        30 => 32,
                        _ => 56,
                    };
                    let count = match k {
                        31 => 47,
                        32 => 48,
                        33 => 49,
                        34 => u32::MAX - 8,
                        _ => 0,
                    };
                    let index = if k == 30 { u32::MAX - 32 } else { 3 };
                    for i in 0..80 {
                        let hit =
                            (11..=18).contains(&k) && [0, 1, 15, 16, 17, 31, 47, 55][k - 11] == i;
                        ctx.memory
                            .write::<u8>(src + i, if hit { 0x21 } else { 0x40 + i as u8 });
                    }
                    ctx.memory.write::<u32>(frame - 8, src);
                    let end = index + size;
                    ctx.memory.write::<u32>(frame + 24, end);
                    ctx.memory.write::<u32>(frame - 40, 0xd324_5678);
                    ctx.cpu.regs.ebp = frame.wrapping_sub(D as u32);
                    ctx.cpu.regs.ecx = if k == 35 { u32::MAX } else { index };
                    ctx.cpu.regs.edi = count;
                    ctx.cpu.regs.eax = dst;
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("_bounded"), !extra && !counted, "{ll}");
                if !extra && !counted {
                    assert!(sites(ll).iter().any(|s| s.kind == "copy"));
                }
            },
        );
    }
}

#[test]
fn word_scan_prefix() {
    for (enter, counted, carried, store) in [
        (0, false, false, false),
        (1, false, false, false),
        (0, true, false, false),
        (0, false, true, false),
        (0, false, false, true),
    ] {
        let (name, code) = case("word scan with a masked test", move |a| {
            let mut again = a.create_label();
            a.mov(ecx, esi)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(ecx))?;
            if carried {
                a.inc(ebp)?;
            }
            if store {
                a.mov(dword_ptr(edi), eax)?;
            }
            a.mov(edx, 0x7efefeff)?;
            a.add(edx, eax)?;
            a.xor(eax, -1)?;
            a.xor(eax, edx)?;
            a.add(ecx, 4)?;
            a.test(eax, 0x81010100u32 as i32)?;
            a.je(again)?;
            a.xor(ebx, ebx)?;
            a.ret()
        });
        let mut f = fun(&name, code, vec![]);
        f.enter = enter;
        f.count = counted.then_some(0);
        check_ir(
            "word_scan_prefix",
            vec![f],
            256,
            &Hooks {
                prep: &|k, ctx| {
                    // Serial and parallel guests, each possible stopping lane,
                    // and a page boundary that falls inside a scalar word.
                    let k = (k / 2) as u32;
                    let ptr = DATA.wrapping_sub([0, 1, 36, 39][(k / 32) as usize]);
                    ctx.cpu.regs.esi = ptr;
                    ctx.cpu.regs.ecx = ptr;
                    ctx.cpu.regs.edi = DATA + 320;
                    let len = k % 32;
                    for i in 0..len {
                        ctx.memory.write::<u32>(ptr + 4 * i, 0x41424344);
                    }
                    // Include a false positive of this word predicate: the
                    // test itself determines the stop, not a byte search.
                    let last = [0, 0x00414243, 0x80010101, 0xfe00ffff][(k % 4) as usize];
                    ctx.memory.write::<u32>(ptr + 4 * len, last);
                    ctx.memory.write::<u32>(ptr + 4 * len + 4, 0);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let active = !counted && !carried && !store;
                assert_eq!(ll.contains("wordscan"), active, "{ll}");
                if active {
                    assert!(ll.contains("load <8 x i32>"));
                    assert!(ll.contains("load atomic i8, ptr @tcir_parallel"));
                    assert!(ll.contains("wordscanoff, 4032"));
                    assert!(ll.contains("wordscanalign, 0"));
                }
            },
        );
    }
}

fn descending_group(width: i32, change: i32) -> Fun {
    let (name, code) = case("indexed backward fill", move |a| {
        let mut again = a.create_label();
        a.mov(ecx, edi)?;
        a.set_label(&mut again)?;
        a.test(dword_ptr(edx + ecx * 4 + (width - 1) * 4), ebx)?;
        for i in 0..width {
            let offset = if i == 1 && change == 1 { 2 } else { 4 * i };
            let word = if i == 2 && change == 2 { ebx } else { eax };
            a.mov(dword_ptr(edx + ecx * 4 + offset), word)?;
            if i == 0 && change == 3 {
                a.mov(ebp, dword_ptr(edx + ecx * 4))?;
            }
        }
        a.sub(ecx, width)?;
        a.jge(again)?;
        a.ret()
    });
    fun(&name, code, vec![])
}

#[test]
fn descending_store_groups() {
    for (width, change) in [(4, 0), (8, 0), (12, 0), (16, 0), (8, 1), (8, 2), (8, 3)] {
        check_ir(
            &format!("store_groups_{width}_{change}"),
            vec![descending_group(width, change)],
            40,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    let n = width as u32;
                    ctx.cpu.regs.edi = [
                        0,
                        1,
                        n - 1,
                        n,
                        n + 1,
                        n * 2,
                        n * 2 + 1,
                        n * 3 - 1,
                        n * 4,
                        85,
                    ][i % 10];
                    ctx.cpu.regs.edx = DATA + 32 + (i % 4) as u32;
                    ctx.cpu.regs.eax = 0x1080_e7d3;
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("_desc"), change == 0);
                if change == 0 {
                    assert_eq!(
                        ll.matches("store volatile <4 x i32>").count(),
                        width as usize / 4
                    );
                    assert!(ll.contains("load volatile i32,"));
                    assert!(ll.contains("store volatile i32 "));
                }
            },
        );
    }
}

#[test]
fn descending_store_recovery() {
    for edge in ["fit", "page", "host", "wrap"] {
        check_target(
            &format!("store_group_{edge}"),
            [descending_group(8, 0)],
            2,
            &Hooks {
                prep: &|_, ctx| {
                    ctx.cpu.regs.edi = 16;
                    let off = (ctx.memory.base_ptr() as usize + DATA as usize) & 4095;
                    ctx.cpu.regs.edx = if edge == "page" {
                        DATA - 80
                    } else if off > 4000 {
                        DATA + 128
                    } else {
                        DATA
                    };
                },
                ..Hooks::none()
            },
            false,
            false,
            |ll| {
                let line = ll
                    .lines()
                    .find(|l| l.contains("_desc") && l.contains("mode = load atomic"))
                    .unwrap();
                let tag = line.trim().split_once("mode =").unwrap().0.to_owned();
                // Test high guest and host addresses without touching the
                // top guest page or relying on how malloc aligns this run.
                if edge == "wrap" || edge == "host" {
                    let var = if edge == "wrap" { "lo" } else { "off" };
                    let def = ll
                        .lines()
                        .find(|l| l.starts_with(&format!("  {tag}{var} = ")))
                        .unwrap();
                    *ll = ll.replace(def, &format!("  {tag}{var} = add i64 4080, 0"));
                }
                // Observe the chosen path through the count carried into
                // the scalar tail. A wrong guard forces a mismatched result.
                let def = ll
                    .lines()
                    .find(|l| l.starts_with(&format!("  {tag}rem = phi ")))
                    .unwrap();
                let expect = if edge == "fit" {
                    format!("{tag}expected")
                } else {
                    "false".to_owned()
                };
                let check = format!(
                    "{}\n  {tag}current = load volatile i8, ptr @tcir_parallel\n  {tag}expected = icmp eq i8 {tag}current, 0\n  {tag}used = icmp ne i32 {tag}actual, 16\n  {tag}ok = icmp eq i1 {tag}used, {expect}\n  {tag}rem = select i1 {tag}ok, i32 {tag}actual, i32 0",
                    def.replace("rem =", "actual =")
                );
                *ll = ll.replace(def, &check);
            },
        );
    }
}

#[test]
fn carried_signed_remainder() {
    for (scale, den, carry, specialize) in [
        (17, 257, true, true),
        (17, -257, true, false),
        (17, 256, true, false),
        (17, 257, false, false),
        (1 << 24, 257, true, false),
    ] {
        let (name, body) = case("carried signed remainder", move |a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.imul_3(eax, eax, scale)?;
            a.add(eax, 23)?;
            a.cdq()?;
            a.mov(esi, den)?;
            a.idiv(esi)?;
            a.dec(ecx)?;
            if carry {
                a.mov(eax, edx)?;
            }
            a.jnz(again)?;
            a.ret()
        });
        let seeds = [0, 1, 256, -1, -2, -257, i32::MAX, i32::MIN];
        check_ir(
            "carried_signed_remainder",
            vec![fun(&name, body, vec![])],
            seeds.len() * 3,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.eax = seeds[k % seeds.len()] as u32;
                    ctx.cpu.regs.ecx = [1, 2, 17][k / seeds.len()];
                },
                ..Hooks::none()
            },
            false,
            |ll| assert_eq!(ll.contains("pos = urem i32"), specialize),
        );
    }
}

#[test]
fn interleaved_word_add() {
    for add in [true, false] {
        let (name, body) = case("descending word updates", move |a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.mov(ebp, dword_ptr(ecx + eax))?;
            if add {
                a.add(dword_ptr(eax), ebp)?;
            } else {
                a.xor(dword_ptr(eax), ebp)?;
            }
            a.sub(eax, 4)?;
            a.dec(edx)?;
            a.jnz(again)?;
            a.ret()
        });
        check_ir(
            "interleaved_word_add",
            vec![fun(&name, body, vec![])],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    // Both dependence directions, byte overlap and adjacency.
                    let delta = [0i32, -1, 1, -4, 4, 256][k % 6];
                    ctx.cpu.regs.ecx = delta as u32;
                    ctx.cpu.regs.eax = DATA + if delta == 256 { 252 } else { 265 };
                    ctx.cpu.regs.edx = [1, 2, 7, 15, 31, 32, 63, 64][k / 6];
                    for i in 0..128 {
                        ctx.memory
                            .write::<u32>(DATA + 4 * i, i.wrapping_mul(0xc1e9_1873));
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| assert_eq!(ll.contains("llvm.loop.interleave.count"), add),
        );
    }
}

/// A mismatch or NUL may occur at either byte of the folded pair.
/// Keep the scratch bytes observable on exit and consume CF on mismatch.
pub(crate) fn byte_pair_compare(change: u32) -> Fun {
    let (name, code) = case("paired byte compare", move |a| {
        let mut head = a.create_label();
        let mut miss = a.create_label();
        let mut equal = a.create_label();
        a.mov(eax, edi)?;
        if change == 8 {
            // A second incoming conditional edge must not get a probe.
            a.test(edi, edi)?;
            a.jnz(head)?;
            a.nop()?;
        }
        a.set_label(&mut head)?;
        if change == 1 {
            a.inc(ebp)?;
        }
        if change == 2 {
            a.mov(ch, cl)?;
        }
        a.mov(dl, byte_ptr(eax))?;
        a.mov(bl, byte_ptr(esi))?;
        if change == 6 {
            // Even a store of the same value cannot be skipped.
            a.mov(byte_ptr(eax), dl)?;
        }
        a.mov(cl, dl)?;
        a.cmp(dl, bl)?;
        a.jne(miss)?;
        a.test(cl, cl)?;
        a.je(equal)?;
        a.mov(dl, byte_ptr(eax + 1))?;
        a.mov(bl, byte_ptr(esi + 1))?;
        a.mov(cl, dl)?;
        a.cmp(dl, bl)?;
        a.jne(miss)?;
        a.add(eax, 2)?;
        a.add(esi, if change == 3 { 3 } else { 2 })?;
        // A different scratch register still tests the same equal byte.
        let byte = if change == 5 { bl } else { cl };
        a.test(byte, byte)?;
        a.jne(head)?;
        a.set_label(&mut equal)?;
        a.xor(eax, eax)?;
        a.ret()?;
        a.set_label(&mut miss)?;
        if change == 4 {
            a.test(edi, edi)?;
            a.jz(equal)?;
        }
        a.sbb(eax, eax)?;
        a.ret()
    });
    fun(&name, code, vec![])
}

#[test]
fn paired_byte_compare() {
    for change in 0..=8 {
        let eligible = matches!(change, 0 | 5 | 7 | 8);
        check_target(
            &format!("paired_byte_compare_{change}"),
            vec![byte_pair_compare(change)],
            if eligible { 280 } else { 8 },
            &Hooks {
                prep: &|k, ctx| {
                    // Each input runs in both scheduler modes.
                    let test = (k / 2) as u32;
                    let mut x = DATA + (test & 15);
                    let mut y = DATA + 128 + (test >> 2 & 15);
                    let mut n = test % 32;
                    let kind = test / 32;
                    if kind == 4 {
                        n = 45;
                        match test % 4 {
                            0 => x = u32::MAX - 9,
                            1 => y = u32::MAX - 7,
                            2 => x = y,
                            _ => y = x + 1,
                        }
                    }
                    ctx.cpu.regs.edi = x;
                    ctx.cpu.regs.esi = y;
                    for i in 0..48 {
                        ctx.memory.write::<u8>(x.wrapping_add(i), 0xa5);
                        ctx.memory.write::<u8>(y.wrapping_add(i), 0xa5);
                    }
                    let (a, b) = match kind {
                        1 => (0x80, 0x7f),
                        2 => (0, 1),
                        3 => (1, 0),
                        _ => (0, 0),
                    };
                    ctx.memory.write::<u8>(x.wrapping_add(n), a);
                    ctx.memory.write::<u8>(y.wrapping_add(n), b);
                },
                ..Hooks::none()
            },
            false,
            false,
            |ll| {
                if change == 7 {
                    // Reverse the layout after entry, retaining all guest edges.
                    use crate::ir::{self, Op, Target};
                    use crate::tests_tcexec_fns::{CODE, lower_leaf};
                    let mut r = lower_leaf(CODE, byte_pair_compare(change).body);
                    let n = r.blocks.len() as ir::B;
                    let flip = |b: ir::B| if b == 0 { 0 } else { n - b };
                    r.blocks[1..].reverse();
                    for (_, b) in &mut r.entries {
                        *b = flip(*b);
                    }
                    for op in r.blocks.iter_mut().flat_map(|b| &mut b.ops) {
                        if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op {
                            e.to = flip(e.to);
                        }
                    }
                    ir::verify(&r).unwrap();
                    crate::llvm::tc_check(&r).unwrap();
                    *ll = crate::llvm::module_tc(&[&r], &|_| None);
                }
                let active = sites(ll).iter().any(|s| s.kind == "strcmp");
                assert_eq!(active, eligible);
                if active {
                    assert_eq!(ll.matches("load <16 x i8>").count(), 2);
                    if change != 7 {
                        let first = ll.find("load i8, ptr").unwrap();
                        assert!(first < ll.find("load <16 x i8>").unwrap());
                    }
                }
            },
        );
    }
}

#[test]
fn paired_float_reloads() {
    for (name, stride) in [("pairs", 8), ("diverge", 4)] {
        let (_, code) = case(name, move |a| {
            let mut again = a.create_label();
            a.nop()?;
            a.set_label(&mut again)?;
            for i in [0, 4] {
                a.fld(dword_ptr(esi + ecx * 8 + i))?;
                a.fadd(dword_ptr(edi + i))?;
                a.fld(dword_ptr(esi + ecx * 8 + (4 - i)))?;
                a.fsub(dword_ptr(edi + (4 - i)))?;
                a.faddp(st1, st0)?;
                a.fstp(dword_ptr(ebx + i))?;
            }
            a.add(edi, stride)?;
            a.add(ebx, 8)?;
            a.inc(ecx)?;
            a.cmp(ecx, edx)?;
            a.jne(again)?;
            a.ret()
        });
        check_ir(
            name,
            vec![fun(name, code, vec![])],
            64,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k / 2;
                    let first = DATA + 32;
                    let second = DATA + 160;
                    // The scaled index wraps on the second trip. Cover
                    // partial overlap on either side, and a write to the
                    // next trip's input, in both scheduling modes.
                    let index = 0x1fff_ffff;
                    let base = if i < 16 { first } else { second };
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.cpu.regs.esi = first + 8;
                    ctx.cpu.regs.edi = second;
                    ctx.cpu.regs.ebx = base + (i % 16) as u32 - 5;
                    ctx.cpu.regs.ecx = index;
                    ctx.cpu.regs.edx = index + 4;
                    for addr in [first, second] {
                        for j in 0..8 {
                            ctx.memory.write::<f32>(addr + j * 4, j as f32 - 3.5);
                        }
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| assert_eq!(sites(ll).iter().any(|s| s.kind == "pairs"), stride == 8),
        );
    }
}

#[test]
fn descending_byte_lookup_bases() {
    for (moving, enter) in [(false, 0), (false, 1), (true, 0)] {
        let (name, code) = case("descending byte lookup", move |a| {
            let mut top = a.create_label();
            a.inc(dword_ptr(DATA + 400))?;
            a.mov(ecx, edi)?;
            a.sub(esi, edi)?;
            a.mov(ebp, 8)?;
            a.set_label(&mut top)?;
            a.movzx(eax, byte_ptr(esi + ecx))?;
            a.mov(al, byte_ptr(ebx + eax))?;
            a.mov(byte_ptr(ecx), al)?;
            if moving {
                a.lea(esi, ptr(esi + 1))?;
            }
            a.dec(ecx)?;
            a.dec(ebp)?;
            a.jnz(top)?;
            a.movzx(edx, byte_ptr(edi - 7))?;
            a.ret()
        });
        let mut lookup = fun(&name, code, vec![]);
        lookup.enter = enter;
        check_ir(
            "descending_byte_lookup_bases",
            vec![lookup],
            24,
            &Hooks {
                prep: &|k, ctx| {
                    // Both scheduler modes, either stream ending at zero
                    // (base subtraction wraps), overlaps with both input
                    // and table, and a side entrance with another count.
                    let (src, dst) = [
                        (7, DATA + 64),
                        (DATA + 64, 7),
                        (DATA + 64, DATA + 63),
                        (DATA + 64, DATA + 65),
                        (DATA + 64, DATA + 64),
                        (DATA + 64, DATA + 15),
                    ][k / 2 % 6];
                    ctx.cpu.regs.esi = if enter == 0 {
                        src
                    } else {
                        src.wrapping_sub(dst)
                    };
                    ctx.cpu.regs.edi = dst;
                    ctx.cpu.regs.ecx = dst;
                    ctx.cpu.regs.ebp = (k % 7 + 1) as u32;
                    ctx.cpu.regs.ebx = DATA;
                    for i in 0..96 {
                        ctx.memory.write::<u8>(i, ((i + k as u32) & 15) as u8);
                        ctx.memory
                            .write::<u8>(DATA + i, ((i ^ k as u32) & 15) as u8);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (hot, ordinary) = ll.split_once("define internal i64").unwrap();
                assert_eq!(hot.contains("%lookup_wrap"), !moving);
                assert!(!ordinary.contains("%lookup_wrap"));
                if !moving {
                    assert!(hot.contains("icmp uge i32 %lookup0top, 8"));
                    assert!(hot.contains("icmp uge i32 %lookup1top, 8"));
                    assert!(hot.contains("getelementptr i8, ptr %lookup1, i64"));
                }
            },
        );
    }
}

#[test]
fn unrolled_byte_lookup_displacements() {
    for bias in [0, 1i32 << 20] {
        let (name, code) = case("byte lookup displacements", move |a| {
            let mut top = a.create_label();
            a.mov(ebp, 2)?;
            a.set_label(&mut top)?;
            for j in (0..8).rev() {
                a.movzx(eax, byte_ptr(esi + bias + j))?;
                a.mov(ah, dh)?;
                a.mov(al, byte_ptr(ebx + eax))?;
                a.mov(byte_ptr(edi + bias + j), al)?;
                a.add(edx, ecx)?;
            }
            a.add(esi, 8)?;
            a.add(edi, 8)?;
            a.dec(ebp)?;
            a.jnz(top)?;
            a.ret()
        });
        check_ir(
            "unrolled_byte_lookup_displacements",
            vec![fun(&name, code, vec![])],
            16,
            &Hooks {
                prep: &|k, ctx| {
                    // In the second case both additions wrap to low
                    // memory. Both copies must observe aliased stores.
                    ctx.cpu.regs.esi = (DATA + 32).wrapping_sub(bias as u32);
                    ctx.cpu.regs.edi =
                        (DATA + [0, 31, 32, 33][k / 2 % 4]).wrapping_sub(bias as u32);
                    ctx.cpu.regs.ebx = DATA;
                    ctx.cpu.regs.edx = 0;
                    ctx.cpu.regs.ecx = 1;
                    for i in 0..80 {
                        ctx.memory
                            .write::<u8>(DATA + i, ((i ^ k as u32) & 15) as u8);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (hot, ordinary) = ll.split_once("define internal i64").unwrap();
                assert!(hot.contains("_base4fits"));
                assert!(hot.contains("_base5fits"));
                assert!(hot.contains("label %b1_wrap"));
                assert!(!ordinary.contains("_base4fits"));
            },
        );
    }
}
