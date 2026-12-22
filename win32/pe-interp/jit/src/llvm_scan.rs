//! Recognize byte-at-a-time scans for a zero terminator. Only accelerate
//! edges entering a scan or a copy. A side entry still runs the scalar loop.
use super::*;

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

impl Lx<'_> {
    pub(super) fn scan_prefix(&mut self, to: B, args: &mut [String]) {
        if self.tc.is_none() || to as usize == self.bi {
            return;
        }
        let Some((ptr, copy)) = scan(&self.r.blocks[to as usize], to) else {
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
    fn copy_prefix(&mut self, ptr: u32, delta: u32, args: &mut [String]) {
        let tag = self.fresh("copy");
        let start = &self.cur;
        let p = &args[ptr as usize];
        let d = &args[delta as usize];
        let t = format!("%{tag}");
        let _ = writeln!(
            self.body,
            r#"  {t}far = icmp uge i32 {d}, 16
  br label {t}
{tag}:
  {t}pos = phi i32 [ {p}, %{start} ], [ {t}next, {t}write ]
  {t}page = and i32 {t}pos, 4095
  {t}fits = icmp ule i32 {t}page, 4080
  {t}dest = add i32 {t}pos, {d}
  {t}linear = icmp ule i32 {t}dest, -16
  {t}canread = and i1 {t}far, {t}fits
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
