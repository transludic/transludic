//! Compare a prefix of two byte strings after a successful scalar pair.
//! Only skip complete, nonzero, equal pairs. The scalar path handles all exits.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Const(u32),
    Reg(u32, u32), // original register plus displacement
    High(u32),
    Low(u32, u32, u32), // original register with its low byte replaced
    Byte(u32, u32),     // memory at register plus displacement
    Different(u32, u32, u32),
    Test(Bin, u32, u32),
    Other,
}

fn combine(op: Bin, x: Part, y: Part) -> Part {
    use Part::*;
    match (op, x, y) {
        (Bin::Add, Reg(k, 0), Const(d)) => Reg(k, d),
        (Bin::And, Reg(k, 0) | Low(k, ..), Const(0xffff_ff00)) => High(k),
        (Bin::Or, High(k), Byte(a, d)) => Low(k, a, d),
        (Bin::And, Low(_, a, d), Const(255)) => Byte(a, d),
        (Bin::And, Byte(..), Const(255)) => x,
        (Bin::And, Byte(..), _) if x == y => x,
        (Bin::Ne, Byte(a, d), Byte(b, e)) if d == e => Different(a, b, d),
        (Bin::Eq | Bin::Ne, Byte(a, d), Const(0)) => Test(op, a, d),
        _ => Other,
    }
}

/// The skipped iterations may change scratch low bytes. Every use of
/// their incoming values, including either exit of the first comparison,
/// must discard those bits before they can affect anything.
fn discards_low(ops: &[Op], k: u32) -> bool {
    ops.iter().all(|op| {
        if let Op::Bin(Bin::And, _, mask) = *op
            && matches!(ops[mask as usize], Op::Const(0xffff_ff00))
        {
            return true;
        }
        let mut read = false;
        x87win::inputs(op, |v| {
            read |= matches!(ops[v as usize], Op::Param(j) if j == k)
        });
        !read
    })
}

fn pointers(r: &Region, head: usize, latch: usize) -> Option<(usize, usize)> {
    use Part::*;
    // A comparison may have several incoming edges. Only its own
    // nonzero test can branch back after both bytes have matched.
    if !matches!(r.blocks[latch].ops.as_slice(), [.., Op::BrIf(_, Target::Block(e)), Op::Br(_)] if e.to as usize == head)
    {
        return None;
    }
    let mut args: [Part; NP] = std::array::from_fn(|k| Reg(k as u32, 0));
    let mut pointers = None;
    // Follow the two mismatch and two NUL tests along their success
    // edges, irrespective of how the region numbers the blocks.
    let mut current = head;
    for i in 0..4 {
        if (i == 3) != (current == latch) {
            return None;
        }
        let block = &r.blocks[current];
        let [
            ops @ ..,
            Op::BrIf(cond, Target::Block(yes)),
            Op::Br(Target::Block(no)),
        ] = block.ops.as_slice()
        else {
            return None;
        };
        let (next, stop) = if i == 3 { (yes, no) } else { (no, yes) };
        // Limit the prefix to terminal comparisons. Short probes and
        // rechecks inside a search seldom amortize the page guards.
        if !matches!(r.blocks[stop.to as usize].ops.as_slice(),
            [body @ .., Op::Br(Target::Out(x))] if x.kind == EXIT_RET
                && !body.iter().any(|op| matches!(op, Op::BrIf(..))))
        {
            return None;
        }
        if next.poll.is_some() || ops.len() > 96 {
            return None;
        }
        let mut values = Vec::with_capacity(ops.len());
        let mut loads = 0;
        for op in ops {
            let val = |v: V| values[v as usize];
            let part = match *op {
                Op::Const(c) => Const(c),
                Op::Param(k) => args[k as usize],
                Op::Bin(
                    k @ (Bin::Add
                    | Bin::Sub
                    | Bin::And
                    | Bin::Or
                    | Bin::Xor
                    | Bin::Shl
                    | Bin::ShrU
                    | Bin::Eq
                    | Bin::Ne
                    | Bin::LtU),
                    a,
                    b,
                ) => combine(k, val(a), val(b)),
                Op::Popcnt(_) | Op::Eqz(_) => Other,
                Op::Load {
                    size: 1,
                    signed: false,
                    addr,
                } if i % 2 == 0 => {
                    let Reg(k, d) = val(addr) else { return None };
                    loads += 1;
                    Byte(k, d)
                }
                _ => return None,
            };
            values.push(part);
        }
        // There are exactly two reads in each comparison. Their addresses
        // are also the operands of its mismatch test. The next block
        // checks one of the equal bytes for termination.
        match (i, values[*cond as usize]) {
            (0, Different(a, b, 0)) if a != b && loads == 2 => pointers = Some((a, b)),
            (2, Different(a, b, 1)) if Some((a, b)) == pointers && loads == 2 => {}
            (1, Test(Bin::Eq, k, 0)) | (3, Test(Bin::Ne, k, 1))
                if pointers.is_some_and(|(a, b)| k == a || k == b) => {}
            _ => return None,
        }
        current = next.to as usize;
        args = next.args.map(|v| values[v as usize]);
    }
    let (a, b) = pointers?;
    if args[P_FLAGS as usize] != Reg(P_FLAGS, 0) || args[P_ESP as usize] != Reg(P_ESP, 0) {
        return None;
    }
    for (k, arg) in args.into_iter().enumerate() {
        let k = k as u32;
        if k == a || k == b {
            if arg != Reg(k, 2) {
                return None;
            }
        } else if arg != Reg(k, 0)
            && !(matches!(arg, Low(j, ..) if j == k) && discards_low(&r.blocks[head].ops, k))
        {
            return None;
        }
    }
    Some((a as usize, b as usize))
}

pub(super) fn prefix(lx: &mut Lx<'_>, to: B, args: &mut [String]) -> bool {
    // The first two bytes often settle the result. Delay page checks
    // until the loop takes the proven pair's backedge. The scalar path
    // then rechecks the stopping pair as usual, and a long match can
    // take this fast path again with fresh addresses and scheduler mode.
    let Some((a, b)) = pointers(lx.r, to as usize, lx.bi) else {
        return false;
    };
    let tag = lx.fresh("bytecmp");
    let t = format!("%{tag}");
    let (x, y, start) = (&args[a], &args[b], &lx.cur);
    // Both first bytes are required. Never read across either a guest
    // page or a host page, even when the allocation isn't page aligned.
    let _ = writeln!(
        lx.body,
        r#"  {t}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  {t}serial = icmp eq i8 {t}mode, 0
  {t}ax = zext i32 {x} to i64
  {t}ay = zext i32 {y} to i64
  {t}px = getelementptr i8, ptr %mem, i64 {t}ax
  {t}py = getelementptr i8, ptr %mem, i64 {t}ay
  {t}hx = ptrtoint ptr {t}px to i32
  {t}hy = ptrtoint ptr {t}py to i32
  {t}ox = and i32 {x}, 4095
  {t}oy = and i32 {y}, 4095
  {t}ux = and i32 {t}hx, 4095
  {t}uy = and i32 {t}hy, 4095
  {t}gx = icmp ule i32 {t}ox, 4080
  {t}gy = icmp ule i32 {t}oy, 4080
  {t}sx = icmp ule i32 {t}ux, 4080
  {t}sy = icmp ule i32 {t}uy, 4080
  {t}guest = and i1 {t}gx, {t}gy
  {t}host = and i1 {t}sx, {t}sy
  {t}fits = and i1 {t}guest, {t}host
  {t}ok = and i1 {t}serial, {t}fits
  br i1 {t}ok, label {t}compare, label {t}resume
{tag}compare:
  {t}vx = load <16 x i8>, ptr {t}px, align 1, !tbaa !4
  {t}vy = load <16 x i8>, ptr {t}py, align 1, !tbaa !4
  {t}equal = icmp eq <16 x i8> {t}vx, {t}vy
  {t}nz = icmp ne <16 x i8> {t}vx, zeroinitializer
  {t}same = and <16 x i1> {t}equal, {t}nz
  {t}bits = bitcast <16 x i1> {t}same to i16
  {t}mask = zext i16 {t}bits to i32
  {t}stop = xor i32 {t}mask, -1
  {t}count = call i32 @llvm.cttz.i32(i32 {t}stop, i1 true)
  {t}even = and i32 {t}count, 30
  {t}dx = add i32 {x}, {t}even
  {t}dy = add i32 {y}, {t}even
  br label {t}resume
{tag}resume:
  {t}x = phi i32 [ {x}, %{start} ], [ {t}dx, {t}compare ]
  {t}y = phi i32 [ {y}, %{start} ], [ {t}dy, {t}compare ]"#
    );
    args[a] = format!("{t}x");
    args[b] = format!("{t}y");
    lx.cur = format!("{tag}resume");
    true
}
