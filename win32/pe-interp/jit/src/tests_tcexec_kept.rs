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
    interp_until, load, load_modules, lower_leaf, out, stubs,
};
use crate::{front, ir, llvm};

/// The module of `r` alone, entered from outside at `kept` only.
fn emit(r: &ir::Region, kept: &[u32]) -> String {
    let regions = std::slice::from_ref(r);
    let mut plan = llvm::Indirect::new(regions, &[], |_| true);
    let list: BTreeSet<u32> = kept.iter().copied().collect();
    plan.kept = Some(HashMap::from([(r.pc, list)]));
    let resolve = |pc: u32| (pc != r.pc).then(|| format!("tcc_{pc:x}"));
    llvm::module_tc_linked(r, &[(r.pc, r)].into(), &resolve, &plan).0
}

/// What the entry switches of `ll` list, one line each.
pub(crate) fn switches(ll: &str) -> Vec<BTreeSet<u32>> {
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

/// The descending byte lookup from tests_tcexec_ranges.rs. Its specialized copy gives up when an
/// address wraps and goes on in the general body, at the loop's head: a pc no list from
/// outside has, and without it in the switch those runs end in EXIT_ENTRY.
#[test]
fn a_modules_own_resumes_stay_entries() {
    let code = || {
        b(|a| {
            let mut again = a.create_label();
            a.inc(dword_ptr(DATA + 400))?;
            a.mov(ecx, edi)?;
            a.sub(esi, edi)?;
            a.mov(ebp, 8)?;
            a.set_label(&mut again)?;
            a.movzx(eax, byte_ptr(esi + ecx))?;
            a.mov(al, byte_ptr(ebx + eax))?;
            a.mov(byte_ptr(ecx), al)?;
            a.dec(ecx)?;
            a.dec(ebp)?;
            a.jnz(again)?;
            a.movzx(edx, byte_ptr(edi - 7))?;
            a.ret()
        })
    };
    let r = lower_leaf(CODE, code());
    assert_eq!(r.entries.len(), 3);
    let head = r.entries[1].0;
    let prep = |k: usize, ctx: &mut Context| {
        // The extra byte below the stream would wrap when esi is 7.
        ctx.cpu.regs.esi = if k % 2 == 0 { 7 } else { DATA + 32 };
        ctx.cpu.regs.edi = DATA + 64;
        ctx.cpu.regs.ebx = DATA;
    };
    check_target(
        "kept_own_resumes",
        [fun("lookup", code(), vec![])],
        32,
        &Hooks {
            prep: &prep,
            ..Hooks::none()
        },
        false,
        |ll| {
            *ll = emit(&r, &[CODE]);
            let resume = format!("_resume(ptr %st, ptr %mem, i32 {head})");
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
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(rows),
        );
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

/// R28: a compiled caller (whose return address is NOT a kept entry) calls a compiled callee that
/// pushes callee-saved registers and executes an intra-frame `push target; ...; ret` (`esp <= entry_esp`)
/// into a second compiled function `target`, which pops the saved registers and executes `ret`
/// back to the caller. The callee must redirect via `@tcir_ret_jump` and normalize the returned
/// address back to word 0 so the caller resumes natively with zero dropped entries.
///
/// Also verifies that `intra_frame_ret_blocks` does NOT emit `@tcir_ret_jump` for normal
/// `esp > entry_esp` epilogues or for coroutine stack switches (`mov esp, [mem]; ret`).
#[test]
fn intra_frame_push_ret_resumes_compiled_caller() {
    let _serial = crate::tests_exec::serial();
    const CALLER: u32 = 0x10000;
    const MID: u32 = 0x10100;
    const TARGET: u32 = 0x10200;
    const NORMAL: u32 = 0x10300;
    const SWITCH: u32 = 0x10400;

    // CALLER: push esi; call MID; add eax, 100; pop esi; ret  (return address after call is unkept!)
    let caller_code = assemble(
        &b(|a| {
            a.push(esi)?;
            a.call(MID as u64)?;
            a.add(eax, 100)?;
            a.pop(esi)?;
            a.ret()
        }),
        CALLER,
        "r28_caller",
    );
    let caller_ret = CALLER + 1 + 5;

    // MID: push ebx; push esi; mov ebx, dword ptr [DATA]; push ebx; add eax, 7; ret
    // (at `ret`: pops TARGET from [entry_esp - 12], leaving esp = entry_esp - 8 <= entry_esp)
    let mid_code = assemble(
        &b(|a| {
            a.push(ebx)?;
            a.push(esi)?;
            a.mov(ebx, dword_ptr(DATA))?;
            a.push(ebx)?;
            a.add(eax, 7)?;
            a.ret()
        }),
        MID,
        "r28_mid",
    );

    // TARGET: add eax, 50; pop esi; pop ebx; ret  (pops CALLER's return address at entry_esp!)
    let target_code = assemble(
        &b(|a| {
            a.add(eax, 50)?;
            a.pop(esi)?;
            a.pop(ebx)?;
            a.ret()
        }),
        TARGET,
        "r28_target",
    );

    // NORMAL (negative check): push ebp; mov ebp, esp; add eax, 1; mov esp, ebp; pop ebp; ret
    let normal_code = assemble(
        &b(|a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.add(eax, 1)?;
            a.mov(esp, ebp)?;
            a.pop(ebp)?;
            a.ret()
        }),
        NORMAL,
        "r28_normal",
    );

    // SWITCH (negative check): mov esp, dword ptr [DATA + 4]; ret (coroutine stack switch!)
    let switch_code = assemble(
        &b(|a| {
            a.mov(esp, dword_ptr(DATA + 4))?;
            a.ret()
        }),
        SWITCH,
        "r28_switch",
    );

    let lower = |pc: u32, bytes: &[u8], splits: &[u32]| {
        let blks = blocks_of(bytes, pc, splits);
        let refs: Vec<_> = blks.iter().map(|(p, v)| (*p, &v[..])).collect();
        front::tcfn::lower(&front::tcfn::form(pc, &refs).unwrap()).0
    };
    let r_caller = lower(CALLER, &caller_code, &[caller_ret]);
    let r_mid = lower(MID, &mid_code, &[]);
    let r_target = lower(TARGET, &target_code, &[]);
    let r_normal = lower(NORMAL, &normal_code, &[]);
    let r_switch = lower(SWITCH, &switch_code, &[]);

    let regs = [r_caller, r_mid, r_target, r_normal, r_switch];
    let by_pc: HashMap<u32, &ir::Region> = regs.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc: u32| by_pc.contains_key(&pc).then(|| format!("tcc_{pc:x}"));
    let mut plan = llvm::Indirect::new(&regs, &[], |_| true);
    plan.registers = Some(&crate::calls::X86_64);
    // Start-only kept entries: caller_ret is NOT kept!
    plan.kept = Some(
        regs.iter()
            .map(|r| (r.pc, BTreeSet::from([r.pc])))
            .collect(),
    );

    let (ll_caller_p, ll_caller_r) = llvm::module_tc_linked(&regs[0], &by_pc, &resolve, &plan);
    let (ll_mid_p, ll_mid_r) = llvm::module_tc_linked(&regs[1], &by_pc, &resolve, &plan);
    let (ll_target_p, ll_target_r) = llvm::module_tc_linked(&regs[2], &by_pc, &resolve, &plan);
    let (ll_normal_p, ll_normal_r) = llvm::module_tc_linked(&regs[3], &by_pc, &resolve, &plan);
    let (ll_switch_p, ll_switch_r) = llvm::module_tc_linked(&regs[4], &by_pc, &resolve, &plan);
    let ll_caller_r = ll_caller_r.unwrap();
    let ll_mid_r = ll_mid_r.unwrap();
    let ll_target_r = ll_target_r.unwrap();
    let ll_normal_r = ll_normal_r.unwrap();
    let ll_switch_r = ll_switch_r.unwrap();

    for (kind, needle, mid, normal, switch) in [
        (
            "portable",
            "@tcir_ret_dispatch(",
            &ll_mid_p,
            &ll_normal_p,
            &ll_switch_p,
        ),
        (
            "register",
            "@tcir_ret_jump(",
            &ll_mid_r,
            &ll_normal_r,
            &ll_switch_r,
        ),
    ] {
        assert!(
            mid.contains(needle),
            "{kind} MID (esp = entry_esp - 8 at ret) must emit {needle}:\n{mid}"
        );
        assert!(
            !normal.contains(needle),
            "{kind} NORMAL (esp = entry_esp + 4 at ret) must NOT emit {needle}:\n{normal}"
        );
        assert!(
            !switch.contains(needle),
            "{kind} SWITCH (foreign esp at ret) must NOT emit {needle}:\n{switch}"
        );
    }

    let stub_ll = stubs(&[MID, TARGET].into());
    for (kind, mods) in [
        (
            "portable",
            [
                ll_caller_p.as_str(),
                ll_mid_p.as_str(),
                ll_target_p.as_str(),
                stub_ll.as_str(),
            ],
        ),
        (
            "register",
            [
                ll_caller_r.as_str(),
                ll_mid_r.as_str(),
                ll_target_r.as_str(),
                stub_ll.as_str(),
            ],
        ),
    ] {
        let Some(m) = load_modules(
            &mods,
            &format!("r28_intra_push_ret_{kind}"),
            &[CALLER, MID, TARGET],
        ) else {
            return;
        };

        static FNS: Mutex<[usize; 3]> = Mutex::new([0; 3]);
        *FNS.lock().unwrap() = [m.fns[0] as usize, m.fns[1] as usize, m.fns[2] as usize];
        fn run_caller(ctx: &mut Context, entry: u32) -> u32 {
            let f =
                unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[0]) };
            runtime::tcir::enter(ctx, entry, CALLER, f)
        }
        fn run_mid(ctx: &mut Context, entry: u32) -> u32 {
            let f =
                unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[1]) };
            runtime::tcir::enter(ctx, entry, MID, f)
        }
        fn run_target(ctx: &mut Context, entry: u32) -> u32 {
            let f =
                unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[2]) };
            runtime::tcir::enter(ctx, entry, TARGET, f)
        }
        let rows: &'static [(u32, FuncFn)] = Box::leak(Box::new([
            (CALLER, run_caller as FuncFn),
            (caller_ret, dropped as FuncFn),
            (MID, run_mid as FuncFn),
            (TARGET, run_target as FuncFn),
        ]));
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(rows),
        );
        ctx.memory.bytes[CALLER as usize..][..caller_code.len()].copy_from_slice(&caller_code);
        ctx.memory.bytes[MID as usize..][..mid_code.len()].copy_from_slice(&mid_code);
        ctx.memory.bytes[TARGET as usize..][..target_code.len()].copy_from_slice(&target_code);

        let reset = |ctx: &mut Context| {
            init(ctx, 1);
            ctx.memory.write::<u32>(DATA, TARGET);
            ctx.cpu.regs.eax = 10;
            ctx.cpu.regs.ebx = 0x1111_2222;
            ctx.cpu.regs.esi = 0x3333_4444;
            ctx.unwinding = false;
        };
        reset(&mut ctx);
        let sentinel = ctx.memory.read::<u32>(STACK);
        let mut ret = CALLER;
        while ret != sentinel {
            ret = interp_until(&mut ctx, ret, 1000, None).unwrap();
        }
        let want = out(&ctx, ret);
        assert_eq!(ctx.cpu.regs.eax, 10 + 7 + 50 + 100);

        reset(&mut ctx);
        let dropped_before = runtime::interp_api::dropped_entries();
        let got = ctx.dispatch(CALLER);
        let dropped_after = runtime::interp_api::dropped_entries();
        let bad = diff(&out(&ctx, got), &want, 0);
        assert!(
            bad.is_empty(),
            "{kind}: compiled mismatch vs interpreter: {bad:?}"
        );
        assert_eq!(
            dropped_after - dropped_before,
            0,
            "{kind} R28: caller must resume natively after intra-frame push; ret with 0 dropped entries"
        );
        assert_eq!((ctx.depth, ctx.cpu.regs.esp), (0, STACK + 4));
    }
}
