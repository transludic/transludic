//! Products and sums rounded up and towards zero with a 53-bit significand (deusex-web issue 2444,
//! codexrev12). The expected values are the exact results (rational arithmetic) rounded as the
//! Intel SDM vol. 1 4.8.4 says, never the interpreter's: it takes the direction from the same
//! residual as the compiled code, so a mistake in both would go unseen.

use iced_x86::code_asm::*;

use crate::tests_exec::{Asm, case, pc_scope};
use crate::tests_tcexec_fns::{DATA, Fun, Hooks, Out, check_ir, fun};

/// PC = 53 bits; RC = up, towards zero. The windows have a copy for these.
const MODES: [u16; 2] = [0x0a7f, 0x0e7f];

/// What a row's run finds at ESI, and the double it leaves at EDI in each mode.
type Row<T, const N: usize> = (T, [u64; N]);

/// Runs each case on every row, in each of the control words `modes`, in both modes of the
/// scheduler's test (`check_ir` changes that with each run). `put` writes a row's operands at
/// DATA. `inspect` reads the module.
pub(crate) fn check<T: Copy, const N: usize>(
    name: &str,
    cases: Vec<Fun>,
    modes: [u16; N],
    rows: &[Row<T, N>],
    put: fn(&mut runtime::Memory, T),
    inspect: fn(&str),
) {
    let _pc = pc_scope(true);
    let pick = |k: usize| (rows[k / (2 * N)], k / 2 % N);
    check_ir(
        name,
        cases,
        2 * N * rows.len(),
        &Hooks {
            prep: &|k, ctx| {
                let ((operands, _), mode) = pick(k);
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = modes[mode];
                put(&mut ctx.memory, operands);
            },
            oracle: &|_, k, c: &Out, _| {
                let ((_, want), mode) = pick(k);
                let got = u64::from_le_bytes(c.mem[0x100..0x108].try_into().unwrap());
                let (cw, want) = (modes[mode], want[mode]);
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "row {}, control word {cw:#06x}: {got:#018x}, exactly rounded {want:#018x}",
                    k / (2 * N)
                )]
            },
        },
        false,
        // The windows' own copy for these modes. An operation outside it goes to the runtime.
        |ll| {
            assert!(ll.contains("%directed = or i1 %ceil, %chop"), "{ll}");
            inspect(ll);
        },
    );
}

/// The end of a window that has a copy for the directed modes: the result stays in ST(0) while it
/// is stored as a single and compared.
pub(crate) fn window_end(a: &mut CodeAssembler) -> Result<(), iced_x86::IcedError> {
    a.fst(dword_ptr(edi + 16))?;
    a.fcom(dword_ptr(edi + 16))?;
    a.fnstsw(ax)?;
    a.fstp(qword_ptr(edi))
}

/// (1.5 + d) * 1.9999999 for a d that leaves the product exact (29 bits by 24) or one bit too long
/// for a double. The windowed case makes the wide factor as the sum of two singles, exactly.
#[test]
pub(crate) fn directed_products() {
    // The factor as a double and as two singles.
    let rows = [
        (
            (0x3ff8_0000_0100_0000u64, [1.5f32, 2f32.powi(-28)]),
            [0x4007_ffff_e8ff_ffff, 0x4007_ffff_e8ff_ffff],
        ),
        (
            (0x3ff8_0000_0080_0000, [1.5, 2f32.powi(-29)]),
            [0x4007_ffff_e880_0000, 0x4007_ffff_e87f_ffff],
        ),
        (
            (0x3ff8_0000_0180_0000, [1.5, 3. * 2f32.powi(-29)]),
            [0x4007_ffff_e97f_ffff, 0x4007_ffff_e97f_fffe],
        ),
        (
            (0xbff8_0000_0080_0000, [-1.5, -2f32.powi(-29)]),
            [0xc007_ffff_e87f_ffff, 0xc007_ffff_e87f_ffff],
        ),
    ];
    for ((wide, [a, b]), _) in rows {
        assert_eq!((a as f64 + b as f64).to_bits(), wide);
    }
    let cases = [
        case("double by single", |a| {
            a.fld(qword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 8))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("windowed sum by single", |a| {
            a.fld(dword_ptr(esi + 12))?;
            a.fadd(dword_ptr(esi + 16))?;
            a.fmul(dword_ptr(esi + 8))?;
            window_end(a)?;
            a.ret()
        }),
    ];
    check(
        "directed_products",
        cases.map(|(n, body)| fun(&n, body, vec![])).into(),
        MODES,
        &rows,
        |mem, (wide, parts)| {
            mem.write::<u64>(DATA, wide);
            mem.write::<u32>(DATA + 8, 0x3fff_ffff);
            mem.write::<[f32; 2]>(DATA + 12, parts);
        },
        |_| (),
    );
}

/// Quotients that are exact, or whose bits repeat for ever: 1/3 = 0.0101...b and
/// 1/10 = 0.000110011...b, cut after 53 significant bits, and one more in the last place upwards.
#[test]
pub(crate) fn directed_quotients() {
    let rows = [
        ([1f32, 3.], [0x3fd5_5555_5555_5556, 0x3fd5_5555_5555_5555]),
        ([-1., 3.], [0xbfd5_5555_5555_5555, 0xbfd5_5555_5555_5555]),
        ([1., 10.], [0x3fb9_9999_9999_999a, 0x3fb9_9999_9999_9999]),
        ([1., -10.], [0xbfb9_9999_9999_9999, 0xbfb9_9999_9999_9999]),
        ([-1., -10.], [0x3fb9_9999_9999_999a, 0x3fb9_9999_9999_9999]),
        ([3., 2.], [0x3ff8_0000_0000_0000, 0x3ff8_0000_0000_0000]),
    ];
    let cases = [false, true].map(|windowed| -> Fun {
        let body: Asm = Box::new(move |a| {
            a.fld(dword_ptr(esi))?;
            a.fdiv(dword_ptr(esi + 4))?;
            if windowed {
                window_end(a)?;
            } else {
                a.fstp(qword_ptr(edi))?;
            }
            a.ret()
        });
        fun(&format!("fdiv, windowed {windowed}"), body, vec![])
    });
    check(
        "directed_quotients",
        cases.into(),
        MODES,
        &rows,
        |mem, v| mem.write::<[f32; 2]>(DATA, v),
        |ll| assert!(ll.contains("call double @tcir_residual_div("), "{ll}"),
    );
}

/// 1 and 2^-60 added and subtracted: the sum is 1 with a residual on either side.
#[test]
fn directed_sums() {
    let t = 2f32.powi(-60);
    let above = [0x3ff0_0000_0000_0001, 0x3ff0_0000_0000_0000]; // 1 + 2^-60
    let below = [0x3ff0_0000_0000_0000, 0x3fef_ffff_ffff_ffff]; // 1 - 2^-60
    let minus = [0xbfef_ffff_ffff_ffff, 0xbfef_ffff_ffff_ffff]; // 2^-60 - 1
    for (add, rows) in [
        (
            true,
            [([1., t], above), ([1., -t], below), ([t, -1.], minus)],
        ),
        (
            false,
            [([1., -t], above), ([1., t], below), ([t, 1.], minus)],
        ),
    ] {
        let cases = [false, true].map(|windowed| -> Fun {
            let op = if add { "fadd" } else { "fsub" };
            let body: Asm = Box::new(move |a| {
                a.fld(dword_ptr(esi))?;
                if add {
                    a.fadd(dword_ptr(esi + 4))?;
                } else {
                    a.fsub(dword_ptr(esi + 4))?;
                }
                if windowed {
                    window_end(a)?;
                } else {
                    a.fstp(qword_ptr(edi))?;
                }
                a.ret()
            });
            fun(&format!("{op}, windowed {windowed}"), body, vec![])
        });
        let put = |mem: &mut runtime::Memory, v| mem.write::<[f32; 2]>(DATA, v);
        check("directed_sums", cases.into(), MODES, &rows, put, |_| ());
    }
}

/// Sums of doubles on either side of the exponent where the window leaves the residual to the
/// runtime (llvm_x87.rs `directed_result`: recovering an operand could overflow), and past it to
/// the largest double. Rounding down has no copy in the windows.
#[test]
fn directed_sums_at_the_exponent_guard() {
    const MODES: [u16; 3] = [0x0a7f, 0x067f, 0x0e7f];
    const ONE: u64 = 0x3ff0_0000_0000_0000;
    // The operands, then the sum up, down and towards zero.
    let rows = [
        (
            [0x7fcf_ffff_ffff_ffff, ONE],
            [
                0x7fd0_0000_0000_0000,
                0x7fcf_ffff_ffff_ffff,
                0x7fcf_ffff_ffff_ffff,
            ],
        ),
        (
            [0x7fdf_ffff_ffff_ffff, ONE],
            [
                0x7fe0_0000_0000_0000,
                0x7fdf_ffff_ffff_ffff,
                0x7fdf_ffff_ffff_ffff,
            ],
        ),
        (
            [0xffdf_ffff_ffff_ffff, 0xbff0_0000_0000_0000],
            [
                0xffdf_ffff_ffff_ffff,
                0xffe0_0000_0000_0000,
                0xffdf_ffff_ffff_ffff,
            ],
        ),
        (
            [0x7fdf_ffff_ffff_ffff, 0x7fd0_0000_0000_0001],
            [0x7fe8_0000_0000_0000; 3],
        ),
        (
            [0x7fef_ffff_ffff_ffff, ONE],
            [
                0x7ff0_0000_0000_0000,
                0x7fef_ffff_ffff_ffff,
                0x7fef_ffff_ffff_ffff,
            ],
        ),
    ];
    let cases = [
        case("a double in memory", |a| {
            a.fld(qword_ptr(esi))?;
            a.fadd(qword_ptr(esi + 8))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("two registers in a window", |a| {
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            // The window starts after this store: the loads of doubles would keep it from a copy.
            a.mov(dword_ptr(edi + 24), 0)?;
            a.faddp(st1, st0)?;
            window_end(a)?;
            a.ret()
        }),
    ];
    check(
        "directed_sums_at_the_exponent_guard",
        cases.map(|(n, body)| fun(&n, body, vec![])).into(),
        MODES,
        &rows,
        |mem, v| mem.write::<[u64; 2]>(DATA, v),
        |ll| {
            let guard = |l: &str| l.contains("normal = icmp ult i64") && l.ends_with(", 2044");
            assert!(ll.lines().any(guard), "{ll}");
        },
    );
}

/// Products and quotients whose rounding error lies below the smallest subnormal, so that an FMA
/// residual rounds to zero (issue 2937): the windows leave them to the runtime (llvm_x87.rs
/// `directed_result`). E.g. (1 + 2^-52)^2 * 2^-1000 = (1 + 2^-51 + 2^-104) * 2^-1000.
#[test]
fn directed_products_and_quotients_near_the_bottom() {
    const MODES: [u16; 3] = [0x0a7f, 0x067f, 0x0e7f];
    // The operands, then the result up, down and towards zero.
    let products = [
        (
            [0x20b0_0000_0000_0001, 0x20b0_0000_0000_0001],
            [
                0x0170_0000_0000_0003,
                0x0170_0000_0000_0002,
                0x0170_0000_0000_0002,
            ],
        ),
        (
            [0xa0b0_0000_0000_0001, 0x20b0_0000_0000_0001],
            [
                0x8170_0000_0000_0002,
                0x8170_0000_0000_0003,
                0x8170_0000_0000_0002,
            ],
        ),
        (
            [0x20b8_0000_0000_0000, 0x1f50_0000_0000_0001],
            [
                0x0018_0000_0000_0002,
                0x0018_0000_0000_0001,
                0x0018_0000_0000_0001,
            ],
        ),
        // (2^53 - 1) * 2^-1075, half a unit below the smallest normal double.
        (
            [0x227a_530d_9f00_0000, 0x1d83_731a_1000_0000],
            [
                0x0010_0000_0000_0000,
                0x000f_ffff_ffff_ffff,
                0x000f_ffff_ffff_ffff,
            ],
        ),
        // 2^-960: the last binade that the windows leave to the runtime.
        (
            [0x21f0_0000_0000_0001, 0x21f0_0000_0000_0001],
            [
                0x03f0_0000_0000_0003,
                0x03f0_0000_0000_0002,
                0x03f0_0000_0000_0002,
            ],
        ),
        // 2^-958: in range of the windows' own residual.
        (
            [0x2200_0000_0000_0001, 0x2200_0000_0000_0001],
            [
                0x0410_0000_0000_0003,
                0x0410_0000_0000_0002,
                0x0410_0000_0000_0002,
            ],
        ),
    ];
    let quotients = [
        // A quotient of ordinary size.
        (
            [0x0010_0000_0000_0001, 0x0018_0000_0000_0000],
            [
                0x3fe5_5555_5555_5557,
                0x3fe5_5555_5555_5556,
                0x3fe5_5555_5555_5556,
            ],
        ),
        (
            [0x0010_0000_0000_0001, 0x8018_0000_0000_0000],
            [
                0xbfe5_5555_5555_5556,
                0xbfe5_5555_5555_5557,
                0xbfe5_5555_5555_5556,
            ],
        ),
        (
            [0x0800_0000_0000_0000, 0x4008_0000_0000_0000],
            [
                0x07e5_5555_5555_5556,
                0x07e5_5555_5555_5555,
                0x07e5_5555_5555_5555,
            ],
        ),
    ];
    for (divide, rows) in [(false, &products[..]), (true, &quotients[..])] {
        let memory: Asm = Box::new(move |a| {
            a.fld(qword_ptr(esi))?;
            if divide {
                a.fdiv(qword_ptr(esi + 8))?;
            } else {
                a.fmul(qword_ptr(esi + 8))?;
            }
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        let window: Asm = Box::new(move |a| {
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            // As in directed_sums_at_the_exponent_guard: the window starts after this store.
            a.mov(dword_ptr(edi + 24), 0)?;
            if divide {
                a.fdivp(st1, st0)?;
            } else {
                a.fmulp(st1, st0)?;
            }
            window_end(a)?;
            a.ret()
        });
        check(
            if divide {
                "directed_quotients_near_the_bottom"
            } else {
                "directed_products_near_the_bottom"
            },
            vec![
                fun("a double in memory", memory, vec![]),
                fun("two registers in a window", window, vec![]),
            ],
            MODES,
            rows,
            |mem, v| mem.write::<[u64; 2]>(DATA, v),
            if divide {
                |ll| assert!(ll.contains("large = icmp uge i64"), "{ll}")
            } else {
                |ll| {
                    let guard =
                        |l: &str| l.contains("normal = icmp ult i64") && l.ends_with(", 1983");
                    assert!(ll.lines().any(guard), "{ll}");
                }
            },
        );
    }
}
