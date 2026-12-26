//! Recognize zero-terminated scans, pairs of word scans, and byte copies.
//! Only accelerate edges with a checked prefix. Keep scalar side entries.
use super::*;

#[path = "llvm_bounded_copy.rs"]
mod bounded;
pub use bounded::back_edges as bounded_copy_back_edges;
#[path = "llvm_strcmp.rs"]
mod strcmp;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Const(u32),
    Reg(u32),
    High(u32),
    Destination(u32),
    Stored,
    Next(u32),
    Byte,
    LowByte(u32),
    Nonzero,
}

/// Prove that each iteration advances a single pointer and can only
/// replace a low byte with the current input. A single store is allowed
/// when it copies this byte at a loop-invariant displacement. Replaying
/// the final scalar iteration reconstructs every live result.
fn scan(block: &Block, to: B) -> Option<(u32, Option<u32>)> {
    use Value::*;
    let [
        body @ ..,
        Op::BrIf(cond, Target::Block(back)),
        Op::Br(Target::Block(exit)),
    ] = &block.ops[..]
    else {
        return None;
    };
    if back.to != to
        || exit.to == to
        || back.poll.is_some()
        || exit.poll.is_some()
        || back.args != exit.args
        || body.len() > 64
    {
        return None;
    }
    let mut ptr = None;
    let mut copy = None;
    let mut values = Vec::with_capacity(body.len());
    for op in body {
        let val = |v: V| values[v as usize];
        let result = match *op {
            Op::Param(k) => Reg(k),
            Op::Const(c) => Const(c),
            Op::Load {
                addr,
                size: 1,
                signed: false,
            } if ptr.is_none() => {
                let Reg(k) = val(addr) else { return None };
                ptr = Some(k);
                Byte
            }
            Op::Store {
                addr,
                size: 1,
                val: x,
            } if copy.is_none() && val(x) == Byte => {
                let Destination(k) = val(addr) else {
                    return None;
                };
                if !matches!(block.ops[back.args[k as usize] as usize], Op::Param(p) if p == k) {
                    return None;
                }
                copy = Some(k);
                Stored
            }
            Op::Bin(op, a, b) => match (op, val(a), val(b)) {
                (Bin::And, Reg(k), Const(0xffffff00)) => High(k),
                (Bin::And, LowByte(_), Const(255)) | (Bin::And, Byte, Const(255) | Byte) => Byte,
                (Bin::Or, High(k), Byte) => LowByte(k),
                (Bin::Add, Reg(k), Const(1)) => Next(k),
                (Bin::Add, Reg(a), Reg(b)) if Some(a) == ptr => Destination(b),
                (Bin::Add, Reg(a), Reg(b)) if Some(b) == ptr => Destination(a),
                (Bin::Ne, Byte, Const(0)) => Nonzero,
                _ => return None,
            },
            _ => return None,
        };
        values.push(result);
    }
    let ptr = ptr?;
    if *values.get(*cond as usize)? != Nonzero {
        return None;
    }
    for (k, &v) in back.args.iter().enumerate() {
        let k = k as u32;
        let value = *values.get(v as usize)?;
        let valid = if k == ptr {
            value == Next(k)
        } else {
            value == Reg(k) || value == LowByte(k) || value == Byte
        };
        if !valid {
            return None;
        }
    }
    Some((ptr, copy))
}

/// Vectorize a word-at-a-time sentinel test. Every skipped iteration
/// overwrites the scratch registers using only its own input word, so a
/// scalar iteration at the first candidate restores all observable state.
fn word_test(block: &Block, to: B, t: &str) -> Option<(usize, String)> {
    let [
        body @ ..,
        Op::BrIf(cond, Target::Block(back)),
        Op::Br(Target::Block(exit)),
    ] = &block.ops[..]
    else {
        return None;
    };
    if back.to != to
        || exit.to == to
        || back.poll.is_some()
        || exit.poll.is_some()
        || back.args != exit.args
        || body.len() > 48
    {
        return None;
    }
    let test = match body[*cond as usize] {
        Op::Eqz(v) => v,
        Op::Bin(Bin::Eq, v, z) if matches!(body[z as usize], Op::Const(0)) => v,
        _ => return None,
    };
    let (load, addr) = body.iter().enumerate().find_map(|(i, op)| match op {
        Op::Load { addr, size: 4, .. } => Some((i, *addr)),
        _ => None,
    })?;
    let Op::Param(k) = body[addr as usize] else {
        return None;
    };
    let ptr = k as usize;
    let step = back.args[ptr];
    let Op::Bin(Bin::Add, x, y) = body[step as usize] else {
        return None;
    };
    if !matches!(body[x as usize], Op::Param(r) if r == k)
        || !matches!(body[y as usize], Op::Const(4))
    {
        return None;
    }
    // Give vector names only to expressions of constants and the one
    // load. No instruction may observe a previous iteration's scratch.
    let mut values = vec![None; body.len()];
    let mut code = String::new();
    for (i, op) in body.iter().enumerate() {
        if i as V == *cond || i as V == step {
            continue;
        }
        let val = match *op {
            Op::Param(_) => continue,
            Op::Const(c) => format!("splat (i32 {})", c as i32),
            Op::Load { .. } if i == load => format!("{t}words"),
            Op::Bin(op, a, b) => {
                let name = match op {
                    Bin::And => "and",
                    Bin::Or => "or",
                    Bin::Xor => "xor",
                    Bin::Sub => "sub",
                    Bin::Add => "add",
                    _ => return None,
                };
                let (a, b) = (values[a as usize].as_ref()?, values[b as usize].as_ref()?);
                let dst = format!("{t}v{i}");
                let _ = writeln!(code, "  {dst} = {name} <8 x i32> {a}, {b}");
                dst
            }
            _ => return None,
        };
        values[i] = Some(val);
    }
    for (k, &v) in back.args.iter().enumerate() {
        if k != ptr
            && values[v as usize].is_none()
            && !matches!(body[v as usize], Op::Param(r) if r as usize == k)
        {
            return None;
        }
    }
    let bits = values[test as usize].as_ref()?;
    let _ = writeln!(
        code,
        "  {t}clear = icmp eq <8 x i32> {bits}, zeroinitializer"
    );
    Some((ptr, code))
}

/// [dst+i] = [src+i], i += 16, JL. All parameters except i are
/// unchanged on the back edge. No XMM state is read, so running the
/// last iteration normally materializes every live lane and flag.
fn vector_copy(ops: &[Op], bi: usize) -> Option<(u32, u32, u32)> {
    let mut load = None;
    let mut store = None;
    for (n, op) in ops.iter().enumerate() {
        match *op {
            Op::Const(_) | Op::Param(_) | Op::Bin(Bin::Add | Bin::LtS, ..) => {}
            Op::Load128(addr) if load.is_none() => load = Some((n as V, addr)),
            Op::PackedLane { of, .. } if of == load?.0 => {}
            Op::StoreState(off, _) if (S_XMM..S_MM).contains(&off) => {}
            Op::Store128(addr, lanes) if store.is_none() => {
                let (of, _) = load?;
                if lanes[0] != of
                    || !(1..4).all(|i| {
                        matches!(ops[lanes[i] as usize], Op::PackedLane { of: x, lane }
                        if x == of && lane as usize == i)
                    })
                {
                    return None;
                }
                store = Some(addr);
            }
            Op::BrIf(cond, Target::Block(ref e)) if e.to as usize == bi && e.poll.is_none() => {
                let Op::Bin(Bin::LtS, iv, limit) = ops[cond as usize] else {
                    return None;
                };
                let Op::Param(k) = ops[iv as usize] else {
                    return None;
                };
                if k >= P_FLAGS
                    || !matches!(ops[limit as usize], Op::Const(x) if x == (-16i32) as u32)
                    || !e.args.iter().enumerate().all(|(i, &v)| {
                        ranges::displacement(ops, v)
                            == Some((i as u32, if i as u32 == k { 16 } else { 0 }))
                    })
                {
                    return None;
                }
                let base = |addr: V| {
                    let Op::Bin(Bin::Add, a, b) = ops[addr as usize] else {
                        return None;
                    };
                    let (Op::Param(x), Op::Param(y)) = (&ops[a as usize], &ops[b as usize]) else {
                        return None;
                    };
                    let reg = if *x == k {
                        *y
                    } else if *y == k {
                        *x
                    } else {
                        return None;
                    };
                    (reg != k && reg < P_FLAGS).then_some(reg)
                };
                return Some((k, base(load?.1)?, base(store?)?));
            }
            _ => return None,
        }
    }
    None
}

impl Lx<'_> {
    pub(super) fn copy_vector_prefix(&mut self, ops: &[Op]) {
        if self.vga_planar || self.addresses.is_folded() {
            return;
        }
        let Some((index, src, dst)) = vector_copy(ops, self.bi) else {
            return;
        };
        let b = self.bi;
        let i = format!("%b{b}_p{index}");
        let tag = format!("b{b}_copy16");
        let t = format!("%{tag}");
        let vol = self.guest_volatile();
        // For i < -16, floor((-i-1)/16) whole iterations precede the
        // final one. Form each first address modulo 2^32. Prove both
        // streams fit before stepping in i64. The transfers stay ordered
        // even for overlapping streams, including a one-byte separation.
        let _ = writeln!(
            self.body,
            r#"  {t}neg = icmp slt i32 {i}, -16
  {t}limit = xor i32 {i}, -1
  {t}num = and i32 {t}limit, -16
  {t}wide = zext i32 {t}num to i64
  {t}src32 = add i32 %b{b}_p{src}, {i}
  {t}dst32 = add i32 %b{b}_p{dst}, {i}
  {t}src = zext i32 {t}src32 to i64
  {t}dst = zext i32 {t}dst32 to i64
  {t}sx = add i64 {t}src, {t}wide
  {t}dx = add i64 {t}dst, {t}wide
  {t}last = or i64 {t}sx, {t}dx
  {t}fits = icmp ult i64 {t}last, 4294967296
  {t}guard = and i1 {t}fits, {t}neg
  br i1 {t}guard, label {t}, label {t}lastiter, !prof !{{!"branch_weights", i32 64, i32 1}}
{tag}:
  {t}iter = phi i64 [ 0, %b{b} ], [ {t}next, {t} ]
  {t}a = add nuw i64 {t}src, {t}iter
  {t}b = add nuw i64 {t}dst, {t}iter
  {t}p = getelementptr i8, ptr %mem, i64 {t}a
  {t}q = getelementptr i8, ptr %mem, i64 {t}b
  {t}v = load {vol}<4 x i32>, ptr {t}p, align 1, !tbaa !4
  store {vol}<4 x i32> {t}v, ptr {t}q, align 1, !tbaa !4
  {t}next = add nuw i64 {t}iter, 16
  {t}more = icmp ult i64 {t}next, {t}wide
  {t}after = add i32 {i}, {t}num
  br i1 {t}more, label {t}, label {t}lastiter, !llvm.loop !10
{tag}lastiter:
  {t}resume = phi i32 [ {i}, %b{b} ], [ {t}after, {t} ]"#
        );
        self.cur = format!("{tag}lastiter");
        self.index_alias = Some((index, "copy16resume"));
    }

    fn word_prefix(&mut self, to: B, args: &mut [String]) {
        let tag = format!("{}_wordscan", self.cur);
        let t = format!("%{tag}");
        let Some((ptr, test)) = word_test(&self.r.blocks[self.bi], to, &t) else {
            return;
        };
        let p = &args[ptr];
        let start = &self.cur;
        // Probe at most once per aligned group. Short strings and
        // scalar tails normally miss this gate. Leave the final group
        // of a guest page scalar, including a possible guard boundary
        // when the guest allocation starts just inside a host page.
        let load = self.shared_load(Shared::Parallel);
        let _ = writeln!(
            self.body,
            r#"  {t}align = and i32 {p}, 31
  {t}ready = icmp eq i32 {t}align, 0
  br i1 {t}ready, label {t}check, label {t}done
{tag}check:
  {t}mode = {load}
  {t}serial = icmp eq i8 {t}mode, 0
  br i1 {t}serial, label {t}, label {t}done
{tag}:
  {t}at = phi i32 [ {p}, {t}check ], [ {t}next, {t}read ]
  {t}off = and i32 {t}at, 4095
  {t}safe = icmp ule i32 {t}off, 4032
  br i1 {t}safe, label {t}read, label {t}stop
{tag}read:
  {t}addr = zext i32 {t}at to i64
  {t}p = getelementptr i8, ptr %mem, i64 {t}addr
  {t}words = load <8 x i32>, ptr {t}p, align 1, !tbaa !4
{test}  {t}bits = bitcast <8 x i1> {t}clear to i8
  {t}all = icmp eq i8 {t}bits, -1
  {t}next = add i32 {t}at, 32
  br i1 {t}all, label {t}, label {t}stop
{tag}stop:
  br label {t}done
{tag}done:
  {t}resume = phi i32 [ {t}at, {t}stop ], [ {p}, {t}check ], [ {p}, %{start} ]"#
        );
        args[ptr] = format!("{t}resume");
        self.cur = format!("{tag}done");
    }

    pub(super) fn scan_prefix(&mut self, to: B, args: &mut [String]) {
        if self.tc.is_none() || self.vga_planar || self.addresses.is_folded() {
            return;
        }
        if to as usize == self.bi {
            self.word_prefix(to, args);
            return;
        }
        let Some((ptr, copy)) = scan(&self.r.blocks[to as usize], to) else {
            if let Some(p) = pair(self.r, self.bi as B, to) {
                self.pair_prefix(p, args);
            } else if !strcmp::prefix(self, to, args) {
                bounded::prefix(self, to, args);
            }
            return;
        };
        if let Some(delta) = copy {
            self.copy_prefix(ptr, delta, args);
            return;
        }
        let tag = self.fresh("scan");
        let start = &self.cur;
        let p = &args[ptr as usize];
        let t = format!("%{tag}");
        // Guest memory is a flat byte array. Each full guest page is
        // readable (runtime/memory.rs). Read only the chunk containing a byte
        // the scalar loop needs. This cannot cross a guest page or the
        // end of the address space. Discard lanes before the initial byte.
        // The next chunk wraps in i32. A nonempty mask makes cttz valid.
        let _ = writeln!(
            self.body,
            r#"  {t}base = and i32 {p}, -16
  {t}skip = and i32 {p}, 15
  {t}first = shl i32 -1, {t}skip
  br label {t}
{tag}:
  {t}pos = phi i32 [ {t}base, %{start} ], [ {t}next, {t} ]
  {t}mask = phi i32 [ {t}first, %{start} ], [ -1, {t} ]
  {t}offset = zext i32 {t}pos to i64
  {t}ptr = getelementptr i8, ptr %mem, i64 {t}offset
  {t}bytes = load <16 x i8>, ptr {t}ptr, align 1, !tbaa !4
  {t}zeros = icmp eq <16 x i8> {t}bytes, zeroinitializer
  {t}bits = bitcast <16 x i1> {t}zeros to i16
  {t}lanes = zext i16 {t}bits to i32
  {t}hit = and i32 {t}mask, {t}lanes
  {t}again = icmp eq i32 {t}hit, 0
  {t}next = add i32 {t}pos, 16
  br i1 {t}again, label {t}, label {t}done
{tag}done:
  {t}lane = call i32 @llvm.cttz.i32(i32 {t}hit, i1 true)
  {t}last = add i32 {t}pos, {t}lane"#
        );
        args[ptr as usize] = format!("{t}last");
        self.cur = format!("{tag}done");
    }

    /// Each vector iteration loads before storing. A destination fewer
    /// than 16 bytes ahead can replace a later input within the chunk, so
    /// keep that case scalar. Longer dependencies across chunks remain
    /// ordered. Fall back before a page-crossing read or a wrapping store.
    /// Parallel guests must observe the original ordered byte stores.
    fn copy_prefix(&mut self, ptr: u32, delta: u32, args: &mut [String]) {
        let tag = self.fresh("copy");
        let start = &self.cur;
        let p = &args[ptr as usize];
        let d = &args[delta as usize];
        let t = format!("%{tag}");
        let load = self.shared_load(Shared::Parallel);
        let _ = writeln!(
            self.body,
            r#"  {t}mode = {load}
  {t}serial = icmp eq i8 {t}mode, 0
  {t}far = icmp uge i32 {d}, 16
  {t}vector = and i1 {t}serial, {t}far
  br label {t}
{tag}:
  {t}pos = phi i32 [ {p}, %{start} ], [ {t}next, {t}write ]
  {t}page = and i32 {t}pos, 4095
  {t}fits = icmp ule i32 {t}page, 4080
  {t}dest = add i32 {t}pos, {d}
  {t}linear = icmp ule i32 {t}dest, -16
  {t}canread = and i1 {t}vector, {t}fits
  {t}safe = and i1 {t}canread, {t}linear
  br i1 {t}safe, label {t}read, label {t}done
{tag}read:
  {t}offset = zext i32 {t}pos to i64
  {t}ptr = getelementptr i8, ptr %mem, i64 {t}offset
  {t}bytes = load <16 x i8>, ptr {t}ptr, align 1, !tbaa !4
  {t}zeros = icmp eq <16 x i8> {t}bytes, zeroinitializer
  {t}bits = bitcast <16 x i1> {t}zeros to i16
  {t}full = icmp eq i16 {t}bits, 0
  br i1 {t}full, label {t}write, label {t}done
{tag}write:
  {t}index = zext i32 {t}dest to i64
  {t}dst = getelementptr i8, ptr %mem, i64 {t}index
  store <16 x i8> {t}bytes, ptr {t}dst, align 1, !tbaa !4
  {t}next = add i32 {t}pos, 16
  br label {t}
{tag}done:"#
        );
        args[ptr as usize] = format!("{t}pos");
        self.cur = format!("{tag}done");
    }
}

/// Two conditionally read arrays. The loop continues past zero in either
/// one. Its latch advances both pointers and a separate index, leaving all
/// other parameters (including the incoming flag word) untouched.
struct Pair {
    outer: u32,
    inner: u32,
    index: u32,
    limit: u32,
    signed: bool,
    inclusive: bool,
}

/// A pure load and test. Return its address register and its zero and
/// nonzero successors. Only unchanged parameters may reach the next test
/// or latch. Exclude polls and any additional memory accesses.
fn probe(block: &Block) -> Option<(u32, B, B)> {
    let [
        body @ ..,
        Op::BrIf(c, Target::Block(yes)),
        Op::Br(Target::Block(no)),
    ] = &block.ops[..]
    else {
        return None;
    };
    if body.len() > 64 {
        return None;
    }
    let Op::Bin(cmp @ (Bin::Eq | Bin::Ne), word, zero) = body[*c as usize] else {
        return None;
    };
    if !matches!(body[zero as usize], Op::Const(0)) {
        return None;
    }
    let Op::Load { addr, size: 4, .. } = body[word as usize] else {
        return None;
    };
    let Op::Param(ptr) = body[addr as usize] else {
        return None;
    };
    if body.iter().enumerate().any(|(v, op)| {
        v != word as usize && !matches!(op, Op::Param(_) | Op::Const(_) | Op::Bin(..))
    }) || [yes, no].iter().any(|edge| {
        edge.poll.is_some()
            || edge
                .args
                .iter()
                .enumerate()
                .any(|(k, &v)| !matches!(body[v as usize], Op::Param(p) if p as usize == k))
    }) {
        return None;
    }
    let (zero, nonzero) = if cmp == Bin::Eq { (yes, no) } else { (no, yes) };
    Some((ptr, zero.to, nonzero.to))
}

fn pair(r: &Region, from: B, to: B) -> Option<Pair> {
    let (outer, latch, next) = probe(&r.blocks[to as usize])?;
    if latch == from || next == to {
        return None; // accelerate only incoming edges
    }
    let (inner, skip, _) = probe(&r.blocks[next as usize])?;
    if skip != latch || inner == outer {
        return None;
    }
    let ops = &r.blocks[latch as usize].ops;
    let mut cond = None;
    for op in ops {
        match op {
            Op::Param(_) | Op::Const(_) | Op::Bin(..) => {}
            Op::BrIf(c, Target::Block(e)) if e.to == to && e.poll.is_none() => {
                cond = Some((*c, e));
                break;
            }
            _ => return None,
        }
    }
    let (c, edge) = cond?;
    let Op::Bin(cmp @ (Bin::LeS | Bin::LtS | Bin::LeU | Bin::LtU), advanced, end) = ops[c as usize]
    else {
        return None;
    };
    let (index, 1) = ranges::displacement(ops, advanced)? else {
        return None;
    };
    let Op::Param(limit) = ops[end as usize] else {
        return None;
    };
    if [outer, inner, index, limit].iter().any(|&k| k >= P_FLAGS)
        || [outer, inner].contains(&index)
        || [index, outer, inner].contains(&limit)
    {
        return None;
    }
    for (k, &v) in edge.args.iter().enumerate() {
        let k = k as u32;
        let step = if k == index {
            1
        } else if k == outer || k == inner {
            4
        } else {
            0
        };
        if ranges::displacement(ops, v)? != (k, step) {
            return None;
        }
    }
    Some(Pair {
        outer,
        inner,
        index,
        limit,
        signed: matches!(cmp, Bin::LeS | Bin::LtS),
        inclusive: matches!(cmp, Bin::LeS | Bin::LeU),
    })
}

impl Lx<'_> {
    /// The prefix reads only the first input's current guest page. Probe
    /// the second input in scalar order and only for nonzero lanes. Even
    /// an unreadable second pointer is harmless if the first input is all
    /// zeros. The first matching iteration and the tail run normally.
    fn pair_prefix(&mut self, p: Pair, args: &mut [String]) {
        let tag = self.fresh("pair");
        let t = format!("%{tag}");
        let start = &self.cur;
        let outer = &args[p.outer as usize];
        let inner = &args[p.inner as usize];
        let index = &args[p.index as usize];
        let limit = &args[p.limit as usize];
        let cmp = if p.signed { "slt" } else { "ult" };
        let exclude = i32::from(!p.inclusive);
        // Only advance towards a greater limit. The unsigned distance
        // fits in i32 even across signed zero. Leave the final iteration
        // for scalar execution, including any wrapping increment.
        // Sixteen lanes share one movemask on SSE2 with no redundant
        // high bytes to discard before iterating the set bits.
        let load = self.shared_load(Shared::Parallel);
        let _ = writeln!(
            self.body,
            r#"  {t}mode = {load}
  {t}serial = icmp eq i8 {t}mode, 0
  {t}forward = icmp {cmp} i32 {index}, {limit}
  {t}can = and i1 {t}serial, {t}forward
  {t}dist = sub i32 {limit}, {index}
  {t}count = sub i32 {t}dist, {exclude}
  {t}cap = select i1 {t}can, i32 {t}count, i32 0
  {t}page = and i32 {outer}, 4095
  {t}room = sub i32 4096, {t}page
  {t}words = lshr i32 {t}room, 2
  {t}fits = icmp ult i32 {t}cap, {t}words
  {t}n = select i1 {t}fits, i32 {t}cap, i32 {t}words
  {t}end = and i32 {t}n, -16
  {t}enough = icmp ne i32 {t}end, 0
  br i1 {t}enough, label {t}, label {t}done
{tag}:
  {t}pos = phi i32 [ 0, %{start} ], [ {t}next, {t}advance ]
  {t}step = shl i32 {t}pos, 2
  {t}a = add i32 {outer}, {t}step
  {t}oa = zext i32 {t}a to i64
  {t}ap = getelementptr i8, ptr %mem, i64 {t}oa
  {t}v = load <16 x i32>, ptr {t}ap, align 1, !tbaa !4
  {t}nz = icmp ne <16 x i32> {t}v, zeroinitializer
  {t}bits = bitcast <16 x i1> {t}nz to i16
  {t}mask = zext i16 {t}bits to i32
  {t}empty = icmp eq i16 {t}bits, 0
  br i1 {t}empty, label {t}advance, label {t}lane
{tag}lane:
  {t}live = phi i32 [ {t}mask, {t} ], [ {t}left, {t}continue ]
  {t}laneid = call i32 @llvm.cttz.i32(i32 {t}live, i1 true)
  {t}at = add i32 {t}pos, {t}laneid
  {t}offset = shl i32 {t}at, 2
  {t}b = add i32 {inner}, {t}offset
  {t}ob = zext i32 {t}b to i64
  {t}bp = getelementptr i8, ptr %mem, i64 {t}ob
  {t}word = load i32, ptr {t}bp, align 1, !tbaa !4
  {t}hit = icmp ne i32 {t}word, 0
  br i1 {t}hit, label {t}done, label {t}continue
{tag}continue:
  {t}less = sub i32 {t}live, 1
  {t}left = and i32 {t}less, {t}live
  {t}clear = icmp eq i32 {t}left, 0
  br i1 {t}clear, label {t}advance, label {t}lane
{tag}advance:
  {t}next = add i32 {t}pos, 16
  {t}again = icmp ne i32 {t}next, {t}end
  br i1 {t}again, label {t}, label {t}done
{tag}done:
  {t}skip = phi i32 [ 0, %{start} ], [ {t}at, {t}lane ], [ {t}next, {t}advance ]
  {t}bytes = shl i32 {t}skip, 2
  {t}index = add i32 {index}, {t}skip
  {t}outer = add i32 {outer}, {t}bytes
  {t}inner = add i32 {inner}, {t}bytes"#
        );
        args[p.index as usize] = format!("{t}index");
        args[p.outer as usize] = format!("{t}outer");
        args[p.inner as usize] = format!("{t}inner");
        self.cur = format!("{tag}done");
    }
}
