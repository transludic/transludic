//! The flat DOS programs' ops (front_dos.rs; runtime tcir_dos.rs).

use super::*;

impl Lx<'_> {
    pub(super) fn dos_op(&mut self, me: &str, op: &Op) {
        match op {
            Op::Dos { id, a, b, state } => {
                if let Some(state) = state {
                    // A handler may read and change the whole CPU: all of it is in the
                    // runtime's meanwhile. The front end reads the parameters back.
                    self.invalidate_indirect();
                    self.commit_state(state);
                    self.fcw_note();
                    let mask = self.vmask;
                    vec_copy(&mut self.body, mask, false, &format!("{}do", &me[1..]));
                }
                let (a, b) = (self.val(*a), self.val(*b));
                self.declare("declare i32 @tcir_dos(ptr, i32, i32, i32)".into());
                let _ = writeln!(
                    self.body,
                    "  {me} = call i32 @tcir_dos(ptr %st, i32 {id}, i32 {a}, i32 {b})"
                );
                if state.is_some() {
                    let mask = self.vmask;
                    vec_copy(&mut self.body, mask, true, &format!("{}di", &me[1..]));
                }
            }
            Op::DosDue => {
                let _ = writeln!(
                    self.body,
                    "  {me}l = load atomic volatile i32, ptr @tcir_max_depth monotonic, align 4
  {me}z = icmp eq i32 {me}l, 0
  {me} = zext i1 {me}z to i32"
                );
            }
            Op::SegBase(sel) => {
                let sel = self.val(*sel);
                let _ = writeln!(
                    self.body,
                    "  {me}i = lshr i32 {sel}, 3
  {me}k = and i32 {me}i, 8191
  {me}x = zext i32 {me}k to i64
  {me}p = getelementptr inbounds [8192 x i32], ptr @tcir_seg_bases, i64 0, i64 {me}x
  {me} = load atomic i32, ptr {me}p monotonic, align 4"
                );
            }
            _ => unreachable!("not a flat DOS op"),
        }
    }
}
