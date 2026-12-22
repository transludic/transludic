//! Recognize byte-at-a-time scans for a zero terminator. Only accelerate
//! edges entering a pure scan. A side entry still runs the scalar loop.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Const(u32),
    Reg(u32),
    High(u32),
    Next(u32),
    Byte,
    LowByte(u32),
    Nonzero,
}

/// Prove that each iteration advances a single pointer and can only
/// replace a low byte with the current input. Replaying the last iteration
/// from the original registers then reconstructs every live result.
fn scan(block: &Block, to: B) -> Option<u32> {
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
            Op::Bin(op, a, b) => match (op, val(a), val(b)) {
                (Bin::And, Reg(k), Const(0xffffff00)) => High(k),
                (Bin::And, LowByte(_), Const(255)) | (Bin::And, Byte, Const(255) | Byte) => Byte,
                (Bin::Or, High(k), Byte) => LowByte(k),
                (Bin::Add, Reg(k), Const(1)) => Next(k),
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
    Some(ptr)
}

impl Lx<'_> {
    pub(super) fn scan_prefix(&mut self, to: B, args: &mut [String]) {
        if self.tc.is_none() || to as usize == self.bi {
            return;
        }
        let Some(ptr) = scan(&self.r.blocks[to as usize], to) else {
            return;
        };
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
}
