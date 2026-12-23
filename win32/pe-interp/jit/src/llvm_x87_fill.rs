//! Pack a sequence of FILD dword / FSTP float conversions. The source
//! cell holds the previous iteration's counter, except on the first trip.
use super::*;

/// Emit a prefix only within the existing TOP and nearest-rounding guards.
/// Return the one block parameter with a different seed for the scalar loop.
pub(super) fn emit(l: &mut Lx<'_>, id: &str, ops: &[Op], cond: V, back: &Edge) -> Option<u32> {
    let Op::Bin(Bin::LtS, next, bound) = ops[cond as usize] else {
        return None;
    };
    let Op::Const(limit) = ops[bound as usize] else {
        return None;
    };
    let (reg, 1) = ranges::displacement(ops, next)? else {
        return None;
    };
    if reg >= P_FLAGS || !(16..=i32::MAX as u32).contains(&limit) {
        return None;
    }
    for (k, &v) in back.args.iter().enumerate() {
        if k as u32 == reg {
            if v != next {
                return None;
            }
        } else if !matches!(ops[v as usize], Op::Param(p) if p == k as u32) {
            return None;
        }
    }
    // These are all the observable operations. Nothing except the counter
    // and the cell can feed a later trip. In particular no x87 slot is read
    // before being written, even when the loop is resumed directly.
    let mut effects = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| !matches!(op, Op::Const(_) | Op::Param(_) | Op::Bin(..)));
    let (load, &Op::Load { size: 4, addr, .. }) = effects.next()? else {
        return None;
    };
    let (_, &Op::X87(X87::PushI32(input))) = effects.next()? else {
        return None;
    };
    let (
        _,
        &Op::Store {
            size: 4,
            addr: slot,
            val,
        },
    ) = effects.next()?
    else {
        return None;
    };
    let (cast, Op::X87(X87::St0F32)) = effects.next()? else {
        return None;
    };
    let (
        _,
        &Op::Store {
            size: 4,
            addr: out,
            val: bits,
        },
    ) = effects.next()?
    else {
        return None;
    };
    if input != load as V
        || val != next
        || bits != cast as V
        || !matches!(effects.next()?, (_, Op::X87(X87::Pop)))
        || effects.next().is_some()
    {
        return None;
    }
    let Op::Bin(Bin::Add, array, scale) = ops[out as usize] else {
        return None;
    };
    let Op::Bin(Bin::Shl, index, shift) = ops[scale as usize] else {
        return None;
    };
    let (base, offset) = ranges::displacement(ops, array)?;
    let (src, spill) = ranges::displacement(ops, addr)?;
    if index != next
        || !matches!(ops[shift as usize], Op::Const(2))
        || base == reg
        || base >= P_FLAGS
        || src != base
        || spill < 0
        || spill > offset
        || ranges::displacement(ops, slot)? != (base, spill)
    {
        return None;
    }
    // Start at zero, so the first store uses index 1. Keep the cell
    // entirely below the array and forbid wrap throughout the prefix.
    // The last 1..=4 trips compute all scalar live-outs, including stale ST.
    let n = (limit - 1) & !3;
    let dest = offset as u32 + 4;
    let threshold = u32::MAX.checked_sub(n.checked_mul(4)?.checked_add(dest - 1)?)?;
    let cell = i64::from(spill) - i64::from(dest);
    let bi = l.bi;

    // A 16-byte aligned group stays in one guest and host page. Store
    // its first counter update before the group, so if the page faults
    // the cell still holds exactly the first scalar update. After the
    // initial read and write the cell cannot fault between lanes. Keep
    // every access in order for shared guest memory.
    let _ = writeln!(
        l.body,
        "  %{id}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{id}serial = icmp eq i8 %{id}mode, 0
  %{id}start = icmp eq i32 %b{bi}_p{reg}, 0
  %{id}can = and i1 %{id}serial, %{id}start
  %{id}nowrap = icmp ule i32 %b{bi}_p{base}, {threshold}
  %{id}fits = and i1 %{id}can, %{id}nowrap
  %{id}frame = zext i32 %b{bi}_p{base} to i64
  %{id}first = add i64 %{id}frame, {dest}
  %{id}ptr = getelementptr i8, ptr %mem, i64 %{id}first
  %{id}host = ptrtoint ptr %{id}ptr to i64
  %{id}low = or i64 %{id}host, %{id}first
  %{id}alignoff = and i64 %{id}low, 15
  %{id}aligned = icmp eq i64 %{id}alignoff, 0
  %{id}vok = and i1 %{id}fits, %{id}aligned
  br i1 %{id}vok, label %{id}read, label %{id}rest, !prof !5
{id}read:
  %{id}cell = getelementptr i8, ptr %{id}ptr, i64 {cell}
  %{id}seed = load volatile i32, ptr %{id}cell, align 1, !tbaa !4
  %{id}initial = insertelement <4 x i32> <i32 0, i32 1, i32 2, i32 3>, i32 %{id}seed, i32 0
  br label %{id}pack
{id}pack:
  %{id}i = phi i32 [ 0, %{id}read ], [ %{id}next, %{id}pack ]
  %{id}lane = phi <4 x i32> [ <i32 0, i32 1, i32 2, i32 3>, %{id}read ], [ %{id}step, %{id}pack ]
  %{id}in = phi <4 x i32> [ %{id}initial, %{id}read ], [ %{id}step, %{id}pack ]
  %{id}cv = sitofp <4 x i32> %{id}in to <4 x float>
  %{id}inc = add i32 %{id}i, 1
  store volatile i32 %{id}inc, ptr %{id}cell, align 1, !tbaa !4
  %{id}iz = zext i32 %{id}i to i64
  %{id}out = getelementptr float, ptr %{id}ptr, i64 %{id}iz
  store volatile <4 x float> %{id}cv, ptr %{id}out, align 16, !tbaa !4
  %{id}step = add <4 x i32> %{id}lane, <i32 4, i32 4, i32 4, i32 4>
  %{id}next = add i32 %{id}i, 4
  %{id}more = icmp ult i32 %{id}next, {n}
  br i1 %{id}more, label %{id}pack, label %{id}last
{id}last:
  store volatile i32 {n}, ptr %{id}cell, align 1, !tbaa !4
  br label %{id}rest
{id}rest:
  %{id}pos = phi i32 [ %b{bi}_p{reg}, %{id}fast ], [ {n}, %{id}last ]"
    );
    Some(reg)
}
