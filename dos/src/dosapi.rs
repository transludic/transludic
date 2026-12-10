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

/// The first memory control block of the chain 48h-4Ah walk: the one the loader made first
/// (`crate::load_image`: the environment's, or the program's when there is no environment
/// block).
// provenance: clean RBIL INT 21/AH=52h (the first MCB of the chain), SPEC.md §1.2 (issue 698)
fn first_mcb() -> u16 {
    state().first_mcb
}

/// DOS's memory arena: a contiguous chain of memory control blocks, each the paragraph before
/// its block: a type byte ('M', or 'Z' for the last), the owner's PSP (0 if free) and the size
/// in paragraphs; the MCB after the one at M of size S is at M + S + 1. References: RBIL INT
/// 21/AH=52h, Table 01628 "Format of DOS memory control block" and Table 01629; INT 21/AH=48h,
/// 49h, 4Ah; their error codes from Table 01680. Clean-room redo (issue 698): written from
/// plans/cleanroom/dos/SPEC.md §1 only.
// provenance: clean RBIL INT 21/AH=48h, 49h, 4Ah, 52h (Tables 01628, 01629, 01680)
pub mod mcb {
    use runtime::Memory;

    /// The end of conventional memory (640 KB).
    pub const TOP: u16 = 0xa000;

    pub enum Error {
        /// Not enough memory: the largest block (48h) or the most this one can have (4Ah).
        TooLarge(u16),
        /// A DOS error (RBIL Table 01680): 07h the arena is damaged, 09h not a block.
        Bad(u16),
    }

    /// 07h, memory control blocks destroyed.
    // provenance: clean RBIL Table 01680
    fn damaged() -> Error {
        Error::Bad(7)
    }

    /// 09h, memory block address invalid.
    // provenance: clean RBIL Table 01680
    fn not_a_block() -> Error {
        Error::Bad(9)
    }

    /// An MCB's fields (RBIL Table 01628: 00h type, 01h owner, 03h size).
    #[derive(Clone, Copy)]
    struct Mcb {
        typ: u8,
        owner: u16,
        size: u16,
    }

    impl Mcb {
        // provenance: clean RBIL Table 01628 (4Dh 'M', 5Ah 'Z')
        fn valid(&self) -> bool {
            self.typ == b'M' || self.typ == b'Z'
        }

        // provenance: clean RBIL Table 01628 (5Ah 'Z': the last block); SPEC.md §1.1
        fn last(&self) -> bool {
            self.typ == b'Z'
        }

        // provenance: clean RBIL Table 01629 (owner 0000h: free); SPEC.md §1.1
        fn free(&self) -> bool {
            self.owner == 0
        }
    }

    /// The linear address of paragraph `seg`.
    // provenance: clean RBIL Table 01628 (an MCB is one 16-byte paragraph); SPEC.md §1.1
    fn paragraph(seg: u16) -> usize {
        (seg as usize).wrapping_mul(16)
    }

    /// The paragraph at `seg` read as an MCB; None past the end of memory.
    // provenance: clean RBIL Table 01628
    fn read(mem: &Memory, seg: u16) -> Option<Mcb> {
        let at = paragraph(seg);
        let [typ, o0, o1, s0, s1]: [u8; 5] =
            mem.bytes.get(at..at.checked_add(5)?)?.try_into().ok()?;
        Some(Mcb {
            typ,
            owner: u16::from_le_bytes([o0, o1]),
            size: u16::from_le_bytes([s0, s1]),
        })
    }

    /// The MCB at `seg`, if it is one ('M' or 'Z').
    // provenance: clean RBIL Table 01628 ('M' or 'Z'); SPEC.md §1.1, §1.4, §1.5 (09h when not an MCB)
    fn block(mem: &Memory, seg: u16) -> Option<Mcb> {
        read(mem, seg).filter(Mcb::valid)
    }

    /// Write `m` at `seg`; `fresh` (an MCB this call makes) also clears the rest of the
    /// paragraph, whose bytes are unused or the owner's name (RBIL Table 01628).
    // provenance: clean RBIL Table 01628
    fn write(mem: &mut Memory, seg: u16, m: Mcb, fresh: bool) -> Result<(), Error> {
        let at = paragraph(seg);
        let end = at.checked_add(16).ok_or_else(damaged)?;
        let p = mem.bytes.get_mut(at..end).ok_or_else(damaged)?;
        let [owner_lo, owner_hi] = m.owner.to_le_bytes();
        let [size_lo, size_hi] = m.size.to_le_bytes();
        for (i, v) in [m.typ, owner_lo, owner_hi, size_lo, size_hi]
            .into_iter()
            .enumerate()
        {
            if let Some(b) = p.get_mut(i) {
                *b = v;
            }
        }
        if fresh {
            for b in p.iter_mut().skip(5) {
                *b = 0;
            }
        }
        Ok(())
    }

    /// The segment of the MCB after the one at `seg`: seg + size + 1, None past FFFFh (a
    /// damaged chain: the segment never wraps).
    // provenance: clean RBIL INT 21/AH=52h ("walking the chain"), SPEC.md §1.1's choice
    fn next(seg: u16, m: Mcb) -> Option<u16> {
        let n = (seg as u32).checked_add(m.size as u32)?.checked_add(1)?;
        u16::try_from(n).ok()
    }

    /// Join the free blocks right after the block at `seg` into it (RBIL INT 21/AH=48h: "DOS
    /// 2.1-6.0 coalesces free blocks while scanning"; 4Ah: "merges any free blocks immediately
    /// following"): it takes each one's paragraphs, its MCB's included, and its type. Stops
    /// at a used block, the last one, or a paragraph that isn't an MCB (the walk reports that).
    /// A size past FFFFh is damage. The block as joined.
    // provenance: clean RBIL INT 21/AH=48h, 4Ah (coalescing notes)
    fn join(mem: &mut Memory, seg: u16) -> Result<Mcb, Error> {
        let mut m = block(mem, seg).ok_or_else(damaged)?;
        while !m.last() {
            let Some(n) = next(seg, m).and_then(|s| block(mem, s)) else {
                break;
            };
            if !n.free() {
                break;
            }
            let size = m
                .size
                .checked_add(1)
                .and_then(|s| s.checked_add(n.size))
                .ok_or_else(damaged)?;
            m = Mcb {
                typ: n.typ,
                owner: m.owner,
                size,
            };
            write(mem, seg, m, false)?;
        }
        Ok(m)
    }

    /// Make the block at `seg` (now `m`, at least `paras` long) exactly `paras` paragraphs
    /// owned by `owner`. Paragraphs left over become a free block after it, of the block's
    /// former type (one left over: a free MCB of size 0); the block is then 'M'. The
    /// remainder's segment, if one was made.
    // provenance: clean RBIL INT 21/AH=48h, 4Ah; SPEC.md §1.3
    fn cut(
        mem: &mut Memory,
        seg: u16,
        m: Mcb,
        paras: u16,
        owner: u16,
    ) -> Result<Option<u16>, Error> {
        if m.size <= paras {
            write(mem, seg, Mcb { owner, ..m }, false)?;
            return Ok(None);
        }
        let rest_size = m
            .size
            .checked_sub(paras)
            .and_then(|s| s.checked_sub(1))
            .ok_or_else(damaged)?;
        let rest = seg
            .checked_add(paras)
            .and_then(|s| s.checked_add(1))
            .ok_or_else(damaged)?;
        write(
            mem,
            rest,
            Mcb {
                typ: m.typ,
                owner: 0,
                size: rest_size,
            },
            true,
        )?;
        write(
            mem,
            seg,
            Mcb {
                typ: b'M',
                owner,
                size: paras,
            },
            false,
        )?;
        Ok(Some(rest))
    }

    /// The program's block at `first` (its MCB), owned by `psp`, holding the rest of
    /// conventional memory: the last block ('Z').
    // provenance: clean RBIL INT 21/AH=48h (".COM programs are initially allocated the largest available memory block")
    pub fn init(mem: &mut Memory, first: u16, psp: u16) {
        let size = TOP.saturating_sub(first).saturating_sub(1);
        let m = Mcb {
            typ: b'Z',
            owner: psp,
            size,
        };
        if write(mem, first, m, true).is_err() {
            log::warn!("dos: no memory for the program's MCB at {first:04x}h");
        }
    }

    /// The arena at program load (SPEC.md §1.2): the program's block (MCB at PSP - 1, 'Z')
    /// and, below it, the environment's (`env` the segment at PSP:2Ch, `env_len` its bytes):
    /// an 'M' block owned by the PSP reaching to the program's MCB, so 49h can free it (RBIL
    /// INT 21/AH=49h). With no room for it (no environment, or less space below the PSP than
    /// it needs) there is no environment block. The chain's first MCB.
    // provenance: clean RBIL INT 21/AH=26h (PSP 2Ch), Table 01628; SPEC.md §1.2's choices
    pub fn setup(mem: &mut Memory, psp: u16, env: u16, env_len: usize) -> u16 {
        let prog = psp.saturating_sub(1);
        init(mem, prog, psp);
        let needed = env_len.div_ceil(16);
        let room = prog.checked_sub(env).filter(|_| env != 0);
        if let Some(size) = room.filter(|&r| r as usize >= needed) {
            let m = Mcb {
                typ: b'M',
                owner: psp,
                size,
            };
            let env_mcb = env.saturating_sub(1);
            if write(mem, env_mcb, m, true).is_ok() {
                return env_mcb;
            }
        }
        log::info!(
            "dos: no room for an environment block ({env:04x}h, {env_len} bytes, PSP {psp:04x}h): the chain starts at the program's"
        );
        prog
    }

    /// Allocate (RBIL INT 21/AH=48h): low memory first fit from the chain at `first`. Each
    /// free block is joined with the free ones after it before it is measured; the first
    /// that holds `paras` is cut to that size for `owner`. Its segment (MCB + 1); TooLarge
    /// with the largest free block if none holds it; 07h on a damaged chain.
    // provenance: clean RBIL INT 21/AH=48h, 58h (strategy 00h); SPEC.md §1.3
    pub fn alloc(mem: &mut Memory, first: u16, owner: u16, paras: u16) -> Result<u16, Error> {
        let mut seg = first;
        let mut largest = 0;
        loop {
            let mut m = block(mem, seg).ok_or_else(damaged)?;
            if m.free() {
                m = join(mem, seg)?;
                if m.size >= paras {
                    cut(mem, seg, m, paras, owner)?;
                    return seg.checked_add(1).ok_or_else(damaged);
                }
                largest = largest.max(m.size);
            }
            if m.last() {
                return Err(Error::TooLarge(largest));
            }
            seg = next(seg, m).ok_or_else(damaged)?;
        }
    }

    /// Free (RBIL INT 21/AH=49h) the block at segment `block`: its MCB's owner becomes 0,
    /// and nothing else changes ("does not coalesce adjacent free blocks"). 09h if the
    /// paragraph before isn't an MCB, or the block is already free; never 07h.
    // provenance: clean RBIL INT 21/AH=49h; SPEC.md §1.4
    pub fn free(mem: &mut Memory, block_seg: u16) -> Result<(), Error> {
        let seg = block_seg.checked_sub(1).ok_or_else(not_a_block)?;
        let m = block(mem, seg).ok_or_else(not_a_block)?;
        if m.free() {
            return Err(not_a_block());
        }
        write(mem, seg, Mcb { owner: 0, ..m }, false).map_err(|_| not_a_block())
    }

    /// Resize (RBIL INT 21/AH=4Ah) the block at segment `block` to `paras`, in place. The free
    /// blocks after it are joined into one free neighbour first. Shrinking leaves the rest a
    /// free block, joined with what follows; growing takes from the free neighbour. If it
    /// can't grow that far it grows as far as it can and fails with TooLarge(that size)
    /// (DOS 2.1-6.0: "as large as possible"). 09h if the paragraph before isn't an MCB; 07h
    /// if the chain is damaged where the neighbour should be, or the sizes overflow.
    // provenance: clean RBIL INT 21/AH=4Ah; SPEC.md §1.5
    pub fn resize(mem: &mut Memory, block_seg: u16, paras: u16) -> Result<(), Error> {
        let seg = block_seg.checked_sub(1).ok_or_else(not_a_block)?;
        let m = block(mem, seg).ok_or_else(not_a_block)?;
        let neighbour = if m.last() {
            None
        } else {
            let n_seg = next(seg, m).ok_or_else(damaged)?;
            let n = block(mem, n_seg).ok_or_else(damaged)?;
            if n.free() {
                Some(join(mem, n_seg)?)
            } else {
                None
            }
        };
        if paras <= m.size {
            if let Some(rest) = cut(mem, seg, m, paras, m.owner)? {
                join(mem, rest)?;
            }
            return Ok(());
        }
        let grown = match neighbour {
            Some(n) => Mcb {
                typ: n.typ,
                owner: m.owner,
                size: m
                    .size
                    .checked_add(1)
                    .and_then(|s| s.checked_add(n.size))
                    .ok_or_else(damaged)?,
            },
            None => m,
        };
        if grown.size >= paras {
            cut(mem, seg, grown, paras, m.owner)?;
            Ok(())
        } else {
            write(mem, seg, grown, false)?;
            Err(Error::TooLarge(grown.size))
        }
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

// provenance: clean fact: INT 21h AH=4Ah resize memory block; AX = the block's segment on success: value as observed (RBIL doesn't document it) (issue 0668)
/// Resize memory (RBIL INT 21/AH=4Ah): the block at ES to BX paragraphs, in place; 08h with
/// BX = the most it can have (the block already grown to that) if the memory after it is in
/// use, 09h if ES isn't a block, 07h if the arena is damaged after it.
pub fn resize(ctx: &mut Context) {
    let paras = ctx.cpu.regs.get_bx();
    match mcb::resize(&mut ctx.memory, ctx.cpu.regs.es, paras) {
        Ok(()) => {
            ok(ctx);
            // AX = the segment, as observed in a running DOS environment; the docs don't say.
            ctx.cpu.regs.set_ax(ctx.cpu.regs.es);
        }
        Err(mcb::Error::TooLarge(max)) => {
            ctx.cpu.regs.set_bx(max);
            fail(ctx, 8);
        }
        Err(mcb::Error::Bad(code)) => fail(ctx, code),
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

// provenance: clean fact: INT 21h AX=4B03h load overlay; AX and DX zero on success: value as observed (RBIL doesn't document it) (issue 0668)
/// Load overlay (RBIL INT 21/AX=4B03h): DS:DX the file, ES:BX the parameter block (WORD the
/// segment to load at, WORD the relocation factor). An MZ file's load image goes there, its
/// relocations adjusted by the factor; another file is loaded whole, as it is. A missing file
/// is 02h; a damaged MZ header, or an image that doesn't fit in memory, 0Bh (invalid
/// format). On success AX and DX are 0 (as observed in a running DOS environment; RBIL leaves
/// them undefined).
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
