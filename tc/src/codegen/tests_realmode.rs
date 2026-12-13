//! Real-mode programs and the translation modes (issue 1502).

use crate::{Instr, Module, State, WindowsModule};

/// Real-mode code is translated in block mode only (issue 1502): function mode has no 16-bit
/// call path (no 16-bit pushes, no seg:ofs targets), so `--functions` on a real-mode program is
/// refused with an error, not a panic on its first far call; the same program translates in
/// block mode, and a flat 32-bit program still translates in function mode.
#[test]
fn function_mode_refuses_real_mode() {
    use crate::{Block, BlockType};
    // 0823:0000 call far 0823:0005 (9A ptr16:16) / 0823:0005 retf
    let code = [0x9au8, 0x05, 0x00, 0x23, 0x08, 0xcb];
    let real_mode = || {
        let mut state = State {
            module: Module::DOS(crate::DOSModule {
                load_segment: 0x823,
                stack_segment: 0x823,
                stack_pointer: 0xfffe,
                code_memory: 0x8230..0x8236,
                ..Default::default()
            }),
            ..Default::default()
        };
        for (ofs, len) in [(0usize, 5usize), (5, 1)] {
            let instrs = iced_x86::Decoder::with_ip(
                16,
                &code[ofs..ofs + len],
                ofs as u64,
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
                0x8230 + ofs as u32,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            );
        }
        state
    };
    let dir = |name: &str| {
        let d = std::env::temp_dir().join(format!("tc-1502-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let fn_dir = dir("fn");
    let err = real_mode()
        .generate(false, true, false, fn_dir.to_str().unwrap())
        .expect_err("function mode must refuse real-mode code");
    assert!(err.to_string().contains("block mode"), "{err}");
    let blk_dir = dir("blk");
    real_mode()
        .generate(false, false, false, blk_dir.to_str().unwrap())
        .unwrap();
    // A flat 32-bit DOS program still translates in function mode; 64-bit code only there.
    let flat = Module::Windows(WindowsModule {
        bits: 32,
        flat_dos: true,
        ..Default::default()
    });
    flat.check_mode(true).unwrap();
    flat.check_mode(false).unwrap();
    let long = Module::Windows(WindowsModule {
        bits: 64,
        ..Default::default()
    });
    long.check_mode(true).unwrap();
    assert!(long.check_mode(false).is_err());
    for d in [fn_dir, blk_dir] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The text tc generates for `bytes` decoded as 16-bit real-mode code at 0823:0100.
fn gen_real_mode(bytes: &[u8]) -> String {
    let state = State {
        module: Module::DOS(crate::DOSModule {
            load_segment: 0x823,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut cg = super::CodeGen::new(&state, false, false, false);
    let iced =
        iced_x86::Decoder::with_ip(16, bytes, 0x100, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(iced.len(), bytes.len(), "{bytes:02x?} decodes as {iced}");
    let instr = Instr {
        ip: state.module.local_addr(0x100),
        iced,
        hint: None,
    };
    cg.gen_instr(&instr).unwrap();
    cg.buf
}

/// Real-mode services (int, port I/O) are the dos crate's, named by its absolute path: the
/// generated code's `use runtime::*` brings in runtime::dos (the flat layer's hooks), which a
/// bare `dos::` resolves to instead, so PLAYFATE.EXE's crate didn't build (issue 1520).
#[test]
fn real_mode_services_name_the_dos_crate() {
    // in al,dx / in ax,dx / out dx,al / out 40h,ax / int 21h
    for bytes in [
        &[0xecu8][..],
        &[0xed],
        &[0xee],
        &[0xe7, 0x40],
        &[0xcd, 0x21],
    ] {
        let text = gen_real_mode(bytes);
        assert!(text.contains("::dos::"), "{bytes:02x?}: {text}");
        let bare = text
            .match_indices("dos::")
            .any(|(i, _)| !text[..i].ends_with("::"));
        assert!(!bare, "{bytes:02x?}: bare dos:: in {text}");
    }
}
