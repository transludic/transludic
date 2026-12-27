//! The real-mode interpreter (real.rs) on a hand-assembled program (GNU as, `.code16`, Intel
//! syntax): segment loads, a near and a far call, an `int` through the IVT to a handler that
//! irets, an `int` the host services, port I/O through runtime::dos's hooks, `rep stosb`, 16-bit
//! address wrap in `lea` and a memory operand, `loop` with CX, pusha/popa, pushf/popf and retf.
//! Expected values worked out by hand from the Intel SDM's definitions.

use super::*;
use crate::{CPU, Memory};
use std::sync::Mutex;

/// At 1000:0000:
/// mov ax,3000h; mov ds,ax; mov es,ax; mov word [10h],1111h; mov ax,0300h; int 66h;
/// mov [14h],ax; mov ax,4C00h; int 21h; mov [16h],ax; mov dx,22Ch; mov al,0D1h; out dx,al;
/// mov dx,22Eh; in al,dx; mov [18h],al; mov di,20h; mov cx,4; mov al,41h; cld; rep stosb;
/// mov bx,0FFF0h; mov si,20h; lea ax,[bx+si+10h]; mov [24h],ax; mov ax,[bx+si+10h];
/// mov [26h],ax; mov cx,3; xor ax,ax; l: add ax,5; loop l; mov [28h],ax; call near_sub;
/// push 1000h; push after; push cs; push far_sub; retf; after: pusha; popa; pushf; popf;
/// mov word [2Ch],2222h; retf; near_sub: mov word [2Ah],7777h; ret; far_sub: retf
const PROG: &[u8] = &[
    0xb8, 0x00, 0x30, 0x8e, 0xd8, 0x8e, 0xc0, 0xc7, 0x06, 0x10, 0x00, 0x11, 0x11, 0xb8, 0x00, 0x03,
    0xcd, 0x66, 0xa3, 0x14, 0x00, 0xb8, 0x00, 0x4c, 0xcd, 0x21, 0xa3, 0x16, 0x00, 0xba, 0x2c, 0x02,
    0xb0, 0xd1, 0xee, 0xba, 0x2e, 0x02, 0xec, 0xa2, 0x18, 0x00, 0xbf, 0x20, 0x00, 0xb9, 0x04, 0x00,
    0xb0, 0x41, 0xfc, 0xf3, 0xaa, 0xbb, 0xf0, 0xff, 0xbe, 0x20, 0x00, 0x8d, 0x40, 0x10, 0xa3, 0x24,
    0x00, 0x8b, 0x40, 0x10, 0xa3, 0x26, 0x00, 0xb9, 0x03, 0x00, 0x31, 0xc0, 0x83, 0xc0, 0x05, 0xe2,
    0xfb, 0xa3, 0x28, 0x00, 0xe8, 0x16, 0x00, 0x68, 0x00, 0x10, 0x68, 0x62, 0x00, 0x0e, 0x68, 0x74,
    0x00, 0xcb, 0x60, 0x61, 0x9c, 0x9d, 0xc7, 0x06, 0x2c, 0x00, 0x22, 0x22, 0xcb, 0xc7, 0x06, 0x2a,
    0x00, 0x77, 0x77, 0xc3, 0xcb,
];
/// The int 66h handler at 2000:0000: push bp; mov bp,sp; mov [12h],bx; inc ax; pop bp; iret.
const HANDLER: &[u8] = &[0x55, 0x89, 0xe5, 0x89, 0x1e, 0x12, 0x00, 0x40, 0x5d, 0xcf];

static PORTS: Mutex<Vec<(u16, u32)>> = Mutex::new(Vec::new());

pub(super) fn hook_int(_: &mut Context, _: u8, _: u32) {}
pub(super) fn hook_in(_: &mut Context, port: u16, size: usize) -> u32 {
    assert_eq!(size, 8, "hook sizes are in bits");
    if port == 0x22e { 0x80 } else { 0xff }
}
pub(super) fn hook_out(_: &mut Context, port: u16, size: usize, v: u32) {
    assert_eq!(size, 8, "hook sizes are in bits");
    PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((port, v));
}

struct Host(Vec<u8>);
impl RealHost for Host {
    fn int(&mut self, ctx: &mut Context, n: u8) -> bool {
        self.0.push(n);
        if n == 0x21 {
            ctx.cpu.regs.set_ax(0x99);
            return true;
        }
        false
    }
}

fn context(code: &[(u32, &[u8])]) -> Context {
    let mut memory = Memory::leak_new(1 << 21);
    for &(at, bytes) in code {
        memory[at..][..bytes.len()].copy_from_slice(bytes);
    }
    Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    )
}

#[test]
fn real_mode_program() {
    // In a process of its own: the hooks stay, and the tests of a Windows program need none.
    let name = concat!(module_path!(), "::real_mode_program");
    if !super::tests_epoch::in_child("THESEUS_REAL_TEST_CHILD", name) {
        return;
    }
    crate::dos::set_hooks(crate::dos::Hooks {
        int: hook_int,
        port_in: hook_in,
        port_out: hook_out,
        descriptor: |_| None,
    });
    let mut ctx = context(&[(0x10000, PROG), (0x20000, HANDLER)]);
    // IVT[66h] -> 2000:0000.
    ctx.memory.write::<u16>(0x66 * 4, 0);
    ctx.memory.write::<u16>(0x66 * 4 + 2, 0x2000);
    ctx.cpu.regs.ss = 0x5000;
    ctx.cpu.regs.esp = 0xabcd_0100;
    ctx.cpu.regs.ebx = 0x5555;
    // The caller's far return address: the stop.
    ctx.push16(0xf000);
    ctx.push16(0xff60);
    let mut host = Host(vec![]);
    let n = run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), &mut host, 10_000).unwrap();
    assert!(n > 30, "{n}");
    let d = |a: u32| ctx.memory.read::<u16>(0x30000 + a);
    assert_eq!(d(0x10), 0x1111);
    assert_eq!(d(0x12), 0x5555, "int 66h handler ran with the caller's bx");
    assert_eq!(d(0x14), 0x0301, "handler's inc ax came back through iret");
    assert_eq!(d(0x16), 0x99, "host serviced int 21h");
    assert_eq!(
        ctx.memory.read::<u8>(0x30018),
        0x80,
        "in al,dx through the dos hook"
    );
    assert_eq!(
        ctx.memory.read::<u32>(0x30020),
        0x4141_4141,
        "rep stosb at es:di"
    );
    assert_eq!(d(0x24), 0x0020, "lea wraps at 64K");
    assert_eq!(d(0x26), 0x4141, "[bx+si+10h] wraps to ds:0020h");
    assert_eq!(d(0x28), 15, "loop ran 3 times with cx");
    assert_eq!(d(0x2a), 0x7777, "near call");
    assert_eq!(d(0x2c), 0x2222, "far return came back");
    assert_eq!(host.0, vec![0x66, 0x21]);
    assert!(
        PORTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&(0x22c, 0xd1))
    );
    // The stack is balanced (the stop's retf popped its frame), ESP's high half untouched.
    assert_eq!(ctx.cpu.regs.esp, 0xabcd_0100);
    assert_eq!(ctx.cpu.regs.cs, 0xf000);
    assert!(!ctx.cpu.real_mode, "real_mode restored");
}

#[test]
fn real_mode_budget_stops_a_hang() {
    // jmp $ at 1000:0000.
    let mut ctx = context(&[(0x10000, &[0xeb, 0xfe])]);
    let mut host = Host(vec![]);
    let r = run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), &mut host, 100);
    assert!(r.is_err_and(|e| e.contains("1000:0000")));
}

#[test]
fn run_real_miss_steps_rewritten_head_and_hands_back() {
    // 1000:0000: mov ax, 0x1234 (B8 34 12)
    // 1000:0003: add ax, 0x0005 (05 05 00)
    // 1000:0006: mov bx, 0x9999 (BB 99 99) -- compiled head; must NOT execute here
    let code = &[0xb8, 0x34, 0x12, 0x05, 0x05, 0x00, 0xbb, 0x99, 0x99];
    let mut ctx = context(&[(0x10000, code)]);
    ctx.cpu.real_mode = true;
    ctx.cpu.regs.ebx = 0x1111;
    // Set DF=1 to confirm run_real_miss preserves DF.
    ctx.cpu.flags = crate::Flags::DF;
    let mut host = Host(vec![]);
    // Both 1000:0000 (the rewritten head we entered on) and 1000:0006 are compiled heads:
    // run_real_miss MUST step at least one instruction at 1000:0000, then continue through
    // 1000:0003 (not a head) and hand back at 1000:0006.
    let (cs, ip) = run_real_miss(
        &mut ctx,
        0x1000,
        0x0000,
        &|_, c, i| (c, i) == (0x1000, 0x0000) || (c, i) == (0x1000, 0x0006),
        &mut host,
        100,
    )
    .unwrap();
    assert_eq!((cs, ip), (0x1000, 0x0006));
    assert_eq!(ctx.cpu.regs.get_ax(), 0x1239);
    assert_eq!(ctx.cpu.regs.get_bx(), 0x1111, "must stop before 1000:0006");
    assert!(ctx.cpu.flags.contains(crate::Flags::DF), "DF preserved");
    assert!(ctx.cpu.real_mode, "real_mode preserved");
}

#[test]
fn run_real_miss_follows_far_jump_to_compiled_head() {
    // 1000:0000: jmp far 2000:0010 (EA 10 00 00 20)
    let mut ctx = context(&[(0x10000, &[0xea, 0x10, 0x00, 0x00, 0x20])]);
    ctx.cpu.real_mode = true;
    let mut host = Host(vec![]);
    let (cs, ip) = run_real_miss(
        &mut ctx,
        0x1000,
        0x0000,
        &|_, c, i| (c, i) == (0x2000, 0x0010),
        &mut host,
        100,
    )
    .unwrap();
    assert_eq!((cs, ip), (0x2000, 0x0010));
    assert_eq!(ctx.cpu.regs.cs, 0x2000);
}

#[test]
fn run_real_miss_budget_stops_a_hang() {
    let mut ctx = context(&[(0x10000, &[0xeb, 0xfe])]);
    let mut host = Host(vec![]);
    let r = run_real_miss(&mut ctx, 0x1000, 0x0000, &|_, _, _| false, &mut host, 50);
    assert!(r.is_err_and(|e| e.contains("1000:0000")));
}

#[test]
fn real_mode_int0_divide_by_zero_overflow_and_aam0() {
    // Program at 1000:0000 (data in DS=3000):
    //   0000: mov ax, 3000h; mov ds, ax         (B8 00 30 8E D8)
    //   0005: std; sti                          (FD FB)
    //   0007: mov ax, 100; xor cl, cl           (B8 64 00 30 C9)
    //   000c: div cl                            (F6 F1) -> fault at 000c; handler sets cl=5, iret -> al=20, ah=0
    //   000e: mov [0], ax                       (A3 00 00)
    //   0011: mov dx, 1; mov ax, 0; mov bx, 1   (BA 01 00 B8 00 00 BB 01 00)
    //   001a: div bx                            (F7 F3) -> overflow at 001a; handler sets dx=0, ax=42, bx=7, iret -> ax=6, dx=0
    //   001c: mov [2], ax; mov [4], dx          (A3 02 00 89 16 04 00)
    //   0023: mov ax, 0x8000; mov cl, 0xff      (B8 00 80 B1 FF) -> idiv cl overflow (-32768/-1)
    //   0028: idiv cl                           (F6 F9) -> fault at 0028; handler sets ax=21, cl=4, iret -> al=5, ah=1
    //   002a: mov [6], ax                       (A3 06 00)
    //   002d: mov al, 25; aam 0                 (B0 19 D4 00) -> fault at 002f; handler skips 2 bytes & sets ax=0xBEEF
    //   0031: mov [8], ax                       (A3 08 00)
    //   0034: retf                              (CB)
    #[rustfmt::skip]
    let prog: &[u8] = &[
        0xb8, 0x00, 0x30, 0x8e, 0xd8,
        0xfd, 0xfb,
        0xb8, 0x64, 0x00, 0x30, 0xc9,
        0xf6, 0xf1,
        0xa3, 0x00, 0x00,
        0xba, 0x01, 0x00, 0xb8, 0x00, 0x00, 0xbb, 0x01, 0x00,
        0xf7, 0xf3,
        0xa3, 0x02, 0x00, 0x89, 0x16, 0x04, 0x00,
        0xb8, 0x00, 0x80, 0xb1, 0xff,
        0xf6, 0xf9,
        0xa3, 0x06, 0x00,
        0xb0, 0x19, 0xd4, 0x00,
        0xa3, 0x08, 0x00,
        0xcb,
    ];
    // INT 0 handler at 2000:0000:
    // Inspects [bp+2] (faulting IP), records it to ds:[0x20 + count*2], records flags=[bp+6] & DF,
    // fixes the operand for each known faulting IP, and irets.
    //   push bp; mov bp, sp                     (55 89 E5)
    //   push si                                 (56)
    //   mov si, [0x10]                          (8B 36 10 00)  ; fault count * 2
    //   mov ax, [bp+2]                          (8B 46 02)     ; faulting IP
    //   mov [si+0x20], ax                       (89 44 20)
    //   mov ax, [bp+4]                          (8B 46 04)     ; faulting CS
    //   mov [si+0x30], ax                       (89 44 30)
    //   mov ax, [bp+6]                          (8B 46 06)     ; saved flags
    //   mov [si+0x40], ax                       (89 44 40)
    //   add word [0x10], 2                      (83 06 10 00 02)
    //   pop si                                  (5E)
    //   cmp word [bp+2], 0x000c; jne .c1        (83 7E 02 0C 75 07)
    //   mov ax, 100; mov cl, 5; jmp .done       (B8 64 00 B1 05 EB 24)
    // .c1:
    //   cmp word [bp+2], 0x001a; jne .c2        (83 7E 02 1A 75 0B)
    //   xor dx, dx; mov ax, 42; mov bx, 7; jmp .done (31 D2 B8 2A 00 BB 07 00 EB 13)
    // .c2:
    //   cmp word [bp+2], 0x0028; jne .c3        (83 7E 02 28 75 07)
    //   mov ax, 21; mov cl, 4; jmp .done        (B8 15 00 B1 04 EB 07)
    // .c3:
    //   add word [bp+2], 2; mov ax, 0xbeef      (83 46 02 02 B8 EF BE)
    // .done:
    //   pop bp; iret                            (5D CF)
    #[rustfmt::skip]
    let handler: &[u8] = &[
        0x55, 0x89, 0xe5,
        0x56,
        0x8b, 0x36, 0x10, 0x00,
        0x8b, 0x46, 0x02,
        0x89, 0x44, 0x20,
        0x8b, 0x46, 0x04,
        0x89, 0x44, 0x30,
        0x8b, 0x46, 0x06,
        0x89, 0x44, 0x40,
        0x83, 0x06, 0x10, 0x00, 0x02,
        0x5e,
        // offset 32:
        0x83, 0x7e, 0x02, 0x0c, 0x75, 0x07, // -> +7 lands at 45
        0xb8, 0x64, 0x00, 0xb1, 0x05, 0xeb, 0x24, // -> +0x24 lands at 81
        // offset 45 (.c1):
        0x83, 0x7e, 0x02, 0x1a, 0x75, 0x0a, // -> +10 lands at 61
        0x31, 0xd2, 0xb8, 0x2a, 0x00, 0xbb, 0x07, 0x00, 0xeb, 0x14, // -> +0x14 lands at 81
        // offset 61 (.c2):
        0x83, 0x7e, 0x02, 0x28, 0x75, 0x07, // -> +7 lands at 74
        0xb8, 0x15, 0x00, 0xb1, 0x04, 0xeb, 0x07, // -> +7 lands at 81
        // offset 74 (.c3):
        0x83, 0x46, 0x02, 0x02, 0xb8, 0xef, 0xbe,
        // offset 81 (.done):
        0x5d, 0xcf,
    ];
    let mut ctx = context(&[(0x10000, prog), (0x20000, handler)]);
    // Hook IVT[0] -> 2000:0000.
    ctx.memory.write::<u16>(0, 0x0000);
    ctx.memory.write::<u16>(2, 0x2000);
    ctx.cpu.regs.ss = 0x5000;
    ctx.cpu.regs.esp = 0x0200;
    ctx.push16(0xf000);
    ctx.push16(0xff60);
    let mut host = Host(vec![]);
    run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), &mut host, 10_000).unwrap();

    let d = |a: u32| ctx.memory.read::<u16>(0x30000 + a);
    assert_eq!(d(0x10), 8, "all 4 divide faults delivered INT 0");
    assert_eq!(d(0x20), 0x000c, "div cl faulting IP");
    assert_eq!(d(0x22), 0x001a, "div bx overflow faulting IP");
    assert_eq!(d(0x24), 0x0028, "idiv cl overflow faulting IP");
    assert_eq!(d(0x26), 0x002f, "aam 0 faulting IP");
    for k in 0..4 {
        assert_eq!(d(0x30 + k * 2), 0x1000, "saved CS on INT 0 #{k}");
        assert_ne!(d(0x40 + k * 2) & 0x0400, 0, "DF preserved on INT 0 #{k}");
        assert_ne!(d(0x40 + k * 2) & 0x0200, 0, "IF saved on INT 0 #{k}");
    }
    assert_eq!(d(0x00), 20, "re-executed div cl: 100 / 5 = 20 rem 0");
    assert_eq!(d(0x02), 6, "re-executed div bx: 42 / 7 = 6");
    assert_eq!(d(0x04), 0, "re-executed div bx remainder = 0");
    assert_eq!(d(0x06), 0x0105, "re-executed idiv cl: 21 / 4 = 5 rem 1");
    assert_eq!(d(0x08), 0xbeef, "aam 0 handler skipped and set ax");
    assert!(ctx.cpu.flags.contains(crate::Flags::DF), "DF survived iret");
}

#[test]
/// F16: a quotient overflow with IVT[0] still the BIOS stub stops, naming the faulting cs:ip, as DOS
/// ends the program ("Divide overflow"); it isn't truncated.
fn real_mode_unhooked_div_overflow_stops() {
    // 1000:0000: mov dx, 1; mov ax, 5; mov bx, 1; div bx; retf
    let prog = &[
        0xba, 0x01, 0x00, 0xb8, 0x05, 0x00, 0xbb, 0x01, 0x00, 0xf7, 0xf3, 0xcb,
    ];
    let mut ctx = context(&[(0x10000, prog)]);
    // BIOS default IVT[0] = F000:FE00 (unhooked).
    ctx.memory.write::<u16>(0, 0xfe00);
    ctx.memory.write::<u16>(2, 0xf000);
    ctx.cpu.regs.ss = 0x5000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.push16(0xf000);
    ctx.push16(0xff60);
    let mut host = Host(vec![]);
    let e = run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), &mut host, 1000).unwrap_err();
    assert!(e.contains("1000:0009"), "{e}");
    // The fault leaves the registers as they were.
    assert_eq!(ctx.cpu.regs.get_ax(), 5);
    assert_eq!(ctx.cpu.regs.get_dx(), 1);
}

/// H218: unhooked real-mode `div`, `idiv`, and `aam 0` must NOT invoke the protected-mode
/// `ctx.divide_error` hook while still in real mode (doing so would clear IF, keep real_mode/
/// segment registers mismatched, and truncate CS above 1 MB). Divide by zero and overflow stop
/// (F16), naming the faulting address, without invoking the PM hook.
#[test]
fn real_mode_unhooked_divide_skips_pm_hook_and_stops_on_zero() {
    let _serial = super::tests::serial();
    let zero_cases: &[(&str, &[u8], u32, u32)] = &[
        // 1000:0000: div cl (F6 F1) with cl = 0 (#DE zero)
        ("div zero", &[0xf6, 0xf1, 0xcb], 0x000a, 0x0000),
        // 1000:0000: idiv cl (F6 F9) with cl = 0 (#DE zero)
        ("idiv zero", &[0xf6, 0xf9, 0xcb], 0x000a, 0x0000),
        // 1000:0000: aam 0 (D4 00) (#DE zero)
        ("aam zero", &[0xd4, 0x00, 0xcb], 0x002a, 0x0000),
        // 1000:0000: idiv cl (F6 F9), 256 / 1 (#DE overflow)
        ("idiv overflow", &[0xf6, 0xf9, 0xcb], 0x0100, 0x0001),
    ];
    for &(name, code, eax, ecx) in zero_cases {
        let mut ctx = context(&[(0x10000, code)]);
        ctx.memory.write::<u16>(0, 0xfe00);
        ctx.memory.write::<u16>(2, 0xf000);
        ctx.cpu.regs.eax = eax;
        ctx.cpu.regs.ecx = ecx;
        ctx.cpu.regs.ss = 0x5000;
        ctx.cpu.regs.esp = 0x0100;
        ctx.push16(0xf000);
        ctx.push16(0xff60);
        let h = super::tests_ud::Handler::divide_error(0x10020);
        let mut host = Host(vec![]);
        crate::take_failure();
        let msg =
            run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), &mut host, 1000).expect_err("stops");
        let failure = crate::take_failure();
        assert!(
            h.seen().is_empty(),
            "{name}: protected-mode divide_error hook must not be called in real mode"
        );
        assert!(
            msg.contains("1000:0000"),
            "{name}: stop message must name faulting address: {msg}"
        );
        assert_eq!(failure, Some(("divide-error", 0x10000)), "{name}");
    }
}

#[test]
fn real_mode_pushf_popf_masking() {
    // 16-bit real mode:
    // push 0; popf; pushf; pop ax;
    // push 0xffff; popf; pushf; pop bx;
    // pushd 0xffffffff; popfd; pushfd; pop ecx;
    // retf
    const CODE: &[u8] = &[
        0x6a, 0x00, 0x9d, 0x9c, 0x58, // push 0; popf; pushf; pop ax
        0x68, 0xff, 0xff, 0x9d, 0x9c, 0x5b, // push 0xffff; popf; pushf; pop bx
        0x66, 0x6a, 0xff, 0x66, 0x9d, 0x66, 0x9c, 0x66,
        0x59, // pushd -1; popfd; pushfd; pop ecx
        0xcb, // retf
    ];
    let mut ctx = context(&[(0x10000, CODE)]);
    ctx.cpu.regs.ss = 0x5000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.push16(0xf000);
    ctx.push16(0xff60);
    let mut host = Host(vec![]);
    run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), &mut host, 1000).unwrap();
    assert_eq!(
        ctx.cpu.regs.get_ax(),
        0x0002,
        "push 0; popf; pushf -> bit 1 = 1"
    );
    assert_eq!(
        ctx.cpu.regs.get_bx(),
        0x7fd7,
        "push 0xffff; popf; pushf -> all low non-reserved bits + bit 1"
    );
    assert_eq!(
        ctx.cpu.regs.ecx, 0x0024_7fd7,
        "pushd -1; popfd; pushfd -> user+IF+IOPL+bit1, VM/RF/reserved cleared"
    );
}
