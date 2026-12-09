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
    services(ctx, ds, es, true);
    log::trace!(
        "int 21h ax={ax:04x} -> eax={:08x} cf={}",
        ctx.cpu.regs.eax,
        ctx.cpu.flags.contains(runtime::Flags::CF)
    );
}

/// int 21h simulated from real mode (DPMI 0300h): pointers are seg:ofs in 16 bits.
pub fn int21_real(ctx: &mut Context, real: &bios::Real) {
    ctx.cpu.regs.edx &= 0xffff;
    ctx.cpu.regs.esi &= 0xffff;
    ctx.cpu.regs.edi &= 0xffff;
    services(ctx, real.ds, real.es, false);
}

fn services(ctx: &mut Context, ds: u32, es: u32, _pm: bool) {
    let ah = ctx.cpu.regs.get_ah();
    let al = ctx.cpu.regs.get_al();
    let edx = ctx.cpu.regs.edx;
    match ah {
        // Character output; AL = the character (RBIL INT 21/AH=02h: "AL = last character
        // output", despite the official documentation).
        0x02 => {
            let c = ctx.cpu.regs.get_dl();
            console(&[c]);
            ctx.cpu.regs.set_al(c);
        }
        // Direct console I/O: dl = ff reads a key (ZF set if none).
        0x06 if ctx.cpu.regs.get_dl() == 0xff => match state().bios_keys.pop_front() {
            Some((_, ascii)) => {
                ctx.cpu.regs.set_al(ascii);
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
            let (_, ascii) = bios::wait_key(ctx);
            if ah == 0x01 {
                console(&[ascii]);
            }
            ctx.cpu.regs.set_al(ascii);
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
            let any = !state().bios_keys.is_empty();
            ctx.cpu.regs.set_al(if any { 0xff } else { 0 });
        }
        // Flush input buffer, then run function al.
        0x0c => {
            state().bios_keys.clear();
            if matches!(al, 0x01 | 0x06 | 0x07 | 0x08 | 0x0a) {
                ctx.cpu.regs.set_ah(al);
                services(ctx, ds, es, _pm);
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
        // DOS version 6.20; with ebx = 'PHAR' asked by Watcom's startup, DOS/4GW answers with
        // 'DX' in eax's high word.
        0x30 => {
            let phar = ctx.cpu.regs.ebx == 0x5048_4152;
            ctx.cpu.regs.eax = if phar { 0x4458_1406 } else { 0x1406 };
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
            if h == files::STDIN {
                let (_, ascii) = bios::wait_key(ctx);
                ctx.memory.bytes[at] = ascii;
                ctx.cpu.regs.eax = 1;
                ok(ctx);
                return;
            }
            let mut st = state();
            let res = match st.files.get(h) {
                Some(f) => f
                    .read(&mut ctx.memory.bytes[at..at + n as usize])
                    .map_err(|_| 5),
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
            let buf = ctx.memory.bytes[at..at + n as usize].to_vec();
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
            0x01 => ok(ctx),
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
            if dpmi::dos_free(ctx.get_sreg(0)) {
                ok(ctx);
            } else {
                err(ctx, 9);
            }
        }
        // Resize memory (selector es) to ebx paragraphs. The program's own block (es = the
        // PSP or the flat selectors: Watcom's startup and heap pass its data selector) always
        // fits; a block from 48h grows or shrinks in place, else fails with error 8 and ebx =
        // the most it can have.
        0x4a => {
            let sel = ctx.get_sreg(0);
            let paras = ctx.cpu.regs.ebx;
            log::debug!("dos: resize es={sel:x} to {paras:#x} paragraphs/pages");
            if matches!(sel, SEL_PSP | super::SEL_DATA | super::SEL_CODE) {
                ok(ctx);
            } else {
                match dpmi::dos_resize(sel, paras) {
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
        // File date and time: get -> cx time, dx date; set: accepted.
        0x57 => {
            if al == 0 {
                ctx.cpu.regs.set_cx(0);
                ctx.cpu.regs.set_dx((16 << 9) | (1 << 5) | 1);
            }
            ok(ctx);
        }
        // Extended error information.
        0x59 => {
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
        // provenance-begin: gpl-informed FreeDOS kernel/inthndlr.c int21_service (read while writing 7c31228b; GPL-2.0-or-later; no code copied; being replaced clean-room, plans/PROVENANCE.md section 9)
        // Functions no DOS we are has (RBIL: AH=EDh is OS/286-OS/386's "get segment or
        // window descriptor" and NetWare's "clear file"; AH=F3h DoubleDOS's "add character to
        // keyboard buffer", NetWare's "file server file copy"): answered as DOS answers a
        // function it doesn't have, AL = 00h and nothing else changed, CF included (FreeDOS
        // kernel/inthndlr.c int21_service: the switch's default sets lr.AL = 0). Logged.
        0xed | 0xf3 => {
            super::info_once(format!(
                "int 21h {ah:02x}h: not a DOS function here (OS/386, NetWare, DoubleDOS): AL = 00h"
            ));
            ctx.cpu.regs.set_al(0);
        }
        // provenance-end
        _ => {
            todo_once(format!("int 21h {ah:02x}h (al={al:02x})"));
            err(ctx, 1);
        }
    }
    let _ = PSP;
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

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{CPU, Memory};

    /// A context with a megabyte of guest memory and no code (services run on registers).
    fn ctx() -> Context {
        Context::new(CPU::default(), 0, 1, Memory::leak_new(1 << 20), &[], &[])
    }

    /// int21:30 (get DOS version): 6.20, and DOS/4GW's 'DX' in eax's high word when asked with
    /// ebx = 'PHAR' (Watcom's startup).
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
        assert_eq!(c.cpu.regs.eax, 0x4458_1406);
    }
}
