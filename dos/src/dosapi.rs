//! The system API exposed by DOS, e.g. opening files.

use runtime::{Context, SegOfs};

use crate::{ivt, state};

/// Open file.
#[derive(Default)]
pub struct File {
    pub buf: Vec<u8>,
    /// Current read/write offset.
    ofs: u32,
}

macro_rules! trace {
    ($func:expr, $($arg:expr),*) => {
        {
            let args: &[String] = &[$(format!("{}={:x?}", std::stringify!($arg), $arg)),*];
            log::info!("dos: {}({})", $func, args.join(" "));
        }
    };
    ($func:expr) => { trace!($func,) }
}

/// A DOS error: CF set, the code in AX.
fn fail(ctx: &mut Context, code: u16) -> Option<runtime::Cont> {
    ctx.cpu.regs.set_ax(code);
    ctx.cpu.flags.insert(runtime::Flags::CF);
    None
}

/// The first memory control block of the chain 48h-4Ah walk: the program's own (its PSP's).
fn first_mcb() -> u16 {
    state().psp_segment - 1
}

/// DOS's memory arena: a chain of memory control blocks, each a paragraph before its block
/// ('M', or 'Z' for the last; the owner's PSP, 0 if free; the size in paragraphs), up to
/// the top of conventional memory. Reference: RBIL's "Format of DOS memory control block"
/// (INT 21/AH=52h).
pub mod mcb {
    use runtime::Memory;
    use zerocopy::FromBytes;

    use crate::MCB;

    /// The end of conventional memory (640 KB).
    pub const TOP: u16 = 0xa000;

    pub enum Error {
        /// Not enough memory: the largest block (48h) or the most this one can have (4Ah).
        TooLarge(u16),
        /// A DOS error: 07h the arena is damaged, 09h not a block.
        Bad(u16),
    }

    fn at<'a>(mem: &'a mut Memory, seg: u16) -> &'a mut MCB {
        MCB::mut_from_bytes(&mut mem.bytes[seg as usize * 16..][..16]).unwrap()
    }

    fn valid(m: &MCB) -> bool {
        m.typ == b'M' || m.typ == b'Z'
    }

    /// Join the free blocks after the one at `seg` into it (if it is free).
    fn merge(mem: &mut Memory, seg: u16) {
        loop {
            let m = at(mem, seg);
            if m.typ != b'M' || m.owner.get() != 0 {
                return;
            }
            let next = seg + 1 + m.size.get();
            let n = at(mem, next);
            if !valid(n) || n.owner.get() != 0 {
                return;
            }
            let (typ, size) = (n.typ, n.size.get());
            let m = at(mem, seg);
            m.typ = typ;
            m.size.set(m.size.get() + 1 + size);
        }
    }

    /// Cut the block at `seg` to `paras`, the rest a free block after it.
    fn split(mem: &mut Memory, seg: u16, paras: u16) {
        let m = at(mem, seg);
        let size = m.size.get();
        if size <= paras {
            return;
        }
        let typ = m.typ;
        m.typ = b'M';
        m.size.set(paras);
        let rest = at(mem, seg + 1 + paras);
        rest.typ = typ;
        rest.owner.set(0);
        rest.size.set(size - paras - 1);
        rest.reserved = [0; 3];
        rest.owner_name = [0; 8];
        merge(mem, seg + 1 + paras);
    }

    /// Set up the arena: the program's block at `first` (its MCB), owned by `psp`, holding
    /// all of conventional memory, as DOS loads a program (programs give back what they
    /// don't need with 4Ah).
    pub fn init(mem: &mut Memory, first: u16, psp: u16) {
        let m = at(mem, first);
        m.typ = b'Z';
        m.owner.set(psp);
        m.size.set(TOP - first - 1);
        m.reserved = [0; 3];
        m.owner_name = [0; 8];
    }

    /// First fit: the new block's segment.
    pub fn alloc(mem: &mut Memory, first: u16, owner: u16, paras: u16) -> Result<u16, Error> {
        let mut seg = first;
        let mut largest = 0;
        loop {
            merge(mem, seg);
            let m = at(mem, seg);
            if !valid(m) {
                return Err(Error::Bad(7));
            }
            let (typ, size) = (m.typ, m.size.get());
            if m.owner.get() == 0 {
                if size >= paras {
                    split(mem, seg, paras);
                    at(mem, seg).owner.set(owner);
                    return Ok(seg + 1);
                }
                largest = largest.max(size);
            }
            if typ == b'Z' {
                return Err(Error::TooLarge(largest));
            }
            seg = seg + 1 + size;
        }
    }

    pub fn free(mem: &mut Memory, block: u16) -> Result<(), Error> {
        let m = at(mem, block.wrapping_sub(1));
        if !valid(m) || m.owner.get() == 0 {
            return Err(Error::Bad(9));
        }
        m.owner.set(0);
        merge(mem, block - 1);
        Ok(())
    }

    pub fn resize(mem: &mut Memory, block: u16, paras: u16) -> Result<(), Error> {
        let seg = block.wrapping_sub(1);
        let m = at(mem, seg);
        if !valid(m) || m.owner.get() == 0 {
            return Err(Error::Bad(9));
        }
        let (typ, size) = (m.typ, m.size.get());
        if paras <= size {
            split(mem, seg, paras);
            return Ok(());
        }
        // Growing: into the free block after it, if there is one and it is large enough.
        let mut max = size;
        if typ == b'M' {
            let next = seg + 1 + size;
            merge(mem, next);
            let n = at(mem, next);
            if valid(n) && n.owner.get() == 0 {
                max = size + 1 + n.size.get();
                if max >= paras {
                    let (ntyp, nsize) = (n.typ, n.size.get());
                    let m = at(mem, seg);
                    m.typ = ntyp;
                    m.size.set(size + 1 + nsize);
                    split(mem, seg, paras);
                    return Ok(());
                }
            }
        }
        Err(Error::TooLarge(max))
    }
}

/// int21 is used for system calls, like file i/o and exiting.
pub fn int21(ctx: &mut Context) -> Option<runtime::Cont> {
    let func = ctx.cpu.regs.get_ah();
    match func {
        // write to stdout
        0x09 => {
            let addr = SegOfs::new(ctx.cpu.regs.get_ds(), ctx.cpu.regs.get_dx());
            let buf = &ctx.memory[addr.abs()..];
            let end = buf.iter().position(|&c| c == b'$').unwrap();
            let buf = &buf[..end];
            //trace!("write_stdout", buf);
            use std::io::Write;
            std::io::stdout().lock().write(buf).unwrap();
            ctx.cpu.regs.set_al(b'$');
        }
        // write to interrupt table
        0x25 => {
            let int = ctx.cpu.regs.get_al();
            let segofs = SegOfs::new(ctx.cpu.regs.get_ds(), ctx.cpu.regs.get_dx());
            trace!("write_ivt", int, segofs);
            ivt(&mut ctx.memory)[int as usize] = segofs;
        }
        // get DOS version
        0x30 => {
            trace!("get_dos_version");
            // these values match dosbox
            ctx.cpu.regs.set_ax(5);
            ctx.cpu.regs.set_bx(0xff00);
            ctx.cpu.regs.set_cx(0);
        }
        // terminate and stay resident
        0x31 => {
            let exit_code = ctx.cpu.regs.get_al();
            let size = ctx.cpu.regs.get_dx() as u32 * 0x10;
            trace!("TSR", exit_code, size);

            // When a TSR exits it returns to this address, if any.
            let ret = ivt(&mut ctx.memory)[0x22];
            if !ret.is_null() {
                return Some(ctx.jmpf16(ret.seg, ret.ofs));
            }
            return Some(super::exit(ctx));
        }
        // read from interrupt table
        0x35 => {
            let int = ctx.cpu.regs.get_al();
            trace!("read_ivt", int);
            let segofs = ivt(&mut ctx.memory)[int as usize];
            ctx.cpu.regs.set_es(segofs.seg);
            ctx.cpu.regs.set_bx(segofs.ofs);
        }
        // Open (RBIL INT 21/AH=3Dh): AL bits 2-0 the access (0 read, 1 write, 2 both; the
        // sharing bits 6-4 don't matter with one program), DS:DX the name -> AX the handle.
        // This layer's files are read-only (the program's data, or read_file's): opening
        // one for writing is 05h, access denied, as on a read-only medium (logged); a
        // missing file is 02h; an access code above 2 is 0Ch.
        0x3d => {
            let access = ctx.cpu.regs.get_al() & 7;
            let addr = SegOfs::new(ctx.cpu.regs.get_ds(), ctx.cpu.regs.get_dx());
            let name = ctx.memory.read_str(addr.abs());
            trace!("handle_get", access, name);
            if access > 2 {
                return fail(ctx, 0x0c);
            }
            let mut state = state();
            let Some(buf) = state.read_file(&name) else {
                log::warn!("open {name:?}: not found");
                drop(state);
                return fail(ctx, 2);
            };
            if access != 0 {
                log::warn!(
                    "open {name:?} for writing (access {access}): the files are read-only here"
                );
                drop(state);
                return fail(ctx, 5);
            }
            let file = Some(File { buf, ofs: 0 });
            let handle = match state.files.iter().skip(5).position(|f| f.is_none()) {
                Some(i) => {
                    state.files[i + 5] = file;
                    i + 5
                }
                None => {
                    state.files.push(file);
                    state.files.len() - 1
                }
            };
            drop(state);
            ctx.cpu.regs.set_ax(handle as u16);
            ctx.cpu.flags.remove(runtime::Flags::CF);
        }
        // Close (RBIL INT 21/AH=3Eh): BX the handle; 06h if it isn't open. The standard
        // devices' handles (0-4) close as DOS closes them, and stay usable here.
        0x3e => {
            let handle = ctx.cpu.regs.get_bx() as usize;
            trace!("handle_delete", handle);
            let mut state = state();
            let open = state.files.get(handle).is_some_and(|f| f.is_some());
            if handle >= 5 && open {
                state.files[handle] = None;
            }
            drop(state);
            if handle < 5 || open {
                ctx.cpu.flags.remove(runtime::Flags::CF);
            } else {
                return fail(ctx, 6);
            }
        }
        // Read (RBIL INT 21/AH=3Fh): CX bytes from handle BX to DS:DX -> AX the bytes read (0
        // at the end of the file); 06h if the handle isn't open. Standard input reads nothing
        // (there is no keyboard in this layer: logged).
        0x3f => {
            let handle = ctx.cpu.regs.get_bx() as usize;
            let len = ctx.cpu.regs.get_cx() as usize;
            let addr = SegOfs::new(ctx.cpu.regs.get_ds(), ctx.cpu.regs.get_dx());
            trace!("handle_read", handle, len, addr);
            if handle < 5 {
                log::warn!("read of device handle {handle}: no input in this layer");
                ctx.cpu.regs.set_ax(0);
                ctx.cpu.flags.remove(runtime::Flags::CF);
                return None;
            }
            let mut state = state();
            let Some(Some(file)) = state.files.get_mut(handle) else {
                drop(state);
                return fail(ctx, 6);
            };
            let at = (file.ofs as usize).min(file.buf.len());
            let n = len.min(file.buf.len() - at);
            let dst = addr.abs() as usize;
            ctx.memory.bytes[dst..dst + n].copy_from_slice(&file.buf[at..at + n]);
            file.ofs = (at + n) as u32;
            drop(state);
            ctx.cpu.regs.set_ax(n as u16);
            ctx.cpu.flags.remove(runtime::Flags::CF);
        }
        // write to file
        0x40 => {
            use std::io::Write;
            let handle = ctx.cpu.regs.get_bx();
            let len = ctx.cpu.regs.get_cx();
            let addr = SegOfs::new(ctx.cpu.regs.get_ds(), ctx.cpu.regs.get_dx());
            let buf = &ctx.memory[addr.abs()..][..len as usize];
            trace!("handle_write", handle, len, addr);
            match handle {
                1 => std::io::stdout().lock().write_all(buf).unwrap(),
                2 => std::io::stderr().lock().write_all(buf).unwrap(),
                _ => log::error!("TODO: dos write to file {handle} {buf:?}"),
            }
            ctx.cpu.regs.set_ax(len); // bytes written
            ctx.cpu.flags.remove(runtime::Flags::CF); // no error
        }
        // Seek (RBIL INT 21/AH=42h): origin AL (0 start, 1 current, 2 end), offset CX:DX ->
        // DX:AX the new position; 01h for another origin, 06h for a handle not open.
        0x42 => {
            let origin = ctx.cpu.regs.get_al();
            let handle = ctx.cpu.regs.get_bx() as usize;
            let offset =
                (((ctx.cpu.regs.get_cx() as u32) << 16) | (ctx.cpu.regs.get_dx() as u32)) as i32;
            trace!("handle_seek", handle, origin, offset);
            if origin > 2 {
                return fail(ctx, 1);
            }
            let mut state = state();
            let Some(Some(file)) = state.files.get_mut(handle) else {
                drop(state);
                return fail(ctx, 6);
            };
            let offset = match origin {
                0 => offset,
                1 => file.ofs as i32 + offset,
                _ => file.buf.len() as i32 + offset,
            } as u32;
            file.ofs = offset;
            drop(state);

            ctx.cpu.flags.remove(runtime::Flags::CF); // no error
            ctx.cpu.regs.set_dx((offset >> 16) as u16);
            ctx.cpu.regs.set_ax(offset as u16);
        }
        // IOCTL.
        0x44 => {
            let cmd = ctx.cpu.regs.get_al();
            let handle = ctx.cpu.regs.get_bx() as usize;
            let open = handle < 5 || state().files.get(handle).is_some_and(|f| f.is_some());
            match cmd {
                // Get device information (RBIL INT 21/AX=4400h) -> DX: for the standard
                // devices, bit 7 (a device) with bits 0/1 the console's input/output (the values
                // DOSBox gives: CON 80D3h, AUX 80C0h, PRN 80E0h... as before); for a file,
                // bits 5-0 the drive (2 = C:) and bit 6, not written since opened (these files
                // never are). 06h for a handle not open.
                0x00 if open => {
                    trace!("handle_info", handle);
                    let info = match handle {
                        0..=2 => 0x80d3,
                        3 => 0x80c0,
                        4 => 0x80e0,
                        _ => 0x0042,
                    };
                    ctx.cpu.regs.set_ax(info);
                    ctx.cpu.regs.set_dx(info);
                    ctx.cpu.flags.remove(runtime::Flags::CF);
                }
                // Get output status (RBIL INT 21/AX=4407h) -> AL FFh ready (files always are).
                0x07 if open => {
                    ctx.cpu.regs.set_al(0xff);
                    ctx.cpu.flags.remove(runtime::Flags::CF);
                }
                0x00 | 0x07 => return fail(ctx, 6),
                _ => {
                    log::error!("TODO: dos file i/o cmd={cmd:x}");
                    return fail(ctx, 1);
                }
            }
        }
        // Allocate memory (RBIL INT 21/AH=48h): BX paragraphs -> AX the block's segment;
        // 08h with BX = the largest block available if none is that large.
        0x48 => {
            let paras = ctx.cpu.regs.get_bx();
            trace!("memory_alloc", paras);
            let owner = state().psp_segment;
            match mcb::alloc(&mut ctx.memory, first_mcb(), owner, paras) {
                Ok(seg) => {
                    ctx.cpu.regs.set_ax(seg);
                    ctx.cpu.flags.remove(runtime::Flags::CF);
                }
                Err(mcb::Error::TooLarge(largest)) => {
                    ctx.cpu.regs.set_bx(largest);
                    return fail(ctx, 8);
                }
                Err(mcb::Error::Bad(code)) => return fail(ctx, code),
            }
        }
        // Free memory (RBIL INT 21/AH=49h): the block at ES; 09h if ES isn't one.
        0x49 => {
            let seg = ctx.cpu.regs.es;
            trace!("memory_release", seg);
            match mcb::free(&mut ctx.memory, seg) {
                Ok(()) => ctx.cpu.flags.remove(runtime::Flags::CF),
                Err(_) => return fail(ctx, 9),
            }
        }
        // Resize memory (RBIL INT 21/AH=4Ah): the block at ES to BX paragraphs, in place;
        // 08h with BX = the most it can have if the memory after it is in use, 09h if ES isn't
        // a block.
        0x4a => {
            let size = ctx.cpu.regs.get_bx(); // in paragraphs
            let seg = ctx.cpu.regs.es;
            trace!("memory_resize", seg, size);
            match mcb::resize(&mut ctx.memory, seg, size) {
                Ok(()) => {
                    ctx.cpu.flags.remove(runtime::Flags::CF); // no error
                    // DOSBox leaves AX = the segment; the docs don't say.
                    ctx.cpu.regs.set_ax(ctx.cpu.regs.es);
                }
                Err(mcb::Error::TooLarge(max)) => {
                    ctx.cpu.regs.set_bx(max);
                    return fail(ctx, 8);
                }
                Err(mcb::Error::Bad(_)) => return fail(ctx, 9),
            }
        }
        // load a program for execution
        0x4b => {
            let func = ctx.cpu.regs.get_al();
            let cmd_addr = SegOfs::new(ctx.cpu.regs.get_ds(), ctx.cpu.regs.get_dx());
            let params_addr = SegOfs::new(ctx.cpu.regs.get_es(), ctx.cpu.regs.get_bx());

            let cmd = ctx.memory.read_str(cmd_addr.abs());
            trace!("load_program", func, cmd, params_addr);

            match func {
                0 => todo!("load+run exe {cmd}"),
                1 => todo!("load exe {cmd}"),
                3 => {
                    // overlay load
                    #[repr(C)]
                    #[derive(zerocopy::FromBytes)]
                    struct Params {
                        /// segment at which to load overlay
                        seg: u16,
                        /// relocation factor to apply to overlay if in .EXE format
                        relo: u16,
                    }
                    let params = ctx.memory.read::<Params>(params_addr.abs());
                    let load_addr = SegOfs::new(params.seg, 0);

                    let Some(buf) = state().read_file(&cmd) else {
                        panic!()
                    };
                    let header = exe::DOS::parse(&buf).unwrap();
                    let data = header.image(&buf);
                    log::info!("load {cmd:?} load_addr={load_addr} size={:x}", data.len());
                    let image = &mut ctx.memory[load_addr.abs()..][..data.len()];
                    image.copy_from_slice(data);
                    log::info!("relocating to {:x}", params.relo);
                    header.apply_relocations(params.relo, image);

                    ctx.cpu.flags.remove(runtime::Flags::CF); // no error
                    // on success, no register values are known; match dosbox here
                    ctx.cpu.regs.set_ax(0);
                    ctx.cpu.regs.set_dx(0);
                }
                _ => panic!("int21 4b invalid func"),
            }
        }
        // Terminate with return code AL (RBIL INT 21/AH=4Ch).
        0x4c => {
            let code = ctx.cpu.regs.get_al();
            trace!("exit", code);
            crate::flat::exit(code);
        }
        // get psp segment
        0x51 => {
            trace!("get_psp");
            ctx.cpu.regs.set_bx(state().psp_segment);
        }
        _ => log::error!("TODO: dos int 21h ({func:02x})"),
    }
    None
}
