//! Blocks with many products of a variable, which LLVM's straight-line strength reduction turns
//! into sums (tcir_build.rs `module_pipeline`; deusex-web issue 2444, codexrev13). The factors
//! here wrap at 2^32, in the product and in the sum before it. The expected values are the
//! products modulo 2^32, computed in 64 bits here (Intel SDM vol. 2A IMUL: the low half).

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Hooks, Out, check_ir, fun};
use crate::tests_tcexec_opt::build::module_pipeline;

/// Products per block.
const N: u32 = 20;

fn word(c: &Out, n: u32) -> u32 {
    let at = 0x100 + 4 * n as usize;
    u32::from_le_bytes(c.mem[at..at + 4].try_into().unwrap())
}

/// (x + n) * y modulo 2^32.
fn product(x: u32, n: u32, y: u32) -> u32 {
    (u64::from(x.wrapping_add(n)) * u64::from(y)) as u32
}

fn check(
    name: &str,
    body: crate::tests_exec::Asm,
    inputs: &[(u32, u32)],
    want: fn(&Out, u32) -> u32,
) {
    check_ir(
        name,
        vec![fun(name, body, vec![])],
        2 * inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                (ctx.cpu.regs.ebx, ctx.cpu.regs.ecx) = inputs[k / 2];
                for i in 0..32 {
                    let v = 0x0101_0101 * (i + 1);
                    ctx.memory.write::<u32>(DATA + 4 * i, v);
                }
            },
            oracle: &|_, k, c, _| {
                let (x, y) = inputs[k / 2];
                (1..=N)
                    .filter_map(|n| {
                        let (got, want) = (word(c, n - 1), want(c, product(x, n, y)));
                        let what = format!("({x:#x} + {n}) * {y:#x}: {got:#x}, want {want:#x}");
                        (got != want).then_some(what)
                    })
                    .collect()
            },
        },
        false,
        |ll| {
            // Elsewhere the products are only compiled as ever.
            let passes = module_pipeline(ll).unwrap_or_default();
            assert!(passes.contains("slsr"), "{ll}");
        },
    );
}

#[test]
fn repeated_products_wrap() {
    let (_, body) = case("", |a| {
        for n in 1..=N as i32 {
            a.lea(eax, dword_ptr(ebx + n))?;
            a.imul_2(eax, ecx)?;
            a.mov(dword_ptr(edi + 4 * (n - 1)), eax)?;
        }
        a.ret()
    });
    let inputs = [
        (0, 0x8000_0001),
        (0, 0xffff_ffff),
        (0xffff_fff0, 0x8000_0001),
        (0xffff_fff0, 0xffff_ffff),
        (0x7fff_fff8, 3),
        (0x1234_5678, 0x9abc_def1),
        (0, 0),
    ];
    check("repeated_products_wrap", body, &inputs, |_, p| p);
}

/// The products as addresses, which are 32 bits wide: a sum that wraps in the guest must not
/// carry into the host's address.
#[test]
fn repeated_products_as_addresses() {
    let (_, body) = case("", |a| {
        for n in 1..=N as i32 {
            a.lea(eax, dword_ptr(ebx + n))?;
            a.imul_2(eax, ecx)?;
            a.mov(eax, dword_ptr(esi + eax))?;
            a.mov(dword_ptr(edi + 4 * (n - 1)), eax)?;
        }
        a.ret()
    });
    // Every product is a multiple of 4 from 0 to 80 once it wraps.
    let inputs = [
        (0, 4),
        (0xffff_ffec, 0xffff_fffc),
        (0x4000_0000, 4),
        (0xbfff_ffec, 0xffff_fffc),
        (0xffff_fff8 + 7, 4),
    ];
    for (x, y) in inputs {
        assert!((1..=N).all(|n| product(x, n, y) <= 80 && product(x, n, y).is_multiple_of(4)));
    }
    check("repeated_products_as_addresses", body, &inputs, |c, p| {
        let at = p as usize;
        u32::from_le_bytes(c.mem[at..at + 4].try_into().unwrap())
    });
}
