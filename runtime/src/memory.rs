use widestring::U16String;

/// Memory represents the inner machine's memory, as a flat byte array (no paging etc.).
///
/// It is unsafely mutably shared across multiple threads.  In principle any mangling
/// that multi-threaded access can do could just as well be done by single-threaded code,
/// since it is fully under the control of the target executable.
///
/// `read`/`write` take any u32 address without a bounds check: the allocation behind `base`
/// covers every address `& mask` (plus room for the widest access), so they can't leave it.
/// Natively that is the whole 4 GiB space (pages are only committed when touched); on wasm,
/// where it can't be, the guest size is a power of two and addresses wrap within it.
pub struct Memory<'a> {
    pub bytes: &'a mut [u8],
    /// When true (and with the null_page_check feature), log accesses to low memory.
    pub null_page: bool,
    base: *mut u8,
    mask: u32,
}

// Shared across threads like the &mut [u8] it extends (see above).
unsafe impl Send for Memory<'_> {}
unsafe impl Sync for Memory<'_> {}

/// Slack past `mask` for the widest access (16-byte vectors).
const SLACK: usize = 64;

/// A trait for types that can be read from memory with .read().
pub trait MemRead: zerocopy::FromBytes {}
impl<T: zerocopy::FromBytes> MemRead for T {}

/// A trait for types that can be written to memory with .write().
pub trait MemWrite: zerocopy::IntoBytes + zerocopy::Immutable {}
impl<T: zerocopy::IntoBytes + zerocopy::Immutable> MemWrite for T {}

impl<'a> Memory<'a> {
    pub fn unsafe_clone(&mut self) -> Memory<'a> {
        Memory {
            bytes: unsafe {
                std::slice::from_raw_parts_mut(self.bytes.as_mut_ptr(), self.bytes.len())
            },
            null_page: self.null_page,
            base: self.base,
            mask: self.mask,
        }
    }

    /// An access to the null page: a crash on Windows. Logged with a backtrace (naming the
    /// translated function) the first few times, then counted.
    #[cold]
    #[inline(never)]
    pub fn null_ptr(&self, addr: u32) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        if n < 3 {
            let bt = std::backtrace::Backtrace::force_capture().to_string();
            let frames: Vec<&str> = bt.lines().filter(|l| l.contains("::f_") || l.contains("winapi::")).take(6).collect();
            log::error!("null page access at {addr:#x}; in {}", frames.join(" <- "));
        } else if n.is_power_of_two() {
            log::error!("null page accesses: {n}");
        }
    }

    #[inline(always)]
    fn check_access(&self, addr: u32) {
        if cfg!(feature = "null_page_check") && addr < 0x1000 && self.null_page {
            self.null_ptr(addr);
        }
    }

    #[inline(always)]
    pub fn read<T: MemRead>(&self, addr: u32) -> T {
        self.check_access(addr);
        if std::mem::size_of::<T>() > SLACK {
            let addr = addr as usize;
            return T::read_from_bytes(&self.bytes[addr..addr + std::mem::size_of::<T>()]).unwrap();
        }
        // Safety: base..base + mask + 1 + SLACK is allocated (see the struct).
        unsafe { std::ptr::read_unaligned(self.base.add((addr & self.mask) as usize) as *const T) }
    }

    #[inline(always)]
    pub fn write<T: MemWrite>(&mut self, addr: u32, val: T) {
        self.check_access(addr);
        if std::mem::size_of::<T>() > SLACK {
            let addr = addr as usize;
            val.write_to(&mut self.bytes[addr..addr + std::mem::size_of::<T>()]).unwrap();
            return;
        }
        // Safety: as in read.
        unsafe { std::ptr::write_unaligned(self.base.add((addr & self.mask) as usize) as *mut T, val) }
    }

    /// Read the bytes of a NUL-terminated string, without the terminator.
    pub fn read_cstr(&self, addr: u32) -> &[u8] {
        self.check_access(addr);
        let buf = &self.bytes[addr as usize..];
        let nul = buf.iter().position(|&c| c == 0).unwrap();
        &buf[..nul]
    }

    /// Read a NUL-terminated string as text, for paths, names and logging.
    /// Programs of this era use the Windows-1252 code page, so bytes that
    /// aren't valid UTF-8 are decoded as Latin-1 rather than rejected. This is
    /// convenient rather than correct: a caller that cares about the encoding
    /// should take the bytes from read_cstr.
    pub fn read_str(&self, addr: u32) -> String {
        let buf = self.read_cstr(addr);
        match std::str::from_utf8(buf) {
            Ok(s) => s.to_string(),
            Err(_) => buf.iter().map(|&b| b as char).collect(),
        }
    }

    /// This returns an allocated string rather than a reference due to alignment.
    pub fn read_wstr(&self, addr: u32) -> U16String {
        self.check_access(addr);
        let buf = &self.bytes[addr as usize..];
        let mut str: Vec<u16> = vec![];
        for chunk in buf.chunks_exact(2) {
            if chunk == &[0, 0] {
                break;
            }
            str.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        U16String::from_vec(str)
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.bytes.as_ptr()
    }
}

impl Memory<'static> {
    /// Guest memory of `size` bytes (`bytes`), in an allocation covering every address
    /// `read`/`write` can form (see the struct).
    pub fn leak_new(size: usize) -> Self {
        let mask = if cfg!(target_pointer_width = "64") { u32::MAX } else { (size.next_power_of_two() - 1) as u32 };
        let total = mask as usize + 1 + SLACK;
        // Safety: zeroed u8 is initialized. Natively the zeroed allocation is mapped lazily.
        let memory: Box<[u8]> = unsafe { Box::<[u8]>::new_zeroed_slice(total).assume_init() };
        let base = Box::leak(memory).as_mut_ptr();
        let bytes = unsafe { std::slice::from_raw_parts_mut(base, size) };
        Memory { bytes, null_page: true, base, mask }
    }
}

impl<'a> std::ops::Index<u32> for Memory<'a> {
    type Output = u8;

    fn index(&self, addr: u32) -> &Self::Output {
        self.check_access(addr);
        &self.bytes[addr as usize]
    }
}

impl<'a> std::ops::IndexMut<u32> for Memory<'a> {
    fn index_mut(&mut self, addr: u32) -> &mut Self::Output {
        self.check_access(addr);
        &mut self.bytes[addr as usize]
    }
}

impl<'a> std::ops::Index<std::ops::RangeFrom<u32>> for Memory<'a> {
    type Output = [u8];

    fn index(&self, index: std::ops::RangeFrom<u32>) -> &Self::Output {
        self.check_access(index.start);
        &self.bytes[index.start as usize..]
    }
}

impl<'a> std::ops::IndexMut<std::ops::RangeFrom<u32>> for Memory<'a> {
    fn index_mut(&mut self, index: std::ops::RangeFrom<u32>) -> &mut Self::Output {
        self.check_access(index.start);
        &mut self.bytes[index.start as usize..]
    }
}

impl<'a> std::ops::Index<std::ops::Range<u32>> for Memory<'a> {
    type Output = [u8];

    fn index(&self, index: std::ops::Range<u32>) -> &Self::Output {
        self.check_access(index.start);
        &self.bytes[index.start as usize..index.end as usize]
    }
}

impl<'a> std::ops::IndexMut<std::ops::Range<u32>> for Memory<'a> {
    fn index_mut(&mut self, index: std::ops::Range<u32>) -> &mut Self::Output {
        self.check_access(index.start);
        &mut self.bytes[index.start as usize..index.end as usize]
    }
}
