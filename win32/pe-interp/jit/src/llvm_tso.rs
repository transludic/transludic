//! ARM64 / Wasm32 software TSO IR lowering (`#2847`).
//!
//! Translates escaped guest memory accesses into TSO-ordered LLVM IR while keeping:
//! - Layer 1 (zero ST overhead): `@tcir_parallel == 0` stays plain `load`/`store`. Call-free and
//!   self-recursive functions split into a tiny `@tr_X` dispatcher (`@tr_X_st` untouched serial
//!   body vs `@tr_X_tso` unconditional TSO body); functions that may reach `CreateThread` keep a
//!   `%tso_flag` reloaded after every call so a lazy `0 -> 1` transition takes effect immediately.
//! - Layer 2 (thread-private exemptions): promoted allocas, non-escaping frame slots
//!   (`Frame::hides`), provably immutable `.rdata`/`.text` loads (`!invariant.load !{}`), local
//!   CPU state `%st`, and strict self-only TEB fields (`fs:[0x0/0x18/0x24/0x34]`) remain plain
//!   loads/stores even under `@tcir_parallel == 1`.
//! - Layer 3 (fast ordered escaped accesses):
//!   - `i8`: direct `load atomic i8 ... acquire, align 1` (`ldapurb`) / `store atomic i8 ...
//!     release, align 1` (`stlurb`) — zero branch.
//!   - Statically aligned `i16`/`i32`/`i64`: direct `load atomic ... acquire, align N` (`ldapur`)
//!     / `store atomic ... release, align N` (`stlur`) — zero branch, NEVER `align 1` atomics
//!     (LLVM lowers unaligned atomics to `___atomic_load`/`___atomic_store`).
//!   - Statically unaligned constant `i16`/`i32`/`i64`: direct plain `load align 1` +
//!     `fence acquire` / `fence release` + plain `store align 1` — zero `SIGBUS`, zero branch.
//!   - Unknown-alignment `i16`/`i32`/`i64`: fast/cold diamond (`(addr & (N - 1)) == 0`,
//!     `!prof !5`) -> aligned atomic `align N` on fast path, plain `align 1` + fence on cold path.
//!   - 128-bit SIMD: plain `<4 x i32>` + `fence acquire` / `fence release`.

use super::*;

/// Per-function TSO lowering mode.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum TsoMode {
    /// Hardware TSO (x86-64) or leaf/self-recursive serial clone `@tr_X_st`: emit plain
    /// loads/stores with no `@tcir_parallel` checks.
    #[default]
    Off,
    /// Serial clone `@tr_X_st` of a function that may call out to code capable of calling
    /// `CreateThread`: every guest memory access is plain `load`/`store` (zero ST overhead),
    /// and after each non-leaf call or attention poll it checks `@tcir_parallel`; if `0 -> 1`
    /// happened during the call it immediately OSRs into `@tm_X` (TSO-ordered) before executing
    /// any further guest memory access.
    SerialOsr,
    /// Parallel clone `@tr_X_tso` (caller already checked `@tcir_parallel != 0`): emit ordered
    /// accesses directly for all non-exempt escaped ops with zero `@tcir_parallel` checks inside.
    Always,
    /// Dynamic `@tcir_parallel` guard via `%tso_flag` (initialized at entry and reloaded after
    /// every call/side-effect that could spawn a guest thread). Used for middle entries `@tm_X`
    /// and functions ineligible for ST/TSO splitting.
    Dynamic,
}

/// Static alignment proof result for a guest address relative to an access of `size` bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum StaticAlign {
    Aligned,
    Unaligned,
    Unknown,
}

/// Whether executing `r` can call out to another function or runtime hook that might call
/// `CreateThread` and flip `@tcir_parallel` from `0` to `1`. Leaf functions and functions whose
/// only calls are direct self-recursions return `false`.
pub(super) fn can_spawn_thread(r: &Region) -> bool {
    for b in &r.blocks {
        for op in &b.ops {
            match op {
                Op::Ext { .. } | Op::Fallback { .. } | Op::Dos { .. } | Op::DivError { .. } => {
                    return true;
                }
                Op::Call(c) => {
                    if !matches!(b.ops[c.exit.pc as usize], Op::Const(pc) if pc == r.pc) {
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    false
}

/// Whether a calling region `r` can safely split into `@tr_X_st` (`TsoMode::SerialOsr`) and
/// `@tr_X_tso` (`TsoMode::Always`), transitioning via `enter_mid` into `@tm_X` if `@tcir_parallel`
/// flips `0 -> 1` during a call or attention poll.
pub(super) fn can_split_serial_osr(r: &Region, links: &Links<'_>) -> bool {
    if !links.tso
        || r.dos
        || r.split
        || vec_mask(r) != 0
        || !has_guest_mem(r)
        || r.blocks.len() > 256
    {
        return false;
    }
    let kept = |pc: u32| {
        r.entries.iter().any(|&(e, _)| e == pc)
            && links
                .narrow
                .is_none_or(|n| n.pc != r.pc || n.enter.contains(&pc))
    };
    for (bi, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::DivError { .. } | Op::Fallback { .. } | Op::Ext { .. } | Op::Dos { .. } => {
                    return false;
                }
                Op::Call(c) => {
                    if let Some(to) = c.cont {
                        let pc = r.blocks[to as usize].pc;
                        if !kept(pc) {
                            return false;
                        }
                    }
                }
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    if (e.to as usize) <= bi {
                        let pc = r.blocks[e.to as usize].pc;
                        if !kept(pc) {
                            return false;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    true
}

/// Whether `r` contains any guest memory read or write operation that might need TSO ordering.
pub(super) fn has_guest_mem(r: &Region) -> bool {
    r.blocks.iter().flat_map(|b| &b.ops).any(|op| {
        matches!(
            op,
            Op::Load { .. }
                | Op::Store { .. }
                | Op::Load64(_)
                | Op::Store64(..)
                | Op::Load128(_)
                | Op::Store128(..)
                | Op::X87(
                    X87::LoadF64(_)
                        | X87::StoreF64(_)
                        | X87::Arith(_, _, FSrc::Mem64(_))
                        | X87::Com(FSrc::Mem64(_))
                )
                | Op::CmpXchg { locked: false, .. }
                | Op::CmpXchg8 { locked: false, .. }
        )
    })
}

/// Whether an emitted TSO function body actually contains any ordered memory access or TSO fence
/// (if not, every guest access was Layer 2 thread-private and no ST/MT split is needed).
pub(super) fn contains_ordered_op(body: &str) -> bool {
    body.contains("load atomic ")
        || body.contains("store atomic ")
        || body.contains("fence acquire")
        || body.contains("fence release")
}

/// Layer 2 strict self-only TEB (`fs:`) fields:
/// - `0x00`: SEH chain (`NtTib.ExceptionList`)
/// - `0x18`: TEB self pointer (`NtTib.Self`)
/// - `0x24`: Current thread ID (`ClientId.UniqueThread`)
/// - `0x34`: Last error (`LastErrorValue`)
///
/// Explicitly does NOT exempt `TlsSlots` (`0xe10`) or arbitrary `fs:` offsets.
pub(super) fn is_private_teb_access(ops: &[Op], addr: V, size: u8) -> bool {
    if size > 4 {
        return false;
    }
    let off = match ops[addr as usize] {
        Op::LoadState(S_FS) => Some(0u32),
        Op::Bin(Bin::Add, a, b) => match (&ops[a as usize], &ops[b as usize]) {
            (Op::LoadState(S_FS), Op::Const(k)) | (Op::Const(k), Op::LoadState(S_FS)) => Some(*k),
            _ => None,
        },
        _ => None,
    };
    matches!(off, Some(0x0 | 0x18 | 0x24 | 0x34))
}

/// Known low-bit alignment `(mask, rem)` where `mask` is in `{0, 1, 3, 7}` and every runtime value
/// of `v` satisfies `(val & mask) == rem`.
fn known_mod8(ops: &[Op], v: V, depth: u8) -> (u32, u32) {
    if depth == 0 {
        return (0, 0);
    }
    match ops[v as usize] {
        Op::Const(c) => (7, c & 7),
        Op::Bin(Bin::Shl, _, s) => match ops[s as usize] {
            Op::Const(k) => match k & 31 {
                0 => (0, 0),
                1 => (1, 0),
                2 => (3, 0),
                _ => (7, 0),
            },
            _ => (0, 0),
        },
        Op::Bin(Bin::Add, a, b) => {
            let (ma, ra) = known_mod8(ops, a, depth - 1);
            let (mb, rb) = known_mod8(ops, b, depth - 1);
            let m = ma.min(mb);
            (m, ra.wrapping_add(rb) & m)
        }
        Op::Bin(Bin::Sub, a, b) => {
            let (ma, ra) = known_mod8(ops, a, depth - 1);
            let (mb, rb) = known_mod8(ops, b, depth - 1);
            let m = ma.min(mb);
            (m, ra.wrapping_sub(rb) & m)
        }
        Op::Bin(Bin::Mul, a, b) => {
            let mul_const = |c: u32| {
                if c == 0 {
                    (7, 0)
                } else {
                    let tz = c.trailing_zeros().min(3);
                    (((1u32 << tz) - 1), 0)
                }
            };
            match (&ops[a as usize], &ops[b as usize]) {
                (Op::Const(c), _) | (_, Op::Const(c)) => mul_const(*c),
                _ => (0, 0),
            }
        }
        Op::Bin(Bin::And, a, b) => {
            let combine = |c: u32, other: V| {
                // Any bit clear in `c` is guaranteed 0 in the result.
                let (mo, ro) = known_mod8(ops, other, depth - 1);
                let mut m = 0u32;
                let mut r = 0u32;
                for bit in [1u32, 2, 4] {
                    if c & bit == 0 {
                        m |= bit;
                    } else if mo & bit != 0 {
                        m |= bit;
                        r |= ro & bit;
                    } else {
                        break;
                    }
                }
                (m, r)
            };
            match (&ops[a as usize], &ops[b as usize]) {
                (Op::Const(c), _) => combine(*c, b),
                (_, Op::Const(c)) => combine(*c, a),
                _ => (0, 0),
            }
        }
        Op::Bin(Bin::Or, a, b) => {
            let combine = |c: u32, other: V| {
                let (mo, ro) = known_mod8(ops, other, depth - 1);
                let mut m = 0u32;
                let mut r = 0u32;
                for bit in [1u32, 2, 4] {
                    if c & bit != 0 {
                        m |= bit;
                        r |= bit;
                    } else if mo & bit != 0 {
                        m |= bit;
                        r |= ro & bit;
                    } else {
                        break;
                    }
                }
                (m, r)
            };
            match (&ops[a as usize], &ops[b as usize]) {
                (Op::Const(c), _) => combine(*c, b),
                (_, Op::Const(c)) => combine(*c, a),
                _ => (0, 0),
            }
        }
        _ => (0, 0),
    }
}

/// Statically prove whether `addr` is aligned, misaligned, or unknown for a `size`-byte access
/// (`size` in `{1, 2, 4, 8}`).
pub(super) fn static_align(ops: &[Op], addr: V, size: u8) -> StaticAlign {
    if size <= 1 {
        return StaticAlign::Aligned;
    }
    let need = u32::from(size) - 1;
    let (mask, rem) = known_mod8(ops, addr, 8);
    let known = mask & need;
    if (rem & known) != 0 {
        StaticAlign::Unaligned
    } else if known == need {
        StaticAlign::Aligned
    } else {
        StaticAlign::Unknown
    }
}

fn int_ty_for_size(size: u8) -> &'static str {
    match size {
        1 => "i8",
        2 => "i16",
        4 => "i32",
        8 => "i64",
        _ => unreachable!("invalid atomic width {size}"),
    }
}

impl Lx<'_> {
    /// Whether `op_idx` is a dead `ret` return-address load whose value is discarded by
    /// `leave_normal` (already proved by `prove_normal_returns` to pop `[entry_esp]` intact).
    /// Keeping it plain lets LLVM DCE it completely instead of emitting a dead `ldapr wzr`.
    fn is_dead_ret_load(&self, op_idx: usize) -> bool {
        if self.row.is_none()
            || self.r.split
            || self.is_separate_mid()
            || self.is_shared_mid()
            || !self.returns_normal()
        {
            return false;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let v = op_idx as V;
        let mut used_as_ret_pc = false;
        for (i, op) in ops.iter().enumerate() {
            if i == op_idx {
                continue;
            }
            match op {
                Op::Br(Target::Out(x)) if x.kind == EXIT_RET && x.pc == v => {
                    if x.state.contains(&v) {
                        return false;
                    }
                    used_as_ret_pc = true;
                }
                Op::BrIf(cond, Target::Out(x)) if x.kind == EXIT_RET && x.pc == v => {
                    if *cond == v || x.state.contains(&v) {
                        return false;
                    }
                    used_as_ret_pc = true;
                }
                _ => {
                    let mut used = false;
                    inputs(op, |u| {
                        if u == v {
                            used = true;
                        }
                    });
                    if used {
                        return false;
                    }
                }
            }
        }
        used_as_ret_pc
    }

    /// Layer 2 exemption check: returns true if the access at `op_idx` (address `addr`, width
    /// `size`) is thread-private or immutable and therefore stays a plain `load`/`store` even
    /// under `@tcir_parallel == 1`.
    pub(super) fn tso_exempt(&self, op_idx: usize, addr: V, size: u8, ro_tag: &str) -> bool {
        matches!(self.tso_mode, TsoMode::Off | TsoMode::SerialOsr)
            || !ro_tag.is_empty()
            || self.frame.is_hidden(op_idx)
            || is_private_teb_access(&self.r.blocks[self.bi].ops, addr, size)
            || self.is_dead_ret_load(op_idx)
    }

    /// Reload `@tcir_parallel` into `%tso_flag` after a call or runtime hook that may have
    /// spawned the first guest thread (`0 -> 1` lazy transition).
    pub(super) fn emit_tso_reload(&mut self) {
        if self.tso_mode != TsoMode::Dynamic {
            return;
        }
        let t = self.fresh("tsor");
        let load = self.shared_load(Shared::Parallel);
        let _ = writeln!(
            self.body,
            "  %{t}p = {load}\n  %{t}v = icmp ne i8 %{t}p, 0\n  store i1 %{t}v, ptr %tso_flag, align 1"
        );
    }

    /// Emit a guest memory load at `op_idx` (pointer `p` already computed in the dominating block).
    /// Produces `{dst}` of LLVM type `ty`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_guest_load(
        &mut self,
        op_idx: usize,
        addr: V,
        p: &str,
        ty: &str,
        size: u8,
        vol: &str,
        tag: &str,
        ro: &str,
        dst: &str,
    ) {
        if self.tso_exempt(op_idx, addr, size, ro) {
            let _ = writeln!(
                self.body,
                "  {dst} = load {vol}{ty}, ptr {p}, align 1, !tbaa !4{tag}{ro}"
            );
            return;
        }
        match self.tso_mode {
            TsoMode::Off | TsoMode::SerialOsr => unreachable!(),
            TsoMode::Always => {
                self.emit_ordered_load(addr, p, ty, size, vol, tag, dst);
            }
            TsoMode::Dynamic => {
                let st_blk = self.fresh("tsol_s");
                let mt_blk = self.fresh("tsol_m");
                let done_blk = self.fresh("tsol_d");
                let flag = format!("%{}", self.fresh("tsol_f"));
                let st_v = format!("{dst}_st");
                let mt_v = format!("{dst}_mt");
                let _ = writeln!(
                    self.body,
                    "  {flag} = load i1, ptr %tso_flag, align 1\n  {flag}_st = xor i1 {flag}, true\n  br i1 {flag}_st, label %{st_blk}, label %{mt_blk}, !prof !5"
                );
                self.label(st_blk.clone());
                let _ = writeln!(
                    self.body,
                    "  {st_v} = load {vol}{ty}, ptr {p}, align 1, !tbaa !4{tag}{ro}\n  br label %{done_blk}"
                );
                self.label(mt_blk);
                self.emit_ordered_load(addr, p, ty, size, vol, tag, &mt_v);
                let mt_end = self.cur.clone();
                let _ = writeln!(self.body, "  br label %{done_blk}");
                self.label(done_blk);
                let _ = writeln!(
                    self.body,
                    "  {dst} = phi {ty} [ {st_v}, %{st_blk} ], [ {mt_v}, %{mt_end} ]"
                );
            }
        }
    }

    /// Emit an unconditional Layer 3 TSO-ordered load (acquire) of `size` bytes from `p` into
    /// `{dst}` of LLVM type `ty`. Never emits `load atomic ... align 1` for `size > 1`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_ordered_load(
        &mut self,
        addr: V,
        p: &str,
        ty: &str,
        size: u8,
        vol: &str,
        tag: &str,
        dst: &str,
    ) {
        if size == 16 {
            let _ = writeln!(
                self.body,
                "  {dst} = load {vol}{ty}, ptr {p}, align 1, !tbaa !4{tag}\n  fence acquire"
            );
            return;
        }
        let int_ty = int_ty_for_size(size);
        let emit_atomic = |body: &mut String, out: &str| {
            if ty == int_ty {
                let _ = writeln!(
                    body,
                    "  {out} = load atomic {vol}{int_ty}, ptr {p} acquire, align {size}, !tbaa !4{tag}"
                );
            } else {
                let _ = writeln!(
                    body,
                    "  {out}_i = load atomic {vol}{int_ty}, ptr {p} acquire, align {size}, !tbaa !4{tag}\n  {out} = bitcast {int_ty} {out}_i to {ty}"
                );
            }
        };
        let emit_unaligned = |body: &mut String, out: &str| {
            let _ = writeln!(
                body,
                "  {out} = load {vol}{ty}, ptr {p}, align 1, !tbaa !4{tag}\n  fence acquire"
            );
        };
        match static_align(&self.r.blocks[self.bi].ops, addr, size) {
            StaticAlign::Aligned => emit_atomic(&mut self.body, dst),
            StaticAlign::Unaligned => emit_unaligned(&mut self.body, dst),
            StaticAlign::Unknown => {
                let a = self.val(addr);
                let mask = u32::from(size) - 1;
                let fast_blk = self.fresh("tsla");
                let cold_blk = self.fresh("tslu");
                let done_blk = self.fresh("tsld");
                let m = format!("%{}", self.fresh("tslm"));
                let ok = format!("%{}", self.fresh("tslk"));
                let fast_v = format!("{dst}_a");
                let cold_v = format!("{dst}_u");
                let _ = writeln!(
                    self.body,
                    "  {m} = and i32 {a}, {mask}\n  {ok} = icmp eq i32 {m}, 0\n  br i1 {ok}, label %{fast_blk}, label %{cold_blk}, !prof !5"
                );
                self.label(fast_blk.clone());
                emit_atomic(&mut self.body, &fast_v);
                let _ = writeln!(self.body, "  br label %{done_blk}");
                self.label(cold_blk.clone());
                emit_unaligned(&mut self.body, &cold_v);
                let _ = writeln!(self.body, "  br label %{done_blk}");
                self.label(done_blk);
                let _ = writeln!(
                    self.body,
                    "  {dst} = phi {ty} [ {fast_v}, %{fast_blk} ], [ {cold_v}, %{cold_blk} ]"
                );
            }
        }
    }

    /// Emit a guest memory store at `op_idx` (pointer `p` already computed in the dominating block).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_guest_store(
        &mut self,
        op_idx: usize,
        addr: V,
        p: &str,
        ty: &str,
        val: &str,
        size: u8,
        vol: &str,
        tag: &str,
    ) {
        if self.tso_exempt(op_idx, addr, size, "") {
            let _ = writeln!(
                self.body,
                "  store {vol}{ty} {val}, ptr {p}, align 1, !tbaa !4{tag}"
            );
            return;
        }
        match self.tso_mode {
            TsoMode::Off | TsoMode::SerialOsr => unreachable!(),
            TsoMode::Always => {
                self.emit_ordered_store(addr, p, ty, val, size, vol, tag);
            }
            TsoMode::Dynamic => {
                let st_blk = self.fresh("tsos_s");
                let mt_blk = self.fresh("tsos_m");
                let done_blk = self.fresh("tsos_d");
                let flag = format!("%{}", self.fresh("tsos_f"));
                let _ = writeln!(
                    self.body,
                    "  {flag} = load i1, ptr %tso_flag, align 1\n  {flag}_st = xor i1 {flag}, true\n  br i1 {flag}_st, label %{st_blk}, label %{mt_blk}, !prof !5"
                );
                self.label(st_blk);
                let _ = writeln!(
                    self.body,
                    "  store {vol}{ty} {val}, ptr {p}, align 1, !tbaa !4{tag}\n  br label %{done_blk}"
                );
                self.label(mt_blk);
                self.emit_ordered_store(addr, p, ty, val, size, vol, tag);
                let _ = writeln!(self.body, "  br label %{done_blk}");
                self.label(done_blk);
            }
        }
    }

    /// Emit an unconditional Layer 3 TSO-ordered store (release) of `val` (`ty`, `size` bytes)
    /// to `p`. Never emits `store atomic ... align 1` for `size > 1`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_ordered_store(
        &mut self,
        addr: V,
        p: &str,
        ty: &str,
        val: &str,
        size: u8,
        vol: &str,
        tag: &str,
    ) {
        if size == 16 {
            let _ = writeln!(
                self.body,
                "  fence release\n  store {vol}{ty} {val}, ptr {p}, align 1, !tbaa !4{tag}"
            );
            return;
        }
        let int_ty = int_ty_for_size(size);
        let bc_name = (ty != int_ty).then(|| format!("%{}", self.fresh("tsob")));
        let emit_atomic = |body: &mut String| {
            if let Some(bc) = &bc_name {
                let _ = writeln!(
                    body,
                    "  {bc} = bitcast {ty} {val} to {int_ty}\n  store atomic {vol}{int_ty} {bc}, ptr {p} release, align {size}, !tbaa !4{tag}"
                );
            } else {
                let _ = writeln!(
                    body,
                    "  store atomic {vol}{int_ty} {val}, ptr {p} release, align {size}, !tbaa !4{tag}"
                );
            }
        };
        let emit_unaligned = |body: &mut String| {
            let _ = writeln!(
                body,
                "  fence release\n  store {vol}{ty} {val}, ptr {p}, align 1, !tbaa !4{tag}"
            );
        };
        match static_align(&self.r.blocks[self.bi].ops, addr, size) {
            StaticAlign::Aligned => emit_atomic(&mut self.body),
            StaticAlign::Unaligned => emit_unaligned(&mut self.body),
            StaticAlign::Unknown => {
                let a = self.val(addr);
                let mask = u32::from(size) - 1;
                let fast_blk = self.fresh("tssa");
                let cold_blk = self.fresh("tssu");
                let done_blk = self.fresh("tssd");
                let m = format!("%{}", self.fresh("tssm"));
                let ok = format!("%{}", self.fresh("tssk"));
                let _ = writeln!(
                    self.body,
                    "  {m} = and i32 {a}, {mask}\n  {ok} = icmp eq i32 {m}, 0\n  br i1 {ok}, label %{fast_blk}, label %{cold_blk}, !prof !5"
                );
                self.label(fast_blk);
                emit_atomic(&mut self.body);
                let _ = writeln!(self.body, "  br label %{done_blk}");
                self.label(cold_blk);
                emit_unaligned(&mut self.body);
                let _ = writeln!(self.body, "  br label %{done_blk}");
                self.label(done_blk);
            }
        }
    }
}
