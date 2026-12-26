//! Real-mode C start-up on the loader's PSP: Microsoft C's `_setargv` and the frame its `main`
//! reads argc and argv through (issue 1527).

use super::*;
use runtime::{Cont, EXEData};

/// The program's PSP segment here (as real.rs's arena tests).
const APSP: u16 = 0x2100;

fn dummy_entry(_: &mut Context) -> Cont {
    Cont(dummy_entry, 0)
}

/// Microsoft C's real-mode start-up (`_setargv`, as in the Fate of Atlantis demo's PLAYFATE.EXE
/// at 17fc:2ACCh) and its `main`'s prologue, transcribed op for op from the block-mode output,
/// on the loader's PSP, environment and command tail (issue 1527): int 21h 30h (AL != 2 takes
/// the environment path); `repne scasb`/`scasb` over PSP:2Ch's block to the program's name
/// (RBIL INT 21/AH=26h: the strings, a NUL, the count word, the name); `lodsb` over PSP:81h
/// counting the arguments, the argv table carved below SP, the strings copied with `stosb`;
/// then the caller's `push argv; push argc; call far` and the callee's `enter 6,0`, which
/// reads argc at [bp+6] and argv at [bp+8]. In 16-bit code ENTER pushes BP (a word) on SS:SP
/// and LEAVE pops it (Intel SDM ENTER, LEAVE: operand size 16), so the frame is the real one.
#[test]
fn real_setargv_and_enter_frame() {
    use runtime::{Rep, segofs};
    run(|| {
        let exe = EXEData {
            image_base: (APSP as u32) << 4,
            resources: 0..0,
            blocks: runtime::CodeMap::EMPTY,
            funcs: runtime::CodeMap::EMPTY,
            init: |_, _, _| {},
            entry_point: Cont(dummy_entry, 0),
        };
        let mut c = crate::load_image(&exe, Some(" s"));
        const DG: u16 = 0x3000; // DGROUP: ds = ss, as the start-up leaves them
        let r = |c: &Context, seg: u16, ofs: u16| c.memory.read::<u16>(segofs(seg, ofs));
        let w = |c: &mut Context, seg: u16, ofs: u16, v: u16| {
            c.memory.write::<u16>(segofs(seg, ofs), v)
        };
        c.cpu.regs.ss = DG;
        c.cpu.regs.ds = DG;
        c.cpu.regs.esp = 0x8000;
        w(&mut c, DG, 0x1fd6, APSP);
        let z = |c: &Context| c.cpu.flags.contains(Flags::ZF);
        // 2ad4: mov ah,30h; int 21h; mov [1FD8h],ax; mov dx,1; cmp al,2; je 2B0Bh
        c.cpu.regs.set_ax(0x3000);
        assert!(crate::service(&mut c, 0x21).is_none());
        let ax = c.cpu.regs.get_ax();
        w(&mut c, DG, 0x1fd8, ax);
        c.cpu.regs.set_dx(1);
        assert_ne!(c.cpu.regs.get_al(), 2, "DOS 3+: the environment path");
        // 2ae2: es = PSP:[2Ch]; [1FFBh] = es; ax = 0; cwd; cx = 8000h; di = 0
        let psp = r(&c, DG, 0x1fd6);
        c.cpu.regs.es = r(&c, psp, 0x2c);
        let es = c.cpu.regs.es;
        w(&mut c, DG, 0x1ffb, es);
        c.cpu.regs.set_ax(0);
        c.cpu.regs.set_dx(0);
        c.cpu.regs.set_cx(0x8000);
        c.cpu.regs.set_di(0);
        // 2af7: repne scasb; scasb; jne 2AF7h
        loop {
            c.rep16(Rep::REPNE, |ctx: &mut Context| ctx.scasb());
            c.scasb();
            if z(&c) {
                break;
            }
        }
        // 2afc: di += 2 (the count word); [1FF9h] = di; cx = FFFFh; repne scasb; not cx; dx = cx
        c.cpu.regs.set_di(c.cpu.regs.get_di().wrapping_add(2));
        let di = c.cpu.regs.get_di();
        w(&mut c, DG, 0x1ff9, di);
        c.cpu.regs.set_cx(0xffff);
        c.rep16(Rep::REPNE, |ctx: &mut Context| ctx.scasb());
        c.cpu.regs.set_cx(!c.cpu.regs.get_cx());
        c.cpu.regs.set_dx(c.cpu.regs.get_cx());
        let name_at = segofs(es, di) as usize;
        assert_eq!(
            &c.memory.bytes[name_at..name_at + c.cpu.regs.get_dx() as usize],
            b"S:\\READ.EXE\0",
            "the program's name, NUL included"
        );
        // 2b0b: di = 1; si = 81h; ds = PSP; count the arguments (no quotes in this tail)
        c.cpu.regs.set_di(1);
        c.cpu.regs.set_si(0x81);
        c.cpu.regs.ds = psp;
        let lods = |c: &mut Context| {
            let ds = c.cpu.regs.ds;
            c.lodsb(ds);
            c.cpu.regs.get_al()
        };
        'count: loop {
            // 2b15: skip blanks; CR or NUL ends
            let al = lods(&mut c);
            match al {
                b' ' | b'\t' => continue,
                b'\r' | 0 => break 'count,
                _ => {}
            }
            // 2b26: inc di; dec si; 2b28: the argument's characters
            c.cpu.regs.set_di(c.cpu.regs.get_di() + 1);
            c.cpu.regs.set_si(c.cpu.regs.get_si() - 1);
            loop {
                match lods(&mut c) {
                    b' ' | b'\t' => continue 'count,
                    b'\r' | 0 => break 'count,
                    b'"' | b'\\' => unreachable!("not in this tail"),
                    _ => c.cpu.regs.set_dx(c.cpu.regs.get_dx() + 1), // 2b41
                }
            }
        }
        // 2b91: ds = ss; [1FF3h] = argc; the table (argc + 1 words) and strings below sp
        c.cpu.regs.ds = c.cpu.regs.ss;
        let argc = c.cpu.regs.get_di();
        w(&mut c, DG, 0x1ff3, argc);
        let mut dx = c.cpu.regs.get_dx().wrapping_add(argc);
        let tbl = (argc + 1) << 1;
        dx = (dx.wrapping_add(tbl).wrapping_add(1)) & !1;
        c.cpu.regs.set_sp(c.cpu.regs.get_sp().wrapping_sub(dx));
        let argv = c.cpu.regs.get_sp();
        w(&mut c, DG, 0x1ff5, argv);
        let mut bx = argv;
        c.cpu.regs.set_di(tbl.wrapping_add(bx));
        c.cpu.regs.es = c.cpu.regs.ss;
        let di = c.cpu.regs.get_di();
        w(&mut c, DG, bx, di);
        bx += 2;
        // 2bb4: lds si,[1FF9h]; copy the name
        c.cpu.regs.ds = r(&c, DG, 0x1ffb);
        c.cpu.regs.set_si(r(&c, DG, 0x1ff9));
        loop {
            let al = lods(&mut c);
            c.stosb();
            if al == 0 {
                break;
            }
        }
        // 2bbe: ds = PSP; si = 81h; copy the arguments
        c.cpu.regs.ds = r(&c, DG, 0x1fd6);
        c.cpu.regs.set_si(0x81);
        'copy: loop {
            let al = lods(&mut c);
            match al {
                b' ' | b'\t' => continue,
                b'\r' | 0 => break 'copy,
                _ => {}
            }
            let di = c.cpu.regs.get_di();
            w(&mut c, DG, bx, di);
            bx += 2;
            c.cpu.regs.set_si(c.cpu.regs.get_si() - 1);
            loop {
                match lods(&mut c) {
                    b' ' | b'\t' => {
                        c.cpu.regs.set_al(0);
                        c.stosb();
                        continue 'copy;
                    }
                    b'\r' | 0 => {
                        c.cpu.regs.set_al(0);
                        c.stosb();
                        break 'copy;
                    }
                    b'"' | b'\\' => unreachable!("not in this tail"),
                    _ => c.stosb(),
                }
            }
        }
        // 2c54: ds = ss; [bx] = 0; return
        c.cpu.regs.ds = c.cpu.regs.ss;
        w(&mut c, DG, bx, 0);
        let str_at = |c: &Context, p: u16| {
            let a = segofs(DG, p) as usize;
            let n = c.memory.bytes[a..].iter().position(|&b| b == 0).unwrap();
            String::from_utf8_lossy(&c.memory.bytes[a..a + n]).into_owned()
        };
        assert_eq!(r(&c, DG, 0x1ff3), 2, "argc");
        assert_eq!(str_at(&c, r(&c, DG, argv)), "S:\\READ.EXE");
        assert_eq!(str_at(&c, r(&c, DG, argv + 2)), "s");
        assert_eq!(r(&c, DG, argv + 4), 0, "argv[argc]");

        // 2886: push [1FF5h]; push [1FF3h]; push cs; call (far) -> the callee's enter 6,0
        c.cpu.regs.set_bp(0x1234);
        let (av, ac) = (r(&c, DG, 0x1ff5), r(&c, DG, 0x1ff3));
        c.push16(av);
        c.push16(ac);
        c.push16(0x17fc);
        c.push16(0x2899);
        let sp_in = c.cpu.regs.get_sp();
        c.enter16(0x6u16, 0x0);
        let bp = c.cpu.regs.get_bp();
        assert_eq!(bp, sp_in - 2, "enter pushes BP as a word");
        assert_eq!(c.cpu.regs.get_sp(), bp - 6);
        assert_eq!(r(&c, DG, bp), 0x1234, "the saved BP at SS:BP");
        // 0823:e56e: mov bx,[bp+8] (argv); cmp [bp+6],si (argc)
        assert_eq!(r(&c, DG, bp.wrapping_add(6)), 2, "argc at [bp+6]");
        let argv = r(&c, DG, bp.wrapping_add(8));
        assert_eq!(
            str_at(&c, r(&c, DG, argv + 2)),
            "s",
            "argv[1] through [bp+8]"
        );
        c.leave16();
        assert_eq!(c.cpu.regs.get_bp(), 0x1234);
        assert_eq!(c.cpu.regs.get_sp(), sp_in);
    });
}

/// The environment block ends with the program's DOS path (RBIL INT 21/AH=4Bh, DOS 3+: after
/// the strings' terminating NUL, a word count of 1 and the full name), the one `load_path` is
/// given: argv[0], and the name SCUMM opens PLAYFATE.000 by (issue 1529).
#[test]
fn real_environment_ends_with_program_path() {
    run(|| {
        let exe = EXEData {
            image_base: (APSP as u32) << 4,
            resources: 0..0,
            blocks: runtime::CodeMap::EMPTY,
            funcs: runtime::CodeMap::EMPTY,
            init: |_, _, _| {},
            entry_point: Cont(dummy_entry, 0),
        };
        let c = crate::load_image_path(&exe, None, "C:\\PLAYFATE.EXE");
        let e = c.memory.read::<u16>((APSP as u32) * 16 + 0x2c);
        let env = &c.memory.bytes[e as usize * 16..];
        let end = env.windows(2).position(|w| w == [0, 0]).unwrap() + 2;
        assert_eq!(&env[end..end + 2], &[1, 0], "the count word");
        assert_eq!(&env[end + 2..end + 2 + 16], b"C:\\PLAYFATE.EXE\0");
    });
}
