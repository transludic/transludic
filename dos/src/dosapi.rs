//! DOS's real-mode side: what int 21h does differently for a real-mode (16-bit MZ) program
//! than for a flat one. The int 21h dispatcher is the flat layer's (flat/int21.rs `services`,
//! one DOS for both layers, its pointers DS:DX as segment:offset in real mode); its arms
//! guarded by `ctx.cpu.real_mode` call these: the interrupt vectors are the IVT's (25h, 35h),
//! memory is the DOS arena of memory control blocks (48h-4Ah), the PSP is a segment (51h,
//! 62h), overlays load into conventional memory (4B03h), and the DOS data the program may
//! look into (the InDOS flag, 34h; the swappable data area, 5D06h) is in low memory.

use runtime::{Context, Flags};

use crate::{flat, ivt, state};

/// A DOS error: CF set, the code in AX.
fn fail(ctx: &mut Context, code: u16) {
    ctx.cpu.regs.set_ax(code);
    ctx.cpu.flags.insert(Flags::CF);
}

fn ok(ctx: &mut Context) {
    ctx.cpu.flags.remove(Flags::CF);
}

/// The first memory control block of the chain 48h-4Ah walk: the environment's when `load`
/// made it a block (mcb::env_block), else the program's own (its PSP's).
fn first_mcb() -> u16 {
    let st = state();
    if st.arena_first != 0 {
        st.arena_first
    } else {
        st.psp_segment.wrapping_sub(1)
    }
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

    /// The MCB after the block at `seg` of `size` paragraphs; None past the top of the address
    /// space (a damaged chain: sizes live in guest memory).
    fn next(seg: u16, size: u16) -> Option<u16> {
        seg.checked_add(1)?.checked_add(size)
    }

    /// Join the free blocks after the one at `seg` into it (if it is free). Each step moves the
    /// next MCB strictly up, so a damaged chain can't loop.
    fn merge(mem: &mut Memory, seg: u16) {
        loop {
            let m = at(mem, seg);
            if m.typ != b'M' || m.owner.get() != 0 {
                return;
            }
            let size = m.size.get();
            let Some(next) = next(seg, size) else {
                return;
            };
            let n = at(mem, next);
            if !valid(n) || n.owner.get() != 0 {
                return;
            }
            let (typ, nsize) = (n.typ, n.size.get());
            let Some(joined) = size.checked_add(1).and_then(|s| s.checked_add(nsize)) else {
                return;
            };
            let m = at(mem, seg);
            m.typ = typ;
            m.size.set(joined);
        }
    }

    /// Cut the block at `seg` to `paras`, the rest a free block after it.
    fn split(mem: &mut Memory, seg: u16, paras: u16) {
        let m = at(mem, seg);
        let size = m.size.get();
        if size <= paras {
            return;
        }
        let Some(rest_at) = next(seg, paras) else {
            return;
        };
        let typ = m.typ;
        m.typ = b'M';
        m.size.set(paras);
        let rest = at(mem, rest_at);
        rest.typ = typ;
        rest.owner.set(0);
        rest.size.set(size.wrapping_sub(paras).wrapping_sub(1)); // size > paras
        rest.reserved = [0; 3];
        rest.owner_name = [0; 8];
        merge(mem, rest_at);
    }

    /// Set up the arena: the program's block at `first` (its MCB), owned by `psp`, holding
    /// all of conventional memory, as DOS loads a program (programs give back what they
    /// don't need with 4Ah).
    pub fn init(mem: &mut Memory, first: u16, psp: u16) {
        let m = at(mem, first);
        m.typ = b'Z';
        m.owner.set(psp);
        m.size.set(TOP.saturating_sub(first).saturating_sub(1));
        m.reserved = [0; 3];
        m.owner_name = [0; 8];
    }

    /// The environment's block before the program's (`env` its segment, owned by `psp`, up to
    /// the program's MCB at psp - 1), as DOS allocates a program's environment as an arena
    /// block of its own (RBIL INT 21/AH=49h: programs free it with ES = PSP:[2Ch]; DOSBox
    /// DOS_NewPSP). The chain then starts at its MCB, which is returned; None (no block made)
    /// when the PSP isn't above the environment's `len` bytes.
    pub fn env_block(mem: &mut Memory, env: u16, len: usize, psp: u16) -> Option<u16> {
        let paras = u16::try_from(len.div_ceil(16)).ok()?;
        let first = env.checked_sub(1)?;
        let size = psp.checked_sub(1)?.checked_sub(env)?;
        if size < paras {
            return None;
        }
        let m = at(mem, first);
        m.typ = b'M';
        m.owner.set(psp);
        m.size.set(size);
        m.reserved = [0; 3];
        m.owner_name = [0; 8];
        Some(first)
    }

    /// First fit: the new block's segment. A chain that runs past the top of the address space
    /// or into something that isn't an MCB is 07h (arena trashed).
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
                    return seg.checked_add(1).ok_or(Error::Bad(7));
                }
                largest = largest.max(size);
            }
            if typ == b'Z' {
                return Err(Error::TooLarge(largest));
            }
            seg = next(seg, size).ok_or(Error::Bad(7))?;
        }
    }

    pub fn free(mem: &mut Memory, block: u16) -> Result<(), Error> {
        let seg = block.wrapping_sub(1);
        let m = at(mem, seg);
        if !valid(m) || m.owner.get() == 0 {
            return Err(Error::Bad(9));
        }
        m.owner.set(0);
        merge(mem, seg);
        Ok(())
    }

    /// In place: shrinking splits the rest off; growing takes the free block after it. When
    /// that isn't enough, the block is made as large as it can be all the same, and fails with
    /// that size (RBIL INT 21/AH=4Ah: DOS 2.1-6.0 do so; DOSBox DOS_ResizeMemory sets the size
    /// to the maximum, returns it in BX, then DOSERR_INSUFFICIENT_MEMORY).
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
        // Growing: into the free block after it, if there is one.
        if typ == b'M'
            && let Some(next) = next(seg, size)
        {
            merge(mem, next);
            let n = at(mem, next);
            if valid(n) && n.owner.get() == 0 {
                let (ntyp, nsize) = (n.typ, n.size.get());
                let Some(max) = size.checked_add(1).and_then(|s| s.checked_add(nsize)) else {
                    return Err(Error::Bad(7));
                };
                let m = at(mem, seg);
                m.typ = ntyp;
                m.size.set(max);
                if max >= paras {
                    split(mem, seg, paras);
                    return Ok(());
                }
                return Err(Error::TooLarge(max));
            }
        }
        Err(Error::TooLarge(size))
    }
}

/// Set interrupt vector AL to DS:DX (RBIL INT 21/AH=25h): the IVT's entry.
pub fn set_vector(ctx: &mut Context) {
    let n = ctx.cpu.regs.get_al();
    let v = runtime::SegOfs::new(ctx.cpu.regs.ds, ctx.cpu.regs.get_dx());
    log::info!("dos: vector {n:02x}h -> {v}");
    ivt(&mut ctx.memory)[n as usize] = v;
}

/// Get interrupt vector AL -> ES:BX (RBIL INT 21/AH=35h).
pub fn get_vector(ctx: &mut Context) {
    let n = ctx.cpu.regs.get_al();
    let v = ivt(&mut ctx.memory)[n as usize];
    ctx.cpu.regs.es = v.seg;
    ctx.cpu.regs.set_bx(v.ofs);
}

/// Allocate memory (RBIL INT 21/AH=48h): BX paragraphs -> AX the block's segment; 08h with
/// BX = the largest block available if none is that large.
pub fn alloc(ctx: &mut Context) {
    let paras = ctx.cpu.regs.get_bx();
    let owner = state().psp_segment;
    match mcb::alloc(&mut ctx.memory, first_mcb(), owner, paras) {
        Ok(seg) => {
            ctx.cpu.regs.set_ax(seg);
            ok(ctx);
        }
        Err(mcb::Error::TooLarge(largest)) => {
            ctx.cpu.regs.set_bx(largest);
            fail(ctx, 8);
        }
        Err(mcb::Error::Bad(code)) => fail(ctx, code),
    }
}

/// Free memory (RBIL INT 21/AH=49h): the block at ES; 09h if ES isn't one.
pub fn free(ctx: &mut Context) {
    match mcb::free(&mut ctx.memory, ctx.cpu.regs.es) {
        Ok(()) => ok(ctx),
        Err(_) => fail(ctx, 9),
    }
}

/// Resize memory (RBIL INT 21/AH=4Ah): the block at ES to BX paragraphs, in place; 08h with
/// BX = the most it can have if the memory after it is in use, 09h if ES isn't a block.
pub fn resize(ctx: &mut Context) {
    let paras = ctx.cpu.regs.get_bx();
    match mcb::resize(&mut ctx.memory, ctx.cpu.regs.es, paras) {
        Ok(()) => {
            ok(ctx);
            // DOSBox leaves AX = the segment; the docs don't say.
            ctx.cpu.regs.set_ax(ctx.cpu.regs.es);
        }
        Err(mcb::Error::TooLarge(max)) => {
            ctx.cpu.regs.set_bx(max);
            fail(ctx, 8);
        }
        Err(mcb::Error::Bad(_)) => fail(ctx, 9),
    }
}

/// An MZ file's load image (RBIL INT 21/AH=4Bh, "Format of .EXE file header"): the image's
/// start and end in the file (the header's paragraphs to the size its page counts give) and
/// its relocations (offset, segment, in the image). None if the header is damaged.
struct Mz {
    image: (usize, usize),
    relocs: Vec<(u16, u16)>,
}

fn mz(buf: &[u8]) -> Option<Mz> {
    let w =
        |o: usize| -> Option<u16> { Some(u16::from_le_bytes([*buf.get(o)?, *buf.get(o + 1)?])) };
    let (last, pages, nrel, hdr, rel) = (w(2)?, w(4)?, w(6)?, w(8)?, w(0x18)?);
    let size = match last {
        0 => pages as usize * 512,
        n => (pages as usize).checked_sub(1)? * 512 + n as usize,
    };
    let end = size.min(buf.len());
    let start = hdr as usize * 16;
    if start > end {
        return None;
    }
    let relocs = (0..nrel as usize)
        .map(|i| Some((w(rel as usize + i * 4)?, w(rel as usize + i * 4 + 2)?)))
        .collect::<Option<Vec<_>>>()?;
    Some(Mz {
        image: (start, end),
        relocs,
    })
}

/// Load overlay (RBIL INT 21/AX=4B03h): DS:DX the file, ES:BX the parameter block (WORD the
/// segment to load at, WORD the relocation factor). An MZ file's load image goes there, its
/// relocations adjusted by the factor; another file is loaded whole, as it is. A missing file
/// is 02h; a damaged MZ header, or an image that doesn't fit in memory, 0Bh (invalid
/// format). On success AX and DX are 0 (DOSBox's; RBIL leaves them undefined).
pub fn load_overlay(ctx: &mut Context) {
    let name = ctx
        .memory
        .read_str(runtime::SegOfs::new(ctx.cpu.regs.ds, ctx.cpu.regs.get_dx()).abs());
    let params = runtime::SegOfs::new(ctx.cpu.regs.es, ctx.cpu.regs.get_bx()).abs();
    let seg = ctx.memory.read::<u16>(params);
    let relo = ctx.memory.read::<u16>(params + 2);
    let found = flat::state().files.read_whole(&name);
    let buf = match found {
        Some(b) => b,
        None => {
            log::warn!("dos: load overlay {name:?}: not found");
            return fail(ctx, 2);
        }
    };
    let is_mz = buf.starts_with(b"MZ") || buf.starts_with(b"ZM");
    let (image, relocs) = if is_mz {
        match mz(&buf) {
            Some(m) => (&buf[m.image.0..m.image.1], m.relocs),
            None => {
                log::warn!("dos: load overlay {name:?}: damaged MZ header");
                return fail(ctx, 0x0b);
            }
        }
    } else {
        (&buf[..], vec![])
    };
    let at = seg as usize * 16;
    let Some(dest) = ctx.memory.bytes.get_mut(at..at + image.len()) else {
        log::warn!(
            "dos: load overlay {name:?}: {:#x} bytes don't fit at {seg:04x}",
            image.len()
        );
        return fail(ctx, 0x0b);
    };
    dest.copy_from_slice(image);
    for (ofs, rseg) in relocs {
        let o = at + rseg as usize * 16 + ofs as usize;
        let Some(word) = ctx.memory.bytes.get_mut(o..o + 2) else {
            log::warn!(
                "dos: load overlay {name:?}: relocation {rseg:04x}:{ofs:04x} outside memory"
            );
            return fail(ctx, 0x0b);
        };
        let v = u16::from_le_bytes([word[0], word[1]]).wrapping_add(relo);
        word.copy_from_slice(&v.to_le_bytes());
    }
    log::info!(
        "dos: overlay {name:?} ({}) at {seg:04x}, relocated by {relo:04x}",
        if is_mz { "MZ" } else { "not MZ: as it is" }
    );
    ok(ctx);
    ctx.cpu.regs.set_ax(0);
    ctx.cpu.regs.set_dx(0);
}

/// DOS's data in low memory: the swappable data area (RBIL INT 21/AX=5D06h, "Format of DOS 4.0-6
/// swappable data area": 00h BYTE critical error flag, 01h BYTE InDOS flag, ...), at
/// 0070:0100h (below the environment and the program). Our DOS calls finish before anything
/// else runs, so neither flag is ever set.
pub const SDA: (u16, u16) = (0x0070, 0x0100);
/// The SDA's size: swapped while in DOS (CX), always swapped (DX).
pub const SDA_SIZE: (u16, u16) = (0x20, 0x10);

/// Get the InDOS flag's address (RBIL INT 21/AH=34h) -> ES:BX.
pub fn indos(ctx: &mut Context) {
    ctx.cpu.regs.es = SDA.0;
    ctx.cpu.regs.set_bx(SDA.1 + 1);
}

/// Int 21h 5Dh, the network/SDA functions: 06h, get the swappable data area's address (RBIL
/// INT 21/AX=5D06h): DS:SI, CX the size swapped while in DOS, DX the size always swapped.
/// The others (server calls, SHARE, network printing, the DOS 4 SDA list) aren't provided:
/// AX = 01h, invalid function, CF set, logged.
pub fn sda(ctx: &mut Context) {
    match ctx.cpu.regs.get_al() {
        0x06 => {
            ctx.cpu.regs.ds = SDA.0;
            ctx.cpu.regs.set_si(SDA.1);
            ctx.cpu.regs.set_cx(SDA_SIZE.0);
            ctx.cpu.regs.set_dx(SDA_SIZE.1);
            ok(ctx);
        }
        al => {
            flat::info_once(format!(
                "int 21h 5d{al:02x}h: network/SHARE function not provided (AX = 01h, CF set)"
            ));
            fail(ctx, 1);
        }
    }
}

/// Get the disk transfer area (RBIL INT 21/AH=2Fh) -> ES:BX, as 1Ah set it (the PSP's 80h at
/// first).
pub fn get_dta(ctx: &mut Context) {
    let (seg, ofs) = state().dta;
    ctx.cpu.regs.es = seg;
    ctx.cpu.regs.set_bx(ofs);
}

/// Terminate and stay resident (RBIL INT 21/AH=31h): AL the return code, DX the paragraphs to
/// keep. The program's run ends (`start` returns) with its memory as it is, so whoever
/// embeds it can call into what stayed resident (sbaitso's SBTALKER); nothing else runs after
/// it. (DOS would return to its parent through vector 22h; there is no parent here.)
pub fn tsr(ctx: &mut Context) -> runtime::Cont {
    flat::info_once(format!(
        "int 21h 31h: terminate and stay resident (code {}, {:#x} paragraphs): the run ends, memory kept",
        ctx.cpu.regs.get_al(),
        ctx.cpu.regs.get_dx()
    ));
    crate::exit(ctx)
}
