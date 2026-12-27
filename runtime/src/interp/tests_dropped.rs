//! Translated blocks tc kept no entry for (interp::dropped, tc codegen/kept.rs): their rows in
//! the code map run them here until the next entry the translation has. And what a builtin
//! does at the bound on nested calls. The tests of `tcir` are left out where it is: with null_page_check.

use super::tests::{context, serial};
use super::*;
use crate::{CPU, Context, Memory};
use std::sync::Mutex;

const CODE: u32 = 0x10000;
const HEAD: u32 = CODE + 5;
const KEPT: u32 = 0x20100;
const DONE: u32 = 0xdead_0000;

/// mov ecx, 5; l: add eax, ecx; dec ecx; jnz l; jmp KEPT
const LOOP: &[u8] = &[
    0xb9, 0x05, 0x00, 0x00, 0x00, 0x01, 0xc8, 0x49, 0x75, 0xfb, 0xe9, 0xf1, 0x00, 0x01, 0x00,
];
/// mov edx, 9; ret
const TAIL: &[u8] = &[0xba, 0x09, 0x00, 0x00, 0x00, 0xc3];

/// TAIL's translation (edx tells it from the interpreted bytes).
fn kept(ctx: &mut Context, entry: u32) -> u32 {
    assert_eq!(entry, KEPT);
    ctx.cpu.regs.edx = 90;
    ctx.pop32()
}

/// The translation of `jmp HEAD` at JUMP, which goes on in its own function.
fn jump(ctx: &mut Context, entry: u32) -> u32 {
    assert_eq!(entry, JUMP);
    ctx.cpu.regs.edx = 91;
    ctx.pop32()
}
const JUMP: u32 = 0x20000;

/// Two blocks without an entry and two with.
static ROWS: &[(u32, FuncFn)] = &[(CODE, dropped), (HEAD, dropped), (JUMP, jump), (KEPT, kept)];

fn sparse() -> Context {
    let mut memory = Memory::leak_new(1 << 20);
    memory[CODE..][..LOOP.len()].copy_from_slice(LOOP);
    memory[KEPT..][..TAIL.len()].copy_from_slice(TAIL);
    memory[JUMP] = 0xe9;
    memory.write::<u32>(JUMP + 1, HEAD.wrapping_sub(JUMP + 5));
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(ROWS),
    );
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(DONE);
    ctx
}

static SEEN_REGIONS: Mutex<Vec<(u32, &'static str)>> = Mutex::new(Vec::new());
fn note(pc: u32, region: &'static str) {
    SEEN_REGIONS.lock().unwrap().push((pc, region));
}

/// A pc without an entry runs interpreted, its loop at one level of the host's stack, and goes
/// over to the translation at the first entry: with the interpreter's own rule (`accepts`)
/// refusing every pc, since there is nothing else to run the block.
#[test]
fn runs_to_the_next_entry() {
    let _serial = serial();
    set_report(note);
    for enabled in [true, false] {
        set_enabled(enabled);
        for (at, sum) in [(CODE, 15), (HEAD, 6)] {
            let mut ctx = sparse();
            ctx.cpu.regs.ecx = 3;
            let before = dropped_entries();
            let r = ctx.dispatch(at);
            let entries = dropped_entries() - before;
            assert_eq!(r, DONE);
            assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.edx), (sum, 90));
            assert_eq!(entries, 1, "the loop went through dispatch");
            assert_eq!(ctx.depth, 0);
        }
    }
    set_enabled(true);
    REPORT.store(std::ptr::null_mut(), Ordering::Relaxed);
    let seen = std::mem::take(&mut *SEEN_REGIONS.lock().unwrap());
    // Each address once, under a name of its own: not a module's code tc missed ("image").
    assert!(seen.iter().all(|(_, r)| *r == "dropped"), "{seen:x?}");
}

/// A row without an entry isn't a translation: the interpreter doesn't stop at one.
#[test]
fn is_no_translation() {
    let _serial = serial();
    let ctx = sparse();
    assert!(!translated_at(&ctx, CODE) && !translated_at(&ctx, HEAD));
    assert!(translated_at(&ctx, KEPT));
    assert_eq!(exit_at(&ctx, HEAD), EXIT_NONE);
    assert_eq!(exit_at(&ctx, KEPT), EXIT_OK);
}

/// Dispatch enters a kept block that is a jump to one without an entry where it was told to,
/// and doesn't look through the jump (`follow_thunks`) into the interpreter.
#[test]
fn a_jump_to_one_is_no_thunk() {
    let _serial = serial();
    let mut ctx = sparse();
    let before = dropped_entries();
    // Twice: the second time from dispatch's cache.
    for _ in 0..2 {
        assert_eq!(ctx.dispatch(JUMP), DONE);
        assert_eq!(ctx.cpu.regs.edx, 91);
        ctx.push32(DONE);
    }
    assert_eq!(dropped_entries(), before);
}

/// An interpreted loop passes the safepoint at every backward jump, not only at a spin wait's,
/// and a JIT region's share of them once each time it reports.
#[test]
fn back_edges_are_safepoints() {
    // In a process of its own: the hook stays, and tests_safepoint.rs sets another.
    let name = concat!(module_path!(), "::back_edges_are_safepoints");
    if !super::tests_epoch::in_child("THESEUS_BACK_EDGES_TEST_CHILD", name) {
        return;
    }
    use crate::interrupt::SAFEPOINT_REQUESTS;
    static STOPS: AtomicU64 = AtomicU64::new(0);
    fn stop() {
        STOPS.fetch_add(1, Ordering::Relaxed);
    }
    let _serial = serial();
    crate::interrupt::set_safepoint_hook(stop);
    let mut ctx = sparse();
    SAFEPOINT_REQUESTS.store(1, Ordering::Relaxed);
    let r = ctx.dispatch(CODE);
    let looped = STOPS.swap(0, Ordering::Relaxed);
    back_edges(3);
    SAFEPOINT_REQUESTS.store(0, Ordering::Relaxed);
    assert_eq!(r, DONE);
    // Five trips, four jumps back.
    assert_eq!((looped, STOPS.load(Ordering::Relaxed)), (4, 1));
}

/// A builtin reached by dispatch at the bound on nested calls runs there, and a pending
/// interrupt is served first: the caller's frames aren't unwound for it. A handler that asks
/// for the next one after this call (`request_after_return`) gets it then.
#[test]
fn builtin_at_the_bound() {
    use crate::interrupt;
    static SERVED: AtomicU64 = AtomicU64::new(0);
    static AGAIN: AtomicBool = AtomicBool::new(false);
    // The handler stays, and other tests request interrupts too.
    static HERE: AtomicBool = AtomicBool::new(false);
    fn serve(ctx: &mut Context) {
        if !HERE.load(Ordering::Relaxed) {
            return;
        }
        SERVED.fetch_add(1, Ordering::Relaxed);
        assert_eq!(ctx.cpu.regs.ebx, 0, "before the builtin");
        if AGAIN.load(Ordering::Relaxed) {
            interrupt::request_after_return();
        }
    }
    let _serial = serial();
    interrupt::set_handler(serve);
    let mut ctx = context(&[]);
    for (requested, again) in [(false, false), (true, false), (true, true)] {
        AGAIN.store(again, Ordering::Relaxed);
        ctx.cpu.regs.ebx = 0;
        ctx.push32(DONE);
        ctx.depth = 7;
        let before = interrupt::max_depth();
        if requested {
            interrupt::request();
        } else {
            interrupt::set_max_depth(7);
        }
        HERE.store(true, Ordering::Relaxed);
        let r = ctx.dispatch(0xfafb_fc00);
        HERE.store(false, Ordering::Relaxed);
        let after = interrupt::max_depth();
        interrupt::set_max_depth(u32::MAX);
        assert_eq!(r, DONE);
        assert_eq!((ctx.cpu.regs.ebx, ctx.depth), (77, 7));
        assert_eq!(SERVED.swap(0, Ordering::Relaxed), requested as u64);
        let want = match (requested, again) {
            (false, _) => 7,
            (true, false) => before,
            (true, true) => 0,
        };
        assert_eq!(after, want);
    }
}

/// R28: an interpreted function doing intra-frame `push label; jmp helper; ...; ret` (where
/// `ret` pops a label pushed below `entry_esp` while the caller's return address is still on the
/// stack) must stay inside the interpreter activation rather than returning prematurely and
/// unwinding callers. A normal `ret` or unwind (`esp > entry_esp`) still returns immediately.
#[test]
fn intra_frame_push_ret_stays_in_interpreter() {
    let _serial = serial();
    const FN: u32 = 0x10200;
    const RESUME: u32 = 0x10212;
    const HELPER: u32 = 0x10230;
    const TAIL_PUSH: u32 = 0x10250;
    const UNWIND_FN: u32 = 0x10270;

    let mut memory = Memory::leak_new(1 << 20);
    // FN (0x10200):
    //   mov ecx, 3               ; b9 03 00 00 00 (5B -> 0x10205)
    // LOOP_HEAD (0x10205):
    //   push RESUME              ; 68 12 02 01 00 (5B -> 0x1020a)
    //   jmp HELPER (+0x21)       ; e9 21 00 00 00 (5B -> 0x1020f)
    //   nop; nop; nop            ; 90 90 90       (3B -> 0x10212)
    // RESUME (0x10212):
    //   dec ecx                  ; 49             (1B)
    //   jnz LOOP_HEAD (-0x10)    ; 75 f0          (2B)
    //   ret                      ; c3             (1B)
    let mut main_code = Vec::new();
    main_code.extend([0xb9, 3, 0, 0, 0]);
    main_code.push(0x68);
    main_code.extend(RESUME.to_le_bytes());
    main_code.push(0xe9);
    main_code.extend(HELPER.wrapping_sub(0x1020f).to_le_bytes());
    main_code.extend([0x90, 0x90, 0x90]);
    assert_eq!(FN + main_code.len() as u32, RESUME);
    main_code.extend([0x49, 0x75, 0xf0, 0xc3]);
    memory[FN..][..main_code.len()].copy_from_slice(&main_code);

    // HELPER (0x10230): add eax, ecx; ret  (pops RESUME with esp == entry_esp!)
    memory[HELPER..][..3].copy_from_slice(&[0x01, 0xc8, 0xc3]);

    // TAIL_PUSH (0x10250): push KEPT; ret  (tail-jumps into translated function KEPT)
    let mut tail_code = vec![0x68];
    tail_code.extend(KEPT.to_le_bytes());
    tail_code.push(0xc3);
    memory[TAIL_PUSH..][..tail_code.len()].copy_from_slice(&tail_code);

    // UNWIND_FN (0x10270): add esp, 4; ret  (pops caller's caller at entry_esp + 4, esp > entry_esp)
    memory[UNWIND_FN..][..4].copy_from_slice(&[0x83, 0xc4, 0x04, 0xc3]);

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(ROWS),
    );
    add_code_range(0x10000, 0x11000, true);

    // 1. Intra-frame `push RESUME; jmp HELPER; ...; ret` loops 3 times and returns DONE in one call.
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.push32(DONE);
    let r = run(&mut ctx, FN);
    assert_eq!(r, DONE, "must not return prematurely at RESUME");
    assert_eq!(ctx.cpu.regs.eax, 6);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);

    // 2. Intra-frame `push KEPT; ret` dispatches translated KEPT and returns DONE.
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.edx = 0;
    ctx.push32(DONE);
    let r = run(&mut ctx, TAIL_PUSH);
    assert_eq!(r, DONE);
    assert_eq!(ctx.cpu.regs.edx, 90);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);

    // 3. Negative case: unwinding above entry_esp (`esp > entry_esp`) returns immediately.
    const OUTER_RET: u32 = 0x10212; // valid code address inside CODE_PAGES!
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(OUTER_RET);
    ctx.push32(DONE);
    let r = run(&mut ctx, UNWIND_FN);
    assert_eq!(
        r, OUTER_RET,
        "ret above entry_esp must unwind out immediately even when target is valid code"
    );
    assert_eq!(ctx.cpu.regs.esp, 0x80000);

    remove_code_range(0x10000, 0x11000);
}

/// H266, H269, H270: edge cases of intra-frame `push; ret` in the interpreter and `tcir_ret_dispatch`:
/// - H270: `_chkstk`-like helpers that move `esp` below `entry_esp` and return to `[entry_esp]`
///   must still return normally rather than continuing inside the helper's activation.
/// - H269: `RETURN_FROM_X86_ADDR32` (`Context::return_from_x86` in `blocks`) is never dispatchable
///   by `can_dispatch` or intra-frame `Flow::Ret`, so a callback thunk returning to the marker
///   stops cleanly instead of panicking in `return_from_x86`.
/// - H266 / H387: threaded `push self; ret` chains hit the native host stack floor in both
///   `tcir_ret_dispatch` and `interp::run`, unwinding cleanly without overflowing the host stack.
#[cfg(not(feature = "null_page_check"))]
#[test]
fn intra_frame_push_ret_chkstk_marker_and_cap() {
    let _serial = serial();
    const CHKSTK: u32 = 0x10300;
    const CALLER_RET: u32 = 0x10340; // inside CODE_PAGES!
    const THUNK: u32 = 0x10360;
    const SELF_LOOP: u32 = 0x10380;

    let mut memory = Memory::leak_new(1 << 20);
    // CHKSTK: sub esp, 0x20; mov eax, [esp+0x20]; mov [esp], eax; ret
    // (returns to entry_ret with esp = entry_esp - 0x1c <= entry_esp!)
    memory[CHKSTK..][..11].copy_from_slice(&[
        0x83, 0xec, 0x20, // sub esp, 0x20
        0x8b, 0x44, 0x24, 0x20, // mov eax, [esp + 0x20]
        0x89, 0x04, 0x24, // mov [esp], eax
        0xc3, // ret
    ]);
    // CALLER_RET: if wrongly executed inside CHKSTK, writes edx = 0xbad and loops.
    memory[CALLER_RET..][..6].copy_from_slice(&[0xba, 0xad, 0x0b, 0x00, 0x00, 0xc3]);

    // THUNK (H269): pop eax; push 0x1234; push eax; ret
    // (returns to eax = RETURN_FROM_X86_ADDR32 while esp == entry_esp - 4 <= entry_esp!)
    memory[THUNK..][..8].copy_from_slice(&[
        0x58, // pop eax
        0x68, 0x34, 0x12, 0x00, 0x00, // push 0x1234
        0x50, // push eax
        0xc3, // ret
    ]);

    // SELF_LOOP (H266): push SELF_LOOP; ret  (dispatches translated SELF_LOOP recursively!)
    let mut self_code = vec![0x68];
    self_code.extend(SELF_LOOP.to_le_bytes());
    self_code.push(0xc3);
    memory[SELF_LOOP..][..self_code.len()].copy_from_slice(&self_code);

    static HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    fn self_trampoline(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, SELF_LOOP);
        HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        run(ctx, SELF_LOOP)
    }

    static BLOCKS: &[(u32, crate::ContFn)] = &[(
        crate::RETURN_FROM_X86_ADDR32,
        Context::return_from_x86 as crate::ContFn,
    )];
    static FUNCS: &[(u32, FuncFn)] = &[(SELF_LOOP, self_trampoline)];

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    add_code_range(0x10000, 0x11000, true);

    // 1. H270: _chkstk returns CALLER_RET directly instead of executing CALLER_RET inside CHKSTK.
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.edx = 0;
    ctx.push32(CALLER_RET);
    let r = run(&mut ctx, CHKSTK);
    assert_eq!(r, CALLER_RET);
    assert_eq!(ctx.cpu.regs.edx, 0, "_chkstk must not run caller code");
    assert_eq!(ctx.cpu.regs.esp, 0x80000 - 0x20);

    // 2. H269: can_dispatch refuses RETURN_FROM_X86_ADDR32, and thunk returns it without panic.
    assert!(!ctx.can_dispatch(crate::RETURN_FROM_X86_ADDR32));
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(crate::RETURN_FROM_X86_ADDR32);
    let r = run(&mut ctx, THUNK);
    assert_eq!(r, crate::RETURN_FROM_X86_ADDR32);
    assert_eq!(ctx.cpu.regs.esp, 0x80000 - 4);
    let st = (&raw mut ctx.cpu) as *mut u8;
    let w = unsafe { crate::tcir::tcir_ret_dispatch(st, crate::RETURN_FROM_X86_ADDR32) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_RET, crate::RETURN_FROM_X86_ADDR32)
    );

    // 3. H266 / H387: recursive intra-frame dispatch via interp and tcir_ret_dispatch unwinds
    //    cleanly once the host stack pointer drops below `host_stack_floor`.
    HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(DONE);
    ctx.host_stack_floor = crate::machine::host_sp().saturating_sub(32 * 1024) as u64;
    // `self_trampoline` -> `run(SELF_LOOP)` -> `push SELF_LOOP; ret` -> `dispatch_intra_ret(SELF_LOOP)`
    let r = self_trampoline(&mut ctx, SELF_LOOP);
    assert_eq!(r, SELF_LOOP);
    assert!(ctx.unwinding);
    let hits = HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(
        hits > 1 && hits < 500,
        "H387: expected bounded self-dispatch unwind, got {hits} hits"
    );

    // Also test tcir_ret_dispatch cap directly when already below `host_stack_floor`.
    ctx.unwinding = false;
    ctx.host_stack_floor = u64::MAX;
    let st2 = (&raw mut ctx.cpu) as *mut u8;
    let w = unsafe { crate::tcir::tcir_ret_dispatch(st2, SELF_LOOP) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_RET, SELF_LOOP)
    );

    remove_code_range(0x10000, 0x11000);
}

/// H285, H294 & H387: `tcir_jump` bounds nested indirect jumps by `host_stack_floor` (returning
/// `EXIT_JUMP | target`), and both `tcir_jump` and the interpreter's `Flow::Jump` return the
/// host-callback stop marker (`RETURN_FROM_X86_ADDR32` or a `return_from_x86` block slot) cleanly
/// instead of dispatching into `return_from_x86`'s panic.
#[cfg(not(feature = "null_page_check"))]
#[test]
fn tcir_jump_nesting_cap_and_callback_marker_jump() {
    let _serial = serial();
    const JUMP_LOOP: u32 = 0x10400;
    const CB_THUNK: u32 = 0x10420;
    const CUSTOM_MARKER: u32 = 0x00ff_fff0;

    let mut memory = Memory::leak_new(1 << 20);
    // CB_THUNK (H294): pop ecx; add esp, 4; jmp ecx
    memory[CB_THUNK..][..6].copy_from_slice(&[
        0x59, // pop ecx
        0x83, 0xc4, 0x04, // add esp, 4
        0xff, 0xe1, // jmp ecx
    ]);

    static HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    fn jump_chain(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, JUMP_LOOP);
        HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, JUMP_LOOP) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }

    static BLOCKS: &[(u32, crate::ContFn)] = &[
        (
            crate::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as crate::ContFn,
        ),
        (CUSTOM_MARKER, Context::return_from_x86 as crate::ContFn),
    ];
    static FUNCS: &[(u32, FuncFn)] = &[(JUMP_LOOP, jump_chain)];

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    add_code_range(0x10000, 0x11000, true);

    // 1. H285 / H387: nested `tcir_jump` chain unwinds cleanly once host SP reaches the floor.
    HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = crate::machine::host_sp().saturating_sub(32 * 1024) as u64;
    let st = (&raw mut ctx.cpu) as *mut u8;
    let word = unsafe { crate::tcir::tcir_jump(st, JUMP_LOOP) };
    assert_eq!(
        word,
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, JUMP_LOOP)
    );
    let hits = HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(
        hits > 1 && hits < 500,
        "H387: expected bounded tcir_jump unwind, got {hits} hits"
    );

    // Also direct check when already below `host_stack_floor`.
    ctx.host_stack_floor = u64::MAX;
    let st2 = (&raw mut ctx.cpu) as *mut u8;
    let word2 = unsafe { crate::tcir::tcir_jump(st2, JUMP_LOOP) };
    assert_eq!(
        word2,
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, JUMP_LOOP)
    );
    ctx.host_stack_floor = 0;

    // 2. H294: `tcir_jump` returns `EXIT_RET | marker` without panicking for both sentinels.
    for marker in [crate::RETURN_FROM_X86_ADDR32, CUSTOM_MARKER] {
        let st = (&raw mut ctx.cpu) as *mut u8;
        let w = unsafe { crate::tcir::tcir_jump(st, marker) };
        assert_eq!(
            w,
            crate::exit_kind::pack(crate::exit_kind::EXIT_RET, marker),
            "H294: tcir_jump must return EXIT_RET for callback marker {marker:#x}"
        );
    }

    // 3. H294: interpreter `Flow::Jump` (`pop ecx; add esp, 4; jmp ecx`) returns cleanly.
    for marker in [crate::RETURN_FROM_X86_ADDR32, CUSTOM_MARKER] {
        ctx.cpu.regs.esp = 0x80000;
        ctx.push32(0x1234_5678); // arg popped by `add esp, 4`
        ctx.push32(marker);
        let r = run(&mut ctx, CB_THUNK);
        assert_eq!(
            r, marker,
            "H294: interpreter Flow::Jump must return callback marker {marker:#x}"
        );
        assert_eq!(ctx.cpu.regs.esp, 0x80000);
    }

    remove_code_range(0x10000, 0x11000);
}

/// H282: an IR-refused function (`refused` row in `FUNCS`) executing an intra-frame `push self; ret`
/// loop must stay inside the same interpreter activation rather than re-entering `refused` via
/// `ctx.dispatch` and nesting up to 64 frames.
#[test]
fn intra_frame_push_ret_in_refused_function_stays_in_interpreter() {
    let _serial = serial();
    const REFUSED_LOOP: u32 = 0x10500;
    const EXIT_DONE: u32 = 0x20300;

    let mut memory = Memory::leak_new(1 << 20);
    // REFUSED_LOOP: dec ecx; jz +6 (ret); push REFUSED_LOOP; ret; ret
    let mut code = vec![0x49, 0x74, 0x06, 0x68];
    code.extend(REFUSED_LOOP.to_le_bytes());
    code.push(0xc3); // intra-frame ret -> REFUSED_LOOP
    code.push(0xc3); // final ret -> EXIT_DONE
    memory[REFUSED_LOOP..][..code.len()].copy_from_slice(&code);

    static FUNCS: &[(u32, FuncFn)] = &[(REFUSED_LOOP, refused as FuncFn)];
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(FUNCS),
    );
    add_code_range(0x10000, 0x11000, true);

    assert!(
        !can_dispatch_intra_ret(&ctx, REFUSED_LOOP),
        "H282: refused row must not dispatch recursively via can_dispatch_intra_ret"
    );

    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.ecx = 100; // > 64: would hit the 64-frame cap if it nested!
    ctx.push32(EXIT_DONE);
    let r = refused(&mut ctx, REFUSED_LOOP);
    assert_eq!(r, EXIT_DONE, "H282: refused loop must complete in place");
    assert_eq!(ctx.cpu.regs.ecx, 0);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);

    remove_code_range(0x10000, 0x11000);
}

/// H297, H300, H301, H302:
/// - H297 (+ H285 builtin case): below `host_stack_floor`, `tcir_jump`, `tcir_ret_dispatch`, and
///   portable `finish(EXIT_JUMP)` still run a builtin in place (never handing a builtin to the
///   trampoline), for both an ordinary import and a `longjmp`-style redirect builtin.
/// - H300: portable `enter`/`finish` `EXIT_JUMP` unwinds at `host_stack_floor` and stops cleanly on
///   `RETURN_FROM_X86_ADDR32` and `Context::return_from_x86` block slots.
/// - H301: 200 levels of recursion with one `tcir_jump` (`jmp [vtable+n]`) per level via
///   `tcir_call` / `shim` completes without unwinding or executing a single interpreter step.
/// - H302: `is_return_from_x86` answers from `func_cache` on any hit without `find_block`.
#[cfg(not(feature = "null_page_check"))]
#[test]
fn h297_h300_h301_h302_jump_builtins_portable_recursion_and_cache() {
    let _serial = serial();
    const ORDINARY_BUILTIN: u32 = 0x7000_1000;
    const LONGJMP_BUILTIN: u32 = 0x7000_2000;
    const CUSTOM_MARKER: u32 = 0x00ff_ffe0;
    const SETJMP_RESUME: u32 = 0x0002_3456;
    const CALLER_RET: u32 = 0x0002_1111;
    const PORTABLE_LOOP: u32 = 0x10600;
    const REC_FN: u32 = 0x10620;
    const THUNK_FN: u32 = 0x10640;

    fn ordinary_import(ctx: &mut Context) -> crate::Cont {
        assert_eq!(
            ctx.pop32(),
            crate::RETURN_FROM_X86_ADDR32,
            "H297: builtin must run via run_builtin with marker return address"
        );
        ctx.cpu.regs.eax = 0x1234_5678;
        crate::Cont(Context::return_from_x86, ctx.cont_pc)
    }
    fn longjmp_import(ctx: &mut Context) -> crate::Cont {
        assert_eq!(
            ctx.pop32(),
            crate::RETURN_FROM_X86_ADDR32,
            "H297: longjmp builtin must run via run_builtin with marker return address"
        );
        ctx.cpu.regs.eax = 42;
        ctx.redirect = SETJMP_RESUME;
        crate::Cont(Context::return_from_x86, ctx.cont_pc)
    }

    static PORTABLE_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    unsafe extern "C-unwind" fn portable_jump_body(_st: *mut u8, _mem: *mut u8, _pc: u32) -> u64 {
        PORTABLE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, PORTABLE_LOOP)
    }
    fn portable_loop_fn(ctx: &mut Context, entry: u32) -> u32 {
        // A frame per round, as compiled code has: with the call in tail position nothing would nest,
        // the host stack would never reach the floor and the loop wouldn't end.
        let frame = std::hint::black_box([0u8; 256]);
        let r = crate::tcir::enter(ctx, entry, PORTABLE_LOOP, portable_jump_body);
        std::hint::black_box(&frame);
        r
    }

    // H301: 200-level recursion where each level keeps its guest stack frame (return address on
    // guest stack) while making a guest call to THUNK_FN, which does an indirect tail jump
    // (`tcir_jump`) back to REC_FN.
    static REC_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    fn rec_fn(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, REC_FN);
        REC_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if ctx.cpu.regs.ecx == 0 {
            return ctx.pop32();
        }
        ctx.cpu.regs.ecx -= 1;
        ctx.cpu.regs.eax += 1;
        ctx.push32(CALLER_RET);
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_call(st, THUNK_FN) };
        assert_eq!(
            word,
            crate::exit_kind::pack(crate::exit_kind::EXIT_RET, CALLER_RET),
            "H301: recursive call with one tcir_jump per level must not unwind"
        );
        ctx.pop32()
    }
    fn thunk_fn(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, THUNK_FN);
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, REC_FN) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        assert_eq!(
            kind,
            crate::exit_kind::EXIT_RET,
            "H301: tcir_jump inside recursion must not cap at depth 64"
        );
        pc
    }

    static BLOCKS: &[(u32, crate::ContFn)] = &[
        (
            crate::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as crate::ContFn,
        ),
        (CUSTOM_MARKER, Context::return_from_x86 as crate::ContFn),
        (ORDINARY_BUILTIN, ordinary_import as crate::ContFn),
        (LONGJMP_BUILTIN, longjmp_import as crate::ContFn),
    ];
    static FUNCS: &[(u32, FuncFn)] = &[
        (PORTABLE_LOOP, portable_loop_fn),
        (REC_FN, rec_fn),
        (THUNK_FN, thunk_fn),
    ];

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    ctx.cpu.regs.esp = 0x80000;

    // 1. H297: below `host_stack_floor`, tcir_jump, tcir_ret_dispatch, tcir_call, tcir_dispatch,
    //    and portable finish(EXIT_JUMP) all run both an ordinary import and longjmp in place.
    ctx.host_stack_floor = u64::MAX;
    ctx.unwinding = false;
    ctx.cpu.regs.eax = 0;
    ctx.push32(CALLER_RET);
    let w = unsafe { crate::tcir::tcir_jump((&raw mut ctx.cpu) as *mut u8, ORDINARY_BUILTIN) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_RET, CALLER_RET)
    );
    assert_eq!(ctx.cpu.regs.eax, 0x1234_5678);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);
    assert!(!ctx.unwinding);

    ctx.cpu.regs.eax = 0;
    ctx.push32(CALLER_RET);
    let w = unsafe { crate::tcir::tcir_jump((&raw mut ctx.cpu) as *mut u8, LONGJMP_BUILTIN) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, SETJMP_RESUME)
    );
    assert_eq!(ctx.cpu.regs.eax, 42);

    // H297 in tcir_ret_dispatch below floor (ordinary import and longjmp).
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.push32(CALLER_RET);
    let w =
        unsafe { crate::tcir::tcir_ret_dispatch((&raw mut ctx.cpu) as *mut u8, ORDINARY_BUILTIN) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_RET, CALLER_RET)
    );
    assert_eq!(ctx.cpu.regs.eax, 0x1234_5678);

    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.push32(CALLER_RET);
    let w =
        unsafe { crate::tcir::tcir_ret_dispatch((&raw mut ctx.cpu) as *mut u8, LONGJMP_BUILTIN) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, SETJMP_RESUME)
    );
    assert_eq!(ctx.cpu.regs.eax, 42);

    // H297 + H387 in tcir_call and tcir_dispatch below floor.
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.unwinding = false;
    ctx.push32(CALLER_RET);
    let w = unsafe { crate::tcir::tcir_call((&raw mut ctx.cpu) as *mut u8, ORDINARY_BUILTIN) };
    assert_eq!(
        w,
        crate::exit_kind::pack(crate::exit_kind::EXIT_RET, CALLER_RET)
    );
    assert_eq!(ctx.cpu.regs.eax, 0x1234_5678);

    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.unwinding = false;
    ctx.push32(CALLER_RET);
    let r = unsafe { crate::tcir::tcir_dispatch((&raw mut ctx.cpu) as *mut u8, ORDINARY_BUILTIN) };
    assert_eq!(r, CALLER_RET);
    assert_eq!(ctx.cpu.regs.eax, 0x1234_5678);

    // H297 + H300 in portable finish(EXIT_JUMP) below floor.
    unsafe extern "C-unwind" fn portable_ord(_st: *mut u8, _mem: *mut u8, _pc: u32) -> u64 {
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, ORDINARY_BUILTIN)
    }
    unsafe extern "C-unwind" fn portable_ljmp(_st: *mut u8, _mem: *mut u8, _pc: u32) -> u64 {
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, LONGJMP_BUILTIN)
    }
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.unwinding = false;
    ctx.push32(CALLER_RET);
    let r = crate::tcir::enter(&mut ctx, 0x10680, 0x10680, portable_ord);
    assert_eq!(r, CALLER_RET);
    assert_eq!(ctx.cpu.regs.eax, 0x1234_5678);
    assert!(!ctx.unwinding);

    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.eax = 0;
    ctx.unwinding = false;
    ctx.push32(CALLER_RET);
    let r = crate::tcir::enter(&mut ctx, 0x10680, 0x10680, portable_ljmp);
    assert_eq!(r, SETJMP_RESUME);
    assert_eq!(ctx.cpu.regs.eax, 42);
    assert!(ctx.unwinding);
    ctx.unwinding = false;

    // 2. H300 / H387: portable EXIT_JUMP unwinds at `host_stack_floor` and stops on callback markers.
    PORTABLE_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = crate::machine::host_sp().saturating_sub(32 * 1024) as u64;
    let r = crate::tcir::enter(&mut ctx, PORTABLE_LOOP, PORTABLE_LOOP, portable_jump_body);
    assert_eq!(r, PORTABLE_LOOP);
    assert!(ctx.unwinding);
    let phits = PORTABLE_HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(
        phits > 1 && phits < 500,
        "H387: expected bounded portable EXIT_JUMP unwind, got {phits} hits"
    );
    ctx.unwinding = false;
    ctx.host_stack_floor = 0;

    for marker in [crate::RETURN_FROM_X86_ADDR32, CUSTOM_MARKER] {
        ctx.cpu.regs.ebx = marker;
        unsafe extern "C-unwind" fn portable_marker(st: *mut u8, _mem: *mut u8, _pc: u32) -> u64 {
            let m = unsafe {
                (*(st.sub(std::mem::offset_of!(Context, cpu)) as *const Context))
                    .cpu
                    .regs
                    .ebx
            };
            crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, m)
        }
        let r = crate::tcir::enter(&mut ctx, 0x10690, 0x10690, portable_marker);
        assert_eq!(
            r, marker,
            "H300: portable EXIT_JUMP must return callback marker {marker:#x} cleanly"
        );
        assert!(!ctx.unwinding);
    }

    // 3. H301 / H387: 200 levels of recursion with one tcir_jump per level, 0 interpreter steps.
    crate::ircount::set_on(true);
    let steps_before = crate::ircount::get(crate::ircount::STEP);
    REC_CALLS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = crate::machine::compute_host_stack_floor();
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.ecx = 200;
    ctx.cpu.regs.eax = 0;
    ctx.push32(CALLER_RET);
    let r = unsafe { crate::tcir::shim((&raw mut ctx.cpu) as *mut u8, REC_FN, rec_fn) };
    let steps_after = crate::ircount::get(crate::ircount::STEP);
    crate::ircount::set_on(false);
    assert_eq!(r, CALLER_RET);
    assert_eq!(ctx.cpu.regs.eax, 200);
    assert_eq!(REC_CALLS.load(std::sync::atomic::Ordering::Relaxed), 201);
    assert_eq!(
        steps_after, steps_before,
        "H301: 200-level recursion with one indirect jump per level must execute 0 interpreter steps"
    );
    ctx.host_stack_floor = 0;

    // 4. H302: is_return_from_x86 answers from func_cache on any hit.
    use crate::machine::{FuncCacheSlot, Target, func_slot};
    // Cache hit with Target::Func at CUSTOM_MARKER address returns false (proves cache answered
    // without falling through to find_block, which holds return_from_x86 at CUSTOM_MARKER).
    ctx.func_cache[func_slot(CUSTOM_MARKER)] =
        FuncCacheSlot::from_pair(CUSTOM_MARKER, Some(Target::Func(rec_fn, CUSTOM_MARKER)));
    assert!(
        !ctx.is_return_from_x86(CUSTOM_MARKER),
        "H302: cached Target::Func hit must answer false without find_block"
    );
    // Cache hit with Target::Builtin(return_from_x86) returns true.
    ctx.func_cache[func_slot(CUSTOM_MARKER)] = FuncCacheSlot::from_pair(
        CUSTOM_MARKER,
        Some(Target::Builtin(Context::return_from_x86 as crate::ContFn)),
    );
    assert!(
        ctx.is_return_from_x86(CUSTOM_MARKER),
        "H302: cached Target::Builtin(return_from_x86) hit must answer true"
    );
}

/// H349, H387 & H389:
/// - H349: interpreter `dispatch_intra_ret` (`push <builtin>; ret`) below `host_stack_floor` runs
///   both an ordinary import and a `longjmp` redirect builtin in place rather than handing the
///   builtin's address to the trampoline.
/// - H387 (portable recursion): 200-level recursion through portable `finish(EXIT_JUMP)` completes
///   with 0 interpreter steps.
/// - H387 + H389 (real interpreter `call h; h: pop eax; jmp eax`): all-interpreted non-returning
///   call/pop/jmp loop unwinds cleanly via `Flow::Call`'s `host_stack_floor` check and finishes
///   1000 iterations through the trampoline without overflowing the host stack.
/// - H387 (push/pop pair & fiber stack switches): `host_stack_floor` bounds `push/jmp`/`pop/jmp`
///   and cross-stack ping-pong uniformly without TEB heuristics, while trampoline re-arming
///   (`enter_func` / `cpu_loop` / `call_x64`) restores the enclosing floor on return.
#[cfg(not(feature = "null_page_check"))]
#[test]
fn h349_h387_host_stack_floor_builtins_interp_loop_and_fibers() {
    let _serial = serial();
    const ORDINARY_BUILTIN: u32 = 0x7000_3000;
    const LONGJMP_BUILTIN: u32 = 0x7000_4000;
    const SETJMP_RESUME: u32 = 0x0003_4567;
    const CALLER_RET: u32 = 0x0003_1111;
    const INTERP_ORD: u32 = 0x10700;
    const INTERP_LJMP: u32 = 0x10720;
    const INTERP_LOOP: u32 = 0x10740;
    const INTERP_HANDLER: u32 = 0x10760;
    const NONRET_CALLER: u32 = 0x10750;
    const NONRET_FN: u32 = 0x10768;
    const PUSH_JMP_A: u32 = 0x10780;
    const POP_JMP_B: u32 = 0x107a0;
    const PORT_REC: u32 = 0x107c0;
    const PORT_THUNK: u32 = 0x107e0;
    const PING_A: u32 = 0x10800;
    const PING_B: u32 = 0x10820;

    fn ordinary_import(ctx: &mut Context) -> crate::Cont {
        assert_eq!(
            ctx.pop32(),
            crate::RETURN_FROM_X86_ADDR32,
            "H349: builtin must run via run_builtin with marker return address"
        );
        ctx.cpu.regs.eax = 0xdead_beef;
        crate::Cont(Context::return_from_x86, ctx.cont_pc)
    }
    fn longjmp_import(ctx: &mut Context) -> crate::Cont {
        assert_eq!(
            ctx.pop32(),
            crate::RETURN_FROM_X86_ADDR32,
            "H349: longjmp builtin must run via run_builtin with marker return address"
        );
        ctx.cpu.regs.eax = 77;
        ctx.redirect = SETJMP_RESUME;
        crate::Cont(Context::return_from_x86, ctx.cont_pc)
    }

    static NONRET_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    fn nonret_caller(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, NONRET_CALLER);
        ctx.push32(CALLER_RET);
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_call(st, NONRET_FN) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }
    fn nonret_handler(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, NONRET_FN);
        NONRET_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _discarded_ret = ctx.pop32();
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, NONRET_CALLER) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }

    static PUSHPOP_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    fn push_jmp_a(ctx: &mut Context, _entry: u32) -> u32 {
        PUSHPOP_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ctx.push32(0x1111);
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, POP_JMP_B) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }
    fn pop_jmp_b(ctx: &mut Context, _entry: u32) -> u32 {
        PUSHPOP_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = ctx.pop32();
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, PUSH_JMP_A) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }

    static PORT_REC_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    unsafe extern "C-unwind" fn port_thunk_body(_st: *mut u8, _mem: *mut u8, _pc: u32) -> u64 {
        crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, PORT_REC)
    }
    fn port_thunk(ctx: &mut Context, entry: u32) -> u32 {
        crate::tcir::enter(ctx, entry, PORT_THUNK, port_thunk_body)
    }
    fn port_rec(ctx: &mut Context, _entry: u32) -> u32 {
        PORT_REC_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if ctx.cpu.regs.ecx == 0 {
            return ctx.pop32();
        }
        ctx.cpu.regs.ecx -= 1;
        ctx.cpu.regs.eax += 1;
        ctx.push32(CALLER_RET);
        let r = ctx.dispatch(PORT_THUNK);
        assert_eq!(
            r, CALLER_RET,
            "H387: portable EXIT_JUMP recursion must complete without unwinding"
        );
        ctx.pop32()
    }

    static PING_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    fn ping_a(ctx: &mut Context, _entry: u32) -> u32 {
        PING_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ctx.cpu.regs.esp = 0x40000;
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, PING_B) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }
    fn ping_b(ctx: &mut Context, _entry: u32) -> u32 {
        PING_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ctx.cpu.regs.esp = 0x80000;
        let st = (&raw mut ctx.cpu) as *mut u8;
        let word = unsafe { crate::tcir::tcir_jump(st, PING_A) };
        let (kind, pc) = crate::exit_kind::unpack(word);
        if kind == crate::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }

    let mut memory = Memory::leak_new(1 << 20);
    // INTERP_ORD: push ORDINARY_BUILTIN; ret
    let mut ord_code = vec![0x68];
    ord_code.extend_from_slice(&ORDINARY_BUILTIN.to_le_bytes());
    ord_code.push(0xc3);
    memory[INTERP_ORD..][..ord_code.len()].copy_from_slice(&ord_code);

    // INTERP_LJMP: push LONGJMP_BUILTIN; ret
    let mut ljmp_code = vec![0x68];
    ljmp_code.extend_from_slice(&LONGJMP_BUILTIN.to_le_bytes());
    ljmp_code.push(0xc3);
    memory[INTERP_LJMP..][..ljmp_code.len()].copy_from_slice(&ljmp_code);

    // H387 + H389: real interpreter `call h; h: pop eax; jmp eax` loop in guest x86 bytes!
    // INTERP_LOOP:
    //   85 c9       test ecx, ecx
    //   74 08       jz +8 (ret at INTERP_LOOP+12)
    //   49          dec ecx
    //   e8 rel32    call INTERP_HANDLER (pushes INTERP_LOOP+10 = `jmp INTERP_LOOP`)
    //   eb f4       jmp -12 (back to INTERP_LOOP)
    //   c3          ret
    let mut loop_code = vec![0x85, 0xc9, 0x74, 0x08, 0x49, 0xe8];
    let rel = INTERP_HANDLER.wrapping_sub(INTERP_LOOP + 10);
    loop_code.extend_from_slice(&rel.to_le_bytes());
    loop_code.extend_from_slice(&[0xeb, 0xf4, 0xc3]);
    memory[INTERP_LOOP..][..loop_code.len()].copy_from_slice(&loop_code);

    // INTERP_HANDLER:
    //   58          pop eax   (pops INTERP_LOOP+10)
    //   ff e0       jmp eax   (non-returning jump back to `jmp INTERP_LOOP`)
    memory[INTERP_HANDLER..][..3].copy_from_slice(&[0x58, 0xff, 0xe0]);

    static BLOCKS: &[(u32, crate::ContFn)] = &[
        (
            crate::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as crate::ContFn,
        ),
        (ORDINARY_BUILTIN, ordinary_import as crate::ContFn),
        (LONGJMP_BUILTIN, longjmp_import as crate::ContFn),
    ];
    static FUNCS: &[(u32, FuncFn)] = &[
        (NONRET_CALLER, nonret_caller),
        (NONRET_FN, nonret_handler),
        (PUSH_JMP_A, push_jmp_a),
        (POP_JMP_B, pop_jmp_b),
        (PORT_REC, port_rec),
        (PORT_THUNK, port_thunk),
        (PING_A, ping_a),
        (PING_B, ping_b),
    ];

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    add_code_range(0x10000, 0x11000, true);

    // 1. H349: interpreter dispatch_intra_ret runs both builtins in place below `host_stack_floor`.
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(CALLER_RET);
    ctx.cpu.regs.eax = 0;
    ctx.unwinding = false;
    ctx.host_stack_floor = u64::MAX;
    let r = run(&mut ctx, INTERP_ORD);
    assert_eq!(
        r, CALLER_RET,
        "H349: interpreter push/ret to builtin at floor must run builtin in place"
    );
    assert_eq!(ctx.cpu.regs.eax, 0xdead_beef);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);

    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(CALLER_RET);
    ctx.cpu.regs.eax = 0;
    ctx.unwinding = false;
    let r = run(&mut ctx, INTERP_LJMP);
    assert_eq!(
        r, SETJMP_RESUME,
        "H349: interpreter push/ret to longjmp builtin at floor must run builtin in place"
    );
    assert_eq!(ctx.cpu.regs.eax, 77);
    assert!(ctx.unwinding);
    ctx.unwinding = false;

    // 2. H387: portable EXIT_JUMP recursion (200 levels) completes with 0 interpreter steps.
    crate::ircount::set_on(true);
    let steps_before = crate::ircount::get(crate::ircount::STEP);
    PORT_REC_CALLS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = crate::machine::compute_host_stack_floor();
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.ecx = 200;
    ctx.cpu.regs.eax = 0;
    ctx.push32(CALLER_RET);
    let r = port_rec(&mut ctx, PORT_REC);
    let steps_after = crate::ircount::get(crate::ircount::STEP);
    crate::ircount::set_on(false);
    assert_eq!(r, CALLER_RET);
    assert_eq!(ctx.cpu.regs.eax, 200);
    assert_eq!(
        PORT_REC_CALLS.load(std::sync::atomic::Ordering::Relaxed),
        201
    );
    assert_eq!(steps_after, steps_before);

    // 3. H387 + H389: real all-interpreted `call h; h: pop eax; jmp eax` loop unwinds cleanly
    //    when host SP drops below `host_stack_floor`, and completes 1000 iterations through a
    //    trampoline loop without overflowing the host stack.
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.ecx = 1000;
    ctx.push32(CALLER_RET);
    ctx.host_stack_floor = crate::machine::host_sp().saturating_sub(32 * 1024) as u64;
    let mut pc = INTERP_LOOP;
    let mut unwinds = 0u32;
    while pc != CALLER_RET {
        ctx.unwinding = false;
        pc = ctx.dispatch(pc);
        if pc != CALLER_RET {
            assert!(
                ctx.unwinding,
                "H387: expected unwinding exit at host_stack_floor, got pc={pc:#x}"
            );
            unwinds += 1;
            assert!(unwinds < 200, "too many unwinds");
        }
    }
    assert!(
        unwinds >= 2,
        "H387: 1000-iteration interpreted call/pop/jmp loop must unwind periodically at 32 KiB floor, got {unwinds}"
    );
    assert_eq!(ctx.cpu.regs.ecx, 0);
    assert_eq!(ctx.cpu.regs.esp, 0x80000);

    // 4. H387: non-returning `tcir_call` + `tcir_jump`, push/pop pair, and fiber stack-switch
    //    ping-pong are all bounded uniformly by `host_stack_floor`.
    let tight = crate::machine::host_sp().saturating_sub(32 * 1024) as u64;

    NONRET_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = tight;
    ctx.cpu.regs.esp = 0x80000;
    ctx.unwinding = false;
    let r = nonret_caller(&mut ctx, NONRET_CALLER);
    assert!(
        r == NONRET_CALLER || r == NONRET_FN,
        "H387: expected unwind at NONRET_CALLER or NONRET_FN, got {r:#x}"
    );
    assert!(ctx.unwinding);
    let nhits = NONRET_HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(nhits > 1 && nhits < 500, "nonret hits={nhits}");
    let want_esp = if r == NONRET_FN { 0x80000 - 4 } else { 0x80000 };
    assert_eq!(ctx.cpu.regs.esp, want_esp);

    PUSHPOP_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = tight;
    ctx.cpu.regs.esp = 0x80000;
    let w = unsafe { crate::tcir::tcir_jump((&raw mut ctx.cpu) as *mut u8, PUSH_JMP_A) };
    assert_eq!(crate::exit_kind::unpack(w).0, crate::exit_kind::EXIT_JUMP);
    let pphits = PUSHPOP_HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(pphits > 1 && pphits < 500, "pushpop hits={pphits}");

    PING_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    ctx.host_stack_floor = tight;
    ctx.cpu.regs.esp = 0x80000;
    let w = unsafe { crate::tcir::tcir_jump((&raw mut ctx.cpu) as *mut u8, PING_A) };
    assert_eq!(crate::exit_kind::unpack(w).0, crate::exit_kind::EXIT_JUMP);
    let ping_hits = PING_HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(ping_hits > 1 && ping_hits < 500, "ping hits={ping_hits}");

    // 5. H387: trampoline (`call32_x86` / `enter_func`) arms and restores `host_stack_floor`.
    ctx.host_stack_floor = 0x1234_5678;
    ctx.cpu.regs.esp = 0x80000;
    ctx.cpu.regs.ecx = 10;
    ctx.call32_x86(crate::Cont(Context::enter_func, INTERP_LOOP), Vec::new());
    assert_eq!(ctx.cpu.regs.ecx, 0);
    assert_eq!(
        ctx.host_stack_floor, 0x1234_5678,
        "H387: trampoline must restore enclosing host_stack_floor on exit"
    );

    #[cfg(feature = "x64")]
    {
        // H387: `call_x64` arms a valid non-zero host stack floor and restores it on return.
        fn cb64(ctx: &mut Context) -> crate::Cont {
            assert_ne!(ctx.host_stack_floor, 0);
            assert_ne!(ctx.host_stack_floor, 0x1234_5678);
            assert!((crate::machine::host_sp() as u64) >= ctx.host_stack_floor);
            let ret = ctx.memory.read::<u64>(ctx.cpu64.regs.rsp as u32) as u32;
            ctx.cpu64.regs.rsp += 8;
            crate::Cont(Context::return_from_x86, ret)
        }
        ctx.cpu64.regs.rsp = 0x70000;
        ctx.host_stack_floor = 0x1234_5678;
        ctx.call_x64(crate::Cont(cb64, 0x107f0), &[]);
        assert_eq!(ctx.host_stack_floor, 0x1234_5678);
    }

    remove_code_range(0x10000, 0x11000);
}

/// H302 + H351: interpreter `Flow::Jump` caches in-range targets in `d.stay` and checks
/// `is_return_from_x86` on a `d.stay` miss: executing an indirect `jmp eax` first to a normal
/// in-range code target (populating `d.stay`) and then to `RETURN_FROM_X86_ADDR32` and a
/// `return_from_x86` block slot must miss `d.stay` and return each callback marker cleanly.
#[test]
fn h302_interp_flow_jump_checks_callback_marker_after_stay_miss() {
    let _serial = serial();
    const JMP_SITE: u32 = 0x10900;
    const NORMAL_DST: u32 = 0x10910;
    const CUSTOM_MARKER: u32 = 0x00ff_ffd0;
    const CALLER_RET: u32 = 0x0003_2222;

    let mut memory = Memory::leak_new(1 << 20);
    // JMP_SITE: jmp eax (FF E0)
    memory[JMP_SITE..][..2].copy_from_slice(&[0xff, 0xe0]);
    // NORMAL_DST: mov edx, 0x55; ret
    memory[NORMAL_DST..][..6].copy_from_slice(&[0xba, 0x55, 0x00, 0x00, 0x00, 0xc3]);

    static BLOCKS: &[(u32, crate::ContFn)] = &[
        (
            crate::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as crate::ContFn,
        ),
        (CUSTOM_MARKER, Context::return_from_x86 as crate::ContFn),
    ];

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::EMPTY,
    );
    add_code_range(0x10000, 0x11000, true);

    // First run: jmp eax -> NORMAL_DST (stays in interpreter, populates `d.stay` cache slot).
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(CALLER_RET);
    ctx.cpu.regs.eax = NORMAL_DST;
    ctx.cpu.regs.edx = 0;
    let r = run(&mut ctx, JMP_SITE);
    assert_eq!(r, CALLER_RET);
    assert_eq!(ctx.cpu.regs.edx, 0x55);

    // Second and third runs: same `jmp eax` instruction now targets callback markers; must miss
    // `d.stay`, hit `is_return_from_x86`, and return the marker cleanly without panicking.
    for marker in [crate::RETURN_FROM_X86_ADDR32, CUSTOM_MARKER] {
        ctx.cpu.regs.esp = 0x80000;
        ctx.cpu.regs.eax = marker;
        let r = run(&mut ctx, JMP_SITE);
        assert_eq!(
            r, marker,
            "H302: interpreter Flow::Jump must return callback marker {marker:#x} on d.stay miss"
        );
    }

    remove_code_range(0x10000, 0x11000);
}

/// H446 + H447: host stack floor budget (8 MiB reserve on >= 64 MiB stacks, half of remaining
/// stack on smaller stacks, nested trampoline headroom), switched-stack bounds RAII guard
/// (including unwind restoration), and floor refusal counter.
#[cfg(not(target_family = "wasm"))]
#[test]
fn h446_h447_host_stack_floor_budget_and_bounds_guard() {
    use crate::machine::{
        compute_floor_for, host_sp, host_stack_bounds_for, host_stack_floor_refusals,
        push_host_stack_bounds,
    };

    // 1. H447 budget formula across large (>= 64 MiB), small, nested, and unknown stacks.
    let lo256 = 0x1_0000_0000usize;
    let hi256 = lo256 + (256 << 20);
    assert_eq!(
        compute_floor_for(hi256 - 4096, Some((lo256, hi256))),
        (lo256 + (8 << 20)) as u64
    );
    assert_eq!(
        compute_floor_for(hi256 - (120 << 20), Some((lo256, hi256))),
        (lo256 + (8 << 20)) as u64
    );
    let sp10 = lo256 + (10 << 20);
    assert_eq!(
        compute_floor_for(sp10, Some((lo256, hi256))),
        (sp10 - (5 << 20)) as u64
    );
    let lo8 = 0x2_0000_0000usize;
    let hi8 = lo8 + (8 << 20);
    let sp8 = hi8 - 4096;
    assert_eq!(
        compute_floor_for(sp8, Some((lo8, hi8))),
        (sp8 - (sp8 - lo8) / 2) as u64
    );
    let foreign_sp = 0x5_0000_0000usize;
    assert_eq!(
        compute_floor_for(foreign_sp, Some((lo8, hi8))),
        (foreign_sp - (512 << 10)) as u64
    );

    // 2. H446: `push_host_stack_bounds` overrides bounds when `sp` is inside and restores on
    //    both normal drop and panic unwind.
    let sp = host_sp();
    let custom_lo = sp.saturating_sub(128 << 20);
    let custom_hi = sp.saturating_add(4096);
    let orig = host_stack_bounds_for(sp);
    {
        let _g = push_host_stack_bounds(custom_lo, custom_hi);
        assert_eq!(host_stack_bounds_for(sp), Some((custom_lo, custom_hi)));
    }
    assert_eq!(host_stack_bounds_for(sp), orig);
    let unwound = std::panic::catch_unwind(|| {
        let _g = push_host_stack_bounds(custom_lo, custom_hi);
        assert_eq!(host_stack_bounds_for(sp), Some((custom_lo, custom_hi)));
        panic!("test unwind");
    });
    assert!(unwound.is_err());
    assert_eq!(
        host_stack_bounds_for(sp),
        orig,
        "H446: HostStackBoundsGuard must restore bounds on panic unwind"
    );

    // 3. H447: refusal counter increments when `host_stack_low` refuses.
    let memory = Memory::leak_new(1 << 20);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    let before = host_stack_floor_refusals();
    ctx.host_stack_floor = u64::MAX;
    assert!(ctx.host_stack_low());
    assert!(host_stack_floor_refusals() > before);
}
