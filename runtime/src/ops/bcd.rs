//! The decimal adjusts aaa, aas, daa, das, aam and aad (Intel SDM vol. 2A, each one's
//! "Operation" pseudo-code for a 32-bit code segment): one implementation, which the interpreter
//! (interp_isa.rs), Rust mode (tc codegen misc.rs) and tc's IR (`tcir_bcd`) share.
//!
//! Where the SDM leaves a flag undefined, these define it: aaa and aas keep OF SF ZF PF; daa and
//! das keep OF; aam and aad clear CF, OF and AF (as `and al, al` would).
//!
//! AF (eflags bit 4) is not modelled: no arithmetic op sets it, so the flags word holds whatever
//! bit 4 popfd or sahf last left there. aaa, aas, daa and das read it, so after an arithmetic
//! half-carry they adjust differently from a real CPU. Each execution is noted (`note_af`).

use std::sync::atomic::{AtomicU32, Ordering};

/// `tcir_bcd`'s and `bcd_adjust`'s `op`.
pub const BCD_AAA: u32 = 0;
pub const BCD_AAS: u32 = 1;
pub const BCD_DAA: u32 = 2;
pub const BCD_DAS: u32 = 3;

const CF: u32 = 1;
const PF: u32 = 1 << 2;
const AF: u32 = 1 << 4;
const ZF: u32 = 1 << 6;
const SF: u32 = 1 << 7;
const OF: u32 = 1 << 11;

/// SF, ZF and PF from the byte `v`, the other bits of `f` kept.
fn szp(f: u32, v: u8) -> u32 {
    let mut f = f & !(SF | ZF | PF);
    if v & 0x80 != 0 {
        f |= SF;
    }
    if v == 0 {
        f |= ZF;
    }
    if v.count_ones() % 2 == 0 {
        f |= PF;
    }
    f
}

/// eax with its low 16 bits replaced by `ax`.
fn with_ax(eax: u32, ax: u16) -> u32 {
    (eax & 0xffff_0000) | ax as u32
}

/// aaa, aas, daa or das (`op`: `BCD_AAA` ..) on eax and the flags word: the new eax and flags.
/// An unknown `op` changes nothing.
pub fn bcd_adjust(op: u32, eax: u32, flags: u32) -> (u32, u32) {
    let al = eax as u8;
    let ax = eax as u16;
    let low = al & 0xf > 9 || flags & AF != 0;
    match op {
        BCD_AAA | BCD_AAS => {
            let ax = match (op, low) {
                (BCD_AAA, true) => ax.wrapping_add(0x106),
                (_, true) => ax.wrapping_sub(6).wrapping_sub(0x100),
                _ => ax,
            };
            let f = flags & !(CF | AF);
            let f = if low { f | CF | AF } else { f };
            (with_ax(eax, ax & 0xff0f), f)
        }
        BCD_DAA | BCD_DAS => {
            let old_cf = flags & CF != 0;
            let (mut v, mut cf) = (al, false);
            if low {
                let (r, c) = if op == BCD_DAA {
                    al.overflowing_add(6)
                } else {
                    al.overflowing_sub(6)
                };
                v = r;
                cf = old_cf || c;
            }
            if al > 0x99 || old_cf {
                v = if op == BCD_DAA {
                    v.wrapping_add(0x60)
                } else {
                    v.wrapping_sub(0x60)
                };
                cf = true;
            } else if op == BCD_DAA {
                // daa clears CF here even after the low digit's carry; das keeps it.
                cf = false;
            }
            let f = szp(flags & !(CF | AF), v);
            let f = f | if cf { CF } else { 0 } | if low { AF } else { 0 };
            ((eax & !0xff) | v as u32, f)
        }
        _ => (eax, flags),
    }
}

/// aam imm8: ah = al / imm8, al = al % imm8; the new eax and flags, or None for imm8 0 (#DE).
pub fn aam(eax: u32, imm: u8, flags: u32) -> Option<(u32, u32)> {
    let al = eax as u8;
    let q = al.checked_div(imm)?;
    let r = al.checked_rem(imm)?;
    let ax = (q as u16) << 8 | r as u16;
    Some((with_ax(eax, ax), szp(flags & !(CF | OF | AF), r)))
}

/// aad imm8: al = al + ah * imm8 (as a byte), ah = 0; the new eax and flags.
pub fn aad(eax: u32, imm: u8, flags: u32) -> (u32, u32) {
    let (al, ah) = (eax as u8, (eax >> 8) as u8);
    let v = al.wrapping_add(ah.wrapping_mul(imm));
    (with_ax(eax, v as u16), szp(flags & !(CF | OF | AF), v))
}

static AF_NOTES: AtomicU32 = AtomicU32::new(0);

/// The notice that `op` at guest `at` read AF, which isn't modelled (target "faked", as winapi's
/// faked registry logs): every execution up to the 64th, then every 4096th, with the count.
#[cold]
pub fn note_af(op: u32, at: u32) {
    let n = AF_NOTES.fetch_add(1, Ordering::Relaxed);
    if n < 64 || n % 4096 == 0 {
        let name = match op {
            BCD_AAA => "aaa",
            BCD_AAS => "aas",
            BCD_DAA => "daa",
            BCD_DAS => "das",
            _ => "bcd",
        };
        log::warn!(
            target: "faked",
            "differs cpu: {name} at {at:#x} reads AF, which is not modelled (eflags bit 4 as \
             last popped; wrong after an arithmetic half-carry); execution {}",
            n.wrapping_add(1)
        );
    }
}

/// The executions `note_af` has seen.
pub fn af_notes() -> u32 {
    AF_NOTES.load(Ordering::Relaxed)
}

/// aaa, aas, daa, das as every mode runs them: the notice, then `bcd_adjust`.
pub fn bcd(op: u32, eax: u32, flags: u32, at: u32) -> (u32, u32) {
    note_af(op, at);
    bcd_adjust(op, eax, flags)
}

/// tc IR's aaa, aas, daa, das (jit ir::Op::Bcd): `bcd`, the new eax in the low half of the
/// result, the flags in the high.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_bcd(op: u32, eax: u32, flags: u32, at: u32) -> u64 {
    let (eax, flags) = bcd(op, eax, flags, at);
    (flags as u64) << 32 | eax as u64
}
