//! Shared test helpers and module-level codegen tests (funcs.map, cold closure, split_image).

use super::CodeGen;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};

/// A 32-bit Windows or flat DOS state with each `(addr, code)` decoded as a block.
pub(super) fn state(dos: bool, blocks: &[(u32, &[u8])]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: dos,
            ..Default::default()
        }),
        ..Default::default()
    };
    for &(addr, code) in blocks {
        let instrs: Vec<Instr> =
            iced_x86::Decoder::with_ip(32, code, addr as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: crate::IP::Flat(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        state.blocks.insert(
            addr,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    state
}

#[test]
fn funcs_map() {
    // One function of two blocks: `xor eax, eax; call $+5` and `ret 8`. The map gives its
    // extent, the bytes its ret pops and that it calls.
    use crate::IP;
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
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut blocks = HashMap::new();
    blocks.insert(
        0x1000,
        block(0x1000, &[0x31, 0xc0, 0xe8, 0x00, 0x00, 0x00, 0x00]),
    );
    blocks.insert(0x1007, block(0x1007, &[0xc2, 0x08, 0x00]));
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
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
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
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
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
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
