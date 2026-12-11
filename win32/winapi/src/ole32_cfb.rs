// provenance-default: clean (written from Microsoft's [MS-CFB] Compound File Binary File Format specification; no Wine source)
//! The compound file (docfile) format, read whole into a tree and written whole from it: the
//! container of ole32's structured storage (StgCreateDocfile, StgOpenStorage and the IStorage
//! and IStream objects in ole32_storage.rs). Written from Microsoft's open specification
//! [MS-CFB] (v3: 512-byte sectors; v4 files, 4096-byte sectors, are read too).
//!
//! Pure data: no guest memory, no Context. Every size read from a file is checked; a malformed
//! file is an error, never a panic.

/// A directory entry's object type ([MS-CFB] 2.6.1 Object Type).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Storage = 1,
    Stream = 2,
    Root = 5,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// The name in UTF-16, without the NUL (at most 31 units).
    pub name: Vec<u16>,
    pub kind: Kind,
    pub clsid: [u8; 16],
    pub state_bits: u32,
    pub ctime: u64,
    pub mtime: u64,
    /// A stream's bytes.
    pub data: Vec<u8>,
    /// A storage's children: indexes into `Compound::entries`.
    pub children: Vec<usize>,
}

impl Entry {
    pub fn new(name: Vec<u16>, kind: Kind) -> Entry {
        Entry {
            name,
            kind,
            clsid: [0; 16],
            state_bits: 0,
            ctime: 0,
            mtime: 0,
            data: Vec::new(),
            children: Vec::new(),
        }
    }
}

/// A compound file: entries[0] is the root storage. A destroyed entry is None.
#[derive(Clone, Debug)]
pub struct Compound {
    pub entries: Vec<Option<Entry>>,
}

const SIGNATURE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
const FREESECT: u32 = 0xffff_ffff;
const ENDOFCHAIN: u32 = 0xffff_fffe;
const FATSECT: u32 = 0xffff_fffd;
const DIFSECT: u32 = 0xffff_fffc;
const NOSTREAM: u32 = 0xffff_ffff;
const MINI_CUTOFF: usize = 4096;
const MINI_SECTOR: usize = 64;

/// Why a file isn't a compound file we can read.
#[derive(Debug, PartialEq, Eq)]
pub enum Bad {
    /// Not a compound file (no signature, or too short): STG_E_FILEALREADYEXISTS/INVALIDHEADER.
    NotCompound,
    /// The signature is there but a structure is broken: STG_E_DOCFILECORRUPT.
    Corrupt,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(o..o.checked_add(2)?)?.try_into().ok()?,
    ))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(o..o.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        b.get(o..o.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// Whether `b` starts with the compound file signature ([MS-CFB] 2.2 Header Signature).
pub fn is_compound(b: &[u8]) -> bool {
    b.len() >= 512 && b.get(..8) == Some(&SIGNATURE[..])
}

/// [MS-CFB] 2.6.4: names compare by length first, then code unit by code unit upper-cased.
pub fn name_cmp(a: &[u16], b: &[u16]) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| {
        let up = |c: u16| -> u32 {
            char::from_u32(c as u32)
                .and_then(|ch| {
                    let mut u = ch.to_uppercase();
                    match (u.next(), u.next()) {
                        (Some(x), None) if (x as u32) < 0x1_0000 => Some(x as u32),
                        _ => None,
                    }
                })
                .unwrap_or(c as u32)
        };
        a.iter().map(|&c| up(c)).cmp(b.iter().map(|&c| up(c)))
    })
}

/// A directory entry's stream size: a v3 file's high dword may be garbage, so it's masked
/// ([MS-CFB] 2.6.3), for the root entry as for streams; None when it doesn't fit a usize (wasm32).
fn entry_size(e: &[u8], ssz: usize) -> Option<usize> {
    let mut size = u64_at(e, 0x78)?;
    if ssz == 512 {
        size &= 0xffff_ffff;
    }
    usize::try_from(size).ok()
}

struct Reader<'a> {
    b: &'a [u8],
    ssz: usize,
    fat: Vec<u32>,
}

impl Reader<'_> {
    fn sector(&self, s: u32) -> Option<&[u8]> {
        let off = (s as usize).checked_add(1)?.checked_mul(self.ssz)?;
        let end = off.checked_add(self.ssz)?;
        // The last sector may be short in a truncated file: what's there.
        if off >= self.b.len() {
            return None;
        }
        self.b.get(off..end.min(self.b.len()))
    }

    /// The sectors of a chain from `start`, None on a loop or a bad link.
    fn chain(&self, start: u32, fat: &[u32]) -> Option<Vec<u32>> {
        let mut out = Vec::new();
        let mut s = start;
        while s != ENDOFCHAIN {
            if out.len() > fat.len() {
                return None; // a loop
            }
            out.push(s);
            s = *fat.get(s as usize)?;
        }
        Some(out)
    }

    fn read_chain(&self, start: u32, len: Option<usize>) -> Option<Vec<u8>> {
        let mut v = Vec::new();
        for s in self.chain(start, &self.fat)? {
            v.extend_from_slice(self.sector(s)?);
            if len.is_some_and(|l| v.len() >= l) {
                break;
            }
        }
        if let Some(l) = len {
            if v.len() < l {
                return None;
            }
            v.truncate(l);
        }
        Some(v)
    }
}

/// Parse a compound file.
pub fn parse(b: &[u8]) -> Result<Compound, Bad> {
    if !is_compound(b) {
        return Err(Bad::NotCompound);
    }
    parse_inner(b).ok_or(Bad::Corrupt)
}

fn parse_inner(b: &[u8]) -> Option<Compound> {
    let major = u16_at(b, 0x1a)?;
    let shift = u16_at(b, 0x1e)?;
    let ssz = match (major, shift) {
        (3, 9) => 512,
        (4, 12) => 4096,
        _ => return None,
    };
    if u16_at(b, 0x20)? != 6 {
        return None;
    }
    let n_fat = u32_at(b, 0x2c)? as usize;
    // More FAT sectors than the file has sectors: corrupt ([MS-CFB] 2.2 Number of FAT Sectors).
    if n_fat > (b.len() >> shift).saturating_add(1) {
        return None;
    }
    let dir_start = u32_at(b, 0x30)?;
    let minifat_start = u32_at(b, 0x3c)?;
    let n_minifat = u32_at(b, 0x40)? as usize;
    let mut difat_sect = u32_at(b, 0x44)?;
    let mut r = Reader {
        b,
        ssz,
        fat: Vec::new(),
    };
    // The FAT's sectors: 109 in the header, then the DIFAT chain.
    let mut fat_sects: Vec<u32> = (0..109usize)
        .filter_map(|i| u32_at(b, 0x4c_usize.wrapping_add(i.wrapping_mul(4))))
        .filter(|&s| s != FREESECT)
        .collect();
    let mut hops = 0usize;
    while difat_sect != ENDOFCHAIN && difat_sect != FREESECT && fat_sects.len() < n_fat {
        hops = hops.saturating_add(1);
        if hops > (b.len() >> shift).saturating_add(1) {
            return None;
        }
        let sec = r.sector(difat_sect)?;
        let per = (ssz >> 2).saturating_sub(1);
        for i in 0..per {
            let s = u32_at(sec, i.wrapping_mul(4))?;
            if s != FREESECT {
                fat_sects.push(s);
            }
        }
        difat_sect = u32_at(sec, per.wrapping_mul(4))?;
    }
    fat_sects.truncate(n_fat);
    let mut fat = Vec::new();
    for &s in &fat_sects {
        let sec = r.sector(s)?;
        fat.extend((0..ssz >> 2).map(|i| u32_at(sec, i.wrapping_mul(4)).unwrap_or(FREESECT)));
    }
    r.fat = fat;
    // The directory.
    let dir = r.read_chain(dir_start, None)?;
    let n_dir = dir.len() >> 7;
    let raw = |i: usize| dir.get(i.wrapping_mul(128)..i.wrapping_mul(128).wrapping_add(128));
    let root = raw(0)?;
    if root.get(0x42) != Some(&(Kind::Root as u8)) {
        return None;
    }
    // The mini FAT and the mini stream (the root entry's stream).
    let minifat_bytes = if n_minifat > 0 && minifat_start != ENDOFCHAIN {
        r.read_chain(minifat_start, None)?
    } else {
        Vec::new()
    };
    let minifat: Vec<u32> = (0..minifat_bytes.len() >> 2)
        .filter_map(|i| u32_at(&minifat_bytes, i.wrapping_mul(4)))
        .collect();
    let root_start = u32_at(root, 0x74)?;
    let root_size = entry_size(root, ssz)?;
    let ministream = if root_size > 0 {
        r.read_chain(root_start, Some(root_size))?
    } else {
        Vec::new()
    };
    let read_entry = |i: usize| -> Option<(Entry, u32, u32, u32)> {
        let e = raw(i)?;
        let nlen = (u16_at(e, 0x40)? as usize).min(64);
        let units = nlen.saturating_sub(2) >> 1;
        let name: Vec<u16> = (0..units)
            .filter_map(|k| u16_at(e, k.wrapping_mul(2)))
            .collect();
        let kind = match *e.get(0x42)? {
            1 => Kind::Storage,
            2 => Kind::Stream,
            5 => Kind::Root,
            _ => return None,
        };
        let mut en = Entry::new(name, kind);
        en.clsid = e.get(0x50..0x60)?.try_into().ok()?;
        en.state_bits = u32_at(e, 0x60)?;
        en.ctime = u64_at(e, 0x64)?;
        en.mtime = u64_at(e, 0x6c)?;
        if kind == Kind::Stream {
            let start = u32_at(e, 0x74)?;
            let size = entry_size(e, ssz)?;
            en.data = if size == 0 {
                Vec::new()
            } else if size < MINI_CUTOFF {
                let mut v = Vec::with_capacity(size);
                for s in r.chain(start, &minifat)? {
                    let o = (s as usize).checked_mul(MINI_SECTOR)?;
                    // The mini stream's last mini sector may be short (the root's size need
                    // not be a multiple of 64): what's there.
                    let end = o.checked_add(MINI_SECTOR)?.min(ministream.len());
                    v.extend_from_slice(ministream.get(o..end)?);
                    if v.len() >= size {
                        break;
                    }
                }
                if v.len() < size {
                    return None;
                }
                v.truncate(size);
                v
            } else {
                r.read_chain(start, Some(size))?
            };
        }
        Some((en, u32_at(e, 0x44)?, u32_at(e, 0x48)?, u32_at(e, 0x4c)?))
    };
    // Walk the tree from the root: each storage's child is the root of its siblings' tree.
    let mut out = Compound {
        entries: Vec::new(),
    };
    let (root_e, _, _, root_child) = read_entry(0)?;
    out.entries.push(Some(root_e));
    let mut seen = vec![false; n_dir];
    *seen.first_mut()? = true;
    let mut work = vec![(0usize, root_child)];
    while let Some((parent, child)) = work.pop() {
        let mut stack = vec![child];
        while let Some(i) = stack.pop() {
            if i == NOSTREAM {
                continue;
            }
            let iu = i as usize;
            if *seen.get(iu)? {
                return None; // a cycle or a shared node
            }
            *seen.get_mut(iu)? = true;
            let (en, left, right, sub) = read_entry(iu)?;
            if en.kind == Kind::Root {
                return None;
            }
            let is_storage = en.kind == Kind::Storage;
            let idx = out.entries.len();
            out.entries.push(Some(en));
            out.entries.get_mut(parent)?.as_mut()?.children.push(idx);
            if is_storage {
                work.push((idx, sub));
            }
            stack.push(left);
            stack.push(right);
        }
    }
    Some(out)
}

impl Compound {
    /// An empty compound file: a root storage with no children.
    pub fn new() -> Compound {
        let root = Entry::new("Root Entry".encode_utf16().collect(), Kind::Root);
        Compound {
            entries: vec![Some(root)],
        }
    }

    pub fn get(&self, i: usize) -> Option<&Entry> {
        self.entries.get(i).and_then(|e| e.as_ref())
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut Entry> {
        self.entries.get_mut(i).and_then(|e| e.as_mut())
    }

    /// The child of storage `parent` named `name` (compared as [MS-CFB] does).
    pub fn find(&self, parent: usize, name: &[u16]) -> Option<usize> {
        self.get(parent)?.children.iter().copied().find(|&c| {
            self.get(c)
                .is_some_and(|e| name_cmp(&e.name, name) == std::cmp::Ordering::Equal)
        })
    }

    /// Add a child entry to storage `parent`; its index.
    pub fn add(&mut self, parent: usize, e: Entry) -> Option<usize> {
        self.get(parent)?;
        let i = self.entries.len();
        self.entries.push(Some(e));
        self.get_mut(parent)?.children.push(i);
        Some(i)
    }

    /// Remove `child` (and, for a storage, everything under it) from `parent`.
    pub fn remove(&mut self, parent: usize, child: usize) {
        if let Some(p) = self.get_mut(parent) {
            p.children.retain(|&c| c != child);
        }
        let mut stack = vec![child];
        while let Some(i) = stack.pop() {
            if let Some(e) = self.entries.get_mut(i).and_then(|e| e.take()) {
                stack.extend(e.children);
            }
        }
    }

    /// The file's bytes, version 3 (512-byte sectors).
    pub fn serialize(&self) -> Vec<u8> {
        const SSZ: usize = 512;
        const PER: usize = 128;
        // Directory order: depth first from the root; each entry's new index.
        let mut order: Vec<usize> = Vec::new();
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            if self.get(i).is_none() {
                continue;
            }
            order.push(i);
            if let Some(e) = self.get(i) {
                stack.extend(e.children.iter().rev());
            }
        }
        let mut newidx = vec![NOSTREAM; self.entries.len()];
        for (n, &i) in order.iter().enumerate() {
            set(&mut newidx, i, n as u32);
        }
        // Mini stream: small streams packed in 64-byte mini sectors.
        let mut ministream: Vec<u8> = Vec::new();
        let mut minifat: Vec<u32> = Vec::new();
        let mut start = vec![ENDOFCHAIN; order.len()];
        // Regular sectors: (contents, first sector) assigned after the FAT size is known.
        let mut big: Vec<(usize, &[u8])> = Vec::new(); // (dir index, data)
        for (n, &i) in order.iter().enumerate() {
            let Some(e) = self.get(i) else { continue };
            if e.kind != Kind::Stream || e.data.is_empty() {
                continue;
            }
            if e.data.len() < MINI_CUTOFF {
                let first = (ministream.len() >> 6) as u32;
                let count = e.data.len().div_ceil(MINI_SECTOR);
                for k in 0..count {
                    minifat.push(if k.wrapping_add(1) == count {
                        ENDOFCHAIN
                    } else {
                        first.wrapping_add(k as u32).wrapping_add(1)
                    });
                }
                ministream.extend_from_slice(&e.data);
                ministream.resize(
                    ministream
                        .len()
                        .div_ceil(MINI_SECTOR)
                        .saturating_mul(MINI_SECTOR),
                    0,
                );
                set(&mut start, n, first);
            } else {
                big.push((n, &e.data));
            }
        }
        let sectors = |len: usize| len.div_ceil(SSZ);
        let dir_secs = order.len().saturating_mul(128).div_ceil(SSZ).max(1);
        let minifat_secs = sectors(minifat.len().saturating_mul(4));
        let mini_secs = sectors(ministream.len());
        let data_secs: usize = big
            .iter()
            .map(|b| sectors(b.1.len()))
            .fold(mini_secs, usize::saturating_add);
        // FAT and DIFAT sizes: grow until they cover every sector including themselves.
        let (mut n_fat, mut n_difat) = (1usize, 0usize);
        loop {
            let total = dir_secs
                .saturating_add(minifat_secs)
                .saturating_add(data_secs)
                .saturating_add(n_fat)
                .saturating_add(n_difat);
            let need_fat = total.div_ceil(PER);
            let need_difat = need_fat.saturating_sub(109).div_ceil(PER - 1);
            if need_fat <= n_fat && need_difat <= n_difat {
                break;
            }
            n_fat = need_fat.max(n_fat);
            n_difat = need_difat.max(n_difat);
        }
        let total = dir_secs
            .saturating_add(minifat_secs)
            .saturating_add(data_secs)
            .saturating_add(n_fat)
            .saturating_add(n_difat);
        let mut fat = vec![FREESECT; n_fat.saturating_mul(PER)];
        // The FAT's own sectors first, then the DIFAT's, then the chains.
        let fat_first = 0usize;
        let difat_first = n_fat;
        for k in 0..n_fat {
            set(&mut fat, fat_first + k, FATSECT);
        }
        for k in 0..n_difat {
            set(&mut fat, difat_first.wrapping_add(k), DIFSECT);
        }
        let mut next = n_fat.saturating_add(n_difat);
        let mut alloc_chain = |count: usize, fat: &mut Vec<u32>| -> u32 {
            if count == 0 {
                return ENDOFCHAIN;
            }
            let first = next;
            for k in 0..count {
                let v = if k.wrapping_add(1) == count {
                    ENDOFCHAIN
                } else {
                    first.wrapping_add(k).wrapping_add(1) as u32
                };
                set(fat, first.wrapping_add(k), v);
            }
            next = next.saturating_add(count);
            first as u32
        };
        let dir_start = alloc_chain(dir_secs, &mut fat);
        let minifat_start = alloc_chain(minifat_secs, &mut fat);
        let mini_start = alloc_chain(mini_secs, &mut fat);
        let mut big_start = Vec::new();
        for (n, d) in &big {
            big_start.push((*n, alloc_chain(sectors(d.len()), &mut fat)));
        }
        for (n, s) in big_start {
            set(&mut start, n, s);
        }
        let mut out = vec![0u8; SSZ.saturating_mul(total.saturating_add(1))];
        let sec = |s: usize| SSZ.wrapping_mul(s.wrapping_add(1));
        // Header ([MS-CFB] 2.2).
        put(&mut out, 0, &SIGNATURE);
        let put16 = |o: &mut Vec<u8>, at: usize, v: u16| put(o, at, &v.to_le_bytes());
        let put32 = |o: &mut Vec<u8>, at: usize, v: u32| put(o, at, &v.to_le_bytes());
        put16(&mut out, 0x18, 0x3e);
        put16(&mut out, 0x1a, 3);
        put16(&mut out, 0x1c, 0xfffe);
        put16(&mut out, 0x1e, 9);
        put16(&mut out, 0x20, 6);
        put32(&mut out, 0x2c, n_fat as u32);
        put32(&mut out, 0x30, dir_start);
        put32(&mut out, 0x38, MINI_CUTOFF as u32);
        put32(&mut out, 0x3c, minifat_start);
        put32(&mut out, 0x40, minifat_secs as u32);
        put32(
            &mut out,
            0x44,
            if n_difat > 0 {
                difat_first as u32
            } else {
                ENDOFCHAIN
            },
        );
        put32(&mut out, 0x48, n_difat as u32);
        for k in 0..109 {
            let v = if k < n_fat {
                (fat_first + k) as u32
            } else {
                FREESECT
            };
            put32(&mut out, 0x4c_usize.wrapping_add(k.wrapping_mul(4)), v);
        }
        for d in 0..n_difat {
            let base = sec(difat_first.wrapping_add(d));
            for k in 0..PER - 1 {
                let f = d.wrapping_mul(PER - 1).wrapping_add(109).wrapping_add(k);
                let v = if f < n_fat {
                    (fat_first + f) as u32
                } else {
                    FREESECT
                };
                put32(&mut out, base.wrapping_add(k.wrapping_mul(4)), v);
            }
            let link = if d.wrapping_add(1) < n_difat {
                difat_first.wrapping_add(d).wrapping_add(1) as u32
            } else {
                ENDOFCHAIN
            };
            put32(&mut out, base.wrapping_add((PER - 1).wrapping_mul(4)), link);
        }
        for (k, v) in fat.iter().enumerate() {
            put32(&mut out, sec(fat_first).wrapping_add(k.wrapping_mul(4)), *v);
        }
        // Mini FAT, padded with free entries.
        if minifat_start != ENDOFCHAIN {
            let base = sec(minifat_start as usize);
            for k in 0..minifat_secs.saturating_mul(PER) {
                put32(
                    &mut out,
                    base.wrapping_add(k.wrapping_mul(4)),
                    minifat.get(k).copied().unwrap_or(FREESECT),
                );
            }
        }
        // Stream data.
        let write_run = |o: &mut Vec<u8>, first: u32, d: &[u8]| {
            if first != ENDOFCHAIN {
                let base = sec(first as usize);
                put(o, base, d);
            }
        };
        write_run(&mut out, mini_start, &ministream);
        for (n, d) in &big {
            write_run(&mut out, start.get(*n).copied().unwrap_or(ENDOFCHAIN), d);
        }
        // Directory: each storage's children as a balanced red-black tree.
        let mut links = vec![(NOSTREAM, NOSTREAM, NOSTREAM, 1u8); order.len()]; // left, right, child, color
        for (n, &i) in order.iter().enumerate() {
            let Some(e) = self.get(i) else { continue };
            let mut kids: Vec<usize> = e
                .children
                .iter()
                .copied()
                .filter(|&c| self.get(c).is_some())
                .collect();
            kids.sort_by(|&a, &b| match (self.get(a), self.get(b)) {
                (Some(x), Some(y)) => name_cmp(&x.name, &y.name),
                _ => std::cmp::Ordering::Equal,
            });
            let ids: Vec<u32> = kids
                .iter()
                .map(|&c| newidx.get(c).copied().unwrap_or(NOSTREAM))
                .collect();
            let depth = usize::BITS.saturating_sub(ids.len().leading_zeros()); // levels of a balanced tree
            let root = build_tree(&ids, 0, depth as usize, &mut links);
            if let Some(l) = links.get_mut(n) {
                l.2 = root;
            }
        }
        let dir_base = sec(dir_start as usize);
        for k in order.len()..dir_secs.saturating_mul(4) {
            // Unused entries: empty, siblings and child NOSTREAM ([MS-CFB] 2.6.3).
            let o = dir_base.wrapping_add(k.wrapping_mul(128));
            put32(&mut out, o.wrapping_add(0x44), NOSTREAM);
            put32(&mut out, o.wrapping_add(0x48), NOSTREAM);
            put32(&mut out, o.wrapping_add(0x4c), NOSTREAM);
        }
        for (n, &i) in order.iter().enumerate() {
            let Some(e) = self.get(i) else { continue };
            let o = dir_base.wrapping_add(n.wrapping_mul(128));
            let name: Vec<u16> = e.name.iter().copied().take(31).collect();
            for (k, c) in name.iter().enumerate() {
                put16(&mut out, o.wrapping_add(k.wrapping_mul(2)), *c);
            }
            put16(
                &mut out,
                o.wrapping_add(0x40),
                name.len().wrapping_mul(2).wrapping_add(2) as u16,
            );
            let l = links
                .get(n)
                .copied()
                .unwrap_or((NOSTREAM, NOSTREAM, NOSTREAM, 1));
            put(
                &mut out,
                o.wrapping_add(0x42),
                &[e.kind as u8, if n == 0 { 1 } else { l.3 }],
            );
            put32(&mut out, o.wrapping_add(0x44), l.0);
            put32(&mut out, o.wrapping_add(0x48), l.1);
            put32(&mut out, o.wrapping_add(0x4c), l.2);
            put(&mut out, o.wrapping_add(0x50), &e.clsid);
            put32(&mut out, o.wrapping_add(0x60), e.state_bits);
            put(&mut out, o.wrapping_add(0x64), &e.ctime.to_le_bytes());
            put(&mut out, o.wrapping_add(0x6c), &e.mtime.to_le_bytes());
            let (st, size) = match e.kind {
                Kind::Root => (mini_start, ministream.len() as u64),
                Kind::Stream => (
                    start.get(n).copied().unwrap_or(ENDOFCHAIN),
                    e.data.len() as u64,
                ),
                Kind::Storage => (0, 0),
            };
            let st = if e.kind == Kind::Stream && e.data.is_empty() {
                ENDOFCHAIN
            } else {
                st
            };
            put32(&mut out, o.wrapping_add(0x74), st);
            put(&mut out, o.wrapping_add(0x78), &size.to_le_bytes());
        }
        out
    }
}

impl Default for Compound {
    fn default() -> Self {
        Compound::new()
    }
}

fn set(v: &mut [u32], i: usize, x: u32) {
    if let Some(p) = v.get_mut(i) {
        *p = x;
    }
}

fn put(o: &mut [u8], at: usize, v: &[u8]) {
    if let Some(d) = at.checked_add(v.len()).and_then(|end| o.get_mut(at..end)) {
        for (a, b) in d.iter_mut().zip(v) {
            *a = *b;
        }
    }
}

/// A balanced tree of the sorted `ids` (directory indexes); its root. Nodes on the deepest level
/// of a tree with more than one level are red, the rest black: every path has the same number of
/// black nodes and no red node has a red child ([MS-CFB] 2.6.4).
fn build_tree(ids: &[u32], level: usize, depth: usize, links: &mut [(u32, u32, u32, u8)]) -> u32 {
    if ids.is_empty() {
        return NOSTREAM;
    }
    let (lo, hi) = ids.split_at_checked(ids.len() >> 1).unwrap_or((ids, &[]));
    let Some((&id, hi)) = hi.split_first() else {
        return NOSTREAM;
    };
    let left = build_tree(lo, level.saturating_add(1), depth, links);
    let right = build_tree(hi, level.saturating_add(1), depth, links);
    if let Some(l) = links.get_mut(id as usize) {
        l.0 = left;
        l.1 = right;
        l.3 = if level.saturating_add(1) == depth && level > 0 {
            0
        } else {
            1
        };
    }
    id
}

#[cfg(test)]
#[path = "ole32_cfb_tests.rs"]
mod tests;
