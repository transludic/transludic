//! G8: `to_plain()` is called only at a real hand-over to compiled code, never before an
//! idle real-mode `POLL_EVERY` poll or before a declined `BLOCK_HOOK` call.

use super::real::{POLL_EVERY, RealHost, run_real};
use super::tests::{context, run_code, serial};
use super::{BLOCK_HOOK, BlockExit, set_block_hook};
use crate::{CPU, CodeMap, Context, Memory, segofs};
use std::sync::atomic::Ordering;

struct IdlePollHost {
    polls: u32,
}

impl RealHost for IdlePollHost {
    fn int(&mut self, _ctx: &mut Context, _n: u8) -> bool {
        false
    }
    fn poll(&mut self, _ctx: &mut Context, _ip: u16) {
        self.polls += 1;
    }
}

#[test]
fn real_mode_poll_between_ffree_and_fincstp_preserves_three_values() {
    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;
    let mut ctx = Context::new(CPU::default(), 0, 0, mem, CodeMap::EMPTY, CodeMap::EMPTY);
    let cs: u16 = 0x1000;
    let ds: u16 = 0x2000;
    ctx.cpu.regs.ds = ds;
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.set_sp(0x1000);

    // Three doubles at DS:0000, DS:0008, DS:0010.
    let data = segofs(ds, 0);
    ctx.memory.write::<f64>(data, 10.0);
    ctx.memory.write::<f64>(data + 8, 20.0);
    ctx.memory.write::<f64>(data + 16, 30.0);

    // 16-bit real-mode code at CS:0000:
    //   1. `mov cx, POLL_EVERY - 5`  (loop runs `POLL_EVERY - 5` iterations; wait: each `loop`
    //      is 1 instruction, so 1 mov + (POLL_EVERY - 5) loop + 3 fld + 1 ffree = POLL_EVERY!
    //      That means `n == POLL_EVERY` triggers `host.poll` RIGHT before `fincstp`!)
    //   Actually, check `n`:
    //     n=1: mov cx, imm16   (b9 lo hi)
    //     n=2..=N+1: loop self (e2 fe) -> N instructions (N = POLL_EVERY - 5)
    //     Wait: `loop` runs once per iteration, decrementing CX until CX == 0.
    //     So with CX = POLL_EVERY - 5, `loop` executes POLL_EVERY - 5 times:
    //     After `loop` finishes, n = 1 + (POLL_EVERY - 5) = POLL_EVERY - 4.
    //     Then:
    //       n = POLL_EVERY - 3: fld qword [0x0000]  (dd 06 00 00)
    //       n = POLL_EVERY - 2: fld qword [0x0008]  (dd 06 08 00)
    //       n = POLL_EVERY - 1: fld qword [0x0010]  (dd 06 10 00)
    //       n = POLL_EVERY    : ffree st(0)         (dd c0)  <-- poll runs BEFORE this if n == POLL_EVERY!
    //     We want `poll` to run AFTER `ffree st(0)` and BEFORE `fincstp`, i.e. when decoding
    //     `fincstp` (`n == POLL_EVERY`).
    //     So set CX = POLL_EVERY - 6:
    //       n = 1: mov cx, POLL_EVERY - 6
    //       n = 2..=POLL_EVERY-5: loop self (POLL_EVERY - 6 times)
    //       n = POLL_EVERY - 4: fld [0x0000]
    //       n = POLL_EVERY - 3: fld [0x0008]
    //       n = POLL_EVERY - 2: fld [0x0010]
    //       n = POLL_EVERY - 1: ffree st(0)
    //       n = POLL_EVERY    : host.poll() runs RIGHT HERE, then `fincstp` (d9 f7)!
    //       n = POLL_EVERY + 1: fstp qword [0x0020] (dd 1e 20 00) -> 20.0
    //       n = POLL_EVERY + 2: fstp qword [0x0028] (dd 1e 28 00) -> 10.0
    let count = (POLL_EVERY - 6) as u16;
    let mut code = Vec::new();
    code.extend_from_slice(&[0xb9, count as u8, (count >> 8) as u8]); // mov cx, count
    code.extend_from_slice(&[0xe2, 0xfe]); // loop $ (self)
    code.extend_from_slice(&[0xdd, 0x06, 0x00, 0x00]); // fld qword ptr [0x0000]
    code.extend_from_slice(&[0xdd, 0x06, 0x08, 0x00]); // fld qword ptr [0x0008]
    code.extend_from_slice(&[0xdd, 0x06, 0x10, 0x00]); // fld qword ptr [0x0010]
    code.extend_from_slice(&[0xdd, 0xc0]); // ffree st(0)
    code.extend_from_slice(&[0xd9, 0xf7]); // fincstp
    code.extend_from_slice(&[0xdd, 0x1e, 0x20, 0x00]); // fstp qword ptr [0x0020]
    code.extend_from_slice(&[0xdd, 0x1e, 0x28, 0x00]); // fstp qword ptr [0x0028]
    let stop_ip = code.len() as u16;

    let base = segofs(cs, 0);
    ctx.memory.bytes[base as usize..][..code.len()].copy_from_slice(&code);

    let mut host = IdlePollHost { polls: 0 };
    let ran = run_real(&mut ctx, cs, 0, (cs, stop_ip), &mut host, POLL_EVERY + 100)
        .expect("real_mode run");
    assert_eq!(ran, POLL_EVERY + 2);
    assert_eq!(host.polls, 1, "expected poll to fire right before fincstp");
    assert_eq!(ctx.memory.read::<f64>(data + 0x20), 20.0);
    assert_eq!(ctx.memory.read::<f64>(data + 0x28), 10.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}

#[test]
fn declined_block_hook_preserves_x87_ring_between_ffree_and_fincstp() {
    use std::cell::Cell;
    thread_local! {
        static CALLS: Cell<u32> = const { Cell::new(0) };
    }
    fn declining_hook(_ctx: &mut Context, _pc: u32) -> Option<BlockExit> {
        CALLS.with(|c| c.set(c.get() + 1));
        None
    }

    let _serial = serial();
    let code = [
        0xdd, 0x06, // fld qword ptr [esi]      (10.0)
        0xdd, 0x46, 0x08, // fld qword ptr [esi+8]    (20.0)
        0xdd, 0x46, 0x10, // fld qword ptr [esi+16]   (30.0)
        0xdd, 0xc0, // ffree st(0)
        0xeb, 0x00, // jmp $+2 (makes fincstp a block head where BLOCK_HOOK runs)
        0xd9, 0xf7, // fincstp
        0xdd, 0x1f, // fstp qword ptr [edi]     (must store 20.0)
        0xdd, 0x5f, 0x08, // fstp qword ptr [edi+8]   (must store 10.0)
        0xc3, // ret
    ];
    let mut ctx = context(&code);
    let data = 0x20000u32;
    ctx.memory.write::<f64>(data, 10.0);
    ctx.memory.write::<f64>(data + 8, 20.0);
    ctx.memory.write::<f64>(data + 16, 30.0);
    ctx.cpu.regs.esi = data;
    ctx.cpu.regs.edi = data + 32;

    CALLS.with(|c| c.set(0));
    set_block_hook(declining_hook);
    run_code(&mut ctx);
    BLOCK_HOOK.store(std::ptr::null_mut(), Ordering::Relaxed);

    assert!(
        CALLS.with(|c| c.get()) >= 2,
        "expected BLOCK_HOOK to be asked at entry and at fincstp head"
    );
    assert_eq!(ctx.memory.read::<f64>(data + 32), 20.0);
    assert_eq!(ctx.memory.read::<f64>(data + 40), 10.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}
