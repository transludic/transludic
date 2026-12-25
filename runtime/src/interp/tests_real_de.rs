//! F16: real-mode `#DE` (`div`, `idiv`, `aam 0`) asks `RealHost::int(ctx, 0)` first, as `int n`
//! does; if the host declines and IVT[0] is still the BIOS stub (`f000:fe00`) or null
//! (`0000:0000`), `run_real` returns an error naming the faulting `cs:ip` instead of looping
//! until the instruction budget runs out.

use super::real::{RealHost, run_real};
use crate::{CPU, Context, Memory};

struct BiosStubHost {
    int_calls: Vec<u8>,
    handle_int0: bool,
}

impl RealHost for BiosStubHost {
    fn int(&mut self, _ctx: &mut Context, n: u8) -> bool {
        self.int_calls.push(n);
        n == 0 && self.handle_int0
    }
    fn host_code(
        &mut self,
        ctx: &mut Context,
        cs: u16,
        ip: u16,
    ) -> Option<Result<(u16, u16), String>> {
        // Simulate DOS's BIOS vector 0 stub at f000:fe00 returning via iret.
        if (cs, ip) == (0xf000, 0xfe00) {
            let ret_ip = ctx.pop16();
            let ret_cs = ctx.pop16();
            let _flags = ctx.pop16();
            return Some(Ok((ret_cs, ret_ip)));
        }
        None
    }
}

fn fresh_ctx() -> Context {
    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;
    Context::new(
        CPU::default(),
        0,
        0,
        mem,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    )
}

#[test]
fn real_mode_de_stops_immediately_when_ivt0_is_bios_stub_or_null() {
    let cases: &[(&str, &[u8], u32, u32)] = &[
        ("div by zero", &[0x90, 0xf6, 0xf3], 0x0042, 0),
        ("idiv overflow", &[0x90, 0xf6, 0xfb], 0xff80, 0xff),
        ("aam 0", &[0x90, 0xd4, 0x00], 0x0055, 0),
    ];
    for &(label, code, ax, bx) in cases {
        for ivt0 in [(0xf000u16, 0xfe00u16), (0x0000, 0x0000)] {
            let mut ctx = fresh_ctx();
            ctx.memory.write::<u16>(0, ivt0.1);
            ctx.memory.write::<u16>(2, ivt0.0);
            ctx.memory[0x10000..0x10000 + code.len() as u32].copy_from_slice(code);
            ctx.cpu.regs.ss = 0x3000;
            ctx.cpu.regs.esp = 0x0100;
            ctx.cpu.regs.eax = ax;
            ctx.cpu.regs.ebx = bx;
            let mut host = BiosStubHost {
                int_calls: Vec::new(),
                handle_int0: false,
            };
            let err = run_real(&mut ctx, 0x1000, 0, (0x1000, 0x0010), &mut host, 10_000)
                .expect_err("unhandled real-mode #DE must return Err");
            assert_eq!(
                host.int_calls,
                [0],
                "{label} ({ivt0:04x?}): host.int(0) must be asked first"
            );
            assert!(
                err.contains("1000:0001") && err.contains("divide error"),
                "{label} ({ivt0:04x?}): unexpected error: {err}"
            );
        }
    }
}

#[test]
fn real_mode_de_uses_host_int0_when_host_handles_it() {
    let mut ctx = fresh_ctx();
    ctx.memory.write::<u16>(0, 0xfe00);
    ctx.memory.write::<u16>(2, 0xf000);
    // 1000:0000: f6 f3 (div bl); 90 (nop) -> stop at 1000:0003
    ctx.memory[0x10000..0x10003].copy_from_slice(&[0xf6, 0xf3, 0x90]);
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.cpu.regs.eax = 0x0042;
    ctx.cpu.regs.ebx = 0;
    let mut host = BiosStubHost {
        int_calls: Vec::new(),
        handle_int0: true,
    };
    let steps = run_real(&mut ctx, 0x1000, 0, (0x1000, 0x0003), &mut host, 100).unwrap();
    assert_eq!(steps, 2);
    assert_eq!(host.int_calls, [0]);
}
