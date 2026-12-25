//! The interpreter on small programs (assembled with GNU as, Intel syntax, at 0x10000): results
//! computed by hand or by the same Rust arithmetic the translation uses, and the boundary with
//! translated code (calls into translated functions and builtins, tail jumps onto translated
//! blocks with flags dead or live).

use super::*;
use crate::{CPU, Cont, ContFn, Memory};
use std::sync::Mutex;

const INT1: &[u8] = &[
    0xb9, 0x0a, 0x00, 0x00, 0x00, 0x31, 0xc0, 0x01, 0xc8, 0x49, 0x75, 0xfb, 0x89, 0xc6, 0xb8, 0x07,
    0x00, 0x00, 0x00, 0xbb, 0x06, 0x00, 0x00, 0x00, 0xf7, 0xe3, 0x89, 0xc7, 0xb8, 0x9c, 0xff, 0xff,
    0xff, 0x99, 0xbb, 0x07, 0x00, 0x00, 0x00, 0xf7, 0xfb, 0x89, 0xd5, 0xc1, 0xe0, 0x04, 0xc1, 0xf8,
    0x02, 0xc1, 0xc0, 0x08, 0xc1, 0xc8, 0x08, 0x83, 0xfe, 0x37, 0x0f, 0x94, 0xc3, 0xb9, 0x03, 0x00,
    0x00, 0x00, 0x83, 0xf9, 0x05, 0xba, 0x63, 0x00, 0x00, 0x00, 0x0f, 0x4c, 0xca, 0x0f, 0xba, 0xe1,
    0x00, 0x0f, 0x92, 0xc7, 0x0f, 0xbc, 0xd5, 0x0f, 0xb6, 0xef, 0x0f, 0xbe, 0xc0, 0xc3,
];
const STR1: &[u8] = &[
    0xfc, 0xbf, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x41, 0xb9, 0x10, 0x00, 0x00, 0x00, 0xf3, 0xaa, 0xbe,
    0x00, 0x00, 0x03, 0x00, 0xbf, 0x00, 0x01, 0x03, 0x00, 0xb9, 0x04, 0x00, 0x00, 0x00, 0xf3, 0xa5,
    0xc6, 0x05, 0x05, 0x01, 0x03, 0x00, 0x42, 0xbf, 0x00, 0x01, 0x03, 0x00, 0xb0, 0x42, 0xb9, 0x10,
    0x00, 0x00, 0x00, 0xf2, 0xae, 0x89, 0xcb, 0xbe, 0x00, 0x00, 0x03, 0x00, 0xad, 0x31, 0xd2, 0x66,
    0xba, 0x34, 0x12, 0x86, 0xf2, 0x8d, 0x6c, 0x56, 0x08, 0xc3,
];
const FPU1: &[u8] = &[
    0xdd, 0x05, 0x10, 0x00, 0x03, 0x00, 0xd9, 0xfa, 0xd8, 0x0d, 0x18, 0x00, 0x03, 0x00, 0xdd, 0x1d,
    0x00, 0x00, 0x03, 0x00, 0xdb, 0x05, 0x1c, 0x00, 0x03, 0x00, 0xd8, 0x0d, 0x20, 0x00, 0x03, 0x00,
    0xdb, 0x1d, 0x24, 0x00, 0x03, 0x00, 0xd9, 0xe8, 0xdd, 0x05, 0x10, 0x00, 0x03, 0x00, 0xd9, 0xc9,
    0xd8, 0xd1, 0xdf, 0xe0, 0x9e, 0x0f, 0x92, 0xc3, 0xde, 0xd9, 0xd9, 0xeb, 0xd9, 0xfb, 0xdd, 0x1d,
    0x28, 0x00, 0x03, 0x00, 0xdd, 0x1d, 0x30, 0x00, 0x03, 0x00, 0xd9, 0xe8, 0xd9, 0xe8, 0xd9, 0xf3,
    0xdd, 0x1d, 0x38, 0x00, 0x03, 0x00, 0xd9, 0x05, 0x18, 0x00, 0x03, 0x00, 0xd9, 0xe0, 0xd9, 0xe1,
    0xdf, 0x1d, 0x40, 0x00, 0x03, 0x00, 0xc3,
];
const MMX1: &[u8] = &[
    0x0f, 0x6f, 0x05, 0x00, 0x00, 0x03, 0x00, 0x0f, 0x6f, 0x0d, 0x08, 0x00, 0x03, 0x00, 0x0f, 0xfd,
    0xc1, 0x0f, 0x6f, 0xd0, 0x0f, 0xd5, 0xd1, 0x0f, 0x71, 0xd2, 0x01, 0x0f, 0x7f, 0x15, 0x10, 0x00,
    0x03, 0x00, 0x0f, 0xef, 0xdb, 0x0f, 0x6e, 0x25, 0x18, 0x00, 0x03, 0x00, 0x0f, 0x60, 0xe3, 0x0f,
    0x67, 0xe4, 0x0f, 0x7e, 0xe0, 0x0f, 0x7f, 0x25, 0x20, 0x00, 0x03, 0x00, 0x0f, 0x77, 0xc3,
];
const SSE1: &[u8] = &[
    0x0f, 0x28, 0x05, 0x00, 0x00, 0x03, 0x00, 0x0f, 0x28, 0x0d, 0x10, 0x00, 0x03, 0x00, 0x0f, 0x58,
    0xc1, 0x0f, 0x59, 0xc0, 0x0f, 0xc6, 0xc0, 0x1b, 0x0f, 0x11, 0x05, 0x20, 0x00, 0x03, 0x00, 0xf3,
    0x0f, 0x10, 0x15, 0x30, 0x00, 0x03, 0x00, 0xf3, 0x0f, 0x51, 0xd2, 0xf3, 0x0f, 0x11, 0x15, 0x34,
    0x00, 0x03, 0x00, 0xf3, 0x0f, 0x2c, 0xc2, 0xf2, 0x0f, 0x10, 0x1d, 0x38, 0x00, 0x03, 0x00, 0xf2,
    0x0f, 0x2d, 0xdb, 0x66, 0x0f, 0x2e, 0x1d, 0x38, 0x00, 0x03, 0x00, 0x0f, 0x94, 0xc1, 0x66, 0x0f,
    0xef, 0xe4, 0x66, 0x0f, 0x76, 0xed, 0x66, 0x0f, 0x72, 0xd5, 0x1f, 0x66, 0x0f, 0xfe, 0xe5, 0x66,
    0x0f, 0xfe, 0xe5, 0xf3, 0x0f, 0x7f, 0x25, 0x40, 0x00, 0x03, 0x00, 0x66, 0x0f, 0x7e, 0xe2, 0x0f,
    0x57, 0xf6, 0xf3, 0x0f, 0x2a, 0xf2, 0xf3, 0x0f, 0x11, 0x35, 0x50, 0x00, 0x03, 0x00, 0xc3,
];
const BND1: &[u8] = &[
    0x6a, 0x05, 0xff, 0x15, 0x00, 0x00, 0x03, 0x00, 0xff, 0x15, 0x04, 0x00, 0x03, 0x00, 0xb9, 0x01,
    0x00, 0x00, 0x00, 0x83, 0xf9, 0x01, 0xe9, 0xe5, 0x01, 0x01, 0x00,
];
const BND2: &[u8] = &[
    0xb9, 0x01, 0x00, 0x00, 0x00, 0x83, 0xf9, 0x02, 0xe9, 0xf3, 0x00, 0x01, 0x00,
];
const TAIL1: &[u8] = &[
    0x75, 0x06, 0xba, 0x01, 0x00, 0x00, 0x00, 0xc3, 0xba, 0x03, 0x00, 0x00, 0x00, 0xc3,
];
const TAIL2: &[u8] = &[0xba, 0x09, 0x00, 0x00, 0x00, 0xc3];
const INS2: &[u8] = &[
    0xd9, 0xe8, 0xd9, 0xeb, 0xdd, 0x35, 0x00, 0x01, 0x03, 0x00, 0xd9, 0xee, 0xdd, 0x25, 0x00, 0x01,
    0x03, 0x00, 0xdd, 0x1d, 0x00, 0x00, 0x03, 0x00, 0xdd, 0x1d, 0x08, 0x00, 0x03, 0x00, 0xf3, 0x0f,
    0x10, 0x05, 0x10, 0x00, 0x03, 0x00, 0xf3, 0x0f, 0x53, 0xc8, 0xf3, 0x0f, 0x11, 0x0d, 0x14, 0x00,
    0x03, 0x00, 0xf3, 0x0f, 0x52, 0x15, 0x10, 0x00, 0x03, 0x00, 0xf3, 0x0f, 0x11, 0x15, 0x18, 0x00,
    0x03, 0x00, 0x0f, 0x01, 0xe0, 0x66, 0x60, 0x66, 0x61, 0xc3,
];
const BND3: &[u8] = &[
    0xbb, 0x01, 0x00, 0x00, 0x00, 0xff, 0x25, 0x04, 0x00, 0x03, 0x00,
];

/// fld1; fldz; stc; fcmovb st, st(1); clc; fldz; fcmovb st, st(1); fstp qword [DATA];
/// fstp qword [DATA+8]; fstp st; ret
const FCMOV1: &[u8] = &[
    0xd9, 0xe8, 0xd9, 0xee, 0xf9, 0xda, 0xc1, 0xf8, 0xd9, 0xee, 0xda, 0xc1, 0xdd, 0x1d, 0x00, 0x00,
    0x03, 0x00, 0xdd, 0x1d, 0x08, 0x00, 0x03, 0x00, 0xdd, 0xd8, 0xc3,
];

const CODE: u32 = 0x10000;
const DATA: u32 = 0x30000;
const STACK: u32 = 0x80000;
/// The return address the tests' code returns to.
const DONE: u32 = 0xdead_0000;

/// A translated function at 0x20000: `ret 4` after adding its argument to eax.
fn add_arg(ctx: &mut Context, _: u32) -> u32 {
    let ret = ctx.pop32();
    let arg = ctx.pop32();
    ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(arg);
    ret
}

/// The translation of TAIL2 at 0x20100.
fn tail2(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.edx = 9;
    ctx.pop32()
}

/// A translation of TAIL1 at 0x20200 entered with zeroed flags (what a mid-function entry into
/// dispatcher-form code does): the interpreter must not hand over to it.
fn tail1(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.edx = 2;
    ctx.pop32()
}

fn builtin(ctx: &mut Context) -> Cont {
    ctx.pop32();
    ctx.cpu.regs.ebx = 77;
    Cont(Context::return_from_x86, 0)
}

/// A translated function at 0x20500 during which an interrupt is requested (a timer firing).
fn request_interrupt(ctx: &mut Context, _: u32) -> u32 {
    crate::interrupt::request();
    ctx.pop32()
}

/// A translation of COPY1 (`rep movsb; ret`) at 0x20400, entered as a mid-function entry is:
/// DF forced to the ABI's 0 (tc gen_prologue), so it copies forward whatever DF was.
fn copy_forward(ctx: &mut Context, _: u32) -> u32 {
    let r = &mut ctx.cpu.regs;
    let (mut esi, mut edi, n) = (r.esi, r.edi, r.ecx);
    for _ in 0..n {
        let b = ctx.memory.read::<u8>(esi);
        ctx.memory.write::<u8>(edi, b);
        esi += 1;
        edi += 1;
    }
    let r = &mut ctx.cpu.regs;
    (r.esi, r.edi, r.ecx) = (esi, edi, 0);
    ctx.pop32()
}

const COPY1: &[u8] = &[0xf3, 0xa4, 0xc3];

pub(super) static FUNCS: &[(u32, FuncFn)] = &[
    (0x20000, add_arg),
    (0x20100, tail2),
    (0x20200, tail1),
    (0x20400, copy_forward),
    (0x20500, request_interrupt),
];

/// Interrupt requests are global (interrupt::MAX_DEPTH): the tests that run the interpreter take
/// turns, so one test's request doesn't refuse another's entry. So does any other test of this
/// crate that reads the bound (tcir.rs: `call_leaf`).
static SERIAL: Mutex<()> = Mutex::new(());

pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}
pub(super) static BLOCKS: &[(u32, ContFn)] = &[(0xfafb_fc00, builtin)];

pub(super) fn context(code: &[u8]) -> Context {
    let mut memory = Memory::leak_new(1 << 20);
    memory[CODE..][..code.len()].copy_from_slice(code);
    memory[0x20100..][..TAIL2.len()].copy_from_slice(TAIL2);
    memory[0x20200..][..TAIL1.len()].copy_from_slice(TAIL1);
    memory[0x20400..][..COPY1.len()].copy_from_slice(COPY1);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    ctx.cpu.regs.esp = STACK;
    add_code_range(CODE, DATA, true);
    ctx
}

/// Run from CODE until the code returns to DONE.
pub(super) fn run_code(ctx: &mut Context) {
    ctx.push32(DONE);
    assert_eq!(run(ctx, CODE), DONE);
    assert_eq!(ctx.cpu.regs.esp, STACK);
}

#[test]
fn integer() {
    let _serial = serial();
    let mut ctx = context(INT1);
    run_code(&mut ctx);
    let r = &ctx.cpu.regs;
    assert_eq!(
        (r.eax as i32, r.ebx, r.ecx, r.edx, r.esi, r.edi, r.ebp),
        (-56, 0x101, 99, 1, 55, 42, 1)
    );
}

/// LOOP counts in the address size's register (Intel SDM vol. 2A, LOOP/LOOPcc: CX with a 16-bit
/// address size): `addr16 loop` in 32-bit code decrements CX and leaves ECX's high word alone,
/// so `mov ecx, 0x50003` runs the body 3 times, not 0x50003 (RollerCoaster Tycoon 2's
/// `mov cx, 7; addr16 loop` with a stack address's high word left in ECX ran ~0xd0000 times and
/// overwrote a return address on the stack: deusex-web issue 1915). Plain `loop` uses ECX.
#[test]
fn addr16_loop_counts_in_cx() {
    // mov ecx, 0x50003; xor eax, eax; l: inc eax; addr16 loop l; ret
    const L16: &[u8] = &[
        0xb9, 0x03, 0x00, 0x05, 0x00, 0x31, 0xc0, 0x40, 0x67, 0xe2, 0xfc, 0xc3,
    ];
    // mov ecx, 0x10002; xor eax, eax; l: inc eax; loop l; ret
    const L32: &[u8] = &[
        0xb9, 0x02, 0x00, 0x01, 0x00, 0x31, 0xc0, 0x40, 0xe2, 0xfd, 0xc3,
    ];
    // mov ecx, 0x70001; xor eax, eax; l: inc eax; cmp eax, 9; addr16 loopne l; ret
    // (CX 1 -> 0 ends it after one pass, before ZF could)
    const LNE16: &[u8] = &[
        0xb9, 0x01, 0x00, 0x07, 0x00, 0x31, 0xc0, 0x40, 0x83, 0xf8, 0x09, 0x67, 0xe0, 0xf9, 0xc3,
    ];
    let _serial = serial();
    for (code, eax, ecx) in [(L16, 3, 0x5_0000), (L32, 0x1_0002, 0), (LNE16, 1, 0x7_0000)] {
        let mut ctx = context(code);
        run_code(&mut ctx);
        let r = &ctx.cpu.regs;
        assert_eq!((r.eax, r.ecx), (eax, ecx), "{code:02x?}");
    }
}

#[test]
fn strings() {
    let _serial = serial();
    let mut ctx = context(STR1);
    run_code(&mut ctx);
    let r = &ctx.cpu.regs;
    assert_eq!(&ctx.memory[0x30100..0x30105], b"AAAAA");
    assert_eq!(ctx.memory[0x30105], 0x42);
    assert_eq!(
        (r.edi, r.ebx, r.eax, r.edx),
        (0x30106, 10, 0x4141_4141, 0x3412)
    );
    assert_eq!(r.ebp, 0x30004 + 0x3412 * 2 + 8);
}

#[test]
fn x87() {
    let _serial = serial();
    let mut ctx = context(FPU1);
    ctx.memory.write::<f64>(DATA + 0x10, 2.0);
    ctx.memory.write::<f32>(DATA + 0x18, 3.0);
    ctx.memory.write::<u32>(DATA + 0x1c, 7);
    ctx.memory.write::<f32>(DATA + 0x20, 1.5);
    run_code(&mut ctx);
    let m = &ctx.memory;
    assert_eq!(m.read::<f64>(DATA), 2f64.sqrt() * 3.0);
    assert_eq!(m.read::<u32>(DATA + 0x24), 10);
    assert_eq!(ctx.cpu.regs.ebx & 0xff, 1);
    let pi = std::f64::consts::PI;
    assert_eq!(m.read::<f64>(DATA + 0x28), pi.cos());
    assert_eq!(m.read::<f64>(DATA + 0x30), pi.sin());
    assert_eq!(m.read::<f64>(DATA + 0x38), 1f64.atan2(1.0));
    assert_eq!(m.read::<u16>(DATA + 0x40), 3);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}

#[test]
fn fcmov() {
    // With CF set the first fcmovb copies 1.0 over 0.0; with CF clear the second leaves 0.0.
    let _serial = serial();
    let mut ctx = context(FCMOV1);
    run_code(&mut ctx);
    assert_eq!(ctx.memory.read::<f64>(DATA), 0.0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}

#[test]
fn mmx() {
    let _serial = serial();
    let mut ctx = context(MMX1);
    let words = |w: [u16; 4]| {
        w.iter()
            .enumerate()
            .fold(0u64, |a, (i, &x)| a | (x as u64) << (16 * i))
    };
    ctx.memory.write::<u64>(DATA, words([1, 2, 3, 4]));
    ctx.memory.write::<u64>(DATA + 8, words([10, 20, 30, 40]));
    ctx.memory.write::<u32>(DATA + 0x18, 0x0403_0201);
    run_code(&mut ctx);
    assert_eq!(
        ctx.memory.read::<u64>(DATA + 0x10),
        words([55, 220, 495, 880])
    );
    assert_eq!(ctx.cpu.regs.eax, 0x0403_0201);
    assert_eq!(ctx.memory.read::<u64>(DATA + 0x20), 0x0403_0201_0403_0201);
}

/// `op xmm0, xmm1; ret` from these xmm0 and xmm1: xmm0 after.
#[cfg(feature = "x64")]
fn xmm_op(op: &[u8], x0: u128, x1: u128) -> u128 {
    let mut code = op.to_vec();
    code.extend_from_slice(&[0xc1, 0xc3]);
    let mut ctx = context(&code);
    ctx.cpu64.xmm[0] = x0;
    ctx.cpu64.xmm[1] = x1;
    run_code(&mut ctx);
    ctx.cpu64.xmm[0]
}

/// A NaN result of SSE add/sub/mul/div is x86's (Intel SDM vol. 1 table 4-7), whatever the
/// host and the build: the first operand quieted if it is a NaN, else the second, else the
/// default NaN. Rust's `a * b` leaves the choice open, and a release build commuted the
/// interpreter's mulss (0x7fffffff for 0x7f800001 * 0x7fffffff; issue 2278).
#[cfg(feature = "x64")]
#[test]
fn sse_nan_results_are_x86s() {
    let _serial = serial();
    let d = |v: [u32; 4]| v.iter().rev().fold(0u128, |a, &x| a << 32 | x as u128);
    let q = |v: [u64; 2]| v[0] as u128 | (v[1] as u128) << 64;
    const INF: u32 = 0x7f80_0000;
    const DINF: u64 = 0x7ff0_0000_0000_0000;
    // Per op: the opcode bytes before the modrm and the last lane's second operand, which makes
    // the operation invalid with inf (inf * 0, inf + -inf, inf - inf, inf / inf).
    let ops: [(&[u8], u32, u64); 4] = [
        (&[0x0f, 0x59], 0, 0),
        (&[0x0f, 0x58], 0xff80_0000, 0xfff0_0000_0000_0000),
        (&[0x0f, 0x5c], INF, DINF),
        (&[0x0f, 0x5e], INF, DINF),
    ];
    // Lanes: signalling NaN with a quiet one; quiet with signalling; a number with a NaN;
    // invalid.
    let a = [0x7f80_0001, 0x7fc0_0002, 0x3f80_0000, INF];
    let want = [0x7fc0_0001, 0x7fc0_0002, 0x7fd0_0000, 0xffc0_0000];
    let da = [0x7ff0_0000_0000_0001, 0x3ff0_0000_0000_0000];
    let dwant = [0x7ff8_0000_0000_0001, 0xfff8_0000_0000_0005];
    for (op, b3, db1) in ops {
        let b = [0xffc1_2345, 0xffa0_0003, 0x7fd0_0000, b3];
        let ps = xmm_op(op, d(a), d(b));
        assert_eq!(ps, d(want), "{op:02x?} ps");
        for l in 0..4 {
            let mut ss = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];
            ss[0] = a[l];
            let mut sb = ss;
            sb[0] = b[l];
            let got = xmm_op(&[&[0xf3][..], op].concat(), d(ss), d(sb));
            ss[0] = want[l];
            assert_eq!(got, d(ss), "{op:02x?} ss lane {l}");
        }
        let db = [0xfff8_0000_0000_1234, 0xfff0_0000_0000_0005];
        let pd = xmm_op(&[&[0x66][..], op].concat(), q(da), q(db));
        assert_eq!(pd, q(dwant), "{op:02x?} pd");
        let sd = xmm_op(&[&[0xf2][..], op].concat(), q([DINF, 7]), q([db1, 9]));
        assert_eq!(sd, q([0xfff8_0000_0000_0000, 7]), "{op:02x?} sd invalid");
        let sd = xmm_op(&[&[0xf2][..], op].concat(), q([da[0], 7]), q([db[0], 9]));
        assert_eq!(sd, q([dwant[0], 7]), "{op:02x?} sd");
    }
}

#[cfg(feature = "x64")]
#[test]
fn sse() {
    let _serial = serial();
    let mut ctx = context(SSE1);
    let ps = |v: [f32; 4]| {
        v.iter()
            .enumerate()
            .fold(0u128, |a, (i, &x)| a | (x.to_bits() as u128) << (32 * i))
    };
    ctx.memory.write::<u128>(DATA, ps([1.0, 2.0, 3.0, 4.0]));
    ctx.memory
        .write::<u128>(DATA + 0x10, ps([10.0, 20.0, 30.0, 40.0]));
    ctx.memory.write::<f32>(DATA + 0x30, 2.0);
    ctx.memory.write::<f64>(DATA + 0x38, 2.5);
    run_code(&mut ctx);
    let m = &ctx.memory;
    assert_eq!(
        m.read::<u128>(DATA + 0x20),
        ps([1936.0, 1089.0, 484.0, 121.0])
    );
    assert_eq!(m.read::<f32>(DATA + 0x34), 2f32.sqrt());
    let r = &ctx.cpu.regs;
    assert_eq!((r.eax, r.ebx, r.ecx & 0xff, r.edx), (1, 2, 1, 2));
    assert_eq!(
        m.read::<u128>(DATA + 0x40),
        0x2_0000_0002_0000_0002_0000_0002
    );
    assert_eq!(m.read::<f32>(DATA + 0x50), 2.0);
}

/// The instructions insn added to tc: x87 state images, rcpss/rsqrtss (bit-exact, the
/// runtime's), smsw, pushaw/popaw.
#[cfg(feature = "x64")]
#[test]
fn state_images_and_approximations() {
    let _serial = serial();
    let mut ctx = context(INS2);
    ctx.memory.write::<f32>(DATA + 0x10, 3.0);
    run_code(&mut ctx);
    let m = &ctx.memory;
    assert_eq!(m.read::<f64>(DATA), std::f64::consts::PI);
    assert_eq!(m.read::<f64>(DATA + 8), 1.0);
    assert_eq!(m.read::<u32>(DATA + 0x14), crate::rcpss(3f32.to_bits()));
    assert_eq!(m.read::<u32>(DATA + 0x18), crate::rsqrtss(3f32.to_bits()));
    assert_eq!(ctx.cpu.regs.eax, 0x8001_0033);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}

/// Calls into a translated function and a builtin, then a jump onto a translated block whose
/// first instruction reads the flags: interpreted (with the flags set before), not handed over.
#[test]
fn calls_and_live_flags() {
    let _serial = serial();
    let mut ctx = context(BND1);
    ctx.memory.write::<u32>(DATA, 0x20000);
    ctx.memory.write::<u32>(DATA + 4, 0xfafb_fc00);
    ctx.cpu.regs.eax = 10;
    run_code(&mut ctx);
    let r = &ctx.cpu.regs;
    assert_eq!((r.eax, r.ebx, r.edx), (15, 77, 1));
}

/// A tail jump to a builtin (a COM method through its vtable): dispatched, not decoded.
#[test]
fn jump_to_builtin() {
    let _serial = serial();
    let mut ctx = context(BND3);
    ctx.memory.write::<u32>(DATA + 4, 0xfafb_fc00);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.ebx, 77);
}

/// A jump onto a translated block whose flags are dead: the translation takes over.
#[test]
fn hand_over() {
    let _serial = serial();
    let mut ctx = context(BND2);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.edx, 9);
}

/// Depth bound: refused at the bound, the interpreter returns its entry to the trampoline.
#[test]
fn depth_bound() {
    let _serial = serial();
    let mut ctx = context(BND2);
    ctx.depth = u32::MAX;
    assert_eq!(run(&mut ctx, CODE), CODE);
}

/// Which instructions of a translated program the interpreter lacks (not a check: a report).
/// THESEUS_INTERP_SCAN=<module dir>[,<module dir>...] (tc output crates, out/<game>/<module>):
/// decodes every translated block (the `(address, f_...)` entries of the generated code) from
/// the module's image (data/*.raw), and runs one instruction of each form (mnemonic, operand
/// kinds and sizes) on a scratch context, listing the forms that fail as not implemented.
/// `cargo test -p runtime --features interp,x64 -- --ignored --nocapture scan_translated`.
#[test]
#[ignore]
fn scan_translated() {
    use iced_x86::{Decoder, DecoderOptions, FlowControl, OpKind};
    use std::collections::{BTreeMap, HashMap};
    let Ok(dirs) = envvar::var("THESEUS_INTERP_SCAN") else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0xc000_0000),
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    let mut blocks = Vec::new();
    for dir in dirs.split(',') {
        for e in std::fs::read_dir(format!("{dir}/data")).unwrap() {
            let p = e.unwrap().path();
            let Some(addr) = p
                .file_stem()
                .and_then(|s| u32::from_str_radix(s.to_str()?, 16).ok())
            else {
                continue;
            };
            let bytes = std::fs::read(&p).unwrap();
            ctx.memory[addr..][..bytes.len()].copy_from_slice(&bytes);
        }
        let mut stack = vec![std::path::PathBuf::from(format!("{dir}/src"))];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let s = std::fs::read_to_string(&p).unwrap();
                    for l in s.lines() {
                        let l = l.trim();
                        if let Some(rest) = l.strip_prefix("(0x") {
                            if let Some((a, f)) = rest.split_once(", f_") {
                                if f.ends_with("),") {
                                    blocks.push(u32::from_str_radix(a, 16).unwrap());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    blocks.sort();
    blocks.dedup();
    // One instruction of each form.
    let mut forms: HashMap<String, (Instruction, usize)> = HashMap::new();
    let mut total = 0usize;
    for &b in &blocks {
        let mut pc = b;
        for _ in 0..256 {
            let bytes = ctx.memory.read::<[u8; 15]>(pc);
            let i = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
            if i.is_invalid() {
                break;
            }
            total += 1;
            let ops: Vec<String> = (0..i.op_count())
                .map(|n| match i.op_kind(n) {
                    OpKind::Register => format!("{:?}", i.op_register(n)),
                    OpKind::Memory => format!("m{:?}", i.memory_size()),
                    k => format!("{k:?}"),
                })
                .collect();
            let key = format!(
                "{:?}{} {}",
                i.mnemonic(),
                if i.has_rep_prefix() || i.has_repe_prefix() || i.has_repne_prefix() {
                    " (rep)"
                } else {
                    ""
                },
                ops.join(",")
            );
            forms.entry(key).or_insert((i, 0)).1 += 1;
            if i.flow_control() != FlowControl::Next || blocks.binary_search(&i.next_ip32()).is_ok()
            {
                break;
            }
            pc = i.next_ip32();
        }
    }
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut missing: BTreeMap<String, usize> = BTreeMap::new();
    for (key, (i, n)) in &forms {
        let regs = ctx.cpu.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.ecx = 0;
            isa::step(&mut ctx, i);
        }));
        ctx.cpu = regs;
        if let Err(e) = r {
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            if msg.contains("not implemented") && !msg.contains("division") {
                missing.insert(format!("{key}: {msg}"), *n);
            }
        }
    }
    std::panic::set_hook(hook);
    let lacking: usize = missing.values().sum();
    eprintln!(
        "scan: {} blocks, {total} instructions, {} forms; {} forms ({lacking} instructions) not implemented:",
        blocks.len(),
        forms.len(),
        missing.len()
    );
    let mut v: Vec<_> = missing.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    for (k, n) in v {
        eprintln!("  {n:8} {k}");
    }
}

/// An interrupt yield at a backward jump returns the jump's target to the trampoline, which
/// dispatches it: not onto translated code that reads flags set before it (entered with zeroed
/// flags, it would lose ZF here), only where the translation may take over.
#[test]
fn interrupt_yield_keeps_live_flags() {
    // At 0x20300: call 0x20500 (an interrupt is requested); mov ecx, 1; cmp ecx, 1 (ZF set);
    // jmp 0x20200 (TAIL1: jnz first).
    const CODE2: &[u8] = &[
        0xe8, 0xfb, 0x01, 0x00, 0x00, 0xb9, 0x01, 0x00, 0x00, 0x00, 0x83, 0xf9, 0x01, 0xe9, 0xee,
        0xfe, 0xff, 0xff,
    ];
    let _serial = serial();
    let mut ctx = context(&[]);
    ctx.memory[0x20300..][..CODE2.len()].copy_from_slice(CODE2);
    ctx.push32(DONE);
    let mut r = run(&mut ctx, 0x20300);
    // The trampoline: serve the interrupt, then dispatch where the interpreter left off.
    crate::interrupt::serve(&mut ctx);
    if r != DONE {
        r = ctx.dispatch(r);
    }
    assert_eq!(r, DONE);
    assert_eq!(ctx.cpu.regs.edx, 1, "jnz after cmp 1, 1 is not taken");
}

/// Code run with DF set (std) doesn't hand over to translated code, which assumes the ABI's
/// DF = 0: a `rep movsb` there would copy forward.
#[test]
fn no_hand_over_with_df_set() {
    // At 0x20600: std; mov esi, DATA+3; mov edi, DATA+0x13; mov ecx, 4; jmp 0x20400 (COPY1).
    const CODE3: &[u8] = &[
        0xfd, 0xbe, 0x03, 0x00, 0x03, 0x00, 0xbf, 0x13, 0x00, 0x03, 0x00, 0xb9, 0x04, 0x00, 0x00,
        0x00, 0xe9, 0xeb, 0xfd, 0xff, 0xff,
    ];
    let _serial = serial();
    let mut ctx = context(&[]);
    ctx.memory[0x20600..][..CODE3.len()].copy_from_slice(CODE3);
    ctx.memory[DATA..][..4].copy_from_slice(&[1, 2, 3, 4]);
    ctx.push32(DONE);
    assert_eq!(run(&mut ctx, 0x20600), DONE);
    assert_eq!(ctx.cpu.regs.esi, DATA - 1, "copied backward");
    assert_eq!(&ctx.memory[DATA + 0x10..][..4], &[1, 2, 3, 4]);
}

/// tzcnt: trailing zeros; the operand's width (CF set) for a 0 source; a 16-bit destination
/// keeps the register's upper half.
#[test]
fn tzcnt() {
    let _serial = serial();
    let code: &[u8] = &[
        0xb9, 0x00, 0x01, 0x00, 0x00, // mov ecx, 0x100
        0xf3, 0x0f, 0xbc, 0xc1, // tzcnt eax, ecx
        0x31, 0xd2, // xor edx, edx
        0xf3, 0x0f, 0xbc, 0xda, // tzcnt ebx, edx
        0xbf, 0xff, 0xff, 0xff, 0xff, // mov edi, -1
        0x66, 0xbe, 0x00, 0x00, // mov si, 0
        0x66, 0xf3, 0x0f, 0xbc, 0xfe, // tzcnt di, si
        0xc3, // ret
    ];
    let mut ctx = context(code);
    run_code(&mut ctx);
    let r = &ctx.cpu.regs;
    assert_eq!((r.eax, r.ebx, r.edi), (8, 32, 0xffff_0010));
    assert!(ctx.cpu.flags.contains(crate::flags::Flags::CF));
    assert!(!ctx.cpu.flags.contains(crate::flags::Flags::ZF));
}

/// Spin hook calls seen by `spin_turns` (the hook is process-wide: set once, counted here).
static SPINS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A call-free interpreted loop hands the turn over as translated code does: the spin hook
/// (winapi: gil::yield_now) runs every SPIN_EVERY backward jumps, and at every pause. Without
/// it a loop waiting for another thread kept the turn for good (deusex-web issue 367: Halo
/// under pe-interp).
#[test]
fn spin_turns() {
    use std::sync::atomic::Ordering::Relaxed;
    let _serial = serial();
    crate::interrupt::set_spin_hook(|| {
        SPINS.fetch_add(1, Relaxed);
    });
    // mov ecx, 3*SPIN_EVERY; l: dec ecx; jnz l; ret
    let n = 3 * SPIN_EVERY;
    let mut code = vec![0xb9];
    code.extend_from_slice(&n.to_le_bytes());
    code.extend_from_slice(&[0x49, 0x75, 0xfd, 0xc3]);
    let before = SPINS.load(Relaxed);
    let mut ctx = context(&code);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.ecx, 0);
    let spins = SPINS.load(Relaxed) - before;
    assert!(
        (2..=4).contains(&spins),
        "{spins} spin waits in {n} iterations"
    );
    // mov ecx, 5; l: pause; dec ecx; jnz l; ret
    let before = SPINS.load(Relaxed);
    let mut ctx = context(&[0xb9, 5, 0, 0, 0, 0xf3, 0x90, 0x49, 0x75, 0xfb, 0xc3]);
    run_code(&mut ctx);
    assert!(SPINS.load(Relaxed) - before >= 5);
}

/// Whether the tests' cold code (cold.rs) is callable: true but in cold_code_until_ready, so
/// that the other tests, which run the same code map, see tail2 translated.
static COLD_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn cold_ready() -> bool {
    COLD_READY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Prune to profile (cold.rs): a cold function is interpreted from its x86 bytes, and counted,
/// until its translation is callable in the thread; then dispatch enters the translation, also
/// where an interpreter entry was cached for it.
#[test]
fn cold_code_until_ready() {
    let _serial = serial();
    crate::cold::set_cold(vec![0x20100], cold_ready);
    let mut ctx = context(&[]);
    // The guest bytes there say edx = 5, the translation (tail2) edx = 9.
    ctx.memory[0x20100..][..6].copy_from_slice(&[0xba, 0x05, 0x00, 0x00, 0x00, 0xc3]);
    let hits = |a| {
        crate::cold::hits()
            .iter()
            .find(|h| h.0 == a)
            .map_or(0, |h| h.1)
    };
    let before = hits(0x20100);
    let mut call = |ctx: &mut Context| {
        ctx.cpu.regs.edx = 0;
        ctx.push32(DONE);
        assert_eq!(ctx.dispatch(0x20100), DONE);
        ctx.cpu.regs.edx
    };
    COLD_READY.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(call(&mut ctx), 5, "interpreted while not ready");
    assert_eq!(call(&mut ctx), 5, "again (the cached entry)");
    assert_eq!(hits(0x20100), before + 2);
    COLD_READY.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(call(&mut ctx), 9, "translated once ready");
    assert_eq!(call(&mut ctx), 9, "and from then on");
    assert_eq!(hits(0x20100), before + 2);
}

/// A memory operand through ds uses ds's base: AIL/32's A32SBDG.DLL retrace wait does
/// `mov ebx,63h; push ds; mov eax,40h; mov ds,ax; mov eax,[ebx]; pop ds` to read the CRTC port
/// from the BIOS data area (RBIL MEM 0040h:0063h). Without the base it read linear 63h (the
/// interrupt table) and polled port 19F6h forever (issue 1507).
#[cfg(feature = "seg-bases")]
#[test]
fn ds_base_applies() {
    const DS40: &[u8] = &[
        0xbb, 0x63, 0x00, 0x00, 0x00, // mov ebx,63h
        0x1e, // push ds
        0xb8, 0x40, 0x00, 0x00, 0x00, // mov eax,40h
        0x8e, 0xd8, // mov ds,ax
        0x8b, 0x03, // mov eax,[ebx]
        0x1f, // pop ds
        0xc3, // ret
    ];
    let _serial = serial();
    let mut ctx = context(DS40);
    crate::dos::set_seg_base(0x40, 0x400);
    ctx.memory[0x63..0x67].copy_from_slice(&[0xf0, 0x19, 0x00, 0xf0]);
    ctx.memory[0x463..0x467].copy_from_slice(&[0xd4, 0x03, 0x00, 0x00]);
    run_code(&mut ctx);
    crate::dos::set_seg_base(0x40, 0);
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.ds), (0x3d4, 0));
}

/// iretd returns through a protected-mode interrupt frame (eip, cs, eflags) like translated
/// iretd: an interpreted A32SBDG.DLL IRQ handler ends with it (issue 1507).
#[test]
fn iretd_pops_interrupt_frame() {
    const IRET1: &[u8] = &[
        0x9c, // pushfd
        0x6a, 0x00, // push 0 (cs)
        0xe8, 0x06, 0x00, 0x00, 0x00, // call handler
        0xb8, 0x2a, 0x00, 0x00, 0x00, // mov eax,42
        0xc3, // ret
        0xbb, 0x07, 0x00, 0x00, 0x00, // handler: mov ebx,7
        0xcf, // iretd
    ];
    let _serial = serial();
    let mut ctx = context(IRET1);
    run_code(&mut ctx);
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.ebx), (42, 7));
}

/// les/lfs load a far pointer (offset, then selector): A32SBDG.DLL's `les esi,[ebp+0Ch]`
/// (issue 1507).
#[test]
fn far_pointer_loads() {
    const LES1: &[u8] = &[
        0xc4, 0x35, 0x00, 0x00, 0x03, 0x00, // les esi,[30000h]
        0x0f, 0xb4, 0x3d, 0x08, 0x00, 0x03, 0x00, // lfs edi,[30008h]
        0xc3, // ret
    ];
    let _serial = serial();
    let mut ctx = context(LES1);
    ctx.memory[0x30000..0x30006].copy_from_slice(&[0x78, 0x56, 0x34, 0x12, 0x40, 0x00]);
    ctx.memory[0x30008..0x3000e].copy_from_slice(&[0x21, 0x43, 0x65, 0x87, 0x2f, 0x00]);
    run_code(&mut ctx);
    let r = &ctx.cpu.regs;
    assert_eq!(
        (r.esi, r.es, r.edi, r.fs),
        (0x1234_5678, 0x40, 0x8765_4321, 0x2f)
    );
}

#[test]
fn af_arithmetic_lahf_sahf_and_ucomi() {
    use crate::Flags;
    let _serial = serial();
    let run = |code: &[u8], init: &dyn Fn(&mut Context)| -> Context {
        let mut ctx = context(code);
        init(&mut ctx);
        run_code(&mut ctx);
        ctx
    };

    // add al, bl (00 d8; ret)
    let ctx = run(&[0x00, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x0f;
        c.cpu.regs.ebx = 0x01;
    });
    assert!(ctx.cpu.flags.contains(Flags::AF), "add 0x0f+0x01 sets AF");

    let ctx = run(&[0x00, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x08;
        c.cpu.regs.ebx = 0x07;
        c.cpu.flags.insert(Flags::AF);
    });
    assert!(
        !ctx.cpu.flags.contains(Flags::AF),
        "add 0x08+0x07 clears AF"
    );

    // adc al, bl (10 d8; ret)
    for (a, b, cf, want) in [
        (0x0f, 0x00, true, true),
        (0x0f, 0x0f, true, true),
        (0x07, 0x08, true, true),
        (0x07, 0x07, true, false),
    ] {
        let ctx = run(&[0x10, 0xd8, 0xc3], &|c| {
            c.cpu.regs.eax = a;
            c.cpu.regs.ebx = b;
            c.cpu.flags.set(Flags::CF, cf);
            c.cpu.flags.set(Flags::AF, !want);
        });
        assert_eq!(
            ctx.cpu.flags.contains(Flags::AF),
            want,
            "adc {a:#x},{b:#x},{cf}"
        );
    }

    // sub al, bl (28 d8; ret) and sbb al, bl (18 d8; ret)
    let ctx = run(&[0x28, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x10;
        c.cpu.regs.ebx = 0x01;
    });
    assert!(ctx.cpu.flags.contains(Flags::AF), "sub 0x10-0x01 sets AF");

    for (a, b, cf, want) in [
        (0x10, 0x00, true, true),
        (0x10, 0x10, true, true),
        (0x11, 0x00, true, false),
        (0x00, 0xff, true, true),
    ] {
        let ctx = run(&[0x18, 0xd8, 0xc3], &|c| {
            c.cpu.regs.eax = a;
            c.cpu.regs.ebx = b;
            c.cpu.flags.set(Flags::CF, cf);
            c.cpu.flags.set(Flags::AF, !want);
        });
        assert_eq!(
            ctx.cpu.flags.contains(Flags::AF),
            want,
            "sbb {a:#x},{b:#x},{cf}"
        );
    }

    // inc al (fe c0; ret), dec al (fe c8; ret), cmp al, bl (38 d8; ret), neg al (f6 d8; ret)
    let ctx = run(&[0xfe, 0xc0, 0xc3], &|c| c.cpu.regs.eax = 0x0f);
    assert!(ctx.cpu.flags.contains(Flags::AF), "inc 0x0f sets AF");
    let ctx = run(&[0xfe, 0xc8, 0xc3], &|c| c.cpu.regs.eax = 0x10);
    assert!(ctx.cpu.flags.contains(Flags::AF), "dec 0x10 sets AF");
    let ctx = run(&[0x38, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x10;
        c.cpu.regs.ebx = 0x01;
    });
    assert!(ctx.cpu.flags.contains(Flags::AF), "cmp 0x10,0x01 sets AF");
    for (a, want) in [(0x00, false), (0x10, false), (0x01, true), (0x80, false)] {
        let ctx = run(&[0xf6, 0xd8, 0xc3], &|c| {
            c.cpu.regs.eax = a;
            c.cpu.flags.set(Flags::AF, !want);
        });
        assert_eq!(ctx.cpu.flags.contains(Flags::AF), want, "neg {a:#x}");
    }

    // sahf (9e) sets AF from AH bit 4; lahf (9f) reads SF:ZF:0:AF:0:PF:1:CF into AH.
    let ctx = run(&[0x9e, 0xb4, 0x00, 0x9f, 0xc3], &|c| {
        c.cpu.regs.set_ah(0xd5); // SF|ZF|AF|PF|CF
    });
    assert!(ctx.cpu.flags.contains(Flags::AF));
    assert_eq!(
        ctx.cpu.regs.get_ah(),
        0xd7,
        "lahf sets bit 1 and preserves AF"
    );

    let ctx = run(&[0x9e, 0xb4, 0xff, 0x9f, 0xc3], &|c| {
        c.cpu.regs.set_ah(0x00);
        c.cpu.flags.insert(Flags::AF);
    });
    assert!(!ctx.cpu.flags.contains(Flags::AF));
    assert_eq!(ctx.cpu.regs.get_ah(), 0x02, "lahf clears AF and sets bit 1");

    // fcomi st(0), st(1) (d9 e8 d9 ee db f1 d8 d9 d8 d9 c3: fld1; fldz; fcomi st(0), st(1); ...)
    // Actually: fld1 (d9 e8); fldz (d9 ee); fcomip st(0), st(1) (df f1); fstp st(0) (dd d8); ret
    let ctx = run(
        &[0xd9, 0xe8, 0xd9, 0xee, 0xdf, 0xf1, 0xdd, 0xd8, 0xc3],
        &|c| {
            c.cpu.flags.insert(Flags::AF | Flags::OF | Flags::SF);
        },
    );
    assert!(!ctx.cpu.flags.contains(Flags::AF), "fcomip clears AF");
    assert!(!ctx.cpu.flags.contains(Flags::OF), "fcomip clears OF");
    assert!(!ctx.cpu.flags.contains(Flags::SF), "fcomip clears SF");
    assert!(ctx.cpu.flags.contains(Flags::CF), "0.0 < 1.0 sets CF");

    // ucomiss xmm0, xmm1 (0f 2e c1) and ucomisd xmm0, xmm1 (66 0f 2e c1) clear AF.
    #[cfg(feature = "x64")]
    for code in [
        &[0x0f, 0x2e, 0xc1, 0xc3][..],
        &[0x66, 0x0f, 0x2e, 0xc1, 0xc3],
    ] {
        let ctx = run(code, &|c| {
            c.cpu.flags.insert(Flags::AF | Flags::OF | Flags::SF);
        });
        assert!(!ctx.cpu.flags.contains(Flags::AF), "ucomi clears AF");
        assert!(!ctx.cpu.flags.contains(Flags::OF), "ucomi clears OF");
        assert!(!ctx.cpu.flags.contains(Flags::SF), "ucomi clears SF");
        assert!(ctx.cpu.flags.contains(Flags::ZF), "0 == 0 sets ZF");
    }
}

#[test]
fn bcd_sequences_after_arithmetic() {
    use crate::Flags;
    let _serial = serial();
    let run = |code: &[u8], eax: u32, ebx: u32, flags: Flags| -> Context {
        let mut ctx = context(code);
        ctx.cpu.regs.eax = eax;
        ctx.cpu.regs.ebx = ebx;
        ctx.cpu.flags = flags;
        run_code(&mut ctx);
        ctx
    };

    // add al, bl; aaa (00 d8 37 c3): 8 + 8 = 0x10 (AF=1) -> AX=0x0106, CF=1, AF=1.
    let ctx = run(&[0x00, 0xd8, 0x37, 0xc3], 0x0008, 0x0008, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0x0106);
    assert!(ctx.cpu.flags.contains(Flags::CF | Flags::AF));

    // sub al, bl; aas (28 d8 3f c3): 0x10 - 7 = 0x09 (AF=1) -> AX=0xFF03, CF=1, AF=1.
    let ctx = run(&[0x28, 0xd8, 0x3f, 0xc3], 0x0010, 0x0007, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0xff03);
    assert!(ctx.cpu.flags.contains(Flags::CF | Flags::AF));

    // add al, bl; daa (00 d8 27 c3): 0x18 + 0x18 = 0x30 (AF=1) -> AL=0x36, CF=0, AF=1.
    let ctx = run(&[0x00, 0xd8, 0x27, 0xc3], 0x18, 0x18, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0x36);
    assert!(!ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::AF));

    // Stale AF=1 must be cleared by an add without half-carry before daa:
    // 0x01 + 0x02 = 0x03 (AF=0) -> daa leaves AL=0x03.
    let ctx = run(&[0x00, 0xd8, 0x27, 0xc3], 0x01, 0x02, Flags::AF);
    assert_eq!(ctx.cpu.regs.eax, 0x03);
    assert!(!ctx.cpu.flags.contains(Flags::AF));

    // sub al, bl; das (28 d8 2f c3): 0x30 - 0x05 = 0x2b (AF=1) -> AL=0x25, CF=0, AF=1.
    let ctx = run(&[0x28, 0xd8, 0x2f, 0xc3], 0x30, 0x05, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0x25);
    assert!(!ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::AF));

    // Classic 3-instruction nibble-to-ASCII-hex idiom: cmp al, 10; sbb al, 0x69; das
    // (3c 0a 1c 69 2f c3).
    const HEX: &[u8] = b"0123456789ABCDEF";
    for n in 0u32..16 {
        let ctx = run(&[0x3c, 0x0a, 0x1c, 0x69, 0x2f, 0xc3], n, 0, Flags::empty());
        assert_eq!(ctx.cpu.regs.get_al(), HEX[n as usize], "nibble {n}");
    }
}

#[test]
fn pushf_popf_bit1_and_masking() {
    use crate::Flags;
    let _serial = serial();

    // Fresh flags = 0: pushfd; pop eax; pushf; pop bx; ret
    let mut ctx = context(&[0x9c, 0x58, 0x66, 0x9c, 0x66, 0x5b, 0xc3]);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax & Flags::FIXED_1, Flags::FIXED_1);
    assert_eq!(ctx.cpu.regs.eax & Flags::PUSH_CLEAR, 0);
    assert_eq!(
        ctx.cpu.regs.ebx as u16 & Flags::FIXED_1 as u16,
        Flags::FIXED_1 as u16
    );
    assert_eq!(ctx.cpu.regs.ebx as u16 & (Flags::PUSH_CLEAR as u16), 0);

    // VM (1<<17) and RF (1<<16) and reserved bits are cleared in pushed image:
    // pushfd; pop eax; ret
    let mut ctx = context(&[0x9c, 0x58, 0xc3]);
    ctx.cpu.flags = Flags::from_bits_retain(0xFFFF_FFFF);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax & Flags::PUSH_CLEAR, 0);
    assert_eq!(ctx.cpu.regs.eax & Flags::FIXED_1, Flags::FIXED_1);

    // push 0; popfd; pushfd; pop eax; push -1; popfd; pushfd; pop ebx; ret
    let mut ctx = context(&[
        0x6a, 0x00, 0x9d, 0x9c, 0x58, // push 0; popfd; pushfd; pop eax
        0x6a, 0xff, 0x9d, 0x9c, 0x5b, // push -1; popfd; pushfd; pop ebx
        0xc3,
    ]);
    ctx.cpu.flags = Flags::from_bits_retain(3 << 12); // IOPL = 3
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax & Flags::FIXED_1, Flags::FIXED_1);
    assert_eq!(ctx.cpu.regs.eax & Flags::PUSH_CLEAR, 0);
    assert_eq!(
        ctx.cpu.regs.eax & Flags::IOPL_MASK,
        3 << 12,
        "IOPL preserved on popfd 0"
    );
    assert_eq!(ctx.cpu.regs.ebx & Flags::PUSH_CLEAR, 0);
    assert_eq!(
        ctx.cpu.regs.ebx & (Flags::POPFD_USER | Flags::FIXED_1),
        Flags::POPFD_USER | Flags::FIXED_1
    );
    assert_eq!(
        ctx.cpu.regs.ebx & Flags::IOPL_MASK,
        3 << 12,
        "IOPL preserved on popfd -1"
    );
}
