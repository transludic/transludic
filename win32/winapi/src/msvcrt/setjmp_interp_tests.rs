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
