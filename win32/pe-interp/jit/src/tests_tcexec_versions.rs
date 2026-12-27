//! The copies of inner loops under run-time alias checks (tcir_build.rs `separate_loops`): which
//! loops get one, and that the checks hold wherever the fixed address and the arrays lie. The
//! guest's 4 GB are a mapping of their own. Expected values: `model`, the loop's accesses one
//! after the other with 32-bit addresses (Intel SDM vol. 1 3.3.7).

use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, STACK, assemble, b, blocks_of, load, lower_leaf, stubs,
};
use crate::tests_tcexec_opt::build::separate_loops;
use crate::tests_tcexec_rep::optimized;
use crate::tests_tcexec_x87wrap::Guest;
use crate::{ir, llvm};

/// An optimized loop that adds to a fixed address and reads an array, with `extra` in it.
fn text(extra: &str) -> String {
    format!(
        "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {{
entry:
  %r = load i32, ptr %st, align 4
  %ra = zext i32 %r to i64
  %rp = getelementptr i8, ptr %mem, i64 %ra
  br label %b1

b1:                                               ; preds = %b1, %entry
  %i = phi i32 [ %r, %entry ], [ %i2, %b1 ]
  %n = phi i32 [ 9, %entry ], [ %n2, %b1 ]
  %i2 = add i32 %i, 4
  %ia = zext i32 %i to i64
  %ip = getelementptr i8, ptr %mem, i64 %ia
  %x = load i32, ptr %ip, align 1
  %s = load i32, ptr %rp, align 1
{extra}  %t = add i32 %s, %x
  store i32 %t, ptr %rp, align 1
  %n2 = add i32 %n, -1
  %c = icmp eq i32 %n2, 0
  br i1 %c, label %b2, label %b1

b2:                                               ; preds = %b1
  ret i64 0
}}
"
    )
}

/// The two addresses get a base each, and nothing else changes. Calls, barriers and volatile
/// or atomic accesses keep a loop as it is, as do its size and a fixed address nothing else in
/// the loop can overlap.
#[test]
fn the_loops_that_get_bases() {
    let plain = text("");
    let out = separate_loops(&plain).expect("the plain loop");
    assert_eq!(out.matches(" = call ptr @llvm.ptr.annotation").count(), 2);
    assert!(!out.contains("getelementptr i8, ptr %mem"), "{out}");
    let mut back = out.replace("ptr %own_base0, ", "ptr %mem, ");
    back = back.replace("ptr %own_base1, ", "ptr %mem, ");
    let kept: Vec<&str> = plain.lines().collect();
    let of_old = back.lines().filter(|l| kept.contains(l)).count();
    assert_eq!(of_old, kept.len(), "{out}");
    let small = "  %q = load i32, ptr %ip, align 1\n".repeat(80);
    assert!(separate_loops(&text(&small)).is_some());
    for extra in [
        "  call void @tcir_safepoint()\n",
        "  call void asm sideeffect \"\", \"~{memory}\"()\n",
        "  %q = load atomic i32, ptr @tcir_safepoint_requests monotonic, align 4\n",
        "  %q = load volatile i32, ptr %ip, align 1\n",
        &small.repeat(2),
    ] {
        assert_eq!(separate_loops(&text(extra)), None, "{extra}");
    }
    let alone = plain.replace("load i32, ptr %ip", "load i32, ptr %rp");
    assert_eq!(separate_loops(&alone), None);
    // Elements of the same array: a constant apart is the same root.
    let array = plain.replace("zext i32 %r to", "zext i32 %i to");
    assert_eq!(separate_loops(&array), None);
    // Already-versioned fallback loop.
    let orig = plain.replace("b1", "b1.lver.orig");
    assert_eq!(separate_loops(&orig), None);
    // Single access to the fixed address (read-only scalar load, not unrolled or RMW).
    let single_load = plain
        .replace("  %s = load i32, ptr %rp, align 1\n", "")
        .replace(
            "%t = add i32 %s, %x",
            "%s = load i32, ptr %rp, align 1\n  %t = add i32 %s, %x",
        )
        .replace(
            "store i32 %t, ptr %rp, align 1",
            "store i32 %t, ptr %ip, align 1",
        );
    assert_eq!(separate_loops(&single_load), None);
    // Write-only loop with no loop-varying load (initialization loop).
    let write_only = plain
        .replace("  %x = load i32, ptr %ip, align 1\n", "")
        .replace(
            "%t = add i32 %s, %x",
            "%t = add i32 %s, 1\n  store i32 %t, ptr %ip, align 1",
        );
    assert_eq!(separate_loops(&write_only), None);
    // An unchosen loop that exits into a chosen loop, and one that already carries `!llvm.loop`,
    // must both receive `llvm.loop.licm_versioning.disable`.
    let big_body = "  %q = add i32 %j, 1\n".repeat(130);
    let multi = format!(
        "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {{
entry:
  %r = load i32, ptr %st, align 4
  %ra = zext i32 %r to i64
  %rp = getelementptr i8, ptr %mem, i64 %ra
  br label %big

big:                                              ; preds = %big, %entry
  %j = phi i32 [ 9, %entry ], [ %j2, %big ]
{big_body}  %j2 = add i32 %j, -1
  %jc = icmp eq i32 %j2, 0
  br i1 %jc, label %b1, label %big

b1:                                               ; preds = %b1, %big
  %i = phi i32 [ %r, %big ], [ %i2, %b1 ]
  %n = phi i32 [ 9, %big ], [ %n2, %b1 ]
  %i2 = add i32 %i, 4
  %ia = zext i32 %i to i64
  %ip = getelementptr i8, ptr %mem, i64 %ia
  %x = load i32, ptr %ip, align 1
  %s = load i32, ptr %rp, align 1
  %t = add i32 %s, %x
  store i32 %t, ptr %rp, align 1
  %n2 = add i32 %n, -1
  %c = icmp eq i32 %n2, 0
  br i1 %c, label %epil, label %b1

epil:                                             ; preds = %epil, %b1
  %k = phi i32 [ 3, %b1 ], [ %k2, %epil ]
  %k2 = add i32 %k, -1
  %kc = icmp eq i32 %k2, 0
  br i1 %kc, label %b2, label %epil, !llvm.loop !1

b2:                                               ; preds = %epil
  ret i64 0
}}
!1 = distinct !{{!1, !2}}
!2 = !{{!\"llvm.loop.isvectorized\", i32 1}}
"
    );
    let out = separate_loops(&multi).expect("multi-loop module");
    let big_br = out
        .lines()
        .find(|l| l.contains("label %b1, label %big"))
        .unwrap();
    assert!(
        big_br.contains("!llvm.loop !"),
        "big loop not disabled:\n{out}"
    );
    let epil_br = out
        .lines()
        .find(|l| l.contains("label %b2, label %epil"))
        .unwrap();
    assert!(
        !epil_br.contains("!llvm.loop !1"),
        "epil kept old loop md:\n{out}"
    );
    let epil_id = epil_br.split("!llvm.loop !").nth(1).unwrap().trim();
    let epil_md = out
        .lines()
        .find(|l| l.starts_with(&format!("!{epil_id} = ")))
        .unwrap();
    assert!(
        epil_md.contains("!2"),
        "lost existing loop metadata:\n{out}"
    );
    assert!(
        out.contains("llvm.loop.licm_versioning.disable"),
        "missing disable metadata:\n{out}"
    );
    let b1_br = out
        .lines()
        .find(|l| l.contains("label %epil, label %b1"))
        .unwrap();
    assert!(
        !b1_br.contains("!llvm.loop"),
        "chosen loop was disabled:\n{out}"
    );
    // At most VERSIONED_PER_FN (2) loops per function, keeping the highest-hit loops.
    let three = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {
entry:
  %r = load i32, ptr %st, align 4
  %ra = zext i32 %r to i64
  %rp = getelementptr i8, ptr %mem, i64 %ra
  br label %l1

l1:                                               ; preds = %l1, %entry
  %i1 = phi i32 [ %r, %entry ], [ %i1n, %l1 ]
  %i1n = add i32 %i1, 4
  %a1 = zext i32 %i1 to i64
  %p1 = getelementptr i8, ptr %mem, i64 %a1
  %x1 = load i32, ptr %p1, align 1
  store i32 %x1, ptr %rp, align 1
  %c1 = icmp eq i32 %i1n, 0
  br i1 %c1, label %l2, label %l1

l2:                                               ; preds = %l2, %l1
  %i2 = phi i32 [ %r, %l1 ], [ %i2n, %l2 ]
  %i2n = add i32 %i2, 4
  %a2 = zext i32 %i2 to i64
  %p2 = getelementptr i8, ptr %mem, i64 %a2
  %x2 = load i32, ptr %p2, align 1
  %s2 = load i32, ptr %rp, align 1
  %t2 = add i32 %s2, %x2
  store i32 %t2, ptr %rp, align 1
  %c2 = icmp eq i32 %i2n, 0
  br i1 %c2, label %l3, label %l2

l3:                                               ; preds = %l3, %l2
  %i3 = phi i32 [ %r, %l2 ], [ %i3n, %l3 ]
  %i3n = add i32 %i3, 4
  %a3 = zext i32 %i3 to i64
  %p3 = getelementptr i8, ptr %mem, i64 %a3
  %x3 = load i32, ptr %p3, align 1
  %s3 = load i32, ptr %rp, align 1
  %t3 = add i32 %s3, %x3
  store i32 %t3, ptr %rp, align 1
  %c3 = icmp eq i32 %i3n, 0
  br i1 %c3, label %done, label %l3

done:                                             ; preds = %l3
  ret i64 0
}
";
    let out = separate_loops(three).expect("three-loop module");
    let l1_br = out
        .lines()
        .find(|l| l.contains("label %l2, label %l1"))
        .unwrap();
    let l2_br = out
        .lines()
        .find(|l| l.contains("label %l3, label %l2"))
        .unwrap();
    let l3_br = out
        .lines()
        .find(|l| l.contains("label %done, label %l3"))
        .unwrap();
    assert!(
        l1_br.contains("!llvm.loop !"),
        "lowest-hit loop not disabled:\n{out}"
    );
    assert!(
        !l2_br.contains("!llvm.loop"),
        "l2 unexpectedly disabled:\n{out}"
    );
    assert!(
        !l3_br.contains("!llvm.loop"),
        "l3 unexpectedly disabled:\n{out}"
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// `[ebx] += [esi] * [edi]`.
    Sum,
    /// `[esi + k] += [ebx] * [edi + k]` for two elements (repeated invariant load).
    Scale,
    /// `[esi] += [ebx] * [edi]` (single read-only invariant load: near miss, not versioned).
    Single,
    /// `[esi] += [ebx] * [edi]` for four floats at a time, on the x87 stack.
    Row,
    /// `[ebx] -= [esi] * [edi]` while the trips are below `[ebp]`.
    Bound,
}

/// The loop, stepping by a constant, or by EDX.
fn body(shape: Shape, step: Option<i32>) -> crate::tests_exec::Asm {
    b(move |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        match shape {
            Shape::Sum => {
                a.mov(eax, dword_ptr(esi))?;
                a.imul_2(eax, dword_ptr(edi))?;
                a.add(dword_ptr(ebx), eax)?;
            }
            Shape::Scale => {
                for k in [0, 4] {
                    a.mov(eax, dword_ptr(ebx))?;
                    a.imul_2(eax, dword_ptr(edi + k))?;
                    a.add(dword_ptr(esi + k), eax)?;
                }
            }
            Shape::Single => {
                a.mov(eax, dword_ptr(ebx))?;
                a.imul_2(eax, dword_ptr(edi))?;
                a.add(dword_ptr(esi), eax)?;
            }
            Shape::Bound => {
                a.mov(eax, dword_ptr(esi))?;
                a.imul_2(eax, dword_ptr(edi))?;
                a.sub(dword_ptr(ebx), eax)?;
            }
            Shape::Row => {
                for k in [0, 4, 8, 12] {
                    a.fld(dword_ptr(ebx))?;
                    a.fmul(dword_ptr(edi + k))?;
                    a.fadd(dword_ptr(esi + k))?;
                    a.fstp(dword_ptr(esi + k))?;
                }
            }
        }
        match step {
            Some(step) => {
                a.add(esi, step)?;
                a.add(edi, step)?;
            }
            None => {
                a.add(esi, edx)?;
                a.add(edi, edx)?;
            }
        }
        if shape == Shape::Bound {
            a.inc(ecx)?;
            a.cmp(ecx, dword_ptr(ebp))?;
            a.jb(again)?;
        } else {
            a.dec(ecx)?;
            a.jnz(again)?;
        }
        a.ret()
    })
}

struct Case {
    shape: Shape,
    /// ESI, EDI, EBX, EBP.
    at: [u32; 4],
    step: u32,
    trips: u32,
}

impl Case {
    /// The dwords around each address the loop uses.
    fn dwords(&self) -> impl Iterator<Item = u32> {
        let ([x, y, r, _], step) = (self.at, self.step);
        let trips = (0..self.trips).map(move |k| step.wrapping_mul(k));
        let used = trips.flat_map(move |d| [x.wrapping_add(d), y.wrapping_add(d), r]);
        used.flat_map(|p| [-4i32, 0, 4, 8, 12, 16].map(|d| (p & !3).wrapping_add_signed(d)))
    }
}

/// Everything the loop may write, and the page behind the guest's memory.
fn bytes(guest: &Guest, c: &Case) -> Vec<u8> {
    let mut all = Vec::new();
    for (addr, len) in [
        (0, 512),
        (WRAP - 512, 512 + 64 + 4096),
        (DATA - 256, 1024),
        (FAR - 64, 256),
    ] {
        all.extend_from_slice(unsafe { std::slice::from_raw_parts(guest.at::<u8>(addr), len) });
    }
    for at in c.dwords() {
        all.extend(unsafe { guest.at::<[u8; 4]>(at).read_unaligned() });
    }
    all
}

fn reset(guest: &Guest, c: &Case) {
    for at in c.dwords() {
        unsafe { guest.at::<u32>(at).write_unaligned(0x55) };
    }
    for part in [0, WRAP - 192, DATA - 256, DATA, FAR - 64] {
        for i in 0..64 {
            let v = if c.shape == Shape::Bound {
                1
            } else {
                0x0103_0507 * i + 3
            };
            unsafe { guest.at::<u32>(part + 4 * i).write_unaligned(v) };
        }
    }
    if c.shape == Shape::Bound {
        unsafe { guest.at::<u32>(c.at[3]).write_unaligned(c.trips) };
    }
    unsafe { guest.at::<u32>(STACK).write_unaligned(DONE) };
}

/// The loop on the guest's memory; ESI, EDI and ECX after it.
fn model(guest: &Guest, c: &Case) -> [u32; 3] {
    let read = |at: u32| unsafe { guest.at::<u32>(at).read_unaligned() };
    let write = |at: u32, v: u32| unsafe { guest.at::<u32>(at).write_unaligned(v) };
    let [mut x, mut y, r, bound] = c.at;
    let mut trip = 0;
    loop {
        match c.shape {
            Shape::Sum => {
                let product = read(x).wrapping_mul(read(y));
                write(r, read(r).wrapping_add(product));
            }
            Shape::Scale => {
                for k in [0, 4] {
                    let (x, y) = (x.wrapping_add(k), y.wrapping_add(k));
                    let product = read(r).wrapping_mul(read(y));
                    write(x, read(x).wrapping_add(product));
                }
            }
            Shape::Single => {
                let product = read(r).wrapping_mul(read(y));
                write(x, read(x).wrapping_add(product));
            }
            Shape::Bound => {
                let product = read(x).wrapping_mul(read(y));
                write(r, read(r).wrapping_sub(product));
            }
            Shape::Row => {
                let float = |at: u32| f64::from(f32::from_bits(read(at)));
                for k in [0, 4, 8, 12] {
                    let (x, y) = (x.wrapping_add(k), y.wrapping_add(k));
                    write(x, ((float(r) * float(y) + float(x)) as f32).to_bits());
                }
            }
        }
        (x, y) = (x.wrapping_add(c.step), y.wrapping_add(c.step));
        trip += 1;
        if c.shape == Shape::Bound && trip >= read(bound) {
            return [x, y, trip];
        }
        if c.shape != Shape::Bound && trip == c.trips {
            return [x, y, 0];
        }
    }
}

/// 64 bytes below 4 GB.
const WRAP: u32 = 0xffff_ffc0;
/// In neither array.
const FAR: u32 = DATA + 0x1000;

/// Every place of the fixed address against the arrays: apart, on an element, a byte to three
/// bytes into one, next to the first and the last; arrays that run past 4 GB; steps up, down,
/// none and in a register; and a store to the loop's own bound.
#[test]
fn versioned_loops_match_the_plain_ones() {
    const NAME: &str = "versioned_loops_match_the_plain_ones";
    let _serial = crate::tests_exec::serial();
    let guest = Guest::new();
    // Only its registers are used.
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let forms = [
        (Shape::Sum, Some(4)),
        (Shape::Sum, Some(-8)),
        (Shape::Sum, None),
        (Shape::Scale, Some(8)),
        (Shape::Scale, None),
        (Shape::Scale, Some(-8)),
        (Shape::Single, Some(-8)),
        (Shape::Row, Some(32)),
        (Shape::Bound, Some(4)),
    ];
    for (shape, step) in forms {
        let asm = body(shape, step);
        let code = assemble(&asm, CODE, NAME);
        let region = lower_leaf(CODE, asm);
        let depths = (shape == Shape::Row).then(|| {
            let d = tc::x87_test_plan(
                CODE,
                &blocks_of(&code, CODE, &[]),
                &Default::default(),
                region.blocks.iter().map(|b| b.pc),
            )
            .expect("x87 plan for Row");
            HashMap::from([(CODE, d)])
        });
        // With the target's name LLVM's vectorizers run, as in the build.
        let target = if cfg!(target_arch = "x86_64") {
            "target triple = \"x86_64-unknown-linux-gnu\"\n"
        } else {
            ""
        };
        let addresses = if shape == Shape::Row {
            llvm::Addresses::Flat
        } else {
            llvm::Addresses::Wrapping
        };
        let ll = format!(
            "{target}{}",
            llvm::module_tc_addressed(&[&region], &|_| None, false, depths.as_ref(), addresses)
        );
        let Some(text) = optimized(&ll, NAME) else {
            return;
        };
        let copies = text.matches(".lver.check:").count();
        // The bound may change on every trip, so LLVM has no last address to check. Single has
        // only one access to the fixed address (below VERSIONED_MIN_HITS), so it is not copied.
        let none = matches!(shape, Shape::Bound | Shape::Single);
        if cfg!(target_arch = "x86_64") {
            assert_eq!(copies, usize::from(!none), "{shape:?} {step:?}:\n{text}");
            let pairs = text.contains("fmul <4 x float>")
                || text.contains("fmul <2 x double>")
                || text.contains("fmul <4 x double>");
            assert_eq!(pairs, shape == Shape::Row, "{text}");
        }
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), NAME, &[CODE]) else {
            return;
        };
        let mut cases = Vec::new();
        let steps = match step {
            Some(step) => vec![step as u32],
            None => vec![4, 8, 0, 4u32.wrapping_neg(), 0x4000_0000],
        };
        for (step, trips) in steps.iter().flat_map(|&s| [1, 2, 9].map(|n| (s, n))) {
            let mut add = |at| {
                cases.push(Case {
                    shape,
                    at,
                    step,
                    trips,
                })
            };
            if shape == Shape::Bound {
                for r in [FAR, FAR + 64, DATA + 8, FAR + 4, FAR - 4] {
                    add([DATA, DATA + 128, r, FAR]);
                }
                continue;
            }
            for (x, y) in [
                (DATA, DATA + 128),
                (DATA + 128, DATA),
                (WRAP + 48, DATA),
                (DATA, WRAP + 48),
            ] {
                add([x, y, FAR, 0]);
                for array in [x, y] {
                    for trip in [0, trips / 2, trips - 1] {
                        let element = array.wrapping_add(step.wrapping_mul(trip));
                        for d in [-4i32, -3, -1, 0, 1, 2, 3, 4] {
                            let r = element.wrapping_add_signed(d);
                            // A dword across the end of the guest's memory has no place on
                            // the host.
                            if r <= u32::MAX - 3 {
                                add([x, y, r, 0]);
                            }
                        }
                    }
                }
            }
        }
        for c in &cases {
            let what = format!("{shape:?} {:x?} step {:#x} trips {}", c.at, c.step, c.trips);
            reset(&guest, c);
            let regs = model(&guest, c);
            let want = bytes(&guest, c);
            reset(&guest, c);
            ctx.cpu = CPU::default();
            (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, 0x027f);
            let r = &mut ctx.cpu.regs;
            [r.esi, r.edi, r.ebx, r.ebp] = c.at;
            r.edx = c.step;
            r.ecx = if shape == Shape::Bound { 0 } else { c.trips };
            r.esp = STACK;
            let stp = unsafe {
                (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
            };
            let exit = unsafe { (m.fns[0])(stp, guest.0.cast(), CODE) };
            assert_eq!((exit >> 32) as u32, ir::EXIT_RET, "{what}");
            assert_eq!(exit as u32, DONE, "{what}");
            assert!(bytes(&guest, c) == want, "{what}: memory");
            let r = &ctx.cpu.regs;
            assert_eq!([r.esi, r.edi, r.ecx], regs, "{what}");
        }
    }
}
