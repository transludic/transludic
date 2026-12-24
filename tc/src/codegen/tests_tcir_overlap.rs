//! tc IR mode, functions with overlapping blocks (deusex-web issue 2968): a block decoded from
//! the middle of another's instruction (a false entry a memory scan found) that falls back into
//! step with it. Such a function is lowered, not refused with "block twice".

use super::CodeGen;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeSet, HashMap};

/// The blocks tc has when 0x1001 was taken for code (the bytes' x86 encodings):
///   0x1000: b8 40 90 90 90   mov eax, 0x90909040   (0x1001: inc eax; 0x1002..: nop, nop, nop)
///   0x1005: e8 f6 0f 00 00   call 0x2000
///   0x100a: 85 c0            test eax, eax
///   0x100c: 75 f2            jne 0x1000
///   0x100e: c3               ret
///   0x2000: c3               ret
/// Nothing jumps to 0x1001, so it starts a function, whose blocks are 0x1001, 0x1000 (the jne's
/// target; the module's entry point is elsewhere, so 0x1000 starts no function of its own) and
/// 0x100e; both of the first two hold the call and the code after it.
#[test]
fn ir_overlapping_blocks() {
    let code: &[u8] = &[
        0xb8, 0x40, 0x90, 0x90, 0x90, 0xe8, 0xf6, 0x0f, 0, 0, 0x85, 0xc0, 0x75, 0xf2, 0xc3,
    ];
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    state.mem.write_bytes(0x1000, code);
    state.mem.write_bytes(0x2000, &[0xc3]);
    let mut blocks = HashMap::new();
    for (at, bytes) in [
        (0x1000u32, &code[..14]),
        (0x1001, &code[1..14]),
        (0x100e, &code[14..]),
        (0x2000, &[0xc3][..]),
    ] {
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
    let part = super::func::partition(&blocks, &HashMap::new(), 0x2000, &[]);
    let late = part
        .funcs
        .iter()
        .find(|f| f.entry == 0x1001)
        .expect("0x1001 starts a function");
    assert_eq!(late.blocks, BTreeSet::from([0x1000, 0x1001, 0x100e]));
    let cg = CodeGen::new(&state, false, false, false);
    for f in &part.funcs {
        let r = cg
            .try_ir(f, &part, &blocks)
            .unwrap_or_else(|e| panic!("function {:#x} stays Rust: {e:?}", f.entry));
        // Every block of the function is an entry, and the code after the call is one block.
        let mut entries: Vec<u32> = r.entries.iter().map(|&(pc, _)| pc).collect();
        entries.sort();
        let mut want: Vec<u32> = f.blocks.iter().copied().collect();
        if f.blocks.contains(&0x1000) {
            want.push(0x100a);
        }
        want.sort();
        assert_eq!(entries, want, "function {:#x}", f.entry);
    }
}
