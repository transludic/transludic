//! tc x87 windows (2719). Check code shape as well as the executed state: the former
//! per-op lowering alone would also pass the interpreter comparisons.

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, Fun, Hooks, SPAN, check_ir, fun};
use iced_x86::code_asm::*;

fn windows(ll: &str) -> usize {
    ll.matches("call void @x87_slow_").count()
}

#[test]
fn tc_x87_window_isolated_sign() {
    let (name, body) = case("standalone sign operations", |a| {
        let mut positive = a.create_label();
        a.test(ebx, 1)?;
        a.jz(positive)?;
        a.fchs()?;
        a.ret()?;
        a.set_label(&mut positive)?;
        a.fabs()?;
        a.ret()
    });
    let values = [
        (-0.0f64).to_bits(),
        0,
        (-3.75f64).to_bits(),
        f64::NEG_INFINITY.to_bits(),
        0xfff0_0000_0000_0007,
        0x7ff8_0000_0000_0009,
    ];
    check_ir(
        "tc_x87_window_isolated_sign",
        vec![fun(&name, body, vec![])],
        2 * 9 * values.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ebx = (k % 2) as u32;
                let f = &mut ctx.cpu.fpu;
                f.st_top = (k / 2) % 9;
                f.control = [0x027f, 0x007f, 0x0a7f, 0x0c7f][(k / 2) % 4];
                f.st = [f64::from_bits(values[k / 18]); 8];
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert_eq!(windows(ll), 0);
            assert!(!ll.contains("load atomic i16, ptr @tcir_x87_pc_force"));
            assert!(ll.contains("xor i64") && ll.contains("and i64"));
        },
    );
}

#[test]
fn tc_x87_window_repeated_inputs() {
    use crate::tests_tcexec_parallel::copies;
    for dynamic in [false, true] {
        let (name, body) = case("repeated words across output stores", move |a| {
            a.and(edi, -8)?;
            for i in 0..8u32 {
                a.fld(qword_ptr(esi + 0x100000 + (i % 2) * 8))?;
                a.fmul(qword_ptr(edx + (i % 4) * 8))?;
                if i == 1 {
                    a.add(ebx, 7)?;
                    a.mov(dword_ptr(edi - 4), ebx)?;
                    if dynamic {
                        // An unknown store address prevents the proof.
                        a.mov(dword_ptr(edi + ecx), ebx)?;
                    }
                }
                a.fld(qword_ptr(edx + 8))?;
                a.faddp(st1, st0)?;
                a.fstp(qword_ptr(edi + i * 8))?;
            }
            a.rep().movsd()?;
            a.ret()
        });
        check_ir(
            "tc_x87_window_repeated_inputs",
            vec![fun(&name, body, vec![])],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    // Alternate scheduler modes. The initial input calculation
                    // wraps but the resulting stream is entirely in guest RAM.
                    let i = k / 2;
                    ctx.cpu.regs.esi = (DATA + 16).wrapping_sub(0x100000);
                    ctx.cpu.regs.edx = DATA + 96;
                    // The first two overlap double outputs, the third only the
                    // integer spill. Other inputs exercise the disjoint path.
                    ctx.cpu.regs.edi = DATA + [24, 104, 128, 256, 256, 256][i % 6];
                    ctx.cpu.regs.ecx = 0;
                    ctx.cpu.fpu.st_top = if i >= 18 { 0 } else { 8 };
                    ctx.cpu.fpu.control = if (12..18).contains(&i) {
                        0x0e7f
                    } else {
                        0x027f
                    };
                    let a = [1.5f64.to_bits(), (-0.0f64).to_bits(), 0x7ff0_0000_0000_0007];
                    ctx.memory.write::<u64>(DATA + 16, a[i % 3]);
                    ctx.memory.write::<f64>(DATA + 24, -3.75);
                    for j in 0..4 {
                        ctx.memory.write::<f64>(DATA + 96 + j * 8, j as f64 + 0.25);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(copies(ll, "window"), usize::from(!dynamic));
                if !dynamic {
                    assert_eq!(ll.matches("orderedsrc = load volatile double").count(), 24);
                    assert_eq!(ll.matches("fastsrc = load double").count(), 6);
                }
            },
        );
    }
}

#[test]
fn tc_x87_window_guards() {
    let (name, body) = case("push overflow, deep st(i), chop and nearest", |a| {
        a.fld(qword_ptr(esi))?;
        a.fadd_2(st0, st2)?;
        a.fistp(dword_ptr(edi))?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            let f = &mut ctx.cpu.fpu;
            f.st_top = [0, 8, 6, 6][k];
            f.st = [0.0; 8];
            f.st[7] = 1.0;
            f.control = if k == 2 { 0x0e7f } else { 0x027f };
            ctx.memory.write::<f64>(DATA, 2.75);
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_guards",
        vec![fun(&name, body, vec![])],
        4,
        &hooks,
        false,
        |ll| {
            assert_eq!(windows(ll), 1);
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("@llvm.roundeven.f64(double %"));
            assert!(!hot.contains("call double @llvm.trunc.f64"));
            assert!(ll.contains("call double @llvm.trunc.f64"));
            // The window's own control word test (llvm_x87.rs window_guard); that it has the PC
            // force in is pc_tests' check, in every module.
            assert!(
                hot.lines().any(|l| l.contains("_x87")
                    && l.contains("cw = and i32 ")
                    && l.ends_with("cwf, 3584")),
                "{hot}"
            );
        },
    );
}

#[test]
fn tc_x87_window_frndint() {
    let values = [
        0.0,
        -0.0,
        f64::from_bits(1),
        -f64::from_bits(1),
        0.5,
        -0.5,
        1.5,
        -1.5,
        2.5,
        -2.5,
        12.75,
        -12.75,
        16_777_217.25,
        f64::MAX,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(0xfff8_0123_4567_89ab),
        f64::from_bits(0x7ff0_0000_0000_0001),
    ];
    for exact in [false, true] {
        let (name, body) = case("FRNDINT with live precision and rounding direction", |a| {
            a.fld(qword_ptr(esi))?;
            a.frndint()?;
            a.fstp(qword_ptr(edi))?;
            a.fld(qword_ptr(edi))?;
            a.ret()
        });
        check_ir(
            "tc_x87_window_frndint",
            vec![fun(&name, body, vec![])],
            16 * 2 * values.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.control = 0x7f | (((k / values.len()) as u16 & 15) << 8);
                    ctx.cpu.fpu.st_top = if k < 16 * values.len() { 8 } else { 0 };
                    ctx.memory.write::<f64>(DATA, values[k % values.len()]);
                },
                ..Hooks::none()
            },
            exact,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("switch i32 %b0_"));
                assert!(hot.contains("call double @llvm.floor.f64"));
                assert!(!hot.contains("plain = icmp"));
                assert_eq!(windows(ll), usize::from(!exact));
            },
        );
    }
}

#[test]
fn tc_x87_window_return() {
    let (name, body) = case("terminal arithmetic with integer live-outs", |a| {
        a.mov(eax, dword_ptr(esi + 16))?;
        a.inc(dword_ptr(esi + 16))?;
        a.fld(qword_ptr(esi))?;
        a.fadd(qword_ptr(esi + 8))?;
        a.inc(eax)?;
        a.fmul(qword_ptr(esi))?;
        a.fsub(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_return",
        vec![fun(&name, body, vec![])],
        12,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [0, 1, 7, 8][k % 4];
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 4];
                ctx.cpu.fpu.st = [0.75; 8];
                ctx.memory.write::<f64>(DATA, 1.5);
                ctx.memory.write::<f64>(DATA + 8, f64::EPSILON);
                ctx.memory.write::<u32>(DATA + 16, 0x7fff_ffff);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("tail call i64 @x87_return_"));
            assert!(hot.contains("fmul double"));
            assert!(!hot.contains("_vo"), "balanced TOP should stay in place");
            assert!(!hot.contains("%x87out"));
            assert!(ll.contains("call double @tcir_x87"));
        },
    );
}

#[test]
fn tc_x87_window_return_after_call() {
    for pending in [false, true] {
        let (name, body) = case("terminal arithmetic after a call", move |a| {
            a.call((CODE + SPAN) as u64)?;
            if pending {
                let mut done = a.create_label();
                a.add(esi, 8)?;
                a.jnz(done)?;
                a.ret()?;
                a.set_label(&mut done)?;
            }
            a.fld(qword_ptr(esi))?;
            a.fadd(qword_ptr(esi + 8))?;
            a.fmul(qword_ptr(esi))?;
            a.fsub(qword_ptr(esi + 8))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        let (_, callee) = case("adjust source and set precision", |a| {
            a.fldcw(word_ptr(esi + 32))?;
            a.add(esi, 8)?;
            a.ret()
        });
        check_ir(
            "tc_x87_window_return_after_call",
            vec![fun(&name, body, vec![callee])],
            6,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = [8, 0][k % 2];
                    ctx.memory
                        .write::<u16>(DATA + 32, [0x027f, 0x0a7f, 0x0e7f][k / 2]);
                    for i in 0..4 {
                        ctx.memory.write::<f64>(DATA + i * 8, i as f64 + 0.25);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let before = ll.split_once("tail call i64 @x87_return_").unwrap().0;
                let guard = before.rsplit_once("slow:\n").unwrap().1;
                assert_eq!(guard.contains("store i32 %b"), pending);
            },
        );
    }
}

#[test]
fn tc_x87_window_return_pending() {
    let (name, body) = case("terminal arithmetic after a push in another block", |a| {
        let mut done = a.create_label();
        a.fld1()?;
        a.test(eax, eax)?;
        a.jz(done)?;
        a.fld(qword_ptr(esi))?;
        a.fadd(qword_ptr(esi + 8))?;
        a.fmul(qword_ptr(esi))?;
        a.fsub(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_return_pending",
        vec![fun(&name, body, vec![])],
        4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = 1;
                ctx.cpu.fpu.st_top = [8, 2][k % 2];
                ctx.cpu.fpu.control = [0x027f, 0x0e7f][k / 2];
                ctx.memory.write::<f64>(DATA, 1.5);
                ctx.memory.write::<f64>(DATA + 8, 0.75);
            },
            ..Hooks::none()
        },
        false,
        |ll| assert!(ll.contains("tail call i64 @x87_return_")),
    );
}

#[test]
fn tc_x87_window_transfers() {
    // Control words with PC = 24: the default force (tests_exec::pc_scope), whatever other tests set.
    let _pc = crate::tests_exec::pc_scope(false);
    let (name, body) = case(
        "transfers and comparisons ignore precision and rounding",
        |a| {
            a.fld(qword_ptr(esi))?;
            a.fcom(dword_ptr(esi + 8))?;
            a.fstp(qword_ptr(edi))?;
            a.fnstsw(ax)?;
            a.ret()
        },
    );
    check_ir(
        "tc_x87_window_transfers",
        vec![fun(&name, body, vec![])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = if k < 4 { 8 } else { 0 };
                ctx.cpu.fpu.control = [0x0c7f, 0x007f, 0x047f, 0x027f][k % 4];
                ctx.memory.write::<f64>(DATA, 1.0 + f64::EPSILON);
                ctx.memory.write::<f32>(DATA + 8, 1.0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert_eq!(windows(ll), 1);
            assert!(ll.contains("range = icmp ule"));
            assert!(!ll.contains("plain = icmp eq"));
        },
    );
}

#[test]
fn tc_x87_window_compare_discard() {
    for carry in [false, true] {
        let (name, body) = case("discard the second operand before TEST AH", move |a| {
            let mut skip = a.create_label();
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fcomp_2(st0, st1)?;
            a.fnstsw(ax)?;
            a.fstp(st0)?;
            if carry {
                a.test(ah, 1)?;
                a.jnz(skip)?;
            } else {
                a.test(ah, 5)?;
                a.jp(skip)?;
            }
            a.mov(edx, 1)?;
            a.set_label(&mut skip)?;
            a.ret()
        });
        let values = [-1.0, -0.0, 0.0, 1.0, f64::INFINITY, f64::NAN];
        check_ir(
            "tc_x87_window_compare_discard",
            vec![fun(&name, body, vec![])],
            values.len() * values.len() * 2,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = if k < values.len() * values.len() {
                        8
                    } else {
                        5
                    };
                    ctx.memory.write::<f64>(DATA, values[k % values.len()]);
                    ctx.memory
                        .write::<f64>(DATA + 8, values[k / values.len() % values.len()]);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("fcond"));
                assert!(hot.contains("fcmp olt double"));
            },
        );
    }
}

#[test]
fn tc_x87_window_comparison_leaf() {
    let (name, body) = case("ordered less-than from the x87 status", |a| {
        let mut no = a.create_label();
        a.fld(qword_ptr(esi))?;
        a.fcomp(qword_ptr(esi + 8))?;
        a.fnstsw(ax)?;
        a.test(ah, 5)?;
        a.jp(no)?;
        a.mov(al, 1)?;
        a.ret()?;
        a.set_label(&mut no)?;
        // Preserve the TEST flags on both edges, including unordered.
        a.mov(al, 0)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_comparison_leaf",
        vec![fun(&name, body, vec![])],
        16,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [8, 4, 1, 0][k / 4];
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x047f, 0x0c7f][k / 4];
                ctx.memory
                    .write::<f64>(DATA, [-1.0, -0.0, 1.0, f64::NAN][k % 4]);
                ctx.memory.write::<f64>(DATA + 8, 0.0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let (hot, cold) = ll.split_once("define internal").unwrap();
            assert!(hot.contains("%origin = getelementptr double"));
            assert!(hot.contains("fcond"));
            assert!(hot.contains("fflags"));
            assert!(hot.contains("fcmp ult double"));
            assert!(hot.contains("fcmp ueq double"));
            assert!(hot.contains("fcmp olt double"));
            // No conditional reload here. Compare the raw memory operand.
            assert!(
                hot.lines()
                    .any(|l| l.contains("fcmp olt double") && l.ends_with("src"))
            );
            assert!(!hot.contains("%pc_rc"));
            assert_eq!(windows(hot), 0);
            assert_eq!(windows(cold), 1);
        },
    );
}

#[test]
fn tc_x87_window_arithmetic_leaf() {
    let (name, body) = case("arithmetic across two comparison branches", |a| {
        let mut negative = a.create_label();
        let mut done = a.create_label();
        a.fld(qword_ptr(esi))?;
        a.fmul(qword_ptr(esi + 8))?;
        a.fst(qword_ptr(edi))?;
        a.fcom(qword_ptr(esi + 16))?;
        a.fnstsw(ax)?;
        a.test(ah, 5)?;
        a.jnp(negative)?;
        a.fsqrt()?;
        a.fcom(qword_ptr(esi + 24))?;
        a.fnstsw(ax)?;
        a.test(ah, 0x41)?;
        a.jz(done)?;
        a.fadd(qword_ptr(esi + 8))?;
        a.jmp(done)?;
        a.set_label(&mut negative)?;
        a.fchs()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_arithmetic_leaf",
        vec![fun(&name, body, vec![])],
        32,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [8, 3, 8, 8][k / 8];
                ctx.cpu.fpu.control = [0x027f, 0x027f, 0x007f, 0x0a7f][k / 8];
                ctx.memory.write::<f64>(
                    DATA,
                    [-9.0, -0.0, 1.0, 4.0, 16.0, f64::NAN, f64::INFINITY, 0.1][k % 8],
                );
                ctx.memory.write::<f64>(DATA + 8, 1.0);
                ctx.memory.write::<f64>(DATA + 16, 0.0);
                ctx.memory.write::<f64>(DATA + 24, 2.0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let (hot, cold) = ll.split_once("define internal").unwrap();
            assert!(hot.contains("%fixed = and i1 %initial, %plain"));
            assert!(hot.contains("call double @llvm.sqrt.f64"));
            assert!(hot.contains("fcond"));
            assert_eq!(windows(hot), 0);
            assert!(windows(cold) >= 3);
        },
    );
}

#[test]
fn tc_x87_window_state() {
    let (name, body) = case("callee reads CC and st, side exit and fallthrough", |a| {
        a.fld1()?;
        a.fldz()?;
        a.fcom_2(st0, st1)?;
        a.call((CODE + SPAN) as u64)?;
        a.faddp(st1, st0)?;
        a.test(ebx, 1)?;
        a.jnz((CODE + 2 * SPAN) as u64)?;
        a.fchs()?;
        a.ret()
    });
    let callee = case("consume flags, change st0", |a| {
        a.fnstsw(word_ptr(edi))?;
        a.fadd_2(st0, st1)?;
        a.ret()
    })
    .1;
    let exit = case("consume the side exit's st0", |a| {
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    })
    .1;
    let f = Fun {
        leaves: true,
        ..fun(&name, body, vec![callee, exit])
    };
    check_ir(
        "tc_x87_window_state",
        vec![f],
        8,
        &Hooks::none(),
        false,
        |ll| {
            // The fallthrough FCHS uses the clamped slot directly.
            assert_eq!(windows(ll), 2);
            assert!(ll.contains("xor i64"));
        },
    );
}

#[test]
fn tc_x87_window_rename() {
    let (name, body) = case("fld st, fxch and fst st", |a| {
        a.fld1()?;
        a.fldz()?;
        a.fld(st1)?;
        a.fxch(st0, st1)?;
        a.fst(st2)?;
        a.fsubp(st1, st0)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_rename",
        vec![fun(&name, body, vec![])],
        8,
        &Hooks::none(),
        false,
        |ll| {
            assert_eq!(windows(ll), 1);
            let hot = ll.split("define internal").next().unwrap();
            assert!(!hot.contains("load double,"));
            // Include the stale slot of the popped register, observable through a state image.
            assert_eq!(hot.matches("store double ").count(), 3);
        },
    );
}

#[test]
fn tc_x87_window_exact_nan() {
    // tests_x87nan's native probe: the larger of two quiet significands wins, even
    // for subtraction with the smaller one in st(0).
    let (name, body) = case("qA - qB", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsub(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|_, ctx| {
            ctx.memory.write::<u64>(DATA, 0x7ff8_0000_0000_0001);
            ctx.memory.write::<u64>(DATA + 8, 0x7ffc_0000_0000_0000);
        },
        oracle: &|_, _, out, _| {
            assert_eq!(
                out.mem[0x100..0x108],
                0x7ffc_0000_0000_0000u64.to_le_bytes()
            );
            vec![]
        },
    };
    check_ir(
        "tc_x87_window_exact_nan",
        vec![fun(&name, body, vec![])],
        1,
        &hooks,
        true,
        |ll| {
            assert_eq!(windows(ll), 0);
            assert!(ll.contains("call i64 @tcir_x87_nan("));
            assert_eq!(ll.matches("define internal i64 @tcir_x87_nan(").count(), 1);
            assert!(ll.contains("call double @tcir_x87"));
        },
    );
    // The same operation in default mode has no payload-selection code on the hot path.
    let (name, body) = case("plain subtraction", |a| {
        a.fld(qword_ptr(esi + 0x80))?;
        a.fsub(qword_ptr(esi + 0x88))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_plain",
        vec![fun(&name, body, vec![])],
        4,
        &Hooks::none(),
        false,
        |ll| {
            assert_eq!(windows(ll), 1);
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("fsub double"));
            assert!(!hot.contains("select i1"));
        },
    );
}

#[test]
fn tc_x87_successor_load() {
    const ROOT: u32 = DATA + 128;
    for (saved, same) in [(false, false), (true, false), (false, true)] {
        let (name, body) = case("ordered x87 successor loads", move |a| {
            let mut again = a.create_label();
            let mut right = a.create_label();
            let mut joined = a.create_label();
            a.set_label(&mut again)?;
            a.fld(dword_ptr(edx + 8))?;
            a.fsub(dword_ptr(DATA))?;
            a.fcomp(dword_ptr(DATA + 4))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jp(right)?;
            a.mov(edx, dword_ptr(edx))?;
            if saved {
                a.mov(byte_ptr(DATA + 12), 1)?;
            }
            a.jmp(joined)?;
            a.set_label(&mut right)?;
            a.mov(edx, dword_ptr(edx + if same { 0 } else { 4 }))?;
            if saved {
                a.mov(byte_ptr(DATA + 12), 0)?;
            }
            a.set_label(&mut joined)?;
            a.test(edx, edx)?;
            a.jnz(again)?;
            a.ret()
        });
        let keys = [
            -1.0,
            1.0,
            0.0,
            -0.0,
            f32::from_bits(1),
            -f32::from_bits(1),
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NAN,
        ];
        check_ir(
            "tc_x87_successor_load",
            vec![fun(&name, body, vec![])],
            keys.len() * 3,
            &Hooks {
                prep: &|k, ctx| {
                    let i = k % keys.len();
                    ctx.cpu.regs.edx = ROOT;
                    ctx.cpu.fpu.st_top = if k >= 2 * keys.len() { 6 } else { 8 };
                    ctx.cpu.fpu.control = if (keys.len()..2 * keys.len()).contains(&k) {
                        0x067f
                    } else {
                        0x027f
                    };
                    ctx.memory
                        .write::<f32>(DATA, if i == 7 { f32::INFINITY } else { 0.0 });
                    ctx.memory
                        .write::<f32>(DATA + 4, if i == 1 { 2.0 } else { 0.0 });
                    for n in 0..3 {
                        let p = ROOT + 12 * n;
                        ctx.memory
                            .write::<u32>(p, if n == 0 { ROOT + 12 } else { 0 });
                        ctx.memory
                            .write::<u32>(p + 4, if n == 0 { ROOT + 24 } else { 0 });
                        ctx.memory
                            .write::<f32>(p + 8, keys[(i + n as usize) % keys.len()]);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(
                    hot.matches("call void @llvm.sideeffect()").count(),
                    usize::from(!same && !saved)
                );
                assert_eq!(
                    ll.contains("declare void @llvm.sideeffect()"),
                    !same && !saved
                );
            },
        );
    }
}

/// The back edge has the same TOP on every trip. Only entry with an empty stack and the
/// plain control word can use the fixed slots. The other runs use the window guards.
#[test]
fn tc_x87_window_loop() {
    let (name, body) = case("balanced loop with a live carry and a result in st0", |a| {
        let mut again = a.create_label();
        a.fld1()?;
        a.set_label(&mut again)?;
        a.fld(st0)?;
        a.add(eax, 7)?;
        a.dec(ecx)?;
        a.faddp(st1, st0)?;
        a.jnz(again)?;
        a.setb(dl)?;
        a.fst(qword_ptr(edi))?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.regs.eax = if k % 2 == 0 { u32::MAX - 16 } else { 17 };
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_loop",
        vec![fun(&name, body, vec![])],
        16,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("fadd double"));
            assert_eq!(windows(hot), 0);
            assert_eq!(windows(ll), 3);
            assert!(hot.contains("%vst = alloca [64 x i8]"));
            assert!(ll.contains("%vst = getelementptr inbounds i8, ptr %st, i64 56"));
        },
    );
}

#[test]
fn tc_x87_window_balanced_loop() {
    // The divide can fault and resume with a different TOP and control
    // word. Only the inner loop is eligible for one guard.
    let (name, body) = case("local guard after a possible divide fault", |a| {
        let mut again = a.create_label();
        a.xor(edx, edx)?;
        a.div(ebx)?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(esi + 0x10000))?;
        a.fmul(qword_ptr(esi + 0x10008))?;
        a.fadd(qword_ptr(esi + 0x10010))?;
        a.fsub(qword_ptr(esi + 0x10018))?;
        a.fadd(qword_ptr(edi))?;
        a.fstp(qword_ptr(edi))?;
        a.add(esi, 8)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.regs.ecx = [1, 5][k % 2];
            ctx.cpu.regs.ebx = [0, 3][k / 2 % 2];
            ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 4 % 3];
            ctx.cpu.fpu.st_top = [8, 3, 0][k / 12 % 3];
            // Two more runs start across zero. With five trips, ESI
            // itself wraps and the later trips may rejoin the fast path.
            let base = if k < 36 { DATA } else { 0xfff0 };
            ctx.cpu.regs.esi = base.wrapping_sub(0x10000);
            for j in 0..8 {
                ctx.memory.write::<f64>(base + 8 * j, 1.1 + j as f64);
            }
            ctx.memory.write::<f64>(ctx.cpu.regs.edi, 2.5);
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_balanced_loop",
        vec![fun(&name, body, vec![])],
        38,
        &hooks,
        false,
        |ll| {
            assert!(ll.contains("call i32 @tcir_divide_error"));
            assert!(ll.contains("x87loop"));
            assert!(ll.contains("stream4fits = icmp ule i64"));
            assert!(ll.contains("_base4, i64 65560"));
            assert!(ll.contains("_p1fast = phi i32"));
            assert!(ll.contains("fmul double"));
        },
    );
}

#[test]
fn tc_x87_window_displacements() {
    let (name, body) = case("resume a loop with a live x87 value on address wrap", |a| {
        let mut again = a.create_label();
        a.mov(ecx, 3)?;
        a.fld1()?;
        a.set_label(&mut again)?;
        for k in 0..5u32 {
            a.fadd(qword_ptr(eax + 0x10000 + 8 * k))?;
        }
        a.fst(qword_ptr(edi))?;
        a.mov(eax, edx)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.fpu.control = 0x027f;
            ctx.cpu.regs.eax = DATA - 0x10000;
            // The second trip's base wraps back into low guest memory.
            ctx.cpu.regs.edx = if k == 0 { DATA - 0x10000 } else { 0xffff_8000 };
            for j in 0..5 {
                ctx.memory.write::<f64>(DATA + j * 8, 3.0);
                ctx.memory.write::<f64>(0x8000 + j * 8, 5.0);
            }
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_displacements",
        vec![fun(&name, body, vec![])],
        2,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("_wrap:"));
            assert!(hot.contains("_base0, i64 65544"));
        },
    );
}

#[test]
fn tc_x87_window_argument() {
    let (name, body) = case("branch with an x87 argument at any valid depth", |a| {
        let mut join = a.create_label();
        a.fld(st0)?;
        a.test(ebx, 1)?;
        a.jnz(join)?;
        a.fchs()?;
        a.set_label(&mut join)?;
        // Return TOP to its entry value after the push in the first block.
        a.faddp(st1, st0)?;
        a.fst(qword_ptr(edi))?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.regs.ebx = k as u32 & 1;
            let f = &mut ctx.cpu.fpu;
            f.st_top = (k / 2) % 9;
            f.control = if k < 18 { 0x027f } else { 0x0e7f };
            f.st = std::array::from_fn(|i| i as f64 + 1.5);
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_argument",
        vec![fun(&name, body, vec![])],
        36,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(windows(hot), 0);
            // The general copy guards FLD and FADDP/FST, leaving FCHS direct.
            assert_eq!(windows(ll), 2);
            assert!(hot.contains("sub i32 %top, 1"));
            assert!(hot.contains("icmp ule i32 %adjusted, 6"));
            assert!(hot.contains("getelementptr double, ptr %origin, i64 -1"));
        },
    );
}

#[test]
fn tc_x87_window_status() {
    let (name, body) = case("fnstsw observes a compare and pop in a loop", |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        a.fld1()?;
        a.fldz()?;
        a.fnstsw(word_ptr(edi))?;
        a.fcomp_2(st0, st1)?;
        a.fnstsw(ax)?;
        a.fstp(qword_ptr(edi + 8))?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.fpu.st_top = if k == 0 { 8 } else { 5 };
            ctx.cpu.fpu.control = 0x027f;
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_status",
        vec![fun(&name, body, vec![])],
        2,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("fcmp olt double"));
            assert_eq!(windows(hot), 0);
            assert_eq!(windows(ll), 3);
        },
    );
}

#[test]
fn tc_x87_loop_preserved_eax() {
    for overwrite in [false, true] {
        let (name, body) = case("EAX around a comparison loop", move |a| {
            let mut again = a.create_label();
            let mut next = a.create_label();
            let mut done = a.create_label();
            a.mov(eax, dword_ptr(esi + 8))?;
            a.test(ecx, ecx)?;
            a.jz(done)?;
            a.set_label(&mut again)?;
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.test(ah, 1)?;
            a.jz(next)?;
            if overwrite {
                a.mov(eax, edx)?;
            } else {
                a.mov(al, 1)?;
            }
            a.set_label(&mut next)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        check_ir(
            "tc_x87_loop_preserved_eax",
            vec![fun(&name, body, vec![])],
            36,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.ecx = [0, 1, 4][k % 3];
                    ctx.cpu.regs.edx = 0x6543_2100;
                    ctx.cpu.fpu.st_top = [8, 4][k / 9 % 2];
                    ctx.cpu.fpu.control = [0x027f, 0x0e7f][k / 18];
                    ctx.memory
                        .write::<f32>(DATA, [-1.0, 0.0, f32::NAN][k / 3 % 3]);
                    ctx.memory.write::<f32>(DATA + 4, 0.0);
                    ctx.memory.write::<u32>(DATA + 8, 0xabcd_1234);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("%fixed ="));
                assert_eq!(
                    hot.lines()
                        .any(|l| l.contains("and i32 %b0_v") && l.ends_with(", -65536")),
                    !overwrite
                );
            },
        );
    }
}

#[test]
fn tc_x87_window_compare_reload() {
    let (name, body) = case("ordered maximum keeps the first operand on a tie", |a| {
        let mut skip = a.create_label();
        a.fld(qword_ptr(esi))?;
        a.fcom(qword_ptr(esi + 8))?;
        a.fnstsw(ax)?;
        a.test(ah, 5)?;
        a.jp(skip)?;
        a.fstp(st0)?;
        a.fld(qword_ptr(esi + 8))?;
        a.set_label(&mut skip)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let values = [
        0x7ff0_0000_0000_0123u64,
        0xfff8_1111_2222_3333,
        (-0.0f64).to_bits(),
        0,
        1,
        (-1.0f64).to_bits(),
        1.0f64.to_bits(),
        f64::NEG_INFINITY.to_bits(),
        f64::INFINITY.to_bits(),
    ];
    check_ir(
        "tc_x87_window_compare_reload",
        vec![fun(&name, body, vec![])],
        values.len() * values.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.memory.write::<u64>(DATA, values[k / values.len()]);
                ctx.memory.write::<u64>(DATA + 8, values[k % values.len()]);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(
                hot.lines()
                    .any(|l| l.contains("fcmp olt double") && l.ends_with("quiet"))
            );
            assert_eq!(windows(hot), 0);
        },
    );
}

#[test]
fn tc_x87_window_register_fcc() {
    let values = [
        0.0,
        -0.0,
        -1.0,
        1.0,
        f64::from_bits(1),
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        f64::from_bits(0x7ff0_0000_0000_0013),
    ];
    for mask in [1, 5, 0x40] {
        let (name, body) = case("FCOMPP followed by TEST AH", move |a| {
            let mut done = a.create_label();
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fcompp()?;
            a.fnstsw(ax)?;
            a.test(ah, mask)?;
            // Bit zero includes unordered. Odd parity of bits zero and
            // two selects ordered less-than. Bit six tests neither.
            if mask == 5 {
                a.jp(done)?;
            } else {
                a.jnz(done)?;
            }
            a.mov(ebx, 7)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        check_ir(
            "tc_x87_window_register_fcc",
            vec![fun(&name, body, vec![])],
            2 * values.len() * values.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.eax = 0x89ab_ffff;
                    ctx.cpu.fpu.st_top = if k % 2 == 0 { 8 } else { 3 };
                    ctx.memory.write::<f64>(DATA, values[k / 2 % values.len()]);
                    ctx.memory
                        .write::<f64>(DATA + 8, values[k / 2 / values.len()]);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                let suffix = match mask {
                    1 => "ult",
                    5 => "lt",
                    _ => "un",
                };
                assert!(
                    hot.lines().any(|line| {
                        let Some((value, rest)) = line.trim().split_once(" = select i1 ") else {
                            return false;
                        };
                        rest.starts_with(&format!("{value}{suffix}, i32 "))
                    }),
                    "missing {suffix} select for {mask:#x}"
                );
            },
        );
    }
}

#[test]
fn tc_x87_window_pair_fcc() {
    for overwrite in [false, true] {
        let (name, body) = case("ordered <= and the complementary branch", move |a| {
            let mut done = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.test(ah, 0x41)?;
            if overwrite {
                // TEST still controls the branch, but EAX no longer holds FCC.
                a.mov(eax, edx)?;
            }
            a.jnp(done)?;
            a.fld(dword_ptr(esi + 4))?;
            a.fcomp(dword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.test(ah, 0x41)?;
            if overwrite {
                // TEST still controls the branch, but EAX no longer holds FCC.
                a.mov(eax, edx)?;
            }
            a.jp(done)?;
            a.add(ebx, 1)?;
            a.set_label(&mut done)?;
            a.add(ebp, 1)?;
            a.ret()
        });
        let values = [0.0, -0.0, -1.0, 1.0, f32::NAN, f32::INFINITY];
        check_ir(
            "tc_x87_window_pair_fcc",
            vec![fun(&name, body, vec![])],
            2 * values.len() * values.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.eax = 0x89ab_ffff;
                    ctx.cpu.regs.edx = 0x1357_ffff;
                    ctx.cpu.fpu.st_top = if k & 1 == 0 { 8 } else { 3 };
                    let a = values[k / 2 % values.len()];
                    let b = values[k / 2 / values.len()];
                    ctx.memory.write::<f32>(DATA, a);
                    ctx.memory.write::<f32>(DATA + 4, b);
                    ctx.memory.write::<f32>(DATA + 8, 0.0);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                let pairs = hot
                    .lines()
                    .filter(|s| s.contains("pair_fcc") && s.contains(" = select i1"));
                assert_eq!(pairs.count(), if overwrite { 0 } else { 4 });
            },
        );
    }
}

#[test]
fn tc_x87_window_taken_fcc() {
    let (name, body) = case("comparison edges share a return", |a| {
        let mut done = a.create_label();
        for i in 0..6u32 {
            a.fld(dword_ptr(esi + 4 * i))?;
            a.fcomp(dword_ptr(esi + 24))?;
            a.fnstsw(ax)?;
            a.test(ah, [0x41, 5, 0x44, 4, 0x41, 0x41][i as usize])?;
            match i {
                0 => a.jz(done)?,  // greater
                1 => a.jnp(done)?, // less
                2 => a.jnp(done)?, // equal
                3 => a.jnz(done)?, // unordered
                4 => a.jnz(done)?, // multiple outcomes including unordered
                _ => {
                    // This branch still tests the comparison, but AX is
                    // no longer a copy of its condition bits.
                    a.mov(eax, edx)?;
                    a.jz(done)?;
                }
            }
        }
        a.inc(ebx)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let inputs = [
        [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, -1.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, -0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, f32::NAN, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0, f32::NAN, 0.0],
        [0.0, 0.0, 1.0, 0.0, 1.0, 1.0],
        [f32::NAN, f32::NAN, f32::NAN, 0.0, 1.0, -1.0],
        [f32::INFINITY, 0.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, f32::NEG_INFINITY, 0.0, 0.0, 0.0, 0.0],
    ];
    check_ir(
        "tc_x87_window_taken_fcc",
        vec![fun(&name, body, vec![])],
        2 * inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = 0xcdef_1234;
                ctx.cpu.regs.edx = 0x2468_ffff;
                ctx.cpu.fpu.st_top = if k < inputs.len() { 8 } else { 5 };
                for (i, x) in inputs[k % inputs.len()].into_iter().enumerate() {
                    ctx.memory.write::<f32>(DATA + i as u32 * 4, x);
                }
                ctx.memory.write::<f32>(DATA + 24, 0.0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            let known = hot
                .lines()
                .filter(|s| s.contains("known_fcc") && s.contains("keep = and i32"));
            // Four uniquely taken edges and one uniquely greater fallthrough.
            assert_eq!(known.count(), 5);
        },
    );
}

#[test]
fn tc_x87_window_fallthrough_fcc() {
    for overwrite in [false, true] {
        let (name, body) = case("ordered less on fallthrough with live flags", move |a| {
            let mut done = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            if overwrite {
                a.mov(eax, edx)?;
            }
            a.jp(done)?;
            a.mov(ecx, eax)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let values = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            f32::from_bits(0x8000_0001),
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        check_ir(
            "tc_x87_window_fallthrough_fcc",
            vec![fun(&name, body, vec![])],
            2 * values.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.eax = 0x1234_ffff;
                    ctx.cpu.regs.edx = 0x5a5a_ffff;
                    ctx.cpu.fpu.st_top = if k % 2 == 0 { 8 } else { 5 };
                    ctx.memory.write::<f32>(DATA, values[k / 2]);
                    ctx.memory.write::<f32>(DATA + 4, 0.0);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                let known = hot
                    .lines()
                    .filter(|s| s.contains("known_fcc") && s.contains("keep = and i32"));
                assert_eq!(known.count(), usize::from(!overwrite));
            },
        );
    }
}

#[test]
fn tc_x87_window_called_comparison() {
    let (name, body) = case("comparison loop after a setup call", |a| {
        let mut again = a.create_label();
        let mut skip = a.create_label();
        let mut join = a.create_label();
        a.call((CODE + SPAN) as u64)?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(esi))?;
        a.fcomp(qword_ptr(esi + 8))?;
        a.fnstsw(ax)?;
        a.test(ah, 5)?;
        a.jp(skip)?;
        a.inc(ebx)?;
        a.jmp(join)?;
        a.set_label(&mut skip)?;
        a.dec(ebx)?;
        a.set_label(&mut join)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let (_, callee) = case("optionally leave a value on the stack", |a| {
        let mut done = a.create_label();
        a.cmp(byte_ptr(esi + 16), 0)?;
        a.je(done)?;
        a.fld1()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_called_comparison",
        vec![fun(&name, body, vec![callee])],
        16,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = 3;
                ctx.cpu.fpu.st_top = if k < 8 { 8 } else { 3 };
                ctx.cpu.fpu.control = 0x0a7f;
                let snan = f64::from_bits(0x7ff0_0000_0000_0042);
                ctx.memory
                    .write::<f64>(DATA, [-1.0, -0.0, 1.0, snan][k % 4]);
                ctx.memory.write::<f64>(DATA + 8, 0.0);
                ctx.memory.write::<u8>(DATA + 16, (k / 4 % 2) as u8);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(windows(hot), 0);
            assert_eq!(hot.matches("fcmp olt double").count(), 1);
            assert!(hot.contains("rest = tail call i64 @t_1000_windows"));
        },
    );
}

#[test]
fn tc_x87_window_unrolled_comparisons() {
    let (name, body) = case("unrolled comparisons after calls", |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        for _ in 0..9 {
            let mut skip = a.create_label();
            a.call((CODE + SPAN) as u64)?;
            a.fld1()?;
            a.fmul(qword_ptr(esi))?;
            a.fcomp(qword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jp(skip)?;
            a.inc(ebx)?;
            a.set_label(&mut skip)?;
        }
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let (_, callee) = case("optionally change precision on return", |a| {
        a.fldcw(word_ptr(esi + 16))?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_unrolled_comparisons",
        vec![fun(&name, body, vec![callee])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = 2;
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.memory
                    .write::<f64>(DATA, [-1.0, 0.0, 1.0, f64::NAN][k % 4]);
                ctx.memory.write::<f64>(DATA + 8, 0.0);
                ctx.memory.write::<u16>(DATA + 16, [0x027f, 0x007f][k / 4]);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(windows(hot), 0);
            assert_eq!(hot.matches("fcmp olt double").count(), 9);
            assert_eq!(
                hot.matches("rest = tail call i64 @t_1000_windows").count(),
                9
            );
        },
    );
}

#[test]
fn tc_x87_window_loop_with_setup_calls() {
    let (name, body) = case("conditional x87 addition after setup calls", |a| {
        let mut again = a.create_label();
        let mut store = a.create_label();
        for _ in 0..9 {
            a.call((CODE + SPAN) as u64)?;
        }
        a.set_label(&mut again)?;
        a.fild(dword_ptr(esi))?;
        a.test(ecx, 1)?;
        a.jz(store)?;
        a.fadd(qword_ptr(esi + 8))?;
        a.set_label(&mut store)?;
        a.fstp(qword_ptr(edi))?;
        a.add(edi, 8)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let (_, callee) = case("change the rounding mode after setup", |a| {
        a.fldcw(word_ptr(esi + 16))?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_loop_with_setup_calls",
        vec![fun(&name, body, vec![callee])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = 4;
                ctx.cpu.fpu.st_top = if k < 4 { 8 } else { 3 };
                ctx.cpu.fpu.control = 0x027f;
                ctx.memory
                    .write::<i32>(DATA, if k % 2 == 0 { 1 } else { -1 });
                ctx.memory.write::<f64>(DATA + 8, f64::EPSILON / 4.0);
                ctx.memory
                    .write::<u16>(DATA + 16, [0x027f, 0x0a7f][k / 2 % 2]);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(windows(hot), 0);
            assert!(hot.contains("sitofp i32"));
            assert!(hot.contains("fadd double"));
            assert_eq!(
                hot.matches("rest = tail call i64 @t_1000_windows").count(),
                9
            );
        },
    );
}

#[test]
fn tc_x87_integer_epilogue() {
    for arithmetic in [false, true] {
        let (name, body) = case("callee leaves a different x87 stack", move |a| {
            let mut again = a.create_label();
            a.push(ebx)?;
            a.mov(ecx, 3)?;
            a.fld1()?;
            a.set_label(&mut again)?;
            a.fadd(dword_ptr(esi))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(edi))?;
            a.call((CODE + SPAN) as u64)?;
            if arithmetic {
                a.fld1()?;
                a.fadd(dword_ptr(esi))?;
                a.fstp(qword_ptr(edi + 8))?;
            }
            a.pop(ebx)?;
            a.add(eax, 7)?;
            a.ret()
        });
        let (_, callee) = case("change both control and TOP", |a| {
            a.fldcw(word_ptr(esi + 4))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fld(qword_ptr(esi + 16))?;
            a.fcom_2(st0, st1)?;
            a.ret()
        });
        check_ir(
            "tc_x87_integer_epilogue",
            vec![fun(&name, body, vec![callee])],
            16,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = if k < 8 { 8 } else { 3 };
                    ctx.cpu.fpu.control = 0x027f;
                    ctx.memory.write::<f32>(DATA, 0.1);
                    ctx.memory.write::<u16>(DATA + 4, [0x027f, 0x0a7f][k % 2]);
                    ctx.memory.write::<f64>(DATA + 8, 0.0);
                    ctx.memory
                        .write::<f64>(DATA + 16, [-1.0, 0.0, 1.0, f64::NAN][k / 2 % 4]);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(windows(hot), 0);
                assert!(hot.contains("%valid_top = icmp"));
                assert_eq!(hot.contains("empty = icmp eq i32"), arithmetic);
                assert_eq!(
                    hot.contains("rest = tail call i64 @t_1000_windows"),
                    arithmetic
                );
            },
        );
    }
}

#[test]
fn tc_x87_window_after_call() {
    // Control words with PC = 24: the default force (tests_exec::pc_scope), whatever other tests set.
    let _pc = crate::tests_exec::pc_scope(false);
    let (name, body) = case("guard loop state after a call", |a| {
        let mut again = a.create_label();
        // More than four calls with fewer than two windows per call.
        // Every return can invalidate TOP or the arithmetic precision.
        for _ in 0..4 {
            a.fld1()?;
            a.fstp(st0)?;
            a.call((CODE + SPAN) as u64)?;
        }
        a.call((CODE + SPAN) as u64)?;
        a.fld1()?;
        a.set_label(&mut again)?;
        a.fadd(dword_ptr(esi))?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let (_, callee) = case("possibly return a float and change precision", |a| {
        let mut done = a.create_label();
        a.inc(ebx)?;
        a.fldcw(word_ptr(esi + 4))?;
        a.test(edx, edx)?;
        a.jz(done)?;
        a.fld1()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.fpu.control = 0x027f;
            ctx.cpu.regs.edx = (k & 1) as u32;
            ctx.memory.write::<u16>(DATA + 4, [0x027f, 0x007f][k / 2]);
            ctx.memory.write::<f32>(DATA, 0.1);
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_after_call",
        vec![fun(&name, body, vec![callee])],
        4,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(windows(hot), 0);
            assert!(hot.contains("rest = tail call i64 @t_1000_windows"));
            // Only physical slot seven is touched on any fixed path.
            let slots: Vec<_> = hot
                .lines()
                .filter(|l| l.contains("%vin_l") && l.contains("ptr %vst, i64"))
                .collect();
            assert_eq!(slots.len(), 1);
            assert!(slots[0].ends_with("ptr %vst, i64 56"));
        },
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_window_transfer_call() {
    let (name, body) = case("transfer-only loop with a callback", |a| {
        let mut again = a.create_label();
        a.fld(qword_ptr(esi))?;
        a.fstp(qword_ptr(edi))?;
        a.mov(ecx, 2)?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.call((CODE + SPAN) as u64)?;
        a.fld(qword_ptr(esi + 16))?;
        a.fstp(qword_ptr(edi + 16))?;
        a.ret()
    });
    let (_, callee) = case("change rounding mode and optionally push a value", |a| {
        let mut done = a.create_label();
        a.fldcw(word_ptr(esi + 24))?;
        a.test(edx, edx)?;
        a.jz(done)?;
        a.fld1()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_transfer_call",
        vec![fun(&name, body, vec![callee])],
        4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = [0x027f, 0x007f][k / 2];
                ctx.cpu.regs.edx = (k & 1) as u32;
                ctx.memory.write::<u16>(DATA + 24, 0x0c7f);
                ctx.memory.write::<f64>(DATA, -1.0);
                ctx.memory.write::<f64>(DATA + 8, 2.0);
                ctx.memory.write::<f64>(DATA + 16, 1.0 + f64::EPSILON);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("%vst = getelementptr inbounds i8, ptr %st"));
            assert!(hot.contains("empty = icmp eq i32"));
            assert!(hot.contains("rest = tail call i64 @t_1000_windows"));
            assert!(!hot.contains("pc_rc"));
            assert_eq!(windows(hot), 0);
        },
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_sqrt_memory() {
    let (name, body) = case("fold an unaligned load into a square-root input", |a| {
        let mut top = a.create_label();
        a.mov(ecx, 16)?;
        a.set_label(&mut top)?;
        a.fld(qword_ptr(esi))?;
        a.fsub(qword_ptr(esi + 8))?;
        a.fmul_2(st0, st0)?;
        // This load can use the first subtraction's original source.
        a.fld(qword_ptr(esi + 8))?;
        a.fsub(qword_ptr(esi + 16))?;
        a.fmul_2(st0, st0)?;
        a.faddp(st1, st0)?;
        a.fsqrt()?;
        a.fstp(qword_ptr(esi))?;
        a.add(esi, 24)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    });
    crate::tests_tcexec_fns::check_target(
        "tc_x87_native_sqrt_memory",
        vec![fun(&name, body, vec![])],
        16,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                let base = DATA + (k / 2) as u32;
                ctx.cpu.regs.esi = base;
                for i in 0..48 {
                    ctx.memory.write::<f64>(base + 8 * i, 1.0 + f64::from(i));
                }
                ctx.memory
                    .write::<f64>(base + 16, f64::from_bits(0x7ff0_0000_0000_0042));
            },
            ..Hooks::none()
        },
        false,
        true,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(hot.matches("ptr elementtype(double) align 1").count(), 1);
            for line in hot.lines().filter(|l| l.contains("call double asm")) {
                if line.contains("ptr elementtype(double)") {
                    assert!(line.ends_with("memory(argmem: read)"));
                } else {
                    assert!(line.ends_with("willreturn memory(none)"));
                }
            }
            assert!(hot.contains("load volatile double"));
        },
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_branch_sqrt() {
    for native in [false, true] {
        let (name, body) = case("stored sum of differences before conditional sqrt", |a| {
            let mut negative = a.create_label();
            let mut done = a.create_label();
            a.fld(qword_ptr(esi))?;
            a.fsub(qword_ptr(esi + 8))?;
            a.fld(qword_ptr(esi + 16))?;
            a.fsubr(qword_ptr(esi + 24))?;
            a.faddp(st1, st0)?;
            a.fst(qword_ptr(edi))?;
            a.fcom(qword_ptr(esi + 32))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jnp(negative)?;
            a.fsqrt()?;
            a.fadd(qword_ptr(esi + 40))?;
            a.fst(qword_ptr(edi + 8))?;
            a.fcom(qword_ptr(esi + 48))?;
            a.fnstsw(ax)?;
            a.test(ah, 0x41)?;
            a.jz(done)?;
            a.fmul(qword_ptr(esi + 8))?;
            a.jmp(done)?;
            a.set_label(&mut negative)?;
            a.fchs()?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let values = [
            -9.0,
            -0.0,
            0.1,
            4.0,
            9.0,
            f64::INFINITY,
            f64::from_bits(0x7ff0_0000_0000_0042),
            f64::from_bits(0xfff0_0000_0000_0013),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_branch_sqrt",
            vec![fun(&name, body, vec![])],
            values.len() * 8,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = [8, 3, 8, 8][k / 16];
                    ctx.cpu.fpu.control = [0x027f, 0x027f, 0x007f, 0x0a7f][k / 16];
                    if k / 8 % 2 == 1 {
                        // A store can alias a subsequent input.
                        ctx.cpu.regs.edi = DATA + 40;
                    }
                    for (i, v) in [values[k % 8], 3.0, 1.0, 4.0, 0.0, 1.0, 2.0]
                        .into_iter()
                        .enumerate()
                    {
                        ctx.memory.write::<f64>(DATA + i as u32 * 8, v);
                    }
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("%fixed = and i1 %initial, %plain"));
                assert!(hot.contains("call double @llvm.sqrt.f64"));
                for op in ["subsd", "addsd"] {
                    assert_eq!(
                        hot.matches(&format!("call double asm \"{op} ")).count(),
                        if native { 2 } else { 0 }
                    );
                }
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_sqrt_inputs() {
    for native in [false, true] {
        let (name, body) = case("square root of summed squared differences", |a| {
            let mut top = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut top)?;
            a.fld(qword_ptr(esi))?;
            a.fsub(qword_ptr(esi + 8))?;
            a.fmul_2(st0, st0)?;
            a.fld(qword_ptr(esi + 16))?;
            a.fsubr(qword_ptr(esi + 24))?;
            a.fmul_2(st0, st0)?;
            a.faddp(st1, st0)?;
            a.fsqrt()?;
            a.fstp(qword_ptr(edi))?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.ret()
        });
        let values = [
            3.25,
            -0.0,
            f64::from_bits(1),
            f64::INFINITY,
            f64::from_bits(0x7ff0_0000_0000_0012),
            f64::from_bits(0xfff0_0000_0000_1289),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_sqrt_inputs",
            vec![fun(&name, body, vec![])],
            values.len() * 24,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    ctx.cpu.fpu.st_top = [8, 0][k / 3 % 2];
                    for i in 0..4 {
                        ctx.memory.write::<f64>(DATA + 8 * i, 2.0 + f64::from(i));
                    }
                    let off = (k / 6 % 4) as u32 * 8;
                    ctx.memory.write::<f64>(DATA + off, values[k / 24]);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains(r#"call double asm "subsd "#), native);
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_sqrt_updates() {
    let inputs = [
        2.5,
        -0.0,
        f64::from_bits(1),
        f64::MAX,
        f64::NEG_INFINITY,
        f64::from_bits(0xfff0_0000_0000_0102),
    ];
    for (native, exact) in [(true, false), (false, false), (true, true)] {
        let (name, body) = case("stored sums and differences after fsqrt", |a| {
            let mut top = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut top)?;
            a.fld(qword_ptr(esi))?;
            a.fmul(qword_ptr(esi + 8))?;
            a.fadd(qword_ptr(esi + 16))?;
            a.fsqrt()?;
            a.fld(st0)?;
            a.fsubr(qword_ptr(edi))?;
            a.fstp(qword_ptr(edi))?;
            a.fadd(qword_ptr(edi + 8))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.ret()
        });
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_sqrt_updates",
            vec![fun(&name, body, vec![])],
            inputs.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    ctx.cpu.fpu.st_top = [8, 0][k / 3 % 2];
                    for (i, x) in [2.0, 3.0, 1.0].into_iter().enumerate() {
                        ctx.memory.write::<f64>(DATA + 8 * i as u32, x);
                    }
                    ctx.memory.write::<f64>(DATA + 0x100, -4.5);
                    ctx.memory.write::<f64>(DATA + 0x108, 4.5);
                    let off = (k / 6 % 2) as u32 * 8;
                    ctx.memory.write::<f64>(DATA + 0x100 + off, inputs[k / 12]);
                },
                ..Hooks::none()
            },
            exact,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains(r#"call double asm "subsd "#), native && !exact);
            },
        );
    }
}

#[test]
fn tc_x87_forward_divide() {
    use crate::tests_tcexec::{DivMode, with_div_mode};

    // Either IDIV can fault. Its handler can replace registers or push
    // onto the x87 stack and change rounding. Exercise both resumed
    // branches and make any replay of the pre-fault stores observable.
    for (mode, exact) in [
        (DivMode::Resume, false),
        (DivMode::Push, false),
        (DivMode::Push, true),
    ] {
        let (name, body) = case("division before conditional floating point work", |a| {
            let mut init = a.create_label();
            let mut divide = a.create_label();
            let mut again = a.create_label();
            a.not(dword_ptr(esi))?;
            a.cdq()?;
            a.idiv(ebx)?;
            a.test(ebp, 1)?;
            a.jz(init)?;
            a.not(dword_ptr(esi + 4))?;
            a.set_label(&mut init)?;
            a.fld1()?;
            a.jmp(divide)?;
            a.set_label(&mut divide)?;
            a.not(dword_ptr(esi + 8))?;
            a.cdq()?;
            a.idiv(edi)?;
            a.fsin()?;
            a.fld(st0)?;
            a.fstp(st0)?;
            a.test(ebp, 2)?;
            a.jz(again)?;
            a.not(dword_ptr(esi + 12))?;
            a.set_label(&mut again)?;
            a.fadd(qword_ptr(esi + 16))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(esi + 24))?;
            a.ret()
        });
        with_div_mode(mode, || {
            check_ir(
                "tc_x87_forward_divide",
                vec![fun(&name, body, vec![])],
                48,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.fpu.st_top = 8;
                        ctx.cpu.fpu.control = if k < 24 { 0x027f } else { 0x0f7f };
                        ctx.cpu.regs.eax = 27;
                        ctx.cpu.regs.ecx = 3;
                        ctx.cpu.regs.esi = DATA;
                        ctx.cpu.regs.ebp = (k / 2 % 4) as u32;
                        ctx.cpu.regs.ebx = if k / 8 % 3 == 1 { 0 } else { 3 };
                        ctx.cpu.regs.edi = if k / 8 % 3 == 2 { 0 } else { 2 };
                        ctx.memory.write::<f64>(DATA + 16, 0.125);
                    },
                    ..Hooks::none()
                },
                exact,
                |ll| {
                    let hot = ll.split("define internal").next().unwrap();
                    assert_eq!(hot.contains("div_fast"), !exact);
                    if !exact {
                        assert_eq!(hot.matches("call i32 @tcir_divide_error").count(), 2);
                        assert_eq!(hot.matches("call double @llvm.sin.f64").count(), 2);
                    }
                },
            );
        });
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_paired_outputs() {
    for (native, fixed) in [(false, false), (true, false), (false, true), (true, true)] {
        let (name, body) = case("store differences before updating both sums", move |a| {
            let mut again = a.create_label();
            if fixed {
                a.cdq()?;
                a.idiv(ebx)?;
                a.test(ebp, 1)?;
                a.jz(again)?;
                a.not(edx)?;
            } else {
                a.fldcw(word_ptr(esi + 48))?;
            }
            a.set_label(&mut again)?;
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fld(qword_ptr(esi + 16))?;
            a.fsub_2(st0, st2)?;
            a.fstp(qword_ptr(edi))?;
            a.fld(qword_ptr(esi + 24))?;
            a.fsub_2(st0, st1)?;
            a.fstp(qword_ptr(edi + 8))?;
            a.fxch(st0, st1)?;
            a.fadd(qword_ptr(esi + 16))?;
            a.fstp(qword_ptr(esi + 16))?;
            a.fadd(qword_ptr(esi + 24))?;
            a.fstp(qword_ptr(esi + 24))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let values = [
            0.25,
            -0.0,
            0.0,
            f64::INFINITY,
            f64::from_bits(1),
            f64::from_bits(0x7ff0_0000_0000_0042),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_paired_outputs",
            vec![fun(&name, body, vec![])],
            values.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    let variant = k / values.len();
                    let base = DATA + (k % 2) as u32;
                    ctx.cpu.regs.esi = base;
                    // One or both differences may overwrite a later input.
                    ctx.cpu.regs.edi = base + [64, 16, 24][variant % 3];
                    ctx.cpu.regs.ecx = 2;
                    ctx.cpu.fpu.st_top = [8, 3, 8, 8][variant / 3];
                    let cw = [0x027f, 0x027f, 0x007f, 0x0e7f][variant / 3];
                    if fixed {
                        ctx.cpu.regs.ebx = 3;
                        ctx.cpu.fpu.control = cw;
                    }
                    ctx.memory.write::<u16>(base + 48, cw);
                    for (i, x) in [0.0, 1.5, values[k % values.len()], 4.0]
                        .into_iter()
                        .enumerate()
                    {
                        ctx.memory.write::<f64>(base + i as u32 * 8, x);
                    }
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("x87loop"), !fixed);
                assert_eq!(hot.contains("%valid_top"), fixed);
                for op in ["subsd", "addsd"] {
                    assert_eq!(
                        hot.matches(&format!("asm \"{op} ")).count(),
                        if native { 2 } else { 0 }
                    );
                }
                assert_eq!(
                    hot.matches("ptr elementtype(double) align 1").count(),
                    if native { 2 } else { 0 }
                );
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_indexed_row_updates() {
    for native in [false, true] {
        let (name, body) = case("update an indexed f64 row in order", |a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            for i in 0..4 {
                a.fld(qword_ptr(esi + 8 * i))?;
                a.fmul(qword_ptr(edx))?;
                a.fadd(qword_ptr(edi + ebx))?;
                a.fstp(qword_ptr(edi + ebx))?;
                a.add(edi, 8)?;
            }
            a.add(esi, 32)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let values = [
            1.25,
            -0.0,
            f64::from_bits(1),
            f64::INFINITY,
            f64::from_bits(0x7ff0_0000_0000_0042),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_indexed_row_updates",
            vec![fun(&name, body, vec![])],
            values.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    let variant = k / values.len();
                    let base = DATA + (k % 2) as u32;
                    // A store may overwrite the next input or the multiplier.
                    let dest = base + [96, 8, 64][variant % 3];
                    ctx.cpu.regs.esi = base;
                    ctx.cpu.regs.edx = base + 64;
                    ctx.cpu.regs.edi = u32::MAX - 23;
                    ctx.cpu.regs.ebx = dest + 24;
                    ctx.cpu.regs.ecx = 2;
                    ctx.cpu.fpu.st_top = [8, 3, 8, 8][variant / 3];
                    ctx.cpu.fpu.control = [0x027f, 0x027f, 0x007f, 0x0e7f][variant / 3];
                    for i in 0..20 {
                        ctx.memory.write::<f64>(base + i * 8, i as f64 - 4.5);
                    }
                    ctx.memory.write::<f64>(dest, values[k % values.len()]);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains("asm \"addsd $2, $0\", \"=x,0,*m\""), native);
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_mixed_updates() {
    use crate::tests_tcexec_fns::check_target;

    // Independent accumulators. The second reads its divisor after
    // the first store, including cases where the two addresses alias.
    for distance in [8, 16] {
        let (name, body) = case("mixed accumulator updates", move |a| {
            a.fld(qword_ptr(esi))?;
            a.fsub(qword_ptr(edi))?;
            a.fstp(qword_ptr(edi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fdiv(qword_ptr(esi + 16))?;
            a.fadd(qword_ptr(edi + distance))?;
            a.fstp(qword_ptr(edi + distance))?;
            a.ret()
        });
        let inputs = [
            3.25,
            -0.0,
            f64::INFINITY,
            f64::from_bits(1),
            f64::from_bits(0x7ff0_0000_0000_0012),
        ];
        check_target(
            "tc_x87_native_mixed_updates",
            vec![fun(&name, body, vec![])],
            inputs.len() * 6,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    ctx.cpu.regs.esi = DATA;
                    ctx.cpu.regs.edi = DATA + [16, 32][k / 3 % 2];
                    for i in 0..7 {
                        ctx.memory.write::<f64>(DATA + i * 8, 1.0 + i as f64);
                    }
                    ctx.memory.write::<f64>(DATA, inputs[k / 6]);
                },
                ..Hooks::none()
            },
            false,
            true,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains(r#"call double asm "subsd "#), distance == 8);
                assert_eq!(hot.contains(r#"call double asm "addsd "#), distance == 8);
                assert_eq!(hot.contains("willreturn memory(none)"), distance == 8);
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_scaled_recurrence() {
    for offset in [0, 8] {
        let (name, body) = case("stored coefficient feeding the next product", move |a| {
            for i in 0..3 {
                a.fld(qword_ptr(esi))?;
                a.fmul(qword_ptr(edi + 8 * i + offset))?;
                a.fdiv(qword_ptr(esi + 8))?;
                a.fmul(qword_ptr(esi + 16))?;
                a.fstp(qword_ptr(edi + 8 * i + 8))?;
            }
            a.ret()
        });
        let values = [
            1.25,
            -0.0,
            f64::from_bits(1),
            f64::INFINITY,
            f64::from_bits(0x7ff0_0000_0000_0012),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_scaled_recurrence",
            vec![fun(&name, body, vec![])],
            values.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = [8, 0][k / 3 % 2];
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    let dst = if k / 6 % 2 == 0 { DATA } else { DATA + 64 };
                    ctx.cpu.regs.edi = dst;
                    for i in 0..4 {
                        ctx.memory.write::<f64>(dst + 8 * i, 0.25 + f64::from(i));
                    }
                    ctx.memory.write::<f64>(DATA, 1.0);
                    ctx.memory.write::<f64>(DATA + 8, values[k / 12]);
                    ctx.memory.write::<f64>(DATA + 16, -0.5);
                },
                ..Hooks::none()
            },
            false,
            true,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains(r#"call double asm "mulsd "#), offset == 0);
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_scaled_stores() {
    for native in [false, true] {
        let (name, body) = case("store a scaled sum and add the next group", |a| {
            a.fld(qword_ptr(esi))?;
            for i in 0..3 {
                a.fmul(qword_ptr(esi + 8))?;
                a.fst(qword_ptr(edi + 8 * i))?;
                a.fld(qword_ptr(esi + 16))?;
                a.fadd(qword_ptr(esi + 24))?;
                a.faddp(st1, st0)?;
            }
            a.fmul(qword_ptr(esi + 8))?;
            a.fstp(qword_ptr(edi + 24))?;
            a.ret()
        });
        let values = [
            1.25,
            -0.0,
            f64::from_bits(1),
            f64::INFINITY,
            f64::from_bits(0x7ff0_0000_0000_0012),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_scaled_stores",
            vec![fun(&name, body, vec![])],
            values.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = [8, 0][k / 3 % 2];
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    for (i, value) in [values[k / 12], 0.25, 0.75, -0.5].into_iter().enumerate() {
                        ctx.memory.write::<f64>(DATA + 8 * i as u32, value);
                    }
                    if k / 6 % 2 == 1 {
                        ctx.cpu.regs.edi = DATA + 16;
                    }
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(
                    hot.matches(r#"call double asm "mulsd "#).count(),
                    if native { 4 } else { 0 }
                );
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_intermediates() {
    let values = [
        1.25,
        -0.0,
        0.0,
        f64::from_bits(1),
        f64::INFINITY,
        f64::from_bits(0x7ff0_0000_0000_0123),
        f64::from_bits(0xfff8_1111_2222_3333),
    ];
    for native in [false, true] {
        let (name, body) = case("x87 arithmetic stores followed by more arithmetic", |a| {
            a.fld(qword_ptr(esi))?;
            a.fadd(qword_ptr(esi + 16))?;
            a.fld(st0)?;
            a.fstp(st0)?;
            a.fmul(qword_ptr(esi + 8))?;
            a.fst(qword_ptr(edi))?;
            a.fadd(qword_ptr(esi + 16))?;
            a.fst(qword_ptr(edi + 8))?;
            a.fsubr(qword_ptr(esi + 24))?;
            a.fst(qword_ptr(edi + 16))?;
            a.fdivr(qword_ptr(esi + 8))?;
            a.fst(qword_ptr(edi + 24))?;
            a.fadd(qword_ptr(esi + 16))?;
            a.fstp(qword_ptr(edi + 32))?;
            a.ret()
        });
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_intermediates",
            vec![fun(&name, body, vec![])],
            values.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    ctx.cpu.fpu.st_top = [8, 0][k / 3 % 2];
                    let off = (k / 6 % 2) as u32 * 8;
                    ctx.memory.write::<f64>(DATA + off, values[k / 12]);
                    ctx.memory.write::<f64>(DATA + 8 - off, 1.0);
                    ctx.memory.write::<f64>(DATA + 16, 0.5);
                    ctx.memory.write::<f64>(DATA + 24, -2.0);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                for op in ["mulsd", "addsd", "subsd", "divsd"] {
                    assert_eq!(hot.contains(&format!(r#"call double asm "{op} "#)), native);
                }
                // The final FSTP also sees a quiet hardware result.
                assert_eq!(
                    hot.matches("call double @llvm.canonicalize.f64").count(),
                    if native { 0 } else { 6 }
                );
            },
        );
    }
}

#[test]
fn tc_x87_window_native_fist() {
    let (name, body) = case("native fist and fistp, including indefinite results", |a| {
        a.fld(qword_ptr(esi))?;
        a.fist(word_ptr(edi))?;
        a.fist(dword_ptr(edi + 4))?;
        a.fistp(qword_ptr(edi + 8))?;
        a.ret()
    });
    let values = [
        1.5,
        2.5,
        -1.5,
        -2.5,
        -0.0,
        32_767.5,
        -32_769.0,
        32_767.25,
        -32_768.25,
        -32_767.75,
        2_147_483_647.25,
        -2_147_483_648.25,
        -2_147_483_647.75,
        2_147_483_647.5,
        -2_147_483_649.0,
        (1_u64 << 63) as f64 - 1024.0,
        (1_u64 << 63) as f64,
        i64::MIN as f64,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.fpu.control = 0x027f | ((k / values.len()) as u16) << 10;
            ctx.memory.write::<f64>(DATA, values[k % values.len()]);
        },
        ..Hooks::none()
    };
    crate::tests_tcexec_fns::check_target(
        "tc_x87_window_native_fist",
        vec![fun(&name, body, vec![])],
        4 * values.len(),
        &hooks,
        false,
        true,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("call i32 @llvm.x86.sse2.cvtsd2si("));
            assert!(hot.contains("call i64 @llvm.x86.sse2.cvtsd2si64("));
            assert!(!hot.contains("call double @llvm.roundeven.f64"));
            assert!(ll.contains("call i32 @llvm.x86.sse2.cvttsd2si("));
            assert!(ll.contains("call i64 @llvm.x86.sse2.cvttsd2si64("));
            assert!(!ll.contains("call double @llvm.roundeven.f64"));
        },
    );
}

#[test]
fn tc_x87_window_scalar_addresses() {
    let (name, body) = case(
        "mixed scalar loads and stores with wrap on a later trip",
        |a| {
            let mut again = a.create_label();
            a.mov(ecx, 2)?;
            a.fld1()?;
            a.set_label(&mut again)?;
            for k in 0..4 {
                a.fadd(dword_ptr(eax + 0x10000 + 4 * k))?;
            }
            a.fst(dword_ptr(eax + 0x10010))?;
            a.mov(eax, edx)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        },
    );
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.fpu.control = 0x027f;
            ctx.cpu.regs.eax = DATA - 0x10000;
            ctx.cpu.regs.edx = if k == 0 { DATA - 0x10000 } else { 0xffff_8000 };
            for i in 0..4 {
                ctx.memory.write::<f32>(DATA + i * 4, 0.5);
                ctx.memory.write::<f32>(0x8000 + i * 4, 1.25);
            }
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_scalar_addresses",
        vec![fun(&name, body, vec![])],
        2,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("base0fits = icmp ule"));
            assert!(hot.contains("base0, i64 65552"));
        },
    );
}

#[test]
fn tc_x87_window_chop() {
    // Control words with PC = 24: the default force (tests_exec::pc_scope), whatever other tests set.
    let _pc = crate::tests_exec::pc_scope(false);
    let (name, body) = case(
        "PC=24 directed rounding, products and sums of singles",
        |a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fsub(dword_ptr(esi + 8))?;
            a.fld(dword_ptr(esi + 12))?;
            a.fmul(dword_ptr(esi + 16))?;
            a.faddp(st1, st0)?;
            a.fst(dword_ptr(edi + 16))?;
            a.fcom(dword_ptr(esi + 20))?;
            a.fnstsw(ax)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        },
    );
    let values = [
        [0.31568, 0.86341, -2.542, 0.20317, 0.91624],
        // Subtracting a tiny amount from 1 rounds back to 1 in f64,
        // but PC=24 chop must return the preceding representable value.
        [1., 1., 2f32.powi(-60), 0., 0.],
        // Round-up uses the residual in the other direction.
        [1., 1., -2f32.powi(-60), 0., 0.],
        [-1., 1., -2f32.powi(-60), 0., 0.],
        [f32::MAX, f32::MAX, 1., 1., 1.],
        [f32::from_bits(1), f32::from_bits(1), 0., 0., 0.],
        [-0., 1., 0., -0., 1.],
        [f32::INFINITY, 0., 0., 1., 1.],
        [1., 1., 1., f32::from_bits(0xff81_23ab), 2.],
    ];
    check_ir(
        "tc_x87_window_chop",
        vec![fun(&name, body, vec![])],
        values.len() * 4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = [0x0c7f, 0x007f, 0x027f, 0x087f][k / values.len()];
                for (i, v) in values[k % values.len()].iter().enumerate() {
                    ctx.memory.write::<f32>(DATA + 4 * i as u32, *v);
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| assert!(ll.contains("label %single")),
    );
}

#[test]
fn tc_x87_directed_sum_max() {
    let _pc = crate::tests_exec::pc_scope(true);
    let (name, body) = case("directed sum with an overflowing residual", |a| {
        a.fadd_2(st0, st1)?;
        a.ret()
    });
    let modes = [0x0a7f, 0x0e7f, 0x0b7f, 0x0f7f];
    let pairs = [
        // The nearest sum is one ulp below MAX. Subtracting
        // the small operand then hits the overflow midpoint.
        (-1.5 * 2f64.powi(971), f64::MAX),
        // Exact cancellation and both sides of the exponent guard.
        (-f64::from_bits(f64::MAX.to_bits() - 1), f64::MAX),
        (-2f64.powi(969), 2f64.powi(1022)),
        (2f64.powi(969), 2f64.powi(1022)),
    ];
    check_ir(
        "tc_x87_directed_sum_max",
        vec![fun(&name, body, vec![])],
        modes.len() * pairs.len() * 4,
        &Hooks {
            prep: &|i, ctx| {
                let sign = if i & 1 == 0 { 1.0 } else { -1.0 };
                let (a, b) = pairs[i / 4 % pairs.len()];
                let f = &mut ctx.cpu.fpu;
                f.control = modes[i / 4 / pairs.len()];
                f.st_top = 6;
                f.st[6 + (i % 4) / 2] = sign * a;
                f.st[7 - (i % 4) / 2] = sign * b;
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let (_, body) = ll.split_once("double:\n").unwrap();
            let (wide, _) = body.split_once("single:\n").unwrap();
            assert!(
                wide.lines()
                    .any(|l| { l.contains("normal = icmp ult") && l.ends_with(", 2044") })
            );
            assert!(!wide.contains("valid = fcmp ord"));
        },
    );
}

#[test]
fn tc_x87_directed_double_memory() {
    let _pc = crate::tests_exec::pc_scope(true);
    let values = [
        1.0 + f64::EPSILON,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        -0.0,
        f64::MAX,
        f64::INFINITY,
        f64::from_bits(0x7ff0_0000_0000_0123),
    ];
    let modes = [0x0a7f, 0x0e7f, 0x087f, 0x0c7f, 0x067f, 0x027f];
    for op in 0..6 {
        let (name, body) = case("mixed single and double arithmetic", move |a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            match op {
                0 => a.fdivr(qword_ptr(esi + 8))?,
                1 => a.fdiv(qword_ptr(esi + 8))?,
                2 => a.fadd(qword_ptr(esi + 8))?,
                3 => a.fsubr(qword_ptr(esi + 8))?,
                4 => a.fsub(qword_ptr(esi + 8))?,
                _ => a.fmul(qword_ptr(esi + 8))?,
            }
            a.ret()
        });
        check_ir(
            "tc_x87_directed_double_memory",
            vec![fun(&name, body, vec![])],
            values.len() * modes.len() * 4,
            &Hooks {
                prep: &|k, ctx| {
                    let x = values[k / 4 % values.len()];
                    ctx.cpu.fpu.control = modes[k / 4 / values.len()];
                    ctx.cpu.fpu.st_top = 8;
                    ctx.memory
                        .write::<f32>(DATA, if k & 1 == 0 { 3.0 } else { -3.0 });
                    ctx.memory.write::<f32>(DATA + 4, 1.0);
                    ctx.memory
                        .write::<f64>(DATA + 8, if k & 2 == 0 { x } else { -x });
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (_, body) = ll.split_once("double:\n").unwrap();
                let (wide, _) = body.split_once("general:\n").unwrap();
                assert!(wide.contains("src = load double, ptr"));
                assert!(ll.contains("br i1 %wide, label %double, label %general"));
            },
        );
    }
}

#[test]
fn tc_x87_directed_signs() {
    let _pc = crate::tests_exec::pc_scope(true);
    let (name, body) = case("sign operations in a directed product", |a| {
        a.fchs()?;
        a.fmul(dword_ptr(esi))?;
        a.fabs()?;
        a.fsub(dword_ptr(esi + 4))?;
        a.ret()
    });
    let modes = [0x0a7f, 0x0e7f, 0x087f, 0x0c7f, 0x067f, 0x027f];
    let values = [
        -0.0,
        0.5,
        -1.5,
        1.0 + f64::EPSILON,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        f64::MAX,
        f64::INFINITY,
        f64::from_bits(0x7ff0_0000_0000_0123),
    ];
    check_ir(
        "tc_x87_directed_signs",
        vec![fun(&name, body, vec![])],
        modes.len() * values.len(),
        &Hooks {
            prep: &|i, ctx| {
                let f = &mut ctx.cpu.fpu;
                f.control = modes[i / values.len()];
                f.st_top = 7;
                f.st[7] = values[i % values.len()];
                ctx.memory.write::<f32>(DATA, -1.1);
                ctx.memory.write::<f32>(DATA + 4, 0.1);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let (_, body) = ll.split_once("double:\n").unwrap();
            let (wide, body) = body.split_once("single:\n").unwrap();
            let (single, _) = body.split_once("general:\n").unwrap();
            for path in [wide, single] {
                assert!(path.contains("r = fneg double"));
                assert!(path.contains("r = call double @llvm.fabs.f64"));
            }
        },
    );
}

#[test]
fn tc_x87_directed_exact_sums() {
    let _pc = crate::tests_exec::pc_scope(true);
    let tiny = f32::from_bits(1);
    let cases = [
        (1.5, -2.0, 0.75, 1.25),
        (1.0, 1.0, 2f32.powi(-53), 1.0),
        (tiny, 1.0, 2.0, 1.0),
        (f32::MAX, f32::MAX, tiny, tiny),
        (0.0, -1.0, 0.0, -1.0),
        (-0.0, 1.0, 0.0, 1.0),
        (f32::INFINITY, 1.0, 1.0, 1.0),
        (1.0, 1.0, f32::from_bits(0x7f80_0012), 1.0),
        (1.0, 1.0, f32::from_bits(0x7fc0_0012), 1.0),
        (1.0, 1.0, 1.0, f32::INFINITY),
    ];
    let modes = [0x027f, 0x0e7f, 0x0f7f, 0x0a7f, 0x0c7f, 0x087f, 0x0d7f];
    for shape in 0..11 {
        let (name, body) = case(
            "check dependent directed sums before observing them",
            move |a| {
                if shape == 9 {
                    // A mixed product must be corrected even if a following
                    // integer times integer ends the group before any sums.
                    a.fld(dword_ptr(esi + 12))?;
                    a.fild(dword_ptr(esi + 36))?;
                    a.fmulp(st1, st0)?;
                    a.fild(dword_ptr(esi + 36))?;
                    a.fmul_2(st0, st0)?;
                } else if shape == 10 {
                    // This independent product does not feed an inverse check.
                    a.fild(dword_ptr(esi + 36))?;
                    a.fmul(dword_ptr(esi + 12))?;
                } else if shape == 6 {
                    // Unconsumed nonfinite products still affect stale slots.
                    a.fld(dword_ptr(esi + 28))?;
                    a.fmul(dword_ptr(esi + 32))?;
                }
                a.fld(dword_ptr(esi))?;
                a.fmul(dword_ptr(esi + 4))?;
                a.fld(dword_ptr(esi + 8))?;
                a.fmul(dword_ptr(esi + 12))?;
                a.faddp(st1, st0)?;
                a.fld(st0)?;
                if shape == 8 {
                    // This product is independent of the pending sum
                    // and can require its own directed correction.
                    a.fild(dword_ptr(esi + 36))?;
                    a.fmul(dword_ptr(esi + 12))?;
                    a.fsubp(st1, st0)?;
                } else if shape == 7 {
                    a.fadd(dword_ptr(esi + 16))?;
                } else {
                    a.fsub(dword_ptr(esi + 16))?;
                }
                if shape == 5 {
                    a.fst(dword_ptr(edi + 12))?;
                }
                a.fxch(st0, st1)?;
                a.fsubr(dword_ptr(esi + 20))?;
                a.fld(st1)?;
                if shape == 7 {
                    a.fsub_2(st0, st1)?;
                } else {
                    a.fadd_2(st0, st1)?;
                }
                match shape {
                    1 => a.fmul(dword_ptr(esi + 4))?, // requires a corrected input
                    2 => a.fcom(dword_ptr(esi))?,
                    3 => a.fst(dword_ptr(edi + 12))?,
                    _ => (),
                }
                if shape != 7 {
                    a.fsub(dword_ptr(esi + 24))?;
                }
                a.fstp(dword_ptr(edi))?;
                a.fstp(dword_ptr(edi + 4))?;
                a.fnstsw(ax)?;
                a.ret()
            },
        );
        check_ir(
            "tc_x87_directed_exact_sums",
            vec![fun(&name, body, vec![])],
            cases.len() * modes.len() * 4,
            &Hooks {
                prep: &|k, ctx| {
                    let (a, b, c, d) = cases[k / 4 % cases.len()];
                    let y = if k & 2 == 0 { tiny } else { 0.5 };
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = modes[k / 4 / cases.len()];
                    ctx.memory.write::<f32>(DATA + 28, f32::INFINITY);
                    ctx.memory.write::<f32>(DATA + 32, 0.0);
                    let d = if shape >= 8 && k & 2 != 0 {
                        1.0000001
                    } else {
                        d
                    };
                    let n = [17, i32::MIN, -(1 << 29) - 3, i32::MAX][k % 4];
                    ctx.memory.write::<i32>(DATA + 36, n);
                    for (n, v) in [if k & 1 == 0 { a } else { -a }, b, c, d, y, 1.0, -y]
                        .into_iter()
                        .enumerate()
                    {
                        ctx.memory.write::<f32>(DATA + 4 * n as u32, v);
                    }
                },
                ..Hooks::none()
            },
            shape == 4,
            |ll| {
                // In shape 3 the first four adds precede the split at
                // FST. Shape 5 checks three live sums after the split.
                let eligible = matches!(shape, 0 | 1 | 3 | 5..=10);
                assert_eq!(ll.contains("_correct_sums"), eligible, "shape {shape}");
                if eligible {
                    assert_eq!(
                        ll.contains("widechopsamea = fcmp oeq <2 x double>"),
                        shape == 7
                    );
                    assert_eq!(
                        ll.contains("widechopsamea = fcmp oeq double"),
                        !matches!(shape, 7 | 9)
                    );
                    assert!(!ll.contains("wideupsamea"));
                    let fast = ll
                        .split_once("_correct_sums")
                        .unwrap()
                        .0
                        .rsplit_once("chop53:")
                        .unwrap()
                        .1;
                    assert_eq!(
                        fast.contains("widechopfinite"),
                        matches!(shape, 6 | 9 | 10),
                        "shape {shape}"
                    );
                    assert_eq!(fast.contains("_small"), shape >= 8);
                    assert!(!fast.contains("@tcir_residual_mul("));
                }
            },
        );
    }
}

#[test]
fn tc_x87_directed_live_sums() {
    let _pc = crate::tests_exec::pc_scope(true);
    let cases = [
        (1.5, 0.25),
        (1.0, -2f32.powi(-55)),
        (1.0, -2f32.powi(-53)),
        (f64::MIN_POSITIVE, 0.0),
        (f64::from_bits(1), -0.0),
        (-0.0, 0.0),
        (f64::MAX, 0.0),
        (f64::MAX, -f32::MAX),
        (f64::INFINITY, -1.0),
        (f64::from_bits(0x7ff0_0000_0000_0001), 1.0),
        (1.0, f32::from_bits(0x7f80_0001)),
    ];
    let modes = [0x027f, 0x0e7f, 0x0f7f, 0x0a7f, 0x0c7f, 0x087f, 0x0d7f];
    for exact in [false, true] {
        let (name, body) = case("check live x87 inputs before rounding a group", |a| {
            a.fadd(dword_ptr(esi))?;
            a.fxch(st0, st1)?;
            a.fsubr(dword_ptr(esi + 4))?;
            a.fxch(st0, st2)?;
            a.fadd_2(st0, st1)?;
            a.fstp(dword_ptr(edi))?;
            a.fnstsw(ax)?;
            a.ret()
        });
        check_ir(
            "tc_x87_directed_live_sums",
            vec![fun(&name, body, vec![])],
            cases.len() * modes.len() * 4,
            &Hooks {
                prep: &|k, ctx| {
                    let (x, y) = cases[k / 4 % cases.len()];
                    let top = if k & 1 == 0 { 5 } else { 3 };
                    ctx.cpu.fpu.control = modes[k / 4 / cases.len()];
                    ctx.cpu.fpu.st_top = top;
                    ctx.cpu.fpu.st[top] = x;
                    ctx.cpu.fpu.st[top + 1] = -x;
                    // Keep identical NaN signs and payloads if both sources
                    // of the last add are NaNs. Either operand may propagate.
                    ctx.cpu.fpu.st[top + 2] = if k & 2 == 0 || x.is_nan() { x } else { -x };
                    ctx.memory.write::<f32>(DATA, y);
                    ctx.memory.write::<f32>(DATA + 4, -y);
                },
                ..Hooks::none()
            },
            exact,
            |ll| assert_eq!(ll.contains("_correct_sums"), !exact),
        );
    }
}

#[test]
fn tc_x87_directed_scale_pair() {
    let _pc = crate::tests_exec::pc_scope(true);
    let values = [
        1.0,
        -1.25,
        0.0,
        -0.0,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        f64::from_bits(1.0f64.to_bits() + 1),
        -3.1,
        2_147_483_647.25,
        f64::MAX,
        f64::INFINITY,
        f64::from_bits(0x7ff0_0000_0000_0001),
    ];
    let modes = [0x027f, 0x0e7f, 0x0a7f, 0x0c7f];
    for shape in 0..4 {
        let (name, body) = case("scale two x87 registers before conversion", move |a| {
            if shape == 1 {
                a.fxch(st0, st1)?;
            }
            a.fld(st0)?;
            a.fmul_2(st0, st4)?;
            a.fxch(st0, st1)?;
            // Using the previous product as an input is dependent.
            a.fmul_2(st0, if shape == 2 { st1 } else { st3 })?;
            a.fxch(st0, st1)?;
            a.fistp(dword_ptr(edi))?;
            a.fistp(dword_ptr(edi + 4))?;
            a.fnstsw(ax)?;
            a.ret()
        });
        crate::tests_tcexec_fns::check_target(
            "tc_x87_directed_scale_pair",
            vec![fun(&name, body, vec![])],
            values.len() * values.len() * modes.len() * 2,
            &Hooks {
                prep: &|k, ctx| {
                    let top = [1, 4][k % 2];
                    let i = (k / 2) % values.len();
                    let j = (k / 2 / values.len()) % values.len();
                    ctx.cpu.fpu.control = modes[k / 2 / values.len() / values.len()];
                    ctx.cpu.fpu.st_top = top;
                    ctx.cpu.fpu.st[top] = values[i];
                    ctx.cpu.fpu.st[top + 1] = values[i];
                    ctx.cpu.fpu.st[top + 2] = values[j];
                    ctx.cpu.fpu.st[top + 3] = values[values.len() - 1 - j];
                },
                ..Hooks::none()
            },
            shape == 3,
            cfg!(target_arch = "x86_64"),
            |ll| {
                assert_eq!(
                    ll.matches("call <2 x double> @tcir_residual_pair(").count(),
                    usize::from(cfg!(target_arch = "x86_64") && shape < 2)
                );
            },
        );
    }
}

#[test]
fn tc_x87_directed_sum_sign() {
    // Exercise both precision copies, including cases where just one
    // order of subtraction detects the discarded operand.
    let _pc = crate::tests_exec::pc_scope(true);
    let values = [
        (1.0, 2f32.powi(-60)),
        (1.0, 2f32.powi(-53)),
        (1.0, 2f32.powi(-24)),
        (1.0, f32::from_bits(1)),
        (1.0, f32::from_bits(1.0f32.to_bits() - 1)),
        (f32::MAX, f32::from_bits(1)),
        (1.0, 1.0),
        (-0.0, 0.0),
        (f32::from_bits(1), f32::from_bits(1)),
        (f32::MAX, f32::MAX),
    ];
    let modes = [0x087f, 0x0c7f, 0x0a7f, 0x0e7f];
    let (name, body) = case("directed add, subtract and reverse subtract", |a| {
        a.fld(dword_ptr(esi))?;
        a.fadd(dword_ptr(esi + 4))?;
        a.fld(dword_ptr(esi))?;
        a.fsub(dword_ptr(esi + 4))?;
        a.fld(dword_ptr(esi))?;
        a.fsubr(dword_ptr(esi + 4))?;
        a.ret()
    });
    check_ir(
        "tc_x87_directed_sum_sign",
        vec![fun(&name, body, vec![])],
        values.len() * modes.len() * 8,
        &Hooks {
            prep: &|k, ctx| {
                let (mut x, mut y) = values[k / 8 % values.len()];
                if k & 1 != 0 {
                    std::mem::swap(&mut x, &mut y);
                }
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = modes[k / 8 / values.len()];
                ctx.memory
                    .write::<f32>(DATA, if k & 2 != 0 { -x } else { x });
                ctx.memory
                    .write::<f32>(DATA + 4, if k & 4 != 0 { -y } else { y });
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let recovered: Vec<_> = ll
                .lines()
                .filter(|s| s.contains("aa = fsub double"))
                .collect();
            assert!(recovered.len() >= 6);
            assert!(recovered.iter().all(|s| !s.ends_with("bb")));
        },
    );
}

/// x * x * x to 53 bits: from the exact cube of its 24-bit significand, rounded up (`up`) or
/// towards zero (Intel SDM vol. 1 4.8.4). In a control word with 64-bit precision it is that too:
/// rounding to 64 bits and then to 53, both the same way, is rounding once.
fn cube(x: f32, up: bool) -> f64 {
    let bits = x.to_bits();
    let (field, fraction) = ((bits >> 23 & 0xff) as i32, bits & 0x7f_ffff);
    // |x| = m * 2^e
    let (m, e) = match field {
        0 => (fraction, -149),
        _ => (fraction | 0x80_0000, field - 150),
    };
    let m = u128::from(m).pow(3);
    let drop = (128 - m.leading_zeros()).saturating_sub(53);
    let mut kept = m >> drop;
    if up && x > 0.0 && kept << drop != m {
        kept += 1;
    }
    // Both factors are exact, and so is their product: no exponent here is near the ends.
    (kept as f64 * 2f64.powi(3 * e + drop as i32)).copysign(f64::from(x))
}

#[test]
pub(crate) fn tc_x87_window_wide_product() {
    let _pc = crate::tests_exec::pc_scope(false);
    let (name, body) = case("directed product of a wide intermediate", |a| {
        a.fld(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi))?;
        a.ret()
    });
    // The square fits exactly. The cube of 1 + 2^-23 has a residual
    // of 2^-69. Check all bits of ST(0) before any conversion to f32.
    let x = f32::from_bits(0x3f80_0001);
    // Check both directions of the residual for either sign, as well
    // as exact results and signed zero.
    let y = f32::from_bits(0x3f80_00ff);
    let values = [x, -x, y, -y, f32::MAX, f32::from_bits(1), 0.0, -0.0];
    let modes = [0x083f, 0x0c3f, 0x0a3f, 0x0e3f, 0x0b3f, 0x0f3f];
    check_ir(
        "tc_x87_window_wide_product",
        vec![fun(&name, body, vec![])],
        values.len() * modes.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = modes[k / values.len()];
                ctx.memory.write::<f32>(DATA, values[k % values.len()]);
            },
            oracle: &|_, k, c, _| {
                let (x, up) = (
                    values[k % values.len()],
                    modes[k / values.len()] & 0xc00 == 0x800,
                );
                let (got, want) = (c.fpu.1[c.fpu.0], cube(x, up).to_bits());
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "{x:e} cubed, up {up}: {got:#018x}, exactly rounded {want:#018x}"
                )]
            },
        },
        false,
        |ll| {
            let (_, tail) = ll.split_once("double:\n").unwrap();
            let (wide, _) = tail.split_once("single:\n").unwrap();
            let (chop, ceil) = wide.split_once("ceil53:\n").unwrap();
            for path in [chop, ceil] {
                assert_eq!(path.matches("call double @tcir_residual_mul").count(), 1);
                assert_eq!(path.matches("change = fcmp olt <2 x double>").count(), 1);
                assert_eq!(
                    path.matches("rounded = extractelement <2 x i64>").count(),
                    1
                );
            }
        },
    );
}

#[test]
fn tc_x87_directed_product_width() {
    let _pc = crate::tests_exec::pc_scope(true);
    let (name, body) = case("directed multiplication by a single on either side", |a| {
        a.fld(dword_ptr(esi))?;
        a.fmul_2(st0, st1)?;
        a.fxch(st0, st1)?;
        a.fmul(dword_ptr(esi))?;
        a.ret()
    });
    let y = f32::from_bits(0x3fff_ffff);
    let values = [
        // 29 and 30 significant bits. The latter product needs rounding.
        (1.5 + 2f64.powi(-28), y),
        (1.5 + 2f64.powi(-29), y),
        (1.0 + f64::EPSILON, y),
        (0.0, y),
        (f64::from_bits(1), 0.5),
        (f64::from_bits(1 << 24), 2f32.powi(40)),
        (f64::MIN_POSITIVE, 0.5),
        (f64::MAX, 2.0),
        (1.0, f32::INFINITY),
        (f64::from_bits(0x7ff0_0000_0000_0001), 2.0),
    ];
    let modes = [0x0a7f, 0x0e7f, 0x0b7f, 0x0f7f, 0x087f, 0x0c7f];
    check_ir(
        "tc_x87_directed_product_width",
        vec![fun(&name, body, vec![])],
        values.len() * modes.len() * 4,
        &Hooks {
            prep: &|i, ctx| {
                let (x, y) = values[i / 4 % values.len()];
                let f = &mut ctx.cpu.fpu;
                f.control = modes[i / 4 / values.len()];
                f.st_top = 7;
                f.st[7] = if i & 1 == 0 { x } else { -x };
                ctx.memory
                    .write::<f32>(DATA, if i & 2 == 0 { y } else { -y });
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let (_, suffix) = ll.split_once("double:\n").unwrap();
            let (wide, rest) = suffix.split_once("single:\n").unwrap();
            let (chop, ceil) = wide.split_once("ceil53:\n").unwrap();
            for path in [chop, ceil] {
                assert_eq!(path.matches("product = phi double").count(), 2);
                assert_eq!(path.matches("call double @tcir_residual_mul").count(), 2);
            }
            assert!(!rest.contains("product = phi double"));
        },
    );
}

#[test]
fn tc_x87_window_single_bounds() {
    let _pc = crate::tests_exec::pc_scope(true);
    let tiny = f32::from_bits(1);
    let values = [
        [tiny, tiny, tiny, -tiny],
        [f32::MAX, f32::MAX, f32::MAX, f32::MAX],
        [f32::MAX, f32::MAX, f32::MAX, -f32::MAX],
        [0.0, -0.0, -0.0, 1.0],
        [0.0, f32::INFINITY, 1.0, 2.0],
        [1.0, 2.0, f32::from_bits(0x7f81_2345), 3.0],
    ];
    for long in [false, true] {
        let (name, body) = case("PC=24, finite product bounds and cancellation", move |a| {
            a.fld(dword_ptr(esi))?;
            if long {
                // Seven smallest singles multiply to 2^-1043, subnormal
                // in f64. The last operation needs the general check.
                for _ in 0..6 {
                    a.fmul(dword_ptr(esi))?;
                }
            } else {
                a.fmul(dword_ptr(esi + 4))?;
                a.fld(dword_ptr(esi + 8))?;
                a.fmul(dword_ptr(esi + 12))?;
                a.fxch(st0, st1)?;
                a.fsubp(st1, st0)?;
                a.fld(st0)?;
                a.faddp(st1, st0)?;
            }
            a.fstp(dword_ptr(edi))?;
            a.ret()
        });
        check_ir(
            if long {
                "tc_x87_window_single_long"
            } else {
                "tc_x87_window_single_bounds"
            },
            vec![fun(&name, body, vec![])],
            values.len() * 2,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x087f, 0x0c7f][k / values.len()];
                    for (i, v) in values[k % values.len()].iter().enumerate() {
                        ctx.memory.write::<f32>(DATA + 4 * i as u32, *v);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (_, tail) = ll.split_once("single:\n").unwrap();
                let (fast, _) = tail.split_once("general:\n").unwrap();
                assert_eq!(fast.matches("normal = icmp ult").count(), usize::from(long));
                assert_eq!(
                    fast.matches("finite = icmp ult").count(),
                    if long { 5 } else { 2 }
                );
            },
        );
    }
}

#[test]
fn tc_x87_window_chop_division_sign() {
    let _pc = crate::tests_exec::pc_scope(true);
    let tiny = f64::from_bits(1);
    let cases = [
        (1., 3.),  // nearest below
        (1., 10.), // nearest above
        (1., 4.),  // exact
        (0., 2.),
        (tiny, 4.), // rounded to zero, nonzero remainder
        (tiny, 2.), // tie with zero
        (f64::MIN_POSITIVE, 2.),
        (1., f64::INFINITY),
        (1., 0.),
        (f64::MAX, 0.5),
        (1., f64::from_bits(0x7ff0_0000_0000_0012)),
    ];
    let modes = [0x0e7f, 0x0f7f, 0x0a7f, 0x0c7f];
    for reverse in [false, true] {
        let (name, body) = case("both signs of a directed x87 quotient", move |a| {
            if reverse {
                a.fdivr_2(st0, st1)?;
            } else {
                a.fdiv_2(st0, st1)?;
            }
            a.ret()
        });
        check_ir(
            "tc_x87_window_chop_division_sign",
            vec![fun(&name, body, vec![])],
            4 * cases.len() * modes.len(),
            &Hooks {
                prep: &|k, ctx| {
                    let (a, b) = cases[k / 4 % cases.len()];
                    let f = &mut ctx.cpu.fpu;
                    f.st_top = 6;
                    f.control = modes[k / 4 / cases.len()];
                    f.st[6 + reverse as usize] = if k & 1 == 0 { a } else { -a };
                    f.st[7 - reverse as usize] = if k & 2 == 0 { b } else { -b };
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (_, wide) = ll.split_once("chop53:\n").unwrap();
                let (chop, ceil) = wide.split_once("ceil53:\n").unwrap();
                assert!(chop.contains("widechopnumbits"));
                assert!(!chop.contains("widechopminus"));
                assert!(ceil.contains("wideupminus"));
            },
        );
    }
}

#[test]
fn tc_x87_window_chop_live() {
    // Exercise the full direction and precision matrix with and without
    // enough stack operands. Other tests cover the default PC force.
    let _pc = crate::tests_exec::pc_scope(true);
    let (name, body) = case("values left on the stack across fldcw", |a| {
        a.fdivr(dword_ptr(esi))?;
        a.fmulp(st1, st0)?;
        a.fadd(dword_ptr(esi + 4))?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    let pairs = [
        (3., 7.),
        (2., 1.), // exact quotient
        (3., 1. + f64::EPSILON),
        (f64::from_bits(1), 2.),
        (0., 0.),
        (f64::INFINITY, -1.),
        (f64::from_bits(0x7ff0_0000_0000_0001), 2.),
    ];
    check_ir(
        "tc_x87_window_chop_live",
        vec![fun(&name, body, vec![])],
        pairs.len() * 2 * 16,
        &Hooks {
            prep: &|k, ctx| {
                let (a, b) = pairs[k % pairs.len()];
                let f = &mut ctx.cpu.fpu;
                f.control = 0x007f | (((k / (pairs.len() * 2)) as u16) << 8);
                f.st_top = if k % (pairs.len() * 2) < pairs.len() {
                    6
                } else {
                    7
                };
                f.st[6] = a;
                f.st[7] = b;
                ctx.memory.write::<f32>(DATA, 1.);
                ctx.memory.write::<f32>(DATA + 4, -0.125);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("%masked = and i32 %dcwf, 3584"));
            assert!(ll.contains("%fullchop = and i1 %room, %toward"));
            assert!(ll.contains("br i1 %fullchop, label %chop53, label %other_mode"));
            assert!(ll.contains("%narrow = icmp eq"));
            assert!(ll.contains("inside = icmp ne"));
        },
    );
}

#[test]
fn tc_x87_window_directed_integer() {
    // Control words with PC = 24: the default force (tests_exec::pc_scope), whatever other tests set.
    let _pc = crate::tests_exec::pc_scope(false);
    let (name, body) = case("PC=24, signed integer inputs", |a| {
        a.fild(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi + 4))?;
        a.fiadd(dword_ptr(esi + 8))?;
        a.fmul(dword_ptr(esi + 12))?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    let inputs = [
        0,
        117,
        -19,
        1 << 24,
        -(1 << 24),
        (1 << 24) + 1,
        -(1 << 24) - 1,
        i32::MAX,
        i32::MIN,
    ];
    check_ir(
        "tc_x87_window_directed_integer",
        vec![fun(&name, body, vec![])],
        inputs.len() * 2,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = [0x087f, 0x0c7f][k / inputs.len()];
                ctx.memory.write::<i32>(DATA, inputs[k % inputs.len()]);
                ctx.memory.write::<f32>(DATA + 4, -1.0000001);
                ctx.memory
                    .write::<i32>(DATA + 8, inputs[(k + 2) % inputs.len()]);
                ctx.memory.write::<f32>(DATA + 12, 0.3311);
            },
            ..Hooks::none()
        },
        false,
        |ll| assert_eq!(ll.matches("33554432").count(), 2),
    );
}

#[test]
fn tc_x87_window_directed_branch() {
    for write in [false, true] {
        let (name, body) = case("branch, live x87 status and late retry", move |a| {
            let mut join = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fadd(dword_ptr(esi + 4))?;
            a.fcom(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            if write {
                a.inc(dword_ptr(edi))?;
            }
            a.test(ebx, 1)?;
            a.jnz(join)?;
            a.fmul(dword_ptr(esi + 8))?;
            a.set_label(&mut join)?;
            a.fdiv(dword_ptr(esi + 12))?;
            a.ret()
        });
        let divisors = [3.0f32, 0.0, 1.0, f32::INFINITY, f32::NAN];
        let modes = [0x0c7f, 0x087f, 0x027f, 0x047f, 0x007f];
        check_ir(
            if write {
                "tc_x87_no_retry"
            } else {
                "tc_x87_retry"
            },
            vec![fun(&name, body, vec![])],
            2 * modes.len() * divisors.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = modes[(k / 2) % modes.len()];
                    ctx.cpu.regs.ebx = k as u32 & 1;
                    ctx.memory.write::<f32>(DATA, 1.0);
                    ctx.memory.write::<f32>(DATA + 4, -2f32.powi(-60));
                    ctx.memory.write::<f32>(DATA + 8, 1.25);
                    ctx.memory
                        .write::<f32>(DATA + 12, divisors[k / (2 * modes.len())]);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("define internal i64 @t_1000_pc24("), !write);
                if !write {
                    let hot = ll.split("define internal").next().unwrap();
                    assert_eq!(windows(hot), 0);
                    assert!(hot.contains("fcmp ord double"));
                    assert!(ll.contains("label %general"));
                }
            },
        );
    }
}

#[test]
fn tc_x87_directed_inline_limit() {
    for count in [4, 5, 16, 17] {
        let (name, body) = case("bounded directed arithmetic", move |a| {
            a.fld(dword_ptr(esi))?;
            for _ in 1..count {
                a.fmul(dword_ptr(esi + 4))?;
            }
            a.fdiv(dword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        check_ir(
            "tc_x87_directed_inline_limit",
            vec![fun(&name, body, vec![])],
            12,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x027f, 0x087f, 0x0c7f][k % 3];
                    ctx.memory.write::<f32>(DATA, 1.25);
                    ctx.memory.write::<f32>(DATA + 4, -1.2);
                    ctx.memory
                        .write::<f32>(DATA + 8, [3.0, -3.0, 0.0, f32::NAN][k / 3]);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (_, window) = ll.split_once("define internal void @x87_slow_").unwrap();
                let signature = window.lines().next().unwrap();
                assert!(window.contains("%dpf = load atomic"));
                assert_eq!(signature.contains("alwaysinline"), count <= 16);
                assert_eq!(signature.contains("noinline cold"), count > 16);
            },
        );
    }
}

#[test]
fn tc_x87_directed_retry_after_compare() {
    let modes = [0x083f, 0x0c3f, 0x0a3f, 0x0e3f];
    let compare = [1.0, 2.0, 3.0, f32::NAN];
    // Zero forces a retry after the compare. The retried FCC and stack
    // must both reach the caller even when the first attempt changed FCC.
    let divisor = [3.0, 0.0, -3.0, f32::INFINITY];
    for pc in [false, true] {
        let _pc = crate::tests_exec::pc_scope(pc);
        let (name, body) = case("compare then divide before reading status", |a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fadd(dword_ptr(esi + 8))?;
            a.fcom(dword_ptr(esi + 12))?;
            a.fdiv(dword_ptr(esi + 16))?;
            a.fnstsw(ax)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        check_ir(
            "tc_x87_directed_retry_after_compare",
            vec![fun(&name, body, vec![])],
            modes.len() * compare.len() * divisor.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = modes[k % modes.len()];
                    let k = k / modes.len();
                    let c = compare[k % compare.len()];
                    let d = divisor[k / compare.len()];
                    for (i, v) in [1.5, 2.0, -1.0, c, d].into_iter().enumerate() {
                        ctx.memory.write::<f32>(DATA + 4 * i as u32, v);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (_, window) = ll.split_once("define internal void @x87_slow_").unwrap();
                let (prefix, _) = window.split_once("%dpf = load atomic").unwrap();
                assert!(!prefix.contains("call double @tcir_x87"));
            },
        );
    }
}

#[test]
fn tc_x87_directed_retry_after_stores() {
    // An earlier store feeds the next group. A failed final division
    // must retry from the saved TOP without repeating the first store.
    let modes = [0x023f, 0x083f, 0x0c3f, 0x0a3f, 0x0e3f];
    let divisors = [3.0, 0.0, -3.0, f32::NAN];
    for pc in [false, true] {
        let _pc = crate::tests_exec::pc_scope(pc);
        let (name, body) = case("directed arithmetic between guest stores", |a| {
            a.fld(dword_ptr(esi))?;
            for off in [0, 4] {
                a.fmul(dword_ptr(esi + 4))?;
                a.fadd(dword_ptr(esi + 8))?;
                a.fsub(dword_ptr(esi + 12))?;
                a.fst(dword_ptr(esi + off))?;
                a.fadd(dword_ptr(esi + off))?;
            }
            a.fdiv(dword_ptr(esi + 16))?;
            a.fnstsw(ax)?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        });
        check_ir(
            "tc_x87_directed_retry_after_stores",
            vec![fun(&name, body, vec![])],
            modes.len() * divisors.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = modes[k % modes.len()];
                    let d = divisors[k / modes.len()];
                    for (i, v) in [1.25, 0.2, 3.0, 1.0, d].into_iter().enumerate() {
                        ctx.memory.write::<f32>(DATA + 4 * i as u32, v);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| assert!(ll.matches("%dpf = load atomic").count() >= 3),
        );
    }
}

#[test]
fn tc_x87_window_directed_suffix() {
    let (name, body) = case("PC=24 restart after a guest store", |a| {
        a.fild(dword_ptr(esi))?;
        a.inc(dword_ptr(edi))?;
        a.mov(ebx, dword_ptr(edi))?;
        a.fild(dword_ptr(esi + 4))?;
        a.fmul(dword_ptr(esi + 8))?;
        a.faddp(st1, st0)?;
        a.fdiv(dword_ptr(esi + 12))?;
        a.fcomp(qword_ptr(esi + 16))?;
        a.fnstsw(ax)?;
        a.ret()
    });
    let modes = [0x087f, 0x0c7f, 0x027f, 0x047f];
    let inputs = [
        (2, -3, 3.0, 1.0),
        ((1 << 24) + 1, -3, 3.0, -0.1),
        (2, i32::MAX, 3.0, 1.0),
        (2, -3, 1.0, f64::NAN),
        (2, -3, 0.0, -1.0),
        (2, -3, f32::NAN, -1.0),
    ];
    check_ir(
        "tc_x87_window_directed_suffix",
        vec![fun(&name, body, vec![])],
        inputs.len() * modes.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (a, b, d, c) = inputs[k % inputs.len()];
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = modes[k / inputs.len()];
                ctx.memory.write::<i32>(DATA, a);
                ctx.memory.write::<i32>(DATA + 4, b);
                ctx.memory.write::<f32>(DATA + 8, 0.327);
                ctx.memory.write::<f32>(DATA + 12, d);
                ctx.memory.write::<f64>(DATA + 16, c);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let (before, after) = ll.split_once("label %single").unwrap();
            assert!(before.contains("!tbaa !4"));
            assert!(after.contains("%narrow = icmp eq"));
            assert!(after.contains("inside = icmp ne"));
        },
    );
}

#[test]
fn tc_x87_window_directed_fist() {
    let modes = [0x087f, 0x0c7f, 0x027f, 0x047f];
    let values = [
        -1.75f32,
        1.25,
        0.0,
        -32768.5,
        32767.5,
        i32::MIN as f32,
        i32::MAX as f32,
        i64::MIN as f32,
        i64::MAX as f32,
        f32::MAX,
        f32::INFINITY,
        f32::NAN,
    ];
    for native in [
        false,
        #[cfg(target_arch = "x86_64")]
        true,
    ] {
        let (name, body) = case("PC=24 arithmetic followed by FIST and FISTP", |a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fadd(dword_ptr(esi + 8))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fist(word_ptr(edi))?;
            a.fist(dword_ptr(edi + 4))?;
            a.fistp(qword_ptr(edi + 8))?;
            a.ret()
        });
        crate::tests_tcexec_fns::check_target(
            if native {
                "tc_x87_native_directed_fist"
            } else {
                "tc_x87_directed_fist"
            },
            vec![fun(&name, body, vec![])],
            values.len() * modes.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = modes[k / values.len()];
                    ctx.memory.write::<f32>(DATA, values[k % values.len()]);
                    ctx.memory.write::<f32>(DATA + 4, 1.0);
                    ctx.memory.write::<f32>(DATA + 8, 0.0);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let (wide, tail) = ll.split_once("single:\n").unwrap();
                let (_, wide) = wide.split_once("chop53:\n").unwrap();
                let (chop, ceil) = wide.split_once("ceil53:\n").unwrap();
                for (path, round_up) in [(chop, "false"), (ceil, "true")] {
                    assert!(!path.contains("i1 %ceil,"));
                    let instr = if native { "inc = and" } else { "r = select" };
                    assert!(path.contains(&format!("{instr} i1 {round_up},")));
                }
                let (fast, _) = tail.split_once("general:\n").unwrap();
                assert_eq!(
                    fast.contains("call i64 @llvm.x86.sse2.cvttsd2si64("),
                    native
                );
                assert_eq!(fast.contains("call double @llvm.ceil.f64("), !native);
            },
        );
    }
}

#[test]
fn tc_x87_window_short_difference() {
    let (name, body) = case("PC=24 difference in a short window", |a| {
        a.fsubp(st1, st0)?;
        a.ret()
    });
    let pairs = [
        (0.125, 2.0),
        (2f64.powi(-60), 1.0),
        (-2f64.powi(-60), 1.0),
        (1.0 + f64::EPSILON, 1.0),
        (f64::MAX, -f64::MAX),
        (f64::INFINITY, f64::INFINITY),
        (f64::NAN, 0.0),
    ];
    let modes = [0x0c7f, 0x087f, 0x027f, 0x047f];
    check_ir(
        "tc_x87_window_short_difference",
        vec![fun(&name, body, vec![])],
        pairs.len() * modes.len(),
        &Hooks {
            prep: &|k, ctx| {
                let f = &mut ctx.cpu.fpu;
                f.st_top = 6;
                f.control = modes[k / pairs.len()];
                (f.st[6], f.st[7]) = pairs[k % pairs.len()];
            },
            ..Hooks::none()
        },
        false,
        |ll| assert!(ll.contains("label %single")),
    );
}

#[test]
fn tc_x87_directed_conversions() {
    let controls = [
        0x027f, 0x067f, 0x0a7f, 0x0e7f, 0x087f, 0x0c7f, 0x097f, 0x0d7f,
    ];
    let values = [
        0.0,
        -0.0,
        -1.75,
        1.25,
        f64::from_bits(1),
        -f64::from_bits(1),
        1.0 + f64::EPSILON,
        -1.0 - f64::EPSILON,
        32767.5,
        -32768.25,
        2147483647.5,
        -2147483648.25,
        i64::MIN as f64,
        i64::MAX as f64,
        f64::MAX,
        -f64::MAX,
        f64::NEG_INFINITY,
        f64::NAN,
        f64::from_bits(0xfff1_2345_6789_abcd),
    ];
    for (native, exact) in [
        (false, false),
        (false, true),
        #[cfg(target_arch = "x86_64")]
        (true, false),
    ] {
        let (name, body) = case("FST and FIST in a conversion-only window", |a| {
            a.fld(st0)?;
            a.fst(dword_ptr(edi))?;
            a.fist(word_ptr(edi + 4))?;
            a.fist(dword_ptr(edi + 8))?;
            a.fistp(qword_ptr(edi + 16))?;
            a.fild(qword_ptr(edi + 16))?;
            a.fstp(dword_ptr(edi + 24))?;
            a.fnstsw(ax)?;
            a.ret()
        });
        crate::tests_tcexec_fns::check_target(
            "tc_x87_directed_conversions",
            vec![fun(&name, body, vec![])],
            values.len() * controls.len() * 3,
            &Hooks {
                prep: &|k, ctx| {
                    let f = &mut ctx.cpu.fpu;
                    f.st_top = [7, 0, 8][k / (controls.len() * values.len())];
                    f.control = controls[k / values.len() % controls.len()];
                    f.st.fill(values[k % values.len()]);
                },
                ..Hooks::none()
            },
            exact,
            native,
            |ll| {
                if exact {
                    assert!(!ll.contains("\ncast:\n"));
                    return;
                }
                let (guard, code) = ll.split_once("\ncast:\n").unwrap();
                let (cast, _) = code.split_once("\ngeneral:\n").unwrap();
                assert!(guard.contains("%use = and i1 %directed, %room"));
                assert!(cast.contains("fptrunc double"));
                assert!(cast.contains("sitofp i64"));
                assert!(cast.contains(if native {
                    "@llvm.x86.sse2.cvttsd2si64"
                } else {
                    "@llvm.fptosi.sat.i64.f64"
                }));
                // A conversion may write guest memory. Never retry a
                // partially committed window after passing the guard.
                assert!(!cast.contains("label %general"));
            },
        );
    }
}

#[test]
fn tc_x87_window_f32_roundtrip() {
    let (name, body) = case("FSTP exact single and rounding corrections", |a| {
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    let values = [
        -0.0f64,
        1.25,
        1.0 + f64::EPSILON,
        -1.0 - f64::EPSILON,
        f32::from_bits(1) as f64,
        (f32::from_bits(1) as f64) / 2.0,
        f32::MAX as f64,
        -f64::MAX,
        f64::INFINITY,
        f64::from_bits(0xfff1_2345_6789_abcd),
    ];
    let modes = [0x0c7f, 0x087f, 0x007f, 0x047f, 0x027f];
    check_ir(
        "tc_x87_window_f32_roundtrip",
        vec![fun(&name, body, vec![])],
        values.len() * modes.len(),
        &Hooks {
            prep: &|k, ctx| {
                let f = &mut ctx.cpu.fpu;
                f.st_top = 7;
                f.control = modes[k / values.len()];
                f.st[7] = values[k % values.len()];
            },
            ..Hooks::none()
        },
        false,
        |ll| assert!(ll.contains("exact = fcmp oeq double")),
    );
}

#[test]
fn tc_x87_window_forwarded_call_result() {
    let (name, body) = case("forwarded and local uses of the same FP return", |a| {
        a.call((CODE + SPAN) as u64)?;
        a.call((CODE + 2 * SPAN) as u64)?;
        a.call((CODE + SPAN) as u64)?;
        for _ in 0..16 {
            let mut skip = a.create_label();
            a.fadd(dword_ptr(esi))?;
            a.test(ebx, 1)?;
            a.jz(skip)?;
            a.inc(ebx)?;
            a.set_label(&mut skip)?;
        }
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    let (_, produce) = case("change depth or precision at either return", |a| {
        let mut done = a.create_label();
        a.fldcw(word_ptr(esi + edx * 2 + 4))?;
        a.fld1()?;
        a.inc(edx)?;
        a.cmp(edx, ecx)?;
        a.jne(done)?;
        a.fldz()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let (_, consume) = case("consume the forwarded value", |a| {
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_forwarded_call_result",
        vec![fun(&name, body, vec![produce, consume])],
        24,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = if k < 12 { 8 } else { 5 };
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.ecx = (k % 3) as u32;
                ctx.cpu.regs.ebx = (k / 3) as u32;
                ctx.cpu.regs.edx = 0;
                ctx.memory.write::<f32>(DATA, 0.1);
                ctx.memory
                    .write::<u16>(DATA + 4, if k / 3 % 2 == 0 { 0x027f } else { 0x007f });
                ctx.memory
                    .write::<u16>(DATA + 6, if k / 6 % 2 == 0 { 0x027f } else { 0x0e7f });
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("%fixed = and i1 %initial, %plain"));
            assert_eq!(windows(hot), 0);
            assert_eq!(
                hot.lines()
                    .filter(|l| l.contains("result_top = icmp eq i32") && l.ends_with(", 7"))
                    .count(),
                2
            );
            assert_eq!(
                hot.matches("rest = tail call i64 @t_1000_windows").count(),
                3
            );
        },
    );
}

#[test]
fn tc_x87_window_call_result() {
    let (name, body) = case("loop consuming a floating-point return", |a| {
        let mut again = a.create_label();
        a.mov(ecx, 2)?;
        a.fld1()?;
        a.fstp(qword_ptr(edi))?;
        a.set_label(&mut again)?;
        a.call((CODE + SPAN) as u64)?;
        a.fadd(dword_ptr(esi))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fld1()?;
        a.mov(ecx, 3)?;
        a.rep().movsb()?;
        a.fstp(qword_ptr(edi + 16))?;
        a.ret()
    });
    let (_, callee) = case("push one or two values and select precision", |a| {
        let mut done = a.create_label();
        a.fldcw(word_ptr(esi + 4))?;
        a.fld1()?;
        a.test(edx, edx)?;
        a.jz(done)?;
        a.fld1()?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "tc_x87_window_call_result",
        vec![fun(&name, body, vec![callee])],
        4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.edx = (k & 1) as u32;
                ctx.memory.write::<u16>(DATA + 4, [0x027f, 0x007f][k / 2]);
                ctx.memory.write::<f32>(DATA, 0.1);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert_eq!(windows(hot), 0);
            assert!(hot.contains("call void @tcir_rep_movs"));
            assert!(hot.contains("rest = tail call i64 @t_1000_windows"));
            assert!(
                hot.lines()
                    .any(|l| l.contains("icmp eq i32") && l.ends_with(", 7"))
            );
            assert_eq!(hot.matches("pc_rc = and i32").count(), 2);
        },
    );
}

/// #2859. A recursive comparison returns 4.0 in ST(0). The next FLD
/// must push 3.0 into slot 6 and leave the returned value in slot 7.
#[test]
fn codexrev4_comparison_recursive_top() {
    let (name, body) = case("recursive comparison whose base case leaves st0", |a| {
        let mut entry = a.create_label();
        let mut base = a.create_label();
        a.set_label(&mut entry)?;
        for _ in 0..5 {
            a.fld(qword_ptr(esi))?;
            a.fcomp(qword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
        }
        a.test(ecx, ecx)?;
        a.jz(base)?;
        a.dec(ecx)?;
        a.call(entry)?;
        a.fld(qword_ptr(esi + 16))?;
        a.fstp(qword_ptr(edi))?;
        a.fld(qword_ptr(esi + 16))?;
        a.fcomp(qword_ptr(esi + 8))?;
        a.fnstsw(ax)?;
        a.ret()?;
        a.set_label(&mut base)?;
        a.fld(qword_ptr(esi + 24))?;
        a.ret()
    });
    check_ir(
        "codexrev4_comparison_recursive_top",
        vec![fun(&name, body, vec![])],
        4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = (k & 1) as u32;
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.st = [0.0; 8];
                ctx.cpu.fpu.control = [0x027f, 0x0c7f][k / 2];
                ctx.memory.write::<f64>(DATA, 1.0);
                ctx.memory.write::<f64>(DATA + 8, 2.0);
                ctx.memory.write::<f64>(DATA + 16, 3.0);
                ctx.memory.write::<f64>(DATA + 24, 4.0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(!hot.contains("%origin = getelementptr double"));
            assert!(hot.contains("empty = icmp eq i32"));
            assert!(hot.contains("tail call i64 @t_1000_windows"));
        },
    );
}

#[test]
fn tc_balanced_x87_registers() {
    let (name, body) = case("register and f32 operands in a balanced loop", |a| {
        let mut again = a.create_label();
        a.xor(edx, edx)?;
        a.div(ebx)?;
        a.set_label(&mut again)?;
        a.fld(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi + 4))?;
        a.fld(st0)?;
        a.fsub(qword_ptr(edi))?;
        a.fxch(st0, st1)?;
        a.faddp(st1, st0)?;
        a.fst(qword_ptr(edi + 16))?;
        a.fadd(qword_ptr(edi + 16))?;
        a.fst(qword_ptr(edi + 24))?;
        a.fld(dword_ptr(esi + 8))?;
        a.fst(st1)?;
        a.faddp(st1, st0)?;
        a.fstp(dword_ptr(edi + 8))?;
        a.add(esi, 4)?;
        a.sub(ecx, 2)?;
        a.jnz(again)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    check_ir(
        "tc_balanced_x87_registers",
        vec![fun(&name, body, vec![])],
        18,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = [2, 10][k % 2];
                ctx.cpu.regs.ebx = 3;
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 2 % 3];
                ctx.cpu.fpu.st_top = [8, 3, 0][k / 6];
                for j in 0..8 {
                    ctx.memory.write::<f32>(DATA + 4 * j, 1.2 + j as f32);
                }
                ctx.memory.write::<f64>(ctx.cpu.regs.edi, 2.5);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("x87loop"));
            assert!(ll.contains("stream5fits = icmp ule i64"));
            assert!(ll.contains("_base5, i64 24"));
            assert!(ll.contains("_p1fast = phi i32"));
        },
    );
}

#[test]
fn tc_balanced_x87_live_slots() {
    let (name, body) = case("two live slots across a local x87 loop", |a| {
        let mut again = a.create_label();
        a.xor(edx, edx)?;
        a.div(ebx)?;
        a.fld(qword_ptr(edi))?;
        a.fld(qword_ptr(edi + 8))?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(esi))?;
        a.fmul_2(st0, st1)?;
        a.faddp(st2, st0)?;
        a.fxch(st0, st1)?;
        a.fst(qword_ptr(edi + 16))?;
        a.add(esi, 8)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(qword_ptr(edi + 24))?;
        a.fstp(qword_ptr(edi + 32))?;
        a.xor(eax, eax)?;
        a.ret()
    });
    check_ir(
        "tc_balanced_x87_live_slots",
        vec![fun(&name, body, vec![])],
        18,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = [1, 5][k % 2];
                ctx.cpu.regs.ebx = 3;
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 2 % 3];
                ctx.cpu.fpu.st_top = [8, 5, 2][k / 6];
                for j in 0..8 {
                    ctx.memory.write::<f64>(DATA + 8 * j, 1.2 + j as f64);
                }
                ctx.memory.write::<f64>(ctx.cpu.regs.edi, 2.5);
                ctx.memory.write::<f64>(ctx.cpu.regs.edi + 8, -0.2);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("live0 = phi double"));
            assert!(ll.contains("live1 = phi double"));
        },
    );
}

#[test]
fn tc_balanced_x87_dword_pairs() {
    use crate::tests_tcexec_fns::STACK;
    let (name, body) = case("two halves of a stack double", |a| {
        let mut again = a.create_label();
        a.fldcw(word_ptr(esi))?;
        a.mov(ebp, esp)?;
        a.mov(esp, ebx)?;
        a.set_label(&mut again)?;
        a.mov(eax, dword_ptr(esi + 8))?;
        a.mov(dword_ptr(esp + 0x10000), eax)?;
        a.mov(eax, dword_ptr(esi + 12))?;
        a.mov(dword_ptr(esp + 0x10004), eax)?;
        a.fld(qword_ptr(esp + 0x10000))?;
        a.fadd(qword_ptr(esp + 0x10000))?;
        a.fstp(qword_ptr(esp + 0x10010))?;
        // A partial store straddles both words. An unknown destination
        // may or may not alias either half on the next load.
        a.mov(word_ptr(esp + 0x10003), 0x1234)?;
        a.fld(qword_ptr(esp + 0x10000))?;
        a.fstp(qword_ptr(edi))?;
        a.mov(dword_ptr(esp + 0x10000), eax)?;
        a.mov(dword_ptr(esp + 0x10004), eax)?;
        a.mov(dword_ptr(edx), 0x40810000)?;
        a.fld(qword_ptr(esp + 0x10000))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.fld(qword_ptr(esp + 0x10010))?;
        a.fstp(qword_ptr(edi + 16))?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.mov(esp, ebp)?;
        a.ret()
    });
    check_ir(
        "tc_balanced_x87_dword_pairs",
        vec![fun(&name, body, vec![])],
        48,
        &Hooks {
            prep: &|k, ctx| {
                let base = if k / 2 % 2 == 0 { STACK - 128 } else { 0xfff0 };
                ctx.cpu.regs.ebx = base.wrapping_sub(0x10000);
                ctx.cpu.regs.edx = [base, base + 4, DATA + 32][k / 4 % 3];
                ctx.cpu.regs.ecx = [1, 5][k / 12 % 2];
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<u16>(DATA, 0x027f);
                ctx.memory.write::<u64>(
                    DATA + 8,
                    [(-1.25f64).to_bits(), 0x7ff0_0000_0000_0001][k / 24],
                );
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert_eq!(ll.matches("serialupper = shl i64").count(), 2);
            assert!(ll.contains("stream6fits = icmp ule i64"));
            assert!(ll.contains("load volatile double"));
        },
    );
}

#[test]
fn tc_balanced_x87_slot_rotation() {
    let (name, body) = case("x87 slot rotation with serial and parallel guests", |a| {
        let mut again = a.create_label();
        a.fldcw(word_ptr(esi))?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(edi + 16))?;
        a.fxch(st0, st1)?;
        a.fst(qword_ptr(edi + 16))?;
        a.fxch(st0, st1)?;
        a.fstp(qword_ptr(edi + 8))?;
        a.fstp(qword_ptr(edi))?;
        a.fld(qword_ptr(edi + 16))?;
        a.fld(qword_ptr(edi + 8))?;
        a.fstp(qword_ptr(edi + 16))?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    check_ir(
        "tc_balanced_x87_slot_rotation",
        vec![fun(&name, body, vec![])],
        36,
        &Hooks {
            prep: &|k, ctx| {
                // The harness alternates the scheduler each invocation.
                ctx.cpu.regs.ecx = [1, 5][k / 2 % 2];
                ctx.cpu.fpu.st_top = [6, 0, 8][k / 4 % 3];
                ctx.memory
                    .write::<u16>(DATA, [0x027f, 0x007f, 0x0e7f][k / 12]);
                ctx.memory.write::<u64>(
                    ctx.cpu.regs.edi + 16,
                    [
                        0x7ff0_0000_0000_0001,
                        0x7ff8_0000_0000_0002,
                        (-1.5f64).to_bits(),
                    ][k / 12],
                );
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("load atomic i8, ptr @tcir_parallel"));
            assert!(ll.contains("sharedlive0 = phi double"));
            assert!(ll.contains("seriallive0 = phi double"));
            assert_eq!(ll.matches("load volatile double").count(), 3);
            assert_eq!(ll.matches("store volatile double").count(), 4);
            assert_eq!(crate::tests_tcexec_parallel::copies(ll, "x87"), 1);
        },
    );
}

#[test]
fn tc_balanced_x87_product_seeds() {
    let mut cases = Vec::new();
    for (x, y) in [(1, 1), (-2, 3)] {
        for enter in [0, 1] {
            let (name, body) = case("integer products feeding FILD", move |a| {
                let mut again = a.create_label();
                a.fldcw(word_ptr(esi))?;
                a.mov(eax, x)?;
                a.mov(edx, y)?;
                a.set_label(&mut again)?;
                a.imul_2(eax, edx)?;
                a.imul_2(edx, eax)?;
                a.mov(dword_ptr(esi + 4), eax)?;
                a.fild(dword_ptr(esi + 4))?;
                a.fstp(qword_ptr(esi + 8))?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.ret()
            });
            let mut f = fun(&name, body, vec![]);
            f.enter = enter;
            cases.push(f);
        }
    }
    // The second pair changes on the backedge. A resume can match both
    // constants, only one of them, or neither. Compare the entire state.
    check_ir(
        "tc_balanced_x87_product_seeds",
        cases,
        48,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [8, 3][k / 24];
                ctx.cpu.regs.ecx = [1, 2, 5][k / 2 % 3];
                (ctx.cpu.regs.eax, ctx.cpu.regs.edx) =
                    [(1, 1), (1, 3), (u32::MAX - 1, 3), (0x8000_0001, 9)][k / 6 % 4];
                ctx.memory.write::<u16>(DATA, 0x027f);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("seed0 = icmp eq i32"));
            assert!(ll.contains("seed2 = icmp eq i32"));
            assert!(ll.contains("_p0fast = phi i32 [ -2,"));
        },
    );
}

#[test]
fn tc_balanced_x87_integer_fill() {
    // The counter value and the first FILD input are independent on entry.
    // Exercise all four tail lengths, including one complete scalar group.
    for (limit, spill, pack) in [
        (32, 4, true),
        (33, 12, true),
        (34, 8, true),
        (35, 4, true),
        (35, 16, false), // first output overwrites the counter cell
        (35, 13, false), // one byte overlaps
        (5, 4, false),
        (36, 8, true), // wrapping effective addresses
    ] {
        let offset = if limit == 36 { 0x0100_0000 } else { 0 };
        let (name, body) = case("FILD counter to float array", move |a| {
            let mut again = a.create_label();
            a.fldcw(word_ptr(esi + offset))?;
            a.set_label(&mut again)?;
            a.fild(dword_ptr(esi + (offset + spill)))?;
            a.inc(eax)?;
            a.cmp(eax, limit)?;
            a.mov(dword_ptr(esi + (offset + spill)), eax)?;
            a.fstp(dword_ptr(esi + eax * 4 + (offset + 12)))?;
            a.jl(again)?;
            a.cmp(ebx, 1)?;
            a.ret()
        });
        check_ir(
            "tc_balanced_x87_integer_fill",
            vec![fun(&name, body, vec![])],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    // check_ir alternates serial and parallel guests. Enter
                    // from the middle, wrap through zero, miss alignment,
                    // or force the original TOP or rounding fallback.
                    let mode = k / 8;
                    let data = DATA + u32::from(mode == 1);
                    ctx.cpu.regs.esi = data.wrapping_sub(offset as u32);
                    ctx.cpu.regs.eax = match mode {
                        2 => 2,
                        3 => u32::MAX,
                        _ => 0,
                    };
                    ctx.cpu.fpu.st_top = if mode == 4 { 0 } else { 8 };
                    ctx.memory
                        .write::<u16>(data, if mode == 5 { 0x0e7f } else { 0x027f });
                    ctx.memory.write::<i32>(
                        data + spill as u32,
                        [i32::MIN, i32::MAX, 16_777_217, -16_777_219][k / 2 % 4],
                    );
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert_eq!(ll.contains("sitofp <4 x i32>"), pack, "{ll}");
                if pack {
                    let mode = crate::tests_tcexec_parallel::sites(ll);
                    assert_eq!(mode.iter().filter(|s| s.kind == "fild").count(), 1);
                    assert!(ll.contains("store volatile <4 x float>"));
                    let (_, fallback) = ll.split_once("rest:\n").unwrap();
                    let (scalar, _) = fallback.split_once("done:\n").unwrap();
                    assert_eq!(scalar.matches("load volatile i32").count(), 1);
                    assert_eq!(scalar.matches("store volatile i32").count(), 2);
                }
            },
        );
    }
}

#[test]
fn tc_balanced_x87_integer_transfers() {
    for carry in [false, true] {
        let (name, body) = case("FILD stores with live or masked IMUL flags", move |a| {
            let mut again = a.create_label();
            a.fldcw(word_ptr(esi))?;
            a.set_label(&mut again)?;
            a.add(eax, 7)?;
            a.mov(dword_ptr(esi + 4), eax)?;
            a.imul_2(eax, ebx)?;
            a.fild(dword_ptr(esi + 4))?;
            a.fstp(qword_ptr(edi))?;
            a.imul_2(eax, edx)?;
            a.dec(ecx)?;
            a.mov(dword_ptr(esi + 4), eax)?;
            a.fild(dword_ptr(esi + 4))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.jnz(again)?;
            if carry {
                a.setb(dl)?;
            }
            a.cmp(eax, 1)?;
            a.ret()
        });
        check_ir(
            "tc_balanced_x87_integer_transfers",
            vec![fun(&name, body, vec![])],
            24,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.ecx = [1, 5][k % 2];
                    ctx.cpu.regs.eax = [9, 0x7fff_fff8][k / 2 % 2];
                    ctx.cpu.regs.ebx = 5;
                    ctx.cpu.regs.edx = 7;
                    ctx.cpu.fpu.st_top = [8, 0][k / 4 % 2];
                    ctx.memory
                        .write::<u16>(DATA, [0x027f, 0x007f, 0x0e7f][k / 8]);
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                assert!(ll.contains("x87loop"));
                assert!(ll.contains("fastsrc = sitofp i32"));
                assert!(!ll.contains("fastquiet = call double @llvm.canonicalize.f64"));
                assert_eq!(ll.matches("store volatile double").count(), 2);
                // The fall-through masks execute after the last trip.
                let (_, exit) = ll.split_once("done:\n").unwrap();
                assert!(exit.contains("fast = and i32"));
                assert_eq!(exit.contains("fast = or i32"), carry);
            },
        );
    }
}

#[test]
fn tc_x87_integer_store() {
    let (name, body) = case("FILD integer stays finite until arithmetic", |a| {
        a.fild(qword_ptr(esi))?;
        a.fst(qword_ptr(edi))?;
        a.fmul(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    check_ir(
        "tc_x87_integer_store",
        vec![fun(&name, body, vec![])],
        12,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = [0x027f, 0x007f][k % 2];
                ctx.memory
                    .write::<i64>(DATA, [i64::MIN, 17, i64::MAX][k / 2 % 3]);
                ctx.memory
                    .write::<u64>(DATA + 8, [0x7ff0_0000_0000_0001, 0.5f64.to_bits()][k / 6]);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            let (before, after) = hot.split_once("fmul double").unwrap();
            assert!(before.contains("sitofp i64"));
            assert!(!before.contains("call double @llvm.canonicalize.f64"));
            assert!(after.contains("call double @llvm.canonicalize.f64"));
        },
    );
}

#[test]
fn tc_balanced_x87_scale() {
    let (name, body) = case("normal and exceptional x87 scale factors", |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        a.fscale()?;
        a.fchs()?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    // FSCALE truncates toward zero, even under directed rounding.
    let exponents = [
        -1024.0,
        -1023.0,
        -1022.75,
        -1022.0,
        -1.5,
        -0.75,
        0.0,
        0.25,
        3.5,
        1023.5,
        1024.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(0x7ff0_0000_0000_0123),
    ];
    let inputs = [
        -0.0,
        f64::from_bits(1),
        -0.75,
        1.5,
        f64::MAX,
        f64::NEG_INFINITY,
        f64::from_bits(0xfff0_1234_5678_9abc),
    ];
    check_ir(
        "tc_balanced_x87_scale",
        vec![fun(&name, body, vec![])],
        inputs.len() * exponents.len() * 2,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = 2;
                ctx.cpu.fpu.control = [0x027f, 0x0e7f][k % 2];
                ctx.cpu.fpu.st_top = 6;
                ctx.cpu.fpu.st[6] = inputs[(k / 2) % inputs.len()];
                ctx.cpu.fpu.st[7] = exponents[(k / 2) / inputs.len()];
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("fastbits = shl i64"));
            assert!(ll.contains("fasthelper = call double @tcir_fscale"));
        },
    );
}

#[test]
fn tc_x87_repeated_countdown() {
    for shape in 0..14 {
        let (name, body) = case("repeat a nested accumulation", move |a| {
            let mut outer = a.create_label();
            let mut inner = a.create_label();
            a.fld(qword_ptr(esi))?;
            if shape == 7 {
                // An edge straight to the inner loop bypasses the reset.
                a.test(edx, 1)?;
                a.jz(outer)?;
                a.mov(ecx, 1)?;
                a.fld(st0)?;
                a.jmp(inner)?;
            }
            a.set_label(&mut outer)?;
            if shape == 3 {
                a.fld(qword_ptr(edi))?;
                a.fstp(st0)?;
            }
            a.fst(qword_ptr(esp - 24))?;
            a.mov(ecx, 3)?;
            a.fld(qword_ptr(esp - 24))?;
            match shape {
                1 => a.add(ebp, 1)?, // eligible, but the dynamic check must fail
                5 => a.mov(edx, ebx)?,
                6 => a.fnstsw(ax)?,
                _ => (),
            }
            a.set_label(&mut inner)?;
            a.fadd(qword_ptr(edi))?;
            a.fst(qword_ptr(esp - if shape == 2 { 21 } else { 24 }))?;
            if shape == 4 {
                a.fst(st1)?;
            }
            if shape == 11 {
                a.fcom(qword_ptr(esi))?;
                a.fnstsw(ax)?;
            }
            a.dec(ecx)?;
            a.jnz(inner)?;
            a.fstp(st0)?;
            if shape == 10 {
                a.sub(ebx, 2)?;
            } else {
                a.dec(ebx)?;
            }
            a.jnz(outer)?;
            if shape == 13 {
                a.sete(cl)?;
            }
            a.fstp(qword_ptr(esi + 8))?;
            a.cmp(edx, 1)?;
            a.ret()
        });
        let mut f = fun(&name, body, vec![]);
        if shape == 9 {
            f.enter = 1;
        }
        if shape == 12 {
            f.spin = Some((false, 0));
        }
        check_ir(
            "tc_x87_repeated_countdown",
            vec![f],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    let seed = [
                        0.5,
                        -0.0,
                        f64::from_bits(1),
                        f64::from_bits(0x7ff8_0123_4567_89ab),
                    ][k / 2 % 4];
                    let regs = &mut ctx.cpu.regs;
                    regs.ebx = [1, 2, 7, 11][k / 6 % 4] * if shape == 10 { 2 } else { 1 };
                    ctx.memory.write::<f64>(regs.esi, seed);
                    ctx.memory.write::<f64>(regs.edi, 0.125);
                    // Read the same word, a partial overlap, or disjoint data.
                    if k / 2 % 3 != 0 {
                        regs.edi = regs.esp - 24 + u32::from(k / 2 % 3 == 2);
                    }
                    let fp = &mut ctx.cpu.fpu;
                    fp.st_top = if shape == 9 || k >= 40 { 7 } else { 8 };
                    fp.st[7] = seed;
                    fp.control = if (32..40).contains(&k) {
                        0x0e7f
                    } else {
                        0x027f
                    };
                },
                ..Hooks::none()
            },
            shape == 8,
            |ll| {
                let seen = crate::tests_tcexec_parallel::sites(ll)
                    .iter()
                    .any(|s| s.kind == "repeat");
                assert_eq!(seen, matches!(shape, 0 | 1 | 9 | 11), "shape {shape}");
            },
        );
    }
}

#[test]
fn tc_balanced_x87_fixed_point() {
    for shape in 0..10 {
        let (name, body) = case("numeric countdown with two live x87 slots", move |a| {
            let mut again = a.create_label();
            a.fldcw(word_ptr(esi))?;
            a.set_label(&mut again)?;
            a.f2xm1()?;
            a.fld(st1)?;
            if shape == 1 {
                a.fchs()?;
            } else {
                a.fsqrt()?;
            }
            a.fstp(st2)?;
            match shape {
                2 => a.fadd(dword_ptr(edi))?,
                3 => a.fst(dword_ptr(edi))?,
                4 => a.inc(ebp)?,
                5 => a.fcos()?,
                8 => a.fldcw(word_ptr(esi))?,
                _ => (),
            }
            if shape == 7 {
                a.sub(ecx, 2)?;
            } else {
                a.dec(ecx)?;
            }
            a.jnz(again)?;
            a.sete(al)?;
            a.cmp(ebx, 1)?;
            a.ret()
        });
        let mut f = fun(&name, body, vec![]);
        if shape == 6 {
            f.spin = Some((false, 0));
        }
        if shape == 1 {
            // Resume at the loop, with the caller's TOP and control.
            f.enter = 1;
        }
        check_ir(
            "tc_balanced_x87_fixed_point",
            vec![f],
            48,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.ecx = [1, 3, 10, 63][k % 4] * if shape == 7 { 2 } else { 1 };
                    let fp = &mut ctx.cpu.fpu;
                    fp.st_top = [6, 7, 2][k / 16];
                    fp.control = if k % 16 >= 12 { 0x0e7f } else { 0x027f };
                    ctx.memory.write::<u16>(DATA, fp.control);
                    fp.st.fill(0.0);
                    let top = (fp.st_top as usize).min(6);
                    // The first value can repeat long before the second.
                    // FCHS alternates +0/-0 and must never skip an odd step.
                    fp.st[top] = if k % 16 < 8 { 0.0 } else { -0.5 };
                    fp.st[top + 1] =
                        [65536.0, -0.0, f64::from_bits(0xfff8_1234_5678_9abc), 1.0][k / 4 % 4];
                    ctx.memory.write::<f32>(ctx.cpu.regs.edi, 0.125);
                },
                ..Hooks::none()
            },
            shape == 9, // exact mode always runs the original operations
            |ll| {
                assert_eq!(ll.contains("left = select i1"), shape < 2, "shape {shape}");
                if shape < 2 {
                    for k in 0..2 {
                        assert!(ll.contains(&format!("carry{k}same = icmp eq i64")));
                        assert!(ll.contains(&format!("carry{k}finite = icmp ult i64")));
                    }
                }
            },
        );
    }
}

#[test]
fn tc_balanced_x87_numeric_helpers() {
    let (name, body) = case("numeric helpers with loop-carried slots", |a| {
        let mut again = a.create_label();
        // Keep this on the local loop path, including after a DIV resume.
        a.xor(edx, edx)?;
        a.div(ebx)?;
        a.set_label(&mut again)?;
        a.fscale()?;
        a.fabs()?;
        a.fld1()?;
        a.fxch(st0, st1)?;
        a.fyl2xp1()?;
        a.fld(st0)?;
        a.frndint()?;
        a.fsub_2(st1, st0)?;
        a.fxch(st0, st1)?;
        a.f2xm1()?;
        a.fld1()?;
        a.faddp(st1, st0)?;
        a.fscale()?;
        a.fstp(st1)?;
        a.fsqrt()?;
        a.fld1()?;
        a.fxch(st0, st1)?;
        a.fyl2x()?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    check_ir(
        "tc_balanced_x87_numeric_helpers",
        vec![fun(&name, body, vec![])],
        48,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = [1, 4][k % 2];
                ctx.cpu.regs.ebx = 3;
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 2 % 3];
                // Scale alone needs the second incoming slot. TOP 7
                // underflows, TOP 1 cannot accommodate both pushes.
                ctx.cpu.fpu.st_top = [6, 7, 1, 2][k / 6 % 4];
                for i in 0..8 {
                    ctx.cpu.fpu.st[i] = if i % 2 == 0 {
                        if k < 24 { -0.625 } else { -0.0 }
                    } else {
                        1.0
                    };
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("live1 = phi double"));
            assert!(ll.contains("left = select i1"));
            for helper in ["fscale", "fyl2x", "f2xm1", "fyl2xp1"] {
                assert!(
                    ll.lines().any(|l| l.contains("fast")
                        && l.contains(&format!("call double @tcir_{helper}(")))
                );
            }
        },
    );
}

#[test]
fn tc_x87_window_trig() {
    let (name, body) = case("one stack proof across scalar trigonometric helpers", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsin()?;
        a.fld(qword_ptr(esi))?;
        a.fcos()?;
        a.fpatan()?;
        a.fptan()?;
        a.fstp(st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let values = [
        0.0,
        -0.0,
        0.125,
        -2.5,
        3.25,
        std::f64::consts::FRAC_PI_2,
        f64::from_bits(1),
        f64::MAX,
        f64::INFINITY,
        f64::from_bits(0xfff0_0000_0000_0123),
    ];
    check_ir(
        "tc_x87_window_trig",
        vec![fun(&name, body, vec![])],
        values.len() * 6,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                ctx.cpu.fpu.st_top = [8, 1][k / 3 % 2];
                ctx.memory.write::<f64>(DATA, values[k / 6]);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert_eq!(windows(ll), 1);
            for f in ["atan2", "llvm.sin.f64", "llvm.cos.f64", "tan"] {
                assert!(
                    ll.lines().any(|line| line.contains("fast")
                        && line.contains(&format!("call double @{f}(")))
                );
            }
        },
    );
}

#[test]
fn tc_balanced_x87_trig() {
    let (name, body) = case("trigonometry across a loop backedge", |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        // Only FPATAN requires both incoming slots. Check the argument
        // order using inputs in different quadrants.
        a.fpatan()?;
        a.fld(st0)?;
        a.fcos()?;
        a.fptan()?;
        a.fstp(st0)?;
        a.fxch(st0, st1)?;
        a.fsin()?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    check_ir(
        "tc_balanced_x87_trig",
        vec![fun(&name, body, vec![])],
        48,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = [1, 5][k % 2];
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 2 % 3];
                ctx.cpu.fpu.st_top = [6, 7, 0, 1][k / 6 % 4];
                for pair in ctx.cpu.fpu.st.chunks_exact_mut(2) {
                    pair.copy_from_slice(if k < 24 { &[-0.75, 0.5] } else { &[0.25, -1.5] });
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            assert!(ll.contains("live1 = phi double"));
            for f in ["atan2", "llvm.sin.f64", "llvm.cos.f64", "tan"] {
                assert!(
                    ll.lines().any(|line| line.contains("fast")
                        && line.contains(&format!("call double @{f}(")))
                );
            }
        },
    );
}

#[test]
fn tc_x87_deferred_fld() {
    let (name, body) = case("quiet an FLD at a store or stack flush", |a| {
        // LLVM can simplify the identity multiply back to the raw input.
        a.fld(qword_ptr(esi))?;
        a.fld1()?;
        a.fmulp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        // The last result is visible only through x87 state.
        a.fld(qword_ptr(esi + 8))?;
        a.fmul_2(st0, st0)?;
        a.ret()
    });
    let inputs = [
        0x7ff0_0000_0000_0123u64,
        0xfff0_1111_2222_3333,
        0x7ff8_5555_6666_7777,
        0x8000_0000_0000_0000,
        f64::INFINITY.to_bits(),
        1,
        2.25f64.to_bits(),
    ];
    check_ir(
        "tc_x87_deferred_fld",
        vec![fun(&name, body, vec![])],
        inputs.len() * 4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [8, 1][k % 2];
                ctx.cpu.fpu.control = [0x027f, 0x007f][k / 2 % 2];
                let p = ctx.cpu.regs.esi;
                ctx.memory.write::<u64>(p, inputs[k / 4]);
                ctx.memory.write::<u64>(p + 8, inputs[k / 4]);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            let (_, after) = hot.split_once("fast:\n").unwrap();
            let (before, after) = after.split_once("fmul double").unwrap();
            assert!(!before.contains("@llvm.canonicalize.f64"));
            assert_eq!(
                after.matches("call double @llvm.canonicalize.f64").count(),
                2
            );
        },
    );
}

#[test]
fn tc_x87_deferred_accumulator() {
    let (name, body) = case("carry quieting across a stack reduction", |a| {
        a.fld1()?;
        for off in [0, 8, 16, 24] {
            a.fld(qword_ptr(esi + off))?;
            a.faddp(st1, st0)?;
        }
        a.fst(qword_ptr(edi))?;
        a.ret()
    });
    let inputs = [
        0x7ff0_0000_0000_0123u64,
        0xfff0_1111_2222_3333,
        0x7ff8_5555_6666_7777,
        (-0.0f64).to_bits(),
        f64::INFINITY.to_bits(),
        1,
        0.25f64.to_bits(),
    ];
    check_ir(
        "tc_x87_deferred_accumulator",
        vec![fun(&name, body, vec![])],
        inputs.len() * 16,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [8, 1][k % 2];
                ctx.cpu.fpu.control = [0x027f, 0x007f][k / 2 % 2];
                for i in 0..4 {
                    let bits = if i == k / 4 % 4 {
                        inputs[k / 16]
                    } else {
                        1.5f64.to_bits()
                    };
                    ctx.memory.write::<u64>(DATA + i as u32 * 8, bits);
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            let (chain, rest) = hot.rsplit_once("fadd double").unwrap();
            assert_eq!(chain.matches("fadd double").count(), 3);
            assert!(!chain.contains("call double @llvm.canonicalize.f64"));
            assert!(rest.contains("call double @llvm.canonicalize.f64"));
        },
    );
}

#[test]
fn tc_x87_deferred_second_register() {
    let (name, body) = case("second FLD feeding a multiply and pop", |a| {
        a.fld(qword_ptr(esi))?;
        a.fld(qword_ptr(esi + 8))?;
        a.fmulp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let values = [
        0x7ff0_0000_0000_0123u64,
        0xfff0_1111_2222_3333,
        0x7ff8_5555_6666_7777,
        (-0.0f64).to_bits(),
        1,
        2.5f64.to_bits(),
    ];
    check_ir(
        "tc_x87_deferred_second_register",
        vec![fun(&name, body, vec![])],
        values.len() * 8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = [8, 1][k % 2];
                ctx.cpu.fpu.control = [0x027f, 0x007f][k / 2 % 2];
                let off = (k / 4 % 2) as u32 * 8;
                ctx.memory.write::<u64>(DATA + off, values[k / 8]);
                ctx.memory.write::<f64>(DATA + 8 - off, 1.0);
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            let (_, after) = hot.split_once("fast:\n").unwrap();
            let (before, after) = after.split_once("fmul double").unwrap();
            assert!(!before.contains("@llvm.canonicalize.f64"));
            // Both the memory result and the popped physical slot survive.
            assert_eq!(
                after.matches("call double @llvm.canonicalize.f64").count(),
                2
            );
        },
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_carried_store() {
    let (name, body) = case("store and carry the same x87 sum", |a| {
        let mut again = a.create_label();
        a.fld(qword_ptr(DATA))?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(DATA + 8))?;
        a.fadd_2(st0, st1)?;
        a.fst(qword_ptr(DATA + 16))?;
        a.fstp(st1)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(qword_ptr(DATA + 24))?;
        a.ret()
    });
    let snan = f64::from_bits(0x7ff0_0000_0000_0012);
    let inputs = [
        (0.5, 0.25),
        (-0.0, -0.0),
        (snan, 0.25),
        (0.5, snan),
        (f64::INFINITY, f64::NEG_INFINITY),
    ];
    crate::tests_tcexec_fns::check_target(
        "tc_x87_carried_store",
        vec![fun(&name, body, vec![])],
        inputs.len() * 6,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = [1, 4][k % 2];
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k / 2 % 3];
                let (a, b) = inputs[k / 6];
                ctx.memory.write::<f64>(DATA, a);
                ctx.memory.write::<f64>(DATA + 8, b);
            },
            ..Hooks::none()
        },
        false,
        true,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains(r#"call double asm "addsd "#));
        },
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_global_updates() {
    for offset in [0, 8] {
        let (name, body) = case("repeated absolute updates", move |a| {
            a.fld(qword_ptr(DATA + 16))?;
            for _ in 0..4 {
                a.fchs()?;
                a.fld(qword_ptr(DATA + offset))?;
                a.fadd_2(st0, st1)?;
                a.fstp(qword_ptr(DATA))?;
            }
            a.fstp(qword_ptr(DATA + 24))?;
            a.ret()
        });
        let inputs = [
            -0.0,
            1.25,
            f64::from_bits(1),
            f64::from_bits(0x7ff0_0000_0000_0012),
            f64::INFINITY,
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_global_updates",
            vec![fun(&name, body, vec![])],
            inputs.len() * 6,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    for i in 0..3 {
                        ctx.memory.write::<f64>(DATA + 8 * i, 0.25 + f64::from(i));
                    }
                    let addr = if k / 3 % 2 == 0 { offset } else { 16 };
                    ctx.memory.write::<f64>(DATA + addr, inputs[k / 6]);
                },
                ..Hooks::none()
            },
            false,
            true,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains(r#"call double asm "addsd "#), offset == 0);
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_stack_updates() {
    // Only an update that reuses the same stack slot carries the sum
    // from one arithmetic expression to the next.
    for offset in [0, 8] {
        let (name, body) = case("repeated stack updates", move |a| {
            a.sub(esp, 16)?;
            a.fld(qword_ptr(esi))?;
            a.fst(qword_ptr(esp))?;
            a.fstp(qword_ptr(esp + 8))?;
            for i in 1..=3 {
                a.fld(qword_ptr(esi + 8 * i))?;
                if i == 1 {
                    a.fld(qword_ptr(esi + 32))?;
                    a.fdivp(st1, st0)?;
                } else {
                    a.fmul(qword_ptr(esi + 32))?;
                }
                a.fadd(qword_ptr(esp + offset))?;
                a.fstp(qword_ptr(esp))?;
            }
            a.add(esp, 16)?;
            a.ret()
        });
        let inputs = [
            -0.0,
            1.25,
            f64::from_bits(1),
            f64::from_bits(0x7ff0_0000_0000_0012),
            f64::INFINITY,
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_stack_updates",
            vec![fun(&name, body, vec![])],
            inputs.len() * 6,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    for i in 0..5 {
                        ctx.memory.write::<f64>(DATA + 8 * i, 0.25 + f64::from(i));
                    }
                    ctx.memory
                        .write::<f64>(DATA + (k / 3 % 2) as u32 * 8, inputs[k / 6]);
                },
                ..Hooks::none()
            },
            false,
            true,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert_eq!(hot.contains(r#"call double asm "addsd "#), offset == 0);
            },
        );
    }
}

#[test]
fn tc_x87_window_extrema() {
    use crate::tests_tcexec_parallel::sites;
    let values = [
        0x7ff0_0000_0000_0123u64,
        0xfff8_1111_2222_3333,
        (-0.0f64).to_bits(),
        0,
        1,
        (-1.0f64).to_bits(),
        1.0f64.to_bits(),
        f64::NEG_INFINITY.to_bits(),
        f64::INFINITY.to_bits(),
    ];
    for variant in 0..6 {
        let (name, body) = case("ordered x87 reductions", move |a| {
            let mut again = a.create_label();
            let middle = a.create_label();
            if variant == 5 {
                a.mov(eax, 0x1357_2468)?;
            }
            a.fld(qword_ptr(esi + 0x100000))?;
            if variant == 4 {
                a.test(edx, edx)?;
                a.jz(middle)?;
            }
            a.set_label(&mut again)?;
            for i in 1..=5 {
                let mut skip = if variant == 4 && i == 2 {
                    middle
                } else {
                    a.create_label()
                };
                let addr = esi + 0x100000 + i * 8;
                a.fcom(qword_ptr(addr))?;
                a.fnstsw(ax)?;
                if variant == 1 {
                    a.test(ah, 0x45)?;
                    a.jnz(skip)?;
                } else {
                    // A different unordered rule in the middle breaks the chain.
                    a.test(ah, if variant == 2 && i == 3 { 1 } else { 5 })?;
                    a.jp(skip)?;
                }
                a.fstp(st0)?;
                let extra = if variant == 3 && i == 3 { 8 } else { 0 };
                a.fld(qword_ptr(addr + extra))?;
                a.set_label(&mut skip)?;
            }
            a.add(esi, 40)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        check_ir(
            "tc_x87_window_extrema",
            vec![fun(&name, body, vec![])],
            if variant < 2 {
                2 * values.len().pow(2)
            } else {
                18
            },
            &Hooks {
                prep: &|k, ctx| {
                    let pair = k / 2;
                    ctx.cpu.regs.eax = 0xdead_1000 + pair as u32;
                    ctx.cpu.regs.esi = DATA.wrapping_sub(0x100000);
                    ctx.cpu.regs.edi = if pair % 3 == 0 { DATA + 16 } else { DATA + 192 };
                    ctx.cpu.regs.ecx = if pair % 2 == 0 { 2 } else { 1 };
                    ctx.cpu.regs.edx = (pair % 2) as u32;
                    ctx.cpu.fpu.st_top = if pair == 1 { 6 } else { 8 };
                    ctx.cpu.fpu.control = if pair == 2 { 0x0e7f } else { 0x027f };
                    let x = values[pair / values.len()];
                    let y = values[pair % values.len()];
                    let nan = values[0];
                    for (i, v) in [x, nan, y, x, nan, y, nan, nan, y, x, nan]
                        .into_iter()
                        .enumerate()
                    {
                        ctx.memory.write::<u64>(DATA + i as u32 * 8, v);
                    }
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let (hot, rest) = ll.split_once("define internal").unwrap();
                let folded = variant < 2 || variant == 5;
                assert_eq!(hot.contains("%ext_initial"), folded);
                assert_eq!(hot.contains("and i32 %e0, -65536"), variant < 2);
                assert_eq!(
                    sites(ll).iter().filter(|s| s.kind == "extrema").count(),
                    usize::from(folded)
                );
                if variant < 2 {
                    assert!(hot.contains(if variant == 0 {
                        "fcmp olt double 0xFFF0"
                    } else {
                        "fcmp ogt double 0x7FF0"
                    }));
                    let cold = rest.split("define internal").next().unwrap();
                    assert!(cold.matches("load volatile double").count() >= 11);
                }
            },
        );
    }
}

#[test]
fn tc_x87_independent_sums() {
    for (step, exact) in [(0, false), (8, false), (0, true)] {
        let (name, body) = case("several sums carried through memory", move |a| {
            let mut again = a.create_label();
            a.fld1()?;
            a.mov(ecx, 4)?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(esi))?;
            a.fsub_2(st0, st1)?;
            for i in 0..3 {
                a.fld(st0)?;
                if i == 0 {
                    a.fabs()?;
                } else {
                    a.fmul_2(st0, st1)?;
                }
                a.fadd(qword_ptr(edi + 8 * i))?;
                a.fstp(qword_ptr(edi + 8 * i))?;
            }
            a.fstp(st0)?;
            a.add(esi, 8)?;
            if step != 0 {
                a.add(edi, step)?;
            }
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(st0)?;
            a.ret()
        });
        let snan = f64::from_bits(0x7ff0_0000_0000_0012);
        let qnan = f64::from_bits(0x7ff8_0000_0000_0700);
        let pairs = [
            (0.25, -1.75),
            (1.0, -0.0),
            (1.0, f64::from_bits(1)),
            (snan, 2.0),
            (0.0, snan),
            (qnan, 4.0),
            // Arithmetic can propagate either quiet payload when both
            // operands are NaN. Use the same payload for bitwise checks.
            (f64::from_bits(snan.to_bits() | (1 << 51)), snan),
            (f64::INFINITY, -2.0),
            (-1.0, f64::INFINITY),
            (1.0, qnan),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_independent_sums",
            vec![fun(&name, body, vec![])],
            pairs.len() * 6,
            &Hooks {
                prep: &|k, ctx| {
                    let (x, y) = pairs[k / 6];
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = [0x027f, 0x007f, 0x0e7f][k % 3];
                    if k / 3 % 2 != 0 {
                        ctx.cpu.regs.edi = DATA + 8;
                    }
                    for i in 0..4 {
                        ctx.memory.write::<f64>(DATA + 8 * i, x);
                    }
                    for i in 0..6 {
                        ctx.memory.write::<f64>(ctx.cpu.regs.edi + 8 * i, y);
                    }
                },
                ..Hooks::none()
            },
            exact,
            true,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                let native = step == 0 && !exact;
                assert_eq!(hot.contains(r#"call double asm "addsd "#), native);
                assert_eq!(hot.contains(r#"call double asm "subsd "#), native);
            },
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_x87_native_memory_products() {
    for (native, shift, flags) in [
        (false, 0, false),
        (true, 0, false),
        (true, 8, false),
        (true, 0, true),
    ] {
        let (name, body) = case("add products to a row", move |a| {
            let mut again = a.create_label();
            a.fldcw(word_ptr(DATA + 432))?;
            a.set_label(&mut again)?;
            for i in 0..4 {
                a.fld(qword_ptr(esi + i * 16))?;
                a.fmul(qword_ptr(edx))?;
                a.fadd(qword_ptr(edi + i * 8))?;
                a.fstp(qword_ptr(edi + i * 8 + shift))?;
            }
            a.add(esi, 64)?;
            a.add(edi, 32)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            if !flags {
                a.xor(eax, eax)?;
            }
            a.ret()
        });
        let values = [
            0.25,
            -0.0,
            f64::INFINITY,
            f64::from_bits(1),
            f64::from_bits(0x7ff0_0000_0000_0042),
        ];
        crate::tests_tcexec_fns::check_target(
            "tc_x87_native_memory_products",
            vec![fun(&name, body, vec![])],
            values.len() * 12,
            &Hooks {
                prep: &|k, ctx| {
                    let variant = k / values.len();
                    let base = DATA + (k % 2) as u32;
                    ctx.cpu.regs.esi = base;
                    // A store can change either factor of the next product.
                    ctx.cpu.regs.edi = base + [256, 16, 17][variant % 3];
                    ctx.cpu.regs.edx = base + [200, 16, 17][variant % 3];
                    ctx.cpu.regs.ecx = 3;
                    ctx.cpu.fpu.st_top = [8, 3, 8, 8][variant / 3];
                    let cw = [0x027f, 0x027f, 0x007f, 0x0e7f][variant / 3];
                    ctx.memory.write::<u16>(DATA + 432, cw);
                    for i in 0..46 {
                        ctx.memory.write::<f64>(base + i * 8, 1.0 + i as f64);
                    }
                    ctx.memory.write::<f64>(base, values[k % values.len()]);
                },
                ..Hooks::none()
            },
            false,
            native,
            |ll| {
                let hot = ll.split("define internal").next().unwrap();
                assert!(hot.contains("x87loop"));
                assert_eq!(
                    hot.matches("asm \"addsd ").count(),
                    if native && shift == 0 { 4 } else { 0 }
                );
                assert_eq!(
                    hot.matches("ptr elementtype(double) align 1").count(),
                    if native && shift == 0 && !flags { 4 } else { 0 }
                );
            },
        );
    }
}
