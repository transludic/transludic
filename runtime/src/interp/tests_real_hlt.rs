//! HLT in interpreted real-mode code (issue 1718): with IF set it waits for the host's next
//! interrupt (RealHost::halt) and goes on after it; with IF clear, or a host that can't wait,
//! it is an error.

use super::*;
use crate::{CPU, Memory};

/// A host that records its halts.
struct Halting(Vec<u16>, bool);
impl RealHost for Halting {
    fn int(&mut self, _: &mut Context, _: u8) -> bool {
        false
    }
    fn halt(&mut self, _: &mut Context, ip: u16) -> bool {
        self.0.push(ip);
        self.1
    }
}

fn run_code(code: &[u8], host: &mut Halting) -> Result<u64, String> {
    let mut memory = Memory::leak_new(1 << 21);
    memory[0x10000..][..code.len()].copy_from_slice(code);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    ctx.cpu.regs.ss = 0x5000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.push16(0xf000);
    ctx.push16(0xff60);
    run_real(&mut ctx, 0x1000, 0, (0xf000, 0xff60), host, 1000)
}

#[test]
fn sti_hlt_waits_for_the_host_and_goes_on() {
    // sti; hlt; hlt; retf
    let mut host = Halting(vec![], true);
    run_code(&[0xfb, 0xf4, 0xf4, 0xcb], &mut host).unwrap();
    assert_eq!(host.0, vec![2, 3], "each hlt waited once, IP past it");
}

#[test]
fn cli_hlt_is_an_error() {
    // cli; hlt; retf
    let mut host = Halting(vec![], true);
    let r = run_code(&[0xfa, 0xf4, 0xcb], &mut host);
    assert!(r.is_err_and(|e| e.contains("hlt")));
    assert!(host.0.is_empty(), "nothing to wait for with IF clear");
}

#[test]
fn hlt_without_a_host_wait_is_an_error() {
    let mut host = Halting(vec![], false);
    let r = run_code(&[0xfb, 0xf4, 0xcb], &mut host);
    assert!(r.is_err_and(|e| e.contains("hlt")));
}
