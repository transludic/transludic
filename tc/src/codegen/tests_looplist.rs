//! ir/loops.txt (looplist.rs; deusex-web issue 3037): what ends a loop that gets no barrier, and
//! a loop of the lowered code that tc's own list of the function's loops lacks.

use super::CodeGen;
use super::func;
use super::looplist::{self, Exit};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule, ir};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A Win32 module with `code`'s bytes, and tc's blocks as given (each decoded from its address
/// to its end, so they may overlap).
fn program(code: &[(u32, Vec<u8>)], blocks: &[(u32, u32)]) -> (State, HashMap<u32, Block>) {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    for (at, bytes) in code {
        state.mem.write_bytes(*at, bytes);
    }
    let mut v = HashMap::new();
    for &(at, end) in blocks {
        let (start, bytes) = code
            .iter()
            .find(|(a, b)| (*a..*a + b.len() as u32).contains(&at))
            .unwrap();
        let bytes = &bytes[(at - start) as usize..(end - start) as usize];
        let is: Vec<Instr> =
            iced_x86::Decoder::with_ip(32, bytes, at as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        assert_eq!(is.last().unwrap().iced.next_ip32(), end);
        let ty = BlockType::Instrs(is);
        v.insert(at, Block { name: None, ty });
    }
    (state, v)
}

/// The exit kind of the loop that is one block at 0x1000 with a `ret` after it.
fn one(code: &[u8]) -> (Exit, bool) {
    let end = 0x1000 + code.len() as u32;
    let mut bytes = code.to_vec();
    bytes.push(0xc3);
    let (_, blocks) = program(&[(0x1000, bytes)], &[(0x1000, end), (end, end + 1)]);
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let steps = looplist::Steps::new(&part.funcs[0], &part, &blocks);
    looplist::exit(&steps, 0x1000, &[0x1000])
}

#[test]
fn what_ends_a_loop() {
    // mov [esi],ecx; add esi,4; dec ecx; jnz
    let r = one(&[0x89, 0x0e, 0x83, 0xc6, 0x04, 0x49, 0x75, 0xf8]);
    assert_eq!(r, (Exit::Count, false));
    // mov al,[ecx]; inc ecx; test al,al; jnz (strlen: the walking pointer)
    let r = one(&[0x8a, 0x01, 0x41, 0x84, 0xc0, 0x75, 0xf9]);
    assert_eq!(r, (Exit::Count, true));
    // dec dword [ebp-4]; jnz (a counter in the frame)
    let r = one(&[0xff, 0x4d, 0xfc, 0x75, 0xfb]);
    assert_eq!(r, (Exit::Count, true));
    // mov eax,[ebp-4]; add eax,1; mov [ebp-4],eax; cmp eax,10; jne (the same, unoptimised)
    let r = one(&[
        0x8b, 0x45, 0xfc, 0x83, 0xc0, 0x01, 0x89, 0x45, 0xfc, 0x83, 0xf8, 0x0a, 0x75, 0xf2,
    ]);
    assert_eq!(r, (Exit::Count, true));
    // mov eax,[eax]; test eax,eax; jnz (a list)
    let r = one(&[0x8b, 0x00, 0x85, 0xc0, 0x75, 0xfa]);
    assert_eq!(r, (Exit::Chase, true));
    // cmp dword [ecx],0; je (a wait)
    let r = one(&[0x83, 0x39, 0x00, 0x74, 0xfb]);
    assert_eq!(r, (Exit::Wait, true));
    // mov [esi],ecx; add esi,4; mov eax,[edi]; and eax,1; jz: the loop steps esi, and no exit
    // looks at it (a wait that also works)
    let r = one(&[
        0x89, 0x0e, 0x83, 0xc6, 0x04, 0x8b, 0x07, 0x83, 0xe0, 0x01, 0x74, 0xf4,
    ]);
    assert_eq!(r, (Exit::Wait, true));
    // mov eax,[ebp-4]; test eax,eax; jz: a slot the loop never writes
    let r = one(&[0x8b, 0x45, 0xfc, 0x85, 0xc0, 0x74, 0xf9]);
    assert_eq!(r, (Exit::Wait, true));
    // dec dword [esp+4]; jnz: the loop's own stack slot
    let r = one(&[0xff, 0x4c, 0x24, 0x04, 0x75, 0xfa]);
    assert_eq!(r, (Exit::Count, false));
    // mov al,[ebp]; add ebp,1; test al,al; jnz: ebp as a pointer
    let r = one(&[0x8a, 0x45, 0x00, 0x83, 0xc5, 0x01, 0x84, 0xc0, 0x75, 0xf6]);
    assert_eq!(r, (Exit::Count, true));
    // fld [edx]; add eax,4; cmp eax,ecx; fstp [eax-4]; jnz: x87 code between test and jump
    let r = one(&[
        0xd9, 0x02, 0x83, 0xc0, 0x04, 0x3b, 0xc1, 0xd9, 0x58, 0xfc, 0x75, 0xf4,
    ]);
    assert_eq!(r, (Exit::Count, false));
    // add dword [edx],1; mov ecx,[edx]; cmp byte [ecx],0x20; je: the pointer is in memory
    let r = one(&[0x83, 0x02, 0x01, 0x8b, 0x0a, 0x80, 0x39, 0x20, 0x74, 0xf6]);
    assert_eq!(r, (Exit::Count, true));
    // and dword [edx],-2; test byte [edx],2; jnz: a store that leads nowhere
    let r = one(&[0x83, 0x22, 0xfe, 0xf6, 0x02, 0x02, 0x75, 0xf8]);
    assert_eq!(r, (Exit::Wait, true));
    // mov eax,1; xchg [ecx],eax; test eax,eax; jnz: a spin lock
    let r = one(&[0xb8, 0x01, 0, 0, 0, 0x87, 0x01, 0x85, 0xc0, 0x75, 0xf5]);
    assert_eq!(r, (Exit::Wait, true));
    // lock dec dword [ecx]; jnz
    let r = one(&[0xf0, 0xff, 0x09, 0x75, 0xfb]);
    assert_eq!(r, (Exit::Wait, true));
    // test ecx,ecx; jz: nothing another thread could change
    let r = one(&[0x85, 0xc9, 0x74, 0xfc]);
    assert_eq!(r, (Exit::Calc, false));
}

/// An outer loop from 0x1000 with an inner one entered at its test, as compilers write `while`:
/// 0x1000: mov esi,edx; jmp 0x1005. 0x1004: inc esi. 0x1005: cmp byte [esi],0x20; je 0x1004.
/// 0x100a: dec ecx; jne 0x1000. 0x100d: ret.
#[test]
fn a_loop_entered_at_its_test() {
    let code = vec![
        0x89, 0xd6, 0xeb, 0x01, 0x46, 0x80, 0x3e, 0x20, 0x74, 0xfa, 0x49, 0x75, 0xf3, 0xc3,
    ];
    let at = [0x1000, 0x1004, 0x1005, 0x100a, 0x100d, 0x100e];
    let ends: Vec<(u32, u32)> = at.windows(2).map(|w| (w[0], w[1])).collect();
    let (_, blocks) = program(&[(0x1000, code)], &ends);
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let steps = looplist::Steps::new(&part.funcs[0], &part, &blocks);
    let r = looplist::exit(&steps, 0x1004, &[0x1005]);
    assert_eq!(r, (Exit::Count, true));
    let r = looplist::exit(&steps, 0x1000, &[0x100a]);
    assert_eq!(r, (Exit::Count, true));
}

/// 0x1000: cmp dword [edi],0; je 0x1008. 0x1005: dec ecx; je 0x100a. 0x1008: jmp 0x1000.
/// The only exit is the counter's, and the loop goes round without it as long as [edi] is 0.
#[test]
fn an_exit_that_a_way_round_misses() {
    let code = vec![
        0x83, 0x3f, 0x00, 0x74, 0x03, 0x49, 0x74, 0x02, 0xeb, 0xf6, 0xc3,
    ];
    let at = [0x1000, 0x1005, 0x1008, 0x100a, 0x100b];
    let ends: Vec<(u32, u32)> = at.windows(2).map(|w| (w[0], w[1])).collect();
    let (_, blocks) = program(&[(0x1000, code)], &ends);
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let steps = looplist::Steps::new(&part.funcs[0], &part, &blocks);
    let r = looplist::exit(&steps, 0x1000, &[0x1008]);
    assert_eq!(r, (Exit::Wait, true));
}

/// Issue 3037. The bytes (x86 encodings):
///   0x1000: b8 40 90 90 90   mov eax, 0x90909040   (0x1001: inc eax; nop; nop; nop)
///   0x1005: e8 f6 0f 00 00   call 0x2000
///   0x100a: 85 c0            test eax, eax
///   0x100c: 75 fc            jne 0x100a
///   0x100e: c3               ret
///   0x1100: e8 07 ff ff ff   call 0x100c
///   0x1105: c3               ret
///   0x2000: c3               ret
/// 0x1000's block runs on after the call to its jne: when tc found 0x100a it split the block
/// decoded from the false entry 0x1001 instead. 0x100a's own block ends at 0x100c, which another
/// function calls, so it is no block of 0x1000's function.
pub(super) fn hidden_loop() -> (State, HashMap<u32, Block>) {
    let code = vec![
        0xb8, 0x40, 0x90, 0x90, 0x90, 0xe8, 0xf6, 0x0f, 0, 0, 0x85, 0xc0, 0x75, 0xfc, 0xc3,
    ];
    let caller = vec![0xe8, 0x07, 0xff, 0xff, 0xff, 0xc3];
    program(
        &[(0x1000, code), (0x1100, caller), (0x2000, vec![0xc3])],
        &[
            (0x1000, 0x100e),
            (0x1001, 0x100a),
            (0x100a, 0x100c),
            (0x100c, 0x100e),
            (0x100e, 0x100f),
            (0x1100, 0x1105),
            (0x1105, 0x1106),
            (0x2000, 0x2001),
        ],
    )
}

#[test]
fn a_loop_behind_a_call_in_a_block_is_judged() {
    let (state, blocks) = hidden_loop();
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    assert_eq!(f.blocks, BTreeSet::from([0x1000, 0x100a, 0x100e]));
    let head = HashSet::from([0x100a]);
    assert_eq!(func::loop_heads(f, &part, &blocks), head);
    // Neither the call before it nor what follows is in the loop: a spin, that hands over.
    let turns = func::spin_heads(&state.module, f, &part, &blocks);
    assert_eq!(turns, HashMap::from([(0x100a, false)]));
    super::LOOP_BARRIER_TEST.set(Some(true));
    let r = CodeGen::new(&state, false, true, false).try_ir(f, &part, &blocks);
    super::LOOP_BARRIER_TEST.set(None);
    let r = r.unwrap();
    // The lowered loop has both at its head.
    let ops = &r.blocks.iter().find(|b| b.pc == 0x100a).unwrap().ops;
    assert!(ops.iter().any(|op| matches!(op, ir::Op::Barrier)));
    assert!(ops.iter().any(|op| matches!(op, ir::Op::Spin(false))));
    let loops = func::loops(&state.module, f, &part, &blocks);
    let line = looplist::line(f, &part, &blocks, &loops, &r, &state.module);
    assert_eq!(line, "1000 0:1000 1:100a:bar-spin+turn:100a 2:100e\n");
    if let Some(dir) = std::env::var_os("TC_LOOPLIST_DUMP") {
        let dir = std::path::Path::new(&dir).join("ir");
        std::fs::create_dir_all(&dir).unwrap();
        let ll = crate::llvm::module_tc(&[&r], &|_| None);
        std::fs::write(dir.join("t_1000.ll"), ll).unwrap();
        std::fs::write(dir.join("loops.txt"), &line).unwrap();
        std::fs::write(dir.join("lowered.txt"), "1000 3 0\n").unwrap();
    }
}

/// R23: short-count `rep movs` / `rep stos` element loops (`End::RepLoop`) are marked `:rep-short`
/// in `loops.txt` (not `!pc>pc`), and every entry edge into a `rep_loops` block is guarded by
/// `ecx <= REP_INLINE` so a count above `REP_INLINE` can never enter the loop.
#[test]
fn rep_bulk_short_loops_are_marked_rep_short_and_bounded() {
    let forms: &[(&str, &[u8])] = &[
        ("rep movsb", &[0xf3, 0xa4]),
        ("rep movsd", &[0xf3, 0xa5]),
        ("rep stosb", &[0xf3, 0xaa]),
        ("rep stosd", &[0xf3, 0xab]),
        ("rep stosw (66)", &[0x66, 0xf3, 0xab]),
    ];
    for &(name, rep) in forms {
        // Mid-block rep: `xor eax, eax; <rep>; ret`
        let mut code = vec![0x31, 0xc0];
        let rep_pc = 0x1000 + code.len() as u32;
        code.extend_from_slice(rep);
        let end = 0x1000 + code.len() as u32;
        code.push(0xc3);
        let (state, blocks) = program(&[(0x1000, code)], &[(0x1000, end + 1)]);
        let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
        let f = &part.funcs[0];
        super::LOOP_BARRIER_TEST.set(Some(true));
        let r = CodeGen::new(&state, false, true, false)
            .try_ir(f, &part, &blocks)
            .unwrap();
        super::LOOP_BARRIER_TEST.set(None);
        assert_eq!(r.rep_loops.len(), 1, "{name}: expected one End::RepLoop");
        let lp = r.rep_loops[0];
        assert_eq!(r.blocks[lp as usize].pc, rep_pc, "{name}");

        // Structural bound check: every edge from another block into `lp` must be guarded by
        // `Bin::LeU(_, Const(REP_INLINE))`, so counts above `REP_INLINE` take `Op::RepStr`.
        let mut entries = 0usize;
        for (bi, b) in r.blocks.iter().enumerate() {
            if bi == lp as usize {
                continue;
            }
            for op in &b.ops {
                match op {
                    ir::Op::Br(ir::Target::Block(e)) if e.to == lp => {
                        panic!("{name}: unguarded branch into End::RepLoop b{lp} from b{bi}");
                    }
                    ir::Op::BrIf(cond, ir::Target::Block(e)) if e.to == lp => {
                        entries += 1;
                        let ir::Op::Bin(ir::Bin::LeU, _, rhs) = b.ops[*cond as usize] else {
                            panic!(
                                "{name}: End::RepLoop entry guard must be Bin::LeU, got {:?}",
                                b.ops[*cond as usize]
                            );
                        };
                        assert_eq!(
                            b.ops[rhs as usize],
                            ir::Op::Const(crate::front::REP_INLINE),
                            "{name}: End::RepLoop entry guard must compare against REP_INLINE"
                        );
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(entries, 1, "{name}: expected one guarded entry into b{lp}");

        let loops = func::loops(&state.module, f, &part, &blocks);
        let line = looplist::line(f, &part, &blocks, &loops, &r, &state.module);
        assert!(
            !line.contains('!'),
            "{name}: unexpected unseen edge in loops.txt: {line}"
        );
        assert!(
            line.contains(&format!(" {lp}:{rep_pc:x}:rep-short")),
            "{name}: missing :rep-short in loops.txt: {line}"
        );
    }

    // Outer barred loop whose head starts directly with `rep stosd`:
    //   0x1000: rep stosd
    //   0x1002: cmp dword ptr [ebx], 0
    //   0x1005: je 0x1000
    //   0x1007: ret
    let code = vec![0xf3, 0xab, 0x83, 0x3b, 0x00, 0x74, 0xf9, 0xc3];
    let (state, blocks) = program(&[(0x1000, code)], &[(0x1000, 0x1007), (0x1007, 0x1008)]);
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let f = &part.funcs[0];
    super::LOOP_BARRIER_TEST.set(Some(true));
    let r = CodeGen::new(&state, false, true, false)
        .try_ir(f, &part, &blocks)
        .unwrap();
    super::LOOP_BARRIER_TEST.set(None);
    assert_eq!(r.rep_loops.len(), 1);
    let lp = r.rep_loops[0];
    let loops = func::loops(&state.module, f, &part, &blocks);
    let line = looplist::line(f, &part, &blocks, &loops, &r, &state.module);
    assert!(!line.contains('!'), "unexpected unseen edge: {line}");
    assert!(
        line.contains(" 0:1000:bar-"),
        "head block must keep its barrier entry: {line}"
    );
    assert!(
        line.contains(&format!(" {lp}:1000:rep-short")),
        "End::RepLoop block must be marked :rep-short: {line}"
    );
    // Block 0 (head) must NOT be marked :rep-short, and `lp` must NOT duplicate `:bar-`.
    let tokens: Vec<&str> = line.split_whitespace().collect();
    assert!(
        !tokens[1].ends_with(":rep-short"),
        "head token: {}",
        tokens[1]
    );
    assert_eq!(
        tokens
            .iter()
            .find(|t| t.starts_with(&format!("{lp}:")))
            .copied(),
        Some(format!("{lp}:1000:rep-short").as_str()),
        "RepLoop token must only carry :rep-short: {line}"
    );
}

/// R30: a loop of two ways round whose bounded-copy prefix (`llvm_bounded_copy.rs`) starts in the
/// middle block (`head -> read -> [escape ->] write -> head`) has a second jump back to `head`
/// from `read` (after advancing by at least one group). `looplist::line` must list `read`'s PC
/// beside `write`'s PC on `head`'s entry in `loops.txt`, while `web/ir_loops.py` still refuses
/// any unlisted back edge.
#[test]
fn r30_bounded_copy_lists_middle_block_back_edge() {
    use iced_x86::code_asm::*;
    const BASE: u32 = 0x1000;
    const D: i32 = 0x10_0000;
    let mut a = CodeAssembler::new(32).unwrap();
    let mut head = a.create_label();
    let mut read = a.create_label();
    let mut write = a.create_label();
    let mut done = a.create_label();
    // head: if (ecx >= [ebp+D+24]) goto done;
    a.set_label(&mut head).unwrap();
    a.cmp(ecx, dword_ptr(ebp + (D + 24))).unwrap();
    a.jae(done).unwrap();
    // read (middle block): load *cursor, inc cursor, load byte, inc ecx, branch to write or escape
    a.set_label(&mut read).unwrap();
    a.mov(edx, dword_ptr(ebp + (D - 8))).unwrap();
    a.inc(dword_ptr(ebp + (D - 8))).unwrap();
    a.mov(dl, byte_ptr(edx)).unwrap();
    a.inc(ecx).unwrap();
    a.cmp(dl, 0x0a).unwrap();
    a.jne(write).unwrap();
    // escape arm (second way round): store CR, advance eax/edi, reload ecx from memory so
    // `head`'s exit (`cmp ecx, [ebp+D+24]`) is Wait while `write`'s exit (`cmp edi, 64`) is
    // Count — proving H279's exit classification must use `real_back` (`[write_pc]`) and not
    // `back` (`[read_pc, write_pc]`).
    a.mov(byte_ptr(eax), 0x0d).unwrap();
    a.inc(eax).unwrap();
    a.inc(edi).unwrap();
    a.mov(ecx, dword_ptr(ebp + (D + 28))).unwrap();
    // write: reload spill, store byte, advance eax/edi, if (edi < 64) goto head
    a.set_label(&mut write).unwrap();
    a.mov(ebx, dword_ptr(ebp + (D - 40))).unwrap();
    a.mov(byte_ptr(eax), dl).unwrap();
    a.inc(eax).unwrap();
    a.inc(edi).unwrap();
    a.cmp(edi, 64).unwrap();
    a.jl(head).unwrap();
    a.set_label(&mut done).unwrap();
    a.test(ebx, ebx).unwrap();
    a.ret().unwrap();
    let res = a
        .assemble_options(
            BASE as u64,
            iced_x86::BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS,
        )
        .unwrap();
    let head_pc = res.label_ip(&head).unwrap() as u32;
    let read_pc = res.label_ip(&read).unwrap() as u32;
    let write_pc = res.label_ip(&write).unwrap() as u32;
    let done_pc = res.label_ip(&done).unwrap() as u32;
    let code = res.inner.code_buffer;
    let end_pc = BASE + code.len() as u32;

    // Split into basic blocks matching discovery's block boundaries.
    let escape_pc = {
        let mut d = iced_x86::Decoder::with_ip(32, &code, BASE as u64, 0);
        let mut esc = 0u32;
        while d.can_decode() {
            let i = d.decode();
            if i.ip32() >= read_pc
                && i.ip32() < write_pc
                && i.flow_control() == iced_x86::FlowControl::ConditionalBranch
            {
                esc = i.next_ip32();
                break;
            }
        }
        esc
    };
    assert!(head_pc < read_pc && read_pc < escape_pc && escape_pc < write_pc && write_pc < done_pc);

    let (state, blocks) = program(
        &[(BASE, code)],
        &[
            (head_pc, read_pc),
            (read_pc, escape_pc),
            (escape_pc, write_pc),
            (write_pc, done_pc),
            (done_pc, end_pc),
        ],
    );
    let part = func::partition(&blocks, &HashMap::new(), BASE, &[]);
    let f = &part.funcs[0];
    super::LOOP_BARRIER_TEST.set(Some(true));
    let r = CodeGen::new(&state, false, true, false)
        .try_ir(f, &part, &blocks)
        .unwrap();
    super::LOOP_BARRIER_TEST.set(None);
    let loops = func::loops(&state.module, f, &part, &blocks);
    assert!(
        loops.get(&head_pc).is_some_and(|l| !l.barrier),
        "setup: head must be a barrier-free loop"
    );

    let ll = crate::llvm::module_tc(&[&r], &|_| None);
    assert!(
        ll.contains("_bounded"),
        "setup: bounded-copy prefix must fire on the two-way middle-block loop:\n{ll}"
    );
    let line = looplist::line(f, &part, &blocks, &loops, &r, &state.module);
    assert!(
        !line.contains('!'),
        "R30: unexpected unseen edge in loops.txt: {line}"
    );
    let want_from = format!(":{read_pc:x},{write_pc:x}");
    assert!(
        line.contains(&want_from),
        "R30: loops.txt must list middle block {read_pc:x} beside {write_pc:x}: {line}"
    );

    // Check directly with web/ir_loops.py: passes with `read_pc` listed, and still fails when
    // `read_pc` is stripped from `loops.txt`.
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/ir_loops.py");
    if script.exists() {
        let dir = std::env::temp_dir().join(format!("tc-r30-looplist-{}", std::process::id()));
        let ir_dir = dir.join("ir");
        std::fs::create_dir_all(&ir_dir).unwrap();
        std::fs::write(ir_dir.join("t_1000.ll"), &ll).unwrap();
        std::fs::write(ir_dir.join("loops.txt"), &line).unwrap();
        std::fs::write(ir_dir.join("lowered.txt"), "1000 5 0\n").unwrap();
        let ok = std::process::Command::new("python3")
            .arg(&script)
            .arg(&dir)
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "web/ir_loops.py rejected R30 output:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&ok.stdout),
            String::from_utf8_lossy(&ok.stderr)
        );
        // Removing `read_pc` must still be flagged as `unseen`.
        let stripped = line.replacen(&want_from, &format!(":{write_pc:x}"), 1);
        std::fs::write(ir_dir.join("loops.txt"), &stripped).unwrap();
        let bad = std::process::Command::new("python3")
            .arg(&script)
            .arg(&dir)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !bad.status.success(),
            "web/ir_loops.py must still reject an unlisted bounded-copy jump back"
        );
    }

    // H279: `exit()` must classify the loop from the real x86 back edge (`write_pc`) rather than
    // the synthetic bounded-copy back edge (`read_pc`). Verify first that passing `[read_pc,
    // write_pc]` WOULD misclassify the loop as `Wait` (because `always(write_pc)` sees `read_pc`
    // in `from` and skips `write`'s counting exit), while `[write_pc]` gives `Count` — and that
    // `looplist::line` emits `:left-stores-count-mem:`.
    let steps = looplist::Steps::new(f, &part, &blocks);
    assert_eq!(
        looplist::exit(&steps, head_pc, &[write_pc]).0,
        Exit::Count,
        "setup: real back edge alone must classify as Count"
    );
    assert_eq!(
        looplist::exit(&steps, head_pc, &[read_pc, write_pc]).0,
        Exit::Wait,
        "setup: including synthetic read_pc back edge must corrupt exit() to Wait"
    );
    let head_reason = |s: &str| {
        s.split_whitespace()
            .find(|tok| tok.starts_with("0:"))
            .unwrap()
            .split(':')
            .nth(2)
            .unwrap()
            .to_string()
    };
    assert_eq!(
        head_reason(&line),
        "left-stores-count-mem",
        "H279: looplist::line must classify from real_back (Count), not synthetic back edge (Wait): {line}"
    );
    // H279: `bounded_copy_back_edges` must respect `r.slots`, `r.real`, and dead-block guards.
    let mut slots_r = r.clone();
    slots_r.slots = 1;
    assert!(crate::llvm::bounded_copy_back_edges(&slots_r).is_empty());
    let mut real_r = r.clone();
    real_r.real = true;
    assert!(crate::llvm::bounded_copy_back_edges(&real_r).is_empty());
    let mut dead_r = r.clone();
    dead_r.entries.clear();
    assert!(crate::llvm::bounded_copy_back_edges(&dead_r).is_empty());
}

/// H304: register-form bodies never fold `recurrence::self_loop`, so a self-recursive function
/// containing a bounded-copy loop still emits `_bounded` in its register body; `back_edges` must
/// still list its middle-block back edge so `web/ir_loops.py` passes on `.ll-x86_64`.
#[test]
fn h304_self_recursive_bounded_copy_lists_back_edge_for_register_body() {
    use iced_x86::code_asm::*;
    const BASE: u32 = 0x1000;
    const D: i32 = 0x10_0000;
    let mut a = CodeAssembler::new(32).unwrap();
    let mut head = a.create_label();
    let mut read = a.create_label();
    let mut write = a.create_label();
    let mut done = a.create_label();
    let mut finish = a.create_label();
    a.set_label(&mut head).unwrap();
    a.cmp(ecx, dword_ptr(ebp + (D + 24))).unwrap();
    a.jae(done).unwrap();
    a.set_label(&mut read).unwrap();
    a.mov(edx, dword_ptr(ebp + (D - 8))).unwrap();
    a.inc(dword_ptr(ebp + (D - 8))).unwrap();
    a.mov(dl, byte_ptr(edx)).unwrap();
    a.inc(ecx).unwrap();
    a.cmp(dl, 0x0a).unwrap();
    a.jne(write).unwrap();
    a.mov(byte_ptr(eax), 0x0d).unwrap();
    a.inc(eax).unwrap();
    a.inc(edi).unwrap();
    a.set_label(&mut write).unwrap();
    a.mov(ebx, dword_ptr(ebp + (D - 40))).unwrap();
    a.mov(byte_ptr(eax), dl).unwrap();
    a.inc(eax).unwrap();
    a.inc(edi).unwrap();
    a.cmp(edi, 64).unwrap();
    a.jl(head).unwrap();
    a.set_label(&mut done).unwrap();
    a.test(ebx, ebx).unwrap();
    a.je(finish).unwrap();
    a.dec(ebx).unwrap();
    a.call(BASE as u64).unwrap();
    a.inc(eax).unwrap();
    a.set_label(&mut finish).unwrap();
    a.ret().unwrap();
    let res = a
        .assemble_options(
            BASE as u64,
            iced_x86::BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS,
        )
        .unwrap();
    let head_pc = res.label_ip(&head).unwrap() as u32;
    let read_pc = res.label_ip(&read).unwrap() as u32;
    let write_pc = res.label_ip(&write).unwrap() as u32;
    let done_pc = res.label_ip(&done).unwrap() as u32;
    let finish_pc = res.label_ip(&finish).unwrap() as u32;
    let code = res.inner.code_buffer;
    let end_pc = BASE + code.len() as u32;

    let (escape_pc, rec_call_pc, post_call_pc) = {
        let mut d = iced_x86::Decoder::with_ip(32, &code, BASE as u64, 0);
        let (mut esc, mut rc, mut pc) = (0u32, 0u32, 0u32);
        while d.can_decode() {
            let i = d.decode();
            if i.ip32() >= read_pc
                && i.ip32() < write_pc
                && i.flow_control() == iced_x86::FlowControl::ConditionalBranch
            {
                esc = i.next_ip32();
            }
            if i.ip32() >= done_pc
                && i.ip32() < finish_pc
                && i.flow_control() == iced_x86::FlowControl::ConditionalBranch
            {
                rc = i.next_ip32();
            }
            if i.ip32() >= done_pc
                && i.ip32() < finish_pc
                && i.flow_control() == iced_x86::FlowControl::Call
            {
                pc = i.next_ip32();
            }
        }
        (esc, rc, pc)
    };
    let (state, blocks) = program(
        &[(BASE, code)],
        &[
            (head_pc, read_pc),
            (read_pc, escape_pc),
            (escape_pc, write_pc),
            (write_pc, done_pc),
            (done_pc, rec_call_pc),
            (rec_call_pc, post_call_pc),
            (post_call_pc, finish_pc),
            (finish_pc, end_pc),
        ],
    );
    let part = func::partition(&blocks, &HashMap::new(), BASE, &[]);
    let f = &part.funcs[0];
    super::LOOP_BARRIER_TEST.set(Some(true));
    let r = CodeGen::new(&state, false, true, false)
        .try_ir(f, &part, &blocks)
        .unwrap();
    super::LOOP_BARRIER_TEST.set(None);
    let loops = func::loops(&state.module, f, &part, &blocks);

    // Emit both portable (`t_1000` primary entry, which folds `self_loop`) and x86-64 register
    // body (which does not fold `self_loop`, so it emits `_bounded`).
    let by_pc: HashMap<u32, &ir::Region> = [(r.pc, &r)].into();
    let resolve = |pc: u32| (pc == r.pc).then(|| format!("tcc_{pc:x}"));
    let plan_port = crate::llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
    let (ll_port, _) = crate::llvm::module_tc_linked(&r, &by_pc, &resolve, &plan_port);
    let mut plan_reg = crate::llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
    plan_reg.registers = Some(&crate::calls::X86_64);
    let (_, ll_reg) = crate::llvm::module_tc_linked(&r, &by_pc, &resolve, &plan_reg);
    let ll_reg = ll_reg.expect("x86-64 register body");
    assert!(
        ll_port.contains("%active = alloca i32"),
        "setup: portable primary entry must fold self_loop:\n{ll_port}"
    );
    assert!(
        ll_reg.contains("_bounded"),
        "H304 setup: x86-64 register body must still emit _bounded:\n{ll_reg}"
    );
    assert_eq!(
        crate::llvm::bounded_copy_back_edges(&r),
        vec![(read_pc, head_pc)],
        "H304: bounded_copy_back_edges must not return empty when self_loop matches"
    );
    let line = looplist::line(f, &part, &blocks, &loops, &r, &state.module);
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/ir_loops.py");
    if script.exists() {
        let dir = std::env::temp_dir().join(format!("tc-h304-looplist-{}", std::process::id()));
        let ir_dir = dir.join("ir");
        std::fs::create_dir_all(&ir_dir).unwrap();
        std::fs::write(ir_dir.join("t_1000.ll"), &ll_port).unwrap();
        std::fs::write(ir_dir.join("t_1000.ll-x86_64"), &ll_reg).unwrap();
        std::fs::write(ir_dir.join("loops.txt"), &line).unwrap();
        std::fs::write(ir_dir.join("lowered.txt"), "1000 8 0\n").unwrap();
        let ok = std::process::Command::new("python3")
            .arg(&script)
            .arg(&dir)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            ok.status.success(),
            "H304: web/ir_loops.py rejected self-recursive register body:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&ok.stdout),
            String::from_utf8_lossy(&ok.stderr)
        );
    }
}
