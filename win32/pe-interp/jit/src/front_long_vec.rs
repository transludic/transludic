//! The SSE, SSE2, SSE3 and MMX instructions of the 64-bit pipeline's front end (front_long.rs;
//! ticket 2853). A packed operation is written once, on vectors of the operand's width: 128
//! bits for the XMM registers, 64 for the MMX ones, whose lane-wise results are the same
//! (Intel SDM vol. 2). Each is LLVM's own vector operation where that is what the processor
//! does, and is spelled out where it isn't: min and max of a NaN or two zeros (the second
//! operand), shift counts past the lane, conversions out of range (`Op::ToInt`), NaN results
//! (`Op::Sse`). tests_long_gen.rs runs every form against the host processor.

use super::*;

/// The register operand's width: XMM or MMX. None for any other operand.
fn width(i: &Instruction, n: u32) -> Option<u32> {
    if i.op_kind(n) != OpKind::Register {
        return None;
    }
    let r = i.op_register(n);
    if r.is_xmm() && r.number() < 16 {
        Some(128)
    } else if r.is_mm() {
        Some(64)
    } else {
        None
    }
}

impl B {
    /// The same bits as type `t`.
    fn bits(&mut self, t: Ty, v: V) -> V {
        if self.ty(v) == t {
            v
        } else {
            self.cast(Cast::Bits, t, v)
        }
    }

    /// A packed operand as `w` bits of `lane`s: a register of that width, or memory of the
    /// operand's own size, zero-extended.
    fn vrd(&mut self, i: &Instruction, n: u32, w: u32, lane: Ty) -> R<V> {
        let t = Ty::vec(lane, w / lane.bits());
        let v = match i.op_kind(n) {
            OpKind::Register => {
                if width(i, n) != Some(w) {
                    return Err("operand kind");
                }
                let k = i.op_register(n).number() as u8;
                self.op(if w == 128 { Op::Xmm(k) } else { Op::Mm(k) })
            }
            OpKind::Memory => {
                let mt = match i.memory_size().size() as u32 {
                    s @ (2 | 4 | 8 | 16) if s * 8 <= w => Ty::int(s),
                    _ => return Err("operand size"),
                };
                let a = self.ea(i)?;
                let v = self.op(Op::Load(mt, a));
                self.zx(Ty::int(w / 8), v)
            }
            _ => return Err("operand kind"),
        };
        Ok(self.bits(t, v))
    }

    /// Set the XMM or MMX register operand 0.
    fn vset(&mut self, i: &Instruction, v: V) -> R<()> {
        let k = i.op_register(0).number() as u8;
        match width(i, 0) {
            Some(128) if self.ty(v).bits() == 128 => {
                let v = self.bits(Ty::I128, v);
                self.op(Op::SetXmm(k, v));
            }
            Some(64) if self.ty(v).bits() == 64 => {
                let v = self.bits(Ty::I64, v);
                self.op(Op::SetMm(k, v));
            }
            _ => return Err("operand kind"),
        }
        Ok(())
    }

    /// A scalar float operand: an XMM register's low lane, or memory.
    fn frd(&mut self, i: &Instruction, n: u32, double: bool) -> R<V> {
        let (it, ft) = if double {
            (Ty::I64, Ty::F64)
        } else {
            (Ty::I32, Ty::F32)
        };
        if i.op_kind(n) == OpKind::Memory {
            let a = self.ea(i)?;
            let v = self.op(Op::Load(it, a));
            return Ok(self.cast(Cast::Bits, ft, v));
        }
        let x = self.vrd(i, n, 128, ft)?;
        Ok(self.op(Op::Extract(x, 0)))
    }

    /// Set the low lane of the XMM register operand 0, a lane as wide as the value; the rest
    /// stays.
    fn fset(&mut self, i: &Instruction, v: V) -> R<()> {
        let x = self.vrd(i, 0, 128, self.ty(v))?;
        let x = self.op(Op::Insert(x, v, 0));
        self.vset(i, x)
    }

    /// Lanes picked out of a's (0..) and b's (after them).
    fn shuffle(&mut self, a: V, b: V, lanes: impl IntoIterator<Item = u8>) -> V {
        self.op(Op::Shuffle(a, b, lanes.into_iter().collect()))
    }

    /// Every lane compared, as all-ones or zero lanes of `t`.
    fn mask(&mut self, cc: Cc, t: Ty, a: V, b: V) -> V {
        let c = self.cmp(cc, a, b);
        self.cast(Cast::Sext, t, c)
    }

    /// psll, psrl, psra by a constant or by the count operand's low 64 bits: a count of the
    /// lane's width or more gives zeros, or copies of the sign.
    fn vshift(&mut self, i: &Instruction, w: u32, lane: Ty, o: Bin) -> R<V> {
        let a = self.vrd(i, 0, w, lane)?;
        let (t, bits) = (self.ty(a), lane.bits() as u64);
        let arith = o == Bin::Ashr;
        if i.op_kind(1) == OpKind::Immediate8 {
            let n = i.immediate8() as u64;
            if n >= bits && !arith {
                return Ok(self.c(t, 0));
            }
            let n = self.c(t, n.min(bits - 1) as u128);
            return Ok(self.bin(o, a, n));
        }
        let mut n = self.vrd(i, 1, w, Ty::I64)?;
        if w == 128 {
            n = self.op(Op::Extract(n, 0));
        }
        let limit = self.c(Ty::I64, bits as u128);
        let fits = self.cmp(Cc::Ult, n, limit);
        if arith {
            let most = self.c(Ty::I64, bits as u128 - 1);
            n = self.sel(fits, n, most);
        }
        // The count in every lane.
        let mut n = self.zx(lane, n);
        if t.lanes() > 1 {
            let z = self.c(t, 0);
            let one = self.op(Op::Insert(z, n, 0));
            n = self.shuffle(one, one, (0..t.lanes()).map(|_| 0));
        }
        let v = self.bin(o, a, n);
        if arith {
            return Ok(v);
        }
        // (LLVM leaves a shift by the width or more open; the select doesn't look at it.)
        let z = self.c(t, 0);
        Ok(self.sel(fits, v, z))
    }

    /// The lanes of a then b, each clamped to the signed or unsigned range of a lane half as
    /// wide, as such lanes (packsswb, packssdw, packuswb).
    fn vpack(&mut self, a: V, b: V, signed: bool) -> V {
        let n = self.ty(a).lanes();
        let half = Ty::int(self.ty(a).lane().bits() / 16);
        let all = self.shuffle(a, b, 0..2 * n as u8);
        let t = self.ty(all);
        let top = 1u128 << (half.bits() - 1);
        let (min, max) = if signed {
            (top.wrapping_neg(), top - 1)
        } else {
            (0, 2 * top - 1)
        };
        let (min, max) = (self.c(t, min), self.c(t, max));
        let c = self.cmp(Cc::Slt, all, max);
        let v = self.sel(c, all, max);
        let c = self.cmp(Cc::Sgt, v, min);
        let v = self.sel(c, v, min);
        self.cast(Cast::Trunc, t.with(half), v)
    }

    /// The packed instructions of (destination, source), or of the source alone; None for any
    /// other. The immediate forms' second operand is read for its register or memory.
    fn packed(&mut self, i: &Instruction, w: u32) -> R<Option<V>> {
        use Mnemonic::*;
        let m = i.mnemonic();
        // The two operands as lanes of a type.
        let two = |b: &mut B, lane: Ty| -> R<(V, V)> {
            Ok((b.vrd(i, 0, w, lane)?, b.vrd(i, 1, w, lane)?))
        };
        // Bits and lanes for which one LLVM operation is the instruction.
        let plain = match m {
            Pxor | Xorps | Xorpd => Some((Bin::Xor, Ty::I64)),
            Pand | Andps | Andpd => Some((Bin::And, Ty::I64)),
            Por | Orps | Orpd => Some((Bin::Or, Ty::I64)),
            Paddb => Some((Bin::Add, Ty::I8)),
            Paddw => Some((Bin::Add, Ty::I16)),
            Paddd => Some((Bin::Add, Ty::I32)),
            Paddq => Some((Bin::Add, Ty::I64)),
            Psubb => Some((Bin::Sub, Ty::I8)),
            Psubw => Some((Bin::Sub, Ty::I16)),
            Psubd => Some((Bin::Sub, Ty::I32)),
            Psubq => Some((Bin::Sub, Ty::I64)),
            Pmullw => Some((Bin::Mul, Ty::I16)),
            Paddsb => Some((Bin::AddSatS, Ty::I8)),
            Paddsw => Some((Bin::AddSatS, Ty::I16)),
            Paddusb => Some((Bin::AddSatU, Ty::I8)),
            Paddusw => Some((Bin::AddSatU, Ty::I16)),
            Psubsb => Some((Bin::SubSatS, Ty::I8)),
            Psubsw => Some((Bin::SubSatS, Ty::I16)),
            Psubusb => Some((Bin::SubSatU, Ty::I8)),
            Psubusw => Some((Bin::SubSatU, Ty::I16)),
            _ => None,
        };
        if let Some((o, lane)) = plain {
            let (a, b) = two(self, lane)?;
            return Ok(Some(self.bin(o, a, b)));
        }
        let (f32x4, f64x2) = (Ty::F32, Ty::F64);
        Ok(Some(match m {
            Pandn | Andnps | Andnpd => {
                let (a, b) = two(self, Ty::I64)?;
                let na = self.not(a);
                self.bin(Bin::And, na, b)
            }
            Addps | Subps | Mulps | Divps | Addpd | Subpd | Mulpd | Divpd => {
                let o = match m {
                    Addps | Addpd => SseOp::Add,
                    Subps | Subpd => SseOp::Sub,
                    Mulps | Mulpd => SseOp::Mul,
                    _ => SseOp::Div,
                };
                let single = matches!(m, Addps | Subps | Mulps | Divps);
                let (a, b) = two(self, if single { f32x4 } else { f64x2 })?;
                self.op(Op::Sse(o, a, b))
            }
            Sqrtps | Sqrtpd => {
                let b = self.vrd(i, 1, w, if m == Sqrtps { f32x4 } else { f64x2 })?;
                self.op(Op::Sse(SseOp::Sqrt, b, b))
            }
            // The second operand when unordered or both zero (SDM MINPS).
            Minps | Minpd | Maxps | Maxpd => {
                let single = matches!(m, Minps | Maxps);
                let (a, b) = two(self, if single { f32x4 } else { f64x2 })?;
                let min = matches!(m, Minps | Minpd);
                let c = self.cmp(if min { Cc::FOlt } else { Cc::FOgt }, a, b);
                self.sel(c, a, b)
            }
            // Of the neighbours in each operand, the lower lane first.
            Haddps | Hsubps | Haddpd | Hsubpd => {
                let single = matches!(m, Haddps | Hsubps);
                let (a, b) = two(self, if single { f32x4 } else { f64x2 })?;
                let n = self.ty(a).lanes() as u8;
                let x = self.shuffle(a, b, (0..n).map(|k| 2 * k));
                let y = self.shuffle(a, b, (0..n).map(|k| 2 * k + 1));
                let add = matches!(m, Haddps | Haddpd);
                let o = if add { SseOp::Add } else { SseOp::Sub };
                self.op(Op::Sse(o, x, y))
            }
            // Subtracted in the even lanes, added in the odd ones.
            Addsubps | Addsubpd => {
                let (a, b) = two(self, if m == Addsubps { f32x4 } else { f64x2 })?;
                let n = self.ty(a).lanes() as u8;
                let sub = self.op(Op::Sse(SseOp::Sub, a, b));
                let add = self.op(Op::Sse(SseOp::Add, a, b));
                self.shuffle(sub, add, (0..n).map(|k| k + (k & 1) * n))
            }
            Cmpps | Cmppd => {
                let single = m == Cmpps;
                let (a, b) = two(self, if single { f32x4 } else { f64x2 })?;
                let t = if single { Ty::I32 } else { Ty::I64 };
                let t = self.ty(a).with(t);
                self.mask(predicate(i), t, a, b)
            }
            Cvtps2pd => {
                let b = self.vrd(i, 1, w, f32x4)?;
                let b = self.shuffle(b, b, 0..2);
                self.op(Op::SseCvt(b))
            }
            Cvtpd2ps => {
                let b = self.vrd(i, 1, w, f64x2)?;
                let v = self.op(Op::SseCvt(b));
                self.low_half(v)
            }
            Cvtdq2ps => {
                let b = self.vrd(i, 1, w, Ty::I32)?;
                self.cast(Cast::SiToFp, Ty::vec(Ty::F32, 4), b)
            }
            Cvtdq2pd => {
                let b = self.vrd(i, 1, w, Ty::I32)?;
                let b = self.shuffle(b, b, 0..2);
                self.cast(Cast::SiToFp, Ty::vec(Ty::F64, 2), b)
            }
            Cvtps2dq | Cvttps2dq => {
                let b = self.vrd(i, 1, w, f32x4)?;
                self.op(Op::ToInt(m == Cvtps2dq, Ty::vec(Ty::I32, 4), b))
            }
            Cvtpd2dq | Cvttpd2dq => {
                let b = self.vrd(i, 1, w, f64x2)?;
                let v = self.op(Op::ToInt(m == Cvtpd2dq, Ty::vec(Ty::I32, 2), b));
                self.low_half(v)
            }
            Rcpps | Rsqrtps => {
                let mut v = self.vrd(i, 1, w, Ty::I32)?;
                for k in 0..4 {
                    let x = self.op(Op::Extract(v, k));
                    let x = self.approx(m == Rcpps, x);
                    v = self.op(Op::Insert(v, x, k));
                }
                v
            }
            Movsldup | Movshdup => {
                let b = self.vrd(i, 1, w, Ty::I32)?;
                let odd = (m == Movshdup) as u8;
                self.shuffle(b, b, [odd, odd, 2 + odd, 2 + odd])
            }
            // The products' upper halves.
            Pmulhw | Pmulhuw => {
                let (a, b) = two(self, Ty::I16)?;
                let p = self.wide(m == Pmulhw, a, b, Bin::Mul);
                let (t, c) = (self.ty(a), self.c(self.ty(p), 16));
                let p = self.bin(Bin::Lshr, p, c);
                self.cast(Cast::Trunc, t, p)
            }
            // The even dwords' full products.
            Pmuludq => {
                let (a, b) = two(self, Ty::I64)?;
                let low = self.c(self.ty(a), 0xffff_ffff);
                let (a, b) = (self.bin(Bin::And, a, low), self.bin(Bin::And, b, low));
                self.bin(Bin::Mul, a, b)
            }
            Pmaddwd => {
                let (a, b) = two(self, Ty::I16)?;
                let p = self.wide(true, a, b, Bin::Mul);
                let n = self.ty(p).lanes() as u8 / 2;
                let x = self.shuffle(p, p, (0..n).map(|k| 2 * k));
                let y = self.shuffle(p, p, (0..n).map(|k| 2 * k + 1));
                self.bin(Bin::Add, x, y)
            }
            // The average, rounded up.
            Pavgb | Pavgw => {
                let (a, b) = two(self, if m == Pavgb { Ty::I8 } else { Ty::I16 })?;
                let s = self.wide(false, a, b, Bin::Add);
                let one = self.c(self.ty(s), 1);
                let s = self.bin(Bin::Add, s, one);
                let s = self.bin(Bin::Lshr, s, one);
                self.cast(Cast::Trunc, self.ty(a), s)
            }
            Pminub | Pmaxub | Pminsw | Pmaxsw => {
                let (lane, cc) = match m {
                    Pminub => (Ty::I8, Cc::Ult),
                    Pmaxub => (Ty::I8, Cc::Ugt),
                    Pminsw => (Ty::I16, Cc::Slt),
                    _ => (Ty::I16, Cc::Sgt),
                };
                let (a, b) = two(self, lane)?;
                let c = self.cmp(cc, a, b);
                self.sel(c, a, b)
            }
            // The byte differences' sizes, summed within each qword: neighbours added at
            // twice the width, three times.
            Psadbw => {
                let (a, b) = two(self, Ty::I8)?;
                let x = self.bin(Bin::SubSatU, a, b);
                let y = self.bin(Bin::SubSatU, b, a);
                let mut v = self.bin(Bin::Or, x, y);
                for lane in [Ty::I16, Ty::I32, Ty::I64] {
                    let t = Ty::vec(lane, w / lane.bits());
                    let half = lane.bits() / 2;
                    v = self.bits(t, v);
                    let (low, sh) = (self.c(t, (1 << half) - 1), self.c(t, half as u128));
                    let x = self.bin(Bin::And, v, low);
                    let y = self.bin(Bin::Lshr, v, sh);
                    v = self.bin(Bin::Add, x, y);
                }
                v
            }
            Pcmpeqb | Pcmpeqw | Pcmpeqd | Pcmpgtb | Pcmpgtw | Pcmpgtd => {
                let lane = match m {
                    Pcmpeqb | Pcmpgtb => Ty::I8,
                    Pcmpeqw | Pcmpgtw => Ty::I16,
                    _ => Ty::I32,
                };
                let (a, b) = two(self, lane)?;
                let eq = matches!(m, Pcmpeqb | Pcmpeqw | Pcmpeqd);
                self.mask(if eq { Cc::Eq } else { Cc::Sgt }, self.ty(a), a, b)
            }
            Packsswb | Packuswb | Packssdw => {
                let (a, b) = two(self, if m == Packssdw { Ty::I32 } else { Ty::I16 })?;
                self.vpack(a, b, m != Packuswb)
            }
            // The low or high halves' lanes, alternating.
            Punpcklbw | Punpcklwd | Punpckldq | Punpcklqdq | Punpckhbw | Punpckhwd | Punpckhdq
            | Punpckhqdq | Unpcklps | Unpcklpd | Unpckhps | Unpckhpd => {
                let lane = match m {
                    Punpcklbw | Punpckhbw => Ty::I8,
                    Punpcklwd | Punpckhwd => Ty::I16,
                    Punpckldq | Punpckhdq | Unpcklps | Unpckhps => Ty::I32,
                    _ => Ty::I64,
                };
                let high = matches!(
                    m,
                    Punpckhbw | Punpckhwd | Punpckhdq | Punpckhqdq | Unpckhps | Unpckhpd
                );
                let (a, b) = two(self, lane)?;
                let n = self.ty(a).lanes() as u8;
                let from = if high { n / 2 } else { 0 };
                self.shuffle(a, b, (0..n).map(|k| from + k / 2 + (k & 1) * n))
            }
            Pshufd => {
                let b = self.vrd(i, 1, w, Ty::I32)?;
                let s = i.immediate8();
                self.shuffle(b, b, (0..4).map(|k| s >> (2 * k) & 3))
            }
            // The other half's words stay.
            Pshuflw | Pshufhw => {
                let b = self.vrd(i, 1, w, Ty::I16)?;
                let s = i.immediate8();
                let from = if m == Pshufhw { 4 } else { 0 };
                let lane = |k: u8| {
                    if (from..from + 4).contains(&k) {
                        from + (s >> (2 * (k - from)) & 3)
                    } else {
                        k
                    }
                };
                self.shuffle(b, b, (0..8).map(lane))
            }
            Shufps => {
                let (a, b) = two(self, Ty::I32)?;
                let s = i.immediate8();
                self.shuffle(a, b, (0..4).map(|k| (s >> (2 * k) & 3) + k / 2 * 4))
            }
            Shufpd => {
                let (a, b) = two(self, Ty::I64)?;
                let s = i.immediate8();
                self.shuffle(a, b, [s & 1, 2 + (s >> 1 & 1)])
            }
            Pslldq | Psrldq => {
                let a = self.vrd(i, 0, w, Ty::I8)?;
                let z = self.c(self.ty(a), 0);
                let n = i.immediate8().min(16);
                let left = m == Pslldq;
                self.shuffle(
                    a,
                    z,
                    (0..16).map(|k| match left {
                        true if k >= n => k - n,
                        false if k + n < 16 => k + n,
                        _ => 16,
                    }),
                )
            }
            Psllw => self.vshift(i, w, Ty::I16, Bin::Shl)?,
            Pslld => self.vshift(i, w, Ty::I32, Bin::Shl)?,
            Psllq => self.vshift(i, w, Ty::I64, Bin::Shl)?,
            Psrlw => self.vshift(i, w, Ty::I16, Bin::Lshr)?,
            Psrld => self.vshift(i, w, Ty::I32, Bin::Lshr)?,
            Psrlq => self.vshift(i, w, Ty::I64, Bin::Lshr)?,
            Psraw => self.vshift(i, w, Ty::I16, Bin::Ashr)?,
            Psrad => self.vshift(i, w, Ty::I32, Bin::Ashr)?,
            Pinsrw => {
                let a = self.vrd(i, 0, w, Ty::I16)?;
                let v = self.rd(i, 1)?;
                let v = self.zx(Ty::I16, v);
                let k = i.immediate8() & (self.ty(a).lanes() as u8 - 1);
                self.op(Op::Insert(a, v, k))
            }
            _ => return Ok(None),
        }))
    }

    /// A 64-bit vector as the low half of 128 bits, the rest zero.
    fn low_half(&mut self, v: V) -> V {
        let v = self.bits(Ty::I64, v);
        self.zx(Ty::I128, v)
    }

    /// The lanes extended to twice their width, and the operation there.
    fn wide(&mut self, signed: bool, a: V, b: V, o: Bin) -> V {
        let t = self.ty(a);
        let t = t.with(Ty::int(t.lane().bits() / 4));
        let c = if signed { Cast::Sext } else { Cast::Zext };
        let (a, b) = (self.cast(c, t, a), self.cast(c, t, b));
        self.bin(o, a, b)
    }

    /// rcpss, rsqrtss of a single's bits: the processor's tables, in the runtime.
    fn approx(&mut self, rcp: bool, x: V) -> V {
        let f = if rcp { "tcir_rcpss" } else { "tcir_rsqrtss" };
        self.call(f, false, vec![x], Some(Ty::I32))
    }

    /// The SSE and MMX instructions; false for any other.
    pub(super) fn vector(&mut self, i: &Instruction) -> R<bool> {
        use Mnemonic::*;
        let m = i.mnemonic();
        if let Some(w) = width(i, 0) {
            if let Some(v) = self.packed(i, w)? {
                self.vset(i, v)?;
                return Ok(true);
            }
        }
        let to_x = width(i, 0) == Some(128);
        let double = matches!(
            m,
            Movsd
                | Addsd
                | Subsd
                | Mulsd
                | Divsd
                | Minsd
                | Maxsd
                | Sqrtsd
                | Cvtsi2sd
                | Cvttsd2si
                | Cvtsd2si
                | Cvtsd2ss
                | Ucomisd
                | Comisd
                | Cmpsd
        );
        match m {
            // Scalar moves: register to register merges the low lane, a load clears the rest.
            Movss | Movsd => {
                let from_x = width(i, 1) == Some(128);
                if to_x && !from_x {
                    let v = self.vrd(i, 1, 128, Ty::I64)?;
                    self.vset(i, v)?;
                } else if from_x {
                    let v = self.vrd(i, 1, 128, if double { Ty::I64 } else { Ty::I32 })?;
                    let v = self.op(Op::Extract(v, 0));
                    if to_x {
                        self.fset(i, v)?;
                    } else {
                        self.wr(i, 0, v)?;
                    }
                } else {
                    // movsd, the string instruction.
                    return Ok(false);
                }
            }
            // 128-bit moves; the non-temporal stores are plain ones.
            Movaps | Movups | Movapd | Movupd | Movdqa | Movdqu | Movntps | Movntpd | Movntdq => {
                let v = self.vrd(i, 1, 128, Ty::I64)?;
                if to_x {
                    self.vset(i, v)?;
                } else {
                    let v = self.bits(Ty::I128, v);
                    self.wr(i, 0, v)?;
                }
            }
            // movd, movq between XMM or MMX and general registers or memory: zero-extended
            // into the register.
            Movd | Movq => {
                let from = width(i, 1);
                let v = match from {
                    Some(w) => {
                        let v = self.vrd(i, 1, w, Ty::I64)?;
                        if w == 128 {
                            self.op(Op::Extract(v, 0))
                        } else {
                            v
                        }
                    }
                    None => self.rd(i, 1)?,
                };
                match width(i, 0) {
                    Some(w) => {
                        let v = self.zx(Ty::int(w / 8), v);
                        self.vset(i, v)?;
                    }
                    None if from.is_none() => return Err("operand kind"),
                    None => {
                        let v = self.zx(int(size(i, 0)?)?, v);
                        self.wr(i, 0, v)?;
                    }
                }
            }
            Addss | Addsd | Subss | Subsd | Mulss | Mulsd | Divss | Divsd => {
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let o = match m {
                    Addss | Addsd => SseOp::Add,
                    Subss | Subsd => SseOp::Sub,
                    Mulss | Mulsd => SseOp::Mul,
                    _ => SseOp::Div,
                };
                let v = self.op(Op::Sse(o, a, b));
                self.fset(i, v)?;
            }
            // min, max: the second operand when unordered or both zero (SDM MINSS).
            Minss | Minsd | Maxss | Maxsd => {
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let cc = if matches!(m, Minss | Minsd) {
                    Cc::FOlt
                } else {
                    Cc::FOgt
                };
                let c = self.cmp(cc, a, b);
                let v = self.sel(c, a, b);
                self.fset(i, v)?;
            }
            Sqrtss | Sqrtsd => {
                let b = self.frd(i, 1, double)?;
                let v = self.op(Op::Sse(SseOp::Sqrt, b, b));
                self.fset(i, v)?;
            }
            Rcpss | Rsqrtss => {
                let x = self.frd(i, 1, false)?;
                let x = self.bits(Ty::I32, x);
                let v = self.approx(m == Rcpss, x);
                self.fset(i, v)?;
            }
            Cvtsi2ss | Cvtsi2sd => {
                let v = self.rd(i, 1)?;
                if !matches!(self.ty(v), Ty::I32 | Ty::I64) {
                    return Err("operand size");
                }
                let ft = if double { Ty::F64 } else { Ty::F32 };
                let f = self.cast(Cast::SiToFp, ft, v);
                self.fset(i, f)?;
            }
            Cvttss2si | Cvttsd2si | Cvtss2si | Cvtsd2si => {
                let round = matches!(m, Cvtss2si | Cvtsd2si);
                let v = self.frd(i, 1, double)?;
                let v = self.op(Op::ToInt(round, int(size(i, 0)?)?, v));
                self.wr(i, 0, v)?;
            }
            Cvtss2sd | Cvtsd2ss => {
                let v = self.frd(i, 1, double)?;
                let v = self.op(Op::SseCvt(v));
                self.fset(i, v)?;
            }
            // ZF, PF, CF: all set when unordered, else ZF for equal, CF for less; OF and SF
            // clear (SDM UCOMISS).
            Ucomiss | Ucomisd | Comiss | Comisd => {
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let z = self.cmp(Cc::FUeq, a, b);
                let p = self.cmp(Cc::FUno, a, b);
                let c = self.cmp(Cc::FUlt, a, b);
                self.setf(Flag::ZF, z);
                self.setf(Flag::PF, p);
                self.setf(Flag::CF, c);
                let no = self.c(Ty::I1, 0);
                self.setf(Flag::OF, no);
                self.setf(Flag::SF, no);
            }
            // cmpss, cmpsd with a predicate: an all-ones or zero mask in the low lane.
            Cmpss | Cmpsd => {
                if !to_x {
                    // cmpsd, the string instruction.
                    return Ok(false);
                }
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let t = if double { Ty::I64 } else { Ty::I32 };
                let v = self.mask(predicate(i), t, a, b);
                self.fset(i, v)?;
            }
            Pextrw | Movmskps | Movmskpd | Pmovmskb => {
                let (OpKind::Register, Some(w)) = (i.op_kind(0), width(i, 1)) else {
                    return Err("operand kind");
                };
                let lane = match m {
                    Pextrw => Ty::I16,
                    Movmskps => Ty::I32,
                    Movmskpd => Ty::I64,
                    _ => Ty::I8,
                };
                let b = self.vrd(i, 1, w, lane)?;
                let v = if m == Pextrw {
                    let k = i.immediate8() & (self.ty(b).lanes() as u8 - 1);
                    self.op(Op::Extract(b, k))
                } else {
                    self.op(Op::Mask(b))
                };
                let v = self.zx(int(size(i, 0)?)?, v);
                self.wr(i, 0, v)?;
            }
            // Moves of one 64-bit half: to memory a store; between registers and from memory
            // they replace the destination's low or high half.
            Movhps | Movhpd | Movlps | Movlpd | Movhlps | Movlhps | Movddup => {
                let high = matches!(m, Movhps | Movhpd) as u8;
                let s = self.vrd(i, 1, 128, Ty::I64)?;
                if !to_x {
                    let v = self.op(Op::Extract(s, high));
                    self.wr(i, 0, v)?;
                    return Ok(true);
                }
                // (destination's lanes 0 and 1, source's 2 and 3)
                let d = self.vrd(i, 0, 128, Ty::I64)?;
                let v = self.shuffle(
                    d,
                    s,
                    match m {
                        Movhps | Movhpd | Movlhps => [0, 2],
                        Movlps | Movlpd => [2, 1],
                        Movhlps => [3, 1],
                        _ => [2, 2],
                    },
                );
                self.vset(i, v)?;
            }
            // MXCSR: round to nearest with every exception masked is all that is modelled
            // (Rust mode's too); the runtime reports another value loaded.
            Stmxcsr => {
                let v = self.c(Ty::I32, 0x1f80);
                self.wr(i, 0, v)?;
            }
            Ldmxcsr => {
                let v = self.rd(i, 0)?;
                self.call("tcir_ldmxcsr", false, vec![v], None);
            }
            // The MMX registers are kept apart from the x87 stack, whose tags it clears.
            Emms => {}
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// cmpps and the like: the immediate's low three bits (more count only with VEX).
fn predicate(i: &Instruction) -> Cc {
    match i.immediate8() & 7 {
        0 => Cc::FOeq,
        1 => Cc::FOlt,
        2 => Cc::FOle,
        3 => Cc::FUno,
        4 => Cc::FUne,
        5 => Cc::FUge,
        6 => Cc::FUgt,
        _ => Cc::FOrd,
    }
}
