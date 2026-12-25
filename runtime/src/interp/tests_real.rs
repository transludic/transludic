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
