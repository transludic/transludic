//! tc IR mode (2421): chunk splitting, the allowlist, interpreter exits and patched operands.

use super::CodeGen;
use crate::{Module, State, WindowsModule};

#[test]
fn ir_compact_switch() {
    use super::func::partition_selected;
    use crate::{Block, BlockType, Instr};
    use std::collections::HashMap;

    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    const START: u32 = 0x1000;
    let block = |pc: u32, bytes: &[u8]| {
        let insns = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        Block {
            name: None,
            ty: BlockType::Instrs(insns),
        }
    };
    let table = |count: u32, body: &[u8]| {
        let targets = (1..=count).map(|i| START + i * 16).collect::<Vec<_>>();
        let mut blocks = HashMap::from([(START, block(START, &[0xff, 0x24, 0x85, 0, 0, 1, 0]))]);
        for &pc in &targets {
            blocks.insert(pc, block(pc, body));
        }
        (blocks, HashMap::from([(START, targets)]))
    };
    let (mut blocks, targets) = table(512, &[0xc3]);
    let plan = |blocks: &_, skip, limit| {
        partition_selected(
            blocks,
            &targets,
            START,
            &[],
            |pc| pc != skip,
            |_| false,
            limit,
        )
    };
    let p = plan(&blocks, 0, None);
    assert!(p.split.is_empty());
    assert_eq!(p.funcs.len(), 1);
    assert_eq!(p.owner.len(), 513);
    assert!(!plan(&blocks, START + 16, None).split.is_empty());
    assert!(!plan(&blocks, 0, Some(500)).split.is_empty());
    // Jump from the last arm back to the switch: retain the trampoline
    // on this cycle. The same jump to a terminating arm is harmless.
    let last = START + 512 * 16;
    for target in [START, START + 16] {
        let mut jump = vec![0xe9];
        jump.extend(target.wrapping_sub(last + 5).to_le_bytes());
        blocks.insert(last, block(last, &jump));
        assert_eq!(plan(&blocks, 0, None).split.is_empty(), target != START);
    }
    for (n, body) in [
        (768, &[0xc3][..]),
        (512, &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0xc3][..]),
    ] {
        let (blocks, targets) = table(n, body);
        let p = partition_selected(&blocks, &targets, START, &[], |_| true, |_| false, None);
        assert!(!p.split.is_empty());
    }
}

#[test]
fn ir_split_chunks() {
    // 0x1000 split into chunks 0x1000 (blocks 0x1000, 0x1010) and 0x1020 (0x1020, 0x1030);
    // 0x1040 a whole function. A chunk's IR leaves for its siblings' blocks (tcir.rs
    // chunk_siblings), and its wrapper enters with the whole function's entry, where alone the
    // flags start empty.
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let func = |e: u32, b: &[u32]| super::func::Func {
        entry: e,
        blocks: b.iter().copied().collect::<BTreeSet<_>>(),
    };
    let funcs = vec![
        func(0x1000, &[0x1000, 0x1010]),
        func(0x1020, &[0x1020, 0x1030]),
        func(0x1040, &[0x1040]),
    ];
    let mut owner = BTreeMap::new();
    for f in &funcs {
        owner.extend(f.blocks.iter().map(|&b| (b, f.entry)));
    }
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        funcs,
        owner,
        emitted_blocks: 5,
        split: HashMap::from([(0x1000, 0x1000), (0x1020, 0x1000)]),
    };
    // Each sibling block with the chunk it is in, and the whole function's entry.
    let sib = |e| super::tcir::chunk_siblings(e, &part);
    assert_eq!(
        sib(0x1000),
        Some((HashMap::from([(0x1020, 0x1020), (0x1030, 0x1020)]), 0x1000))
    );
    assert_eq!(
        sib(0x1020),
        Some((HashMap::from([(0x1000, 0x1000), (0x1010, 0x1000)]), 0x1000))
    );
    assert_eq!(sib(0x1040), None);
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let wrapper = |f: &super::func::Func, leaf| {
        let mut cg = CodeGen::new(&state, false, false, false);
        cg.gen_ir_wrapper(f, &part, leaf);
        cg.buf
    };
    let w = wrapper(&part.funcs[1], true);
    assert!(
        w.contains("runtime::tcir::enter(ctx, entry, 0x1000, t_1020)"),
        "{w}"
    );
    let w = wrapper(&part.funcs[2], false);
    assert!(
        w.contains("runtime::tcir::enter(ctx, entry, 0x1040, t_1040)"),
        "{w}"
    );
    let w = wrapper(&part.funcs[2], true);
    assert!(
        w.contains("runtime::tcir::call_leaf(ctx, entry, 0x1040, t_1040)"),
        "{w}"
    );
}

#[test]
fn ir_tc_allowlist() {
    // Every mnemonic the front end's shared gate (front::supported) admits, over the one-byte,
    // 0f, 0f 38 and 0f 3a maps with no, 66, f2, f3 and 9b (wait) prefixes, every ModRM byte and
    // immediates/displacements of 0, 1 and all ones: tc lowers it only with a tc-mode test
    // (tcir::tc_supported) or refuses it (tcir::JIT_ONLY); none may be neither, so a JIT
    // lowering added later can't reach tc untested (issue 2592). JIT_ONLY lists only admitted
    // mnemonics, none of them in tc_supported.
    use super::tcir::{JIT_ONLY, tc_supported};
    use iced_x86::{Decoder, DecoderOptions, Mnemonic};
    use std::collections::BTreeSet;
    let mut admitted: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<Mnemonic> = BTreeSet::new();
    let mut bytes = Vec::with_capacity(20);
    for pre in [&[][..], &[0x66], &[0xf2], &[0xf3], &[0x9b]] {
        for map in [&[][..], &[0x0f], &[0x0f, 0x38], &[0x0f, 0x3a]] {
            for op in 0..=255u8 {
                for modrm in 0..=255u8 {
                    for fill in [0x00u8, 0x01, 0xff] {
                        bytes.clear();
                        bytes.extend_from_slice(pre);
                        bytes.extend_from_slice(map);
                        bytes.extend_from_slice(&[op, modrm]);
                        bytes.extend_from_slice(&[fill; 12]);
                        let i = Decoder::with_ip(32, &bytes, 0x1000, DecoderOptions::NONE).decode();
                        if i.is_invalid() || !crate::front::supported(&i) {
                            continue;
                        }
                        let m = i.mnemonic();
                        seen.insert(m);
                        if !tc_supported(m) && !JIT_ONLY.contains(&m) {
                            admitted.insert(format!("{m:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        admitted.is_empty(),
        "front::supported() admits these, with no tc-mode test (tcir::tc_supported) and not \
         listed as JIT only (tcir::JIT_ONLY): {admitted:?}"
    );
    let stale: Vec<_> = JIT_ONLY.iter().filter(|m| !seen.contains(m)).collect();
    assert!(
        stale.is_empty(),
        "JIT_ONLY entries front::supported() never admits: {stale:?}"
    );
    let both: Vec<_> = JIT_ONLY.iter().filter(|&&m| tc_supported(m)).collect();
    assert!(both.is_empty(), "both tc-tested and JIT only: {both:?}");
}

#[test]
fn ir_interp_exit() {
    // 0x1000: add eax, 1 / 0x1003: add eax, 2 / 0x1006: ret, and 0x1010: int3. An IR exit for
    // the interpreter into the middle of a block, any EXIT_GAP (traps leave with EXIT_TRAP) or
    // an EXIT_TRAP anywhere but a trap, is one Rust mode doesn't have (tcir.rs interp_exit: such
    // a function stays Rust); a block start, code outside the function or a trap's is not.
    use crate::ir;
    use iced_x86::{Decoder, DecoderOptions, Mnemonic};
    let dec = |at: u32, bytes: &[u8]| {
        let mut d = Decoder::with_ip(32, bytes, at as u64, DecoderOptions::NONE);
        let mut v = Vec::new();
        while d.can_decode() {
            v.push(d.decode());
        }
        v
    };
    let code = vec![
        (
            0x1000,
            dec(0x1000, &[0x83, 0xc0, 0x01, 0x83, 0xc0, 0x02, 0xc3]),
        ),
        (0x1010, dec(0x1010, &[0xcc])),
    ];
    let region = |kind: u32, pc: u32| ir::Region {
        pc: 0x1000,
        blocks: vec![ir::Block {
            pc: 0x1000,
            ops: vec![
                ir::Op::Const(pc),
                ir::Op::Br(ir::Target::Out(ir::Exit {
                    kind,
                    at: pc,
                    count: 0,
                    pc: 0,
                    frame: 0,
                    next: 0,
                    flags: u32::MAX,
                    incomplete: false,
                    state: [0; ir::NP],
                })),
            ],
        }],
        ..Default::default()
    };
    // 0x1003 is a rewritten site (Rust mode checks its bytes and interprets others).
    let sites = std::collections::HashSet::from([0x1003]);
    let step = |kind: u32, pc: u32, stepped: &[u32]| {
        let stepped = stepped.iter().copied().collect();
        super::tcir::interp_exit(&region(kind, pc), &code, &sites, &stepped)
    };
    let check = |kind: u32, pc: u32| step(kind, pc, &[]);
    assert_eq!(check(ir::EXIT_NEXT, 0x1003), Some((0x1003, Mnemonic::Add)));
    assert_eq!(check(ir::EXIT_JUMP, 0x1006), Some((0x1006, Mnemonic::Ret)));
    assert_eq!(check(ir::EXIT_GAP, 0x1003), Some((0x1003, Mnemonic::Add)));
    assert_eq!(check(ir::EXIT_GAP, 0x1010), Some((0x1010, Mnemonic::Int3)));
    assert_eq!(check(ir::EXIT_TRAP, 0x1003), Some((0x1003, Mnemonic::Add)));
    assert_eq!(check(ir::EXIT_GUARD, 0x1003), None);
    assert_eq!(check(ir::EXIT_GUARD, 0x1000), Some((0x1000, Mnemonic::Add)));
    assert_eq!(check(ir::EXIT_NEXT, 0x1000), None);
    assert_eq!(check(ir::EXIT_NEXT, 0x2000), None);
    assert_eq!(check(ir::EXIT_TRAP, 0x1010), None);
    assert_eq!(check(ir::EXIT_RET, 0x1003), None);
    // 0x1003 left to an interpreter step: only the exit made for it is allowed there.
    assert_eq!(step(ir::EXIT_TRAP, 0x1003, &[0x1003]), None);
    assert_eq!(
        step(ir::EXIT_TRAP, 0x1000, &[0x1003]),
        Some((0x1000, Mnemonic::Add))
    );
    assert_eq!(
        step(ir::EXIT_NEXT, 0x1003, &[0x1003]),
        Some((0x1003, Mnemonic::Add))
    );
}

#[test]
fn ir_patched_operands() {
    // In a writable range (a writable section's code, or detect_smc's patched instructions),
    // Rust mode reads displacements and immediates from the code bytes at run time
    // (smc_offsets), so the IR loads them too (front::Formed::with_patched): 0x1800 `shl eax,
    // 1; add eax, [ebx+10h]; ret` loads its count at 0x1802 and its displacement at 0x1805,
    // and outside the range bakes both; 0x1820 `rol eax, 1` (c1 c0 01) its count at 0x1822.
    use crate::{Block, BlockType, Instr, ir};
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let code: [(u32, &[u8]); 2] = [
        (0x1800, &[0xc1, 0xe0, 0x01, 0x03, 0x43, 0x10, 0xc3]),
        (0x1820, &[0xc1, 0xc0, 0x01, 0xc3]),
    ];
    let lower = |writable: Vec<std::ops::Range<u32>>, entry: u32| {
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                writable,
                ..Default::default()
            }),
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x1000, 0x1000);
        let mut blocks = HashMap::new();
        for (at, bytes) in code {
            state.mem.write_bytes(at, bytes);
            let instrs: Vec<Instr> =
                iced_x86::Decoder::with_ip(32, bytes, at as u64, iced_x86::DecoderOptions::NONE)
                    .into_iter()
                    .map(|iced| Instr {
                        ip: state.module.local_addr(iced.ip32()),
                        iced,
                        hint: None,
                    })
                    .collect();
            blocks.insert(
                at,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            );
        }
        let part = super::func::Partition {
            jump_targets: HashMap::new(),
            incomplete_jumps: Default::default(),
            funcs: vec![super::func::Func {
                entry,
                blocks: BTreeSet::from([entry]),
            }],
            owner: BTreeMap::from([(entry, entry)]),
            emitted_blocks: 1,
            split: HashMap::new(),
        };
        let cg = CodeGen::new(&state, false, false, false);
        cg.try_ir(&part.funcs[0], &part, &blocks)
    };
    // The region's loads from constant addresses: (address, size).
    let loads = |r: &ir::Region| {
        let mut v = Vec::new();
        for b in &r.blocks {
            for op in &b.ops {
                if let ir::Op::Load { size, addr, .. } = op
                    && let Some(ir::Op::Const(a)) = b.ops.get(*addr as usize)
                {
                    v.push((*a, *size));
                }
            }
        }
        v.sort();
        v
    };
    let r = lower(Vec::from_iter(Some(0x1800..0x1830)), 0x1800).expect("lowered");
    assert_eq!(loads(&r), vec![(0x1802, 1), (0x1805, 1)]);
    let r = lower(Vec::new(), 0x1800).expect("lowered");
    assert_eq!(loads(&r), vec![]);
    let r = lower(Vec::from_iter(Some(0x1800..0x1830)), 0x1820).expect("lowered");
    assert_eq!(loads(&r), vec![(0x1822, 1)]);
    let r = lower(Vec::new(), 0x1820).expect("lowered");
    assert_eq!(loads(&r), vec![]);
}

/// Exercise the plan produced by tc, including a call whose two results
/// cannot be inferred from the caller's first x87 instruction.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[test]
fn ir_x87_plain() {
    use super::func::{ir_depths, partition_selected, ret_depths};
    use crate::{BlockType, ir, llvm};
    use std::{collections::HashMap, fs, process::Command};
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("x87 execution requires clang");
        return;
    }
    let code: &[(u32, &[u8])] = &[
        (0x1000, &[0xd9, 0xe8, 0xd9, 0xe8, 0xc3]), // fld1 twice
        (0x1100, &[0xe8, 0xfb, 0xfe, 0xff, 0xff]), // call 1000
        (0x1105, &[0xde, 0xc1, 0xc3]),             // faddp
        (0x1200, &[0xd9, 0xee, 0xb9, 3, 0, 0, 0]), // fldz, mov ecx,3
        (0x1207, &[0xd9, 0xe8, 0xde, 0xc1, 0x49, 0x75, 0xf9]), // add 1, dec ecx, jnz
        (0x120e, &[0xc3]),
        (0x1300, &[0xdd, 0x18, 0xc3]), // fstp [eax] requires an incoming value
        (0x1400, &[0xdd, 0x00, 0xd9, 0x68, 8, 0xd9, 0xfc, 0xc3]), // fld, fldcw, frndint
        (0x1500, &[0xdd, 0x00, 0xd9, 0x68, 8, 0xdf, 0x78, 16, 0xc3]), // fistp i64
        (0x1600, &[0xdd, 0x00, 0xd9, 0xe4, 0xdf, 0xe0, 0xc3]), // ftst, fnstsw ax
        (0x1700, &[0xd9, 0xe8, 0xdd, 0x00, 0xdb, 0xf1, 0xc3]), // fcomi st(1)
        (0x1800, &[0xd9, 0xe8, 0xd8, 0xc1, 0xc3]), // fadd st(1) reads below plan
        (0x1900, &[0xdd, 0x00, 0xdd, 0x58, 8, 0xc3]), // fld/fstp m64
        (0x1a00, &[0xd9, 0xe8, 0xe8, 0xf9, 5, 0, 0, 0xd8, 0xc0, 0xc3]), // fld1, builtin, fadd st0
        (0x1b00, &[0xd9, 0xe8, 0xcc]), // fld1, int3
        (0x1c00, &[0xd9, 0xe8, 0x01, 0xc8, 0xc3]), // fld1, add eax, ecx, ret
        (0x1d00, &[0xa2, 3, 0x1c, 0, 0, 0xc3]), // write the add's ModRM
    ];
    let mut state = super::tests_smc::state(code[0].1, &code[1..]);
    let Module::Windows(module) = &mut state.module else {
        unreachable!()
    };
    module.flat_dos = false;
    let BlockType::Instrs(body) = &mut state.blocks.get_mut(&0x1a00).unwrap().ty else {
        unreachable!()
    };
    body[1].hint = Some("_CIsin".into());
    let entries = code
        .iter()
        .map(|&(pc, _)| pc)
        .filter(|pc| pc % 256 == 0)
        .collect::<Vec<_>>();
    let part = partition_selected(
        &state.blocks,
        &HashMap::new(),
        0x1100,
        &entries,
        |_| true,
        |_| false,
        None,
    );
    let ret = ret_depths(&part, &state.blocks);
    assert_eq!(ret[&0x1000], 2);
    let cg = CodeGen::new(&state, false, false, false);
    let mut regions = Vec::new();
    let mut depths = HashMap::new();
    for f in &part.funcs {
        let r = cg.try_ir(f, &part, &state.blocks).unwrap();
        if let Some(d) = ir_depths(f, &part, &state.blocks, &ret, r.blocks.iter().map(|b| b.pc)) {
            depths.insert(r.pc, d);
        }
        regions.push(r);
    }
    assert_eq!(depths[&0x1100][&0x1105], 2);
    assert_eq!(depths[&0x1200][&0x1207], 1);
    assert!(!depths.contains_key(&0x1300));
    let mut plan = llvm::Indirect::default();
    plan.depths = Some(&depths);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let dir = std::env::temp_dir().join(format!("tc-x87-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut cmd = Command::new("clang");
    cmd.current_dir(&dir)
        .args(["-O2", "-Wno-override-module", "-o", "run", "main.c"]);
    for (name, kind) in [
        ("RET", ir::EXIT_RET),
        ("UNWIND", ir::EXIT_UNWIND),
        ("GUARD", ir::EXIT_GUARD),
    ] {
        cmd.arg(format!("-D{name}=((uint64_t){kind}<<32)"));
    }
    for r in &regions {
        let ll = llvm::module_tc_linked(r, &by_pc, &|_| None, &plan).0;
        assert_eq!(
            ll.contains("%f0 = alloca double"),
            !matches!(r.pc, 0x1300 | 0x1800 | 0x1d00),
            "{:x}",
            r.pc
        );
        assert!(!ll.contains("_windows") && !ll.contains("@tcir_x87_nan"));
        let file = format!("{:x}.ll", r.pc);
        fs::write(dir.join(&file), ll).unwrap();
        cmd.arg(file);
    }
    fs::write(
        dir.join("main.c"),
        r#"
#include <assert.h>
#include <stdint.h>
#include <math.h>
typedef struct { uint32_t r[14]; double st[8]; uintptr_t top; uint16_t cc,cw; } Cpu;
typedef uint64_t Fn(Cpu*,void*,uint32_t);
extern Fn t_1000,t_1100,t_1200,t_1300,t_1400,t_1500,t_1600,t_1700,t_1800,t_1900,t_1a00,t_1b00,t_1c00;
void tcir_spin(void) {}
uint32_t tcir_safepoint_requests;
void tcir_safepoint(void) {}
double tcir_x87(int op,int cw,double a,double b) {
    assert(op==6);
    switch((cw>>10)&3) {case 1:return floor(a);case 2:return ceil(a);case 3:return trunc(a);default:return nearbyint(a);}
}
int64_t tcir_fist(int width,int cw,double a) {return tcir_x87(6,cw,a,0);}
static union { double d[1024]; uint64_t u[1024]; uint16_t w[4096]; } mem;
static int unwind;
uint32_t tcir_dispatch(Cpu *c,uint32_t pc) {
    if(pc==0x2000) {
        assert(c->top==7 && c->st[7]==1);
        c->st[7]=4;
        c->r[6]+=4;
        return 0x1a07;
    }
    assert(pc==0x1000 && c->top==8);
    if (unwind) { c->st[7]=-7; c->top=7; return 0x9876; }
    return t_1000(c,&mem,pc);
}
uint64_t tcir_trap(Cpu *c,uint32_t pc) {
    assert(pc==0x1b02 && c->top==7 && c->st[7]==1);
    c->st[7]=12;
    return RET|0x7b;
}
static Cpu run(Fn *f,int pc,int depth) {
    Cpu c={.top=8-depth,.cw=0x37f};
    c.r[6]=256;
    c.st[7]=6;
    c.st[6]=5;
    mem.u[32]=123;
    uint64_t result=f(&c,&mem,pc);
    assert(result==(unwind ? UNWIND|0x9876 : RET|0x7b));
    return c;
}
int main(void) {
    Cpu c=run(t_1100,0x1100,0);
    assert(c.top==7 && c.st[7]==2);
    c=run(t_1100,0x1105,2);
    assert(c.top==7 && c.st[7]==11);
    unwind=1;
    c=run(t_1100,0x1100,0);
    assert(c.top==7 && c.st[7]==-7);
    unwind=0;
    c=run(t_1200,0x1200,0);
    assert(c.top==7 && c.st[7]==3);
    c=run(t_1300,0x1300,1);
    assert(c.top==8 && mem.d[0]==6);
    c=run(t_1800,0x1800,1);
    assert(c.top==6 && c.st[6]==7);
    c=run(t_1a00,0x1a00,0);
    assert(c.top==7 && c.st[7]==8);
    c=run(t_1b00,0x1b00,0);
    assert(c.top==7 && c.st[7]==12);
    c=(Cpu){.top=8,.cw=0x37f};
    assert(t_1c00(&c,&mem,0x1c00)==(GUARD|0x1c02));
    assert(c.top==7 && c.st[7]==1);
    mem.d[0]=-2.75;
    for(int mode=1;mode<=3;mode++) {
        mem.w[4]=0x37f|(mode<<10);
        c=run(t_1400,0x1400,0);
        assert(c.st[7]==(mode==1?-3:-2) && c.cw==mem.w[4]);
        c=run(t_1500,0x1500,0);
        assert(c.top==8 && (int64_t)mem.u[2]==(mode==1?-3:-2));
    }
    mem.d[0]=NAN;
    c=run(t_1600,0x1600,0);
    assert((c.r[0]&0x7d00)==0x7d00);
    c=run(t_1700,0x1700,0);
    assert((c.r[13]&0x45)==0x45);
    mem.u[0]=0x7ff0000000000007ULL;
    run(t_1900,0x1900,0);
    assert(isnan(mem.d[1]));
}
"#,
    )
    .unwrap();
    assert!(cmd.arg("-lm").status().unwrap().success());
    assert!(Command::new(dir.join("run")).status().unwrap().success());
    fs::remove_dir_all(dir).unwrap();
}

/// On x86-64 register-form modules, per-function `t_X`, `f_X`, and `tcc_X` wrappers are omitted
/// for lowered functions in favor of one `@tcir_enter` + `@tcir_bodies_<first>` table, while
/// mixed Rust-mode callees, portable `.ll` (ARM64), `.ll-wasm32`, and flat DOS keep their
/// wrappers intact.
#[test]
fn shared_entry_omits_x86_64_wrappers_and_keeps_mixed_and_wasm() {
    use crate::{Block, BlockType, IP, Instr};
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    let make_block = |pc: u32, bytes: &[u8]| {
        let insns = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: IP::Flat(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        Block {
            name: None,
            ty: BlockType::Instrs(insns),
        }
    };
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1000,
            code_memory: 0x1000..0x3000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    // 0x1000 (lowered): calls 0x1010 (lowered) and 0x1020 (left in Rust mode), then ret.
    // 0x1010 (lowered): inc eax; ret.
    // 0x1020 (Rust mode): dec eax; ret.
    let c1000: &[u8] = &[
        0xe8, 0x0b, 0x00, 0x00, 0x00, // call 0x1010
        0xe8, 0x16, 0x00, 0x00, 0x00, // call 0x1020
        0xc3, // ret
    ];
    let c1010: &[u8] = &[0x40, 0xc3];
    let c1020: &[u8] = &[0x48, 0xc3];
    for (pc, bytes) in [(0x1000, c1000), (0x1010, c1010), (0x1020, c1020)] {
        state.mem.write_bytes(pc, bytes);
        state.blocks.insert(pc, make_block(pc, bytes));
    }
    let funcs = vec![
        super::func::Func {
            entry: 0x1000,
            blocks: BTreeSet::from([0x1000]),
        },
        super::func::Func {
            entry: 0x1010,
            blocks: BTreeSet::from([0x1010]),
        },
        super::func::Func {
            entry: 0x1020,
            blocks: BTreeSet::from([0x1020]),
        },
    ];
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        owner: BTreeMap::from([(0x1000, 0x1000), (0x1010, 0x1010), (0x1020, 0x1020)]),
        funcs,
        emitted_blocks: 3,
        split: HashMap::new(),
    };
    let dir = std::env::temp_dir().join(format!("tc-shared-entry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut cg = CodeGen::new(&state, false, true, false);
    let mut ir = super::tcir::Ir::default();
    for f in &part.funcs[..2] {
        let r = cg.try_ir(f, &part, &state.blocks).unwrap();
        cg.ir_lowered.insert(f.entry);
        cg.gen_ir_wrapper(f, &part, crate::llvm::tc_return_leaf(&r));
        ir.lowered.push((f.entry, r.blocks.len(), 1));
        ir.regions.push(r);
    }
    cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None)
        .unwrap();

    // x86-64 `.ll-x86_64` and ARM64 `.ll-aarch64`: no per-function `t_X` wrappers; first module
    // carries `@tcir_enter` and `@tcir_bodies_1000`; bodies use `hidden` visibility for PIC
    // PC-relative offsets. ARM64 omits COMDATs for Mach-O compatibility.
    let x64_0 = std::fs::read_to_string(dir.join("ir/t_1000.ll-x86_64")).unwrap();
    let x64_1 = std::fs::read_to_string(dir.join("ir/t_1010.ll-x86_64")).unwrap();
    assert!(!x64_0.contains("@t_1000("), "{x64_0}");
    assert!(!x64_1.contains("@t_1010("), "{x64_1}");
    assert!(x64_0.contains("define hidden x86_regcallcc"), "{x64_0}");
    assert!(
        x64_0.contains("define weak_odr i64 @tcir_enter("),
        "{x64_0}"
    );
    assert!(
        x64_0.contains("@tcir_bodies_1000 = dso_local constant [2 x i32]"),
        "{x64_0}"
    );
    assert!(!x64_1.contains("@tcir_enter"), "{x64_1}");

    let arm_0 = std::fs::read_to_string(dir.join("ir/t_1000.ll-aarch64")).unwrap();
    let arm_1 = std::fs::read_to_string(dir.join("ir/t_1010.ll-aarch64")).unwrap();
    assert!(!arm_0.contains("@t_1000("), "{arm_0}");
    assert!(!arm_1.contains("@t_1010("), "{arm_1}");
    assert!(arm_0.contains("define hidden preserve_nonecc"), "{arm_0}");
    assert!(
        arm_0.contains("define weak_odr i64 @tcir_enter("),
        "{arm_0}"
    );
    assert!(
        arm_0.contains("@tcir_bodies_1000 = dso_local constant [2 x i32]"),
        "{arm_0}"
    );
    assert!(
        !arm_0.contains("comdat"),
        "Mach-O rejects COMDATs:\n{arm_0}"
    );
    assert!(!arm_1.contains("@tcir_enter"), "{arm_1}");

    // Portable `.ll` and `.ll-wasm32` keep `t_X` wrappers intact.
    let port_0 = std::fs::read_to_string(dir.join("ir/t_1000.ll")).unwrap();
    let wasm_0 = std::fs::read_to_string(dir.join("ir/t_1000.ll-wasm32")).unwrap();
    assert!(port_0.contains("define dso_local i64 @t_1000("), "{port_0}");
    assert!(wasm_0.contains("define dso_local i64 @t_1000("), "{wasm_0}");

    // Generated Rust: lowered `f_1000`/`f_1010` and `tcc_1010` are gated out on x86-64/ARM64
    // unless `TCIR_CHECKED_DEPTH=1` (`cfg(tcir_checked_depth)`) selects portable `.ll`, while
    // mixed Rust-mode callee `tcc_1020` stays unconditional.
    let non_native = "#[cfg(any(not(any(target_arch = \"x86_64\", target_arch = \"aarch64\")), tcir_checked_depth))]\n";
    assert!(
        cg.buf.contains(&format!("{non_native}pub fn f_1000(")),
        "{}",
        cg.buf
    );
    assert!(
        cg.buf.contains(&format!(
            "{non_native}#[unsafe(no_mangle)] pub extern \"C-unwind\" fn tcc_1010("
        )),
        "{}",
        cg.buf
    );
    assert!(
        !cg.buf.contains(&format!(
            "{non_native}#[unsafe(no_mangle)] pub extern \"C-unwind\" fn tcc_1020("
        )),
        "{}",
        cg.buf
    );
    assert!(
        cg.buf
            .contains("#[unsafe(no_mangle)] pub extern \"C-unwind\" fn tcc_1020("),
        "{}",
        cg.buf
    );
    let ir_funcs = cg.ir_funcs_native.expect("native FUNCS generated");
    assert!(
        ir_funcs.contains("static tcir_bodies_1000: [i32; 2]"),
        "{ir_funcs}"
    );
    assert!(
        ir_funcs.contains("static FNS: [FuncFn; 1] = [f_1020]"),
        "{ir_funcs}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// H365: `direct_ret_pops` must sign-extend `OpKind::Immediate8to32` (`add esp, -8; add esp, 8;
/// ret` has net pop `0`, not `256` from unsigned `immediate32()`).
#[test]
fn h365_direct_ret_pops_negative_imm8() {
    use super::func;
    use crate::{Block, BlockType, IP, Instr};
    use std::collections::HashMap;

    // 83 C4 F8 = add esp, -8; 83 C4 08 = add esp, 8; C3 = ret
    let bytes = &[0x83u8, 0xc4, 0xf8, 0x83, 0xc4, 0x08, 0xc3];
    let insns = iced_x86::Decoder::with_ip(32, bytes, 0x1000, 0)
        .into_iter()
        .map(|iced| Instr {
            ip: IP::Flat(iced.ip32()),
            iced,
            hint: None,
        })
        .collect();
    let blocks = HashMap::from([(
        0x1000,
        Block {
            name: None,
            ty: BlockType::Instrs(insns),
        },
    )]);
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let pops = func::direct_ret_pops(&part, &blocks, |_| false);
    assert_eq!(
        pops.get(&0x1000).copied(),
        Some(0),
        "H365: add esp, -8 + add esp, 8 must yield net pop 0, got {pops:?}"
    );
}

/// H389 / H434: verify through `CodeGen::finish_ir` that `finish_ir` merges `marks.bodies.ret_pop`
/// with `Indirect::new`'s `plan.bodies.ret_pop` instead of overwriting it (H351).
#[test]
fn h389_marks_bodies_merge_preserves_indirect_ret_pop() {
    use crate::{Block, BlockType, IP, Instr};
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    // 0x1000: stdcall helper `ret 8` (`C2 08 00`) — `Indirect::new` records `ret_pop[0x1000] = 8`.
    // 0x1010: `push 1; push 2; call 0x1000; push 0x1000; ret` — requires `ret_pop[0x1000] == 8`
    //         in `plan.bodies` so `intra_frame_ret_blocks_with` emits `@tcir_ret_jump` for 0x1010.
    let helper_bytes: &[u8] = &[0xc2, 0x08, 0x00];
    let caller_bytes: &[u8] = &[
        0x6a, 0x01, // push 1
        0x6a, 0x02, // push 2
        0xe8, 0xe7, 0xff, 0xff,
        0xff, // call 0x1000 (from 0x1014 -> next 0x1019; 0x1000-0x1019 = -0x19)
        0x68, 0x00, 0x10, 0x00, 0x00, // push 0x1000
        0xc3, // ret
    ];
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1010,
            code_memory: 0x1000..0x2000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    state.mem.write_bytes(0x1000, helper_bytes);
    state.mem.write_bytes(0x1010, caller_bytes);
    let make_block = |pc: u32, bytes: &[u8]| {
        let insns: Vec<_> = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: IP::Flat(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        Block {
            name: None,
            ty: BlockType::Instrs(insns),
        }
    };
    state
        .blocks
        .insert(0x1000, make_block(0x1000, helper_bytes));
    state
        .blocks
        .insert(0x1010, make_block(0x1010, &caller_bytes[..9]));
    state
        .blocks
        .insert(0x1019, make_block(0x1019, &caller_bytes[9..]));
    let funcs = vec![
        super::func::Func {
            entry: 0x1000,
            blocks: BTreeSet::from([0x1000]),
        },
        super::func::Func {
            entry: 0x1010,
            blocks: BTreeSet::from([0x1010, 0x1019]),
        },
    ];
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        owner: BTreeMap::from([(0x1000, 0x1000), (0x1010, 0x1010), (0x1019, 0x1010)]),
        funcs,
        emitted_blocks: 3,
        split: HashMap::new(),
    };
    let dir = std::env::temp_dir().join(format!("tc-h389-merge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut cg = CodeGen::new(&state, false, true, false);
    let mut ir = super::tcir::Ir::default();
    for f in &part.funcs {
        let r = cg.try_ir(f, &part, &state.blocks).unwrap();
        cg.ir_lowered.insert(f.entry);
        cg.gen_ir_wrapper(f, &part, crate::llvm::tc_return_leaf(&r));
        ir.lowered.push((f.entry, r.blocks.len(), 1));
        ir.regions.push(r);
    }
    // Provide `returns_flags` whose `marks.bodies.ret_pop` is empty: `finish_ir` must merge with
    // `Indirect::new`'s `ret_pop[0x1000] = 8` rather than overwriting `plan.bodies`.
    cg.returns_flags = Some(super::callflags::Marks::default());
    cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None)
        .unwrap();

    let x64_caller = std::fs::read_to_string(dir.join("ir/t_1010.ll-x86_64")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        x64_caller.contains("@tcir_ret_jump("),
        "H351/H389/H434: finish_ir must preserve Indirect::new's ret_pop[0x1000]=8 when merging marks.bodies:\n{x64_caller}"
    );
}
