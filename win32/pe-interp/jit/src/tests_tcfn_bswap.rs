//! tc IR's bswap r32 (0f c8+rd). Intel SDM vol. 2A, BSWAP: "reverses the byte order of a
//! 32-bit destination register"; flags affected: none. With the operand-size prefix (66 0f
//! c8+rd, a 16-bit register) "the result is undefined", and that form is not lowered.
//! The expected values are the table below, which `bswap_on_this_processor` runs through the
//! instruction on the host.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;
use iced_x86::{Code, Decoder, DecoderOptions, Register};

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{DATA, DATA_LEN, DONE, Hooks, Out, b, check_target, fun, out};
use crate::{front, ir, llvm};

/// A value and its four bytes in the reverse order.
const SWAPPED: [(u32, u32); 4] = [
    (0x1234_5678, 0x7856_3412),
    (0, 0),
    (0xffff_ffff, 0xffff_ffff),
    (0x8000_0001, 0x0100_0080),
];

/// Flags for the instruction to leave alone: a, b and the CF (bit 0), PF (2), ZF (6), SF (7)
/// and OF (11) of `cmp a, b` (Intel SDM vol. 2A CMP: those of a - b). 5 - 5 = 0: ZF, and PF
/// for a low byte without bits. 0x7fffffff - 0xffffffff = 0x80000000: a borrow (CF), the sign
/// (SF), a positive less a negative giving a negative (OF), PF as before. 2 - 1 = 1: none.
const FLAGS: [(u32, u32, u32); 3] = [(5, 5, 0x44), (0x7fff_ffff, 0xffff_ffff, 0x885), (2, 1, 0)];

/// The registers by their numbers in an encoding (the rd of 0f c8+rd).
const REGS: [Register; 8] = [
    Register::EAX,
    Register::ECX,
    Register::EDX,
    Register::EBX,
    Register::ESP,
    Register::EBP,
    Register::ESI,
    Register::EDI,
];

/// Where `Out::regs` (eax, ecx, edx, ebx, esi, edi, esp, ebp) has the register numbered n.
const OUT_OF: [usize; 8] = [0, 1, 2, 3, 6, 7, 4, 5];

/// The loads and stores of a lowered function, and its exits' kinds.
fn shape(r: &ir::Region) -> (usize, usize, Vec<u32>) {
    let ops = || r.blocks.iter().flat_map(|b| &b.ops);
    let loads = ops().filter(|op| matches!(op, ir::Op::Load { .. })).count();
    let stores = ops()
        .filter(|op| matches!(op, ir::Op::Store { .. }))
        .count();
    let exits = ops()
        .filter_map(|op| match op {
            ir::Op::Br(ir::Target::Out(x)) | ir::Op::BrIf(_, ir::Target::Out(x)) => Some(x.kind),
            _ => None,
        })
        .collect();
    (loads, stores, exits)
}

/// 0f c8+rd is bswap of the 32-bit register numbered rd, two bytes. The front end takes
/// `bswap r; ret` whole for each of the eight, for tc only (the JIT's regions keep leaving it
/// to the interpreter), and the instruction adds no load, store or exit to the bare `ret`'s.
/// 66 0f c8+rd, the 16-bit register, is not taken.
#[test]
fn tc_bswap_forms() {
    let lower = |bytes: &[u8]| {
        let blocks = tc_blocks(&[(0x1000, bytes)]);
        let f = front::tcfn::form(0x1000, &[(0x1000, &blocks[0].1[..])]).expect("formed");
        let (r, st) = front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0, "{bytes:x?}");
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        (blocks[0].1[0], shape(&r))
    };
    let (_, bare) = lower(&[0xc3]);
    for n in 0..8u8 {
        let (i, with) = lower(&[0x0f, 0xc8 + n, 0xc3]);
        assert_eq!(
            (i.code(), i.len(), i.op_count(), i.op0_register()),
            (Code::Bswap_r32, 2, 1, REGS[n as usize])
        );
        assert!(front::supported(&i), "register {n}");
        assert!(!front::jit_supported(&i), "register {n}");
        assert_eq!(with, bare, "register {n}");
        let word = [0x66, 0x0f, 0xc8 + n];
        let w = Decoder::with_ip(32, &word, 0x1000, DecoderOptions::NONE).decode();
        assert_eq!((w.code(), w.len()), (Code::Bswap_r16, 3));
        assert!(!front::supported(&w), "16-bit register {n}");
    }
}

/// The module `ll` after the passes its compiled form goes through (tests_tcexec_fns
/// load_modules), as text; None without the toolchain's opt.
fn optimised(ll: &str) -> Option<String> {
    let opt = crate::tests_ir::tool("opt")?;
    let dir = std::env::temp_dir().join(format!("theseus-tcfn-bswap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("m.ll");
    std::fs::write(&src, ll).unwrap();
    let (args, _) = crate::tests_tcexec_fma::tool_args(ll);
    let out = std::process::Command::new(opt)
        .args(args)
        .args(["-S", "-o", "-"])
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "opt: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
    Some(String::from_utf8(out.stdout).unwrap())
}

/// Executed, compiled and in the interpreter: each of the eight registers with each value of
/// `SWAPPED`, after each `cmp` of `FLAGS`. The register holds the reversed value, the flags
/// are the cmp's, every other register and all of memory are as before (but for the dword the
/// function stores for its cmp, and esp after the ret).
/// esp's function borrows it: `mov edi, esp; mov esp, ecx; bswap esp; mov eax, esp;
/// mov esp, edi`, so eax ends with ecx reversed and edi with the stack pointer.
/// Each compiled module holds one byte-swap operation for each function's instruction: the
/// shifts and masks the front end writes are one `bswap` to the processor.
#[test]
fn tc_bswap_runs() {
    const AT: u32 = 0x100;
    let mut cases = Vec::new();
    for n in 0..8u8 {
        for (f, &(a0, b0, _)) in FLAGS.iter().enumerate() {
            let body = b(move |a| {
                a.mov(dword_ptr(DATA + AT), a0)?;
                a.cmp(dword_ptr(DATA + AT), b0)?;
                if n == 4 {
                    a.mov(edi, esp)?;
                    a.mov(esp, ecx)?;
                    a.db(&[0x0f, 0xcc])?;
                    a.mov(eax, esp)?;
                    a.mov(esp, edi)?;
                } else {
                    a.db(&[0x0f, 0xc8 + n])?;
                }
                a.ret()
            });
            cases.push(fun(&format!("bswap {n} {f}"), body, Vec::new()));
        }
    }
    let functions = cases.len();
    // Each run's start: the registers and the data window (`Out::mem` starts with it).
    let pre: RefCell<HashMap<usize, ([u32; 8], Vec<u8>)>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let v = SWAPPED[k % 4].0;
        let g = &mut ctx.cpu.regs;
        (g.eax, g.ecx, g.edx, g.ebx, g.ebp, g.esi, g.edi) = (v, v, v, v, v, v, v);
        let start = out(ctx, 0);
        let data = start.mem[..DATA_LEN as usize].to_vec();
        pre.borrow_mut().insert(k, (start.regs, data));
    };
    let oracle = |name: &str, k: usize, c: &Out, i: &Out| {
        let mut words = name.split(' ').skip(1).map(|w| w.parse::<usize>().unwrap());
        let (n, f) = (words.next().unwrap(), words.next().unwrap());
        let (a0, _, flags) = FLAGS[f];
        let swapped = SWAPPED[k % 4].1;
        let (start, mem0) = pre.borrow()[&k].clone();
        let esp0 = start[6];
        let mut regs = start;
        if n == 4 {
            regs[0] = swapped;
            regs[5] = esp0;
        } else {
            regs[OUT_OF[n]] = swapped;
        }
        regs[6] = esp0.wrapping_add(4);
        let mut mem = mem0;
        let at = AT as usize;
        mem[at..at + 4].copy_from_slice(&a0.to_le_bytes());
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            if o.regs != regs {
                bad.push(format!("{who}: regs {:x?}, not {regs:x?}", o.regs));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
            let got = o.flags & 0x8c5;
            if got != flags {
                bad.push(format!("{who}: flags {got:#x}, not {flags:#x}"));
            }
            let data = &o.mem[..DATA_LEN as usize];
            if data != &mem[..] {
                let n = data.iter().zip(&mem).position(|(x, y)| x != y);
                bad.push(format!("{who}: the data window differs at byte {n:x?}"));
            }
        }
        bad
    };
    let hooks = Hooks {
        prep: &prep,
        oracle: &oracle,
    };
    // tc's two modules: the portable one, which wasm gets, and x86-64's.
    for (name, native_sse) in [("tc_bswap_runs", false), ("tc_bswap_runs_host", true)] {
        check_target(name, &cases, 4, &hooks, native_sse, |ll| {
            if !cfg!(target_arch = "x86_64") {
                return;
            }
            let Some(text) = optimised(ll) else { return };
            let swaps = text.matches("call i32 @llvm.bswap.i32(").count();
            assert!(
                swaps >= functions,
                "{swaps} byte swaps in the optimised module of {functions} functions:\n{text}"
            );
        });
    }
}

/// The processor's own bswap on the table: the bytes 0f c8+rd run here (they mean the same in
/// 64-bit code) for every register but the stack pointer, from each value and with each flag
/// of CF PF AF ZF SF OF set and clear. The register reads the value reversed, no other
/// register and no flag changes.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn bswap_on_this_processor() {
    use crate::tests_hostrun::{Regs, SETTABLE, run};
    let mut stack = vec![0u64; 64];
    let top = stack.as_mut_ptr() as u64 + 8 * 32;
    for n in [0usize, 1, 2, 3, 5, 6, 7] {
        for (v, swapped) in SWAPPED {
            for flags in [0, 0x44, 0x885, 0x8d5, 0x11] {
                let mut r = [v as u64; 8];
                r[4] = top;
                let end = run(&[0x0f, 0xc8 + n as u8], Regs { r, flags });
                let mut want = r;
                want[n] = swapped as u64;
                assert_eq!(end.r, want, "register {n}, {v:#x}");
                assert_eq!(end.flags & SETTABLE, flags, "register {n}, {v:#x}");
            }
        }
    }
    assert!(stack.iter().all(|&w| w == 0));
}
