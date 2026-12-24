//! The packed word, dword and qword forms that tc's IR mode keeps as whole vector operations
//! (ir::Packed AddW .. SubQ, the shifts by a count and by an immediate, packssdw, the MMX low
//! unpacks), on fixed operands: saturation both ways, the first count past a shift's range and
//! counts whose only set bits are high ones, a qword's carry, the order of packssdw's lanes.
//!
//! Every expected value is worked out by hand from the Intel SDM (vol. 2B, by mnemonic) and
//! stands beside its row; the compiled code, in both lowerings (the portable module and the
//! one for x86-64), and the interpreter are each held to it. A row's instruction is given as
//! its MMX bytes; the same bytes behind a 66 prefix are the XMM form, whose high qwords have
//! operands of their own (a shift's count is the source's low qword alone, and packssdw's
//! result is the destination's four dwords, then the source's).

#![cfg(target_arch = "x86_64")]

use iced_x86::code_asm::*;
use runtime::Context;

use crate::tests_tcexec_fns::{DATA, Fun, Hooks, Out, b, check_target, fun};

/// Where the memory operand of a row is: esi + MEM (esi is DATA), 16-aligned.
const MEM: u32 = 0x40;

/// One instruction: its MMX form's bytes, the operands (low qword: the MMX registers' values
/// and the XMM registers' low halves; high qword: the XMM registers' high halves), the MMX
/// result and the XMM one.
struct Row {
    name: &'static str,
    bytes: &'static [u8],
    a: [u64; 2],
    b: [u64; 2],
    mm: u64,
    x: [u64; 2],
}

/// How a row's bytes are run, by their shape.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// `0F op C1`, mm0 by mm1: also mm2 by the qword at esi + MEM, and with a 66 prefix xmm0
    /// by xmm1 and xmm2 by the 16 bytes there.
    Two,
    /// `0F op /digit ib`, mm0 by an immediate: also xmm0, with a 66 prefix.
    Imm,
    /// `0F op 06`, mm0 by the dword at esi: also mm2 by mm1 (`0F op D1`).
    Low,
}

impl Row {
    fn shape(&self) -> Shape {
        match *self.bytes {
            [0x0f, _, 0xc1] => Shape::Two,
            [0x0f, _, 0x06] => Shape::Low,
            [0x0f, 0x71..=0x73, m, _] if m >= 0xc0 && m & 7 == 0 => Shape::Imm,
            _ => panic!("{}: bytes {:x?}", self.name, self.bytes),
        }
    }

    fn fun(&self) -> Fun {
        let (shape, c) = (self.shape(), self.bytes);
        let op = c[1];
        let prefixed = [&[0x66][..], c].concat();
        let code: Vec<Vec<u8>> = match shape {
            // ModRM 56 40: reg 2, [esi + 0x40].
            Shape::Two => vec![
                c.to_vec(),
                vec![0x0f, op, 0x56, MEM as u8],
                prefixed,
                vec![0x66, 0x0f, op, 0x56, MEM as u8],
            ],
            Shape::Imm => vec![c.to_vec(), prefixed],
            // ModRM D1: reg 2, mm1.
            Shape::Low => vec![c.to_vec(), vec![0x0f, op, 0xd1]],
        };
        let body = b(move |a| {
            for i in &code {
                a.db(i)?;
            }
            a.ret()
        });
        fun(self.name, body, Vec::new())
    }

    /// The operands, where `fun`'s instructions read them.
    fn set(&self, ctx: &mut Context) {
        let (a, b) = (wide(self.a), wide(self.b));
        let x = &mut ctx.cpu64.xmm;
        (x[0], x[1], x[2]) = (a, b, a);
        let m = &mut ctx.cpu.mmx;
        (m.mm0, m.mm1, m.mm2) = (self.a[0], self.b[0], self.a[0]);
        let at = match self.shape() {
            Shape::Low => DATA,
            _ => DATA + MEM,
        };
        ctx.memory.write::<u64>(at, self.b[0]);
        ctx.memory.write::<u64>(at + 8, self.b[1]);
    }

    /// What differs from the row's values at a run's end.
    fn wrong(&self, who: &str, o: &Out) -> Vec<String> {
        let shape = self.shape();
        let mut bad = Vec::new();
        let mut mm = |r: usize, want: u64| {
            if o.mmx[r] != want {
                bad.push(format!("{who}: mm{r} {:#x}, want {want:#x}", o.mmx[r]));
            }
        };
        mm(0, self.mm);
        if shape != Shape::Imm {
            // The source is left as it was.
            mm(1, self.b[0]);
            mm(2, self.mm);
        }
        let mut xmm = |r: usize, want: u128| {
            if o.xmm[r] != want {
                bad.push(format!("{who}: xmm{r} {:#x}, want {want:#x}", o.xmm[r]));
            }
        };
        match shape {
            Shape::Two => {
                xmm(0, wide(self.x));
                xmm(1, wide(self.b));
                xmm(2, wide(self.x));
            }
            Shape::Imm => xmm(0, wide(self.x)),
            Shape::Low => {}
        }
        bad
    }
}

fn wide(q: [u64; 2]) -> u128 {
    q[0] as u128 | (q[1] as u128) << 64
}

/// Each row as a function of its own, in both lowerings, against its values. The harness
/// gives every case of a module the same inputs in run k, so run k has the operands of row
/// k / 2 (both scheduler modes), and only that row's function is held to its values then; the
/// others run on them all the same, compiled against interpreted.
fn rows(name: &str, rows: &[Row]) {
    assert!(rows.len() <= 24, "the code window holds 24 functions");
    let cases: Vec<Fun> = rows.iter().map(Row::fun).collect();
    let prep = |k: usize, ctx: &mut Context| rows[k / 2].set(ctx);
    let oracle = |n: &str, k: usize, c: &Out, i: &Out| {
        let r = &rows[k / 2];
        if r.name != n {
            return Vec::new();
        }
        let mut bad = r.wrong("compiled", c);
        bad.extend(r.wrong("interp", i));
        bad
    };
    for native_sse in [false, true] {
        check_target(
            &format!("{name}{}", if native_sse { "_host" } else { "" }),
            &cases,
            2 * rows.len(),
            &Hooks {
                prep: &prep,
                oracle: &oracle,
            },
            false,
            native_sse,
            |_| {},
        );
    }
}

/// A row without a source operand's high half or an XMM result: the MMX low unpacks.
const NONE: [u64; 2] = [0, 0];

/// Saturating, wrapping, comparing and multiplying forms. Words are written high to low: the
/// value 0x7fff_8000_7fff_0001 has word 3 = 0x7fff and word 0 = 1.
#[test]
fn tc_mmx_values_arithmetic() {
    let v = [
        // 32767 + 1 saturates at 0x7fff; -32768 + -1 at 0x8000; 32767 + 32767 at 0x7fff;
        // 1 + -1 = 0.
        // High: -32768 + -32768 -> 0x8000; 1 + 32766 = 0x7fff, not saturated; -2 + -2 =
        // 0xfffc; 32766 + 1 = 0x7fff.
        Row {
            name: "paddsw",
            bytes: &[0x0f, 0xed, 0xc1],
            a: [0x7fff_8000_7fff_0001, 0x8000_0001_fffe_7ffe],
            b: [0x0001_ffff_7fff_ffff, 0x8000_7ffe_fffe_0001],
            mm: 0x7fff_8000_7fff_0000,
            x: [0x7fff_8000_7fff_0000, 0x8000_7fff_fffc_7fff],
        },
        // -32768 - 1 -> 0x8000; 32767 - -1 -> 0x7fff; -32768 - 32767 -> 0x8000;
        // 0 - -32768 -> 0x7fff.
        // High, the operands the other way round: 1 - -32768 -> 0x7fff; -1 - 32767 = -32768
        // exactly; 32767 - -32768 -> 0x7fff; -32768 - 0 = 0x8000.
        Row {
            name: "psubsw",
            bytes: &[0x0f, 0xe9, 0xc1],
            a: [0x8000_7fff_8000_0000, 0x0001_ffff_7fff_8000],
            b: [0x0001_ffff_7fff_8000, 0x8000_7fff_8000_0000],
            mm: 0x8000_7fff_8000_7fff,
            x: [0x8000_7fff_8000_7fff, 0x7fff_8000_7fff_8000],
        },
        // Unsigned: 1 - 2 -> 0; 0xffff - 0x7fff = 0x8000; 0x8000 - 0x8001 -> 0; 0 - 1 -> 0.
        // High, the other way round: 2 - 1 = 1; 0x7fff - 0xffff -> 0; 0x8001 - 0x8000 = 1;
        // 1 - 0 = 1.
        Row {
            name: "psubusw",
            bytes: &[0x0f, 0xd9, 0xc1],
            a: [0x0001_ffff_8000_0000, 0x0002_7fff_8001_0001],
            b: [0x0002_7fff_8001_0001, 0x0001_ffff_8000_0000],
            mm: 0x0000_8000_0000_0000,
            x: [0x0000_8000_0000_0000, 0x0001_0000_0001_0001],
        },
        // MMX: words 0, 1 are the destination's dwords, words 2, 3 the source's, each
        // saturated to a signed word: 0xffff_7fff = -32769 -> 0x8000; 0x0000_8000 = 32768 ->
        // 0x7fff; 0x7fff_ffff -> 0x7fff; 0x8000_0000 -> 0x8000.
        // XMM: words 0-3 are the destination's four dwords (the two above, then 0xfffe_ffff =
        // -65537 -> 0x8000 and 0x0001_0000 = 65536 -> 0x7fff), words 4-7 the source's
        // (0x7fff, 0x8000 as above, then -1 -> 0xffff and 1 -> 1).
        Row {
            name: "packssdw",
            bytes: &[0x0f, 0x6b, 0xc1],
            a: [0x0000_8000_ffff_7fff, 0x0001_0000_fffe_ffff],
            b: [0x8000_0000_7fff_ffff, 0x0000_0001_ffff_ffff],
            mm: 0x8000_7fff_7fff_8000,
            x: [0x7fff_8000_7fff_8000, 0x0001_ffff_8000_7fff],
        },
        // Signed dwords, destination > source: 0x8000_0000 (negative) > 0x7fff_ffff is
        // false; 1 > 0 is true. High, the other way round: true; 0 > 1 false.
        Row {
            name: "pcmpgtd",
            bytes: &[0x0f, 0x66, 0xc1],
            a: [0x8000_0000_0000_0001, 0x7fff_ffff_0000_0000],
            b: [0x7fff_ffff_0000_0000, 0x8000_0000_0000_0001],
            mm: 0x0000_0000_ffff_ffff,
            x: [0x0000_0000_ffff_ffff, 0xffff_ffff_0000_0000],
        },
        // The high dwords are equal, the low ones not (1, 0x0001_0001). High: 0 and 1 differ,
        // the low dwords are equal.
        Row {
            name: "pcmpeqd",
            bytes: &[0x0f, 0x76, 0xc1],
            a: [0x8000_0000_0000_0001, 0x0000_0000_ffff_ffff],
            b: [0x8000_0000_0001_0001, 0x0000_0001_ffff_ffff],
            mm: 0xffff_ffff_0000_0000,
            x: [0xffff_ffff_0000_0000, 0x0000_0000_ffff_ffff],
        },
        // The carry out of the low dword goes into the high one. High: 2^64 - 1 + 1 wraps
        // to 0.
        Row {
            name: "paddq",
            bytes: &[0x0f, 0xd4, 0xc1],
            a: [0x0000_0000_ffff_ffff, 0xffff_ffff_ffff_ffff],
            b: [1, 1],
            mm: 0x0000_0001_0000_0000,
            x: [0x0000_0001_0000_0000, 0],
        },
        // The low qword wraps to 0 and its carry stays out of the high one: 5 + 7 = 12.
        Row {
            name: "paddq, a carry out of the low qword",
            bytes: &[0x0f, 0xd4, 0xc1],
            a: [0xffff_ffff_ffff_ffff, 5],
            b: [1, 7],
            mm: 0,
            x: [0, 12],
        },
        // The borrow comes out of the high dword. High: 0 - 1 wraps to 2^64 - 1.
        Row {
            name: "psubq",
            bytes: &[0x0f, 0xfb, 0xc1],
            a: [0x0000_0001_0000_0000, 0],
            b: [1, 1],
            mm: 0x0000_0000_ffff_ffff,
            x: [0x0000_0000_ffff_ffff, 0xffff_ffff_ffff_ffff],
        },
        // The low qword wraps and its borrow stays out of the high one: 7 - 5 = 2.
        Row {
            name: "psubq, a borrow out of the low qword",
            bytes: &[0x0f, 0xfb, 0xc1],
            a: [0, 7],
            b: [1, 5],
            mm: 0xffff_ffff_ffff_ffff,
            x: [0xffff_ffff_ffff_ffff, 2],
        },
        // Signed words: max(-32768, 32767), max(32767, -32768), max(1, -1), max(-1, 1).
        // High: max(0, -1) = 0; max(-32767, -32768) = 0x8001; max(-2, -1) = 0xffff;
        // max(32766, 32767) = 0x7fff.
        Row {
            name: "pmaxsw",
            bytes: &[0x0f, 0xee, 0xc1],
            a: [0x8000_7fff_0001_ffff, 0x0000_8001_fffe_7ffe],
            b: [0x7fff_8000_ffff_0001, 0xffff_8000_ffff_7fff],
            mm: 0x7fff_7fff_0001_0001,
            x: [0x7fff_7fff_0001_0001, 0x0000_8001_ffff_7fff],
        },
        // The same operands: the other one of each pair.
        Row {
            name: "pminsw",
            bytes: &[0x0f, 0xea, 0xc1],
            a: [0x8000_7fff_0001_ffff, 0x0000_8001_fffe_7ffe],
            b: [0x7fff_8000_ffff_0001, 0xffff_8000_ffff_7fff],
            mm: 0x8000_8000_ffff_ffff,
            x: [0x8000_8000_ffff_ffff, 0xffff_8000_fffe_7ffe],
        },
        // Not one of the forms kept whole anew, beside them in the same code: each dword is
        // -32768 * -32768 twice, 2^30 + 2^30 = 0x8000_0000, the one sum that wraps.
        // High: 1 * 3 + 2 * 4 = 11; 32767 * 32767 + -1 * 1 = 0x3fff_0001 - 1.
        Row {
            name: "pmaddwd",
            bytes: &[0x0f, 0xf5, 0xc1],
            a: [0x8000_8000_8000_8000, 0x0001_0002_7fff_ffff],
            b: [0x8000_8000_8000_8000, 0x0003_0004_7fff_0001],
            mm: 0x8000_0000_8000_0000,
            x: [0x8000_0000_8000_0000, 0x0000_000b_3fff_0000], // exit-kind-lint: ok (dwords)
        },
        // Each word wraps: 0xffff + 1 = 0; 0x8000 + 0x8000 = 0; 0x7fff + 1 = 0x8000;
        // 1 + 0xffff = 0. High: 0x1234 + 0x1111; 0xff + 1; 0xff00 + 0x100 = 0;
        // 0xfffe + 3 = 1.
        Row {
            name: "paddw",
            bytes: &[0x0f, 0xfd, 0xc1],
            a: [0xffff_8000_7fff_0001, 0x1234_00ff_ff00_fffe],
            b: [0x0001_8000_0001_ffff, 0x1111_0001_0100_0003],
            mm: 0x0000_0000_8000_0000,
            x: [0x0000_0000_8000_0000, 0x2345_0100_0000_0001],
        },
        // 0 - 1 = 0xffff; 0x8000 - 1 = 0x7fff; 0x7fff - 0xffff = 0x8000; 1 - 2 = 0xffff.
        // High, the other way round: 1; 1 - 0x8000 = 0x8001; 0xffff - 0x7fff = 0x8000; 1.
        Row {
            name: "psubw",
            bytes: &[0x0f, 0xf9, 0xc1],
            a: [0x0000_8000_7fff_0001, 0x0001_0001_ffff_0002],
            b: [0x0001_0001_ffff_0002, 0x0000_8000_7fff_0001],
            mm: 0xffff_7fff_8000_ffff,
            x: [0xffff_7fff_8000_ffff, 0x0001_8001_8000_0001],
        },
    ];
    rows("tc_mmx_values_arithmetic", &v);
}

/// Shifts by a count in a register or in memory. The count is the source's low qword, all 64
/// bits of it, unsigned: past the lane's width a logical shift gives 0 and an arithmetic one
/// the sign. An XMM source's high qword is no part of it, and holds a count here that would
/// give another result.
#[test]
fn tc_mmx_values_shift_counts() {
    let v = [
        // 2^32 + 3 is past 15, though its low word and dword are 3.
        Row {
            name: "psrlw by 0x1_0000_0003",
            bytes: &[0x0f, 0xd1, 0xc1],
            a: [0xffff_8001_7fff_0001, 0x1234_5678_9abc_def0],
            b: [0x0000_0001_0000_0003, 3],
            mm: 0,
            x: [0, 0],
        },
        // 2^16 + 3: its low word is 3.
        Row {
            name: "psrlw by 0x1_0003",
            bytes: &[0x0f, 0xd1, 0xc1],
            a: [0xffff_8001_7fff_0001, 0x1234_5678_9abc_def0],
            b: [0x0000_0000_0001_0003, 1],
            mm: 0,
            x: [0, 0],
        },
        // The last count in range leaves each word's top bit: 1, 0, 1, 0. High: 0, 1, 0, 1.
        Row {
            name: "psrlw by 15",
            bytes: &[0x0f, 0xd1, 0xc1],
            a: [0x8000_7fff_ffff_0001, 0x0001_8001_4000_c000],
            b: [15, 16],
            mm: 0x0001_0000_0001_0000,
            x: [0x0001_0000_0001_0000, 0x0000_0001_0000_0001],
        },
        // Past 15: each word becomes its sign. High: +, -, +, -.
        Row {
            name: "psraw by 0x1_0000_0003",
            bytes: &[0x0f, 0xe1, 0xc1],
            a: [0x8000_7fff_ffff_0001, 0x0001_ffff_7fff_8000],
            b: [0x0000_0001_0000_0003, 0],
            mm: 0xffff_0000_ffff_0000,
            x: [0xffff_0000_ffff_0000, 0x0000_ffff_0000_ffff],
        },
        // 0x8000 >> 1 = 0xc000; 0x7fff >> 1 = 0x3fff; -1 stays; 1 >> 1 = 0.
        // High: 2 >> 1 = 1; -2 >> 1 = -1; 0x4000 >> 1 = 0x2000; 0xc001 >> 1 = 0xe000.
        Row {
            name: "psraw by 1",
            bytes: &[0x0f, 0xe1, 0xc1],
            a: [0x8000_7fff_ffff_0001, 0x0002_fffe_4000_c001],
            b: [1, 0x0000_0001_0000_0000],
            mm: 0xc000_3fff_ffff_0000,
            x: [0xc000_3fff_ffff_0000, 0x0001_ffff_2000_e000],
        },
        // Each word's bit 0 becomes its bit 15. High: bit 0 is set in the word 0x0001 alone.
        Row {
            name: "psllw by 15",
            bytes: &[0x0f, 0xf1, 0xc1],
            a: [0x0001_0003_8001_ffff, 0x0002_0001_fffe_8000],
            b: [15, 16],
            mm: 0x8000_8000_8000_8000,
            x: [0x8000_8000_8000_8000, 0x0000_8000_0000_0000],
        },
        // The first count past the range.
        Row {
            name: "psllw by 16",
            bytes: &[0x0f, 0xf1, 0xc1],
            a: [0x0001_0003_8001_ffff, 0xffff_ffff_ffff_ffff],
            b: [16, 1],
            mm: 0,
            x: [0, 0],
        },
        // A count of 2^63: each dword becomes its sign. High: +, -.
        Row {
            name: "psrad by 2^63",
            bytes: &[0x0f, 0xe2, 0xc1],
            a: [0x8000_0000_7fff_ffff, 0x0000_0001_ffff_fffe],
            b: [0x8000_0000_0000_0000, 0],
            mm: 0xffff_ffff_0000_0000,
            x: [0xffff_ffff_0000_0000, 0x0000_0000_ffff_ffff],
        },
        // 0x8000_0000 >> 1 = 0xc000_0000; 0x7fff_ffff >> 1 = 0x3fff_ffff.
        // High: 3 >> 1 = 1; -3 >> 1 = -2.
        Row {
            name: "psrad by 1",
            bytes: &[0x0f, 0xe2, 0xc1],
            a: [0x8000_0000_7fff_ffff, 0x0000_0003_ffff_fffd], // exit-kind-lint: ok (dwords)
            b: [1, 32],
            mm: 0xc000_0000_3fff_ffff,
            x: [0xc000_0000_3fff_ffff, 0x0000_0001_ffff_fffe],
        },
        Row {
            name: "psrld by 2^63",
            bytes: &[0x0f, 0xd2, 0xc1],
            a: [0x8000_0000_7fff_ffff, 0xffff_ffff_ffff_ffff],
            b: [0x8000_0000_0000_0000, 1],
            mm: 0,
            x: [0, 0],
        },
        // The last count in range leaves each dword's top bit: 1, 0. High: 1, 0.
        Row {
            name: "psrld by 31",
            bytes: &[0x0f, 0xd2, 0xc1],
            a: [0x8000_0000_7fff_ffff, 0xffff_ffff_4000_0000],
            b: [31, 32],
            mm: 0x0000_0001_0000_0000,
            x: [0x0000_0001_0000_0000, 0x0000_0001_0000_0000],
        },
        // Each dword's bit 0 becomes its bit 31: set in both. High: clear in 2, set in -1.
        Row {
            name: "pslld by 31",
            bytes: &[0x0f, 0xf2, 0xc1],
            a: [0x8000_0001_0000_0003, 0x0000_0002_ffff_ffff], // exit-kind-lint: ok (dwords)
            b: [31, 0],
            mm: 0x8000_0000_8000_0000,
            x: [0x8000_0000_8000_0000, 0x0000_0000_8000_0000],
        },
        // The first count past the range.
        Row {
            name: "pslld by 32",
            bytes: &[0x0f, 0xf2, 0xc1],
            a: [0x8000_0001_0000_0003, 0x0000_0002_ffff_ffff], // exit-kind-lint: ok (dwords)
            b: [32, 31],
            mm: 0,
            x: [0, 0],
        },
    ];
    rows("tc_mmx_values_shift_counts", &v);
}

/// Shifts by an immediate (0F 71, 72, 73 with the operation in ModRM's middle field: /2 right,
/// /4 arithmetic right, /6 left; mm0 or xmm0): the last count in range, the first past it and
/// 255.
#[test]
fn tc_mmx_values_shift_immediates() {
    const SIGNS: [u64; 2] = [0x8000_7fff_ffff_0001, 0x0001_ffff_7fff_8000];
    const SIGNS_D: [u64; 2] = [0x8000_0000_7fff_ffff, 0x0000_0001_ffff_fffe];
    let by = |name: &'static str, bytes: &'static [u8], a: [u64; 2], x: [u64; 2]| Row {
        name,
        bytes,
        a,
        b: NONE,
        mm: x[0],
        x,
    };
    let v = [
        // Past 15: each word becomes its sign (-, +, -, +; high +, -, +, -).
        by(
            "psraw 255",
            &[0x0f, 0x71, 0xe0, 0xff],
            SIGNS,
            [0xffff_0000_ffff_0000, 0x0000_ffff_0000_ffff],
        ),
        by(
            "psraw 16",
            &[0x0f, 0x71, 0xe0, 0x10],
            SIGNS,
            [0xffff_0000_ffff_0000, 0x0000_ffff_0000_ffff],
        ),
        // Past 31, and the last count in range, which does the same: each dword becomes its
        // sign (-, +; high +, -).
        by(
            "psrad 32",
            &[0x0f, 0x72, 0xe0, 0x20],
            SIGNS_D,
            [0xffff_ffff_0000_0000, 0x0000_0000_ffff_ffff],
        ),
        by(
            "psrad 31",
            &[0x0f, 0x72, 0xe0, 0x1f],
            SIGNS_D,
            [0xffff_ffff_0000_0000, 0x0000_0000_ffff_ffff],
        ),
        by(
            "pslld 32",
            &[0x0f, 0x72, 0xf0, 0x20],
            [0xffff_ffff_0000_0001, 0x8000_0000_7fff_ffff],
            [0, 0],
        ),
        // Bit 0 becomes bit 63; 3's bit 1 is lost. High: 2^63 + 1 loses its top bit.
        by(
            "psllq 63",
            &[0x0f, 0x73, 0xf0, 0x3f],
            [3, 0x8000_0000_0000_0001],
            [0x8000_0000_0000_0000, 0x8000_0000_0000_0000],
        ),
        // Bit 63 becomes bit 0. High: 2^63 - 1 has none.
        by(
            "psrlq 63",
            &[0x0f, 0x73, 0xd0, 0x3f],
            [0x8000_0000_0000_0001, 0x7fff_ffff_ffff_ffff],
            [1, 0],
        ),
        // Each word's top bit: 1, 0, 1, 0. High: 0, 1, 0, 1.
        by(
            "psrlw 15",
            &[0x0f, 0x71, 0xd0, 0x0f],
            [0x8000_7fff_ffff_0001, 0x0001_8001_4000_c000],
            [0x0001_0000_0001_0000, 0x0000_0001_0000_0001],
        ),
        by(
            "psllw 16",
            &[0x0f, 0x71, 0xf0, 0x10],
            [0x0001_0003_8001_ffff, 0xffff_ffff_ffff_ffff],
            [0, 0],
        ),
        // Each dword's top bit: 1, 0. High: 1, 0.
        by(
            "psrld 31",
            &[0x0f, 0x72, 0xd0, 0x1f],
            [0x8000_0000_7fff_ffff, 0xffff_ffff_4000_0000],
            [0x0000_0001_0000_0000, 0x0000_0001_0000_0000],
        ),
        // The low dword becomes the high one. High: its low dword is 0.
        by(
            "psllq 32",
            &[0x0f, 0x73, 0xf0, 0x20],
            [0x0000_0001_8000_0003, 0xffff_ffff_0000_0000],
            [0x8000_0003_0000_0000, 0],
        ),
        // The first count past the range.
        by(
            "psrlq 64",
            &[0x0f, 0x73, 0xd0, 0x40],
            [0xffff_ffff_ffff_ffff, 0xffff_ffff_ffff_ffff],
            [0, 0],
        ),
    ];
    rows("tc_mmx_values_shift_immediates", &v);
}

/// The MMX low unpacks interleave the destination's low half with the source's, destination
/// first, and read 32 bits of a memory source: the dword at esi is 0xddcc_bbaa, the four
/// bytes after it (and mm1's high half, for the register form) are others that no lane takes.
#[test]
fn tc_mmx_values_low_unpacks() {
    let v = [
        // Bytes, low to high: 11 aa 22 bb 33 cc 44 dd.
        Row {
            name: "punpcklbw",
            bytes: &[0x0f, 0x60, 0x06],
            a: [0x8877_6655_4433_2211, 0],
            b: [0x9988_7766_ddcc_bbaa, 0],
            mm: 0xdd44_cc33_bb22_aa11,
            x: NONE,
        },
        // Words, low to high: 2211 bbaa 4433 ddcc.
        Row {
            name: "punpcklwd",
            bytes: &[0x0f, 0x61, 0x06],
            a: [0x8877_6655_4433_2211, 0],
            b: [0x9988_7766_ddcc_bbaa, 0],
            mm: 0xddcc_4433_bbaa_2211,
            x: NONE,
        },
    ];
    rows("tc_mmx_values_low_unpacks", &v);
}

/// The loops' buffer: six elements at esi + MEM, each qword of which is E.
const E: u64 = 0x7ff0_8000_0010_fff0;
/// What is added to an element, with saturation (xmm1; its low qword mm1).
const K: [u64; 2] = [0x0010_ffff_0010_0020, 0x7fff_0001_ffff_0002];
/// An element after its trip, `psrlw(paddsw(E, K), 1)`:
/// low: 0x7ff0 + 0x10 -> 0x7fff; -32768 + -1 -> 0x8000; 0x10 + 0x10 = 0x20; -16 + 32 = 0x10;
/// each halved: 0x3fff, 0x4000, 0x10, 8.
/// high: 0x7ff0 + 0x7fff -> 0x7fff; 0x8000 + 1 = 0x8001; 0x10 + -1 = 0xf; 0xfff0 + 2 = 0xfff2;
/// each halved: 0x3fff, 0x4000, 7, 0x7ff9.
const U: [u64; 2] = [0x3fff_4000_0010_0008, 0x3fff_4000_0007_7ff9];
/// The sum's start (xmm2; its low qword mm2): the low qword wraps on the first trip.
const A: [u64; 2] = [0xffff_ffff_ffff_fff0, 1];
/// CF PF ZF SF OF, the flags front.rs tracks.
const ARITH: u32 = 0x8c5;

/// The two loops: 16 bytes a trip through the XMM forms, 8 through the MMX ones.
fn loops() -> Vec<Fun> {
    let xmm = b(|a| {
        let mut top = a.create_label();
        a.lea(edx, dword_ptr(esi + MEM))?;
        a.set_label(&mut top)?;
        a.movdqu(xmm0, xmmword_ptr(edx))?;
        a.paddsw(xmm0, xmm1)?;
        a.psrlw(xmm0, 1)?;
        a.paddq(xmm2, xmm0)?;
        a.movdqu(xmmword_ptr(edx), xmm0)?;
        a.add(edx, 16)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    });
    let mmx = b(|a| {
        let mut top = a.create_label();
        a.lea(edx, dword_ptr(esi + MEM))?;
        a.set_label(&mut top)?;
        a.movq(mm0, qword_ptr(edx))?;
        a.paddsw(mm0, mm1)?;
        a.psrlw(mm0, 1)?;
        a.paddq(mm2, mm0)?;
        a.movq(qword_ptr(edx), mm0)?;
        a.add(edx, 8)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    });
    vec![fun("xmm", xmm, Vec::new()), fun("mmx", mmx, Vec::new())]
}

/// A one-block loop of the forms kept whole, one to six trips over a buffer, by hand: after n
/// trips the first n elements are U, the rest E still, and the sum is A plus n times U in each
/// qword (paddq wraps). With an XMM form in it such a loop gets a primary entry (llvm.rs
/// `primary_entry`: `%primary`), and in the x86-64 lowering the paired trips of the packed
/// float loops (`unroll_packed`: `!llvm.loop !6`), where an odd count leaves a trip over. The
/// same loop through the MMX forms runs beside it, 8 bytes a trip.
#[test]
fn tc_mmx_values_loop() {
    let trips = |k: usize| 1 + k as u32 / 2 % 6;
    let prep = |k: usize, ctx: &mut Context| {
        for q in 0..12 {
            ctx.memory.write::<u64>(DATA + MEM + 8 * q, E);
        }
        let x = &mut ctx.cpu64.xmm;
        (x[1], x[2]) = (wide(K), wide(A));
        let m = &mut ctx.cpu.mmx;
        (m.mm1, m.mm2) = (K[0], A[0]);
        ctx.cpu.regs.ecx = trips(k);
    };
    let oracle = |name: &str, k: usize, c: &Out, i: &Out| {
        let n = trips(k);
        let sum = |q: usize| A[q].wrapping_add(U[q].wrapping_mul(n as u64));
        // The buffer's twelve qwords at the run's end.
        let wide_loop = name == "xmm";
        let buffer: Vec<u64> = (0..12)
            .map(|q| match (wide_loop, q) {
                (true, q) if q < 2 * n => U[q as usize % 2],
                (false, q) if q < n => U[0],
                _ => E,
            })
            .collect();
        let step = if wide_loop { 16 } else { 8 };
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            let got: Vec<u64> = (0..12)
                .map(|q| {
                    let at = MEM as usize + 8 * q;
                    u64::from_le_bytes(o.mem[at..at + 8].try_into().unwrap())
                })
                .collect();
            if got != buffer {
                bad.push(format!("{who}: buffer {got:x?}, want {buffer:x?}"));
            }
            // ecx (regs[1]) is 0, edx (regs[2]) past the last element; dec's result 0 with
            // the add's carry (none) kept: ZF and PF.
            let ends = (o.regs[1], o.regs[2], o.flags & ARITH);
            let want = (0, DATA + MEM + step * n, 0x44);
            if ends != want {
                bad.push(format!("{who}: ecx, edx, flags {ends:x?}, want {want:x?}"));
            }
            let regs = if wide_loop {
                (o.xmm[0], o.xmm[1], o.xmm[2])
            } else {
                (o.mmx[0] as u128, o.mmx[1] as u128, o.mmx[2] as u128)
            };
            let want = if wide_loop {
                (wide(U), wide(K), wide([sum(0), sum(1)]))
            } else {
                (U[0] as u128, K[0] as u128, sum(0) as u128)
            };
            if regs != want {
                bad.push(format!("{who}: registers {regs:x?}, want {want:x?}"));
            }
        }
        bad
    };
    for native_sse in [false, true] {
        check_target(
            &format!(
                "tc_mmx_values_loop{}",
                if native_sse { "_host" } else { "" }
            ),
            loops(),
            12,
            &Hooks {
                prep: &prep,
                oracle: &oracle,
            },
            false,
            native_sse,
            |ll| loop_shape(ll, native_sse),
        );
    }
}

/// `tc_mmx_values_loop`'s module: the XMM loop's function (the first, at 0x1000 = 4096) has
/// a primary entry, and its trips are paired there in the lowering for x86-64 and nowhere in
/// the portable one.
fn loop_shape(ll: &str, native_sse: bool) {
    let primary = "%primary = icmp eq i32 %pc_in, 4096\n";
    assert!(
        ll.contains(primary),
        "the XMM loop has no primary entry:\n{ll}"
    );
    let hinted: Vec<&str> = ll
        .split("\ndefine ")
        .skip(1)
        .filter(|f| f.contains(", !llvm.loop !6"))
        .collect();
    if native_sse {
        assert!(
            hinted.len() == 1 && hinted[0].contains(primary),
            "{} functions with paired trips, or not the primary entry's:\n{ll}",
            hinted.len()
        );
    } else {
        assert!(
            hinted.is_empty(),
            "paired trips in the portable module:\n{ll}"
        );
    }
}
