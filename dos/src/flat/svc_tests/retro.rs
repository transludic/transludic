//! Fixes from the tc/dos retro review (issues 883-889 and later). References: Ralf Brown's
//! Interrupt List (RBIL) per function, the DPMI 0.9 specification, VBE Core Functions 2.0.

use super::*;
use crate::flat::int21::int21;
use crate::flat::{files, sb};
use runtime::{Cont, ContFn, RETURN_FROM_X86_ADDR32};

/// Call int 21h with eax, and the other registers as set.
fn call(c: &mut Context, eax: u32) {
    c.cpu.regs.eax = eax;
    int21(c);
}

/// int 21h 3Fh/40h with DS:EDX past the end of guest memory: refused as access denied (05h),
/// never a panic; a read of 0 bytes from STDIN takes no key (RBIL INT 21/AH=3Fh, 40h; issue
/// 883).
#[test]
fn int21_3f_40_buffer_past_memory() {
    run(|| {
        let mut c = ctx();
        let past = MEM as u32 + 0x100;
        // Write to the console from past the end.
        c.cpu.regs.set_bx(files::STDOUT);
        c.cpu.regs.ecx = 10;
        c.cpu.regs.edx = past;
        call(&mut c, 0x4000);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 5);
        // Read from STDIN to past the end: refused, the key stays.
        state().bios_keys.push_back((0x1e, b'a'));
        c.cpu.regs.set_bx(files::STDIN);
        c.cpu.regs.ecx = 1;
        c.cpu.regs.edx = past;
        call(&mut c, 0x3f00);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 5);
        // A read of 0 bytes: none read, the key stays.
        c.cpu.regs.ecx = 0;
        c.cpu.regs.edx = 0x1000;
        call(&mut c, 0x3f00);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.eax, 0);
        assert_eq!(state().bios_keys.len(), 1);
        // A real read still works.
        c.cpu.regs.ecx = 1;
        call(&mut c, 0x3f00);
        assert_eq!((cf(&c), c.cpu.regs.eax), (false, 1));
        assert_eq!(c.memory.bytes[0x1000], b'a');
    });
}

/// The 50-byte DPMI real-mode call structure at 2000h: EAX, EBX, EDX, DS and ES set.
fn rm_regs(c: &mut Context, eax: u32, ebx: u32, edx: u32, ds: u16, es: u16) -> u32 {
    let at = 0x2000u32;
    c.memory.bytes[at as usize..at as usize + 0x32].fill(0);
    c.memory.write::<u32>(at + 0x1c, eax);
    c.memory.write::<u32>(at + 0x10, ebx);
    c.memory.write::<u32>(at + 0x14, edx);
    c.memory.write::<u16>(at + 0x24, ds);
    c.memory.write::<u16>(at + 0x22, es);
    c.cpu.regs.edi = at;
    c.cpu.regs.set_bl(0x21);
    c.cpu.regs.set_bh(0);
    c.cpu.regs.set_cx(0);
    at
}

fn int31(c: &mut Context, ax: u16) {
    c.cpu.regs.set_ax(ax);
    crate::flat::dpmi::int31(c);
}

/// int 21h through DPMI 0300h has real-mode semantics (issue 884): 25h sets the IVT entry to
/// the structure's DS:DX (the protected-mode vector stays), 35h reads it back in the
/// structure's ES:BX, 48h allocates conventional memory by segment, 49h frees it (by ES) and
/// fails 09h on a second free.
#[test]
fn int31_0300_int21_real_mode_semantics() {
    run(|| {
        let mut c = ctx();
        crate::flat::setup_bios(&mut c.memory);
        let pm_before = state().pm_vectors[0x60];
        let at = rm_regs(&mut c, 0x2560, 0, 0x0010, 0x1234, 0);
        int31(&mut c, 0x0300);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u16>(0x60 * 4), 0x0010);
        assert_eq!(c.memory.read::<u16>(0x60 * 4 + 2), 0x1234);
        assert_eq!(state().pm_vectors[0x60], pm_before);
        // 35h: ES:BX in the structure.
        rm_regs(&mut c, 0x3560, 0, 0, 0, 0);
        int31(&mut c, 0x0300);
        assert_eq!(c.memory.read::<u16>(at + 0x10), 0x0010);
        assert_eq!(c.memory.read::<u16>(at + 0x22), 0x1234);
        // 48h: 10h paragraphs of conventional memory: a segment below A000h.
        rm_regs(&mut c, 0x4800, 0x10, 0, 0, 0);
        int31(&mut c, 0x0300);
        assert_eq!(c.memory.read::<u16>(at + 0x20) & 1, 0, "CF clear");
        let seg = c.memory.read::<u16>(at + 0x1c);
        assert!((0x100..0xa000).contains(&seg), "{seg:#x}");
        // 49h: freed by ES, then not a block.
        rm_regs(&mut c, 0x4900, 0, 0, 0, seg);
        int31(&mut c, 0x0300);
        assert_eq!(c.memory.read::<u16>(at + 0x20) & 1, 0, "CF clear");
        rm_regs(&mut c, 0x4900, 0, 0, 0, seg);
        int31(&mut c, 0x0300);
        assert_eq!(c.memory.read::<u16>(at + 0x20) & 1, 1, "CF set");
        assert_eq!(c.memory.read::<u16>(at + 0x1c), 9);
    });
}

/// The program's protected-mode int 1Ch handler: counts its calls at 700h, irets.
fn pm_user_tick(ctx: &mut Context) -> Cont {
    ctx.memory.write::<u32>(0x3704, ctx.cpu.regs.esp);
    ctx.pop32();
    let n = ctx.memory.read::<u32>(0x3700);
    ctx.memory.write::<u32>(0x3700, n + 1);
    ctx.pop32(); // cs
    ctx.pop32(); // eflags
    Cont(Context::return_from_x86, 0)
}

const PM_USER_TICK: u32 = 0x40_0100;
const PM_TICK_CALLBACK: u32 = 0x40_0200;

/// A 0303h callback's procedure (for a real-mode int 1Ch handler): counts its calls at 3708h,
/// irets.
fn pm_tick_callback(ctx: &mut Context) -> Cont {
    ctx.pop32();
    let n = ctx.memory.read::<u32>(0x3708);
    ctx.memory.write::<u32>(0x3708, n + 1);
    ctx.pop32(); // cs
    ctx.pop32(); // eflags
    Cont(Context::return_from_x86, 0)
}

static TICK_BLOCKS: [(u32, ContFn); 3] = [
    (PM_USER_TICK, pm_user_tick),
    (PM_TICK_CALLBACK, pm_tick_callback),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

/// The BIOS's timer interrupt calls the user timer tick, int 1Ch, after counting (RBIL INT 08,
/// INT 1C; issue 885): in a flat program, the protected-mode handler the program installed
/// (the default timer, reached from a program's chained handler); none installed, it only
/// counts. At 1800B0h the count starts again at 0 and the midnight flag (0040:0070h) is set.
#[test]
fn timer_calls_user_tick_flat() {
    run(|| {
        let mut c = ctx_with(&TICK_BLOCKS);
        crate::flat::setup_bios(&mut c.memory);
        c.cpu.regs.ss = SEL_DATA;
        let frame = |c: &mut Context| {
            c.cpu.regs.esp = 0x8000;
            c.push32(0x202);
            c.push32(crate::flat::SEL_CODE as u32);
            c.push32(RETURN_FROM_X86_ADDR32);
        };
        frame(&mut c);
        let _ = crate::flat::default_timer(&mut c);
        assert_eq!(c.memory.read::<u32>(0x46c), 1);
        assert_eq!(c.memory.read::<u32>(0x3700), 0, "no handler: none called");
        state().pm_vectors[0x1c] = (crate::flat::SEL_CODE, PM_USER_TICK);
        frame(&mut c);
        let _ = crate::flat::default_timer(&mut c);
        assert_eq!(c.memory.read::<u32>(0x46c), 2);
        assert_eq!(c.memory.read::<u32>(0x3700), 1, "the program's int 1Ch ran");
        assert_eq!(c.cpu.regs.esp, 0x8000, "the frame popped");
        // Chained from a program's int 08h handler on its own stack (outside the host's
        // interrupt stack): the 1Ch handler runs on that stack, below the frame, leaving it
        // whole.
        let frame_at = |c: &mut Context, esp: u32| {
            c.cpu.regs.esp = esp;
            c.push32(0x202);
            c.push32(crate::flat::SEL_CODE as u32);
            c.push32(RETURN_FROM_X86_ADDR32);
        };
        frame_at(&mut c, 0x2_0000);
        let _ = crate::flat::default_timer(&mut c);
        assert_eq!(c.memory.read::<u32>(0x3700), 2);
        let esp = c.memory.read::<u32>(0x3704);
        assert!((0x1_f000..0x2_0000 - 12).contains(&esp), "{esp:#x}");
        assert_eq!(c.cpu.regs.esp, 0x2_0000);
        // DPMI 0300h's int 08h runs it too.
        c.cpu.regs.esp = 0x8000;
        c.memory.bytes[0x2000..0x2032].fill(0);
        c.cpu.regs.edi = 0x2000;
        c.cpu.regs.set_bx(0x08);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_ax(0x0300);
        crate::flat::dpmi::int31(&mut c);
        assert_eq!(
            c.memory.read::<u32>(0x3700),
            3,
            "0300h int 08h: int 1Ch ran"
        );
        // A real-mode int 1Ch handler that is a 0303h callback: its procedure runs.
        state().pm_vectors[0x1c] = (crate::flat::SEL_CODE, crate::flat::DEFAULT_HANDLER);
        state().callbacks[0] = Some((crate::flat::SEL_CODE, PM_TICK_CALLBACK, SEL_DATA, 0x2100));
        let (cs, ip) = crate::flat::dpmi::callback_address(0);
        c.memory.write::<u16>(0x70, ip);
        c.memory.write::<u16>(0x72, cs);
        frame(&mut c);
        let _ = crate::flat::default_timer(&mut c);
        assert_eq!(c.memory.read::<u32>(0x3708), 1, "the callback ran");
        assert_eq!(c.memory.read::<u32>(0x3700), 3);
        // Its call structure's SS:SP holds an iret frame back to the BIOS's iret.
        let ss_sp = (
            c.memory.read::<u16>(0x2100 + 48),
            c.memory.read::<u16>(0x2100 + 46),
        );
        let frame = u32::from(ss_sp.0) * 16 + u32::from(ss_sp.1);
        assert_eq!(
            [0, 2, 4].map(|k| c.memory.read::<u16>(frame + k)),
            [0xff53, 0xf000, 0x0202]
        );
        // DPMI 0300h with BL=1Ch: the user tick alone, no BIOS count.
        let t = c.memory.read::<u32>(0x46c);
        c.cpu.regs.esp = 0x8000;
        c.memory.bytes[0x2000..0x2032].fill(0);
        c.cpu.regs.edi = 0x2000;
        c.cpu.regs.set_bx(0x1c);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_ax(0x0300);
        crate::flat::dpmi::int31(&mut c);
        assert_eq!(
            c.memory.read::<u32>(0x3708),
            2,
            "0300h int 1Ch: the callback ran"
        );
        assert_eq!(c.memory.read::<u32>(0x46c), t);
        // Midnight.
        c.memory.write::<u32>(0x46c, 0x18_00af);
        crate::flat::bios_tick(&mut c.memory);
        assert_eq!(c.memory.read::<u32>(0x46c), 0);
        assert_ne!(c.memory.read::<u8>(0x470), 0);
    });
}

/// A real-mode program's int 1Ch handler (1000:0400h): counts its calls at 0000:0630h, irets.
fn rm_user_tick(c: &mut Context) -> Cont {
    let n = c.memory.read::<u16>(0x630);
    c.memory.write::<u16>(0x630, n + 1);
    c.iret16()
}

/// A real-mode program's IRQ0 at the BIOS's int 08h handler: the tick, then the program's
/// int 1Ch (issue 885).
#[test]
fn timer_calls_user_tick_real() {
    run(|| {
        let mut c = super::real::real_with("tick1c", &[], &[(0x10400, rm_user_tick)]);
        let t = c.memory.read::<u32>(0x46c);
        crate::irq16(&mut c, 8);
        assert_eq!(c.memory.read::<u32>(0x46c), t + 1);
        assert_eq!(c.memory.read::<u16>(0x630), 0, "the BIOS's 1Ch: nothing");
        crate::ivt(&mut c.memory)[0x1c] = runtime::SegOfs::new(0x1000, 0x400);
        crate::irq16(&mut c, 8);
        assert_eq!(c.memory.read::<u32>(0x46c), t + 2);
        assert_eq!(c.memory.read::<u16>(0x630), 1, "the program's 1Ch ran");
        assert_eq!(c.cpu.regs.esp, 0xf000);
        assert_eq!(c.cpu.regs.cs, 0x2000);
    });
}

/// int 21h AH=00h terminates the program with return code 00h, as int 20h (RBIL INT
/// 21/AH=00h; issue 886).
#[test]
fn int21_00_terminates() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.eax = 0x0000;
        assert_eq!(exit_code_of(|| int21(&mut c)), 0);
        assert_eq!(state().exit_code, Some(0));
    });
}

/// An extended key (ASCII 00h) through int 21h 07h/08h/01h/06h: 00h, then its scan code on
/// the next call (RBIL INT 21/AH=07h; issue 887); 0Bh says a character waits meanwhile.
#[test]
fn int21_extended_key_scan_code() {
    run(|| {
        let mut c = ctx();
        for ah in [0x07u32, 0x08, 0x01] {
            state().bios_keys.push_back((0x48, 0)); // Up
            call(&mut c, ah << 8);
            assert_eq!(c.cpu.regs.get_al(), 0, "{ah:02x}h first");
            call(&mut c, 0x0b00);
            assert_eq!(c.cpu.regs.get_al(), 0xff, "{ah:02x}h: the scan code waits");
            call(&mut c, ah << 8);
            assert_eq!(c.cpu.regs.get_al(), 0x48, "{ah:02x}h second");
        }
        // 06h DL=FFh, no wait: the same two halves, then ZF set (nothing).
        state().bios_keys.push_back((0x50, 0)); // Down
        c.cpu.regs.set_dl(0xff);
        call(&mut c, 0x0600);
        assert_eq!((c.cpu.regs.get_al(), zf(&c)), (0, false));
        c.cpu.regs.set_dl(0xff);
        call(&mut c, 0x0600);
        assert_eq!((c.cpu.regs.get_al(), zf(&c)), (0x50, false));
        c.cpu.regs.set_dl(0xff);
        call(&mut c, 0x0600);
        assert!(zf(&c));
        // An ordinary key: its ASCII, nothing pending.
        state().bios_keys.push_back((0x1e, b'a'));
        call(&mut c, 0x0700);
        assert_eq!(c.cpu.regs.get_al(), b'a');
        assert_eq!(state().pending_scan, None);
    });
}

/// Sound Blaster 8-bit DMA (DSP 14h) from a page past the end of guest memory (a real-mode
/// program's 1.1 MB; the page register reaches 16 MB): silence, never a panic (issue 888).
#[test]
fn sb_dma_past_memory() {
    run(|| {
        let mem = Memory::leak_new(crate::REAL_MEMORY);
        let mut c = Context::new(CPU::default(), 0, 1, mem, &[], &[]);
        let out = |c: &mut Context, port: u16, v: u8| crate::out(c, port, v);
        out(&mut c, 0x0a, 0x05); // mask channel 1
        out(&mut c, 0x0c, 0x00);
        out(&mut c, 0x02, 0x00);
        out(&mut c, 0x02, 0x00);
        out(&mut c, 0x03, 0xff);
        out(&mut c, 0x03, 0x00); // 256 bytes
        out(&mut c, 0x83, 0x20); // page 20h: 2 MB
        out(&mut c, 0x0b, 0x49); // single, read
        out(&mut c, 0x0a, 0x01); // unmask
        out(&mut c, 0x226, 1);
        out(&mut c, 0x226, 0);
        out(&mut c, 0x22c, 0x40);
        out(&mut c, 0x22c, 0xa6);
        out(&mut c, 0x22c, 0x14);
        out(&mut c, 0x22c, 0xff);
        out(&mut c, 0x22c, 0x00);
        let st = &mut *state();
        let sb: &mut sb::SoundBlaster = &mut st.sb;
        sb.pump(&c.memory, 0);
        assert!(
            sb.irq_pending(),
            "the block played (silence) and raised its interrupt"
        );
    });
}

/// VBE 4F00h/4F01h with ES:EDI near the end of guest memory: AX = 014Fh (failed), never a
/// panic (VBE 2.0 function return status; issue 889).
#[test]
fn vbe_buffer_past_memory() {
    run(|| {
        let mut c = ctx();
        for (ax, at) in [(0x4f00u16, MEM as u32 - 16), (0x4f01, MEM as u32 - 16)] {
            c.cpu.regs.set_ax(ax);
            c.cpu.regs.set_cx(0x101);
            c.cpu.regs.edi = at;
            crate::flat::bios::int10(&mut c);
            assert_eq!(c.cpu.regs.get_ax(), 0x014f, "{ax:04x}h");
        }
        // In range: supported.
        c.cpu.regs.set_ax(0x4f01);
        c.cpu.regs.set_cx(0x101);
        c.cpu.regs.edi = 0x3000;
        crate::flat::bios::int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
    });
}

/// int 21h 57h on a handle not open: 06h (RBIL INT 21/AX=5700h; issue 901). 3Dh with access
/// mode 3 (reserved): 0Ch, invalid access code (RBIL INT 21/AH=3Dh; issue 902).
#[test]
fn int21_57_closed_handle_3d_mode_3() {
    run(|| {
        let mut c = ctx();
        let _dir = drive_c("retro-57");
        c.cpu.regs.set_bx(40);
        call(&mut c, 0x5700);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 6);
        put_str(&mut c, 0x2000, "X.DAT");
        c.cpu.regs.ecx = 0;
        c.cpu.regs.edx = 0x2000;
        call(&mut c, 0x3c00);
        assert!(!cf(&c));
        let h = c.cpu.regs.get_ax();
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x3e00);
        c.cpu.regs.edx = 0x2000;
        call(&mut c, 0x3d03);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x0c);
        call(&mut c, 0x3d02);
        assert!(!cf(&c), "read/write opens");
        let h = c.cpu.regs.get_ax();
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x5700);
        assert!(!cf(&c));
    });
}

/// A Shift, Ctrl, Alt or lock key changes the shift state (0040:0017h) but puts no keystroke
/// in the BIOS buffer (IBM PC AT Technical Reference, BIOS keyboard routine; RBIL INT 16/AH=00h;
/// issue 1152): Shift+A gives one key, 'A', so int 21h 07h doesn't see 00h then 2Ah first.
#[test]
fn modifier_keys_not_buffered() {
    run(|| {
        let mut c = ctx();
        {
            let st = &mut *state();
            for scan in [0x2a, 0x1d, 0x38, 0x3a] {
                crate::flat::hw::key_event(st, &mut c.memory, scan, false, false);
            }
            assert!(st.bios_keys.is_empty(), "{:?}", st.bios_keys);
            for scan in [0x1d, 0x38, 0x3a] {
                crate::flat::hw::key_event(st, &mut c.memory, scan, false, true);
            }
            crate::flat::hw::key_event(st, &mut c.memory, 0x1e, false, false);
        }
        assert_eq!(c.memory.read::<u8>(0x417) & 2, 2, "left Shift down");
        call(&mut c, 0x0700);
        assert_eq!(c.cpu.regs.get_al(), b'A');
        assert!(state().bios_keys.is_empty());
    });
}

/// Caps Lock, Num Lock and Scroll Lock toggle bits 6, 5 and 4 of 0040:0017h on a fresh press,
/// not on typematic repeats (0040:0018h holds the held state); a release with no press seen
/// (WebKit's Caps Lock off) toggles too (RBIL MEM 0040h:0017h, 0040h:0018h).
#[test]
fn lock_keys_toggle_shift_state() {
    run(|| {
        let mut c = ctx();
        let st = &mut *state();
        for (scan, bit) in [(0x3a, 0x40), (0x45, 0x20), (0x46, 0x10)] {
            crate::flat::hw::key_event(st, &mut c.memory, scan, false, false);
            crate::flat::hw::key_event(st, &mut c.memory, scan, false, false); // repeat
            assert_eq!(c.memory.read::<u8>(0x418) & bit, bit, "{scan:#x} held");
            crate::flat::hw::key_event(st, &mut c.memory, scan, false, true);
            assert_eq!(c.memory.read::<u8>(0x417) & bit, bit, "{scan:#x} on");
            assert_eq!(c.memory.read::<u8>(0x418) & bit, 0, "{scan:#x} released");
            crate::flat::hw::key_event(st, &mut c.memory, scan, false, true); // release alone
            assert_eq!(c.memory.read::<u8>(0x417) & bit, 0, "{scan:#x} off");
        }
        assert!(st.bios_keys.is_empty());
    });
}

/// int 1Ah 00h's AL says midnight passed since the last read (where the tick count it returns
/// wrapped), and the read clears it (RBIL INT 1A/AH=00h).
#[test]
fn int1a_00_midnight_flag() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_ax(0x0000);
        crate::flat::bios::int1a(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0, "first read");
        state().last_1a_ticks = Some(0x18_00af);
        c.cpu.regs.set_ax(0x0000);
        crate::flat::bios::int1a(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 1, "the count went back: midnight");
        c.cpu.regs.set_ax(0x0000);
        crate::flat::bios::int1a(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0, "cleared by the read");
    });
}

/// int 21h through DPMI 0300h (review findings): the high words of ECX, EDX, ESI and EDI come
/// back as the caller set them; 2Fh gives the DTA as 1Ah set it (DS:DX); 49h of a block DPMI
/// 0100h allocated frees its selector too.
#[test]
fn int31_0300_int21_high_words_dta_selector() {
    run(|| {
        let mut c = ctx();
        crate::flat::setup_bios(&mut c.memory);
        let at = rm_regs(&mut c, 0x3000, 0, 0, 0, 0);
        c.memory.write::<u32>(at + 0x18, 0xdead_0005); // ecx
        int31(&mut c, 0x0300);
        assert_eq!(
            c.memory.read::<u32>(at + 0x18),
            0xdead_0000,
            "CX = 0, high word kept"
        );
        rm_regs(&mut c, 0x1a00, 0, 0x0010, 0x1234, 0);
        int31(&mut c, 0x0300);
        rm_regs(&mut c, 0x2f00, 0, 0, 0, 0);
        int31(&mut c, 0x0300);
        assert_eq!(c.memory.read::<u16>(at + 0x10), 0x0010);
        assert_eq!(c.memory.read::<u16>(at + 0x22), 0x1234);
        // 0100h: a block and its selector; 49h through 0300h frees both.
        c.cpu.regs.set_bx(0x10);
        int31(&mut c, 0x0100);
        assert!(!cf(&c));
        let (seg, sel) = (c.cpu.regs.get_ax(), c.cpu.regs.get_dx());
        rm_regs(&mut c, 0x4900, 0, 0, 0, seg);
        int31(&mut c, 0x0300);
        assert_eq!(c.memory.read::<u16>(at + 0x20) & 1, 0, "CF clear");
        assert!(state().dos_block_sels.is_empty());
        c.cpu.regs.set_bx(sel);
        int31(&mut c, 0x0001);
        assert!(cf(&c), "the selector is gone");
    });
}

/// int 21h 3Fh on STDIN returns a pending extended scan code first; a bad handle is 06h even
/// with a buffer past the end of memory (review findings).
#[test]
fn int21_3f_stdin_pending_scan_and_handle_first() {
    run(|| {
        let mut c = ctx();
        state().pending_scan = Some(0x48);
        c.cpu.regs.set_bx(files::STDIN);
        c.cpu.regs.ecx = 1;
        c.cpu.regs.edx = 0x1000;
        call(&mut c, 0x3f00);
        assert_eq!((cf(&c), c.cpu.regs.eax), (false, 1));
        assert_eq!(c.memory.bytes[0x1000], 0x48);
        assert_eq!(state().pending_scan, None);
        c.cpu.regs.set_bx(40);
        c.cpu.regs.edx = MEM as u32 + 0x100;
        call(&mut c, 0x3f00);
        assert_eq!((cf(&c), c.cpu.regs.get_ax()), (true, 6));
        call(&mut c, 0x4000);
        assert_eq!((cf(&c), c.cpu.regs.get_ax()), (true, 6));
    });
}
