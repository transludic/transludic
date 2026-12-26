//! Advance over complete groups of ordinary bytes in a bounded copy that
//! can do extra work for a particular byte. Run only on the ordinary-byte
//! edge after the first source load, with no assumptions about side entries.
use super::*;

struct Transfer {
    head: B,
    base: u32,
    cursor: i32,
    bound: i32,
    spill: i32,
    source: V,
    dest: u32,
    index: u32,
    count: u32,
    saved: u32,
    data: u32,
    capacity: u32,
    sentinel: u32,
}

fn effects(ops: &[Op]) -> Vec<V> {
    ops.iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => None,
            _ => Some(i as V),
        })
        .collect()
}

fn masked(ops: &[Op], v: V, bits: u32) -> Option<V> {
    let Op::Bin(Bin::And, x, mask) = ops[v as usize] else {
        return None;
    };
    matches!(ops[mask as usize], Op::Const(n) if n == bits).then_some(x)
}

fn slot(ops: &[Op], v: V) -> Option<(u32, i32)> {
    let Op::Load { addr, size: 4, .. } = ops[v as usize] else {
        return None;
    };
    ranges::displacement(ops, addr)
}

/// No hidden state changes, including the flags word. Each advanced
/// register is incremented once and one other register can be replaced.
fn carries(ops: &[Op], edge: &Edge, advance: &[u32], replace: Option<(u32, V)>) -> bool {
    edge.poll.is_none()
        && edge.args.iter().enumerate().all(|(k, &v)| {
            let k = k as u32;
            if replace.is_some_and(|(r, _)| k == r) {
                replace == Some((k, v))
            } else {
                ranges::displacement(ops, v) == Some((k, i32::from(advance.contains(&k))))
            }
        })
}

fn recognize(r: &Region, from: B, to: B) -> Option<Transfer> {
    // source = *cursor; (*cursor)++; data = source with low byte
    // replaced by *source; index++; if (data.low != sentinel) ...
    let [read @ .., Op::BrIf(cond, Target::Block(hit)), Op::Br(other)] =
        &r.blocks[from as usize].ops[..]
    else {
        return None;
    };
    if hit.to != to || matches!(other, Target::Block(e) if e.to == to) || read.len() > 128 {
        return None;
    }
    let Op::Bin(Bin::Ne, low, key) = read[*cond as usize] else {
        return None;
    };
    let Op::Const(sentinel @ 0..=255) = read[key as usize] else {
        return None;
    };
    let value = masked(read, low, 255)?;
    let Op::Bin(Bin::Or, high, byte) = read[value as usize] else {
        return None;
    };
    let source = masked(read, high, !255)?;
    let (base, cursor) = slot(read, source)?;
    let [first, second, inc, load] = *effects(read).as_slice() else {
        return None;
    };
    if first != source
        || slot(read, second)? != (base, cursor)
        || masked(read, byte, 255)? != load
        || !matches!(read[load as usize], Op::Load { addr, size: 1, signed: false } if addr == source)
    {
        return None;
    }
    let Op::Store { addr, size: 4, val } = read[inc as usize] else {
        return None;
    };
    if ranges::displacement(read, addr)? != (base, cursor)
        || !matches!(read[val as usize], Op::Bin(Bin::Add, a, c) if a == second && matches!(read[c as usize], Op::Const(1)))
    {
        return None;
    }
    let data = hit.args.iter().position(|&v| v == value)? as u32;

    // saved = *spill; *dest++ = data.low; if (++count < cap) goto head;
    let [write @ .., Op::BrIf(test, Target::Block(back)), Op::Br(_)] =
        &r.blocks[to as usize].ops[..]
    else {
        return None;
    };
    let [reload, store] = *effects(write).as_slice() else {
        return None;
    };
    let (s, spill) = slot(write, reload)?;
    let saved = back.args.iter().position(|&v| v == reload)? as u32;
    let Op::Store { addr, size: 1, val } = write[store as usize] else {
        return None;
    };
    let Op::Param(dest) = write[addr as usize] else {
        return None;
    };
    if s != base || !matches!(write[masked(write, val, 255)? as usize], Op::Param(k) if k == data) {
        return None;
    }
    let Op::Bin(Bin::LtS, next, cap) = write[*test as usize] else {
        return None;
    };
    let Op::Const(capacity @ 17..=0x7fff_ffff) = write[cap as usize] else {
        return None;
    };
    let (count, 1) = ranges::displacement(write, next)? else {
        return None;
    };
    if !carries(write, back, &[count, dest], Some((saved, reload))) {
        return None;
    }

    // if (index >= *bound) exit; else continue at the read;
    let head = back.to;
    let [check @ .., Op::BrIf(stop, _), Op::Br(Target::Block(more))] =
        &r.blocks[head as usize].ops[..]
    else {
        return None;
    };
    let Op::Bin(Bin::GeU, lhs, limit) = check[*stop as usize] else {
        return None;
    };
    let Op::Param(index) = check[lhs as usize] else {
        return None;
    };
    let (b, bound) = slot(check, limit)?;
    if more.to != from
        || b != base
        || effects(check) != [limit]
        || !carries(check, more, &[], None)
        || !carries(read, hit, &[index], Some((data, value)))
    {
        return None;
    }
    let mut regs = [base, dest, index, count, saved, data];
    regs.sort_unstable();
    let mut offsets = [cursor, bound, spill];
    offsets.sort_unstable();
    if regs[5] >= P_FLAGS
        || regs.windows(2).any(|w| w[0] == w[1])
        || offsets.windows(2).any(|w| w[0].abs_diff(w[1]) < 4)
        || offsets[0].abs_diff(offsets[2]) > 4092
    {
        return None;
    }
    Some(Transfer {
        head,
        base,
        cursor,
        bound,
        spill,
        source,
        dest,
        index,
        count,
        saved,
        data,
        capacity,
        sentinel,
    })
}

/// `(from_pc, head_pc)` back edges added by `prefix` when a bounded copy runs on an edge
/// `from -> to` and jumps straight back to `head` after advancing by at least one group
/// (`ir/loops.txt`, R30 / H279). Mirrors `scan_prefix` and `prefix`'s guards so `loops.txt`
/// never lists a back edge the IR will not emit.
pub fn back_edges(r: &Region) -> Vec<(u32, u32)> {
    if r.split || r.slots != 0 || r.real || r.blocks.is_empty() {
        return Vec::new();
    }
    if let Some(&(_, entry)) = r.entries.iter().find(|&&(pc, _)| pc == r.pc)
        && (recurrence::tail(r, entry as usize).is_some()
            || recurrence::self_loop(r, entry as usize, &[]).is_some())
    {
        return Vec::new();
    }
    // Only blocks reachable from `r.entries` are emitted (`emit_tc`'s `live` set).
    let mut live = vec![false; r.blocks.len()];
    let mut work: Vec<usize> = r
        .entries
        .iter()
        .map(|&(_, b)| b as usize)
        .filter(|&b| b < r.blocks.len())
        .collect();
    while let Some(bi) = work.pop() {
        if live[bi] {
            continue;
        }
        live[bi] = true;
        for op in &r.blocks[bi].ops {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    work.push(e.to as usize);
                }
                Op::Call(c) => {
                    if let Some(cont) = c.cont {
                        work.push(cont as usize);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (from, blk) in r.blocks.iter().enumerate() {
        if !live[from]
            || reduce::fill(blk, from as B).is_some()
            || reduce::descending(blk, from as B).is_some()
        {
            continue;
        }
        for op in &blk.ops {
            let Op::BrIf(_, Target::Block(e)) = op else {
                continue;
            };
            if e.to == from as B
                || scan(&r.blocks[e.to as usize], e.to).is_some()
                || pair(r, from as B, e.to).is_some()
            {
                continue;
            }
            if let Some(t) = recognize(r, from as B, e.to) {
                let head_pc = r.blocks[t.head as usize].pc;
                if head_pc <= blk.pc {
                    out.push((blk.pc, head_pc));
                }
            }
        }
    }
    out
}

pub(super) fn prefix(lx: &mut Lx<'_>, to: B, args: &[String]) {
    if lx.r.split
        || lx.r.slots != 0
        || lx.tail.is_some()
        || lx.self_loop.is_some()
        || !lx.guest_volatile().is_empty()
        || !lx.fast.is_empty()
    {
        return;
    }
    let Some(p) = recognize(lx.r, lx.bi as B, to) else {
        return;
    };
    let tag = lx.fresh("bounded");
    let t = format!("%{tag}");
    let base = &args[p.base as usize];
    let src = lx.val(p.source);
    let dst = &args[p.dest as usize];
    let index = &args[p.index as usize];
    let count = &args[p.count as usize];
    let Transfer {
        spill,
        bound,
        cursor,
        capacity,
        sentinel,
        ..
    } = p;
    let lo = cursor.min(spill).min(bound);
    let page = 4092 - lo.abs_diff(cursor.max(spill).max(bound));
    // The cursor word was just read and written. Require all three
    // slots in that same page before reading either remaining word.
    // Negative counts and the final signed test stay scalar. A forward
    // dependence shorter than a group must observe individual stores.
    // Index already includes one byte. An underflowing subtraction is
    // rejected, and a full 2^32 bytes of input wraps to zero (scalar).
    let load = lx.shared_load(Shared::Parallel);
    let _ = writeln!(
        lx.body,
        r#"  {t}mode = {load}
  {t}serial = icmp eq i8 {t}mode, 0
  {t}room = icmp ult i32 {count}, {}
  {t}ok0 = and i1 {t}serial, {t}room
  {t}first = add i32 {base}, {lo}
  {t}page = and i32 {t}first, 4095
  {t}same = icmp ule i32 {t}page, {page}
  {t}ok1 = and i1 {t}ok0, {t}same
  {t}delta = sub i32 {dst}, {src}
  {t}far = icmp uge i32 {t}delta, 16
  {t}ok2 = and i1 {t}ok1, {t}far
  br i1 {t}ok2, label {t}read, label {t}done
{tag}read:
  {t}cursor = add i32 {base}, {cursor}
  {t}spill = add i32 {base}, {spill}
  {t}bound = add i32 {base}, {bound}
  {t}ba = zext i32 {t}bound to i64
  {t}bp = getelementptr i8, ptr %mem, i64 {t}ba
  {t}limit = load i32, ptr {t}bp, align 1, !tbaa !4
  {t}valid = icmp ule i32 {index}, {t}limit
  {t}left = sub i32 {t}limit, {index}
  {t}input = add i32 {t}left, 1
  {t}output = sub i32 {}, {count}
  {t}short = icmp ult i32 {t}input, {t}output
  {t}room2 = select i1 {t}short, i32 {t}input, i32 {t}output
  {t}si = and i32 {src}, 4095
  {t}di = and i32 {dst}, 4095
  {t}larger = icmp ugt i32 {t}si, {t}di
  {t}off = select i1 {t}larger, i32 {t}si, i32 {t}di
  {t}remain = sub i32 4096, {t}off
  {t}less = icmp ult i32 {t}remain, {t}room2
  {t}span = select i1 {t}less, i32 {t}remain, i32 {t}room2
  {t}n = and i32 {t}span, -16
  {t}any = icmp ne i32 {t}n, 0
  {t}safe0 = and i1 {t}valid, {t}any
  {t}limit4 = add i32 {t}n, 3"#,
        capacity - 16,
        capacity - 1
    );
    // No group may overwrite a slot. Cursor writes cannot change a
    // later input. slot - start in [-3,n-1] modulo 2^32 means overlap.
    for (i, (slot, start)) in [
        ("cursor", &src),
        ("cursor", dst),
        ("spill", dst),
        ("bound", dst),
    ]
    .iter()
    .enumerate()
    {
        let _ = writeln!(
            lx.body,
            r#"  {t}d{i} = sub i32 {t}{slot}, {start}
  {t}a{i} = add i32 {t}d{i}, 3
  {t}disjoint{i} = icmp uge i32 {t}a{i}, {t}limit4
  {t}safe{} = and i1 {t}safe{i}, {t}disjoint{i}"#,
            i + 1
        );
    }
    // A matching group is never stored. Even the probe is within the
    // input count and the page of the byte already read. Retain the last
    // copied byte for the low register, and the address for its high bits.
    let _ = writeln!(
        lx.body,
        r#"  br i1 {t}safe4, label {t}probe, label {t}done
{tag}probe:
  {t}at = phi i32 [ 0, {t}read ], [ {t}go, {t}write ]
  {t}prev = phi i8 [ 0, {t}read ], [ {t}last, {t}write ]
  {t}from = add i32 {src}, {t}at
  {t}fa = zext i32 {t}from to i64
  {t}fp = getelementptr i8, ptr %mem, i64 {t}fa
  {t}vec = load <16 x i8>, ptr {t}fp, align 1, !tbaa !4
  {t}mask = icmp eq <16 x i8> {t}vec, splat (i8 {sentinel})
  {t}bits = bitcast <16 x i1> {t}mask to i16
  {t}clear = icmp eq i16 {t}bits, 0
  br i1 {t}clear, label {t}write, label {t}stop
{tag}write:
  {t}to = add i32 {dst}, {t}at
  {t}da = zext i32 {t}to to i64
  {t}dp = getelementptr i8, ptr %mem, i64 {t}da
  store <16 x i8> {t}vec, ptr {t}dp, align 1, !tbaa !4
  {t}last = extractelement <16 x i8> {t}vec, i32 15
  {t}go = add i32 {t}at, 16
  {t}again = icmp ult i32 {t}go, {t}n
  br i1 {t}again, label {t}probe, label {t}stop
{tag}stop:
  {t}size = phi i32 [ {t}at, {t}probe ], [ {t}go, {t}write ]
  {t}byte = phi i8 [ {t}prev, {t}probe ], [ {t}last, {t}write ]
  {t}copied = icmp ne i32 {t}size, 0
  br i1 {t}copied, label {t}exit, label {t}done
{tag}exit:
  {t}sa = zext i32 {t}spill to i64
  {t}sp = getelementptr i8, ptr %mem, i64 {t}sa
  {t}saved = load i32, ptr {t}sp, align 1, !tbaa !4
  {t}ca = zext i32 {t}cursor to i64
  {t}cp = getelementptr i8, ptr %mem, i64 {t}ca
  {t}end = add i32 {src}, {t}size
  store i32 {t}end, ptr {t}cp, align 1, !tbaa !4
  {t}dst = add i32 {dst}, {t}size
  {t}cnt = add i32 {count}, {t}size
  {t}after = add i32 {index}, {t}size
  {t}idx = sub i32 {t}after, 1
  {t}pos = sub i32 {t}end, 1
  {t}high = and i32 {t}pos, -256
  {t}low = zext i8 {t}byte to i32
  {t}data = or i32 {t}high, {t}low"#
    );
    lx.cur = format!("{tag}exit");
    let mut next = args.to_vec();
    for (k, name) in [
        (p.dest, "dst"),
        (p.count, "cnt"),
        (p.index, "idx"),
        (p.data, "data"),
        (p.saved, "saved"),
    ] {
        next[k as usize] = format!("{t}{name}");
    }
    lx.edge(p.head, next);
    lx.label(format!("{tag}done"));
}
