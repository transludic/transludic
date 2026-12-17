//! The services that were stubs: DPMI 0301h/0302h (call a real-mode procedure), the mouse
//! driver's cursor, event handler, ratios and sensitivity (int 33h), the PC speaker (port
//! 61h), VBE banked modes (4F02h without bit 14, 4F05h, the window function), int 1Ah 01h,
//! int 21h 37h, the BIOS data area, and the ports of devices this machine doesn't have.
//! References: the DPMI 0.9 specification; RBIL INT 33, INT 1A/AH=01h, INT 21/AH=37h, the BIOS
//! data area (MEMORY.LST); VBE Core Functions 2.0 (4F05h, WinFuncPtr); the 8254 and port 61h.

use std::cell::RefCell;

use runtime::{Cont, ContFn, RETURN_FROM_X86_ADDR32, Regs};

use super::*;
use crate::flat::bios::{int1a, int10, int33, mouse_events};
use crate::flat::dpmi::{callback_address, int31};
use crate::flat::hw::{port_in, port_out};
use crate::flat::int21::int21;

/// A far procedure (returns with retf) and an interrupt-style one (iret), as the program's
/// code: they record the registers they were called with.
const FAR_PROC: u32 = 0x1000;
const IRET_PROC: u32 = 0x1100;

thread_local! {
    static CALLS: RefCell<Vec<(u32, Regs)>> = const { RefCell::new(Vec::new()) };
}

/// The mouse pointer's position.
fn pos() -> (i32, i32) {
    let st = state();
    (st.mouse.x, st.mouse.y)
}

fn calls() -> Vec<(u32, Regs)> {
    CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// Builtins run with the caller's return address already taken and the runtime's marker
/// pushed in its place: pop that, then the rest of the frame (cs; and eflags for iret).
fn far_proc(ctx: &mut Context) -> Cont {
    ctx.pop32();
    CALLS.with(|c| c.borrow_mut().push((FAR_PROC, ctx.cpu.regs)));
    ctx.pop32(); // cs
    Cont(Context::return_from_x86, 0)
}

fn iret_proc(ctx: &mut Context) -> Cont {
    ctx.pop32();
    CALLS.with(|c| c.borrow_mut().push((IRET_PROC, ctx.cpu.regs)));
    // The procedure answers in the call structure at ES:EDI (eax at +1Ch).
    let at = ctx.seg_base(0).wrapping_add(ctx.cpu.regs.edi);
    ctx.memory.write::<u32>(at + 0x1c, 0xcafe);
    ctx.pop32(); // cs
    ctx.pop32(); // eflags
    Cont(Context::return_from_x86, 0)
}

static BLOCKS: [(u32, ContFn); 3] = [
    (FAR_PROC, far_proc),
    (IRET_PROC, iret_proc),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

/// A context with the real-mode setup a program starts with (IVT, BIOS data area) and the
/// procedures above, and a stack.
fn machine() -> Context {
    let mut c = ctx_with(&BLOCKS);
    crate::flat::setup_real_mode(&mut c.memory, "", "C:\\TEST.EXE");
    c.cpu.regs.esp = 0x8000;
    c.cpu.regs.ss = SEL_DATA;
    c
}

/// A real-mode call structure at 2000h with CS:IP and EAX.
fn rm_call(c: &mut Context, cs: u16, ip: u16, eax: u32) -> u32 {
    let at = 0x2000u32;
    c.memory.bytes[at as usize..at as usize + 0x32].fill(0);
    c.memory.write::<u32>(at + 0x1c, eax);
    c.memory.write::<u16>(at + 0x2a, ip);
    c.memory.write::<u16>(at + 0x2c, cs);
    c.cpu.regs.edi = at;
    c.cpu.regs.set_bx(0);
    c.cpu.regs.set_cx(0);
    at
}

/// 0301h/0302h: the real-mode procedures this machine has. A vector's entry (where the IVT
/// points: here int 21h's, reached by chaining to the old handler) runs its service on the
/// structure's registers; the BIOS's dummy iret returns with them unchanged; a real-mode
/// callback (0303h) runs its protected-mode procedure with ES:EDI its own copy of the
/// structure, whose results come back; the program's own real-mode code can't run (CF set).
#[test]
fn int31_0301_0302_real_mode_calls() {
    run(|| {
        let mut c = machine();
        let (seg, ofs) = (
            c.memory.read::<u16>(0x21 * 4 + 2),
            c.memory.read::<u16>(0x21 * 4),
        );
        for ax in [0x0301u16, 0x0302] {
            let at = rm_call(&mut c, seg, ofs, 0x3000);
            c.cpu.regs.set_ax(ax);
            int31(&mut c);
            assert!(!cf(&c), "{ax:04x}h");
            assert_eq!(c.memory.read::<u32>(at + 0x1c) & 0xffff, 0x1406, "DOS 6.20");
        }
        let at = rm_call(&mut c, 0xf000, 0xff53, 0x1234);
        c.cpu.regs.set_ax(0x0302);
        int31(&mut c);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u32>(at + 0x1c), 0x1234);
        // A callback to IRET_PROC, its structure at 3000h.
        c.cpu.regs.esi = IRET_PROC;
        c.cpu.regs.edi = 0x3000;
        c.cpu.regs.set_ax(0x0303);
        int31(&mut c);
        assert!(!cf(&c));
        let (cs, ip) = (c.cpu.regs.get_cx(), c.cpu.regs.get_dx());
        assert_eq!((cs, ip), callback_address(0));
        let at = rm_call(&mut c, cs, ip, 0x55aa);
        c.memory.write::<u32>(at + 0x10, 0x77); // ebx
        c.memory.write::<u16>(at + 0x2e, 0x0100); // sp
        c.memory.write::<u16>(at + 0x30, 0x1234); // ss
        c.memory.write::<u16>(0x12440, 0xbeef); // the real-mode stack's top word
        let esp = c.cpu.regs.esp;
        c.cpu.regs.set_ax(0x0301);
        int31(&mut c);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.esp, esp);
        let seen = calls();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].1.edi, 0x3000, "ES:EDI = its structure");
        // The real-mode stack through DS:ESI reads the same word whether the code applies DS's
        // base (the interpreter) or takes DS as base 0 (translated flat-DOS code, issue 540).
        let r = &seen[0].1;
        assert_eq!(runtime::dos::seg_base_of(r.ds), 0, "DS has base 0");
        assert_eq!(
            c.memory.read::<u16>(r.esi),
            0xbeef,
            "[esi] is SS:SP's top word"
        );
        assert_eq!(r.es, SEL_DATA, "ES = the structure's (flat) selector");
        // A structure selector that isn't flat: ES:EDI is the flat selector and its linear
        // address, which [edi] and es:[edi] both reach.
        let sel = 0x1ff0 & !7 | 7;
        runtime::dos::set_seg_base(sel, 0x2800);
        let entry = state().callbacks[0];
        let (psel, pofs, _, _) = entry.expect("callback 0");
        state().callbacks[0] = Some((psel, pofs, sel, 0x800));
        let at = rm_call(&mut c, cs, ip, 0x55aa);
        c.memory.write::<u32>(at + 0x10, 0x77); // ebx
        c.cpu.regs.set_ax(0x0301);
        int31(&mut c);
        assert!(!cf(&c));
        let seen = calls();
        assert_eq!((seen[0].1.es, seen[0].1.edi), (SEL_DATA, 0x3000));
        assert_eq!(
            c.memory.read::<u32>(at + 0x1c),
            0xcafe,
            "its answer comes back"
        );
        assert_eq!(
            c.memory.read::<u32>(0x3000 + 0x10),
            0x77,
            "a copy of the caller's"
        );
        assert_eq!(
            c.memory.read::<u32>(at + 0x1c),
            0xcafe,
            "its answer comes back"
        );
        // Code of the program's own in conventional memory.
        rm_call(&mut c, 0x2345, 0x0010, 0);
        c.cpu.regs.set_ax(0x0301);
        int31(&mut c);
        assert!(cf(&c));
    });
}

/// VBE banked modes: 4F02h without bit 14 sets the mode with window A at A0000h; 4F05h BH=0
/// moves the window to bank DX (64 KB units; what was written through it lands in the
/// framebuffer, the new bank's contents show in it), BH=1 reads it back; a bank past video
/// memory fails (014Fh); 4F01h's WinFuncPtr points at a far return, which DPMI 0301h runs as
/// 4F05h; 4F03h reports the mode without bit 14.
#[test]
fn int10_4f02_4f05_banked_vbe() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.set_ax(0x4f02);
        c.cpu.regs.set_bx(0x0101);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        c.cpu.regs.set_ax(0x4f03);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 0x0101);
        let lfb = crate::flat::vga::LFB_BASE as usize;
        c.memory.bytes[0xa0000..0xb0000].fill(0x11);
        c.memory.bytes[lfb + 0x10000..lfb + 0x20000].fill(0x22);
        c.cpu.regs.set_ax(0x4f05);
        c.cpu.regs.set_bx(0x0000);
        c.cpu.regs.set_dx(1);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        assert!(
            c.memory.bytes[lfb..lfb + 0x10000]
                .iter()
                .all(|&b| b == 0x11),
            "bank 0 kept"
        );
        assert!(
            c.memory.bytes[0xa0000..0xb0000].iter().all(|&b| b == 0x22),
            "bank 1 shown"
        );
        c.cpu.regs.set_ax(0x4f05);
        c.cpu.regs.set_bx(0x0100);
        c.cpu.regs.set_dx(0);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_ax(), c.cpu.regs.get_dx()), (0x004f, 1));
        c.cpu.regs.set_ax(0x4f05);
        c.cpu.regs.set_bx(0x0000);
        c.cpu.regs.set_dx(1000);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x014f);
        // The window function through DPMI 0301h: to bank 2.
        c.cpu.regs.set_ax(0x4f01);
        c.cpu.regs.set_cx(0x101);
        c.cpu.regs.edi = 0x4000;
        int10(&mut c);
        let far = c.memory.read::<u32>(0x400c);
        let (seg, ofs) = ((far >> 16) as u16, far as u16);
        assert_ne!(far, 0);
        assert_eq!(
            c.memory.read::<u8>(seg as u32 * 16 + ofs as u32),
            0xcb,
            "retf"
        );
        let at = rm_call(&mut c, seg, ofs, 0x9999_0000);
        c.memory.write::<u32>(at + 0x10, 0x0000); // bx: set window A
        c.memory.write::<u32>(at + 0x14, 2); // dx
        c.cpu.regs.set_ax(0x0301);
        int31(&mut c);
        assert!(!cf(&c));
        assert_eq!(state().vga.vesa.unwrap().bank, 2);
        assert_eq!(
            c.memory.read::<u32>(at + 0x1c),
            0x9999_0000,
            "eax as it was"
        );
    });
}

/// int 1Ah 01h sets the tick count (CX:DX): 00h then counts on from it (here within a few
/// ticks), and the BIOS data area's count (0040:006Ch) is it.
#[test]
fn int1a_01_set_ticks() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.set_ax(0x0100);
        c.cpu.regs.set_cx(0x0001);
        c.cpu.regs.set_dx(0x2345);
        int1a(&mut c);
        assert_eq!(c.memory.read::<u32>(0x46c), 0x1_2345);
        c.cpu.regs.set_ax(0x0000);
        int1a(&mut c);
        let t = (c.cpu.regs.get_cx() as u32) << 16 | c.cpu.regs.get_dx() as u32;
        assert!((0x1_2345..0x1_2345 + 18 * 600).contains(&t), "{t:#x}");
    });
}

/// int 21h 37h: 00h gets the switch character (DL = '/'), 01h sets it, 02h the device
/// prefix flag (DL nonzero: not needed), 03h accepted; AL = 00h; another AL: FFh.
#[test]
fn int21_37_switchar() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.eax = 0x3700;
        int21(&mut c);
        assert_eq!((c.cpu.regs.get_al(), c.cpu.regs.get_dl()), (0, b'/'));
        c.cpu.regs.eax = 0x3701;
        c.cpu.regs.set_dl(b'-');
        int21(&mut c);
        c.cpu.regs.eax = 0x3700;
        int21(&mut c);
        assert_eq!(c.cpu.regs.get_dl(), b'-');
        c.cpu.regs.eax = 0x3702;
        int21(&mut c);
        assert_ne!(c.cpu.regs.get_dl(), 0);
        c.cpu.regs.eax = 0x3703;
        int21(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0);
        c.cpu.regs.eax = 0x3709;
        int21(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0xff);
    });
}

/// The mouse cursor (int 33h 0001h/0002h, 0009h): hidden after a reset; shown when the flag
/// counts up to 0 (0001h doesn't go past 0, so one 0002h hides it again); 0009h sets the
/// shape and hot spot from ES:EDX; drawn over a mode 13h frame at x/2, y less the hot spot,
/// the screen mask clearing and the cursor mask XORing 0Fh.
#[test]
fn int33_cursor() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        assert!(state().mouse.cursor().is_none());
        for _ in 0..2 {
            c.cpu.regs.set_ax(0x0001);
            int33(&mut c);
        }
        assert!(state().mouse.cursor().is_some());
        c.cpu.regs.set_ax(0x0002);
        int33(&mut c);
        assert!(
            state().mouse.cursor().is_none(),
            "one hide after two shows hides it"
        );
        c.cpu.regs.set_ax(0x0001);
        int33(&mut c);
        // A 2x2 block cursor, hot spot (1, 1).
        let mut masks = [0xffffu16; 32];
        masks[16..].fill(0);
        masks[0] = 0x3fff;
        masks[1] = 0x3fff;
        masks[16] = 0xc000;
        masks[17] = 0x4000;
        for (i, m) in masks.iter().enumerate() {
            c.memory.write::<u16>(0x5000 + i as u32 * 2, *m);
        }
        c.cpu.regs.set_ax(0x0009);
        c.cpu.regs.set_bx(1);
        c.cpu.regs.set_cx(1);
        c.cpu.regs.edx = 0x5000;
        int33(&mut c);
        c.cpu.regs.set_ax(0x0004);
        c.cpu.regs.set_cx(20); // pixel 10
        c.cpu.regs.set_dx(5);
        int33(&mut c);
        let (at, shape) = state().mouse.cursor().unwrap();
        assert_eq!(at, (9, 4));
        let mut frame = vec![0x33u8; 320 * 200];
        crate::flat::vga::draw_cursor(&mut frame, 320, 200, at, &shape);
        let px = |x: usize, y: usize| frame[y * 320 + x];
        assert_eq!(
            (px(9, 4), px(10, 4), px(9, 5), px(10, 5)),
            (0x0f, 0x0f, 0x00, 0x0f)
        );
        assert_eq!((px(11, 4), px(9, 6)), (0x33, 0x33), "outside: untouched");
        // At the edge: clipped, no panic.
        crate::flat::vga::draw_cursor(&mut frame, 320, 200, (318, 198), &shape);
    });
}

/// int 33h 000Ch: the event handler (ES:EDX, a far procedure) is called for the events in
/// its mask (CX) with AX = the events, BX the buttons, CX/DX the position, SI/DI the motion
/// counters; not for events outside the mask; a mask of 0 removes it.
#[test]
fn int33_000c_event_handler() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        c.cpu.regs.set_ax(0x000c);
        c.cpu.regs.set_cx(0x0002); // left press only
        c.cpu.regs.edx = FAR_PROC;
        int33(&mut c);
        calls();
        state().mouse.motion_at(4, 0, 0);
        mouse_events(&mut c);
        assert!(calls().is_empty(), "motion isn't in the mask");
        state().mouse.button(0, true);
        let esp = c.cpu.regs.esp;
        c.cpu.regs.ebp = 0x1234_5678;
        mouse_events(&mut c);
        assert_eq!(c.cpu.regs.esp, esp);
        assert_eq!(c.cpu.regs.ebp, 0x1234_5678, "the program's registers kept");
        let seen = calls();
        assert_eq!(seen.len(), 1);
        let r = seen[0].1;
        let (x, y) = pos();
        assert_eq!(r.eax & 0xffff, 0x0002);
        assert_eq!(r.ebx & 0xffff, 1);
        assert_eq!((r.ecx & 0xffff, r.edx & 0xffff), (x as u32, y as u32));
        assert_eq!(r.esi & 0xffff, 4);
        // Mask 0: no handler.
        c.cpu.regs.set_ax(0x000c);
        c.cpu.regs.set_cx(0);
        int33(&mut c);
        state().mouse.button(0, false);
        mouse_events(&mut c);
        assert!(calls().is_empty());
    });
}

/// int 33h 000Fh (mickeys per 8 pixels), 0013h (double-speed threshold), 001Ah/001Bh
/// (sensitivity): the pointer moves by the motion scaled by the ratios relative to their
/// defaults (8, 16) and by the sensitivity (50 = 1x), doubled above the threshold; the
/// motion counters count the motion as it is.
#[test]
fn int33_000f_0013_001a_motion_scaling() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        let start = pos();
        // Defaults: 1:1 (slowly: below the threshold).
        state().mouse.motion_at(10, 10, 0);
        state().mouse.motion_at(0, 0, 10_000);
        assert_eq!(pos(), (start.0 + 10, start.1 + 10));
        // 16 mickeys per 8 pixels horizontally: half; 8 vertically: twice.
        c.cpu.regs.set_ax(0x000f);
        c.cpu.regs.set_cx(16);
        c.cpu.regs.set_dx(8);
        int33(&mut c);
        let p = pos();
        state().mouse.motion_at(10, 10, 20_000);
        assert_eq!(pos(), (p.0 + 5, p.1 + 20));
        // Back to the defaults; sensitivity 100 horizontally: twice.
        c.cpu.regs.set_ax(0x000f);
        c.cpu.regs.set_cx(8);
        c.cpu.regs.set_dx(16);
        int33(&mut c);
        c.cpu.regs.set_ax(0x001a);
        c.cpu.regs.set_bx(100);
        c.cpu.regs.set_cx(50);
        c.cpu.regs.set_dx(50);
        int33(&mut c);
        c.cpu.regs.set_ax(0x001b);
        int33(&mut c);
        assert_eq!(
            (
                c.cpu.regs.get_bx(),
                c.cpu.regs.get_cx(),
                c.cpu.regs.get_dx()
            ),
            (100, 50, 50)
        );
        let p = pos();
        state().mouse.motion_at(10, 0, 30_000);
        assert_eq!(state().mouse.x, p.0 + 20);
        // Threshold 10 mickeys a second: 10 mickeys in 100 ms is 100/s, doubled.
        c.cpu.regs.set_ax(0x001a);
        c.cpu.regs.set_bx(50);
        int33(&mut c);
        c.cpu.regs.set_ax(0x0013);
        c.cpu.regs.set_dx(10);
        int33(&mut c);
        let p = state().mouse.x;
        state().mouse.motion_at(10, 0, 30_100);
        assert_eq!(state().mouse.x, p + 20);
        assert_eq!(state().mouse.threshold, 10);
        // The motion counters: the raw mickeys.
        c.cpu.regs.set_ax(0x000b);
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_cx() as i16, 40);
    });
}

/// Port 61h and the PC speaker: with the gate and the speaker data on and channel 2 in
/// square-wave mode, the speaker sounds PIT_HZ / count (here 1193182 / 1193 = 1000 Hz),
/// mixed into the output; off when either bit clears.
#[test]
fn port_61_speaker_tone() {
    run(|| {
        let mut c = machine();
        port_out(&mut c, 0x43, 8, 0xb6);
        port_out(&mut c, 0x42, 8, 1193 & 0xff);
        port_out(&mut c, 0x42, 8, 1193 >> 8);
        assert_eq!(state().sb.speaker, None);
        port_out(&mut c, 0x61, 8, 0x03);
        assert_eq!(state().sb.speaker, Some(1000));
        assert_eq!(port_in(&mut c, 0x61, 8) & 3, 3);
        port_out(&mut c, 0x61, 8, 0x01);
        assert_eq!(state().sb.speaker, None);
    });
}

/// The BIOS data area a program starts with: no serial or parallel ports (0400h-040Dh 0),
/// an empty keyboard buffer (head = tail = 001Eh, bounds 001Eh-003Eh), text mode's page
/// size and character height, EGA/VGA info; mode 13h then records its page size (FA00h) and
/// 8-line characters.
#[test]
fn bios_data_area() {
    run(|| {
        let mut c = machine();
        let m = &c.memory;
        assert!((0x400..0x40e).step_by(2).all(|a| m.read::<u16>(a) == 0));
        assert_eq!((m.read::<u16>(0x41a), m.read::<u16>(0x41c)), (0x1e, 0x1e));
        assert_eq!((m.read::<u16>(0x480), m.read::<u16>(0x482)), (0x1e, 0x3e));
        assert_eq!(
            (
                m.read::<u16>(0x44c),
                m.read::<u16>(0x44e),
                m.read::<u8>(0x462)
            ),
            (4000, 0, 0)
        );
        assert_eq!(m.read::<u16>(0x485), 16);
        assert_eq!(m.read::<u8>(0x487), 0x60);
        // Floppy, math coprocessor (bit 1, issue 1730), 80x25 color.
        assert_eq!(m.read::<u16>(0x410), 0x0023);
        c.cpu.regs.set_ax(0x0013);
        int10(&mut c);
        assert_eq!(
            (c.memory.read::<u16>(0x44c), c.memory.read::<u16>(0x485)),
            (0xfa00, 8)
        );
    });
}

/// Devices this machine doesn't have read FFh (an empty bus) and take writes: the
/// monochrome adapter, SVGA chipsets' extension registers, the 8514/A, the Super I/O; port
/// F0h (the FPU busy latch) takes writes.
#[test]
fn ports_absent_devices() {
    run(|| {
        let mut c = machine();
        for p in [
            0x3b4u16, 0x3b5, 0x3cd, 0x3d7, 0x3df, 0x1cf, 0x42ec, 0x52ec, 0x4f, 0x14,
        ] {
            assert_eq!(port_in(&mut c, p, 8), 0xff, "{p:x}");
        }
        for p in [
            0x3b4u16, 0x3b8, 0x3bf, 0x3cd, 0x3d6, 0x3de, 0x1ce, 0x46e8, 0x103, 0x4e, 0xf0, 0x3cc,
        ] {
            port_out(&mut c, p, 8, 0);
        }
        assert_eq!(
            port_in(&mut c, 0x3cc, 8),
            0x63,
            "3CCh still reads the misc output"
        );
    });
}

/// int 10h's absent extensions: 5F00h (Chips & Technologies, Realtek) and 6F00h (Video7, BX
/// = 0000h in) leave the registers as they were, so their installation checks fail (no AL =
/// 5Fh, no BX = 'V7'); FAh (the EGA Register Interface Library's interrogate) answers BX =
/// 0000h, not present; F1h (write one register) changes nothing.
#[test]
fn int10_5f_6f_f1_fa_absent_extensions() {
    run(|| {
        let mut c = machine();
        for ax in [0x5f00u16, 0x6f00, 0xf100] {
            c.cpu.regs.eax = ax as u32;
            c.cpu.regs.ebx = 0;
            c.cpu.regs.edx = 0x0008;
            let before = c.cpu.regs;
            int10(&mut c);
            assert_eq!(
                (
                    c.cpu.regs.eax,
                    c.cpu.regs.ebx,
                    c.cpu.regs.ecx,
                    c.cpu.regs.edx
                ),
                (before.eax, before.ebx, before.ecx, before.edx),
                "{ax:04x}h"
            );
        }
        assert_ne!(c.cpu.regs.get_bx(), 0x5637);
        c.cpu.regs.eax = 0xfa00;
        c.cpu.regs.ebx = 0x1234;
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 0);
    });
}

/// The user interrupts (60h-67h): with no handler installed, nothing (no resident driver,
/// registers unchanged); with the program's own handler (int 21h 25h), it runs.
#[test]
fn dispatch_user_interrupts() {
    run(|| {
        let mut c = machine();
        c.cpu.regs.eax = 0x0688;
        crate::flat::interrupt(&mut c, 0x66, 0);
        assert_eq!(c.cpu.regs.eax, 0x0688);
        assert!(calls().is_empty());
        c.cpu.regs.eax = 0x2566;
        c.cpu.regs.edx = IRET_PROC;
        int21(&mut c);
        c.cpu.regs.edi = 0x6000; // IRET_PROC answers at ES:EDI
        c.cpu.regs.eax = 0x0688;
        crate::flat::interrupt(&mut c, 0x66, 0);
        let seen = calls();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].1.eax, 0x0688);
        assert_eq!(c.memory.read::<u32>(0x6000 + 0x1c), 0xcafe);
    });
}

/// The parallel ports (378h-37Ah, 278h-27Ah, 3BCh-3BEh): none here (the BIOS data area's LPT
/// bases are 0): reads are FFh, writes are taken.
#[test]
fn ports_no_parallel_port() {
    run(|| {
        let mut c = machine();
        assert_eq!(c.memory.read::<u16>(0x408), 0, "no LPT1");
        for p in [
            0x278u16, 0x279, 0x27a, 0x378, 0x379, 0x37a, 0x3bc, 0x3bd, 0x3be,
        ] {
            port_out(&mut c, p, 8, 0x55);
            assert_eq!(port_in(&mut c, p, 8), 0xff, "{p:x}");
        }
        assert_eq!(
            (c.memory.read::<u8>(0x417), c.memory.read::<u8>(0x418)),
            (0, 0)
        );
        assert_eq!(c.memory.read::<u16>(0x404), 0, "no COM3");
    });
}
