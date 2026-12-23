//! Products, quotients and square roots near the bottom of a double's range with directed rounding
//! at 53 bits (deusex-web issue 2937). The direction comes from the sign of the rounding error,
//! which here lies below the smallest subnormal.
//!
//! Expected values: the exact result (rational arithmetic) rounded once, as Intel SDM vol. 1 4.8.4
//! defines the modes; never the runtime's own. Rounding to 53 bits in the x87's wider exponent
//! range and then to a double's subnormal by fst m64, both in the same direction, is the same.
//! E.g. (1 + 2^-52)^2 * 2^-1000 = (1 + 2^-51 + 2^-104) * 2^-1000: up, ...03; down and chopped, ...02.

use runtime::{x87_div, x87_mul, x87_sqrt};

/// PC = 53 bits; RC = up, down, towards zero. (Rounding to nearest needs no residual.)
const MODES: [u16; 3] = [0x0a7f, 0x067f, 0x0e7f];

/// The operands, then the result in each mode.
type Row = ([u64; 2], [u64; 3]);

fn check(name: &str, op: fn(u16, f64, f64) -> f64, rows: &[Row]) {
    let mut bad = Vec::new();
    for &([a, b], want) in rows {
        for (cw, want) in MODES.into_iter().zip(want) {
            let got = op(cw, f64::from_bits(a), f64::from_bits(b)).to_bits();
            if got != want {
                bad.push(format!(
                    "{name} {cw:#06x} {a:016x} {b:016x}: {got:016x}, exactly rounded {want:016x}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
#[rustfmt::skip]
fn tiny_products() {
    check("fmul", x87_mul, &[
        ([0x20b0000000000001, 0x20b0000000000001], [0x0170000000000003, 0x0170000000000002, 0x0170000000000002]),
        ([0xa0b0000000000001, 0x20b0000000000001], [0x8170000000000002, 0x8170000000000003, 0x8170000000000002]),
        ([0x20bfffffffffffff, 0x20bfffffffffffff], [0x018fffffffffffff, 0x018ffffffffffffe, 0x018ffffffffffffe]),
        ([0x20b8000000000000, 0x1f50000000000001], [0x0018000000000002, 0x0018000000000001, 0x0018000000000001]),
        // (2^53 - 1) * 2^-1075, half a unit below the smallest normal double.
        ([0x227a530d9f000000, 0x1d83731a10000000], [0x0010000000000000, 0x000fffffffffffff, 0x000fffffffffffff]),
        // A subnormal operand and result.
        ([0x0000000000000003, 0x3fe8000000000001], [0x0000000000000003, 0x0000000000000002, 0x0000000000000002]),
        // Exact, and one whose error is still a subnormal.
        ([0x20b0000000000000, 0x20b8000000000000], [0x0178000000000000; 3]),
        ([0x21f0000000000001, 0x21f0000000000001], [0x03f0000000000003, 0x03f0000000000002, 0x03f0000000000002]),
    ]);
}

#[test]
#[rustfmt::skip]
fn tiny_quotients() {
    check("fdiv", x87_div, &[
        // Of tiny operands, but of ordinary size.
        ([0x0010000000000001, 0x0018000000000000], [0x3fe5555555555557, 0x3fe5555555555556, 0x3fe5555555555556]),
        ([0x0010000000000001, 0x8018000000000000], [0xbfe5555555555556, 0xbfe5555555555557, 0xbfe5555555555556]),
        ([0x0000000000000007, 0x0000000000000003], [0x4002aaaaaaaaaaab, 0x4002aaaaaaaaaaaa, 0x4002aaaaaaaaaaaa]),
        // Subnormal: 2/3 and 5/3 of the smallest one.
        ([0x0000000000000001, 0x3ff8000000000000], [0x0000000000000001, 0, 0]),
        ([0x0000000000000005, 0x4008000000000000], [0x0000000000000002, 0x0000000000000001, 0x0000000000000001]),
        ([0x0170000000000000, 0x4008000000000000], [0x0155555555555556, 0x0155555555555555, 0x0155555555555555]),
        ([0x0170000000000000, 0x4000000000000000], [0x0160000000000000; 3]),
    ]);
}

#[test]
#[rustfmt::skip]
fn tiny_square_roots() {
    check("fsqrt", |cw, a, _| x87_sqrt(cw, a), &[
        ([0x0000000000000002, 0], [0x1e66a09e667f3bcd, 0x1e66a09e667f3bcc, 0x1e66a09e667f3bcc]),
        ([0x0000000000000003, 0], [0x1e6bb67ae8584cab, 0x1e6bb67ae8584caa, 0x1e6bb67ae8584caa]),
        ([0x0000000000000005, 0], [0x1e71e3779b97f4a8, 0x1e71e3779b97f4a7, 0x1e71e3779b97f4a7]),
        ([0x0000000000000004, 0], [0x1e70000000000000; 3]),
        ([0x0010000000000001, 0], [0x2000000000000001, 0x2000000000000000, 0x2000000000000000]),
    ]);
}
