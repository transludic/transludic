#![cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]

use runtime::tcir::tcir_x87;

/// fdiv's helper op (tcir.rs `tcir_x87`: 0 add, 1 sub, 2 mul, 3 div).
const DIV: u32 = 3;

#[test]
fn helper_ignores_precision_control() {
    let third = |cw: u32| tcir_x87(DIV, cw, 1.0, 3.0).to_bits();
    assert_eq!(
        third(0x0c7f),
        0x3fd5_5555_5555_5555,
        "default, PC = 24, chop"
    );
    assert_eq!(third(0x087f), 0x3fd5_5555_5555_5556, "default, PC = 24, up");
    let _pc = runtime::x87_pc_scope(true);
    assert_eq!(third(0x0c7f), 0x3fd5_5555_5555_5555, "PC = 24 on, chop");
    assert_eq!(third(0x087f), 0x3fd5_5555_5555_5556, "PC = 24 on, up");
}

#[test]
fn directed_underflow() {
    let tiny = f64::from_bits(1);
    for (op, b) in [(2, 0.5), (2, tiny), (DIV, 2.0), (DIV, f64::MAX)] {
        for (mode, positive, negative) in
            [(0, 0., -0.), (1, 0., -tiny), (2, tiny, -0.), (3, 0., -0.)]
        {
            let cw = 0x27f | (mode << 10);
            assert_eq!(tcir_x87(op, cw, tiny, b).to_bits(), positive.to_bits());
            assert_eq!(tcir_x87(op, cw, -tiny, b).to_bits(), negative.to_bits());
        }
    }
    assert_eq!(tcir_x87(DIV, 0xa7f, tiny, f64::INFINITY), 0.);
    assert_eq!(tcir_x87(2, 0xa7f, tiny, 0.), 0.);
}
