//! Real-mode 16-bit DOS LLVM lowering (`front_real.rs`; `runtime/src/tcir_real.rs`).
//!
//! - Memory loads/stores inline a fast-path check for the VGA planar window (`0xA0000..0xB0000`)
//!   and `@tcir_vga_planar_active != 0`, routing planar Mode X accesses to
//!   `@tcir_vga_{read,write}_{1,2,4}` while keeping all other memory accesses direct on `%mem`.
//! - `Op::Dos` dispatches to `@tcir_real_{int,in,out,str_io,hlt,serve}` and `@tcir_dos` (IF ops).
//! - `Op::DivError` calls `@tcir_real_divide_error(ptr %st, i32 at_ip16, i32 next_ip16, i32 y,
//!   i32 op)` and exits with `EXIT_JUMP | handler_linear` when `INT 0` is hooked (#3157).

use super::*;
use runtime::tcir_dos::{CLI, IF_BIT, IN, INT, OUT8, OUT16, OUT32, SERVE, SET_IF, STI, STR_IO};

const REAL_HLT: u32 = 20;

impl Lx<'_> {
    /// Real-mode guest memory load with inline VGA planar fast-path guard.
    pub(super) fn real_load(&mut self, me: &str, size: u8, signed: bool, addr: V) {
        let t = ["", "i8", "i16", "", "i32"][size as usize];
        let a = self.val(addr);
        self.declare("@tcir_vga_planar_active = external global i32".into());
        self.declare(format!("declare i32 @tcir_vga_read_{size}(ptr, i32)"));
        let (chk, vga, plain, done) = (
            self.fresh("rvlc"),
            self.fresh("rvlv"),
            self.fresh("rvlp"),
            self.fresh("rvld"),
        );
        // Compute guest pointer before branching so `self.addrs` caches a dominating GEP
        // when a later op (e.g. `inc [mem]`) reuses the same address IR value.
        let p = self.guest_ptr(addr, me, false);
        let _ = writeln!(
            self.body,
            "  {me}d = sub i32 {a}, 655360\n  {me}w = icmp ult i32 {me}d, 65536\n  br i1 {me}w, label %{chk}, label %{plain}"
        );
        self.label(chk);
        let _ = writeln!(
            self.body,
            "  {me}a = load i32, ptr @tcir_vga_planar_active, align 4\n  {me}on = icmp ne i32 {me}a, 0\n  br i1 {me}on, label %{vga}, label %{plain}"
        );
        self.label(vga);
        let _ = writeln!(
            self.body,
            "  {me}vr = call i32 @tcir_vga_read_{size}(ptr %st, i32 {a}) cold"
        );
        let vga_val = if signed && size < 4 {
            let _ = writeln!(
                self.body,
                "  {me}vt = trunc i32 {me}vr to {t}\n  {me}vs = sext {t} {me}vt to i32"
            );
            format!("{me}vs")
        } else {
            format!("{me}vr")
        };
        let vga_end = self.cur.clone();
        let _ = writeln!(self.body, "  br label %{done}");

        self.label(plain);
        let vol = self.guest_volatile();
        let _ = writeln!(
            self.body,
            "  {me}l = load {vol}{t}, ptr {p}, align 1, !tbaa !4"
        );
        let plain_val = if size == 4 {
            format!("{me}l")
        } else {
            let e = if signed { "sext" } else { "zext" };
            let _ = writeln!(self.body, "  {me}pe = {e} {t} {me}l to i32");
            format!("{me}pe")
        };
        let plain_end = self.cur.clone();
        let _ = writeln!(self.body, "  br label %{done}");

        self.label(done);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {vga_val}, %{vga_end} ], [ {plain_val}, %{plain_end} ]"
        );
    }

    /// Real-mode guest memory store with inline VGA planar fast-path guard.
    pub(super) fn real_store(&mut self, me: &str, size: u8, addr: V, val: V) {
        let t = ["", "i8", "i16", "", "i32"][size as usize];
        let a = self.val(addr);
        let x = self.val(val);
        self.declare("@tcir_vga_planar_active = external global i32".into());
        self.declare(format!(
            "declare void @tcir_vga_write_{size}(ptr, i32, i32)"
        ));
        let (chk, vga, plain, done) = (
            self.fresh("rvsc"),
            self.fresh("rvsv"),
            self.fresh("rvsp"),
            self.fresh("rvsd"),
        );
        let p = self.guest_ptr(addr, me, false);
        let _ = writeln!(
            self.body,
            "  {me}d = sub i32 {a}, 655360\n  {me}w = icmp ult i32 {me}d, 65536\n  br i1 {me}w, label %{chk}, label %{plain}"
        );
        self.label(chk);
        let _ = writeln!(
            self.body,
            "  {me}a = load i32, ptr @tcir_vga_planar_active, align 4\n  {me}on = icmp ne i32 {me}a, 0\n  br i1 {me}on, label %{vga}, label %{plain}"
        );
        self.label(vga);
        let _ = writeln!(
            self.body,
            "  call void @tcir_vga_write_{size}(ptr %st, i32 {a}, i32 {x}) cold\n  br label %{done}"
        );

        self.label(plain);
        let vol = self.guest_volatile();
        if size == 4 {
            let _ = writeln!(
                self.body,
                "  store {vol}i32 {x}, ptr {p}, align 1, !tbaa !4"
            );
        } else {
            let _ = writeln!(
                self.body,
                "  {me}t = trunc i32 {x} to {t}\n  store {vol}{t} {me}t, ptr {p}, align 1, !tbaa !4"
            );
        }
        let _ = writeln!(self.body, "  br label %{done}");
        self.label(done);
    }

    /// Real-mode `Op::Dos` and `Op::DosDue` lowering.
    pub(super) fn real_dos_op(&mut self, me: &str, op: &Op) {
        match op {
            Op::Dos { id, a, b, state } => {
                if let Some(state) = state {
                    self.invalidate_indirect();
                    self.commit_state(state);
                    self.spill_fpu(&format!("{}do", &me[1..]));
                    self.vec_out();
                }
                let (a, b) = (self.val(*a), self.val(*b));
                match *id {
                    INT => {
                        self.declare("declare i32 @tcir_real_int(ptr, i32, i32)".into());
                        let _ = writeln!(
                            self.body,
                            "  {me} = call i32 @tcir_real_int(ptr %st, i32 {a}, i32 {b})"
                        );
                    }
                    IN => {
                        self.declare("declare i32 @tcir_real_in(ptr, i32, i32)".into());
                        let _ = writeln!(
                            self.body,
                            "  {me} = call i32 @tcir_real_in(ptr %st, i32 {a}, i32 {b})"
                        );
                    }
                    OUT8 | OUT16 | OUT32 => {
                        let bits = match *id {
                            OUT8 => 8,
                            OUT16 => 16,
                            _ => 32,
                        };
                        self.declare("declare void @tcir_real_out(ptr, i32, i32, i32)".into());
                        let _ = writeln!(
                            self.body,
                            "  call void @tcir_real_out(ptr %st, i32 {a}, i32 {bits}, i32 {b})\n  {me} = add i32 0, 0"
                        );
                    }
                    STR_IO => {
                        self.declare("declare void @tcir_real_str_io(ptr, i32)".into());
                        let _ = writeln!(
                            self.body,
                            "  call void @tcir_real_str_io(ptr %st, i32 {a})\n  {me} = add i32 0, 0"
                        );
                    }
                    REAL_HLT => {
                        self.declare("declare void @tcir_real_hlt(ptr, i32)".into());
                        let _ = writeln!(
                            self.body,
                            "  call void @tcir_real_hlt(ptr %st, i32 {a})\n  {me} = add i32 0, 0"
                        );
                    }
                    SERVE => {
                        self.declare("declare void @tcir_real_serve(ptr)".into());
                        let _ = writeln!(
                            self.body,
                            "  call void @tcir_real_serve(ptr %st)\n  {me} = add i32 0, 0"
                        );
                    }
                    CLI | STI | IF_BIT | SET_IF => {
                        self.declare("declare i32 @tcir_dos(ptr, i32, i32, i32)".into());
                        let _ = writeln!(
                            self.body,
                            "  {me} = call i32 @tcir_dos(ptr %st, i32 {id}, i32 {a}, i32 {b})"
                        );
                    }
                    other => unreachable!("unexpected real-mode Op::Dos id {other}"),
                }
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
            _ => unreachable!("not a real-mode DOS op"),
        }
    }

    /// Real-mode `Op::DivError` lowering (#3157): calls `@tcir_real_divide_error(st, at_ip16,
    /// next_ip16, y, op)`. If it returns `(CS << 4) + next_ip16`, resumes inline with the
    /// truncated quotient/remainder; otherwise exits with `EXIT_JUMP | handler_linear` to run
    /// the hooked `INT 0` handler.
    pub(super) fn real_div_error(
        &mut self,
        me: &str,
        v: usize,
        end: usize,
        bad: V,
        y: V,
        op: u32,
        at: u32,
        next: u32,
        state: &[V; NP],
    ) -> usize {
        self.declare("declare i32 @tcir_real_divide_error(ptr, i32, i32, i32, i32)".into());
        let normal = self.cur.clone();
        let (b, y) = (self.val(bad), self.val(y));
        let (de, int0, back, go) = (
            self.fresh("rde"),
            self.fresh("rde0"),
            self.fresh("rdeb"),
            self.fresh("rdeg"),
        );
        let _ = writeln!(
            self.body,
            "  {me}c = icmp ne i32 {b}, 0\n  br i1 {me}c, label %{de}, label %{go}"
        );
        self.label(de);
        self.invalidate_indirect();
        self.commit_state(state);
        let tag = &me[1..];
        self.spill_fpu(&format!("{tag}do"));
        self.vec_leave();
        // Compute expected resume linear address ((CS as u32) << 4) + next_ip16 before the call
        // (hooked INT 0 updates CS in %st to the handler's segment).
        let _ = writeln!(
            self.body,
            "  {me}csp = getelementptr inbounds i8, ptr %st, i64 {TC_SREGS}\n  {me}cs16 = load i16, ptr {me}csp, align 2, !tbaa !2\n  {me}cs = zext i16 {me}cs16 to i32\n  {me}csb = shl i32 {me}cs, 4\n  {me}exp = add i32 {me}csb, {}",
            next as i32
        );
        let _ = writeln!(
            self.body,
            "  {me}r = call i32 @tcir_real_divide_error(ptr %st, i32 {}, i32 {}, i32 {y}, i32 {op}) cold",
            at as i32, next as i32
        );
        let _ = writeln!(
            self.body,
            "  {me}u = icmp ne i32 {me}r, {me}exp\n  br i1 {me}u, label %{int0}, label %{back}"
        );
        self.label(int0);
        self.ret_tc(EXIT_JUMP, &format!("{me}r"));

        self.label(back);
        self.vec_back();
        self.reload_fcc(&format!("{tag}rfcc"));
        if let Some(d) = self.depth {
            exchange(&mut self.body, d, true, &format!("{tag}di"));
        }
        let mut phis = String::new();
        let ops = &self.r.blocks[self.bi].ops[..end];
        let mut merged_until = v + 1;
        while let [Op::LoadState(off), Op::Select(c, loaded, value), ..] = &ops[merged_until..] {
            if *c != bad || *loaded as usize != merged_until || *value as usize >= v {
                break;
            }
            let old = self.val(*value);
            let resumed = self.load_state(*off);
            let dst = self.val((merged_until + 1) as V);
            let _ = writeln!(
                phis,
                "  {dst} = phi i32 [ {old}, %{normal} ], [ {resumed}, %{} ]",
                self.cur
            );
            merged_until += 2;
        }
        let _ = writeln!(self.body, "  br label %{go}");
        self.label(go);
        self.body.push_str(&phis);
        merged_until
    }
}
