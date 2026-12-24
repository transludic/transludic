//! Hand values for codex's x87 paths of batch 10 (codexrev17: every test that came with them
//! compares the compiled code with our interpreter only). The expected values are the exact
//! results, by rational arithmetic, rounded to 53 bits in the direction RC gives, as the Intel SDM
//! vol. 1 4.8.4 and IEEE 754 say, never the interpreter's.

use iced_x86::code_asm::*;

use crate::tests_exec::{case, pc_scope};
use crate::tests_tcexec_fns::{DATA, Hooks, Out, check_ir, check_target, fun};
use crate::tests_tcexec_x87directed::{check, window_end};

/// The double at `at` in the compared window (`Out::mem` starts at DATA).
fn double(c: &Out, at: usize) -> u64 {
    u64::from_le_bytes(c.mem[at..at + 8].try_into().unwrap())
}

/// Quotients of two registers, in both operand orders (codex 5cd9f6392: towards zero, the sign of
/// the dividend says which way the remainder corrects). 1/10 = 0.000110011...b and 1/3 never end;
/// 3/2 is exact; the largest double over a half is past the doubles when it is stored.
#[test]
fn chopped_quotients_of_registers() {
    // Dividend and divisor, then the quotient rounded up and towards zero.
    let rows = [
        ([1f64, 10.], [0x3fb9_9999_9999_999a, 0x3fb9_9999_9999_9999]),
        ([1., -10.], [0xbfb9_9999_9999_9999; 2]),
        ([-1., 10.], [0xbfb9_9999_9999_9999; 2]),
        ([-1., -10.], [0x3fb9_9999_9999_999a, 0x3fb9_9999_9999_9999]),
        ([1., 3.], [0x3fd5_5555_5555_5556, 0x3fd5_5555_5555_5555]),
        ([-1., 3.], [0xbfd5_5555_5555_5555; 2]),
        ([3., 2.], [0x3ff8_0000_0000_0000; 2]),
        (
            [f64::MAX, 0.5],
            [0x7ff0_0000_0000_0000, 0x7fef_ffff_ffff_ffff],
        ),
    ];
    let cases = [false, true].map(|reverse| {
        let name = if reverse { "fdivrp" } else { "fdivp" };
        let (_, body) = case("", move |a| {
            a.fldcw(word_ptr(DATA + 0x1f0))?;
            // fdivp: ST(1) / ST(0); fdivrp: ST(0) / ST(1).
            let (first, second) = if reverse { (8, 0) } else { (0, 8) };
            a.fld(qword_ptr(esi + first))?;
            a.fld(qword_ptr(esi + second))?;
            // The window starts after this store: the loads of doubles would keep it from a copy.
            a.mov(dword_ptr(edi + 24), 0)?;
            if reverse {
                a.fdivrp(st1, st0)?;
            } else {
                a.fdivp(st1, st0)?;
            }
            window_end(a)?;
            a.ret()
        });
        fun(name, body, vec![])
    });
    check(
        "chopped_quotients_of_registers",
        cases.into(),
        [0x0a7f, 0x0e7f],
        &rows,
        |mem, v| mem.write::<[u64; 2]>(DATA, v.map(f64::to_bits)),
    );
}

/// Two products with one factor (codex 214dbba60: both in one pair of doubles when RC is towards
/// zero at 53 bits). (1 + 2^-30)^2 is 1 + 2^-29 + 2^-60 and 1.5 * (1 + 2^-52) is
/// 1.5 + 2^-52 + 2^-53: neither fits, and the second is a tie. Two singles always multiply
/// exactly at 53 bits, so the factors are doubles on the stack.
#[test]
fn chopped_pair_of_products() {
    let _pc = pc_scope(false);
    // RC towards zero, up, to nearest; PC = 53 bits.
    const MODES: [u16; 3] = [0x0e7f, 0x0a7f, 0x027f];
    const SIGN: u64 = 1 << 63;
    const E30: u64 = 0x3ff0_0000_0040_0000; // 1 + 2^-30
    const E52: u64 = 0x3ff0_0000_0000_0001; // 1 + 2^-52
    let bits = f64::to_bits;
    // The scale, x and y; then scale * x and scale * y in each mode.
    let rows = [
        (
            [E30, E30, E30 | SIGN],
            [
                [
                    0x3ff0_0000_0080_0000u64,
                    0x3ff0_0000_0080_0001,
                    0x3ff0_0000_0080_0000,
                ],
                [0xbff0_0000_0080_0000; 3],
            ],
        ),
        (
            [bits(1.5), E52, E52 | SIGN],
            [
                [
                    0x3ff8_0000_0000_0001,
                    0x3ff8_0000_0000_0002,
                    0x3ff8_0000_0000_0002,
                ],
                [
                    0xbff8_0000_0000_0001,
                    0xbff8_0000_0000_0001,
                    0xbff8_0000_0000_0002,
                ],
            ],
        ),
        (
            [bits(1.5), bits(3.), bits(-0.25)],
            [[0x4012_0000_0000_0000; 3], [0xbfd8_0000_0000_0000; 3]],
        ),
    ];
    // tests_tcexec_x87win.rs tc_x87_directed_scale_pair's products, stored as doubles once the
    // window has ended.
    let (name, body) = case("two products of one scale", |a| {
        a.fldcw(word_ptr(DATA + 0x1f0))?;
        a.fld(st0)?;
        a.fmul_2(st0, st4)?;
        a.fxch(st0, st1)?;
        a.fmul_2(st0, st3)?;
        // A stored double would keep the window from having a copy for the directed modes.
        window_end(a)?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    let pick = |k: usize| (rows[k / 4 / MODES.len()], k / 4 % MODES.len());
    let paired = cfg!(target_arch = "x86_64");
    check_target(
        "chopped_pair_of_products",
        vec![fun(&name, body, vec![])],
        4 * MODES.len() * rows.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (([scale, x, y], _), mode) = pick(k);
                let top = [1, 4][k / 2 % 2];
                let f = &mut ctx.cpu.fpu;
                f.st_top = top;
                ctx.memory.write::<u16>(DATA + 0x1f0, MODES[mode]);
                for (i, v) in [scale, scale, x, y].into_iter().enumerate() {
                    f.st[top + i] = f64::from_bits(v);
                }
            },
            oracle: &|_, k, c: &Out, _| {
                let ((_, [by_x, by_y]), mode) = pick(k);
                // ST(0) is scale * x at the end of the window.
                let got = [double(c, 0x100), double(c, 0x108)];
                let want = [by_x[mode], by_y[mode]];
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "row {}, control word {:#06x}: {got:x?}, exactly rounded {want:x?}",
                    k / 4 / MODES.len(),
                    MODES[mode]
                )]
            },
        },
        paired,
        |_| {},
    );
}

/// By default PC = 24 is ignored (deusex-web issue 2463), so 0x0c7f rounds towards zero at 53
/// bits and takes the one test of the control word that codex 6462d6825 put before the others;
/// 0x087f rounds up at 53 bits and takes the other way. codex's own test of this shape now runs
/// with PC = 24 honoured only. 1/3 * 7 - 1/8 stored as a single is 0x400d5555 towards zero
/// (0x400d5554 with every step cut to 24 bits) and 0x400d5556 upwards.
#[test]
fn precision_24_ignored_in_a_chopped_window() {
    let _pc = pc_scope(false);
    const MODES: [u16; 2] = [0x0c7f, 0x087f];
    // ST(0) and ST(1); the single stored: towards zero, up.
    let rows = [
        ((3., 7.), [0x400d_5555u32, 0x400d_5556]),
        ((2., 1.), [0x3ec0_0000; 2]),
        ((5., 3.), [0x3ef3_3333, 0x3ef3_3334]),
    ];
    // tests_tcexec_x87win.rs tc_x87_window_chop_live's body: (1 / ST(0)) * ST(1) - 0.125.
    let (name, body) = case("values left on the stack across fldcw", |a| {
        a.fldcw(word_ptr(DATA + 0x1f0))?;
        a.fdivr(dword_ptr(esi))?;
        a.fmulp(st1, st0)?;
        a.fadd(dword_ptr(esi + 4))?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    let pick = |k: usize| (rows[k / 8], k / 4 % 2, 6 + k / 2 % 2);
    check_ir(
        "precision_24_ignored_in_a_chopped_window",
        vec![fun(&name, body, vec![])],
        8 * rows.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (((a, b), _), mode, top) = pick(k);
                let f = &mut ctx.cpu.fpu;
                // At top 7 the window has one operand too few and the runtime does it all: that
                // run is only compared with the interpreter.
                f.st_top = top;
                ctx.memory.write::<u16>(DATA + 0x1f0, MODES[mode]);
                (f.st[6], f.st[7]) = (a, b);
                ctx.memory.write::<f32>(DATA, 1.);
                ctx.memory.write::<f32>(DATA + 4, -0.125);
            },
            oracle: &|_, k, c: &Out, _| {
                let ((_, want), mode, top) = pick(k);
                let got = u32::from_le_bytes(c.mem[0x100..0x104].try_into().unwrap());
                if top == 7 || got == want[mode] {
                    return Vec::new();
                }
                vec![format!(
                    "row {}, control word {:#06x}: {got:#010x}, exactly rounded {:#010x}",
                    k / 8,
                    MODES[mode],
                    want[mode]
                )]
            },
        },
        |_| {},
    );
}

/// codex 077d7cafb's products of one difference, rounding down at 53 bits as well: the control
/// word its own test leaves out, and the one that must stay out of the grouped products (a
/// difference of 0 is -0 only then, and 1 - 2^-59 is below 1 as towards zero, but the products of
/// a negative factor go the other way). A signalling NaN in a single comes out quiet with its
/// payload (SDM vol. 1 4.8.3.5 and table 4-7): 0x7f800001 is 0x7ff8000020000000 as a double.
#[test]
fn dependent_products_rounded_down() {
    let _pc = pc_scope(false);
    // RC down, up, towards zero, to nearest; PC = 53 bits.
    const MODES: [u16; 4] = [0x067f, 0x0a7f, 0x0e7f, 0x027f];
    const NAN: u64 = 0x7ff8_0000_2000_0000;
    // The singles a, b, c, d; then in each mode ST(0) and ST(1) at the end, with EBX even and odd.
    #[rustfmt::skip]
    let rows: [([u32; 4], [[[u64; 2]; 2]; 4]); 6] = [
        // 1 - 1 = 0, by 0.5 and by 2.
        ([0x3f800000, 0x3f800000, 0x3f000000, 0x40000000], [
            [[0x4000_0000_0000_0000, 0x8000_0000_0000_0000], [0x4000_0000_0000_0000, 0x8000_0000_0000_0000]],
            [[0x4000_0000_0000_0000, 0x0000_0000_0000_0000], [0x4000_0000_0000_0000, 0x0000_0000_0000_0000]],
            [[0x4000_0000_0000_0000, 0x0000_0000_0000_0000], [0x4000_0000_0000_0000, 0x0000_0000_0000_0000]],
            [[0x4000_0000_0000_0000, 0x0000_0000_0000_0000], [0x4000_0000_0000_0000, 0x0000_0000_0000_0000]],
        ]),
        // 1 - 2^-59, by 0.75 and by -1.5.
        ([0x3f800000, 0x22000000, 0x3f400000, 0xbfc00000], [
            [[0xc003_e000_0000_0001, 0xbfe8_0000_0000_0001], [0xc006_8000_0000_0001, 0xbfe8_0000_0000_0001]],
            [[0xc003_e000_0000_0000, 0xbfe8_0000_0000_0000], [0xc006_8000_0000_0000, 0xbfe8_0000_0000_0000]],
            [[0xc003_dfff_ffff_ffff, 0xbfe7_ffff_ffff_ffff], [0xc006_7fff_ffff_ffff, 0xbfe7_ffff_ffff_ffff]],
            [[0xc003_e000_0000_0000, 0xbfe8_0000_0000_0000], [0xc006_8000_0000_0000, 0xbfe8_0000_0000_0000]],
        ]),
        // 1 + 2^-59, by -0.75 and by 1.5.
        ([0x3f800000, 0xa2000000, 0xbf400000, 0x3fc00000], [
            [[0x3ff5_c000_0000_0000, 0x3fe8_0000_0000_0000], [0x3ffb_0000_0000_0000, 0x3fe8_0000_0000_0000]],
            [[0x3ff5_c000_0000_0000, 0x3fe8_0000_0000_0003], [0x3ffb_0000_0000_0001, 0x3fe8_0000_0000_0003]],
            [[0x3ff5_c000_0000_0000, 0x3fe8_0000_0000_0000], [0x3ffb_0000_0000_0000, 0x3fe8_0000_0000_0000]],
            [[0x3ff5_c000_0000_0000, 0x3fe8_0000_0000_0000], [0x3ffb_0000_0000_0000, 0x3fe8_0000_0000_0000]],
        ]),
        // 1.5 - 0.25, by -0.25 and by 2.5: exact throughout.
        ([0x3fc00000, 0x3e800000, 0xbe800000, 0x40200000], [
            [[0x3fff_9000_0000_0000, 0x4006_8000_0000_0000], [0x4012_7000_0000_0000, 0x4006_8000_0000_0000]]; 4
        ]),
        // 1 - 2^-31, by 1 + 2^-23 and by -1.5.
        ([0x3f800000, 0x30000000, 0x3f800001, 0xbfc00000], [
            [[0xc003_ffff_f7ef_ffb1, 0xbfdf_ffff_7fc0_0004], [0xc003_ffff_e7ef_ffe1, 0xbfdf_ffff_7fc0_0004]],
            [[0xc003_ffff_f7ef_ffaf, 0xbfdf_ffff_7fc0_0000], [0xc003_ffff_e7ef_ffdf, 0xbfdf_ffff_7fc0_0000]],
            [[0xc003_ffff_f7ef_ffb0, 0xbfdf_ffff_7fc0_0004], [0xc003_ffff_e7ef_ffe0, 0xbfdf_ffff_7fc0_0004]],
            [[0xc003_ffff_f7ef_ffb0, 0xbfdf_ffff_7fc0_0000], [0xc003_ffff_e7ef_ffe0, 0xbfdf_ffff_7fc0_0000]],
        ]),
        // 2.5 - 1, by a signalling NaN and by 1: every sum and product after it is that NaN.
        ([0x40200000, 0x3f800000, 0x7f800001, 0x3f800000], [[[NAN; 2]; 2]; 4]),
    ];
    // tests_tcexec_x87pcfixed.rs tc_x87_pc_fixed_dependent_products' first body.
    let (name, body) = case("fixed entry with dependent x87 products", |a| {
        a.fldcw(word_ptr(DATA + 0x1f0))?;
        let mut join = a.create_label();
        a.fld(dword_ptr(esi))?;
        a.fsub(dword_ptr(esi + 4))?;
        a.fld(dword_ptr(esi + 4))?;
        a.fsubr(dword_ptr(esi))?;
        a.fld(st1)?;
        a.fmul(dword_ptr(esi + 8))?;
        a.fld(dword_ptr(esi + 12))?;
        a.fmul_2(st0, st2)?;
        a.fxch(st0, st2)?;
        a.fmul(dword_ptr(esi + 8))?;
        a.fxch(st0, st3)?;
        a.fmul(dword_ptr(esi + 12))?;
        a.faddp(st1, st0)?;
        a.fxch(st0, st2)?;
        a.faddp(st1, st0)?;
        a.fmul(dword_ptr(esi + 8))?;
        a.fadd_2(st0, st1)?;
        a.fcom(dword_ptr(esi + 4))?;
        a.fnstsw(ax)?;
        a.test(ebx, 1)?;
        a.jnz(join)?;
        a.fmul(dword_ptr(esi + 8))?;
        a.set_label(&mut join)?;
        a.fadd(dword_ptr(esi + 12))?;
        a.ret()
    });
    let pick = |k: usize| (rows[k / 4 / MODES.len()], k / 4 % MODES.len(), k / 2 % 2);
    check_ir(
        "dependent_products_rounded_down",
        vec![fun(&name, body, vec![])],
        4 * MODES.len() * rows.len(),
        &Hooks {
            prep: &|k, ctx| {
                let ((operands, _), mode, odd) = pick(k);
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<u16>(DATA + 0x1f0, MODES[mode]);
                ctx.cpu.regs.ebx = odd as u32;
                ctx.memory.write::<[u32; 4]>(DATA, operands);
            },
            oracle: &|_, k, c: &Out, _| {
                let ((_, want), mode, odd) = pick(k);
                let (top, st, ..) = c.fpu;
                let (got, want) = ((top, [st[6], st[7]]), (6, want[mode][odd]));
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "row {}, control word {:#06x}, EBX {odd}: top and ST(0), ST(1) {got:x?}, \
                     exactly rounded {want:x?}",
                    k / 4 / MODES.len(),
                    MODES[mode]
                )]
            },
        },
        |_| {},
    );
}

/// Paired products near the bottom of the doubles (issue 2967, as issue 2937 for single
/// products): (1 + 2^-52) * (1 - 2^-52) * 2^-1000 is (1 - 2^-104) * 2^-1000, and its distance
/// from the nearest double, 2^-1104, is below the smallest subnormal, so an FMA residual is 0:
/// the pair leaves such products to the runtime. The same at 2^-960 (the residual, 2^-1064, is a
/// subnormal) goes there too. The pair takes the one whose nearest double is 2^-959, its bound,
/// and the one at 2^-958.
#[test]
fn chopped_pair_of_tiny_products() {
    let _pc = pc_scope(false);
    // RC towards zero, up, down, to nearest; PC = 53 bits.
    const MODES: [u16; 4] = [0x0e7f, 0x0a7f, 0x067f, 0x027f];
    const SIGN: u64 = 1 << 63;
    const SCALE: u64 = 0x3ff0_0000_0000_0001; // 1 + 2^-52
    // x = (1 - 2^-52) * 2^e (y is -x); then SCALE * x cut towards zero, and the nearest double,
    // which is the next one up.
    let rows = [
        (
            0x016f_ffff_ffff_fffeu64,
            0x016f_ffff_ffff_ffffu64,
            0x0170_0000_0000_0000u64,
        ),
        (
            0x03ef_ffff_ffff_fffe,
            0x03ef_ffff_ffff_ffff,
            0x03f0_0000_0000_0000,
        ),
        (
            0x03ff_ffff_ffff_fffe,
            0x03ff_ffff_ffff_ffff,
            0x0400_0000_0000_0000,
        ),
        (
            0x040f_ffff_ffff_fffe,
            0x040f_ffff_ffff_ffff,
            0x0410_0000_0000_0000,
        ),
    ];
    let (name, body) = case("two tiny products of one scale", |a| {
        a.fldcw(word_ptr(DATA + 0x1f0))?;
        a.fld(st0)?;
        a.fmul_2(st0, st4)?;
        a.fxch(st0, st1)?;
        a.fmul_2(st0, st3)?;
        // A stored double would keep the window from having a copy for the directed modes.
        window_end(a)?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    let pick = |k: usize| (rows[k / 4 / MODES.len()], k / 4 % MODES.len());
    let paired = cfg!(target_arch = "x86_64");
    check_target(
        "chopped_pair_of_tiny_products",
        vec![fun(&name, body, vec![])],
        4 * MODES.len() * rows.len(),
        &Hooks {
            prep: &|k, ctx| {
                let ((x, ..), mode) = pick(k);
                let top = [1, 4][k / 2 % 2];
                let f = &mut ctx.cpu.fpu;
                f.st_top = top;
                ctx.memory.write::<u16>(DATA + 0x1f0, MODES[mode]);
                for (i, v) in [SCALE, SCALE, x, x | SIGN].into_iter().enumerate() {
                    f.st[top + i] = f64::from_bits(v);
                }
            },
            oracle: &|_, k, c: &Out, _| {
                let ((_, cut, nearest), mode) = pick(k);
                // SCALE * x, then SCALE * y: a negative product is cut upwards, and the nearest
                // one is the one below.
                let want = [
                    [cut, cut | SIGN],
                    [nearest, cut | SIGN],
                    [cut, nearest | SIGN],
                    [nearest, nearest | SIGN],
                ][mode];
                let got = [double(c, 0x100), double(c, 0x108)];
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "row {}, control word {:#06x}: {got:x?}, exactly rounded {want:x?}",
                    k / 4 / MODES.len(),
                    MODES[mode]
                )]
            },
        },
        paired,
        |_| {},
    );
}

/// x87 values are doubles wherever they go: in the stack's slots, the phis of a loop and the
/// selects, with no move between an integer and a float register (`bitcast` of i64 and
/// double) after LLVM's passes.
#[test]
fn x87_values_stay_doubles() {
    let (name, body) = case("a sum of squares of singles, negated, over a loop", |a| {
        let mut top = a.create_label();
        a.fldz()?;
        a.mov(ecx, 8)?;
        a.set_label(&mut top)?;
        a.fld(dword_ptr(esi + ecx * 4 - 4))?;
        a.fmul_2(st0, st0)?;
        a.faddp(st1, st0)?;
        a.fchs()?;
        a.fld(qword_ptr(esi + 0x40))?;
        a.fcomi(st0, st1)?;
        a.fcmovb(st0, st1)?;
        a.fstp(st1)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    check_ir(
        "x87_values_stay_doubles",
        vec![fun(&name, body, vec![])],
        4,
        &Hooks::none(),
        |ll| {
            let Some(built) = crate::tests_tcexec_rep::optimized(ll, "x87_values_stay_doubles")
            else {
                return;
            };
            let moves: Vec<&str> = (built.lines())
                .filter(|l| l.contains("bitcast"))
                .filter(|l| l.contains(" to i64") || l.contains("i64 ") && l.contains(" to double"))
                .collect();
            assert!(moves.is_empty(), "{moves:?}\n{built}");
        },
    );
}
