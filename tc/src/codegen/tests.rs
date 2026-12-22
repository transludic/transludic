//! The code generated for single instructions: decoded bytes in, Rust text out.

use super::CodeGen;
use crate::{Instr, Module, State, WindowsModule};

/// The text tc generates for the instruction in `bytes`, decoded as 32-bit code at 0x1000 in a
/// Windows module, block mode, translated with --sse.
pub(super) fn gen32(bytes: &[u8]) -> String {
    gen32_fpu(bytes, None)
}

/// gen32 with function mode's statically known x87 stack depth `depth` (None: dynamic).
pub(super) fn gen32_fpu(bytes: &[u8], depth: Option<usize>) -> String {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut cg = CodeGen::new(&state, false, false, false);
    cg.fpu_depth.set(depth);
    let iced =
        iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(iced.len(), bytes.len(), "{bytes:02x?} decodes as {iced}");
    let instr = Instr {
        ip: state.module.local_addr(0x1000),
        iced,
        hint: None,
    };
    cg.gen_instr(&instr).unwrap();
    // Drop the leading `// address instruction` comment.
    cg.buf.split_once('\n').unwrap().1.trim().to_string()
}

#[test]
fn reciprocal_approximations() {
    // rsqrtss xmm0, xmm1 / rcpss xmm2, [eax]: Intel's tables, on the low lane only.
    assert_eq!(
        gen32(&[0xf3, 0x0f, 0x52, 0xc1]),
        "ctx.cpu64.xmm[0] = set_lo32(ctx.cpu64.xmm[0], rsqrtss(ctx.cpu64.xmm[1] as u32));"
    );
    let rcp = gen32(&[0xf3, 0x0f, 0x53, 0x10]);
    assert!(
        rcp.starts_with("ctx.cpu64.xmm[2] = set_lo32(ctx.cpu64.xmm[2], rcpss(")
            && rcp.contains("read::<u32>("),
        "{rcp}"
    );
    // The packed forms: every lane.
    assert_eq!(
        gen32(&[0x0f, 0x52, 0xc1]),
        "ctx.cpu64.xmm[0] = rsqrtps(ctx.cpu64.xmm[1]);"
    );
}

#[test]
fn non_temporal_stores() {
    // movntq [eax], mm1: an 8-byte store, as movq [eax], mm1.
    assert_eq!(gen32(&[0x0f, 0xe7, 0x08]), gen32(&[0x0f, 0x7f, 0x08]));
    assert!(gen32(&[0x0f, 0xe7, 0x08]).starts_with("ctx.memory.write::<u64>("));
    // movnti [eax], ecx: a 4-byte store, as mov [eax], ecx.
    assert_eq!(gen32(&[0x0f, 0xc3, 0x08]), gen32(&[0x89, 0x08]));
    // movntps [eax], xmm1 (already there): a 16-byte store.
    assert!(gen32(&[0x0f, 0x2b, 0x08]).starts_with("ctx.memory.write::<u128>("));
}

#[test]
fn machine_status_word() {
    // smsw eax: all of CR0; smsw ax: its low word, leaving the upper half; smsw [eax]: 16 bits.
    assert_eq!(
        gen32(&[0x0f, 0x01, 0xe0]),
        gen32(&[0xb8, 0x33, 0x00, 0x01, 0x80])
    );
    let ax = gen32(&[0x66, 0x0f, 0x01, 0xe0]);
    assert_eq!(ax, "ctx.cpu.regs.set_ax(0x33u16);");
    let m = gen32(&[0x0f, 0x01, 0x20]);
    assert!(
        m.starts_with("ctx.memory.write::<u16>(") && m.contains("0x33u16"),
        "{m}"
    );
}

#[test]
fn pusha_16_bit() {
    // pushaw/popaw (66 60, 66 61) in 32-bit code: on esp.
    assert_eq!(gen32(&[0x66, 0x60]), "ctx.pushaw();");
    assert_eq!(gen32(&[0x66, 0x61]), "ctx.popaw();");
    assert_eq!(gen32(&[0x60]), "ctx.pushad();");
}

#[test]
fn fpu_state_images() {
    // fnsave [eax] / frstor [eax] / fnstenv [eax] / fldenv [eax]: runtime calls on the dynamic
    // x87 state, with the 16-bit formats under a 66 prefix.
    for (bytes, call) in [
        (&[0xdd, 0x30][..], "ctx.fnsave("),
        (&[0xdd, 0x20][..], "ctx.frstor("),
        (&[0xd9, 0x30][..], "ctx.fnstenv("),
        (&[0xd9, 0x20][..], "ctx.fldenv("),
    ] {
        let wide = gen32(bytes);
        assert!(
            wide.starts_with(call) && wide.ends_with(", true);"),
            "{wide}"
        );
        let mut short = vec![0x66];
        short.extend(bytes);
        let short = gen32(&short);
        assert!(
            short.starts_with(call) && short.ends_with(", false);"),
            "{short}"
        );
    }
}

#[test]
fn fcmovcc() {
    // fcmovb st, st(1) / fcmovnu st, st(2): ST(0) takes ST(i) when the integer-flag condition
    // holds, with no stack effect.
    let b = gen32(&[0xda, 0xc1]);
    assert!(
        b.starts_with("if ctx.cpu.flags.contains(Flags::CF) {") && !b.contains("pop"),
        "{b}"
    );
    let nu = gen32(&[0xdb, 0xda]);
    assert!(
        nu.starts_with("if !ctx.cpu.flags.contains(Flags::PF) {"),
        "{nu}"
    );
    // fcmovnbe st, st(1) in a statically mapped function at depth 2: f0 takes f1's value.
    let nbe = gen32_fpu(&[0xdb, 0xd1], Some(2));
    assert!(
        nbe.starts_with(
            "if !(ctx.cpu.flags.contains(Flags::CF) || ctx.cpu.flags.contains(Flags::ZF)) {"
        ),
        "{nbe}"
    );
}

#[test]
fn fxsave_fxrstor() {
    let save = gen32(&[0x0f, 0xae, 0x00]);
    assert!(save.starts_with("ctx.fxsave("), "{save}");
    let restore = gen32(&[0x0f, 0xae, 0x08]);
    assert!(restore.starts_with("ctx.fxrstor("), "{restore}");
}

#[test]
fn fpu_state_images_with_a_static_stack() {
    // In a statically mapped function: the condition codes (a local there) and the mapped
    // values go to ctx and back.
    let save = gen32_fpu(&[0xdd, 0x30], Some(0));
    let lines: Vec<&str> = save.lines().map(str::trim).collect();
    assert_eq!(lines[0], "{ let fpu = &mut ctx.cpu.fpu; fpu.cc = fcc; }");
    assert!(lines[2].starts_with("ctx.fnsave("), "{save}");
    assert_eq!(lines[3], "fcc = { let fpu = &ctx.cpu.fpu; fpu.cc };");
    // fnstenv at depth 2 (_adj_fprem): both values to ctx, and back.
    let env = gen32_fpu(&[0xd9, 0x34, 0x24], Some(2));
    assert!(
        env.contains("ctx.cpu.fpu.push(f0); ctx.cpu.fpu.push(f1);"),
        "{env}"
    );
    assert!(
        env.contains("f1 = ctx.cpu.fpu.get(0); ctx.cpu.fpu.pop(); f0 = ctx.cpu.fpu.get(0);"),
        "{env}"
    );
    // A restore checks it brought back the plan's depth.
    let restore = gen32_fpu(&[0xd9, 0x24, 0x24], Some(2));
    assert!(
        restore.contains("if ctx.cpu.fpu.st_top != 6 { fpu_image_depth(); }"),
        "{restore}"
    );
    assert!(!gen32(&[0xdd, 0x20]).contains("fcc"));
}

/// The text tc generates for `bytes` decoded as 16-bit real-mode code in a DOS module.
fn gen16_dos(bytes: &[u8]) -> String {
    let state = State {
        module: Module::DOS(crate::DOSModule::default()),
        ..Default::default()
    };
    let mut cg = CodeGen::new(&state, false, false, false);
    let iced =
        iced_x86::Decoder::with_ip(16, bytes, 0x100, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(iced.len(), bytes.len(), "{bytes:02x?} decodes as {iced}");
    let instr = Instr {
        ip: state.module.local_addr(0x100),
        iced,
        hint: None,
    };
    cg.gen_instr(&instr).unwrap();
    cg.buf.split_once('\n').unwrap().1.trim().to_string()
}

/// smsw reports protected mode (PE) to Windows programs, and real mode (PE clear) to DOS ones.
#[test]
fn smsw_pe_by_mode() {
    // smsw ax
    let win = gen32(&[0x66, 0x0f, 0x01, 0xe0]);
    assert!(win.contains("0x33u16"), "{win}");
    let dos = gen16_dos(&[0x0f, 0x01, 0xe0]);
    assert!(dos.contains("0x32u16"), "{dos}");
}

/// Coverage builds: a block that loops on itself (emitted as a Rust `loop`) marks coverage, and
/// so counts down the bots' preemption budget (runtime::cov_tick), on every iteration, not once
/// before the loop: a spin on one block must still be preempted.
#[test]
fn coverage_mark_inside_a_self_loop() {
    use crate::{Block, BlockType};
    use std::collections::HashMap;
    // 0x1000: inc eax; cmp eax, ecx; jne 0x1000 / 0x1005: ret
    let code = [0x40u8, 0x39, 0xc8, 0x75, 0xfb, 0xc3];
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let decode = |state: &State, at: usize, len: usize| -> Vec<Instr> {
        iced_x86::Decoder::with_ip(
            32,
            &code[at..at + len],
            0x1000 + at as u64,
            iced_x86::DecoderOptions::NONE,
        )
        .into_iter()
        .map(|iced| Instr {
            ip: state.module.local_addr(iced.ip32()),
            iced,
            hint: None,
        })
        .collect()
    };
    let loop_block = decode(&state, 0, 5);
    let ret_block = decode(&state, 5, 1);
    for (addr, instrs) in [(0x1000, loop_block), (0x1005, ret_block)] {
        state.blocks.insert(
            addr,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    let mut part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    // The dispatcher form (`match pc`), where a self-looping block is a `loop` of its own: a
    // chunk of a split function keeps it (structure.rs's labeled loops already mark inside).
    part.split.insert(0x1000, 0x1000);
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.coverage = Some(super::coverage::Coverage::new(
        part.owner.keys().copied(),
        &state.blocks,
    ));
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    let text = &cg.buf;
    let block = &text[text.find("0x1000 => {").expect(text)..];
    let mark = block.find("cv(").expect(text);
    let lp = block.find("loop {").expect(text);
    assert!(
        lp < mark,
        "the coverage mark is outside the block's loop:\n{text}"
    );
}

/// LOOP counts in the address size's register (Intel SDM vol. 2A, LOOP/LOOPcc): `addr16 loop`
/// in 32-bit code decrements CX alone, keeping ECX's high word, in both forms tc generates
/// (function mode's condition, block mode's Context::loop16); plain `loop` decrements ECX.
/// RollerCoaster Tycoon 2's `mov cx, 7; addr16 loop` (deusex-web issue 1915).
#[test]
fn addr16_loop_counts_in_cx() {
    use crate::{Block, BlockType};
    use std::collections::HashMap;
    // 0x1000: inc eax; [67] loop 0x1000 / ret
    let func = |code: &[u8]| -> String {
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        let n = code.len() - 1;
        for (at, len) in [(0, n), (n, 1)] {
            let instrs = iced_x86::Decoder::with_ip(
                32,
                &code[at..at + len],
                0x1000 + at as u64,
                iced_x86::DecoderOptions::NONE,
            )
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
            state.blocks.insert(
                0x1000 + at as u32,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            );
        }
        let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
        let mut cg = CodeGen::new(&state, false, true, false);
        let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
        cg.gen_function(f, &part, &state.blocks, &HashMap::new());
        cg.buf
    };
    let t = func(&[0x40, 0x67, 0xe2, 0xfc, 0xc3]);
    assert!(
        t.contains("let n = (regs.ecx as u16).wrapping_sub(1);")
            && t.contains("regs.ecx = (regs.ecx & 0xffff_0000) | n as u32; n != 0"),
        "{t}"
    );
    assert!(!t.contains("regs.ecx = regs.ecx.wrapping_sub(1)"), "{t}");
    let t = func(&[0x40, 0xe2, 0xfd, 0xc3]);
    assert!(
        t.contains("regs.ecx = regs.ecx.wrapping_sub(1); regs.ecx != 0"),
        "{t}"
    );
    // Block mode: the loop's own instruction.
    assert!(
        gen32(&[0x67, 0xe2, 0xfc]).contains("ctx.loop16("),
        "{}",
        gen32(&[0x67, 0xe2, 0xfc])
    );
    assert!(gen32(&[0x67, 0xe0, 0xfc]).contains("ctx.loopne16("));
    assert!(gen32(&[0xe2, 0xfd]).contains("ctx.loop32("));
}

#[test]
fn funcs_map() {
    // One function of two blocks: `xor eax, eax; call $+5` and `ret 8`. The map gives its
    // extent, the bytes its ret pops and that it calls.
    use crate::{Block, BlockType, IP};
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let block = |addr: u32, bytes: &[u8]| {
        let instrs =
            iced_x86::Decoder::with_ip(32, bytes, addr as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: IP::Flat(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        Block {
            name: None,
            ty: BlockType::Instrs(instrs),
        }
    };
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let mut blocks = HashMap::new();
    blocks.insert(
        0x1000,
        block(0x1000, &[0x31, 0xc0, 0xe8, 0x00, 0x00, 0x00, 0x00]),
    );
    blocks.insert(0x1007, block(0x1007, &[0xc2, 0x08, 0x00]));
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        funcs: vec![super::func::Func {
            entry: 0x1000,
            blocks: BTreeSet::from([0x1000, 0x1007]),
        }],
        owner: BTreeMap::from([(0x1000, 0x1000), (0x1007, 0x1000)]),
        emitted_blocks: 2,
        split: HashMap::new(),
    };
    let dir = std::env::temp_dir().join(format!("tc-funcs-map-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    super::func::write_funcs_map(dir.to_str().unwrap(), &part, &blocks, &HashMap::new()).unwrap();
    let text = std::fs::read_to_string(dir.join("funcs.map")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        text,
        "# theseus funcs map 1\nS 1\nF 0x1000 0x1000 8 0 1 2\nb 0x1000 0x1007\nb 0x1007 0x100a\n"
    );
}

#[test]
fn fnstsw_top_with_static_stack() {
    // fnstsw ax with the x87 stack in locals (depth 1): TOP is ctx's entry top less the depth,
    // not 0 (a real x87 with one value pushed on an empty stack reads TOP = 7).
    let s = gen32_fpu(&[0xdf, 0xe0], Some(1));
    assert!(
        s.contains("ctx.cpu.fpu.cc") && s.contains("wrapping_sub(1)") && s.contains("<< 11"),
        "{s}"
    );
    // Dynamic stack: the runtime's status word, which includes TOP.
    assert!(gen32_fpu(&[0xdf, 0xe0], None).contains("ctx.cpu.fpu.status()"));
}

/// The text tc generates for the instruction in `bytes`, decoded as 16-bit real-mode code at
/// 0823:0100h in a DOS (MZ/COM) module.
pub(super) fn gen16(bytes: &[u8]) -> String {
    let state = State {
        module: Module::DOS(crate::DOSModule {
            is_com: true,
            psp_segment: 0x813,
            load_segment: 0x823,
            stack_segment: 0x823,
            stack_pointer: 0xfffe,
            entry_point: 0x100,
            code_memory: 0..0x10000,
        }),
        ..Default::default()
    };
    let mut cg = CodeGen::new(&state, false, false, false);
    let iced =
        iced_x86::Decoder::with_ip(16, bytes, 0x100, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(iced.len(), bytes.len(), "{bytes:02x?} decodes as {iced}");
    let instr = Instr {
        ip: state.module.local_addr(0x100),
        iced,
        hint: None,
    };
    cg.gen_instr(&instr).unwrap();
    cg.buf.split_once('\n').unwrap().1.trim().to_string()
}

/// Port I/O in real-mode code: byte forms call dos::in_/out, word forms (`in ax,dx`, `out
/// dx,ax`, `out 40h,ax`) dos::in16/out16 (each takes and returns the whole word; a byte call
/// would not compile).
#[test]
fn real_mode_port_io_sizes() {
    let in8 = gen16(&[0xec]); // in al,dx
    assert!(
        in8.contains("dos::in_(ctx, ") && !in8.contains("in16"),
        "{in8}"
    );
    let in16 = gen16(&[0xed]); // in ax,dx
    assert!(in16.contains("dos::in16(ctx, "), "{in16}");
    assert!(in16.contains("set_ax(input)"), "{in16}");
    let out8 = gen16(&[0xee]); // out dx,al
    assert!(
        out8.starts_with("::dos::out(ctx, ") && out8.contains("get_al()"),
        "{out8}"
    );
    let out16 = gen16(&[0xef]); // out dx,ax
    assert!(
        out16.starts_with("::dos::out16(ctx, ") && out16.contains("get_ax()"),
        "{out16}"
    );
    let out16i = gen16(&[0xe7, 0x40]); // out 40h,ax
    assert_eq!(out16i, "::dos::out16(ctx, 0x40u16, ctx.cpu.regs.get_ax());");
    let in8i = gen16(&[0xe4, 0x60]); // in al,60h
    assert!(in8i.contains("dos::in_(ctx, 0x60"), "{in8i}");
}

/// gen_instr_caught's result for the 32-bit instruction in `bytes` (as gen32).
fn caught32(bytes: &[u8]) -> Result<(), String> {
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut cg = CodeGen::new(&state, false, false, false);
    let iced =
        iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode();
    let instr = Instr {
        ip: state.module.local_addr(0x1000),
        iced,
        hint: None,
    };
    let r = cg.gen_instr_caught(&instr);
    assert_eq!(cg.gaps, r.is_err() as usize);
    r
}

#[test]
fn translation_gaps() {
    // jmp fword ptr [eax]: a far indirect jump, which the generators don't handle. A gap
    // naming the instruction and its operand, not a panic that stops the translation.
    let e = caught32(&[0xff, 0x28]).unwrap_err();
    assert!(e.contains("jmp") && e.contains("SegPtr32"), "{e}");
    // 16-bit addressing in 32-bit code (data decoded as code): gen_instr's own error.
    let e = caught32(&[0x67, 0x8b, 0x00]).unwrap_err();
    assert!(e.contains("16-bit addressing"), "{e}");
    // A supported instruction: no gap.
    caught32(&[0x8b, 0x00]).unwrap();
}

/// The interrupt flag in real-mode code (issue 497): cli/sti set runtime::dos's IF, which
/// hardware interrupt delivery reads (Intel SDM CLI/STI); pushf/pushfd push it as bit 9 and
/// popf/popfd restore it, so `pushf; cli; ...; popf` sections hold off the program's own IRQ
/// handlers as on the CPU.
#[test]
fn real_mode_interrupt_flag() {
    let cli = gen16(&[0xfa]);
    assert!(cli.contains("runtime::dos::set_if_at(false, "), "{cli}");
    let sti = gen16(&[0xfb]);
    assert!(sti.contains("runtime::dos::set_if(true)"), "{sti}");
    let pushf = gen16(&[0x9c]);
    assert!(
        pushf.contains("push16") && pushf.contains("runtime::dos::if_bit()"),
        "{pushf}"
    );
    let popf = gen16(&[0x9d]);
    assert!(
        popf.contains("pop16") && popf.contains("set_if_at(popped_flags & 0x200 != 0"),
        "{popf}"
    );
    let pushfd = gen16(&[0x66, 0x9c]);
    assert!(pushfd.contains("runtime::dos::if_bit()"), "{pushfd}");
    let popfd = gen16(&[0x66, 0x9d]);
    assert!(
        popfd.contains("set_if_at(popped_flags & 0x200 != 0"),
        "{popfd}"
    );
}

/// Blocks of 32-bit code, one per (address, bytes), decoded at their addresses.
pub(super) fn blocks32(code: &[(u32, &[u8])]) -> std::collections::HashMap<u32, crate::Block> {
    code.iter()
        .map(|&(addr, bytes)| {
            let instrs =
                iced_x86::Decoder::with_ip(32, bytes, addr as u64, iced_x86::DecoderOptions::NONE)
                    .into_iter()
                    .map(|iced| Instr {
                        ip: crate::IP::Flat(iced.ip32()),
                        iced,
                        hint: None,
                    })
                    .collect();
            (
                addr,
                crate::Block {
                    name: None,
                    ty: crate::BlockType::Instrs(instrs),
                },
            )
        })
        .collect()
}

#[test]
fn cold_functions_closure() {
    // 0x1000 (the module entry): call 0x1010; ret. 0x1010, 0x1020, 0x1030: ret. 0x1040: a
    // chunk split from 0x1020. Kept: 0x1030 only.
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0x0b, 0x00, 0x00, 0x00, 0xc3]),
        (0x1010, &[0xc3]),
        (0x1020, &[0xc3]),
        (0x1030, &[0xc3]),
        (0x1040, &[0xc3]),
    ]);
    let entries = [0x1000, 0x1010, 0x1020, 0x1030, 0x1040];
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        funcs: entries
            .iter()
            .map(|&e| super::func::Func {
                entry: e,
                blocks: BTreeSet::from([e]),
            })
            .collect(),
        owner: entries.iter().map(|&e| (e, e)).collect::<BTreeMap<_, _>>(),
        emitted_blocks: entries.len(),
        split: HashMap::from([(0x1040, 0x1020)]),
    };
    let cold = |keep: &[u32]| {
        let keep: HashSet<u32> = keep.iter().copied().collect();
        super::func::cold_functions(&part, &blocks, &HashMap::new(), &keep, 0x1000)
            .into_iter()
            .collect::<Vec<_>>()
    };
    // The entry and what it calls stay hot, as does the kept function; the unreached function
    // and its chunk are cold together.
    assert_eq!(cold(&[0x1030]), vec![0x1020, 0x1040]);
    // Keeping a chunk keeps the function it belongs to.
    assert_eq!(cold(&[0x1040]), vec![0x1030]);
    // A guarded call site's targets count as named (guards.rs): 0x1000's call guards 0x1030.
    let guards = HashMap::from([(0x1000, vec![0x1030])]);
    let keep = HashSet::new();
    let c: Vec<u32> = super::func::cold_functions(&part, &blocks, &guards, &keep, 0x1000)
        .into_iter()
        .collect();
    assert_eq!(c, vec![0x1020, 0x1040]);
    // A thunk (a lone jmp) is never cold, its target as cold as before: 0x1050 jumps to 0x1020.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0x0b, 0x00, 0x00, 0x00, 0xc3]),
        (0x1010, &[0xc3]),
        (0x1020, &[0xc3]),
        (0x1030, &[0xc3]),
        (0x1040, &[0xc3]),
        (0x1050, &[0xeb, 0xce]),
    ]);
    let mut part = part;
    part.funcs.push(super::func::Func {
        entry: 0x1050,
        blocks: BTreeSet::from([0x1050]),
    });
    part.owner.insert(0x1050, 0x1050);
    let c: Vec<u32> = super::func::cold_functions(&part, &blocks, &HashMap::new(), &keep, 0x1000)
        .into_iter()
        .collect();
    assert_eq!(c, vec![0x1020, 0x1030, 0x1040]);
}

/// gen_init of a layout DLL whose image is one header page and one section at 0x10000.
pub(super) fn gen_init_dll(tls: bool) -> (String, Option<Vec<u8>>) {
    use crate::memory::Memory;
    let base = 0x10000u32;
    let mut mem = Memory::default();
    mem.reserve("dll header".into(), base, 0x1000);
    mem.reserve("dll .text".into(), base + 0x1000, 0x1000);
    mem.write(base + 0x3c, 0x80u32);
    mem.write(base + 0x80, 0x4550u32);
    if tls {
        mem.write(base + 0x80 + 24 + 96 + 9 * 8, base + 0x1800);
    }
    mem.write_bytes(base + 0x1000, &[0xc3, 0x90, 0x90]);
    let module = |stem: &str, base: u32| crate::layout::LayoutModule {
        file: format!("{stem}.dll"),
        win_path: format!("C:\\{stem}.dll"),
        stem: stem.into(),
        base,
        size: 0x2000,
        exports: Default::default(),
        ordinals: Default::default(),
        imports: Vec::new(),
        smc: false,
    };
    let layout = crate::layout::Layout {
        modules: vec![module("exe", 0x400000), module("dll", base)],
        bits: 32,
        builtins: Default::default(),
        layer: Default::default(),
    };
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: base,
            is_dll: true,
            ..Default::default()
        }),
        mem,
        layout: Some((layout, 1)),
        ..Default::default()
    };
    // One directory per call: several tests run gen_init_dll in parallel threads of one process
    // (split_image_init, init_text(false/true)), and a shared name let one remove another's files.
    static CALL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = CALL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tc-split-image-{}-{tls}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cg = CodeGen::new(&state, false, false, false);
    cg.gen_init(dir.to_str().unwrap()).unwrap();
    let img = std::fs::read(dir.join("data/split.img")).ok();
    std::fs::remove_dir_all(&dir).unwrap();
    (cg.buf.clone(), img)
}

#[test]
fn split_image_init() {
    let (text, img) = gen_init_dll(false);
    // Each copy happens only without the feature; with it, the sections are registered for
    // the loader, and their bytes are data/split.img in the same order.
    assert_eq!(
        text.matches("#[cfg(not(feature = \"split_image\"))]")
            .count(),
        2,
        "{text}"
    );
    assert!(
        text.contains(
            "#[cfg(feature = \"split_image\")]\nruntime::split_image(0x10000, &[(0x10000, 0x1000),(0x11000, 0x1000),]);"
        ),
        "{text}"
    );
    let img = img.expect("data/split.img");
    assert_eq!(img.len(), 0x2000);
    assert_eq!(&img[0x80..0x84], b"PE\0\0");
    assert_eq!(&img[0x1000..0x1003], &[0xc3, 0x90, 0x90]);
    // A DLL with a TLS directory can't be split: the feature is a compile error, and the
    // copies are unconditional.
    let (text, img) = gen_init_dll(true);
    assert!(img.is_none());
    assert!(!text.contains("not(feature = \"split_image\")"), "{text}");
    assert!(
        text.contains("compile_error!(\"split_image: this DLL has a TLS directory"),
        "{text}"
    );
}

#[test]
fn ir_split_chunks() {
    // 0x1000 split into chunks 0x1000 (blocks 0x1000, 0x1010) and 0x1020 (0x1020, 0x1030);
    // 0x1040 a whole function. A chunk's IR leaves for its siblings' blocks (tcir.rs
    // chunk_siblings), and its wrapper enters with the whole function's entry, where alone the
    // flags start empty.
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
        funcs,
        owner,
        emitted_blocks: 5,
        split: HashMap::from([(0x1000, 0x1000), (0x1020, 0x1000)]),
    };
    let sib = |e| super::tcir::chunk_siblings(e, &part);
    assert_eq!(sib(0x1000), Some(HashSet::from([0x1020, 0x1030])));
    assert_eq!(sib(0x1020), Some(HashSet::from([0x1000, 0x1010])));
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
                    state: [0; ir::NP],
                })),
            ],
        }],
        ..Default::default()
    };
    // 0x1003 is a rewritten site (Rust mode checks its bytes and interprets others).
    let sites = std::collections::HashSet::from([0x1003]);
    let check = |kind: u32, pc: u32| super::tcir::interp_exit(&region(kind, pc), &code, &sites);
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
