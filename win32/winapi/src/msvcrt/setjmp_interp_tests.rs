//! setjmp/longjmp in interpreted code, as pe-interp runs a program (no translated functions:
//! every guest instruction goes through the runtime's interpreter). longjmp used to assert
//! function-mode code and panicked there (kernel32 sync.c's vectored handler longjmps out of
//! the exception EnterCriticalSection raises). The interpreter follows the builtin's
//! ctx.redirect like translated function-mode code, so the jump lands after the _setjmp call
//! with the registers it saved, and _setjmp "returns" longjmp's value (C: 0 becomes 1).

use crate::test_util::{context, in_own_process};
use runtime::{Cont, ContFn, Context, RETURN_FROM_X86_ADDR32};

const SETJMP: u32 = 0xfafb_0000;
const LONGJMP: u32 = 0xfafb_0010;
const CODE: u32 = 0x3000;
const BUF: u32 = 0x4000;
const FS: u32 = 0x5000;

fn return_from_x86(ctx: &mut Context) -> Cont {
    ctx.return_from_x86()
}

/// The builtins as a pe-interp code map has them (address order), and where call_guest returns.
static BLOCKS: [(u32, ContFn); 3] = [
    (SETJMP, crate::msvcrt::_setjmp3_stdcall),
    (LONGJMP, crate::msvcrt::longjmp_stdcall),
    (RETURN_FROM_X86_ADDR32, return_from_x86),
];

fn rel(next: u32, target: u32) -> [u8; 4] {
    target.wrapping_sub(next).to_le_bytes()
}

/// `if (setjmp(buf)) return eax; ebx = 0x1234; longjmp(buf, val); ud2;` as 32-bit code.
fn program(val: u8) -> Vec<u8> {
    let mut c = vec![0x68]; // 3000 push BUF
    c.extend(BUF.to_le_bytes());
    c.push(0xe8); // 3005 call SETJMP
    c.extend(rel(CODE + 0x0a, SETJMP));
    c.extend([0x83, 0xc4, 0x04]); // 300a add esp, 4
    c.extend([0x85, 0xc0]); // 300d test eax, eax
    c.extend([0x75, 0x13]); // 300f jnz 3024
    c.push(0xbb); // 3011 mov ebx, 0x1234 (callee-saved: longjmp restores it)
    c.extend(0x1234u32.to_le_bytes());
    c.extend([0x6a, val]); // 3016 push val
    c.push(0x68); // 3018 push BUF
    c.extend(BUF.to_le_bytes());
    c.push(0xe8); // 301d call LONGJMP
    c.extend(rel(CODE + 0x22, LONGJMP));
    c.extend([0x0f, 0x0b]); // 3022 ud2 (never reached)
    c.push(0xc3); // 3024 ret
    c
}

fn run(val: u8) -> (u32, u32) {
    let mut ctx = context();
    ctx.blocks = runtime::CodeMap::made(&BLOCKS);
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FS, 0xffff_ffff);
    ctx.cpu.regs.ebx = 0x5555;
    for (i, b) in program(val).into_iter().enumerate() {
        ctx.memory.write::<u8>(CODE + i as u32, b);
    }
    ctx.call32_x86(Cont(Context::enter_func, CODE), vec![]);
    (ctx.cpu.regs.eax, ctx.cpu.regs.ebx)
}

#[test]
fn longjmp_in_interpreted_code() {
    in_own_process(
        concat!(module_path!(), "::longjmp_in_interpreted_code"),
        || {
            // pe-interp's configuration: the interpreter takes code anywhere in guest memory.
            runtime::interp_api::set_heap_code(true);
            assert!(runtime::interp_enabled());
            // setjmp returns 7 the second time; ebx is back to its value at setjmp.
            assert_eq!(run(7), (7, 0x5555));
            // longjmp(buf, 0) makes setjmp return 1.
            assert_eq!(run(0), (1, 0x5555));
        },
    );
}

/// H20: `longjmp` sets `ctx.jump_frame` to the target's post-return `esp` so a stale
/// `ctx.jump_frame` left behind by a compiled-code-caught C++ exception (`resume_in_self`)
/// neither makes an in-callback `longjmp` falsely unwind out of the callback nor prevents an
/// out-of-callback `longjmp` from unwinding out of the callback.
#[test]
fn h20_longjmp_sets_jump_frame_overriding_stale_cxx_eh_frame() {
    in_own_process(
        concat!(
            module_path!(),
            "::h20_longjmp_sets_jump_frame_overriding_stale_cxx_eh_frame"
        ),
        || {
            runtime::interp_api::set_heap_code(true);
            assert!(runtime::interp_enabled());

            // Case 1: In-callback `longjmp` with a stale OUTER `jump_frame` (above callback's
            // `target_esp`). `longjmp` must overwrite `jump_frame` with its own inner target esp
            // so the callback finishes normally instead of falsely triggering `CallbackJump`.
            let mut ctx = context();
            ctx.blocks = runtime::CodeMap::made(&BLOCKS);
            ctx.cpu.regs.fs_base = FS;
            ctx.memory.write::<u32>(FS, 0xffff_ffff);
            // Set TEB stack bounds [StackLimit, StackBase] so `stack_hi32` sees the stack span.
            ctx.memory.write::<u32>(FS + 4, 0xa000);
            ctx.memory.write::<u32>(FS + 8, 0x6000);
            ctx.cpu.regs.esp = 0x8000;
            ctx.cpu.regs.ebx = 0x5555;
            for (i, b) in program(7).into_iter().enumerate() {
                ctx.memory.write::<u8>(CODE + i as u32, b);
            }
            // Simulate a stale outer `jump_frame` left by `cxx_eh` + `resume_in_self`.
            ctx.jump_frame = 0x9000;
            ctx.callback_unwind_depth = 1;
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ctx.call_guest(Cont(Context::enter_func, CODE), &[]);
            }));
            assert!(
                res.is_ok(),
                "H20: stale outer jump_frame falsely unwound an in-callback longjmp"
            );
            assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.ebx), (7, 0x5555));

            // Case 2: Out-of-callback `longjmp` with a stale INNER `jump_frame` (below callback's
            // `target_esp`). `longjmp` must overwrite `jump_frame` with the outer target esp so
            // `call_guest` unwinds via `CallbackJump` instead of running the target nested.
            let mut ctx2 = context();
            ctx2.blocks = runtime::CodeMap::made(&BLOCKS);
            ctx2.cpu.regs.fs_base = FS;
            ctx2.memory.write::<u32>(FS, 0xffff_ffff);
            ctx2.memory.write::<u32>(FS + 4, 0xa000);
            ctx2.memory.write::<u32>(FS + 8, 0x6000);
            // Populate `jmp_buf` pointing to an outer frame at esp = 0x8fc0 (above callback's
            // target_esp = 0x8000).
            const OUTER_TARGET: u32 = 0x3200;
            ctx2.memory.write::<u32>(BUF + 16, 0x8fbc); // ESP (wrapper pops 4 -> 0x8fc0)
            ctx2.memory.write::<u32>(BUF + 20, OUTER_TARGET); // EIP
            ctx2.memory.write::<u32>(BUF + 24, 0xffff_ffff); // REGISTRATION
            // Callback code: `push 9; push BUF; call LONGJMP; ud2`
            let mut cb = vec![0x6a, 9, 0x68];
            cb.extend(BUF.to_le_bytes());
            cb.push(0xe8);
            cb.extend(rel(CODE + 7 + 5, LONGJMP));
            cb.extend([0x0f, 0x0b]);
            for (i, b) in cb.into_iter().enumerate() {
                ctx2.memory.write::<u8>(CODE + i as u32, b);
            }
            ctx2.cpu.regs.esp = 0x8000;
            // Simulate a stale INNER `jump_frame` left by `cxx_eh` + `resume_in_self` inside the
            // callback before `longjmp` runs.
            ctx2.jump_frame = 0x7800;
            ctx2.callback_unwind_depth = 1;
            let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ctx2.call_guest(Cont(Context::enter_func, CODE), &[]);
            }))
            .expect_err("H20: out-of-callback longjmp with stale inner jump_frame must unwind");
            // `CallbackJump` is crate-private to `runtime` (not a `&str`/`String` panic).
            assert!(
                err.downcast_ref::<&str>().is_none() && err.downcast_ref::<String>().is_none(),
                "expected CallbackJump unwind, not a string panic"
            );
            assert_eq!(ctx2.cpu.regs.eax, 9);
            assert_eq!(ctx2.jump_frame, 0);

            // Also verify `in_attention` mode records `ctx.redirect == OUTER_TARGET` cleanly.
            ctx2.cpu.regs.esp = 0x8000;
            ctx2.jump_frame = 0x7800;
            ctx2.callback_unwind_depth = 0;
            ctx2.in_attention = true;
            ctx2.redirect = 0;
            ctx2.call_guest(Cont(Context::enter_func, CODE), &[]);
            assert_eq!(ctx2.redirect, OUTER_TARGET);
            assert_eq!(ctx2.cpu.regs.eax, 9);
            assert_eq!(ctx2.jump_frame, 0x8fc0);
        },
    );
}
