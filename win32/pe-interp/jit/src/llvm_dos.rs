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
                    self.spill_fpu(&format!("{}do", &me[1..]));
                    self.vec_out();
                }
                let (a, b) = (self.val(*a), self.val(*b));
                self.declare("declare i32 @tcir_dos(ptr, i32, i32, i32)".into());
                let _ = writeln!(
                    self.body,
                    "  {me} = call i32 @tcir_dos(ptr %st, i32 {id}, i32 {a}, i32 {b})"
                );
                if let (Some(_), Some(d)) = (state, self.depth) {
                    exchange(&mut self.body, d, true, &format!("{}di", &me[1..]));
                }
            }
            Op::DosDue => {
                let load = self.shared_load(Shared::MaxDepth);
                let _ = writeln!(
                    self.body,
                    "  {me}l = {load}
  {me}z = icmp eq i32 {me}l, 0
  {me} = zext i1 {me}z to i32"
                );
            }
            // Written by the guest's own thread alone (Op::Dos's services), so a plain load.
            Op::SegBase(sel) => {
                let sel = self.val(*sel);
                let _ = writeln!(
                    self.body,
                    "  {me}i = lshr i32 {sel}, 3
  {me}k = and i32 {me}i, 8191
  {me}x = zext i32 {me}k to i64
  {me}p = getelementptr inbounds [8192 x i32], ptr @tcir_seg_bases, i64 0, i64 {me}x
  {me} = load i32, ptr {me}p, align 4"
                );
            }
            _ => unreachable!("not a flat DOS op"),
        }
    }

    /// Whether a `size`-byte guest memory access at `addr` can overlap the VGA planar window
    /// (`0xA0000..0xB0000`) when `vga_planar` is enabled (issue #2852). Constant addresses outside
    /// `[0xA0000 - (size - 1), 0xB0000)` skip the check altogether.
    pub(super) fn vga_may_hit(&self, addr: V, size: u32) -> bool {
        if !self.vga_planar {
            return false;
        }
        if let Op::Const(k) = self.r.blocks[self.bi].ops[addr as usize] {
            let extra = size.saturating_sub(1);
            return k.wrapping_sub(0xA0000 - extra) < 0x10000 + extra;
        }
        true
    }

    /// Two-stage cold check for a `size`-byte access at `addr_val`:
    ///   1. `(addr_val.wrapping_sub(0xA0000 - (size - 1))) < 0x10000 + (size - 1)` (no global load
    ///      on ordinary RAM accesses), cold `!prof !19`
    ///   2. `load @tcir_vga_planar_active != 0`, cold `!prof !19`
    /// Returns `(slow, fast, done)` block labels with `slow` open at the cursor.
    fn vga_branch_prefix(
        &mut self,
        addr_val: &str,
        size: u32,
        me: &str,
    ) -> (String, String, String) {
        let extra = size.saturating_sub(1);
        let lo = (0xA0000u32 - extra) as i32;
        let span = (0x10000u32 + extra) as i32;
        let (chk, slow, fast, done) = (
            self.fresh("vgac"),
            self.fresh("vgas"),
            self.fresh("vgaf"),
            self.fresh("vgad"),
        );
        let load = self.shared_load(Shared::VgaPlanarActive);
        let _ = writeln!(
            self.body,
            "  {me}vo = sub i32 {addr_val}, {lo}\n  {me}vr = icmp ult i32 {me}vo, {span}\n  br i1 {me}vr, label %{chk}, label %{fast}, !prof !19"
        );
        self.label(chk);
        let _ = writeln!(
            self.body,
            "  {me}va = {load}\n  {me}von = icmp ne i8 {me}va, 0\n  br i1 {me}von, label %{slow}, label %{fast}, !prof !19"
        );
        self.label(slow.clone());
        (slow, fast, done)
    }

    /// Guarded 1-, 2-, or 4-byte guest load for `vga_planar`, defining `{me}l` (`i8`/`i16`/`i32`).
    pub(super) fn vga_load_scalar(
        &mut self,
        addr: V,
        size: u8,
        me: &str,
        vol: &str,
        tag: &str,
        ro: &str,
    ) {
        let t = ["", "i8", "i16", "", "i32"][size as usize];
        let a = self.val(addr);
        let decl = match size {
            1 => "declare i32 @tcir_vga_read_1(ptr, i32) cold",
            2 => "declare i32 @tcir_vga_read_2(ptr, i32) cold",
            4 => "declare i32 @tcir_vga_read_4(ptr, i32) cold",
            _ => unreachable!("unexpected vga load size {size}"),
        };
        self.declare(decl.into());
        let (slow, fast, done) = self.vga_branch_prefix(&a, u32::from(size), me);
        let _ = writeln!(
            self.body,
            "  {me}vs = call i32 @tcir_vga_read_{size}(ptr %st, i32 {a})"
        );
        let slow_v = if size == 4 {
            format!("{me}vs")
        } else {
            let _ = writeln!(self.body, "  {me}vst = trunc i32 {me}vs to {t}");
            format!("{me}vst")
        };
        let _ = writeln!(self.body, "  br label %{done}");
        self.label(fast.clone());
        let prev = self.cache_write;
        self.cache_write = false;
        let p = self.guest_ptr(addr, me, false);
        self.cache_write = prev;
        let _ = writeln!(
            self.body,
            "  {me}vf = load {vol}{t}, ptr {p}, align 1, !tbaa !4{tag}{ro}\n  br label %{done}"
        );
        self.label(done);
        let _ = writeln!(
            self.body,
            "  {me}l = phi {t} [ {slow_v}, %{slow} ], [ {me}vf, %{fast} ]"
        );
    }

    /// Guarded 1-, 2-, or 4-byte guest store for `vga_planar`.
    pub(super) fn vga_store_scalar(
        &mut self,
        addr: V,
        size: u8,
        x: &str,
        me: &str,
        vol: &str,
        tag: &str,
    ) {
        let t = ["", "i8", "i16", "", "i32"][size as usize];
        let a = self.val(addr);
        let decl = match size {
            1 => "declare void @tcir_vga_write_1(ptr, i32, i32) cold",
            2 => "declare void @tcir_vga_write_2(ptr, i32, i32) cold",
            4 => "declare void @tcir_vga_write_4(ptr, i32, i32) cold",
            _ => unreachable!("unexpected vga store size {size}"),
        };
        self.declare(decl.into());
        let (_slow, fast, done) = self.vga_branch_prefix(&a, u32::from(size), me);
        let _ = writeln!(
            self.body,
            "  call void @tcir_vga_write_{size}(ptr %st, i32 {a}, i32 {x})\n  br label %{done}"
        );
        self.label(fast);
        let prev = self.cache_write;
        self.cache_write = false;
        let p = self.guest_ptr(addr, me, false);
        self.cache_write = prev;
        if size == 4 {
            let _ = writeln!(
                self.body,
                "  store {vol}i32 {x}, ptr {p}, align 1, !tbaa !4{tag}\n  br label %{done}"
            );
        } else {
            let _ = writeln!(
                self.body,
                "  {me}t = trunc i32 {x} to {t}\n  store {vol}{t} {me}t, ptr {p}, align 1, !tbaa !4{tag}\n  br label %{done}"
            );
        }
        self.label(done);
    }

    /// Guarded 4-byte store to an already-evaluated i32 guest address and precomputed host slot
    /// (for `Op::Call` pushing its return address when `vga_planar` is active).
    pub(super) fn vga_store_raw_u32(&mut self, addr_val: &str, val: &str, me: &str, slot: &str) {
        self.declare("declare void @tcir_vga_write_4(ptr, i32, i32) cold".into());
        let (_slow, fast, done) = self.vga_branch_prefix(addr_val, 4, me);
        let _ = writeln!(
            self.body,
            "  call void @tcir_vga_write_4(ptr %st, i32 {addr_val}, i32 {val})\n  br label %{done}"
        );
        self.label(fast);
        let _ = writeln!(
            self.body,
            "  store i32 {val}, ptr {slot}, align 1, !tbaa !4\n  br label %{done}"
        );
        self.label(done);
    }

    /// Guarded 8-byte guest load for `vga_planar`, defining `dst` (`i64`).
    pub(super) fn vga_load_i64(
        &mut self,
        addr: V,
        me: &str,
        dst: &str,
        wide: bool,
        vol: &str,
        tag: &str,
        ro: &str,
    ) {
        let a = self.val(addr);
        self.declare("declare i32 @tcir_vga_read_4(ptr, i32) cold".into());
        let (slow, fast, done) = self.vga_branch_prefix(&a, 8, me);
        let _ = writeln!(
            self.body,
            "  {me}vlo = call i32 @tcir_vga_read_4(ptr %st, i32 {a})\n  {me}va4 = add i32 {a}, 4\n  {me}vhi = call i32 @tcir_vga_read_4(ptr %st, i32 {me}va4)\n  {me}vlo64 = zext i32 {me}vlo to i64\n  {me}vhi64 = zext i32 {me}vhi to i64\n  {me}vhis = shl i64 {me}vhi64, 32\n  {me}vs = or i64 {me}vhis, {me}vlo64\n  br label %{done}"
        );
        self.label(fast.clone());
        let prev = self.cache_write;
        self.cache_write = false;
        let p = if wide {
            self.wide_ptr(addr, me)
        } else {
            self.guest_ptr(addr, me, true)
        };
        self.cache_write = prev;
        let _ = writeln!(
            self.body,
            "  {me}vf = load {vol}i64, ptr {p}, align 1, !tbaa !4{tag}{ro}\n  br label %{done}"
        );
        self.label(done);
        let _ = writeln!(
            self.body,
            "  {dst} = phi i64 [ {me}vs, %{slow} ], [ {me}vf, %{fast} ]"
        );
    }

    /// Guarded 8-byte guest store for `vga_planar`, writing `val64` (`i64`).
    pub(super) fn vga_store_i64(
        &mut self,
        addr: V,
        val64: &str,
        me: &str,
        wide: bool,
        vol: &str,
        tag: &str,
    ) {
        let a = self.val(addr);
        self.declare("declare void @tcir_vga_write_4(ptr, i32, i32) cold".into());
        let (_slow, fast, done) = self.vga_branch_prefix(&a, 8, me);
        let _ = writeln!(
            self.body,
            "  {me}vlo = trunc i64 {val64} to i32\n  {me}vhis = lshr i64 {val64}, 32\n  {me}vhi = trunc i64 {me}vhis to i32\n  call void @tcir_vga_write_4(ptr %st, i32 {a}, i32 {me}vlo)\n  {me}va4 = add i32 {a}, 4\n  call void @tcir_vga_write_4(ptr %st, i32 {me}va4, i32 {me}vhi)\n  br label %{done}"
        );
        self.label(fast);
        let prev = self.cache_write;
        self.cache_write = false;
        let p = if wide {
            self.wide_ptr(addr, me)
        } else {
            self.guest_ptr(addr, me, true)
        };
        self.cache_write = prev;
        let _ = writeln!(
            self.body,
            "  store {vol}i64 {val64}, ptr {p}, align 1, !tbaa !4{tag}\n  br label %{done}"
        );
        self.label(done);
    }

    /// Guarded 16-byte guest load for `vga_planar`, defining `{me}v` (`<4 x i32>`).
    pub(super) fn vga_load_v4i32(&mut self, addr: V, me: &str, vol: &str, tag: &str, ro: &str) {
        let a = self.val(addr);
        self.declare("declare i32 @tcir_vga_read_4(ptr, i32) cold".into());
        let (slow, fast, done) = self.vga_branch_prefix(&a, 16, me);
        let mut lanes = Vec::with_capacity(4);
        for i in 0..4u32 {
            let ai = if i == 0 {
                a.clone()
            } else {
                let _ = writeln!(self.body, "  {me}va{i} = add i32 {a}, {}", i * 4);
                format!("{me}va{i}")
            };
            let _ = writeln!(
                self.body,
                "  {me}vw{i} = call i32 @tcir_vga_read_4(ptr %st, i32 {ai})"
            );
            lanes.push(format!("{me}vw{i}"));
        }
        let vec = pack_lanes(
            &mut self.body,
            &format!("{me}vsp"),
            &[
                lanes[0].clone(),
                lanes[1].clone(),
                lanes[2].clone(),
                lanes[3].clone(),
            ],
        );
        let _ = writeln!(self.body, "  br label %{done}");
        self.label(fast.clone());
        let prev = self.cache_write;
        self.cache_write = false;
        let p = self.wide_ptr(addr, me);
        self.cache_write = prev;
        let _ = writeln!(
            self.body,
            "  {me}vf = load {vol}<4 x i32>, ptr {p}, align 1, !tbaa !4{tag}{ro}\n  br label %{done}"
        );
        self.label(done);
        let _ = writeln!(
            self.body,
            "  {me}v = phi <4 x i32> [ {vec}, %{slow} ], [ {me}vf, %{fast} ]"
        );
    }

    /// Guarded 16-byte guest store for `vga_planar`, writing `vec` (`<4 x i32>`).
    pub(super) fn vga_store_v4i32(&mut self, addr: V, vec: &str, me: &str, vol: &str, tag: &str) {
        let a = self.val(addr);
        self.declare("declare void @tcir_vga_write_4(ptr, i32, i32) cold".into());
        let (_slow, fast, done) = self.vga_branch_prefix(&a, 16, me);
        for i in 0..4u32 {
            let ai = if i == 0 {
                a.clone()
            } else {
                let _ = writeln!(self.body, "  {me}va{i} = add i32 {a}, {}", i * 4);
                format!("{me}va{i}")
            };
            let _ = writeln!(
                self.body,
                "  {me}vw{i} = extractelement <4 x i32> {vec}, i32 {i}\n  call void @tcir_vga_write_4(ptr %st, i32 {ai}, i32 {me}vw{i})"
            );
        }
        let _ = writeln!(self.body, "  br label %{done}");
        self.label(fast);
        let prev = self.cache_write;
        self.cache_write = false;
        let p = self.wide_ptr(addr, me);
        self.cache_write = prev;
        let _ = writeln!(
            self.body,
            "  store {vol}<4 x i32> {vec}, ptr {p}, align 1, !tbaa !4{tag}\n  br label %{done}"
        );
        self.label(done);
    }

    /// Conditional store `{me}n` (for `Op::CmpXchg` / `Op::CmpXchg8`) guarded by `vga_planar`.
    pub(super) fn vga_store_on(&mut self, addr: V, size: u8, me: &str, val: &str) {
        let (yes, go) = (self.fresh("cxs"), self.fresh("cxg"));
        let _ = writeln!(self.body, "  br i1 {me}c, label %{yes}, label %{go}");
        self.label(yes);
        let prev = self.cache_write;
        self.cache_write = false;
        if size == 8 {
            self.vga_store_i64(addr, val, &format!("{me}s"), false, "", "");
        } else {
            self.vga_store_scalar(addr, size, val, &format!("{me}s"), "", "");
        }
        self.cache_write = prev;
        let _ = writeln!(self.body, "  br label %{go}");
        self.label(go);
    }
}
