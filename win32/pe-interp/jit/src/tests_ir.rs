//! Each IR op through both back ends: the region verifies, its wasm validates, and its LLVM IR
//! compiles through rustc's own opt and llc (rustup's llvm-tools; skipped with a note when the
//! toolchain doesn't have them). Nothing runs: these keep wasm-only assumptions out of the IR.

use crate::ir::*;
use crate::{front, llvm, wasm};

fn tool(name: &str) -> Option<std::path::PathBuf> {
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

fn llc(ll: &str, name: &str) {
    let (Some(opt), Some(llc)) = (tool("opt"), tool("llc")) else {
        eprintln!("{name}: no llvm-tools in the toolchain; LLVM check skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("theseus-jit-ir-{}-{name}", std::process::id()));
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

fn both(r: &Region, name: &str) {
    verify(r).unwrap_or_else(|e| panic!("{name}: {e}"));
    for log_stores in [false, true] {
        let bytes = wasm::emit_module(
            &[r],
            &wasm::Options {
                guest_off: 0,
                shared: false,
                log_stores,
                poll: 4,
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
fn one(body: impl FnOnce(&mut Vec<Op>) -> V, slots: u32) -> Region {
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
        state,
    })));
    Region {
        pc: 0x1000,
        blocks: vec![Block { pc: 0x1000, ops }],
        slots,
        frames: vec![vec![]],
        entries: Vec::new(),
    }
}

fn push(ops: &mut Vec<Op>, op: Op) -> V {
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
                state: p,
            },
            cont,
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
fn tc_blocks(blocks: &[(u32, &[u8])]) -> Vec<(u32, Vec<iced_x86::Instruction>)> {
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
/// control flow it has no block end for, rejects the function.
#[test]
fn tc_function_rejects() {
    let bsf = tc_blocks(&[(0x1000, &[0x0f, 0xbc, 0xd8, 0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        bsf.iter().map(|(p, v)| (*p, &v[..])).collect();
    let e = front::tcfn::form(0x1000, &refs).err().expect("rejected");
    assert_eq!(
        (e.at, e.mnemonic, e.why),
        (0x1000, iced_x86::Mnemonic::Bsf, "unsupported")
    );
    let lp = tc_blocks(&[(0x1000, &[0xe2, 0xfe]), (0x1002, &[0xc3])]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> = lp.iter().map(|(p, v)| (*p, &v[..])).collect();
    let e = front::tcfn::form(0x1000, &refs).err().expect("rejected");
    assert_eq!(
        (e.mnemonic, e.why),
        (iced_x86::Mnemonic::Loop, "control flow")
    );
}

/// A tc function with x87 and one with SSE (llvm.rs vec_copy): their state is in locals
/// (`%vs`, `%vst`), copied in from the runtime at entry and after the call, out before the call
/// and the exit; xmm through `@tcir_xmm_off`.
///   x87: 0x1000: fld dword [ebx] / fadd dword [ebx+4] / fstp dword [ebx+8] / call 0x1020
///        0x100c: fld dword [ebx] / fstp dword [ebx+12] / ret
///   SSE: 0x1000: movss xmm0, [ebx] / addss xmm0, xmm1 / movss [ebx+4], xmm0 / ret
#[test]
fn tc_function_vec() {
    let resolve = |t: u32| (t == 0x1020).then(|| "tcc_1020".to_string());
    let x87 = tc_blocks(&[
        (
            0x1000,
            &[
                0xd9, 0x03, 0xd8, 0x43, 0x04, 0xd9, 0x5b, 0x08, 0xe8, 0x13, 0, 0, 0,
            ],
        ),
        (0x100d, &[0xd9, 0x03, 0xd9, 0x5b, 0x0c, 0xc3]),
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
    assert!(ll.contains("%vst = alloca [64 x i8]"), "{ll}");
    assert!(!ll.contains("tcir_xmm_off"), "{ll}");
    // st[0..8] copied in at entry, out before the call and the exit, in after the call: 4 x 8.
    assert!(ll.matches("load i64, ptr %").count() >= 16, "{ll}");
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
