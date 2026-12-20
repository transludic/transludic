//! LE ("linear executable") images, as DOS extenders like DOS/4GW load them: 32-bit objects
//! (code, data) with internal fixups, behind an MZ stub (often the extender itself).
//!
//! References: the IBM "LX - Linear eXecutable Module Format Description" (LE differs in the
//! object page table entries and the data pages offset) and Watcom's wlink output.

use anyhow::{anyhow, bail};

/// Object flags (the LX object table's).
pub mod flags {
    pub const READABLE: u32 = 0x0001;
    pub const WRITABLE: u32 = 0x0002;
    pub const EXECUTABLE: u32 = 0x0004;
    /// 32-bit ("big") default operand size.
    pub const BIG: u32 = 0x2000;
}

#[derive(Debug)]
pub struct LEObject {
    /// Preferred linear address.
    pub base: u32,
    /// Size in memory (the image data may be shorter; the rest is zero).
    pub size: u32,
    pub flags: u32,
    /// The object's bytes from the file (whole pages, possibly shorter than `size`).
    pub data: Vec<u8>,
}

impl LEObject {
    pub fn is_code(&self) -> bool {
        self.flags & flags::EXECUTABLE != 0
    }
    pub fn is_writable(&self) -> bool {
        self.flags & flags::WRITABLE != 0
    }
}

/// One internal fixup: a value at `src_off` in object `src_obj` that refers to `target_off` in
/// object `target_obj` (objects 0-based).
#[derive(Debug, Clone, Copy)]
pub struct LEFixup {
    pub src_obj: usize,
    /// Offset in the source object; may be negative for a fixup that starts in the previous page.
    pub src_off: i64,
    /// Source type (low nibble of the source byte): 7 = 32-bit offset, 8 = 32-bit self-relative,
    /// 5 = 16-bit offset, 2 = 16-bit selector, 6 = 16:32 pointer, 3 = 16:16 pointer, 0 = byte.
    pub kind: u8,
    pub target_obj: usize,
    pub target_off: u32,
}

#[derive(Debug)]
pub struct LE {
    /// File offset of the MZ stub the LE header belongs to (the LE's offsets count from it).
    pub stub_offset: usize,
    pub header_offset: usize,
    pub objects: Vec<LEObject>,
    /// Entry point: object (0-based) and offset.
    pub entry: (usize, u32),
    /// Initial stack pointer: object (0-based) and offset.
    pub stack: (usize, u32),
    pub fixups: Vec<LEFixup>,
}

fn u16_at(buf: &[u8], at: usize) -> anyhow::Result<u16> {
    let b = buf
        .get(at..at + 2)
        .ok_or_else(|| anyhow!("LE: read past end at {at:#x}"))?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(buf: &[u8], at: usize) -> anyhow::Result<u32> {
    let b = buf
        .get(at..at + 4)
        .ok_or_else(|| anyhow!("LE: read past end at {at:#x}"))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u8_at(buf: &[u8], at: usize) -> anyhow::Result<u8> {
    buf.get(at)
        .copied()
        .ok_or_else(|| anyhow!("LE: read past end at {at:#x}"))
}

/// Where the LE header is: the MZ stub whose new-header offset (0x3c) points at "LE\0\0". A
/// bound DOS/4GW program is the extender's MZ image followed by a second, small MZ stub that
/// points at the LE header; the first stub's 0x3c field means nothing.
pub fn find(buf: &[u8]) -> Option<(usize, usize)> {
    let mut stub = 0;
    while stub + 0x40 <= buf.len() {
        if &buf[stub..stub + 2] == b"MZ" {
            let ofs = u32_at(buf, stub + 0x3c).ok()? as usize;
            let le = stub.checked_add(ofs)?;
            if le + 4 <= buf.len() && &buf[le..le + 4] == b"LE\0\0" {
                return Some((stub, le));
            }
        }
        stub += 2;
    }
    None
}

impl LE {
    pub fn parse(buf: &[u8]) -> anyhow::Result<LE> {
        let (stub, le) = find(buf).ok_or_else(|| anyhow!("no LE header"))?;
        let h = |o: usize| u32_at(buf, le + o);
        let page_count = h(0x14)? as usize;
        let entry = (h(0x18)? as usize, h(0x1c)?);
        let stack = (h(0x20)? as usize, h(0x24)?);
        let page_size = h(0x28)? as usize;
        let last_page = h(0x2c)? as usize;
        let object_table = le + h(0x40)? as usize;
        let object_count = h(0x44)? as usize;
        let page_map = le + h(0x48)? as usize;
        let fixup_pages = le + h(0x68)? as usize;
        let fixup_records = le + h(0x6c)? as usize;
        // LE (unlike LX) counts the data pages from the start of the file the header is in,
        // which for a bound program is the second stub.
        let data_pages = stub + h(0x80)? as usize;
        if page_size == 0 || entry.0 == 0 || entry.0 > object_count {
            bail!("LE: bad header");
        }
        // The stack's object, like the entry's, must exist (0 is taken as the first).
        if stack.0 > object_count {
            bail!("LE: stack object {} of {object_count}", stack.0);
        }

        // Each object's pages, and the logical page numbers fixups are indexed by.
        let mut objects = Vec::new();
        // (object, page index within it) for each logical page, 1-based like the page map.
        let mut page_owner = vec![(usize::MAX, 0usize); page_count + 1];
        for i in 0..object_count {
            let o = object_table + i * 24;
            let size = u32_at(buf, o)?;
            let base = u32_at(buf, o + 4)?;
            let oflags = u32_at(buf, o + 8)?;
            let first = u32_at(buf, o + 12)? as usize;
            let count = u32_at(buf, o + 16)? as usize;
            let mut data = Vec::with_capacity(count * page_size);
            for p in 0..count {
                let logical = first + p;
                if logical == 0 || logical > page_count {
                    bail!("LE: object {} page {logical} out of range", i + 1);
                }
                page_owner[logical] = (i, p);
                // LE page map entry: a 24-bit big-endian page number, then flags.
                let e = page_map + (logical - 1) * 4;
                let num = ((u8_at(buf, e)? as usize) << 16)
                    | ((u8_at(buf, e + 1)? as usize) << 8)
                    | u8_at(buf, e + 2)? as usize;
                let pflags = u8_at(buf, e + 3)?;
                if pflags != 0 {
                    bail!("LE: page {logical} has flags {pflags:#x} (only plain pages supported)");
                }
                let len = if num == page_count {
                    last_page
                } else {
                    page_size
                };
                let at = data_pages + (num - 1) * page_size;
                let bytes = buf
                    .get(at..at + len)
                    .ok_or_else(|| anyhow!("LE: page {num} past end of file"))?;
                data.extend_from_slice(bytes);
                data.resize((p + 1) * page_size, 0);
            }
            objects.push(LEObject {
                base,
                size,
                flags: oflags,
                data,
            });
        }

        let mut fixups = Vec::new();
        for logical in 1..=page_count {
            let start = fixup_records + u32_at(buf, fixup_pages + (logical - 1) * 4)? as usize;
            let end = fixup_records + u32_at(buf, fixup_pages + logical * 4)? as usize;
            let (src_obj, page_index) = page_owner[logical];
            if src_obj == usize::MAX {
                if start != end {
                    bail!("LE: fixups for page {logical}, which no object owns");
                }
                continue;
            }
            let page_start = (page_index * page_size) as i64;
            let mut at = start;
            while at < end {
                let src = u8_at(buf, at)?;
                let tflags = u8_at(buf, at + 1)?;
                at += 2;
                let list = src & 0x20 != 0;
                let kind = src & 0xf;
                let (count, single) = if list {
                    let n = u8_at(buf, at)? as usize;
                    at += 1;
                    (n, 0i16)
                } else {
                    let o = u16_at(buf, at)? as i16;
                    at += 2;
                    (1, o)
                };
                if tflags & 3 != 0 {
                    bail!("LE: page {logical}: only internal fixups are supported ({tflags:#x})");
                }
                let target_obj = if tflags & 0x40 != 0 {
                    let o = u16_at(buf, at)? as usize;
                    at += 2;
                    o
                } else {
                    let o = u8_at(buf, at)? as usize;
                    at += 1;
                    o
                };
                if target_obj == 0 || target_obj > object_count {
                    bail!("LE: page {logical}: fixup to object {target_obj}");
                }
                let mut target_off = 0;
                if kind != 2 {
                    if tflags & 0x10 != 0 {
                        target_off = u32_at(buf, at)?;
                        at += 4;
                    } else {
                        target_off = u16_at(buf, at)? as u32;
                        at += 2;
                    }
                }
                if tflags & 0x04 != 0 {
                    // Additive value.
                    let add = if tflags & 0x20 != 0 {
                        let v = u32_at(buf, at)?;
                        at += 4;
                        v
                    } else {
                        let v = u16_at(buf, at)? as u32;
                        at += 2;
                        v
                    };
                    target_off = target_off.wrapping_add(add);
                }
                let mut push = |off: i16| {
                    fixups.push(LEFixup {
                        src_obj,
                        src_off: page_start + off as i64,
                        kind,
                        target_obj: target_obj - 1,
                        target_off,
                    })
                };
                if list {
                    for _ in 0..count {
                        let o = u16_at(buf, at)? as i16;
                        at += 2;
                        push(o);
                    }
                } else {
                    push(single);
                }
            }
        }

        Ok(LE {
            stub_offset: stub,
            header_offset: le,
            objects,
            entry: (entry.0 - 1, entry.1),
            stack: (stack.0.max(1) - 1, stack.1),
            fixups,
        })
    }

    /// Apply the fixups for objects placed at `bases` (one per object): `write(addr, bytes)`
    /// stores each patched value. `selector(obj)` gives the selector of an object for selector
    /// and far-pointer fixups.
    pub fn relocate(
        &self,
        bases: &[u32],
        selector: impl Fn(usize) -> u16,
        mut write: impl FnMut(u32, &[u8]),
    ) {
        for f in &self.fixups {
            let at = (bases[f.src_obj] as i64 + f.src_off) as u32;
            let target = bases[f.target_obj].wrapping_add(f.target_off);
            match f.kind {
                0 => write(at, &[target as u8]),
                2 => write(at, &selector(f.target_obj).to_le_bytes()),
                3 => {
                    write(at, &(target as u16).to_le_bytes());
                    write(at + 2, &selector(f.target_obj).to_le_bytes());
                }
                5 => write(at, &(target as u16).to_le_bytes()),
                6 => {
                    write(at, &target.to_le_bytes());
                    write(at + 4, &selector(f.target_obj).to_le_bytes());
                }
                7 => write(at, &target.to_le_bytes()),
                8 => write(at, &target.wrapping_sub(at.wrapping_add(4)).to_le_bytes()),
                k => log::warn!("LE: fixup kind {k} at {at:#x} not applied"),
            }
        }
    }

    /// Absolute addresses of every 32-bit offset fixup (kind 7) for objects at `bases`, with the
    /// value it stores: pointers to code among them are code candidates (like PE relocations).
    pub fn pointer_fixups(&self, bases: &[u32]) -> Vec<(u32, u32, usize)> {
        self.fixups
            .iter()
            .filter(|f| f.kind == 7)
            .map(|f| {
                (
                    (bases[f.src_obj] as i64 + f.src_off) as u32,
                    bases[f.target_obj].wrapping_add(f.target_off),
                    f.target_obj,
                )
            })
            .collect()
    }
}
