//! tc IR mode in flat DOS modules (deusex-web issue 2707): what tc hands the front end, which
//! functions it refuses, and the wrappers. What the compiled code does is
//! win32/pe-interp/jit/src/tests_tcexec_dos.rs's.

use super::CodeGen;
use super::func::{Func, Partition};
use crate::{Module, State, WindowsModule, front, ir};
use iced_x86::Mnemonic;
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn module(flat_dos: bool) -> State {
    State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The functions (entry, blocks), and the chunks among them: (entry, the whole's).
fn partition(funcs: &[(u32, &[u32])], split: &[(u32, u32)]) -> Partition {
    Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: funcs
            .iter()
            .map(|&(entry, b)| Func {
                entry,
                blocks: b.iter().copied().collect::<BTreeSet<_>>(),
            })
            .collect(),
        owner: funcs
            .iter()
            .flat_map(|&(entry, b)| b.iter().map(move |&x| (x, entry)))
            .collect::<BTreeMap<_, _>>(),
        emitted_blocks: funcs.iter().map(|f| f.1.len()).sum(),
        split: split.iter().copied().collect(),
    }
}

type Lowered = Result<ir::Region, (&'static str, Option<(u32, Mnemonic)>)>;

/// One function of these blocks at 0x1000, lowered.
fn one(flat_dos: bool, code: &[(u32, &[u8])]) -> Lowered {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let state = module(flat_dos);
    let at: Vec<u32> = code.iter().map(|c| c.0).collect();
    let part = partition(&[(0x1000, &at)], &[]);
    CodeGen::new(&state, false, false, false).try_ir(
        &part.funcs[0],
        &part,
        &super::tests::blocks32(code),
    )
}

fn lower(code: &[(u32, &[u8])]) -> ir::Region {
    one(true, code).unwrap_or_else(|e| panic!("{e:x?}"))
}

fn count(r: &ir::Region, what: impl Fn(&ir::Op) -> bool) -> usize {
    r.blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter(|o| what(o))
        .count()
}

fn is_due(o: &ir::Op) -> bool {
    matches!(o, ir::Op::DosDue)
}

fn is_base(o: &ir::Op) -> bool {
    matches!(o, ir::Op::SegBase(_))
}

/// `cmp [12345678h], eax; je` to itself, `ret`: the loop a DOS program waits for its timer tick
/// in. Its head asks for a requested interrupt; a Windows module's doesn't.
const WAIT: [(u32, &[u8]); 2] = [
    (0x1000, &[0x39, 0x05, 0x78, 0x56, 0x34, 0x12, 0x74, 0xf8]),
    (0x1008, &[0xc3]),
];

#[test]
fn loop_heads_poll() {
    let r = lower(&WAIT);
    assert!(r.dos);
    assert!(r.blocks[0].ops.iter().any(is_due), "the head");
    assert_eq!(count(&r, is_due), 1);
    let w = one(false, &WAIT).unwrap();
    assert!(!w.dos);
    assert_eq!(count(&w, is_due), 0);
    // Straight code (and a jump forward) has no head.
    let r = lower(&[
        (0x1000, &[0x85, 0xc0, 0x74, 0x01]),
        (0x1004, &[0x40]),
        (0x1005, &[0xc3]),
    ]);
    assert_eq!(count(&r, is_due), 0);
}

/// int, the ports, cli, sti and the flags, iretd, retf and call far, lowered with no exit to
/// the interpreter (try_ir refuses one).
#[test]
fn dos_instructions_lower() {
    for (name, bytes) in [
        ("int 21h", &[0xcd, 0x21, 0xc3][..]),
        ("in al, 60h", &[0xe4, 0x60, 0xc3]),
        ("in eax, dx", &[0xed, 0xc3]),
        ("out dx, al", &[0xee, 0xc3]),
        ("rep outsb", &[0xf3, 0x6e, 0xc3]),
        ("rep insw", &[0xf3, 0x66, 0x6d, 0xc3]),
        ("cli; sti", &[0xfa, 0xfb, 0xc3]),
        ("pushfd; popfd", &[0x9c, 0x9d, 0xc3]),
        ("pushf; popf", &[0x66, 0x9c, 0x66, 0x9d, 0xc3]),
        ("push ax; pop bx", &[0x66, 0x50, 0x66, 0x5b, 0xc3]),
        ("pushaw; popaw", &[0x66, 0x60, 0x66, 0x61, 0xc3]),
        ("iretd", &[0xcf]),
        ("retf", &[0xcb]),
        ("retf 8", &[0xca, 0x08, 0x00]),
        ("retfw", &[0x66, 0xcb]),
        ("call fword [ebx]; ret", &[0xff, 0x1b, 0xc3]),
        ("jmp fword [ebx]", &[0xff, 0x2b]),
        ("mov ax, [bx+si]", &[0x67, 0x66, 0x8b, 0x00, 0xc3]),
        ("rep movsd", &[0xf3, 0xa5, 0xc3]),
        ("insd; outsd", &[0x6d, 0x6f, 0xc3]),
        ("lar ebx, ebx", &[0x0f, 0x02, 0xdb, 0xc3]),
        ("lsl eax, [ebx]", &[0x0f, 0x03, 0x03, 0xc3]),
        ("mov cr0, eax", &[0x0f, 0x22, 0xc0, 0xc3]),
        ("smsw [ebx]", &[0x66, 0x0f, 0x01, 0x23, 0xc3]),
        ("sidt [esp]", &[0x0f, 0x01, 0x0c, 0x24, 0xc3]),
        ("rep stosd", &[0xf3, 0xab, 0xc3]),
    ] {
        if let Err(e) = one(true, &[(0x1000, bytes)]) {
            panic!("{name}: {e:x?}");
        }
    }
}

/// Every conditional jump ends a block of a flat DOS function, short and near: the sixteen of
/// the Intel SDM's Jcc table (vol. 2A), by opcode 70h + cc and 0f 80h + cc. tc asks for no
/// test of a jump's mnemonic, as in a Windows module (issue 2852: it asked, and a function
/// with one of the eleven that tc_supported doesn't list stayed in Rust mode).
#[test]
fn every_conditional_jump_lowers() {
    use Mnemonic::*;
    use iced_x86::{Decoder, DecoderOptions};
    let jumps = [
        Jo, Jno, Jb, Jae, Je, Jne, Jbe, Ja, Js, Jns, Jp, Jnp, Jl, Jge, Jle, Jg,
    ];
    for (cc, m) in jumps.into_iter().enumerate() {
        let cc = cc as u8;
        // jcc over `inc eax` to `ret`.
        for jump in [&[0x70 + cc, 0x01][..], &[0x0f, 0x80 + cc, 0x01, 0, 0, 0]] {
            let i = Decoder::with_ip(32, jump, 0x1000, DecoderOptions::NONE).decode();
            let next = 0x1000 + jump.len() as u32;
            assert_eq!(
                (i.mnemonic(), i.near_branch32(), i.len()),
                (m, next + 1, jump.len()),
                "{jump:x?}"
            );
            let code = [(0x1000, jump), (next, &[0x40][..]), (next + 1, &[0xc3][..])];
            for flat_dos in [true, false] {
                let r = one(flat_dos, &code).unwrap_or_else(|e| panic!("{m:?} {flat_dos}: {e:x?}"));
                assert_eq!(r.dos, flat_dos);
                let taken = |o: &ir::Op| matches!(o, ir::Op::BrIf(_, ir::Target::Block(_)));
                assert!(count(&r, taken) >= 1, "{m:?} {flat_dos}");
            }
        }
    }
}

/// Every instruction the front end lowers in a flat DOS module has a test (tcir
/// tc_supported_dos): over the one-byte and 0f maps with their prefixes, as ir_tc_allowlist.
#[test]
fn dos_allowlist() {
    use iced_x86::{Decoder, DecoderOptions};
    let mut untested = BTreeSet::new();
    for pre in [
        &[][..],
        &[0x66],
        &[0x67],
        &[0xf2],
        &[0xf3],
        &[0x26],
        &[0x66, 0x67],
    ] {
        for map in [&[][..], &[0x0f]] {
            for op in 0..=255u8 {
                for modrm in 0..=255u8 {
                    for fill in [0x00u8, 0x01, 0xff] {
                        let mut bytes = [pre, map, &[op, modrm]].concat();
                        bytes.extend_from_slice(&[fill; 12]);
                        let i = Decoder::with_ip(32, &bytes, 0x1000, DecoderOptions::NONE).decode();
                        if !i.is_invalid()
                            && front::dos_lowers(&i)
                            && !super::tcir::tc_supported_dos(i.mnemonic())
                        {
                            untested.insert(format!("{:?}", i.mnemonic()));
                        }
                    }
                }
            }
        }
    }
    assert!(
        untested.is_empty(),
        "lowered in flat DOS modules with no test: {untested:?}"
    );
}

/// What isn't lowered says so, with the instruction.
#[test]
fn refused_with_a_reason() {
    for (bytes, why, m) in [
        (
            &[0x67, 0xa4, 0xc3][..],
            "16-bit string addressing",
            Mnemonic::Movsb,
        ),
        (&[0x66, 0xc3], "control flow", Mnemonic::Ret),
        (&[0x66, 0xcf], "control flow", Mnemonic::Iret),
        (
            &[0x9a, 0, 0, 0, 0, 0x10, 0x00, 0xc3],
            "control flow",
            Mnemonic::Call,
        ),
        (&[0x0f, 0x00, 0xe0, 0xc3], "unsupported", Mnemonic::Verr),
    ] {
        assert_eq!(
            one(true, &[(0x1000, bytes)]).err(),
            Some((why, Some((0x1000, m)))),
            "{bytes:x?}"
        );
    }
}

/// ds's base is added only where the function loads ds, every chunk of a split one alike.
#[test]
fn ds_base_where_the_function_loads_ds() {
    // mov eax, [ebx]; ret, and with pop ds before it.
    let plain = lower(&[(0x1000, &[0x8b, 0x03, 0xc3])]);
    assert_eq!(count(&plain, is_base), 0);
    let moved = lower(&[(0x1000, &[0x1f, 0x8b, 0x03, 0xc3])]);
    assert_eq!(count(&moved, is_base), 1);
    // The load is in one chunk (0x1000, which jumps on to the other), the access in the other.
    let state = module(true);
    let code: [(u32, &[u8]); 2] = [(0x1000, &[0x1f, 0xeb, 0x0d]), (0x1010, &[0x8b, 0x03, 0xc3])];
    let blocks = super::tests::blocks32(&code);
    let funcs: [(u32, &[u32]); 2] = [(0x1000, &[0x1000]), (0x1010, &[0x1010])];
    for (split, n) in [(&[(0x1000, 0x1000), (0x1010, 0x1000)][..], 1), (&[][..], 0)] {
        let part = partition(&funcs, split);
        let r = CodeGen::new(&state, false, false, false)
            .try_ir(&part.funcs[1], &part, &blocks)
            .unwrap();
        assert_eq!(count(&r, is_base), n, "{split:x?}");
    }
}

/// The generated crate: every function through `enter_dos` (all flags including DF pass both
/// ways), calls through the callees' wrappers (no function's body or facts in another's module),
/// and the runtime asked whether it can run them.
#[test]
fn wrappers_and_modules() {
    let state = module(true);
    // 0x1000: call 0x1010; jb +1; inc eax; ret. 0x1010: stc; ret. 0x1020: call [ebx]; ret.
    let code: [(u32, &[u8]); 6] = [
        (0x1000, &[0xe8, 0x0b, 0x00, 0x00, 0x00, 0x72, 0x01]),
        (0x1007, &[0x40]),
        (0x1008, &[0xc3]),
        (0x1010, &[0xf9, 0xc3]),
        (0x1020, &[0xff, 0x13, 0xc3]),
        (0x1030, &[0xc3]),
    ];
    let blocks = super::tests::blocks32(&code);
    let part = partition(
        &[
            (0x1000, &[0x1000, 0x1007, 0x1008]),
            (0x1010, &[0x1010]),
            (0x1020, &[0x1020]),
        ],
        &[],
    );
    let mut cg = CodeGen::new(&state, false, false, false);
    let mut ir = super::tcir::Ir::default();
    for f in &part.funcs {
        let r = cg.try_ir(f, &part, &blocks).unwrap();
        cg.gen_ir_wrapper(f, &part, crate::llvm::tc_return_leaf(&r));
        ir.regions.push(r);
    }
    let dir = std::env::temp_dir().join(format!("tc-ir-dos-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None)
        .unwrap();
    for f in &part.funcs {
        let want = format!(
            "runtime::tcir::enter_dos(ctx, entry, {0:#x}, t_{0:x})",
            f.entry
        );
        assert_eq!(cg.buf.matches(&want).count(), 1, "{want}: {}", cg.buf);
    }
    for other in ["call_leaf", "tcir::enter(", "tcir::enter_with_flags("] {
        assert!(!cg.buf.contains(other), "{other}: {}", cg.buf);
    }
    let check = format!(
        "runtime::ir_mode_check!(dos {});\n",
        runtime::exit_kind::ABI
    );
    assert!(cg.buf.contains(&check));
    let caller = std::fs::read_to_string(dir.join("ir/t_1000.ll")).unwrap();
    assert!(caller.contains("call i32 @tcc_1010(") || caller.contains("@tcc_1010(ptr"));
    assert!(!caller.contains("@t_1010("), "{caller}");
    // Non-planar DOS builds must emit zero VGA planar checks.
    assert!(!caller.contains("tcir_vga_"), "{caller}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `--vga-planar` emits cold VGA planar guards and `ir_mode_check!(dos planar ABI)` for flat
/// DOS modules, while non-planar DOS and Win32 modules emit zero VGA planar checks (issue #2852).
#[test]
fn vga_planar_emits_guards_only_when_enabled() {
    // 0x1000: mov al, [esi]; mov [edi], al; ret
    let code: [(u32, &[u8]); 1] = [(0x1000, &[0x8a, 0x06, 0x88, 0x07, 0xc3])];
    let blocks = super::tests::blocks32(&code);
    let part = partition(&[(0x1000, &[0x1000])], &[]);

    for (flat_dos, vga_planar) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut state = module(flat_dos);
        state.vga_planar = vga_planar;
        let mut cg = CodeGen::new(&state, false, false, false);
        let mut ir = super::tcir::Ir::default();
        let f = &part.funcs[0];
        let r = cg.try_ir(f, &part, &blocks).unwrap();
        cg.gen_ir_wrapper(f, &part, crate::llvm::tc_return_leaf(&r));
        ir.regions.push(r);
        let dir = std::env::temp_dir().join(format!(
            "tc-ir-vga-{}-{}-{}",
            std::process::id(),
            flat_dos as u8,
            vga_planar as u8
        ));
        std::fs::create_dir_all(&dir).unwrap();
        cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None)
            .unwrap();
        let ll = std::fs::read_to_string(dir.join("ir/t_1000.ll")).unwrap();
        let expect_guards = flat_dos && vga_planar;
        assert_eq!(
            ll.contains("@tcir_vga_planar_active"),
            expect_guards,
            "flat_dos={flat_dos} vga_planar={vga_planar}: {ll}"
        );
        assert_eq!(
            ll.contains("@tcir_vga_read_1"),
            expect_guards,
            "flat_dos={flat_dos} vga_planar={vga_planar}: {ll}"
        );
        assert_eq!(
            ll.contains("@tcir_vga_write_1"),
            expect_guards,
            "flat_dos={flat_dos} vga_planar={vga_planar}: {ll}"
        );
        let want_check = if expect_guards {
            format!(
                "runtime::ir_mode_check!(dos planar {});\n",
                runtime::exit_kind::ABI
            )
        } else if flat_dos {
            format!(
                "runtime::ir_mode_check!(dos {});\n",
                runtime::exit_kind::ABI
            )
        } else {
            format!("runtime::ir_mode_check!({});\n", runtime::exit_kind::ABI)
        };
        assert!(
            cg.buf.contains(&want_check),
            "flat_dos={flat_dos} vga_planar={vga_planar}: want {want_check:?} in {}",
            cg.buf
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// R14 & H184: paired `ffree st(0); fincstp` lowers directly, standalone `fincstp` is left to
/// interpreter steps (never silently mis-popped), flat-DOS SMC branch-retarget (`jne near`)
/// lowers, and flat-DOS interpreter-step fallback (`arpl`, `verr`, `verw`, `ud0`, `reservednop`,
/// standalone `fincstp`) all lower cleanly.
#[test]
fn flat_dos_fincstp_smc_branch_and_steps() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    // 1a. Paired `ffree st(0); fincstp` (DD C0 D9 F7) lowers directly as a single X87::Pop.
    let r = lower(&[(0x1000, &[0xdd, 0xc0, 0xd9, 0xf7, 0xc3])]);
    let pops = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter(|op| matches!(op, ir::Op::X87(ir::X87::Pop)))
        .count();
    assert_eq!(pops, 1, "ffree st(0); fincstp must emit exactly one Pop");
    // 1b. Standalone `fincstp` and `ffree st(0); ffree st(1); fincstp; fincstp` are refused
    //     without `ir_steps` (H184).
    for bytes in [
        &[0xd9, 0xf7, 0xc3][..],
        &[0xdd, 0xc0, 0xdd, 0xc1, 0xd9, 0xf7, 0xd9, 0xf7, 0xc3],
    ] {
        let s = module(true);
        let blks = super::tests::blocks32(&[(0x1000, bytes)]);
        let p = partition(&[(0x1000, &[0x1000])], &[]);
        assert!(
            CodeGen::new(&s, false, false, false)
                .try_ir(&p.funcs[0], &p, &blks)
                .is_err(),
            "non-pair fincstp must not be lowered without ir_steps"
        );
    }

    // 2. Flat-DOS SMC branch retarget (`jne near`, SiteEmit::Check -> n == 0): must lower
    //    both the original and alternate `jne near` targets instead of refusing `jne`.
    //    0x1000: test eax, eax; jne near +0x0a (0x1012)
    //    0x1008: mov eax, 1; ret
    //    0x100e: mov eax, 2; ret
    //    0x1014: mov eax, 3; ret
    let orig_jne = [0x0f, 0x85, 0x06, 0x00, 0x00, 0x00]; // target 0x100e
    let alt_jne = [0x0f, 0x85, 0x0c, 0x00, 0x00, 0x00]; // target 0x1014
    let mut state = module(true);
    let mut blk0 = vec![0x85, 0xc0]; // test eax, eax
    blk0.extend_from_slice(&orig_jne);
    let code: [(u32, &[u8]); 4] = [
        (0x1000, &blk0),
        (0x1008, &[0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3]),
        (0x100e, &[0xb8, 0x02, 0x00, 0x00, 0x00, 0xc3]),
        (0x1014, &[0xb8, 0x03, 0x00, 0x00, 0x00, 0xc3]),
    ];
    state.mem.reserve("code".into(), 0x1000, 0x100);
    for (addr, bytes) in &code {
        state.mem.write_bytes(*addr, bytes);
    }
    state.smc_sites.push(crate::SmcSite {
        start: 0x1002,
        end: 0x1008,
        variants: vec![orig_jne.to_vec(), alt_jne.to_vec()],
    });
    let blocks = super::tests::blocks32(&code);
    let part = partition(&[(0x1000, &[0x1000, 0x1008, 0x100e, 0x1014])], &[]);
    let cg = CodeGen::new(&state, false, false, false);
    cg.try_ir(&part.funcs[0], &part, &blocks)
        .expect("flat-DOS SMC jne near retarget must lower");

    // 3. Unlowerable flat-DOS instructions (`arpl`, `verr`, `verw`, `ud0`, `reservednop`,
    //    standalone `fincstp`, and paired `ffree st(0); fincstp` followed by standalone
    //    `fincstp`) lower via interpreter steps when `ir_steps` is active (matching 32-bit
    //    Windows).
    for (name, bytes) in [
        ("arpl", &[0x63, 0xc0, 0xc3][..]),
        ("verr", &[0x0f, 0x00, 0xe0, 0xc3]),
        ("verw", &[0x0f, 0x00, 0xeb, 0xc3]),
        ("ud0", &[0x0f, 0xff, 0xc0]),
        ("reservednop", &[0x0f, 0x1d, 0x3f, 0xc3]),
        ("fincstp", &[0xd9, 0xf7, 0xc3]),
        (
            "paired_ffree_fincstp_then_fincstp",
            &[0xdd, 0xc0, 0xd9, 0xf7, 0xd9, 0xf7, 0xc3],
        ),
    ] {
        let mut s = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                flat_dos: true,
                image_base: 0x1000,
                entry_point: 0x1000,
                code_memory: 0x1000..0x2000,
                ..Default::default()
            }),
            ir_steps: Some(super::Steps::default()),
            ..Default::default()
        };
        s.mem.reserve("code".into(), 0x1000, 0x100);
        s.mem.write_bytes(0x1000, bytes);
        s.gather(crate::Gather {
            entry_points: vec![crate::EntryPoint::Single(crate::IP::Flat(0x1000))],
            ..Default::default()
        });
        let p = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
        let cg = CodeGen::new(&s, false, false, false);
        let r = cg
            .try_ir(&p.funcs[0], &p, &s.blocks)
            .unwrap_or_else(|e| panic!("flat-DOS {name} should step cleanly: {e:?}"));
        let has_trap = r
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, ir::Op::Br(ir::Target::Out(e)) if e.kind == ir::EXIT_TRAP));
        assert!(has_trap, "flat-DOS {name} must emit EXIT_TRAP step");
    }

    // 4. H216: `ffree st(0); ffree st(1); fincstp; fincstp` mixes an unpaired compiled
    //    `ffree st(0)` with stepped `fincstp`s, which would pop three times if compiled+stepped.
    //    `try_ir` must refuse the whole function aloud (in both flat DOS and 32-bit Windows) so
    //    F1 routes it to the interpreter instead.
    let h216 = &[0xdd, 0xc0, 0xdd, 0xc1, 0xd9, 0xf7, 0xd9, 0xf7, 0xc3];
    for flat_dos in [true, false] {
        let mut s = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                flat_dos,
                image_base: 0x1000,
                entry_point: 0x1000,
                code_memory: 0x1000..0x2000,
                ..Default::default()
            }),
            ir_steps: Some(super::Steps::default()),
            ..Default::default()
        };
        s.mem.reserve("code".into(), 0x1000, 0x100);
        s.mem.write_bytes(0x1000, h216);
        s.gather(crate::Gather {
            entry_points: vec![crate::EntryPoint::Single(crate::IP::Flat(0x1000))],
            ..Default::default()
        });
        let p = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
        let cg = CodeGen::new(&s, false, false, false);
        let err = cg
            .try_ir(&p.funcs[0], &p, &s.blocks)
            .expect_err("ffree st(0); ffree st(1); fincstp; fincstp must be refused aloud");
        assert_eq!(
            err.0, "unpaired fincstp with ffree st(0)",
            "flat_dos={flat_dos}: {err:?}"
        );
    }
}

/// R15: flat-DOS modules use depth-checked `f_X` wrappers unwound on hardware timer ticks
/// (`MAX_DEPTH = 0`), so `kept_entries` must keep ordinary call return addresses (`kept::RETURN`)
/// while Win32 modules continue to drop them per `X86_64.resumes_at_returns`.
#[test]
fn flat_dos_keeps_call_return_entries() {
    // 0x1000: call 0x1010 (5 bytes); 0x1005: inc eax; ret. 0x1010: dec eax; ret.
    let code: [(u32, &[u8]); 3] = [
        (0x1000, &[0xe8, 0x0b, 0x00, 0x00, 0x00]),
        (0x1005, &[0x40, 0xc3]),
        (0x1010, &[0x48, 0xc3]),
    ];
    let blocks = super::tests::blocks32(&code);
    let part = partition(&[(0x1000, &[0x1000, 0x1005]), (0x1010, &[0x1010])], &[]);

    let dos_state = module(true);
    let dos_kept = CodeGen::new(&dos_state, false, false, false).kept_entries(&part, &blocks);
    assert!(
        dos_kept.keeps(0x1005),
        "flat DOS must keep call return address 0x1005 in Kept"
    );

    let win_state = module(false);
    let win_kept = CodeGen::new(&win_state, false, false, false).kept_entries(&part, &blocks);
    assert!(
        !win_kept.keeps(0x1005),
        "Win32 native must keep dropping ordinary call return address 0x1005"
    );
}

/// R7 (issue 2309): under `TC_ATOMICS=1`, flat DOS `xchg` and `lock add` stay plain loads/stores
/// (no `Op::Swap`/`Op::Locked`) so `--vga-planar` routes accesses to 0xA0000 through the VGA
/// planar helpers, while Win32 `xchg` still emits `Op::Swap` / `@tcir_xchg`.
#[test]
fn dos_xchg_and_lock_stay_plain_under_tc_atomics() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    // xchg [0xA0000], al; ret / lock add [0xA0000], al; ret
    let xchg_code: [(u32, &[u8]); 1] = [(0x1000, &[0x86, 0x05, 0x00, 0x00, 0x0a, 0x00, 0xc3])];
    let lock_code: [(u32, &[u8]); 1] =
        [(0x1000, &[0xf0, 0x00, 0x05, 0x00, 0x00, 0x0a, 0x00, 0xc3])];
    let part = partition(&[(0x1000, &[0x1000])], &[]);

    let is_atomic = |o: &ir::Op| matches!(o, ir::Op::Swap { .. } | ir::Op::Locked { .. });

    super::ATOMICS_TEST.set(Some(true));
    let mut dos_state = module(true);
    dos_state.vga_planar = true;
    let xchg_blocks = super::tests::blocks32(&xchg_code);
    let lock_blocks = super::tests::blocks32(&lock_code);
    let dos_xchg = CodeGen::new(&dos_state, false, false, false)
        .try_ir(&part.funcs[0], &part, &xchg_blocks)
        .unwrap();
    let dos_lock = CodeGen::new(&dos_state, false, false, false)
        .try_ir(&part.funcs[0], &part, &lock_blocks)
        .unwrap();
    let win_state = module(false);
    let win_xchg = CodeGen::new(&win_state, false, false, false)
        .try_ir(&part.funcs[0], &part, &xchg_blocks)
        .unwrap();
    super::ATOMICS_TEST.set(None);

    assert_eq!(count(&dos_xchg, is_atomic), 0, "flat DOS xchg stays plain");
    assert_eq!(
        count(&dos_lock, is_atomic),
        0,
        "flat DOS lock add stays plain"
    );
    assert_eq!(count(&win_xchg, is_atomic), 1, "Win32 xchg is atomic");

    let dos_ll = crate::llvm::module_tc_dos_planar(
        &[&dos_xchg],
        &|_| None,
        false,
        None,
        crate::llvm::Addresses::Flat,
        true,
    );
    assert!(!dos_ll.contains("call i32 @tcir_xchg("), "{dos_ll}");
    assert!(
        dos_ll.contains("call i32 @tcir_vga_read_1(")
            && dos_ll.contains("call void @tcir_vga_write_1("),
        "flat DOS planar xchg must go through VGA helpers: {dos_ll}"
    );
    let win_ll = crate::llvm::module_tc(&[&win_xchg], &|_| None);
    assert!(win_ll.contains("call i32 @tcir_xchg("), "{win_ll}");
}

/// R7 (issues 1767, 891): in flat DOS IR, `lss esp` adds `SegBase(SS)` while `lss eax` loads the
/// raw offset without `SegBase`; `mov ss, dx; mov esp, eax` pairs only when immediately adjacent
/// in the same block.
#[test]
fn lss_and_mov_ss_stack_switch_rules() {
    // lss esp, [0x442400]; ret vs lss eax, [0x442400]; ret
    let lss_esp = lower(&[(0x1000, &[0x0f, 0xb2, 0x25, 0x00, 0x24, 0x44, 0x00, 0xc3])]);
    assert_eq!(count(&lss_esp, is_base), 1, "lss esp must add SS base");
    let lss_eax = lower(&[(0x1000, &[0x0f, 0xb2, 0x05, 0x00, 0x24, 0x44, 0x00, 0xc3])]);
    assert_eq!(count(&lss_eax, is_base), 0, "lss eax must load raw offset");

    // Adjacent `mov ss, dx; mov esp, eax; ret` adds SS base.
    let adj = lower(&[(0x1000, &[0x8e, 0xd2, 0x89, 0xc4, 0xc3])]);
    assert_eq!(
        count(&adj, is_base),
        1,
        "adjacent mov ss; mov esp must add SS base"
    );
    // Separated by nop: `mov ss, dx; nop; mov esp, eax; ret` does NOT add SS base.
    let gap = lower(&[(0x1000, &[0x8e, 0xd2, 0x90, 0x89, 0xc4, 0xc3])]);
    assert_eq!(
        count(&gap, is_base),
        0,
        "non-adjacent mov ss; nop; mov esp must not add SS base"
    );
    // Across a jump into another block: `mov ss, dx; jmp 0x1010` / `0x1010: mov esp, eax; ret`.
    let xblk = lower(&[
        (0x1000, &[0x8e, 0xd2, 0xeb, 0x0c]),
        (0x1010, &[0x89, 0xc4, 0xc3]),
    ]);
    assert_eq!(
        count(&xblk, is_base),
        0,
        "cross-block mov ss -> mov esp must not add SS base"
    );
}

/// R7 (issue 1502 & `tests_addr16`): `67 F3 6E` (`addr16 rep outsb`) sets `STR_ADDR16` on
/// `Op::Dos { id: STR_IO }`, while `F3 6E` clears it; `67 26 lea eax, es:[bx+1]` adds no segment
/// base, while `67 26 cmp byte ptr es:[bx], 77h` adds `SegBase(ES)`.
#[test]
fn addr16_rep_outsb_and_lea_rules() {
    let str_io_flags = |bytes: &[u8]| -> u32 {
        let r = lower(&[(0x1000, bytes)]);
        for b in &r.blocks {
            for op in &b.ops {
                if let ir::Op::Dos {
                    id: runtime::tcir_dos::STR_IO,
                    a,
                    ..
                } = *op
                    && let ir::Op::Const(how) = b.ops[a as usize]
                {
                    return how;
                }
            }
        }
        panic!("missing STR_IO op for {bytes:x?}");
    };
    let how16 = str_io_flags(&[0x67, 0xf3, 0x6e, 0xc3]);
    let how32 = str_io_flags(&[0xf3, 0x6e, 0xc3]);
    assert_ne!(
        how16 & runtime::tcir_dos::STR_ADDR16,
        0,
        "67 F3 6E must set STR_ADDR16: {how16:#x}"
    );
    assert_eq!(
        how32 & runtime::tcir_dos::STR_ADDR16,
        0,
        "F3 6E must clear STR_ADDR16: {how32:#x}"
    );

    // 67 26 8D 47 01: lea eax, es:[bx+1] -> no SegBase; 67 26 80 3F 77: cmp es:[bx], 77h -> SegBase.
    let lea16 = lower(&[(0x1000, &[0x67, 0x26, 0x8d, 0x47, 0x01, 0xc3])]);
    assert_eq!(count(&lea16, is_base), 0, "67 26 lea takes no segment base");
    let cmp16 = lower(&[(0x1000, &[0x67, 0x26, 0x80, 0x3f, 0x77, 0xc3])]);
    assert_eq!(count(&cmp16, is_base), 1, "67 26 cmp es:[bx] adds ES base");
}

/// F6 (ticket 2743): the seven `lock` memory forms that IR leaves to interpreter steps
/// (`not`, `neg`, `adc`, `sbb`, `bts`, `btr`, `btc`) lower cleanly via `Kind::Step` in both
/// 32-bit Windows and flat DOS IR mode without refusing the function or stopping.
#[test]
fn f6_lock_step_forms_lower_in_win32_and_flat_dos() {
    let steps = super::tcir_steps::Steps::default();
    let cases: [(&str, &[u8]); 7] = [
        ("lock not [ecx]", &[0xf0, 0xf7, 0x11]),
        ("lock neg [ecx]", &[0xf0, 0xf7, 0x19]),
        ("lock adc [ecx], eax", &[0xf0, 0x11, 0x01]),
        ("lock sbb [ecx], eax", &[0xf0, 0x19, 0x01]),
        ("lock bts [ecx], eax", &[0xf0, 0x0f, 0xab, 0x01]),
        ("lock btr [ecx], eax", &[0xf0, 0x0f, 0xb3, 0x01]),
        ("lock btc [ecx], eax", &[0xf0, 0x0f, 0xbb, 0x01]),
    ];
    for flat_dos in [false, true] {
        for (name, op) in cases {
            let mut full = op.to_vec();
            full.push(0xc3);
            let blocks = super::tests::blocks32(&[(0x1000, &full)]);
            let first = match &blocks[&0x1000].ty {
                crate::BlockType::Instrs(is) => &is[0].iced,
                _ => panic!("expected instrs"),
            };
            assert!(
                !super::tcir_steps::lowered(first, None, flat_dos),
                "{name} (flat_dos={flat_dos}) should be stepped rather than lowered directly"
            );
            assert!(
                steps.comes_back(first, None, flat_dos),
                "{name} (flat_dos={flat_dos}) must be a supported Kind::Step form"
            );
            let mut state = module(flat_dos);
            state.ir_steps = Some(super::Steps::default());
            let next_pc = 0x1000 + op.len() as u32;
            let code_blks = super::tests::blocks32(&[(0x1000, op), (next_pc, &[0xc3])]);
            let part = partition(&[(0x1000, &[0x1000, next_pc])], &[]);
            let r = CodeGen::new(&state, false, false, false)
                .try_ir(&part.funcs[0], &part, &code_blks)
                .unwrap_or_else(|e| panic!("{name} (flat_dos={flat_dos}) refused: {e:x?}"));
            assert!(
                r.blocks.iter().any(|b| b.ops.iter().any(|o| matches!(
                    o,
                    ir::Op::Br(ir::Target::Out(ir::Exit {
                        kind: ir::EXIT_TRAP,
                        ..
                    }))
                ))),
                "{name} (flat_dos={flat_dos}) should emit a step Trap exit"
            );
        }
    }
}

/// F6 (`TC_FOLD_LOW` / `guest-fold`): 32-bit Windows IR mode folds guest addresses to the low
/// 512 MiB (`& 0x1fffffff`) and emits `ir_mode_check!(fold ABI)` across portable, native, and
/// wasm32 LLVM outputs.
#[test]
fn f6_fold_low_emits_folded_ir_and_mode_check() {
    // 0x1000: mov eax, [ecx]; mov [edx], eax; ret
    let code: [(u32, &[u8]); 1] = [(0x1000, &[0x8b, 0x01, 0x89, 0x02, 0xc3])];
    let blocks = super::tests::blocks32(&code);
    let part = partition(&[(0x1000, &[0x1000])], &[]);

    for fold_low in [false, true] {
        let state = module(false);
        let mut cg = CodeGen::new(&state, false, false, false);
        cg.fold_low = fold_low;
        let mut ir = super::tcir::Ir::default();
        let f = &part.funcs[0];
        let r = cg.try_ir(f, &part, &blocks).unwrap();
        cg.gen_ir_wrapper(f, &part, crate::llvm::tc_return_leaf(&r));
        ir.regions.push(r);
        let dir = std::env::temp_dir().join(format!(
            "tc-ir-fold-{}-{}",
            std::process::id(),
            fold_low as u8
        ));
        std::fs::create_dir_all(&dir).unwrap();
        cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None)
            .unwrap();
        for suffix in ["ir/t_1000.ll", "ir/t_1000.ll-x86_64", "ir/t_1000.ll-wasm32"] {
            let ll = std::fs::read_to_string(dir.join(suffix)).unwrap();
            assert_eq!(
                ll.contains("and i32") && ll.contains("536870911"),
                fold_low,
                "fold_low={fold_low} {suffix}:\n{ll}"
            );
        }
        let want_check = if fold_low {
            format!(
                "runtime::ir_mode_check!(fold {});\n",
                runtime::exit_kind::ABI
            )
        } else {
            format!("runtime::ir_mode_check!({});\n", runtime::exit_kind::ABI)
        };
        assert!(
            cg.buf.contains(&want_check),
            "fold_low={fold_low}: want {want_check:?} in {}",
            cg.buf
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
