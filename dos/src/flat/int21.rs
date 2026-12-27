//! int 21h as DOS/4GW extends it: 32-bit registers and flat pointers (ds:edx, es:edi...).

use runtime::Context;

use super::{PSP, SEL_PSP, bios, dpmi, files, set_cf, state, todo_once, vga};

fn ok(ctx: &mut Context) {
    set_cf(ctx, false);
}

fn err(ctx: &mut Context, code: u16) {
    ctx.cpu.regs.set_ax(code);
    set_cf(ctx, true);
}

/// Console output (stdout/stderr, int 21h 02h/09h): the log.
fn console(bytes: &[u8]) {
    vga::console_write(bytes);
}

pub fn int21(ctx: &mut Context) {
    let ds = ctx.seg_base(3);
    let es = ctx.seg_base(0);
    let ax = ctx.cpu.regs.get_ax();
    services(ctx, ds, es, None);
    log::trace!(
        "int 21h ax={ax:04x} -> eax={:08x} cf={}",
        ctx.cpu.regs.eax,
        ctx.cpu.flags.contains(runtime::Flags::CF)
    );
}

/// int 21h from real mode: pointers are seg:ofs in 16 bits. A real-mode program's (crate's
/// service_body, ctx.cpu.real_mode): its segment registers are the real ones.
pub fn int21_real(ctx: &mut Context, real: &bios::Real) {
    ctx.cpu.regs.edx &= 0xffff;
    ctx.cpu.regs.esi &= 0xffff;
    ctx.cpu.regs.edi &= 0xffff;
    services(ctx, real.ds, real.es, None);
}

/// The real-mode segment registers of an int 21h a protected-mode program simulates through
/// DPMI 0300h (the call structure's DS and ES; ES comes back as the function leaves it).
pub struct SimSegs {
    pub ds: u16,
    pub es: u16,
}

/// int 21h simulated from real mode (DPMI 0300h) for a protected-mode program: real-mode
/// semantics, as DOS itself would see the call (issue 884): vectors are the IVT's (25h/35h),
/// memory is conventional memory by segment (48h-4Ah), far pointers come back in ES (2Fh,
/// 35h), and counts are 16-bit.
pub fn int21_sim(ctx: &mut Context, segs: &mut SimSegs) {
    let real = bios::Real {
        ds: u32::from(segs.ds).wrapping_mul(16),
        es: u32::from(segs.es).wrapping_mul(16),
    };
    // The high words of ECX, EDX, ESI and EDI are the caller's: DOS sees and changes only
    // the low ones.
    let r = &mut ctx.cpu.regs;
    let high = [r.ecx, r.edx, r.esi, r.edi].map(|v| v & 0xffff_0000);
    for v in [&mut r.ecx, &mut r.edx, &mut r.esi, &mut r.edi] {
        *v &= 0xffff;
    }
    services(ctx, real.ds, real.es, Some(segs));
    let r = &mut ctx.cpu.regs;
    for (v, h) in [&mut r.ecx, &mut r.edx, &mut r.esi, &mut r.edi]
        .into_iter()
        .zip(high)
    {
        *v = (*v & 0xffff) | h;
    }
}

/// int 21h's functions that differ in a DPMI 0300h simulation (int21_sim); None for those
/// that don't.
fn sim_service(ctx: &mut Context, ah: u8, al: u8, segs: &mut SimSegs) -> Option<()> {
    let dx = ctx.cpu.regs.get_dx();
    match ah {
        // Set interrupt vector AL to DS:DX: the IVT (RBIL INT 21/AH=25h).
        0x25 => {
            log::info!(
                "dos: real-mode vector {al:02x}h -> {:04x}:{dx:04x}",
                segs.ds
            );
            let at = u32::from(al).wrapping_mul(4);
            ctx.memory.write::<u16>(at, dx);
            ctx.memory.write::<u16>(at | 2, segs.ds);
        }
        // Get interrupt vector AL -> ES:BX, from the IVT (RBIL INT 21/AH=35h).
        0x35 => {
            let at = u32::from(al).wrapping_mul(4);
            let bx = ctx.memory.read::<u16>(at);
            segs.es = ctx.memory.read::<u16>(at | 2);
            ctx.cpu.regs.set_bx(bx);
        }
        // Get the DTA -> ES:BX (RBIL INT 21/AH=2Fh): the DTA as a real-mode far pointer. One
        // above the first megabyte (set from protected mode) has none: refused, logged.
        0x2f => {
            let dta = state().dta;
            // As 1Ah set it (seg:ofs), or the PSP's at PSP:0080h.
            let (seg, ofs) = crate::state().dta;
            if u32::from(seg).wrapping_mul(16).wrapping_add(u32::from(ofs)) == dta {
                segs.es = seg;
                ctx.cpu.regs.set_bx(ofs);
            } else if dta == PSP + 0x80 {
                segs.es = (PSP >> 4) as u16;
                ctx.cpu.regs.set_bx(0x80);
            } else if dta < 0x10_0000 {
                segs.es = (dta >> 4) as u16;
                ctx.cpu.regs.set_bx((dta & 0xf) as u16);
            } else {
                log::warn!(
                    "dos: DPMI 0300h int 21h 2Fh: the DTA at {dta:#x} has no real-mode address"
                );
                segs.es = 0;
                ctx.cpu.regs.set_bx(0);
            }
        }
        // Allocate BX paragraphs of conventional memory -> AX segment (RBIL INT 21/AH=48h): the
        // pool DPMI 0100h allocates from; BX = the largest block on failure (08h).
        0x48 => {
            let size = u32::from(ctx.cpu.regs.get_bx()).wrapping_mul(16);
            let mut st = state();
            match st.dos_mem.alloc(size) {
                Some(addr) => {
                    drop(st);
                    ctx.cpu.regs.set_ax((addr >> 4) as u16);
                    ok(ctx);
                }
                None => {
                    let largest = (st.dos_mem.largest_alloc() >> 4).min(0xffff) as u16;
                    drop(st);
                    ctx.cpu.regs.set_bx(largest);
                    err(ctx, 8);
                }
            }
        }
        // Free the conventional memory block at segment ES (RBIL INT 21/AH=49h): 09h if it
        // isn't one.
        // A block DPMI 0100h allocated loses its selector with it.
        0x49 => {
            let base = u32::from(segs.es).wrapping_mul(16);
            let mut st = state();
            if st.dos_mem.free(base) {
                if let Some(sel) = st.dos_block_sels.remove(&base) {
                    st.selectors.free(sel);
                }
                drop(st);
                ok(ctx);
            } else {
                err(ctx, 9);
            }
        }
        // Resize the block at segment ES to BX paragraphs, in place (RBIL INT 21/AH=4Ah): BX =
        // the most it can have on failure (08h), 09h if it isn't a block.
        0x4a => {
            let base = u32::from(segs.es).wrapping_mul(16);
            let size = u32::from(ctx.cpu.regs.get_bx()).wrapping_mul(16);
            let mut st = state();
            if st.dos_mem.resize_in_place(base, size) {
                drop(st);
                ok(ctx);
            } else {
                let max = st.dos_mem.max_in_place(base);
                drop(st);
                match max {
                    Some(max) => {
                        ctx.cpu.regs.set_bx((max >> 4).min(0xffff) as u16);
                        err(ctx, 8);
                    }
                    None => err(ctx, 9),
                }
            }
        }
        // The PSP's segment (RBIL INT 21/AH=51h, 62h).
        0x51 | 0x62 => ctx.cpu.regs.set_bx((PSP >> 4) as u16),
        _ => return None,
    }
    Some(())
}

/// The next character for int 21h's character input: a pending extended scan code first; an
/// extended key (ASCII 00h, or E0h from the gray keys) gives 00h now and its scan code on the
/// next call (RBIL INT 21/AH=07h, 08h, 06h; issue 887). `wait`: block for a key; else None
/// when there is none.
fn next_char(ctx: &mut Context, wait: bool) -> Option<u8> {
    if let Some(scan) = state().pending_scan.take() {
        return Some(scan);
    }
    let (scan, ascii) = if wait {
        bios::wait_key(ctx)
    } else {
        state().bios_keys.pop_front()?
    };
    if (ascii == 0 || ascii == 0xe0) && scan != 0 {
        state().pending_scan = Some(scan);
        return Some(0);
    }
    Some(ascii)
}

fn services(ctx: &mut Context, ds: u32, es: u32, mut sim: Option<&mut SimSegs>) {
    let ah = ctx.cpu.regs.get_ah();
    let al = ctx.cpu.regs.get_al();
    let edx = ctx.cpu.regs.edx;
    super::idle::dos_call(ah);
    if let Some(segs) = sim.as_deref_mut() {
        if sim_service(ctx, ah, al, segs).is_some() {
            return;
        }
    }
    match ah {
        // Character output; AL = the character (RBIL INT 21/AH=02h: "AL = last character
        // output", despite the official documentation).
        0x02 => {
            let c = ctx.cpu.regs.get_dl();
            console(&[c]);
            ctx.cpu.regs.set_al(c);
        }
        // Direct console I/O: dl = ff reads a key (ZF set if none).
        0x06 if ctx.cpu.regs.get_dl() == 0xff => match next_char(ctx, false) {
            Some(c) => {
                ctx.cpu.regs.set_al(c);
                ctx.cpu.flags.remove(runtime::Flags::ZF);
            }
            None => {
                ctx.cpu.regs.set_al(0);
                ctx.cpu.flags.insert(runtime::Flags::ZF);
            }
        },
        // Direct console output (DL other than FFh): AL = the character (RBIL INT 21/AH=06h).
        0x06 => {
            let c = ctx.cpu.regs.get_dl();
            console(&[c]);
            ctx.cpu.regs.set_al(c);
        }
        // Character input (waits); 01h echoes it to standard output (RBIL INT 21/AH=01h).
        0x01 | 0x07 | 0x08 => {
            // An extended key's two halves aren't characters: no echo.
            let second = state().pending_scan.is_some();
            let c = next_char(ctx, true).unwrap_or(0);
            if ah == 0x01 && c != 0 && !second {
                console(&[c]);
            }
            ctx.cpu.regs.set_al(c);
        }
        // String output, '$'-terminated.
        0x09 => {
            let at = ds.wrapping_add(edx);
            // A pointer past the end of memory, or no '$' before it, prints nothing.
            let buf = ctx.memory.bytes.get(at as usize..).unwrap_or(&[]);
            let end = buf.iter().position(|&c| c == b'$').unwrap_or(0);
            let s = buf.get(..end).unwrap_or(&[]).to_vec();
            console(&s);
            ctx.cpu.regs.set_al(b'$');
        }
        // Check standard input status: al = ff if a key waits.
        0x0b => {
            super::hw::poll_host(ctx);
            let any = !state().bios_keys.is_empty() || state().pending_scan.is_some();
            ctx.cpu.regs.set_al(if any { 0xff } else { 0 });
        }
        // Flush input buffer, then run function al.
        0x0c => {
            state().bios_keys.clear();
            state().pending_scan = None;
            if matches!(al, 0x01 | 0x06 | 0x07 | 0x08 | 0x0a) {
                ctx.cpu.regs.set_ah(al);
                services(ctx, ds, es, sim);
            }
        }
        // Select drive: there is only C:.
        0x0e => ctx.cpu.regs.set_al(3),
        // Current drive: C:.
        0x19 => ctx.cpu.regs.set_al(2),
        // Set the disk transfer area (a real-mode program's also kept as its far pointer, for
        // 2Fh).
        0x1a => {
            state().dta = ds.wrapping_add(edx);
            if ctx.cpu.real_mode {
                crate::state().dta = (ctx.cpu.regs.ds, ctx.cpu.regs.get_dx());
            } else if let Some(segs) = &sim {
                crate::state().dta = (segs.ds, ctx.cpu.regs.get_dx());
            }
        }
        // A real-mode program's vectors are the IVT's (crate::dosapi).
        0x25 if ctx.cpu.real_mode => crate::dosapi::set_vector(ctx),
        // Set interrupt vector al to ds:edx.
        0x25 => {
            let sel = ctx.get_sreg(3);
            log::info!("dos: vector {al:02x}h -> {sel:04x}:{edx:08x}");
            state().pm_vectors[al as usize] = (sel, edx);
        }
        // Date.
        0x2a => {
            let (y, mo, d, wd) = bios::date();
            ctx.cpu.regs.set_cx(y);
            ctx.cpu.regs.set_dh(mo);
            ctx.cpu.regs.set_dl(d);
            ctx.cpu.regs.set_al(wd);
        }
        // Set date, set time: AL = 00h, accepted; the host's clock stays (logged).
        0x2b | 0x2d => {
            super::info_once(format!(
                "int 21h {ah:02x}h: set date/time not applied (the host's clock)"
            ));
            ctx.cpu.regs.set_al(0);
        }
        // Time.
        0x2c => {
            let (h, m, s, cs) = bios::time();
            ctx.cpu.regs.set_ch(h);
            ctx.cpu.regs.set_cl(m);
            ctx.cpu.regs.set_dh(s);
            ctx.cpu.regs.set_dl(cs);
        }
        0x2f if ctx.cpu.real_mode => crate::dosapi::get_dta(ctx),
        // Get the disk transfer area -> es:ebx (a flat pointer).
        0x2f => {
            ctx.cpu.regs.ebx = state().dta;
            ctx.set_sreg(0, super::SEL_DATA);
        }
        // DOS version 6.20 (RBIL INT 21/AH=30h), whatever ebx holds. Watcom's startup asks with
        // ebx = 'PHAR' for Phar Lap 386|DOS-Extender, which answers 'DX' in eax's high word;
        // DOS/4GW passes the call to DOS, so eax's high word is 0 and the startup goes on to its
        // DOS/4G check (FF00h). A 'DX' answer made it set up as under Phar Lap, leaving its
        // B8000h screen pointer 0 (issue 1734: Shadow Warrior's banner over the IVT).
        0x30 => {
            ctx.cpu.regs.eax = 0x1406;
            ctx.cpu.regs.set_bx(0);
            ctx.cpu.regs.set_cx(0);
        }
        // The switch character (RBIL INT 21/AX=3700h-3703h, DOS 2-4): 00h get it -> DL, 01h
        // set it from DL; 02h the device prefix flag -> DL (nonzero: /DEV/ not needed), 03h set
        // (accepted, the prefix is never needed); AL = 00h. Another AL: FFh, unsupported.
        0x37 => match al {
            0x00 => {
                ctx.cpu.regs.set_dl(state().switchar);
                ctx.cpu.regs.set_al(0);
            }
            0x01 => {
                state().switchar = ctx.cpu.regs.get_dl();
                ctx.cpu.regs.set_al(0);
            }
            0x02 => {
                ctx.cpu.regs.set_dl(0xff);
                ctx.cpu.regs.set_al(0);
            }
            0x03 => ctx.cpu.regs.set_al(0),
            _ => ctx.cpu.regs.set_al(0xff),
        },
        0x35 if ctx.cpu.real_mode => crate::dosapi::get_vector(ctx),
        // The InDOS flag's address, in a real-mode program (DOS/4GW doesn't extend 34h).
        0x34 if ctx.cpu.real_mode => crate::dosapi::indos(ctx),
        // Get interrupt vector al -> es:ebx.
        0x35 => {
            let (sel, ofs) = state().pm_vectors[al as usize];
            ctx.set_sreg(0, sel);
            ctx.cpu.regs.ebx = ofs;
        }
        // Free disk space on drive dl: 2 GB as 32 KB clusters.
        0x36 => {
            ctx.cpu.regs.set_ax(64); // sectors per cluster
            ctx.cpu.regs.set_bx(0x7fff); // free clusters
            ctx.cpu.regs.set_cx(512); // bytes per sector
            ctx.cpu.regs.set_dx(0xffff); // total clusters
        }
        // Make directory.
        0x39 => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            let host = state().files.host_path(&path);
            match host::fs::create_dir(&host) {
                Ok(()) => ok(ctx),
                Err(_) => err(ctx, 5),
            }
        }
        // Remove directory.
        0x3a => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            let host = state().files.host_path(&path);
            match host::fs::remove_dir(&host) {
                Ok(()) => ok(ctx),
                Err(_) => err(ctx, 3),
            }
        }
        // Change directory.
        0x3b => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            let mut st = state();
            let host = st.files.host_path(&path);
            if host::fs::is_dir(&host) {
                let rel = host
                    .strip_prefix(&st.files.root)
                    .unwrap_or(&host)
                    .components()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\\");
                st.files.cwd = rel;
                drop(st);
                ok(ctx);
            } else {
                drop(st);
                err(ctx, 3);
            }
        }
        // Create, open.
        0x3c | 0x3d | 0x5b => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            dump_on_open(ctx, &path);
            let res = {
                let mut st = state();
                if ah == 0x5b && host::fs::exists(&st.files.host_path(&path)) {
                    Err(80)
                } else {
                    st.files.open(&path, al, ah != 0x3d)
                }
            };
            match res {
                Ok(h) => {
                    ctx.cpu.regs.eax = h as u32;
                    ok(ctx);
                }
                Err(e) => err(ctx, e),
            }
        }
        // Close.
        0x3e => {
            let h = ctx.cpu.regs.get_bx();
            if state().files.close(h) {
                ok(ctx);
            } else {
                err(ctx, 6);
            }
        }
        // Read ecx bytes to ds:edx.
        0x3f => {
            let h = ctx.cpu.regs.get_bx();
            let at = ds.wrapping_add(edx) as usize;
            // Past the end of guest memory: as much as fits (DOS would fault or wrap).
            if ctx.cpu.regs.ecx > 0x100_0000 {
                log::warn!(
                    "dos: read({h}) of {:#x} bytes to {at:#x}, from {:x?}",
                    ctx.cpu.regs.ecx,
                    super::stack_trail(ctx)
                );
            }
            let n =
                (ctx.cpu.regs.ecx as usize).min(ctx.memory.bytes.len().saturating_sub(at)) as u32;
            // An invalid handle first (06h); then a buffer starting past the end of memory:
            // refused as access denied (05h, logged), never a panic (issue 883); one running
            // past it is cut short there (logged).
            if h != files::STDIN && !state().files.is_open(h) {
                err(ctx, 6);
                return;
            }
            if n == 0 && ctx.cpu.regs.ecx != 0 {
                log::warn!("dos: int 21h 3Fh: buffer at {at:#x} past the end of memory");
                err(ctx, 5);
                return;
            }
            if n < ctx.cpu.regs.ecx {
                log::warn!(
                    "dos: int 21h 3Fh: buffer at {at:#x} cut to {n:#x} bytes at the end of memory"
                );
            }
            if h == files::STDIN {
                // CX = 0: nothing read, no key taken.
                let mut got = 0;
                if n > 0 {
                    // A pending extended scan code first (see next_char).
                    let ascii = next_char(ctx, true).unwrap_or(0);
                    if let Some(b) = ctx.memory.bytes.get_mut(at) {
                        *b = ascii;
                        got = 1;
                    }
                }
                ctx.cpu.regs.eax = got;
                ok(ctx);
                return;
            }
            let mut st = state();
            let mut none: [u8; 0] = [];
            let buf = match ctx.memory.bytes.get_mut(at..at + n as usize) {
                Some(b) => b,
                None => &mut none[..], // n = 0 (CX = 0) with a pointer past the end
            };
            let res = match st.files.get(h) {
                Some(f) => f.read(buf).map_err(|_| 5),
                None => Err(6),
            };
            drop(st);
            if let Some(w) = super::watch_addr() {
                if (at as u32..at as u32 + n).contains(&w) {
                    log::warn!("watch: read({h}) of {n:#x} to {at:#x} covers {w:#x}");
                }
            }
            match res {
                Ok(n) => {
                    ctx.cpu.regs.eax = n as u32;
                    ok(ctx);
                }
                Err(e) => err(ctx, e),
            }
        }
        // Write ecx bytes from ds:edx.
        0x40 => {
            let h = ctx.cpu.regs.get_bx();
            let at = ds.wrapping_add(edx) as usize;
            // Past the end of guest memory: as much as fits (DOS would fault or wrap).
            let n =
                (ctx.cpu.regs.ecx as usize).min(ctx.memory.bytes.len().saturating_sub(at)) as u32;
            // A buffer starting past the end of memory: refused as access denied (05h, logged),
            // never a panic (issue 883). CX = 0 writes nothing from anywhere.
            if !(h < 5 || state().files.is_open(h)) {
                err(ctx, 6);
                return;
            }
            if n == 0 && ctx.cpu.regs.ecx != 0 {
                log::warn!("dos: int 21h 40h: buffer at {at:#x} past the end of memory");
                err(ctx, 5);
                return;
            }
            if n < ctx.cpu.regs.ecx {
                log::warn!(
                    "dos: int 21h 40h: buffer at {at:#x} cut to {n:#x} bytes at the end of memory"
                );
            }
            let buf = ctx
                .memory
                .bytes
                .get(at..at + n as usize)
                .map_or_else(Vec::new, <[u8]>::to_vec);
            if h == files::STDOUT || h == files::STDERR {
                console(&buf);
                ctx.cpu.regs.eax = n;
                ok(ctx);
                return;
            }
            let mut st = state();
            let res = match st.files.get(h) {
                Some(f) => f.write(&buf).map_err(|_| 5),
                None if h < 5 => Ok(buf.len()),
                None => Err(6),
            };
            drop(st);
            match res {
                Ok(n) => {
                    ctx.cpu.regs.eax = n as u32;
                    ok(ctx);
                }
                Err(e) => err(ctx, e),
            }
        }
        // Delete.
        0x41 => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            let host = state().files.host_path(&path);
            match host::fs::remove_file(&host) {
                Ok(()) => ok(ctx),
                Err(_) => err(ctx, 2),
            }
        }
        // Seek: origin al, offset cx:dx -> dx:ax (DOS/4GW also eax).
        // An origin other than 0-2 is invalid (RBIL INT 21/AH=42h: error 01h).
        0x42 if al > 2 => err(ctx, 1),
        0x42 => {
            let h = ctx.cpu.regs.get_bx();
            let offset =
                (((ctx.cpu.regs.get_cx() as u32) << 16) | ctx.cpu.regs.get_dx() as u32) as i32;
            let res = match state().files.get(h) {
                Some(f) => f.seek(al, offset).map_err(|_| 25),
                None => Err(6),
            };
            match res {
                Ok(pos) => {
                    let pos = pos as u32;
                    ctx.cpu.regs.eax = pos & 0xffff;
                    ctx.cpu.regs.set_dx((pos >> 16) as u16);
                    ok(ctx);
                }
                Err(e) => err(ctx, e),
            }
        }
        // File attributes: get (al=0) -> cx, set (al=1).
        0x43 => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            let host = state().files.host_path(&path);
            if !host::fs::exists(&host) {
                err(ctx, 2);
            } else {
                if al == 0 {
                    let dir = host::fs::is_dir(&host);
                    ctx.cpu.regs.set_cx(if dir { 0x10 } else { 0x20 });
                } else {
                    // Set (01h): the host file keeps its own (logged; issue 901).
                    super::info_once(format!(
                        "int 21h 43{al:02x}h: attributes {:04x}h not applied",
                        ctx.cpu.regs.get_cx()
                    ));
                }
                ok(ctx);
            }
        }
        // IOCTL.
        0x44 => match al {
            // Device information: the console for stdin/stdout/stderr, else a file on C:.
            0x00 => {
                let h = ctx.cpu.regs.get_bx();
                let info = match h {
                    0 => 0x80d3,
                    1 | 2 => 0x80d3,
                    3 | 4 => 0x80c0,
                    _ if state().files.is_open(h) => 0x0002,
                    _ => {
                        err(ctx, 6);
                        return;
                    }
                };
                ctx.cpu.regs.set_dx(info);
                ctx.cpu.regs.set_ax(info);
                ok(ctx);
            }
            // Set device information (RBIL INT 21/AX=4401h): accepted, nothing changes (the
            // console has no raw/cooked mode here; logged, issue 901).
            0x01 => {
                super::info_once(format!(
                    "int 21h 4401h: device information {:04x}h not applied",
                    ctx.cpu.regs.get_dx()
                ));
                ok(ctx);
            }
            // Output status (RBIL INT 21/AX=4407h): AL = FFh, ready (the console and files
            // are always ready to take output); 06h for a handle not open.
            0x07 => {
                let h = ctx.cpu.regs.get_bx();
                if h < 5 || state().files.is_open(h) {
                    ctx.cpu.regs.set_al(0xff);
                    ok(ctx);
                } else {
                    err(ctx, 6);
                }
            }
            // Removable media? No.
            0x08 => {
                ctx.cpu.regs.set_ax(1);
                ok(ctx);
            }
            // Remote drive? No.
            0x09 => {
                ctx.cpu.regs.set_dx(0);
                ok(ctx);
            }
            0x0e => {
                ctx.cpu.regs.set_al(0);
                ok(ctx);
            }
            _ => {
                todo_once(format!("int 21h 44{al:02x}h"));
                err(ctx, 1);
            }
        },
        // Current directory of drive dl -> ds:esi (no drive or leading backslash).
        0x47 => {
            let mut cwd = state().files.cwd.to_ascii_uppercase().into_bytes();
            cwd.push(0);
            let at = ds.wrapping_add(ctx.cpu.regs.esi) as usize;
            // A buffer past the end of memory (a real-mode FFFF:xxxx): the CPU would fault or
            // wrap; refused as an invalid buffer (05h, logged), never a panic.
            match ctx.memory.bytes.get_mut(at..at + cwd.len()) {
                Some(buf) => {
                    buf.copy_from_slice(&cwd);
                    ok(ctx);
                }
                None => {
                    log::warn!("dos: int 21h 47h: buffer at {at:#x} past the end of memory");
                    err(ctx, 5);
                }
            }
        }
        // A real-mode program's memory: the DOS arena of memory control blocks.
        0x48 if ctx.cpu.real_mode => crate::dosapi::alloc(ctx),
        0x49 if ctx.cpu.real_mode => crate::dosapi::free(ctx),
        0x4a if ctx.cpu.real_mode => crate::dosapi::resize(ctx),
        // Allocate memory: ebx paragraphs -> ax selector (DOS/4GW).
        0x48 => {
            let paras = ctx.cpu.regs.ebx;
            match dpmi::dos_alloc(ctx, paras) {
                Some(sel) => {
                    ctx.cpu.regs.eax = sel as u32;
                    ok(ctx);
                }
                None => {
                    ctx.cpu.regs.ebx = state().heap.largest_alloc() / 16;
                    err(ctx, 8);
                }
            }
        }
        // Free memory (selector es).
        0x49 => {
            if dpmi::dos_free(ctx, ctx.get_sreg(0)) {
                ok(ctx);
            } else {
                err(ctx, 9);
            }
        }
        // Resize memory (selector es) to ebx paragraphs. The PSP (Watcom's startup shrinks the
        // program's block) always fits; a block from 48h grows or shrinks in place, else fails
        // with error 8 and ebx = the most it can have (RBIL INT 21/AH=4Ah).
        0x4a => {
            let sel = ctx.get_sreg(0);
            let paras = ctx.cpu.regs.ebx;
            log::debug!("dos: resize es={sel:x} to {paras:#x} paragraphs/pages");
            if matches!(sel, super::SEL_DATA | super::SEL_CODE) {
                resize_break(ctx, paras);
            } else if sel == SEL_PSP {
                ok(ctx);
            } else {
                match dpmi::dos_resize(ctx, sel, paras) {
                    Ok(()) => ok(ctx),
                    Err(Some(max)) => {
                        ctx.cpu.regs.ebx = max;
                        err(ctx, 8);
                    }
                    Err(None) => err(ctx, 9),
                }
            }
        }
        // Load overlay, in a real-mode program.
        0x4b if ctx.cpu.real_mode && al == 0x03 => crate::dosapi::load_overlay(ctx),
        // Exec: no other programs.
        0x4b => {
            let path = ctx.memory.read_str(ds.wrapping_add(edx));
            log::warn!("dos: exec {path:?}: not supported");
            err(ctx, 2);
        }
        // Terminate (RBIL INT 21/AH=00h: as INT 20h, return code 00h; issue 886).
        0x00 => {
            state().exit_code = Some(0);
            super::exit(0);
        }
        // Exit.
        0x4c => {
            state().exit_code = Some(al);
            super::exit(al);
        }
        // Return code of the last child.
        0x4d => ctx.cpu.regs.set_ax(0),
        // Find first (cx attributes, ds:edx pattern) / find next.
        0x4e | 0x4f => {
            if ah == 0x4e {
                let pattern = ctx.memory.read_str(ds.wrapping_add(edx));
                let attrs = ctx.cpu.regs.get_cx();
                let mut st = state();
                let (dir, pat) = files::split_search(&pattern);
                let host_dir = st.files.host_path(dir);
                let mut entries: Vec<host::fs::DirEntry> = host::fs::read_dir(&host_dir)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|e| files::wildcard(pat, &e.name))
                    .filter(|e| !e.is_dir || attrs & 0x10 != 0)
                    .filter(|e| e.name.len() <= 12)
                    .collect();
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                entries.reverse();
                log::info!("dos: find {pattern:?}: {} matches", entries.len());
                st.files.search = entries;
            }
            let (next, dta) = {
                let mut st = state();
                (st.files.search.pop(), st.dta)
            };
            match next {
                // The DTA past the end of memory (set by 1Ah near FFFF:FFFF): refused as no more
                // files (logged), never a panic.
                Some(_) if (dta as usize).saturating_add(0x2b) > ctx.memory.bytes.len() => {
                    log::warn!("dos: find: the DTA at {dta:#x} is past the end of memory");
                    err(ctx, 18);
                }
                Some(e) => {
                    let m = &mut ctx.memory;
                    m.write::<u8>(dta + 0x15, if e.is_dir { 0x10 } else { 0x20 });
                    m.write::<u16>(dta + 0x16, 0); // time
                    m.write::<u16>(dta + 0x18, (16 << 9) | (1 << 5) | 1); // 1996-01-01
                    m.write::<u32>(dta + 0x1a, e.len as u32);
                    let name = e.name.to_ascii_uppercase();
                    let at = (dta + 0x1e) as usize;
                    let name = &name.as_bytes()[..name.len().min(12)];
                    if let Some(field) = m.bytes.get_mut(at..at + 13) {
                        field.fill(0);
                        field[..name.len()].copy_from_slice(name);
                    }
                    ok(ctx);
                }
                None => err(ctx, 18),
            }
        }
        // Rename ds:edx to es:edi.
        0x56 => {
            let from = ctx.memory.read_str(ds.wrapping_add(edx));
            let to = ctx.memory.read_str(es.wrapping_add(ctx.cpu.regs.edi));
            let st = state();
            let (a, b) = (st.files.host_path(&from), st.files.host_path(&to));
            drop(st);
            match host::fs::rename(&a, &b) {
                Ok(()) => ok(ctx),
                Err(_) => err(ctx, 5),
            }
        }
        // File date and time of handle BX (RBIL INT 21/AX=5700h, 5701h): get -> CX time, DX
        // date; set from CX/DX; 06h for a handle not open, 01h for another AL. The host's
        // times aren't used: every file reads 1996-01-01 00:00, and a set isn't applied
        // (logged; issue 901).
        0x57 => {
            let h = ctx.cpu.regs.get_bx();
            if !(h < 5 || state().files.is_open(h)) {
                err(ctx, 6);
            } else if al == 0 {
                super::info_once("int 21h 5700h: file times read as 1996-01-01 00:00".into());
                ctx.cpu.regs.set_cx(0);
                ctx.cpu.regs.set_dx((16 << 9) | (1 << 5) | 1);
                ok(ctx);
            } else if al == 1 {
                super::info_once("int 21h 5701h: file time not applied".into());
                ok(ctx);
            } else {
                err(ctx, 1);
            }
        }
        // Extended error information (RBIL INT 21/AH=59h): no error is kept, so AX = 0000h
        // (no error), BX, CX = 0 (logged; issue 901).
        0x59 => {
            super::info_once("int 21h 59h: no extended error kept: AX = 0".into());
            ctx.cpu.regs.set_ax(0);
            ctx.cpu.regs.set_bx(0);
            ctx.cpu.regs.set_cx(0);
        }
        // PSP: a real-mode program's segment.
        0x51 | 0x62 if ctx.cpu.real_mode => ctx.cpu.regs.set_bx(crate::state().psp_segment),
        // PSP: its selector.
        0x51 | 0x62 => ctx.cpu.regs.set_bx(SEL_PSP),
        // The swappable data area and the network functions, in a real-mode program.
        0x5d if ctx.cpu.real_mode => crate::dosapi::sda(ctx),
        // Commit file.
        0x68 => ok(ctx),
        // DOS/4G's own API: AH = FFh, DH = function, DL = subfunction; CF set if invalid
        // (RBIL INT 21/AH=FFh "Rational Systems DOS/4GW"). AX=FF00h DX=0078h is the
        // installation check and DH=00h "GET VERSION" (RBIL INT 21/AX=FF00h DX=0078h: AL
        // nonzero if installed, GS = the kernel's segment if nonzero; DH=00h: CF clear and
        // EAX = 4734FFFFh, 'G4'). We are the DOS/4GW the program was bound to: installed. GS
        // is left as it is: there is no separate kernel segment (a divergence, logged). The
        // other functions reach into the kernel's internals: invalid here, logged.
        0xff if ctx.cpu.regs.get_dx() == 0x0078 && al == 0 => {
            super::info_once(
                "int 21h ff00h dx=0078h: DOS/4G installed (GS: no kernel segment, left as it was)"
                    .into(),
            );
            ctx.cpu.regs.eax = 0x4734_ffff;
            ok(ctx);
        }
        0xff => {
            super::info_once(format!(
                "int 21h ffh dx={:04x} al={al:02x}: DOS/4G kernel function not provided: invalid (CF set)",
                ctx.cpu.regs.get_dx()
            ));
            set_cf(ctx, true);
        }
        // Function numbers no DOS lists (RBIL's INT 21h index has EDh and F3h only under
        // third-party software): answered as DOS's own null functions (RBIL INT 21/AH=18h,
        // 1Dh, 1Eh, 20h: "Return: AL = 00h"), everything else, CF included, as it was
        // (SPEC.md §4's choice). Logged once per function.
        0xed | 0xf3 => unlisted_null(ctx, ah),
        _ => {
            todo_once(format!("int 21h {ah:02x}h (al={al:02x})"));
            err(ctx, 1);
        }
    }
    let _ = PSP;
}

/// Int 21h function `ah`, which no DOS lists, answered as a null function: AL = 00h, every
/// other register and the flags unchanged; logged once (not a silent stub).
// provenance: clean RBIL INT 21/AH=18h, 1Dh, 1Eh, 20h (null functions), RBIL's INT 21h index (EDh, F3h); SPEC.md §4
fn unlisted_null(ctx: &mut Context, ah: u8) {
    super::info_once(format!(
        "int 21h {ah:02x}h: function not provided (no DOS lists it): AL = 00h, as DOS's null functions"
    ));
    ctx.cpu.regs.set_al(0);
}

/// THESEUS_DUMP_ON_OPEN=<name>:<dir> (native runs, debugging): when the program opens a file
/// whose name contains <name> (any case), write its first 16 MB of memory to
/// <dir>/dump-<n>-<file>.bin, and the frame shown to .bin.ppm: the state just before, e.g. at the end of a demo when the game
/// opens the next one.
fn dump_on_open(ctx: &Context, path: &str) {
    #[cfg(not(target_family = "wasm"))]
    {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let Some(spec) = host::env_var("THESEUS_DUMP_ON_OPEN") else {
            return;
        };
        let Some((name, dir)) = spec.split_once(':') else {
            return;
        };
        if !path
            .to_ascii_lowercase()
            .contains(&name.to_ascii_lowercase())
        {
            return;
        }
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
        let out = format!("{dir}/dump-{n}-{file}.bin");
        let len = ctx.memory.bytes.len().min(16 << 20);
        let _ = std::fs::write(format!("{out}.ppm"), state().vga.ppm(&ctx.memory));
        match std::fs::write(&out, &ctx.memory.bytes[..len]) {
            Ok(()) => log::info!("dos: memory dumped to {out}"),
            Err(e) => log::warn!("dos: {out}: {e}"),
        }
    }
    #[cfg(target_family = "wasm")]
    let _ = (ctx, path);
}

/// int 21h 4Ah on the program's flat block (es = its data or code selector): Watcom's DOS/4G
/// sbrk passes the block's new size in 4 KB pages from linear 0 (its first call is the image's
/// end). The break and DPMI 0501h's blocks share the extended memory below the VBE framebuffer
/// (State::heap): the break may grow up to the lowest 0501h block (or the heap's end, which is
/// below LFB_BASE and the guest's end), and 0501h then allocates only above the break. Past
/// that: CF, AX = 08h (insufficient memory) and EBX = the most the block can have, in its
/// pages (RBIL INT 21/AH=4Ah; DPMI 0.9 0501h), the break unchanged (issue 1510).
fn resize_break(ctx: &mut Context, pages: u32) {
    let mut st = state();
    let limit = st.heap.ceiling().max(st.prog_top);
    match pages.checked_mul(0x1000) {
        Some(end) if end <= limit => {
            // set_floor also gives the heap back on a shrink; an image reaching past the
            // heap's first block needs nothing reserved.
            let from = st.heap.floor();
            let floored = st.heap.set_floor(end) || end <= st.prog_top;
            drop(st);
            if floored {
                // Pages of a freed 0501h block may hold code again (nothing if the break shrank).
                runtime::interp_api::add_code_range(from, end, false);
                runtime::note_guest_top(end);
                ok(ctx);
            } else {
                ctx.cpu.regs.ebx = limit >> 12;
                err(ctx, 8);
            }
        }
        _ => {
            drop(st);
            log::debug!(
                "dos: break refused at {pages:#x} pages; at most {:#x}",
                limit >> 12
            );
            ctx.cpu.regs.ebx = limit >> 12;
            err(ctx, 8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{CPU, Memory};

    /// A context with a megabyte of guest memory and no code (services run on registers).
    fn ctx() -> Context {
        Context::new(
            CPU::default(),
            0,
            1,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        )
    }

    /// int21:30 (get DOS version): 6.20 whatever ebx holds. ebx = 'PHAR' (Watcom's startup) asks
    /// for Phar Lap, which DOS/4GW isn't: no 'DX' in eax's high word (issue 1734).
    #[test]
    fn int21_30_version() {
        let mut c = ctx();
        c.cpu.regs.eax = 0x3000;
        c.cpu.regs.ebx = 0x1234;
        int21(&mut c);
        assert_eq!(c.cpu.regs.eax, 0x1406);
        assert_eq!(c.cpu.regs.get_bx(), 0);
        c.cpu.regs.eax = 0x3000;
        c.cpu.regs.ebx = 0x5048_4152;
        int21(&mut c);
        assert_eq!(c.cpu.regs.eax, 0x1406);
        assert_eq!(c.cpu.regs.get_bx(), 0);
    }
}
