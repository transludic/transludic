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
    push_ret_resumes_caller(false);
    // The same behind a division: its error's handler reloads ESP and EBP, but the way on leaves
    // them where they were (H499).
    push_ret_resumes_caller(true);
}

/// `divides`: MID divides eax by 2 before it pushes the target.
fn push_ret_resumes_caller(divides: bool) {
    const CALLER: u32 = 0x10000;
    const MID: u32 = 0x10100;
    const TARGET: u32 = 0x10200;
    const NORMAL: u32 = 0x10300;
    const SWITCH: u32 = 0x10400;
    const DIV_FN: u32 = 0x10500;
    const STDCALL_CALLEE: u32 = 0x10580;
    const STDCALL_CALLER: u32 = 0x10600;
    const BRANCH_SKIP: u32 = 0x10700;
    const CALL_PUSH_RET: u32 = 0x10800;
    const UNKNOWN_CALLER: u32 = 0x10880;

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
    // (`divides`: mov ecx, dword ptr [DATA + 8]; cdq; idiv ecx after the load. By a constant it has no
    // divide error)
    // (at `ret`: pops TARGET from [entry_esp - 12], leaving esp = entry_esp - 8 <= entry_esp)
    let mid_code = assemble(
        &b(move |a| {
            a.push(ebx)?;
            a.push(esi)?;
            a.mov(ebx, dword_ptr(DATA))?;
            if divides {
                a.mov(ecx, dword_ptr(DATA + 8))?;
                a.cdq()?;
                a.idiv(ecx)?;
            }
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

    // DIV_FN (negative check): push ebx; cdq; idiv ecx; pop ebx; ret (divide error select)
    let div_code = assemble(
        &b(|a| {
            a.push(ebx)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.pop(ebx)?;
            a.ret()
        }),
        DIV_FN,
        "r28_div",
    );

    // STDCALL_CALLEE (H290): real stdcall callee `add eax, 1; ret 4` (pops 4 arg bytes).
    let stdcall_callee_code = assemble(
        &b(|a| {
            a.add(eax, 1)?;
            a.ret_1(4)
        }),
        STDCALL_CALLEE,
        "r28_stdcall_callee",
    );

    // STDCALL_CALLER (negative check): push 1; call STDCALL_CALLEE; ret (stdcall callee pops args)
    let stdcall_code = assemble(
        &b(|a| {
            a.push(1)?;
            a.call(STDCALL_CALLEE as u64)?;
            a.ret()
        }),
        STDCALL_CALLER,
        "r28_stdcall",
    );
    let stdcall_ret = STDCALL_CALLER + 2 + 5;

    // CALL_PUSH_RET (H281 positive check): push 1; call NORMAL; add esp, 4; push TARGET; ret
    // (`NORMAL` ends in plain `ret` with pop = 0, so post-call ESP stays exact and `push; ret` is flagged!)
    let call_push_ret_code = assemble(
        &b(|a| {
            a.push(1)?;
            a.call(NORMAL as u64)?;
            a.add(esp, 4)?;
            a.push(TARGET as u32)?;
            a.ret()
        }),
        CALL_PUSH_RET,
        "r28_call_push_ret",
    );
    let call_push_ret_cont = CALL_PUSH_RET + 2 + 5;

    // UNKNOWN_CALLER (H321 negative check): push 1; call dword ptr [DATA + 16]; ret
    // (indirect/import callee has unknown stack cleanup, so `ret` must NOT be flagged).
    let unknown_caller_code = assemble(
        &b(|a| {
            a.push(1)?;
            a.call(dword_ptr(DATA + 16))?;
            a.ret()
        }),
        UNKNOWN_CALLER,
        "r28_unknown_caller",
    );
    let unknown_caller_ret = UNKNOWN_CALLER + 2 + 6;

    // BRANCH_SKIP (negative check): if (eax & 1) add esp, 4; ret (esp in Range(4, 8))
    let branch_skip_code = assemble(
        &b(|a| {
            let mut done = a.create_label();
            a.test(eax, 1)?;
            a.jz(done)?;
            a.add(esp, 4)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
        BRANCH_SKIP,
        "r28_branch_skip",
    );
    let branch_done = BRANCH_SKIP + 5 + 2 + 3;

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
    let r_div = lower(DIV_FN, &div_code, &[]);
    let r_stdcall_callee = lower(STDCALL_CALLEE, &stdcall_callee_code, &[]);
    let r_stdcall = lower(STDCALL_CALLER, &stdcall_code, &[stdcall_ret]);
    let r_branch = lower(BRANCH_SKIP, &branch_skip_code, &[branch_done]);
    let r_call_push_ret = lower(CALL_PUSH_RET, &call_push_ret_code, &[call_push_ret_cont]);
    let r_unknown_caller = lower(UNKNOWN_CALLER, &unknown_caller_code, &[unknown_caller_ret]);

    let regs = [
        r_caller,
        r_mid,
        r_target,
        r_normal,
        r_switch,
        r_div,
        r_stdcall_callee,
        r_stdcall,
        r_branch,
        r_call_push_ret,
        r_unknown_caller,
    ];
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
    let (ll_div_p, ll_div_r) = llvm::module_tc_linked(&regs[5], &by_pc, &resolve, &plan);
    let (ll_stdcall_p, ll_stdcall_r) = llvm::module_tc_linked(&regs[7], &by_pc, &resolve, &plan);
    let (ll_branch_p, ll_branch_r) = llvm::module_tc_linked(&regs[8], &by_pc, &resolve, &plan);
    let (ll_cpr_p, ll_cpr_r) = llvm::module_tc_linked(&regs[9], &by_pc, &resolve, &plan);
    let (ll_unk_p, ll_unk_r) = llvm::module_tc_linked(&regs[10], &by_pc, &resolve, &plan);
    let ll_caller_r = ll_caller_r.unwrap();
    let ll_mid_r = ll_mid_r.unwrap();
    let ll_target_r = ll_target_r.unwrap();
    let ll_normal_r = ll_normal_r.unwrap();
    let ll_switch_r = ll_switch_r.unwrap();
    let ll_div_r = ll_div_r.unwrap();
    let ll_stdcall_r = ll_stdcall_r.unwrap();
    let ll_branch_r = ll_branch_r.unwrap();
    let ll_cpr_r = ll_cpr_r.unwrap();
    let ll_unk_r = ll_unk_r.unwrap();

    for (kind, needle, positives, negatives) in [
        (
            "portable",
            "@tcir_ret_dispatch(",
            [("MID", &ll_mid_p), ("CALL_PUSH_RET", &ll_cpr_p)],
            [
                ("NORMAL", &ll_normal_p),
                ("SWITCH", &ll_switch_p),
                ("DIV_FN", &ll_div_p),
                ("STDCALL_CALLER", &ll_stdcall_p),
                ("BRANCH_SKIP", &ll_branch_p),
                ("UNKNOWN_CALLER", &ll_unk_p),
            ],
        ),
        (
            "register",
            "@tcir_ret_jump(",
            [("MID", &ll_mid_r), ("CALL_PUSH_RET", &ll_cpr_r)],
            [
                ("NORMAL", &ll_normal_r),
                ("SWITCH", &ll_switch_r),
                ("DIV_FN", &ll_div_r),
                ("STDCALL_CALLER", &ll_stdcall_r),
                ("BRANCH_SKIP", &ll_branch_r),
                ("UNKNOWN_CALLER", &ll_unk_r),
            ],
        ),
    ] {
        for (name, ll) in positives {
            assert!(
                ll.contains(needle),
                "{kind} {name} (divides: {divides}) must emit {needle}:\n{ll}"
            );
        }
        for (name, ll) in negatives {
            assert!(
                !ll.contains(needle),
                "{kind} {name} must NOT emit {needle}:\n{ll}"
            );
        }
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
            &format!("r28_intra_push_ret_{kind}_{divides}"),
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
            ctx.memory.write::<u32>(DATA + 8, 2);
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
        let quotient = if divides { 10 / 2 } else { 10 };
        assert_eq!(ctx.cpu.regs.eax, quotient + 7 + 50 + 100);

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

/// H266, H268: unwind out of an intra-frame `push; ret` target (portable / flat DOS and register
/// forms), bounded nesting cap on compiled `push self; ret`, and wasm32 shared-mid lowering.
#[test]
fn intra_frame_push_ret_unwind_cap_flat_dos_and_wasm() {
    let _serial = crate::tests_exec::serial();
    const CALLER: u32 = 0x10800;
    const MID: u32 = 0x10900;
    const UNWIND_TARGET: u32 = 0x10a00;
    const ESCAPE_PC: u32 = 0x10b00;
    const SELF_CHAIN: u32 = 0x10c00;

    // CALLER: call MID; mov eax, 0xbad; ret  (must NOT run `mov eax, 0xbad` when target unwinds!)
    let caller_code = assemble(
        &b(|a| {
            a.call(MID as u64)?;
            a.mov(eax, 0xbad)?;
            a.ret()
        }),
        CALLER,
        "h268_caller",
    );
    let caller_ret = CALLER + 5;

    // MID: push ebx; mov ebx, [DATA]; push ebx; ret  (esp = entry_esp - 4 <= entry_esp)
    let mid_code = assemble(
        &b(|a| {
            a.push(ebx)?;
            a.mov(ebx, dword_ptr(DATA))?;
            a.push(ebx)?;
            a.ret()
        }),
        MID,
        "h268_mid",
    );

    // SELF_CHAIN: push SELF_CHAIN; ret  (threaded self-dispatch capped at 64 host frames)
    let self_code = assemble(
        &b(|a| {
            a.push(SELF_CHAIN)?;
            a.ret()
        }),
        SELF_CHAIN,
        "h266_self",
    );

    let lower = |pc: u32, bytes: &[u8], splits: &[u32], dos: bool| {
        let blks = blocks_of(bytes, pc, splits);
        let refs: Vec<_> = blks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let mut r = front::tcfn::lower(&front::tcfn::form(pc, &refs).unwrap()).0;
        r.dos = dos;
        r
    };

    // 1. H268 + flat DOS: portable form maps EXIT_JUMP from tcir_ret_dispatch to EXIT_UNWIND.
    let r_mid_dos = lower(MID, &mid_code, &[], true);
    let by_pc_dos: HashMap<u32, &ir::Region> = [(r_mid_dos.pc, &r_mid_dos)].into();
    let resolve_dos = |pc: u32| by_pc_dos.contains_key(&pc).then(|| format!("tcc_{pc:x}"));
    let plan_dos = llvm::Indirect::new(std::slice::from_ref(&r_mid_dos), &[], |_| true);
    let (ll_mid_dos, _) = llvm::module_tc_linked(&r_mid_dos, &by_pc_dos, &resolve_dos, &plan_dos);
    assert!(
        ll_mid_dos.contains("@tcir_ret_dispatch("),
        "flat DOS portable MID must emit @tcir_ret_dispatch:\n{ll_mid_dos}"
    );
    assert!(
        ll_mid_dos.contains(&format!(
            ", {}",
            u64::from(runtime::exit_kind::EXIT_UNWIND) << 32
        )),
        "H268: portable intra-frame ret must remap EXIT_JUMP to EXIT_UNWIND:\n{ll_mid_dos}"
    );

    // 2. Wasm32 shared-mid lowering of MID passes IR check (and llc when available).
    let r_mid_wasm = lower(MID, &mid_code, &[], false);
    let by_pc_w: HashMap<u32, &ir::Region> = [(r_mid_wasm.pc, &r_mid_wasm)].into();
    let resolve_w = |pc: u32| by_pc_w.contains_key(&pc).then(|| format!("tcc_{pc:x}"));
    let mut plan_w = llvm::Indirect::new(std::slice::from_ref(&r_mid_wasm), &[], |_| true);
    plan_w.registers = Some(&crate::calls::WASM32);
    let (_, ll_mid_wasm) = llvm::module_tc_linked(&r_mid_wasm, &by_pc_w, &resolve_w, &plan_w);
    let ll_mid_wasm = ll_mid_wasm.expect("wasm32 register body");
    assert!(
        ll_mid_wasm.contains("@tcir_ret_jump("),
        "wasm32 MID must emit @tcir_ret_jump:\n{ll_mid_wasm}"
    );
    assert!(
        ll_mid_wasm.contains("%at_start"),
        "wasm32 shared-mid MID must guard @tcir_ret_jump with %at_start:\n{ll_mid_wasm}"
    );
    let _ = crate::llvm::check::module(ll_mid_wasm);

    // 3. Execute H268 unwind (portable + register) and H266 cap (register) natively.
    let r_caller = lower(CALLER, &caller_code, &[caller_ret], false);
    let r_mid = lower(MID, &mid_code, &[], false);
    let r_self = lower(SELF_CHAIN, &self_code, &[], false);
    let regs = [r_caller, r_mid, r_self];
    let by_pc: HashMap<u32, &ir::Region> = regs.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc: u32| by_pc.contains_key(&pc).then(|| format!("tcc_{pc:x}"));
    let mut plan = llvm::Indirect::new(&regs, &[], |_| true);
    plan.registers = Some(&crate::calls::X86_64);
    plan.kept = Some(
        regs.iter()
            .map(|r| (r.pc, BTreeSet::from([r.pc])))
            .collect(),
    );
    let (ll_caller_p, ll_caller_r) = llvm::module_tc_linked(&regs[0], &by_pc, &resolve, &plan);
    let (ll_mid_p, ll_mid_r) = llvm::module_tc_linked(&regs[1], &by_pc, &resolve, &plan);
    let (_ll_self_p, ll_self_r) = llvm::module_tc_linked(&regs[2], &by_pc, &resolve, &plan);
    let (ll_caller_r, ll_mid_r, ll_self_r) =
        (ll_caller_r.unwrap(), ll_mid_r.unwrap(), ll_self_r.unwrap());
    let stub_ll = stubs(&[MID, SELF_CHAIN].into());

    for (kind, mods) in [
        (
            "portable",
            vec![
                ll_caller_p.as_str(),
                ll_mid_p.as_str(),
                ll_self_r.as_str(),
                stub_ll.as_str(),
            ],
        ),
        (
            "register",
            vec![
                ll_caller_r.as_str(),
                ll_mid_r.as_str(),
                ll_self_r.as_str(),
                stub_ll.as_str(),
            ],
        ),
    ] {
        let Some(m) = load_modules(
            &mods,
            &format!("h268_h266_{kind}"),
            &[CALLER, MID, SELF_CHAIN],
        ) else {
            return;
        };
        static FNS: Mutex<[usize; 3]> = Mutex::new([0; 3]);
        *FNS.lock().unwrap() = [m.fns[0] as usize, m.fns[1] as usize, m.fns[2] as usize];
        static SELF_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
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
        fn run_unwind(ctx: &mut Context, entry: u32) -> u32 {
            assert_eq!(entry, UNWIND_TARGET);
            ctx.cpu.regs.eax = 0x7777;
            ctx.unwinding = true;
            ESCAPE_PC
        }
        fn run_self(ctx: &mut Context, entry: u32) -> u32 {
            assert_eq!(entry, SELF_CHAIN);
            SELF_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let f =
                unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[2]) };
            runtime::tcir::enter(ctx, entry, SELF_CHAIN, f)
        }
        let rows: &'static [(u32, FuncFn)] = Box::leak(Box::new([
            (CALLER, run_caller as FuncFn),
            (MID, run_mid as FuncFn),
            (UNWIND_TARGET, run_unwind as FuncFn),
            (SELF_CHAIN, run_self as FuncFn),
        ]));
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(rows),
        );
        init(&mut ctx, 1);
        ctx.memory.write::<u32>(DATA, UNWIND_TARGET);
        ctx.cpu.regs.eax = 0;
        ctx.unwinding = false;
        let got = ctx.dispatch(CALLER);
        assert_eq!(got, ESCAPE_PC, "{kind} H268: must unwind to ESCAPE_PC");
        assert!(
            ctx.unwinding,
            "{kind} H268: ctx.unwinding must stay set across intra-frame ret unwind"
        );
        assert_eq!(
            ctx.cpu.regs.eax, 0x7777,
            "{kind} H268: CALLER must not resume after target unwound"
        );

        if kind == "register" {
            SELF_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
            init(&mut ctx, 1);
            ctx.unwinding = false;
            ctx.host_stack_floor = runtime::host_sp().saturating_sub(32 * 1024) as u64;
            let got = ctx.dispatch(SELF_CHAIN);
            assert_eq!(
                got, SELF_CHAIN,
                "H266/H387: push self; ret must unwind at floor"
            );
            let hits = SELF_HITS.load(std::sync::atomic::Ordering::Relaxed);
            assert!(
                hits > 1 && hits < 500,
                "H266/H387: expected bounded push self; ret unwind, got {hits} hits"
            );
            ctx.host_stack_floor = 0;
        }
    }
}

/// H284: in portable form (all flat DOS code), a helper like `_chkstk` / `alloca` that lowers
/// `esp` below `entry_esp` and copies `[entry_esp]` to `[esp]` before `ret` must compare the
/// popped return address against `%entry_ret` and return normally to its caller instead of
/// dispatching the caller's return address nested inside the helper via `@tcir_ret_dispatch`.
#[test]
fn h284_portable_chkstk_returns_normally_without_nesting() {
    let _serial = crate::tests_exec::serial();
    const CHKSTK: u32 = 0x10900;
    const CALLER_RET: u32 = 0x10940;

    // CHKSTK: sub esp, 0x20; mov eax, [esp + 0x20]; mov [esp], eax; ret
    let chkstk_code = assemble(
        &b(|a| {
            a.sub(esp, 0x20)?;
            a.mov(eax, dword_ptr(esp + 0x20))?;
            a.mov(dword_ptr(esp), eax)?;
            a.ret()
        }),
        CHKSTK,
        "h284_chkstk",
    );
    let blks = blocks_of(&chkstk_code, CHKSTK, &[]);
    let refs: Vec<_> = blks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let r_chkstk = front::tcfn::lower(&front::tcfn::form(CHKSTK, &refs).unwrap()).0;
    let ll = llvm::module_tc(&[&r_chkstk], &|_| None);
    assert!(
        ll.contains("%entry_ret") && ll.contains("@tcir_ret_dispatch("),
        "H284: portable chkstk must compare popped pc against %entry_ret:\n{ll}"
    );

    let stub_ll = stubs(&BTreeSet::new());
    let Some(m) = load_modules(
        &[ll.as_str(), stub_ll.as_str()],
        "h284_portable_chkstk",
        &[CHKSTK],
    ) else {
        return;
    };
    static FN: Mutex<usize> = Mutex::new(0);
    *FN.lock().unwrap() = m.fns[0] as usize;
    fn run_chkstk(ctx: &mut Context, entry: u32) -> u32 {
        let f = unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(*FN.lock().unwrap()) };
        runtime::tcir::enter(ctx, entry, CHKSTK, f)
    }
    fn bad_caller_ret(ctx: &mut Context, _entry: u32) -> u32 {
        ctx.cpu.regs.edx = 0xdead;
        0x20000
    }
    let rows: &'static [(u32, FuncFn)] = Box::leak(Box::new([
        (CHKSTK, run_chkstk as FuncFn),
        (CALLER_RET, bad_caller_ret as FuncFn),
    ]));
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(rows),
    );
    init(&mut ctx, 1);
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.edx = 0;
    ctx.push32(CALLER_RET);
    let got = ctx.dispatch(CHKSTK);
    assert_eq!(
        got, CALLER_RET,
        "H284: portable chkstk must return CALLER_RET directly"
    );
    assert_eq!(
        ctx.cpu.regs.edx, 0,
        "H284: portable chkstk must NOT nest into CALLER_RET"
    );
    assert_eq!(ctx.cpu.regs.esp, 0x80000 - 0x20);
}

/// H319: a loop calling a helper `H` whose slow path does `push 1; call g; add esp, 4; push T;
/// ret` must not inline `H` as a guarded `%leaf_regs` helper (the leaf predicate must use the
/// same callee-pop lookup as the emitter), and executing the loop in portable form must dispatch
/// `T` with live registers and produce the exact result.
#[test]
fn h319_guarded_helper_after_call_push_ret_executes_correctly() {
    let _serial = crate::tests_exec::serial();
    const LOOP_PC: u32 = 0x10a00;
    const HELPER: u32 = 0x10a80;
    const CALLEE_G: u32 = 0x10ac0;
    const TARGET_T: u32 = 0x10b00;

    // LOOP: mov ebx, 2; again: mov ecx, ebx; dec ecx; call H; dec ebx; jnz again; ret
    let loop_code = assemble(
        &b(|a| {
            let mut again = a.create_label();
            a.mov(ebx, 2)?;
            a.set_label(&mut again)?;
            a.mov(ecx, ebx)?;
            a.dec(ecx)?;
            a.call(HELPER as u64)?;
            a.dec(ebx)?;
            a.jnz(again)?;
            a.ret()
        }),
        LOOP_PC,
        "h319_loop",
    );
    // H: test ecx, ecx; jz out; push 1; call g; add esp, 4; push T; ret; out: ret
    let helper_code = assemble(
        &b(|a| {
            let mut out = a.create_label();
            a.test(ecx, ecx)?;
            a.jz(out)?;
            a.push(1)?;
            a.call(CALLEE_G as u64)?;
            a.add(esp, 4)?;
            a.push(TARGET_T)?;
            a.ret()?;
            a.set_label(&mut out)?;
            a.ret()
        }),
        HELPER,
        "h319_helper",
    );
    // g: inc eax; ret
    let g_code = assemble(
        &b(|a| {
            a.inc(eax)?;
            a.ret()
        }),
        CALLEE_G,
        "h319_g",
    );
    // T: add eax, 10; ret
    let t_code = assemble(
        &b(|a| {
            a.add(eax, 10)?;
            a.ret()
        }),
        TARGET_T,
        "h319_t",
    );

    let lower = |pc: u32, code: &[u8]| {
        let blks = blocks_of(code, pc, &[]);
        let refs: Vec<_> = blks.iter().map(|(p, v)| (*p, &v[..])).collect();
        front::tcfn::lower(&front::tcfn::form(pc, &refs).unwrap()).0
    };
    let all = [
        lower(LOOP_PC, &loop_code),
        lower(HELPER, &helper_code),
        lower(CALLEE_G, &g_code),
        lower(TARGET_T, &t_code),
    ];
    let by_pc: HashMap<u32, &ir::Region> = all.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&all, &[], |_| true);
    let resolve = |pc: u32| by_pc.contains_key(&pc).then(|| format!("tcc_{pc:x}"));
    let ll_loop = llvm::module_tc_linked(&all[0], &by_pc, &resolve, &plan).0;
    let ll_helper = llvm::module_tc_linked(&all[1], &by_pc, &resolve, &plan).0;
    let ll_g = llvm::module_tc_linked(&all[2], &by_pc, &resolve, &plan).0;
    let ll_t = llvm::module_tc_linked(&all[3], &by_pc, &resolve, &plan).0;

    assert!(
        !ll_loop.contains(&format!("@tl_{HELPER:x}(")),
        "H319: helper with call + push/ret must not be inlined as a guarded leaf:\n{ll_loop}"
    );
    assert!(
        ll_helper.contains("@tcir_ret_dispatch("),
        "H319: helper must still emit @tcir_ret_dispatch for push T; ret:\n{ll_helper}"
    );

    let stub_ll = stubs(&BTreeSet::from([LOOP_PC, HELPER, CALLEE_G, TARGET_T]));
    let Some(m) = load_modules(
        &[
            ll_loop.as_str(),
            ll_helper.as_str(),
            ll_g.as_str(),
            ll_t.as_str(),
            stub_ll.as_str(),
        ],
        "h319_guarded_helper",
        &[LOOP_PC, HELPER, CALLEE_G, TARGET_T],
    ) else {
        return;
    };
    static FNS: Mutex<[usize; 4]> = Mutex::new([0; 4]);
    *FNS.lock().unwrap() = [
        m.fns[0] as usize,
        m.fns[1] as usize,
        m.fns[2] as usize,
        m.fns[3] as usize,
    ];
    fn run_loop(ctx: &mut Context, entry: u32) -> u32 {
        let f = unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[0]) };
        runtime::tcir::enter(ctx, entry, LOOP_PC, f)
    }
    fn run_helper(ctx: &mut Context, entry: u32) -> u32 {
        let f = unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[1]) };
        runtime::tcir::enter(ctx, entry, HELPER, f)
    }
    fn run_g(ctx: &mut Context, entry: u32) -> u32 {
        let f = unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[2]) };
        runtime::tcir::enter(ctx, entry, CALLEE_G, f)
    }
    fn run_t(ctx: &mut Context, entry: u32) -> u32 {
        let f = unsafe { std::mem::transmute::<usize, runtime::tcir::TFn>(FNS.lock().unwrap()[3]) };
        runtime::tcir::enter(ctx, entry, TARGET_T, f)
    }
    let rows: &'static [(u32, FuncFn)] = Box::leak(Box::new([
        (LOOP_PC, run_loop as FuncFn),
        (HELPER, run_helper as FuncFn),
        (CALLEE_G, run_g as FuncFn),
        (TARGET_T, run_t as FuncFn),
    ]));
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(rows),
    );
    init(&mut ctx, 1);
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 5;
    ctx.push32(0x1f000);
    let got = ctx.dispatch(LOOP_PC);
    assert_eq!(got, 0x1f000, "H319: LOOP must return cleanly");
    assert_eq!(ctx.cpu.regs.eax, 16, "H319: g (+1) + T (+10) on eax=5");
    assert_eq!(ctx.cpu.regs.ebx, 0);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);
}
