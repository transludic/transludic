//! A tc function whose entry switch lists its kept entries only (llvm_entries.rs, tc
//! codegen/kept.rs): the pcs its own module resumes at stay in the switch, and a frame
//! unwound to a block without an entry goes on in the interpreter to the next entry, with the
//! result the function has when every block is one.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use iced_x86::code_asm::*;
use runtime::interp_api::dropped;
use runtime::{CPU, Context, FuncFn, Memory};

use crate::tests_tcexec_fns::{
    CODE, DATA, Hooks, SPAN, STACK, assemble, b, blocks_of, check_target, diff, fun, init,
    interp_until, load, lower_leaf, out, stubs,
};
use crate::{front, ir, llvm};

/// The module of `r` alone, entered from outside at `kept` only.
fn emit(r: &ir::Region, kept: &[u32]) -> String {
    let regions = std::slice::from_ref(r);
    let mut plan = llvm::Indirect::new(regions, &[], |_| true);
    let list: BTreeSet<u32> = kept.iter().copied().collect();
    plan.kept = Some(HashMap::from([(r.pc, list)]));
    let resolve = |pc: u32| (pc != r.pc).then(|| format!("tcc_{pc:x}"));
    llvm::module_tc_linked(r, &[(r.pc, r)].into(), &resolve, false, &plan).0
}

/// What the entry switches of `ll` list, one line each.
fn switches(ll: &str) -> Vec<BTreeSet<u32>> {
    let lines = ll.lines().map(str::trim);
    let lists = lines.filter_map(|l| l.strip_prefix("switch i32 %pc_in, label %noentry ["));
    lists
        .map(|l| {
            let (l, _) = l.split_once(']').unwrap();
            let words = l.split("i32 ").skip(1);
            words
                .map(|w| w.split(',').next().unwrap().parse::<i64>().unwrap() as u32)
                .collect()
        })
        .collect()
}

/// tests_tcexec_ranges.rs paired_float_reloads' loop. Its specialized copy gives up when an
/// address wraps and goes on in the general body, at the loop's head: a pc no list from
/// outside has, and without it in the switch those runs end in EXIT_ENTRY.
#[test]
fn a_modules_own_resumes_stay_entries() {
    let code = || {
        b(|a| {
            let mut again = a.create_label();
            a.nop()?;
            a.set_label(&mut again)?;
            for i in [0, 4] {
                a.fld(dword_ptr(esi + ecx * 8 + i))?;
                a.fadd(dword_ptr(edi + i))?;
                a.fld(dword_ptr(esi + ecx * 8 + (4 - i)))?;
                a.fsub(dword_ptr(edi + (4 - i)))?;
                a.faddp(st1, st0)?;
                a.fstp(dword_ptr(ebx + i))?;
            }
            a.add(edi, 8)?;
            a.add(ebx, 8)?;
            a.inc(ecx)?;
            a.cmp(ecx, edx)?;
            a.jne(again)?;
            a.ret()
        })
    };
    let r = lower_leaf(CODE, code());
    assert_eq!(r.entries.len(), 3);
    let head = CODE + 1;
    let prep = |k: usize, ctx: &mut Context| {
        let (first, second) = (DATA + 32, DATA + 160);
        // The scaled index wraps on the second trip.
        let index = 0x1fff_ffff;
        ctx.cpu.fpu.st_top = 8;
        ctx.cpu.fpu.control = 0x027f;
        ctx.cpu.regs.esi = first + 8;
        ctx.cpu.regs.edi = second;
        ctx.cpu.regs.ebx = first + (k % 16) as u32 - 5;
        ctx.cpu.regs.ecx = index;
        ctx.cpu.regs.edx = index + 4;
        for addr in [first, second] {
            for j in 0..8 {
                ctx.memory.write::<f32>(addr + j * 4, j as f32 - 3.5);
            }
        }
    };
    check_target(
        "kept_own_resumes",
        [fun("pairs", code(), vec![])],
        32,
        &Hooks {
            prep: &prep,
            ..Hooks::none()
        },
        false,
        false,
        |ll| {
            *ll = emit(&r, &[CODE]);
            let resume = format!("_windows(ptr %st, ptr %mem, i32 {head})");
            assert!(ll.contains(&resume), "no resume to test:\n{ll}");
            for list in switches(ll) {
                assert!(list.contains(&head), "{list:x?}");
                // The block after the loop: nothing names it.
                assert!(list.is_subset(&[CODE, head].into()), "{list:x?}");
            }
        },
    );
}

/// The constant pcs a module hands out: to dispatch, and in the exit words of a jump.
#[test]
fn handed_pcs() {
    let jump = runtime::exit_kind::pack(ir::EXIT_JUMP, 0x4000);
    let kind = runtime::exit_kind::pack(ir::EXIT_JUMP, 0);
    let entry = runtime::exit_kind::pack(ir::EXIT_ENTRY, 0);
    let ll = &format!(
        "
declare i32 @tcir_dispatch(ptr, i32)
define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {{
  switch i32 %pc_in, label %noentry [ i32 4096, label %b0 i32 4099, label %b1 ]
  store i32 8192, ptr %st
  %r = call i32 @tcir_dispatch(ptr %st, i32 12288)
  %s = call i32 @tcir_dispatch(ptr %st, i32 -2147479552)
  ret i64 {jump}
  ret i64 20480
  %z = zext i32 24576 to i64
  %w = or i64 %z, {kind}
  ret i64 %w
  %y = zext i32 28672 to i64
  %x = or i64 %y, {entry}
}}
"
    );
    // A bare 0x5000 is a return's.
    assert_eq!(
        llvm::handed(ll),
        BTreeSet::from([0x3000, 0x4000, 0x6000, 0x8000_1000])
    );
}

const CALLEE: u32 = CODE + SPAN;
/// The function's compiled entry, the pcs it was entered at, and the calls of CALLEE until one
/// is refused.
static RUN: Mutex<(usize, Vec<u32>, u32)> = Mutex::new((0, Vec::new(), 0));

fn compiled(ctx: &mut Context, entry: u32) -> u32 {
    let f = {
        let mut run = RUN.lock().unwrap();
        run.1.push(entry);
        run.0
    };
    let f = unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(f) };
    runtime::tcir::enter(ctx, entry, CODE, f)
}

/// inc eax; ret. Refused once, as at the bound on nested calls: the caller unwinds.
fn callee(ctx: &mut Context, entry: u32) -> u32 {
    let mut run = RUN.lock().unwrap();
    run.2 = run.2.wrapping_sub(1);
    if run.2 == 0 {
        return entry;
    }
    ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(1);
    ctx.pop32()
}

/// mov ebx, 0 / top: call CALLEE / ret1: add ebx, eax; dec ecx; jnz top / mov edx, ebx; ret
const TOP: u32 = CODE + 5;
const RET1: u32 = TOP + 5;
const AFTER: u32 = RET1 + 5;
static ALL: &[(u32, FuncFn)] = &[
    (CODE, compiled),
    (TOP, compiled),
    (RET1, compiled),
    (AFTER, compiled),
    (CALLEE, callee),
];
static SPARSE: &[(u32, FuncFn)] = &[
    (CODE, compiled),
    (TOP, compiled),
    (RET1, dropped),
    (AFTER, dropped),
    (CALLEE, callee),
];
static START_ONLY: &[(u32, FuncFn)] = &[
    (CODE, compiled),
    (TOP, dropped),
    (RET1, dropped),
    (AFTER, dropped),
    (CALLEE, callee),
];

#[test]
fn unwound_to_a_block_without_an_entry() {
    let _serial = crate::tests_exec::serial();
    let code = assemble(
        &b(|a| {
            let mut top = a.create_label();
            a.mov(ebx, 0)?;
            a.set_label(&mut top)?;
            a.call(CALLEE as u64)?;
            a.add(ebx, eax)?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.mov(edx, ebx)?;
            a.ret()
        }),
        CODE,
        "kept_unwound",
    );
    let blocks = blocks_of(&code, CODE, &[RET1]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let r = front::tcfn::lower(&front::tcfn::form(CODE, &refs).unwrap()).0;
    let entries: Vec<u32> = r.entries.iter().map(|e| e.0).collect();
    assert_eq!(entries, [CODE, TOP, RET1, AFTER]);
    // What the function enters after a refusal in the second call, by its list.
    let cases = [
        ("all", ALL, vec![CODE, TOP, RET1, AFTER], vec![CODE, RET1]),
        ("sparse", SPARSE, vec![CODE, TOP], vec![CODE, TOP]),
        ("start", START_ONLY, vec![CODE], vec![CODE]),
    ];
    for (name, rows, kept, entered) in cases {
        let ll = emit(&r, &kept);
        let want: BTreeSet<u32> = kept.iter().copied().collect();
        assert_eq!(switches(&ll), [want], "{name}");
        let Some(m) = load(
            &ll,
            &stubs(&[CALLEE].into()),
            &format!("kept_unwound_{name}"),
            &[CODE],
        ) else {
            return;
        };
        let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], rows);
        ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
        ctx.memory.bytes[CALLEE as usize..][..2].copy_from_slice(&[0x40, 0xc3]);
        // From each block, with no call refused and with each one refused in turn.
        for at in entries.iter().copied() {
            for refuse in 0..=4 {
                let reset = |ctx: &mut Context| {
                    init(ctx, 1);
                    ctx.cpu.regs.ecx = 4;
                    ctx.unwinding = false;
                };
                reset(&mut ctx);
                let ret = interp_until(&mut ctx, at, 1000, None).unwrap();
                let want = out(&ctx, ret);
                reset(&mut ctx);
                *RUN.lock().unwrap() = (m.fns[0] as usize, Vec::new(), refuse);
                let mut pc = at;
                while pc != ret {
                    pc = ctx.dispatch(pc);
                }
                let bad = diff(&out(&ctx, pc), &want, 0);
                assert!(bad.is_empty(), "{name} {at:x} {refuse}: {bad:?}");
                assert_eq!((ctx.depth, ctx.cpu.regs.esp), (0, STACK + 4));
                if (at, refuse) == (CODE, 2) {
                    assert_eq!(RUN.lock().unwrap().1, entered, "{name}");
                }
            }
        }
    }
}
