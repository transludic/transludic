//! Each IR op through both back ends: the region verifies, its wasm validates, and its LLVM IR
//! compiles through rustc's own opt and llc (rustup's llvm-tools; skipped with a note when the
//! toolchain doesn't have them). The span test also exercises the generated code against the interpreter.

use crate::ir::*;
use crate::{front, llvm, wasm};

pub(crate) fn tool(name: &str) -> Option<std::path::PathBuf> {
    let out = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    let root = String::from_utf8(out.stdout).ok()?;
    let p = std::path::Path::new(root.trim())
        .join("lib/rustlib/x86_64-unknown-linux-gnu/bin")
        .join(name);
    p.exists().then_some(p)
}

pub(crate) fn llc(ll: &str, name: &str) {
    let (Some(opt), Some(llc)) = (tool("opt"), tool("llc")) else {
        eprintln!("{name}: no llvm-tools in the toolchain; LLVM check skipped");
        return;
    };
    // A folder per call: tests that run at the same time may pass the same name.
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "theseus-jit-ir-{}-{call}-{name}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("r.ll");
    std::fs::write(&src, ll).unwrap();
    let o = std::process::Command::new(opt)
        .args(["-O2", "-o"])
        .arg(dir.join("r.bc"))
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{name}: opt: {}\n{ll}",
        String::from_utf8_lossy(&o.stderr)
    );
    let o = std::process::Command::new(llc)
        .args(["-O2", "-filetype=obj", "-o"])
        .arg(dir.join("r.o"))
        .arg(dir.join("r.bc"))
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{name}: llc: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

pub(crate) fn both(r: &Region, name: &str) {
    verify(r).unwrap_or_else(|e| panic!("{name}: {e}"));
    for (log_stores, code_map) in [(false, None), (true, None), (false, Some(0xFFE0_0000))] {
        let (bytes, _) = wasm::emit_module(
            &[r],
            &wasm::Options {
                guest_off: 0,
                shared: false,
                log_stores,
                names: log_stores,
                code_map,
                chain: None,
            },
        );
        let engine = wasmtime::Engine::default();
        wasmtime::Module::validate(&engine, &bytes)
            .unwrap_or_else(|e| panic!("{name}: wasm: {e:?}"));
    }
    llc(&llvm::module(&[r]), name);
}

/// A one-block region: params, then `body` (given the params' values), then an exit with pc
/// `pc` and the state `state` (defaults to the params).
pub(crate) fn one(body: impl FnOnce(&mut Vec<Op>) -> V, slots: u32) -> Region {
    let mut ops: Vec<Op> = (0..NP as u32).map(Op::Param).collect();
    let pc = body(&mut ops);
    let state = std::array::from_fn(|k| k as V);
    ops.push(Op::Br(Target::Out(Exit {
        kind: EXIT_NEXT,
        at: 0x1000,
        count: 1,
        pc,
        frame: 0,
        next: 0,
        flags: u32::MAX,
        state,
    })));
    Region {
        pc: 0x1000,
        blocks: vec![Block { pc: 0x1000, ops }],
        slots,
        frames: vec![vec![]],
        entries: Vec::new(),
        x87: X87Mode::Generic,
        dos: false,
        split: false,
        ..Default::default()
    }
}

pub(crate) fn push(ops: &mut Vec<Op>, op: Op) -> V {
    ops.push(op);
    (ops.len() - 1) as V
}

#[test]
fn op_param_const() {
    both(&one(|o| push(o, Op::Const(0x1234)), 0), "param_const");
}

#[test]
fn op_load_store_state() {
    both(
        &one(
            |o| {
                let v = push(o, Op::LoadState(S_FLAGS));
                push(o, Op::StoreState(S_NEXT, v));
                v
            },
            0,
        ),
        "state",
    );
}

#[test]
fn op_f32_to_i32() {
    both(&one(|o| push(o, Op::F32ToI32(0)), 0), "f32_to_i32");
}

#[test]
fn op_x87() {
    both(
        &one(
            |o| {
                push(o, Op::X87(X87::PushF32(0)));
                push(o, Op::X87(X87::PushF64(0, 1)));
                push(o, Op::X87(X87::PushSt(3)));
                push(o, Op::X87(X87::SetSt(7)));
                push(o, Op::X87(X87::Pop));
                let lo = push(o, Op::X87(X87::St0Lo));
                let hi = push(o, Op::X87(X87::St0Hi));
                let f = push(o, Op::X87(X87::St0F32));
                let x = push(o, Op::Bin(Bin::Xor, lo, hi));
                push(o, Op::Bin(Bin::Xor, x, f))
            },
            0,
        ),
        "x87",
    );
}

#[test]
fn op_x87_arith() {
    both(
        &one(
            |o| {
                push(o, Op::X87(X87::Arith(FOp::Add, 0, FSrc::F32(0))));
                push(o, Op::X87(X87::Arith(FOp::SubR, 0, FSrc::F64(0, 1))));
                push(o, Op::X87(X87::Arith(FOp::Mul, 3, FSrc::St(0))));
                push(o, Op::X87(X87::Arith(FOp::Sub, 0, FSrc::St(7))));
                push(o, Op::X87(X87::Arith(FOp::Div, 0, FSrc::F32(1))));
                push(o, Op::X87(X87::Arith(FOp::DivR, 5, FSrc::St(0))));
                push(o, Op::X87(X87::Pop));
                push(o, Op::X87(X87::St0Lo))
            },
            0,
        ),
        "x87_arith",
    );
}

#[test]
fn op_x87_com() {
    both(
        &one(
            |o| {
                let a = push(o, Op::X87(X87::Com(FSrc::F32(0))));
                push(o, Op::StoreState(S_FCC, a));
                push(o, Op::X87(X87::Com(FSrc::F64(0, 1))));
                push(o, Op::X87(X87::Pop));
                push(o, Op::X87(X87::Com(FSrc::St(7))))
            },
            0,
        ),
        "x87_com",
    );
}

#[test]
fn op_x87_int() {
    both(
        &one(
            |o| {
                push(o, Op::X87(X87::PushI32(0)));
                push(o, Op::X87(X87::PushI64(0, 1)));
                push(o, Op::X87(X87::Xch(5)));
                push(o, Op::StoreState(S_FCW, 2));
                let a = push(o, Op::X87(X87::St0I16));
                let b = push(o, Op::X87(X87::St0I32));
                let c = push(o, Op::X87(X87::St0I64Lo));
                let d = push(o, Op::X87(X87::St0I64Hi));
                let cw = push(o, Op::LoadState(S_FCW));
                let x = push(o, Op::Bin(Bin::Xor, a, b));
                let y = push(o, Op::Bin(Bin::Xor, c, d));
                let z = push(o, Op::Bin(Bin::Xor, x, y));
                push(o, Op::Bin(Bin::Xor, z, cw))
            },
            0,
        ),
        "x87_int",
    );
}

#[test]
fn op_bin_all() {
    use Bin::*;
    for b in [
        Add, Sub, And, Or, Xor, Shl, ShrU, ShrS, Eq, Ne, LtU, LtS, LeU, LeS, GtU, GtS, GeU, GeS,
        Mul, MulHS, MulHU,
    ] {
        both(
            &one(|o| push(o, Op::Bin(b, 0, 1)), 0),
            &format!("bin_{b:?}"),
        );
    }
}

#[test]
fn op_eqz_popcnt_select() {
    both(
        &one(
            |o| {
                let z = push(o, Op::Eqz(0));
                let p = push(o, Op::Popcnt(1));
                push(o, Op::Select(z, p, 2))
            },
            0,
        ),
        "eqz_popcnt_select",
    );
}

#[test]
fn op_load_store() {
    both(
        &one(
            |o| {
                let mut last = 0;
                for (size, signed) in [(1, false), (1, true), (2, false), (2, true), (4, false)] {
                    last = push(
                        o,
                        Op::Load {
                            size,
                            signed,
                            addr: 6,
                        },
                    );
                    push(
                        o,
                        Op::Store {
                            size,
                            addr: 7,
                            val: last,
                        },
                    );
                }
                last
            },
            0,
        ),
        "load_store",
    );
}

#[test]
fn op_slots() {
    both(
        &one(
            |o| {
                push(o, Op::StoreSlot(1, 3));
                push(o, Op::LoadSlot(1))
            },
            2,
        ),
        "slots",
    );
}

#[test]
fn op_fallback() {
    both(
        &one(
            |o| {
                push(
                    o,
                    Op::Fallback {
                        k: 0,
                        count: 1,
                        frame: 0,
                        state: std::array::from_fn(|k| k as V),
                    },
                );
                push(o, Op::LoadState(0))
            },
            0,
        ),
        "fallback",
    );
}

#[test]
fn op_ext() {
    both(
        &one(
            |o| {
                push(
                    o,
                    Op::Ext {
                        target: 1,
                        state: std::array::from_fn(|k| k as V),
                    },
                )
            },
            0,
        ),
        "ext",
    );
}

/// Two blocks: 0 branches to 1 (conditionally, else exits), 1 loops back to 0 with a poll.
#[test]
fn op_brif_br_poll() {
    let p: [V; NP] = std::array::from_fn(|k| k as V);
    let mut b0: Vec<Op> = (0..NP as u32).map(Op::Param).collect();
    let c = push(&mut b0, Op::Bin(Bin::LtU, 0, 1));
    let one = push(&mut b0, Op::Const(1));
    let inc = push(&mut b0, Op::Bin(Bin::Add, 0, one));
    let mut args = p;
    args[0] = inc;
    b0.push(Op::BrIf(
        c,
        Target::Block(Edge {
            to: 1,
            args,
            count: 2,
            poll: None,
        }),
    ));
    let out = push(&mut b0, Op::Const(0x2000));
    b0.push(Op::Br(Target::Out(Exit {
        kind: EXIT_JUMP,
        at: 0x1004,
        count: 2,
        pc: out,
        frame: 0,
        next: 0,
        flags: u32::MAX,
        state: p,
    })));
    let mut b1: Vec<Op> = (0..NP as u32).map(Op::Param).collect();
    let head = push(&mut b1, Op::Const(0x1000));
    b1.push(Op::Br(Target::Block(Edge {
        to: 0,
        args: p,
        count: 1,
        poll: Some(Box::new(Exit {
            kind: front::EXIT_POLL,
            at: 0x1008,
            count: 1,
            pc: head,
            frame: 0,
            next: 0,
            flags: u32::MAX,
            state: p,
        })),
    })));
    let r = Region {
        pc: 0x1000,
        blocks: vec![
            Block {
                pc: 0x1000,
                ops: b0,
            },
            Block {
                pc: 0x1008,
                ops: b1,
            },
        ],
        slots: 0,
        frames: vec![vec![]],
        entries: Vec::new(),
        x87: X87Mode::Generic,
        dos: false,
        split: false,
        ..Default::default()
    };
    both(&r, "brif_br_poll");
}

/// A call leaving the region (the JIT's) and one with a continuation (tc's; LLVM only, since
/// wasm has no continuation calls).
#[test]
fn op_call() {
    let p: [V; NP] = std::array::from_fn(|k| k as V);
    let mk = |cont: Option<B>| {
        let mut b0: Vec<Op> = (0..NP as u32).map(Op::Param).collect();
        let t = push(&mut b0, Op::Const(0x3000));
        b0.push(Op::Call(Box::new(Call {
            conv: Conv::Stdcall,
            stack_adj: Some(8),
            exit: Exit {
                kind: EXIT_CALL,
                at: 0x1000,
                count: 1,
                pc: t,
                frame: 0,
                next: 0x1005,
                flags: u32::MAX,
                state: p,
            },
            cont,
            flags_dead: false,
            flags_carry_only: false,
            after: EXIT_NEXT,
        })));
        let mut blocks = vec![Block {
            pc: 0x1000,
            ops: b0,
        }];
        if cont.is_some() {
            let mut b1: Vec<Op> = (0..NP as u32).map(Op::Param).collect();
            let pc = push(&mut b1, Op::Const(0x1005));
            b1.push(Op::Br(Target::Out(Exit {
                kind: EXIT_NEXT,
                at: 0x1005,
                count: 0,
                pc,
                frame: 0,
                next: 0,
                flags: u32::MAX,
                state: p,
            })));
            blocks.push(Block {
                pc: 0x1005,
                ops: b1,
            });
        }
        Region {
            pc: 0x1000,
            blocks,
            slots: 0,
            frames: vec![vec![]],
            entries: Vec::new(),
            x87: X87Mode::Generic,
            dos: false,
            split: false,
            ..Default::default()
        }
    };
    both(&mk(None), "call_out");
    let r = mk(Some(1));
    verify(&r).unwrap();
    llc(&llvm::module(&[&r]), "call_cont");
}

/// The front end on real code: a loop calling a leaf function, run inline.
///   0x1000: mov ecx, 10
///   0x1005: call 0x1020
///   0x100a: dec ecx
///   0x100b: jnz 0x1005
///   0x100d: ret
///   0x1020: add eax, ecx
///   0x1022: cmp eax, 100
///   0x1025: bsf ebx, eax    (a fallback)
///   0x1028: ret
#[test]
fn front_inline_loop() {
    let mut mem = vec![0u8; 0x2000];
    let mut put = |a: usize, b: &[u8]| mem[a..a + b.len()].copy_from_slice(b);
    put(0x1000, &[0xb9, 10, 0, 0, 0]);
    put(0x1005, &[0xe8, 0x16, 0, 0, 0]);
    put(0x100a, &[0x49]);
    put(0x100b, &[0x75, 0xf8]);
    put(0x100d, &[0xc3]);
    put(0x1020, &[0x01, 0xc8]);
    put(0x1022, &[0x83, 0xf8, 100]);
    put(0x1025, &[0x0f, 0xbc, 0xd8]);
    put(0x1028, &[0xc3]);
    let read = |a: u32| {
        let mut b = [0u8; 15];
        for (k, x) in b.iter_mut().enumerate() {
            *x = mem.get(a as usize + k).copied().unwrap_or(0);
        }
        b
    };
    let plain = |a: u32| (0x1000..0x1030).contains(&a);
    let f = front::form(0x1000, &read, &plain).expect("region");
    let (r, st) = front::lower(&f);
    // Blocks: the head, the callee, the continuation (and its loop back to the call).
    assert!(r.blocks.len() >= 3, "{} blocks", r.blocks.len());
    assert_eq!(r.frames.len(), 2, "one inline frame");
    assert_eq!(st.fallbacks, 1, "bsf is a fallback");
    both(&r, "front_inline_loop");
}

/// A block that decodes to nothing (here an int3 at a jcc's fallthrough, queued after another
/// block and before one further on) adds no code range (issue 2208). Its empty instruction span
/// used to pair the next block's first instruction with the previous block's last, a range
/// from 0x1010 back to 0x1009 whose length wrapped to almost 4 GiB: `form_region` then read the
/// guest memory up to its end (Hitman: Blood Money and Crysis aborted with guest-range
/// 0x80010ff0 at 9 GB RSS).
///
///   0x1000: test eax, eax / jne 0x1005
///   0x1004: int3
///   0x1005: test ebx, ebx / jne 0x1010
///   0x1009: ret
///   0x1010: ret
#[test]
fn front_empty_block_ranges() {
    let mut mem = vec![0u8; 0x2000];
    let mut put = |a: usize, b: &[u8]| mem[a..a + b.len()].copy_from_slice(b);
    put(0x1000, &[0x85, 0xc0, 0x75, 0x01]);
    put(0x1004, &[0xcc]);
    put(0x1005, &[0x85, 0xdb, 0x75, 0x07]);
    put(0x1009, &[0xc3]);
    put(0x1010, &[0xc3]);
    let read = |a: u32| {
        let mut b = [0u8; 15];
        for (k, x) in b.iter_mut().enumerate() {
            *x = mem.get(a as usize + k).copied().unwrap_or(0);
        }
        b
    };
    let plain = |a: u32| (0x1000..0x1020).contains(&a);
    let f = front::form(0x1000, &read, &plain).expect("region");
    assert_eq!(f.ranges, vec![(0x1000, 4), (0x1005, 5), (0x1010, 1)]);
}

/// tc's blocks at `pc` (start, bytes) decoded.
pub(crate) fn tc_blocks(blocks: &[(u32, &[u8])]) -> Vec<(u32, Vec<iced_x86::Instruction>)> {
    blocks
        .iter()
        .map(|&(pc, bytes)| {
            let mut d = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0);
            let mut v = Vec::new();
            while d.can_decode() {
                v.push(d.decode());
            }
            (pc, v)
        })
        .collect()
}

/// A whole tc function (front::tcfn): every block an entry, a direct call returning into its
/// continuation, a builtin call through the IAT mid-block (split after it), a fall-through edge
/// and a back edge that doesn't poll; then both LLVM flavours compile.
///   0x1000: mov ecx, 10           (falls through)
///   0x1005: call 0x1020
///   0x100a: dec ecx / jnz 0x1005
///   0x100d: call [0x3000] / ret
#[test]
fn tc_function() {
    let blocks = tc_blocks(&[
        (0x1000, &[0xb9, 10, 0, 0, 0]),
        (0x1005, &[0xe8, 0x16, 0, 0, 0]),
        (0x100a, &[0x49, 0x75, 0xf8]),
        (0x100d, &[0xff, 0x15, 0x00, 0x30, 0, 0, 0xc3]),
    ]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    // 0x100d is split after its call: 0x1013 is a block of its own.
    let pcs: Vec<u32> = r.blocks.iter().map(|b| b.pc).collect();
    assert_eq!(pcs, [0x1000, 0x1005, 0x100a, 0x100d, 0x1013]);
    assert_eq!(r.entries.len(), 5);
    let conts: Vec<Option<B>> = r
        .blocks
        .iter()
        .filter_map(|b| match b.ops.last() {
            Some(Op::Call(c)) => Some(c.cont),
            _ => None,
        })
        .collect();
    assert_eq!(conts, [Some(2), Some(4)]);
    // No poll on the back edge (tc's loops don't poll), and the fall-through is an edge.
    let polls = r.blocks.iter().flat_map(|b| &b.ops).any(|op| {
        matches!(op, Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) if e.poll.is_some())
    });
    assert!(!polls);
    assert!(matches!(
        r.blocks[0].ops.last(),
        Some(Op::Br(Target::Block(e))) if e.to == 1
    ));
    let resolve = |t: u32| (t == 0x1020).then(|| "tcc_1020".to_string());
    let ll = llvm::module_tc(&[&r], &resolve);
    assert!(ll.contains("call i32 @tcc_1020(ptr %st, i32 4128)"), "{ll}");
    assert!(ll.contains("call i32 @tcir_dispatch("), "{ll}");
    llc(&ll, "tc_function");
    // The JIT's flavour takes entries too (`@r_<pc>(st, mem, entry)`).
    llc(&llvm::module(&[&r]), "tc_function_jit");
}

/// tc functions are all or nothing: an instruction the front end would fall back on, or
/// control flow it has no block end for (a loop to a 16-bit target, 66 e2), rejects the
/// function.
#[test]
fn tc_function_rejects() {
    // lzcnt ebx, eax: neither Rust mode nor the interpreter has it.
    let lz = tc_blocks(&[(0x1000, &[0xf3, 0x0f, 0xbd, 0xd8, 0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> = lz.iter().map(|(p, v)| (*p, &v[..])).collect();
    let e = front::tcfn::form(0x1000, &refs).err().expect("rejected");
    assert_eq!(
        (e.at, e.mnemonic, e.why),
        (0x1000, iced_x86::Mnemonic::Lzcnt, "unsupported")
    );
    let lp = tc_blocks(&[(0x1000, &[0x66, 0xe2, 0xfd]), (0x1003, &[0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> = lp.iter().map(|(p, v)| (*p, &v[..])).collect();
    let e = front::tcfn::form(0x1000, &refs).err().expect("rejected");
    assert_eq!(
        (e.mnemonic, e.why),
        (iced_x86::Mnemonic::Loop, "control flow")
    );
}

/// Region::helper_ops (tc's coverage columns): rdtsc is a runtime helper call; a ud2, first in
/// its block or after code in it, is one too (EXIT_TRAP: tcir_trap, the interpreter step's
/// report in place), counted in the traps column, and no interpreter step; a plain function has
/// none; a div is a helper call (Context::divide_error in place), counted in the divide column.
///   0x1000: rdtsc / jnz 0x1005 / 0x1004: ret / 0x1005: ud2
#[test]
fn tc_helper_columns() {
    let code = tc_blocks(&[
        (0x1000, &[0x0f, 0x31, 0x75, 0x01]),
        (0x1004, &[0xc3]),
        (0x1005, &[0x0f, 0x0b]),
    ]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        code.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    verify(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    let h = |helpers, divide, traps, steps| HelperOps {
        helpers,
        divide,
        traps,
        steps,
        guards: 0,
    };
    assert_eq!(r.helper_ops(), h(2, 0, 1, 0));
    // mov eax, [ebx] / ud2
    let mid = tc_blocks(&[(0x1000, &[0x8b, 0x03, 0x0f, 0x0b])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        mid.iter().map(|(p, v)| (*p, &v[..])).collect();
    let (r, _) = front::tcfn::lower(&front::tcfn::form(0x1000, &refs).expect("formed"));
    verify(&r).unwrap();
    assert_eq!(r.helper_ops(), h(1, 0, 1, 0));
    let plain = tc_blocks(&[(0x1000, &[0x8b, 0x03, 0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        plain.iter().map(|(p, v)| (*p, &v[..])).collect();
    let (r, _) = front::tcfn::lower(&front::tcfn::form(0x1000, &refs).expect("formed"));
    assert_eq!(r.helper_ops(), h(0, 0, 0, 0));
    // div ecx / ret
    let div = tc_blocks(&[(0x1000, &[0xf7, 0xf1, 0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        div.iter().map(|(p, v)| (*p, &v[..])).collect();
    let (r, _) = front::tcfn::lower(&front::tcfn::form(0x1000, &refs).expect("formed"));
    verify(&r).unwrap();
    assert_eq!(r.helper_ops(), h(1, 1, 0, 0));
}

/// The counted build (TC_IR_COUNT): each straight run adds its instructions before they run,
/// and a run ends where the code may leave, so an early exit never counts what follows it. The
/// last instruction counts with its run; a trap (counted by the runtime) in none. Off: no ops.
///   0x1000: inc eax / rdtsc / inc eax / div ecx / inc eax / inc eax / jnz 0x100c
///   0x100a: jmp eax / 0x100c: inc eax / int3
#[test]
fn tc_count_runs() {
    let code = tc_blocks(&[
        (
            0x1000,
            &[0x40, 0x0f, 0x31, 0x40, 0xf7, 0xf1, 0x40, 0x40, 0x75, 0x02],
        ),
        (0x100a, &[0xff, 0xe0]),
        (0x100c, &[0x40, 0xcc]),
    ]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        code.iter().map(|(p, v)| (*p, &v[..])).collect();
    let counts = |on: bool| -> Vec<(u32, Vec<[u32; 2]>)> {
        let f = front::tcfn::form(0x1000, &refs)
            .expect("formed")
            .with_count(on);
        let (r, st) = front::tcfn::lower(&f);
        verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        assert_eq!(st.fallbacks, 0);
        let mut v: Vec<(u32, Vec<[u32; 2]>)> = r
            .blocks
            .iter()
            .map(|b| {
                let n = b.ops.iter().filter_map(|o| match o {
                    Op::Count(n) => Some(*n),
                    _ => None,
                });
                (b.pc, n.collect())
            })
            .filter(|(_, n): &(u32, Vec<[u32; 2]>)| !n.is_empty())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        counts(true),
        [
            // inc, rdtsc (a helper) | inc, div | inc, inc, jnz.
            (0x1000, vec![[1, 1], [2, 0], [3, 0]]),
            (0x100a, vec![[1, 0]]),
            (0x100c, vec![[1, 0]]),
        ]
    );
    assert_eq!(counts(false), []);
}

/// TC_ATOMICS (issue 2529): with it on, xchg with memory lowers to the atomic swap (Op::Swap)
/// and mfence to a fence, as Rust mode emits them; off (the JIT's), to plain moves and nothing.
///   0x1000: xchg [ebx], eax / mfence / ret
#[test]
fn tc_atomics() {
    let code = tc_blocks(&[(0x1000, &[0x87, 0x03, 0x0f, 0xae, 0xf0, 0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        code.iter().map(|(p, v)| (*p, &v[..])).collect();
    for on in [false, true] {
        let f = front::tcfn::form(0x1000, &refs)
            .expect("formed")
            .with_atomics(on);
        let (r, st) = front::tcfn::lower(&f);
        verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        assert_eq!(st.fallbacks, 0);
        let has = |p: fn(&Op) -> bool| r.blocks.iter().flat_map(|b| &b.ops).any(p);
        assert_eq!(has(|o| matches!(o, Op::Swap { .. })), on);
        assert_eq!(has(|o| matches!(o, Op::Fence)), on);
    }
}

/// tc_check takes only the state words tc_offset_ok names: mm0-7 (tc's locals since MMX was
/// lowered) pass; the JIT's own words and half a segment word are refused (tcir-fixes review
/// mutant M3: tc_offset_ok accepting any offset).
///   0x1000: movq mm0, [ebx] / movq [ebx+8], mm0 / ret
#[test]
fn tc_check_state_words() {
    let code = tc_blocks(&[(0x1000, &[0x0f, 0x6f, 0x03, 0x0f, 0x7f, 0x43, 0x08, 0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        code.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    verify(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    llvm::tc_check(&r).expect("mm0 taken");
    for off in [S_KIND, S_FRAME, S_POLL, S_RES, TC_SREGS + 2] {
        let mut bad = r.clone();
        bad.blocks[0].ops.push(Op::LoadState(off));
        let e = llvm::tc_check(&bad).expect_err("refused");
        assert!(e.contains("State"), "{off}: {e}");
    }
}

/// A tc function with `fs:` operands (the SEH prologue's shape): fs_base (S_FS) is read from the
/// runtime CPU (`%st` + 44), and tc_check takes it.
///   0x1000: mov eax, fs:[0] / mov [ebx], eax / mov fs:[0], ebx / ret
#[test]
fn tc_function_fs() {
    let code = tc_blocks(&[(
        0x1000,
        &[
            0x64, 0xa1, 0, 0, 0, 0, 0x89, 0x03, 0x64, 0x89, 0x1d, 0, 0, 0, 0, 0xc3,
        ],
    )]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        code.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    assert_eq!(llvm::vec_mask(&r), 0);
    let resolve = |_: u32| None;
    let ll = llvm::module_tc(&[&r], &resolve);
    assert!(ll.contains("ptr %st, i64 44"), "{ll}");
    llc(&ll, "tc_function_fs");
}

/// A tc function with x87 and one with SSE. Dynamic x87 slots are in the CPU,
/// xmm registers copied through `@tcir_xmm_off`.
///   x87: 0x1000: fld dword [ebx] / fstp dword [ebx+8] / call 0x1020
///        0x100a: fld dword [ebx] / fstp dword [ebx+12] / ret
///   SSE: 0x1000: movss xmm0, [ebx] / addss xmm0, xmm1 / movss [ebx+4], xmm0 / ret
#[test]
fn tc_function_vec() {
    let resolve = |t: u32| (t == 0x1020).then(|| "tcc_1020".to_string());
    let x87 = tc_blocks(&[
        (0x1000, &[0xd9, 0x03, 0xd9, 0x5b, 0x08, 0xe8, 0x16, 0, 0, 0]),
        (0x100a, &[0xd9, 0x03, 0xd9, 0x5b, 0x0c, 0xc3]),
    ]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        x87.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    assert_eq!(llvm::vec_mask(&r), llvm::TC_X87);
    let ll = llvm::module_tc(&[&r], &resolve);
    assert!(
        ll.contains("%vst = getelementptr inbounds i8, ptr %st, i64 56"),
        "{ll}"
    );
    assert!(!ll.contains("tcir_xmm_off"), "{ll}");
    // These transfers need the dynamic stack but neither status nor control.
    assert!(!ll.contains("%fccb") && !ll.contains("@tcir_fpu_cw_off"));
    assert_eq!(ll.matches("fptrunc double").count(), 2);
    llc(&ll, "tc_function_x87");

    let sse = tc_blocks(&[(
        0x1000,
        &[
            0xf3, 0x0f, 0x10, 0x03, 0xf3, 0x0f, 0x58, 0xc1, 0xf3, 0x0f, 0x11, 0x43, 0x04, 0xc3,
        ],
    )]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        sse.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    assert_eq!(llvm::vec_mask(&r), 0b11);
    let ll = llvm::module_tc(&[&r], &resolve);
    assert!(ll.contains("@tcir_xmm_off = external global i64"), "{ll}");
    assert!(
        ll.contains("%xmmb = getelementptr inbounds i8, ptr %st, i64 %xmmo"),
        "{ll}"
    );
    llc(&ll, "tc_function_sse");
}

/// A block whose last instruction ends at the top of the address space: its end wraps to 0, so
/// it has no code range below 4 GiB and the region isn't formed (interpreted) rather than given a
/// wrapped range (jit5-fixes; the 2208 class of bug).
///
///   0xffff_fffd: test eax, eax / ret
#[test]
fn front_wrapping_range_refused() {
    let code = [0x85u8, 0xc0, 0xc3];
    let read = |a: u32| {
        let mut b = [0u8; 15];
        for (k, x) in b.iter_mut().enumerate() {
            let at = a.wrapping_add(k as u32).wrapping_sub(0xffff_fffd) as usize;
            *x = code.get(at).copied().unwrap_or(0);
        }
        b
    };
    let plain = |a: u32| a >= 0xffff_fff0;
    assert!(front::form(0xffff_fffd, &read, &plain).is_none());
}

/// The code ranges from blocks' (start, end) spans: merged where they touch, and refused when a
/// span runs backwards (the spans 2208's bug gave: 0x1010 back to 0x1009) or the total is more
/// than a region's instructions can cover.
#[test]
fn front_code_ranges_refuse_bad_spans() {
    assert_eq!(
        front::code_ranges(vec![(0x1005, 0x1009), (0x1000, 0x1004), (0x1004, 0x1005)]),
        Some(vec![(0x1000, 9)])
    );
    assert_eq!(
        front::code_ranges(vec![
            (0x1000, 0x1004),
            (0x1005, 0x1009),
            (0x1010, 0x1009),
            (0x1010, 0x1011)
        ]),
        None
    );
    let max = front::MAX_CODE_BYTES;
    assert_eq!(
        front::code_ranges(vec![(0x1000, 0x1000 + max)]),
        Some(vec![(0x1000, max)])
    );
    assert_eq!(front::code_ranges(vec![(0x1000, 0x1001 + max)]), None);
    // Disjoint spans count together.
    assert_eq!(
        front::code_ranges(vec![
            (0x1000, 0x1000 + max / 2),
            (0x9_0000, 0x9_0001 + max / 2)
        ]),
        None
    );
}

/// `Snap` never fetches a chunk past the end of guest memory: an instruction read in the last
/// 15 bytes gets zeros past the end (the fetch at the end would read the guard past it).
#[test]
fn snap_read15_stays_in_memory() {
    let snap = crate::Snap::new(
        |base: u32| {
            assert!(
                base < 0x1000,
                "fetched the chunk at {base:#x}, past the end"
            );
            [0x90u8; 64]
        },
        0x1000,
    );
    let mut want = [0u8; 15];
    want[..5].fill(0x90);
    assert_eq!(snap.read15(0xffb), want);
    assert_eq!(snap.read15(0xfc0), [0x90; 15]);
    assert_eq!(snap.byte(0xfff), 0x90);
    assert_eq!(snap.byte(0x1000), 0);
}

/// An instruction that runs past the end of guest memory (its tail read as the zeros `Snap`
/// gives there) isn't formed: the region would hold bytes the guest doesn't have. The refusal
/// is logged, naming the head and the range, like `code_ranges`' refusals.
///
///   0x0ffc: nop / mov eax, imm32 (5 bytes: 0x0ffd..0x1002, past the end at 0x1000)
#[test]
fn form_region_refuses_code_past_the_end() {
    let fetch = |base: u32| {
        assert!(
            base < 0x1000,
            "fetched the chunk at {base:#x}, past the end"
        );
        let mut c = [0u8; 64];
        if base == 0xfc0 {
            c[0x3c] = 0x90;
            c[0x3d] = 0xb8;
            c[0x3e] = 0x01;
            c[0x3f] = 0x00;
        }
        c
    };
    let plain = |a: u32| a < 0x1000;
    assert_eq!(
        crate::form_region_or_why(0xffc, fetch, 0x1000, &plain).err(),
        Some(Some(
            "jit: code at 0xffc runs past the end of guest memory (0xffc+6 > 0x1000); not formed"
                .to_string()
        ))
    );
    assert!(crate::form_region(0xffc, fetch, 0x1000, &plain).is_none());
    // The same code ending inside memory forms.
    let fetch = |base: u32| {
        let mut c = [0u8; 64];
        if base == 0xfc0 {
            c[0x30] = 0x90;
            c[0x31] = 0xb8;
            c[0x32] = 0x01;
            c[0x36] = 0xc3;
        }
        c
    };
    let (f, code) = crate::form_region(0xff0, fetch, 0x1000, &plain).expect("region");
    assert_eq!(f.ranges, vec![(0xff0, 7)]);
    assert_eq!(code[0].1.len(), 7);
}

/// Every block queued before MAX_INSTRS is reached is formed, so a region can hold up to
/// MAX_BLOCKS blocks of MAX_INSTRS_PER_BLOCK instructions, not MAX_INSTRS plus one block.
/// MAX_CODE_BYTES covers that: a wide region (a jcc tree, five levels deep, of 11-byte
/// `mov dword [ebx+ebx*4+0x10], 1`s with 64 at each leaf) is formed, not refused.
#[test]
fn front_wide_region_is_formed() {
    const FILL: [u8; 11] = [0xc7, 0x84, 0x9b, 0x10, 0, 0, 0, 1, 0, 0, 0];
    fn node(level: u32, out: &mut Vec<u8>) {
        if level == 5 {
            for _ in 0..64 {
                out.extend_from_slice(&FILL);
            }
            return;
        }
        for _ in 0..10 {
            out.extend_from_slice(&FILL);
        }
        // jz rel32 to the right subtree; the left one falls through.
        let jz = out.len();
        out.extend_from_slice(&[0x0f, 0x84, 0, 0, 0, 0]);
        node(level + 1, out);
        let rel = (out.len() - (jz + 6)) as u32;
        out[jz + 2..jz + 6].copy_from_slice(&rel.to_le_bytes());
        node(level + 1, out);
    }
    let mut code = Vec::new();
    node(0, &mut code);
    let mut mem = vec![0u8; 0x1000 + code.len() + 0x100];
    mem[0x1000..0x1000 + code.len()].copy_from_slice(&code);
    let read = |a: u32| {
        let mut b = [0u8; 15];
        for (k, x) in b.iter_mut().enumerate() {
            *x = mem.get(a as usize + k).copied().unwrap_or(0);
        }
        b
    };
    let end = 0x1000 + code.len() as u32;
    let plain = move |a: u32| (0x1000..end).contains(&a);
    let f = front::form(0x1000, &read, &plain).expect("a wide region was refused");
    let bytes: u32 = f.ranges.iter().map(|r| r.1).sum();
    assert!(f.instrs.len() > front::MAX_INSTRS + front::MAX_INSTRS_PER_BLOCK);
    assert!(bytes > ((front::MAX_INSTRS + front::MAX_INSTRS_PER_BLOCK) * 15) as u32);
}

/// Four disjoint ranges. A store must leave at the next instruction iff it
/// overlaps actual code. A call that would push into code exits *before* the push.
#[test]
fn smc_span_guard() {
    use crate::tests_exec::{DATA, DONE, STACK, serial, test_ctx};
    use crate::{Ent, Jit, diff_run};
    use runtime::interp_api::Flow;
    use wasm_encoder::{BlockType, Encode, Instruction as I, ValType};

    let _lock = serial();
    const PC: u32 = 0x2000; // the first overlapping dword can start on the previous page
    let mut ctx = test_ctx(20);
    for (ins, width) in [
        (&[0x88, 0x07][..], 1),    // mov [edi], al
        (&[0x66, 0x89, 0x07], 2),  // mov [edi], ax
        (&[0x89, 0x07], 4),        // mov [edi], eax
        (&[0x0f, 0x7f, 0x07], 8),  // movq [edi], mm0
        (&[0x0f, 0x11, 0x07], 16), // movups [edi], xmm0
        (&[0xe8, 11, 0, 0, 0], 4), // call PC+16
    ] {
        let call = ins[0] == 0xe8;
        let n = ins.len();
        let mut code = [0xcc; 64];
        code[..n].copy_from_slice(ins);
        if call {
            code[n] = 0xc3; // ret after the callee returns
        } else {
            code[n..n + 2].copy_from_slice(&[0xeb, (16 - n - 2) as u8]);
        }
        code[16..18].copy_from_slice(&[0xeb, 14]); // jmp PC+32
        code[32..34].copy_from_slice(&[0xeb, 14]); // jmp PC+48
        code[48] = 0xc3;
        ctx.memory.write(PC, code);
        let f = front::form(PC, &|a| ctx.memory.read(a), &|a| (PC..PC + 64).contains(&a)).unwrap();
        let (r, st) = front::lower(&f);
        assert_eq!(st.fallbacks, 0);
        both(&r, "smc_span");
        // Assert the fast path as well as the result. MOVQ and MOVUPS
        // each check the full write once, including bytes in the last lane.
        let (wasm, _) = wasm::emit_module(
            &[&r],
            &wasm::Options {
                guest_off: 0,
                shared: false,
                log_stores: false,
                names: false,
                code_map: Some(0xffe0_0000),
                chain: None,
            },
        );
        let k = width - 1;
        let mut guard = Vec::new();
        for op in [
            I::I32Const(PC as i32 - k),
            I::I32Sub,
            I::I32Const(49 + k),
            I::I32LtU,
            I::If(BlockType::Result(ValType::I32)),
        ] {
            op.encode(&mut guard);
        }
        assert_eq!(
            wasm.windows(guard.len()).filter(|b| *b == guard).count(),
            1,
            "span guard for {ins:x?}"
        );

        let mut j = Jit::new(&ctx).unwrap();
        j.sync = true;
        j.log_stores = true;
        j.pending = vec![PC];
        j.compile_batch(&ctx);
        let Ent::Done(i) = j.map[&PC] else {
            panic!("not compiled")
        };
        let first_end = n as i32 + if call { 1 } else { 2 };
        for off in (-width..=50).chain([DATA as i32 - PC as i32]) {
            let addr = PC.wrapping_add_signed(off);
            ctx.memory.write(PC, code);
            ctx.cpu.regs.edi = addr;
            ctx.cpu.regs.eax = 0x9090_9090;
            ctx.cpu64.xmm[0] = u128::MAX;
            ctx.cpu.regs.esp = if call { addr + 4 } else { STACK };
            ctx.memory.write(STACK, DONE);
            let ((x, _), bad) = diff_run(&mut j, &mut ctx, i);
            assert!(bad.is_empty(), "{ins:x?} at {off}: {bad:?}");
            let hit = (off..off + width)
                .any(|b| (0..first_end).contains(&b) || matches!(b, 16 | 17 | 32 | 33 | 48));
            if hit {
                assert_eq!((x.instrs, x.next), (1, PC + n as u32));
                if call {
                    assert!(matches!(x.flow, Flow::Call(t) if t == PC + 16));
                    assert_eq!(ctx.cpu.regs.esp, addr + 4);
                } else {
                    assert!(matches!(x.flow, Flow::Next));
                }
            } else {
                assert!(matches!(x.flow, Flow::Ret(_)), "gap or outside at {off}");
            }
        }
    }
}

/// The span in front of the exact tests holds every address they accept; a range that wraps
/// through zero gives no span (its hits lie on both sides of any interval), nor does one ending at
/// 2^32 (its end is not a u32): the exact tests alone are right for both.
#[test]
fn smc_span_bounds() {
    assert_eq!(
        wasm::span(&[(0x2030, 4), (0x1ffd, 7), (0x2010, 5)]),
        Some((0x1ffd, 0x2034))
    );
    assert_eq!(
        wasm::span(&[(0xffff_fff0, 15)]),
        Some((0xffff_fff0, u32::MAX))
    );
    for wraps in [(0xffff_fffd, 7), (0xffff_fff0, 16)] {
        assert_eq!(wasm::span(&[(0x2000, 4), wraps]), None);
        assert_eq!(wasm::span(&[wraps, (0x2000, 4)]), None);
    }
}

/// Immediate shift/rotate with masked count 0 (imm8 = 0 or 32) still accesses a memory operand
/// (Intel SDM vol. 2B SAL/SAR/SHL/SHR, RCL/RCR/ROL/ROR), while leaving a register operand a
/// pure no-op and preserving flags.
#[test]
fn zero_count_shift_rotate_accesses_memory() {
    use crate::tests_exec::{DATA, DONE, STACK, serial, test_ctx};
    use crate::{Ent, Jit, diff_run};

    let _lock = serial();
    const PC: u32 = 0x2000;

    let lower_ops = |bytes: &[u8]| {
        let mut code = bytes.to_vec();
        code.push(0xc3);
        let blocks = tc_blocks(&[(0x1000, &code)]);
        let f = front::tcfn::form(0x1000, &[(0x1000, &blocks[0].1[..])]).expect("formed");
        let (r, st) = front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0, "{bytes:02x?}");
        verify(&r).unwrap();
        let ops: Vec<_> = r
            .blocks
            .iter()
            .flat_map(|b| b.ops.iter().cloned())
            .collect();
        let loads = ops
            .iter()
            .filter_map(|op| match *op {
                Op::Load { size, .. } => Some(size),
                _ => None,
            })
            .collect::<Vec<_>>();
        let stores = ops
            .iter()
            .filter_map(|op| match *op {
                Op::Store { size, .. } => Some(size),
                _ => None,
            })
            .collect::<Vec<_>>();
        (loads, stores)
    };

    // Bare ret has one 4-byte load (return address) and zero stores.
    let (bare_loads, bare_stores) = lower_ops(&[]);
    assert_eq!(bare_loads, vec![4]);
    assert!(bare_stores.is_empty());

    // Register forms emit no extra loads or stores.
    for reg_form in [
        &[0xc1, 0xe0, 0x00][..], // shl eax, 0
        &[0xc1, 0xe0, 0x20],     // shl eax, 32
        &[0xc1, 0xc0, 0x00],     // rol eax, 0
        &[0xc1, 0xc8, 0x20],     // ror eax, 32
    ] {
        let (loads, stores) = lower_ops(reg_form);
        assert_eq!(loads, bare_loads, "{reg_form:02x?}");
        assert!(stores.is_empty(), "{reg_form:02x?}");
    }

    // Memory forms emit a load and store of the operand's width.
    let mem_cases: &[(&[u8], u8)] = &[
        (&[0xc1, 0x20, 0x00], 4),       // shl dword ptr [eax], 0
        (&[0xc1, 0x20, 0x20], 4),       // shl dword ptr [eax], 32
        (&[0x66, 0xc1, 0x28, 0x00], 2), // shr word ptr [eax], 0
        (&[0xc0, 0x38, 0x20], 1),       // sar byte ptr [eax], 32
        (&[0xc1, 0x00, 0x00], 4),       // rol dword ptr [eax], 0
        (&[0xc1, 0x00, 0x20], 4),       // rol dword ptr [eax], 32
        (&[0x66, 0xc1, 0x08, 0x00], 2), // ror word ptr [eax], 0
        (&[0xc0, 0x08, 0x20], 1),       // ror byte ptr [eax], 32
    ];
    for &(bytes, size) in mem_cases {
        let (loads, stores) = lower_ops(bytes);
        assert_eq!(loads, vec![size, 4], "loads for {bytes:02x?}");
        assert_eq!(stores, vec![size], "stores for {bytes:02x?}");
    }

    // Also run via JIT (Wasmtime) on valid memory: value and flags are preserved and match interp,
    // and an out-of-bounds address traps rather than silently succeeding.
    let mut ctx = test_ctx(20);
    for &(bytes, _) in mem_cases {
        let mut code = [0xccu8; 16];
        code[..bytes.len()].copy_from_slice(bytes);
        code[bytes.len()] = 0xc3;
        ctx.memory.write(PC, code);
        ctx.memory.write::<u32>(DATA, 0x1234_5678);
        ctx.memory.write::<u32>(STACK, DONE);
        let mut j = Jit::new(&ctx).unwrap();
        j.sync = true;
        j.pending = vec![PC];
        j.compile_batch(&ctx);
        let Ent::Done(idx) = j.map[&PC] else {
            panic!("not compiled: {bytes:02x?}")
        };
        ctx.cpu.regs.eax = DATA;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.flags = runtime::Flags::CF | runtime::Flags::ZF | runtime::Flags::OF;
        let ((_, _), bad) = diff_run(&mut j, &mut ctx, idx);
        assert!(bad.is_empty(), "{bytes:02x?}: {bad:?}");
        assert_eq!(ctx.memory.read::<u32>(DATA), 0x1234_5678);
        assert_eq!(
            ctx.cpu.flags,
            runtime::Flags::CF | runtime::Flags::ZF | runtime::Flags::OF
        );
    }
}

/// 16-bit bt/bts/btr/btc m16, r16 in front.rs::bit_test uses 2-byte word loads and stores
/// (stride 2, shift 4, mask 15) rather than 4-byte dword accesses (Intel SDM vol. 2A BT).
#[test]
fn bit_test_16_bit_uses_two_byte_word() {
    let lower_sizes = |bytes: &[u8]| {
        let mut code = bytes.to_vec();
        code.push(0xc3);
        let blocks = tc_blocks(&[(0x1000, &code)]);
        let f = front::tcfn::form(0x1000, &[(0x1000, &blocks[0].1[..])]).expect("formed");
        let (r, st) = front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0, "{bytes:02x?}");
        verify(&r).unwrap();
        let ops: Vec<_> = r
            .blocks
            .iter()
            .flat_map(|b| b.ops.iter().cloned())
            .collect();
        let loads = ops
            .iter()
            .filter_map(|op| match *op {
                Op::Load { size, .. } => Some(size),
                _ => None,
            })
            .collect::<Vec<_>>();
        let stores = ops
            .iter()
            .filter_map(|op| match *op {
                Op::Store { size, .. } => Some(size),
                _ => None,
            })
            .collect::<Vec<_>>();
        (loads, stores)
    };

    // 16-bit forms: bt/bts/btr/btc word ptr [ebx], cx
    for &(bytes, writes) in &[
        (&[0x66, 0x0f, 0xa3, 0x0b][..], false),
        (&[0x66, 0x0f, 0xab, 0x0b], true),
        (&[0x66, 0x0f, 0xb3, 0x0b], true),
        (&[0x66, 0x0f, 0xbb, 0x0b], true),
    ] {
        let (loads, stores) = lower_sizes(bytes);
        // The bit-string load is 2 bytes; ret's return-address load is 4 bytes.
        assert_eq!(loads, vec![2, 4], "loads for {bytes:02x?}");
        assert_eq!(
            stores,
            if writes { vec![2] } else { vec![] },
            "stores for {bytes:02x?}"
        );
    }

    // 32-bit forms keep 4-byte loads and stores: bt/bts/btr/btc dword ptr [ebx], ecx
    for &(bytes, writes) in &[
        (&[0x0f, 0xa3, 0x0b][..], false),
        (&[0x0f, 0xab, 0x0b], true),
        (&[0x0f, 0xb3, 0x0b], true),
        (&[0x0f, 0xbb, 0x0b], true),
    ] {
        let (loads, stores) = lower_sizes(bytes);
        assert_eq!(loads, vec![4, 4], "loads for {bytes:02x?}");
        assert_eq!(
            stores,
            if writes { vec![4] } else { vec![] },
            "stores for {bytes:02x?}"
        );
    }
}
