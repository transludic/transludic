use widestring::U16String;

/// Memory represents the inner machine's memory, as a flat byte array (no paging etc.).
///
/// It is unsafely mutably shared across multiple threads.  In principle any mangling
/// that multi-threaded access can do could just as well be done by single-threaded code,
/// since it is fully under the control of the target executable.
///
/// `read`/`write` take any u32 address without a bounds check. Natively the allocation behind
/// `base` covers the whole 4 GiB space (pages are only committed when touched), so no guest
/// address leaves it. On wasm it can't: there an address past the guest size reaches whatever
/// follows in linear memory (or traps), as a stray pointer in the program itself would. A
/// mask would contain it, but costs ~9% of a Deus Ex frame in Chrome (it stops displacements
/// folding into the access and address arithmetic being shared).
pub struct Memory<'a> {
    pub bytes: &'a mut [u8],
    /// When true (and with the null_page_check feature), log accesses to low memory.
    pub null_page: bool,
    base: *mut u8,
}

// Shared across threads like the &mut [u8] it extends (see above).
unsafe impl Send for Memory<'_> {}
unsafe impl Sync for Memory<'_> {}

/// Slack past the end for the widest access (16-byte vectors).
const SLACK: usize = 64;
/// Natively, the bytes reserved on either side of the guest's 4 GiB: before guest address 0 and
/// after 0xffff_ffff. Compiled code may add a small constant to a guest address outside its 32-bit
/// sum (theseus-jit llvm_ranges.rs guest_ptr), only one that leaves the whole access inside these
/// two: the sum that would have wrapped to the other end of the guest lands here instead. Both are
/// zeros nothing else uses. What an access finds here is what it found at the other end: past the
/// top, readable zeros, as in the guest's null page; below 0, the fault crash.rs guard_guest gives
/// the top of the address space (readable zeros without that guard). wasmtime also takes the
/// one behind as its guard, for no bounds checks (pe-interp/jit).
pub const NATIVE_GUARD: usize = 64 << 10;
const _: () = assert!(NATIVE_GUARD >= SLACK);

/// Lowest mapped guest address in the Linux x86-64 zero-base 4 GiB cage (`vm.mmap_min_addr`,
/// matching Windows' `LOWEST_AUTO` 64 KiB null-page guard). `0x0..ZERO_BASE_MIN` stays unmapped
/// so guest null-pointer dereferences fault cleanly.
pub const ZERO_BASE_MIN: usize = 0x1_0000;
const _: () = assert!(ZERO_BASE_MIN == crate::mapping::LOWEST_AUTO as usize);

/// The guest's memory: 1 GB unless the program is built with a `guest-<n>m` feature (build-wasm.sh
/// picks one per program). On wasm it is a static array of this size (below), part of the memory
/// the page must create (web/host.ts); natively the bound of the addresses handed out.
///
/// `guest-2g` and `guest-3g` are native-only: a Rust array can't be larger than isize::MAX
/// (2 GB - 1 on wasm32), and a wasm32 module's whole memory is at most 4 GB, the program's own
/// data included. 1 GB (the default) is the largest guest on the web; `guest-768m` sits between
/// it and 512 MB.
pub const GUEST_SIZE: usize = if cfg!(feature = "guest-3g") {
    3 << 30
} else if cfg!(feature = "guest-2g") {
    2 << 30
} else if cfg!(feature = "guest-1280m") {
    1280 << 20
} else if cfg!(feature = "guest-1g") {
    1 << 30
} else if cfg!(feature = "guest-768m") {
    768 << 20
} else if cfg!(feature = "guest-512m") {
    512 << 20
} else if cfg!(feature = "guest-384m") {
    384 << 20
} else if cfg!(feature = "guest-256m") {
    256 << 20
} else if cfg!(feature = "guest-128m") {
    128 << 20
} else if cfg!(feature = "guest-64m") {
    64 << 20
} else {
    1 << 30
};

/// On wasm the guest memory is a static, at an address known when linking, so each access is
/// one load or store with the base folded into its offset (rather than an add of a base held
/// in a local). Zero-initialized, it takes no space in the module, but the program's memory
/// must start at least this large (web/host.ts).
///
/// With the `guest-dynamic` feature the guest is sized when the program starts instead: it
/// begins GUEST_GAP past the linker's `__heap_end` (the end of the module's own initial memory,
/// also an address known when linking, so accesses fold the same way) and runs to TOP_GAP short
/// of the end of the memory the page created (`init_guest_size`, from web/host.ts's `memory`
/// initial size). Rust's wasm allocator takes `__heap_base..__heap_end` first and then only grows
/// memory, so every host allocation lands below the guest or above the page's initial size.
/// The gap below is for what post-link tools put at the old end of memory: wasm-bindgen's
/// threads transform raises the module's minimum by a page and keeps its thread-id counter and
/// start-up lock there (at `__heap_end`, which would be guest address 0). The gap above keeps a
/// wide access at the guest's last bytes (SLACK) out of the allocator's first grown chunk.
#[cfg(all(target_arch = "wasm32", not(feature = "guest-dynamic")))]
pub const WASM_GUEST_SIZE: usize = if GUEST_SIZE > 1280 << 20 {
    1 << 30 // guest-2g/3g: only the compile_error below, not an oversized array as well
} else {
    GUEST_SIZE
};

#[cfg(all(
    target_arch = "wasm32",
    any(feature = "guest-2g", feature = "guest-3g")
))]
compile_error!(
    "runtime features guest-2g and guest-3g are native-only: a wasm32 guest is at most 1 GB \
     (guest-1g, the default; guest-768m below it)"
);

/// `guest-fold`: the mask that turns a guest address into its offset in the guest memory. Without
/// the feature every address is its own offset (the mask is all ones and compiles away).
pub const FOLD_MASK: u32 = if cfg!(feature = "guest-fold") {
    0x1fff_ffff
} else {
    u32::MAX
};
const _: () = assert!(
    FOLD_MASK == u32::MAX || GUEST_SIZE <= FOLD_MASK as usize + 1,
    "guest-fold folds into 512 MB: the guest can't be larger"
);

/// Where guest address `addr` is in the guest memory (`bytes`): itself, or with `guest-fold`
/// its low 29 bits. Every access goes through here (read, write, the Index impls, the string
/// readers, rep movs/stos); code that indexes `bytes` directly must fold its address too.
#[inline(always)]
pub const fn fold(addr: u32) -> u32 {
    addr & FOLD_MASK
}

/// Whether the `len` bytes at `addr` fold to one contiguous range (they don't cross a fold
/// boundary). Always true without `guest-fold`.
#[inline(always)]
pub const fn folds_contiguous(addr: u32, len: u32) -> bool {
    FOLD_MASK == u32::MAX
        || len == 0
        || (addr & !FOLD_MASK) == (addr.wrapping_add(len - 1) & !FOLD_MASK)
}

/// The end of the highest guest memory the program has been given so far (mappings, and blocks
/// of its heaps), which hosts report (the page's telemetry; a log line natively at every 16 MB):
/// what a program needs of GUEST_SIZE.
pub static GUEST_TOP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Guest memory up to `end` is in use (see GUEST_TOP).
pub fn note_guest_top(end: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    let old = GUEST_TOP.fetch_max(end, Relaxed);
    if end > old && (end >> 24) != (old >> 24) {
        log::info!(
            "guest memory: in use up to {} MB of {} MB",
            end >> 20,
            guest_size() >> 20
        );
    }
}

/// Whether the guest is sized at startup (`guest-dynamic` on wasm), so callers can skip
/// `init_guest_size`'s inputs when it is not (the branch folds away).
pub const GUEST_DYNAMIC: bool = cfg!(all(target_arch = "wasm32", feature = "guest-dynamic"));

#[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
unsafe extern "C" {
    /// wasm-ld: the end of the module's initial memory (page-aligned).
    static __heap_end: u8;
}

/// `guest-dynamic`: room left after `__heap_end` before the guest (16 of the one page
/// wasm-bindgen adds), and after the guest before the page's initial size.
#[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
const GUEST_GAP: usize = 1 << 20;
#[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
const TOP_GAP: usize = 0x1_0000;

/// `guest-dynamic`: the guest's base, `__heap_end + GUEST_GAP` (a link-time constant).
#[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
#[inline(always)]
fn dynamic_base() -> *mut u8 {
    (&raw const __heap_end).wrapping_add(GUEST_GAP).cast_mut()
}

/// The guest's size once `init_guest_size` set it (`guest-dynamic`).
#[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
static DYNAMIC_SIZE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The guest memory's size: GUEST_SIZE, or with `guest-dynamic` on wasm what `init_guest_size`
/// found.
pub fn guest_size() -> usize {
    #[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
    {
        let size = DYNAMIC_SIZE.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            size != 0,
            "guest-dynamic: guest_size before init_guest_size"
        );
        size
    }
    #[cfg(not(all(target_arch = "wasm32", feature = "guest-dynamic")))]
    GUEST_SIZE
}

/// `guest-dynamic`: size the guest from the wasm memory's initial size in bytes (the page's
/// THESEUS_WASM_INITIAL), before any `guest_size` or `Memory::leak_new`. The guest is
/// `__heap_end + GUEST_GAP .. initial - TOP_GAP`, at most 2 GB less 64 KB (a Rust slice's limit
/// on wasm32). Without
/// the feature (GUEST_DYNAMIC false) it does nothing.
pub fn init_guest_size(initial: Option<usize>) {
    #[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
    {
        let base = dynamic_base() as usize;
        let current = core::arch::wasm32::memory_size(0) << 16;
        let Some(initial) = initial else {
            panic!("guest-dynamic: the page didn't pass THESEUS_WASM_INITIAL (web/host.ts)");
        };
        assert!(
            initial <= current && initial >= base + TOP_GAP + (16 << 20),
            "guest-dynamic: initial memory {initial:#x} must cover the module ({base:#x}) and \
             16 MB of guest, within the memory's {current:#x}"
        );
        // With guest-fold, offsets stop at 512 MB: more guest would never be reached. (Without
        // it the mask is u32::MAX, whose + 1 overflows wasm32's usize: no bound then.)
        let size = ((initial - TOP_GAP - base) & !0xffff)
            .min((1 << 31) - 0x1_0000)
            .min((FOLD_MASK as usize).saturating_add(1));
        DYNAMIC_SIZE.store(size, std::sync::atomic::Ordering::Relaxed);
        log::info!(
            "guest memory: {} MB at {base:#x} (guest-dynamic)",
            size >> 20
        );
    }
    #[cfg(not(all(target_arch = "wasm32", feature = "guest-dynamic")))]
    let _ = initial;
}
/// Page-aligned, so guest addresses keep their alignment on the host: a bare byte array has
/// alignment 1, and the linker once put it at an odd address (every aligned guest access
/// misaligned; zerocopy's u16 view of the command line panicked).
#[cfg(all(target_arch = "wasm32", not(feature = "guest-dynamic")))]
#[repr(C, align(4096))]
struct WasmGuest([u8; WASM_GUEST_SIZE + SLACK]);
#[cfg(all(target_arch = "wasm32", not(feature = "guest-dynamic")))]
static mut WASM_GUEST: WasmGuest = WasmGuest([0; WASM_GUEST_SIZE + SLACK]);

impl Memory<'_> {
    /// Guest address 0 (tc IR mode's compiled functions take it as `mem`; not with
    /// `null_page_check`, which raw accesses would bypass). Null in zero-base mode.
    #[cfg(not(feature = "null_page_check"))]
    #[inline(always)]
    pub fn base_ptr(&self) -> *mut u8 {
        self.base()
    }

    /// Always-non-null host pointer to guest address 0: equals `base_ptr()` in base-relative
    /// mode, and the shared physical alias backing `self.bytes` in zero-base mode (for Wasmtime
    /// `LinearMemory::as_ptr` and base-relative IR callers sharing the exact same physical RAM).
    #[inline(always)]
    pub fn alias_ptr(&self) -> *mut u8 {
        self.bytes.as_ptr().cast_mut()
    }

    /// True when guest RAM `0x1_0000..0x1_0001_0000` is mapped 1:1 at host VA 0 (Linux x86-64
    /// zero-base 4 GiB guest cage).
    #[inline(always)]
    pub fn is_zero_base(&self) -> bool {
        self.base().is_null()
    }

    /// Switch a zero-base `Memory` back to its shared non-null alias base (e.g. when a legacy
    /// crate reserves data below `ZERO_BASE_MIN` without zero-base compiled IR). Because the
    /// alias shares the exact same physical pages, existing writes stay intact with zero copying.
    pub fn disable_zero_base(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.base.is_null() {
            self.base = self.bytes.as_mut_ptr();
        }
    }

    #[inline(always)]
    fn base(&self) -> *mut u8 {
        #[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
        return dynamic_base();
        #[cfg(all(target_arch = "wasm32", not(feature = "guest-dynamic")))]
        return (&raw mut WASM_GUEST).cast::<u8>();
        #[cfg(not(target_arch = "wasm32"))]
        return self.base;
    }

    /// Host pointer for guest address `addr` (already folded). On Linux x86-64 the base may be null
    /// (zero-base mode), and `null.add(addr)` is undefined: there the address is an integer sum. Not
    /// a test for null: LLVM keeps it, and every access of every program would pay for it.
    #[inline(always)]
    fn guest_ptr(&self, addr: u32) -> *mut u8 {
        let base = self.base();
        #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
        return (base as usize + addr as usize) as *mut u8;
        // Safety: inside the allocation (`read`).
        #[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
        unsafe {
            base.add(addr as usize)
        }
    }
}

/// A trait for types that can be read from memory with .read().
pub trait MemRead: zerocopy::FromBytes {}
impl<T: zerocopy::FromBytes> MemRead for T {}

/// Null-page accesses seen so far (null_ptr; with the null_page_check feature).
static NULL_PAGE_ACCESSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many null-page accesses null_ptr has reported.
pub fn null_page_accesses() -> u64 {
    NULL_PAGE_ACCESSES.load(std::sync::atomic::Ordering::Relaxed)
}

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
        }
    }

    /// An access to the null page: a crash on Windows. Logged with a backtrace (naming the
    /// translated function) the first few times, then counted.
    #[cold]
    #[inline(never)]
    pub fn null_ptr(&self, addr: u32) {
        let n = NULL_PAGE_ACCESSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 3 {
            let bt = std::backtrace::Backtrace::force_capture().to_string();
            let frames: Vec<&str> = bt
                .lines()
                .filter(|l| l.contains("::f_") || l.contains("winapi::"))
                .take(6)
                .collect();
            log::error!("null page access at {addr:#x}; in {}", frames.join(" <- "));
        } else if n.is_power_of_two() {
            log::error!("null page accesses: {n}");
        }
    }

    #[inline(always)]
    pub(crate) fn check_access(&self, addr: u32) {
        if cfg!(feature = "null_page_check") && addr < 0x1000 && self.null_page {
            self.null_ptr(addr);
        }
    }

    #[inline(always)]
    pub fn read<T: MemRead>(&self, addr: u32) -> T {
        self.check_access(addr);
        // Mode X: the VGA window reads the planes (vga_planar.rs; only with the feature).
        #[cfg(feature = "vga_planar")]
        if crate::vga_planar::hit_range(addr, std::mem::size_of::<T>() as u32) {
            return self.read_planar(addr);
        }
        let addr = fold(addr);
        if std::mem::size_of::<T>() > SLACK {
            let addr = addr as usize;
            let v = T::read_from_bytes(&self.bytes[addr..addr + std::mem::size_of::<T>()]).unwrap();
            if cfg!(feature = "tso-atomic") {
                tso_fence(std::sync::atomic::Ordering::Acquire);
            }
            return v;
        }
        // Safety: natively base..base + 4 GiB + SLACK is allocated (or 0x1_0000..4 GiB + SLACK
        // in zero-base mode, where < 0x1_0000 faults as the null-page guard); on wasm see struct.
        let p = self.guest_ptr(addr);
        if cfg!(feature = "tso-atomic") {
            if let Some(v) = ordered_read::<T>(p) {
                return v;
            }
            let v = unsafe { (p as *const T).read_unaligned() };
            tso_fence(std::sync::atomic::Ordering::Acquire);
            return v;
        }
        unsafe { std::ptr::read_unaligned(p as *const T) }
    }

    #[inline(always)]
    pub fn write<T: MemWrite>(&mut self, addr: u32, val: T) {
        self.check_access(addr);
        // Mode X: the VGA window writes the planes (vga_planar.rs; only with the feature).
        #[cfg(feature = "vga_planar")]
        if crate::vga_planar::hit_range(addr, std::mem::size_of::<T>() as u32) {
            crate::vga_planar::write_bytes(addr, val.as_bytes(), self.bytes);
            return;
        }
        let addr = fold(addr);
        if std::mem::size_of::<T>() > SLACK {
            let addr = addr as usize;
            if cfg!(feature = "tso-atomic") {
                tso_fence(std::sync::atomic::Ordering::Release);
            }
            val.write_to(&mut self.bytes[addr..addr + std::mem::size_of::<T>()])
                .unwrap();
            return;
        }
        // Safety: as in read.
        let p = self.guest_ptr(addr);
        if cfg!(feature = "tso-atomic") {
            if ordered_write(p, &val) {
                return;
            }
            tso_fence(std::sync::atomic::Ordering::Release);
        }
        unsafe { std::ptr::write_unaligned(p as *mut T, val) }
    }

    /// `read` of the VGA window while its planes are on: the bytes the planes give.
    #[cfg(feature = "vga_planar")]
    #[cold]
    #[inline(never)]
    fn read_planar<T: MemRead>(&self, addr: u32) -> T {
        let n = std::mem::size_of::<T>();
        let buf = crate::vga_planar::read_bytes::<16>(addr, n, self.bytes);
        match buf.get(..n) {
            Some(b) => T::read_from_bytes(b).unwrap_or_else(|_| T::new_zeroed()),
            None => T::new_zeroed(),
        }
    }

    /// `read` of an address known to be in the low guest memory, where folding (guest-fold)
    /// changes nothing: the stack (esp-relative accesses, frame-pointer accesses), which the
    /// allocator always places below the guest's size. It skips the fold's AND, so the
    /// address arithmetic folds into the access as without guest-fold. Without guest-fold it
    /// is `read`.
    #[inline(always)]
    pub fn read_low<T: MemRead>(&self, addr: u32) -> T {
        self.check_access(addr);
        if std::mem::size_of::<T>() > SLACK {
            let addr = addr as usize;
            let v = T::read_from_bytes(&self.bytes[addr..addr + std::mem::size_of::<T>()]).unwrap();
            if cfg!(feature = "tso-atomic") {
                tso_fence(std::sync::atomic::Ordering::Acquire);
            }
            return v;
        }
        // Safety: as in read.
        let p = self.guest_ptr(addr);
        if cfg!(feature = "tso-atomic") {
            if let Some(v) = ordered_read::<T>(p) {
                return v;
            }
            let v = unsafe { (p as *const T).read_unaligned() };
            tso_fence(std::sync::atomic::Ordering::Acquire);
            return v;
        }
        unsafe { std::ptr::read_unaligned(p as *const T) }
    }

    /// `write` of an address known to be in the low guest memory (see read_low).
    #[inline(always)]
    pub fn write_low<T: MemWrite>(&mut self, addr: u32, val: T) {
        self.check_access(addr);
        if std::mem::size_of::<T>() > SLACK {
            let addr = addr as usize;
            if cfg!(feature = "tso-atomic") {
                tso_fence(std::sync::atomic::Ordering::Release);
            }
            val.write_to(&mut self.bytes[addr..addr + std::mem::size_of::<T>()])
                .unwrap();
            return;
        }
        // Safety: as in read.
        let p = self.guest_ptr(addr);
        if cfg!(feature = "tso-atomic") {
            if ordered_write(p, &val) {
                return;
            }
            tso_fence(std::sync::atomic::Ordering::Release);
        }
        unsafe { std::ptr::write_unaligned(p as *mut T, val) }
    }

    /// Read the bytes of a NUL-terminated string, without the terminator. A string that runs
    /// to the end of guest memory without one ends there (on Windows the read would fault
    /// past the last page; the host mustn't panic: issue 1130).
    pub fn read_cstr(&self, addr: u32) -> &[u8] {
        self.check_access(addr);
        let buf = self.bytes.get(fold(addr) as usize..).unwrap_or(&[]);
        buf.split(|&c| c == 0).next().unwrap_or(&[])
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
        let buf = self.bytes.get(fold(addr) as usize..).unwrap_or(&[]);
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
        #[cfg(all(target_arch = "wasm32", feature = "guest-dynamic"))]
        let base = {
            static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            assert!(
                size <= guest_size() && !TAKEN.swap(true, std::sync::atomic::Ordering::Relaxed)
            );
            dynamic_base()
        };
        #[cfg(all(target_arch = "wasm32", not(feature = "guest-dynamic")))]
        let base = {
            static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            assert!(
                size <= WASM_GUEST_SIZE && !TAKEN.swap(true, std::sync::atomic::Ordering::Relaxed)
            );
            (&raw mut WASM_GUEST).cast::<u8>()
        };
        #[cfg(not(target_arch = "wasm32"))]
        let base = {
            // Safety: zeroed u8 is initialized. The zeroed allocation is mapped lazily.
            let memory: Box<[u8]> = unsafe {
                Box::<[u8]>::new_zeroed_slice(NATIVE_GUARD + (1usize << 32) + NATIVE_GUARD)
                    .assume_init()
            };
            // Safety: inside the allocation.
            unsafe { Box::leak(memory).as_mut_ptr().add(NATIVE_GUARD) }
        };
        let bytes = unsafe { std::slice::from_raw_parts_mut(base, size) };
        Memory {
            bytes,
            null_page: true,
            base,
        }
    }

    /// Try to allocate guest memory of `size` bytes backed by a Linux x86-64 zero-base 4 GiB
    /// cage: guest addresses `0x1_0000..0x1_0001_0000` (4 GiB + `NATIVE_GUARD` wrap tail) map
    /// 1:1 at host VA `0x1_0000` via `MAP_FIXED_NOREPLACE`, leaving `0x0..0x1_0000` unmapped as a
    /// hardware null-page guard. A second shared mapping (`memfd_create`) at a high non-null VA
    /// backs `self.bytes` and Wasmtime JIT so compiled IR, interpreter, JIT, and Win32 APIs all
    /// operate coherently on the exact same physical RAM.
    ///
    /// Returns `Err(reason)` whenever the zero-base cage cannot be used (non-Linux/non-x86-64,
    /// `guest-fold`, `null_page_check`, `THESEUS_ZERO_BASE=0`, or `MAP_FIXED_NOREPLACE` failure).
    pub fn try_leak_new_zero_base(size: usize) -> Result<Self, String> {
        if FOLD_MASK != u32::MAX {
            return Err("guest-fold is enabled".into());
        }
        if cfg!(feature = "null_page_check") {
            return Err("null_page_check is enabled".into());
        }
        if size as u64 > 1u64 << 32 {
            return Err(format!("guest size {size:#x} exceeds 4 GiB"));
        }
        if envvar::var("THESEUS_ZERO_BASE").as_deref() == Ok("0") {
            return Err("disabled by THESEUS_ZERO_BASE=0".into());
        }
        #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
        {
            linux_zero_base::map(size)
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
        {
            Err(format!(
                "unsupported target {}-{}",
                std::env::consts::ARCH,
                std::env::consts::OS
            ))
        }
    }

    /// Allocate guest memory using the Linux x86-64 zero-base 4 GiB cage when available,
    /// gracefully falling back to the base-relative (`%mem`) layout with a clear diagnostic
    /// message if the low range (`0x1_0000..0x1_0001_0000`) cannot be mapped.
    pub fn leak_new_zero_base(size: usize) -> Self {
        match Self::try_leak_new_zero_base(size) {
            Ok(mem) => {
                log::info!(
                    "guest memory: zero-base 4 GiB cage mapped at {ZERO_BASE_MIN:#x}..{:#x} (alias {:p})",
                    (1u64 << 32) + NATIVE_GUARD as u64,
                    mem.as_ptr(),
                );
                mem
            }
            Err(reason) => {
                let msg = format!(
                    "guest memory: zero-base 4 GiB cage unavailable ({reason}); falling back to base-relative layout"
                );
                log::warn!("{msg}");
                #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
                eprintln!("{msg}");
                Self::leak_new(size)
            }
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod linux_zero_base {
    use super::{Memory, NATIVE_GUARD, ZERO_BASE_MIN};
    use std::ffi::{c_char, c_int, c_void};

    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_SHARED: c_int = 0x01;
    const MAP_FIXED_NOREPLACE: c_int = 0x10_0000;
    const MFD_CLOEXEC: u32 = 0x0001;
    const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;
    const FOUR_GIB: usize = 1usize << 32;
    const TOTAL: usize = NATIVE_GUARD + FOUR_GIB + NATIVE_GUARD;
    const LOW_LEN: usize = FOUR_GIB - ZERO_BASE_MIN + NATIVE_GUARD;

    unsafe extern "C" {
        fn memfd_create(name: *const c_char, flags: u32) -> c_int;
        fn ftruncate(fd: c_int, length: i64) -> c_int;
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            off: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
        fn close(fd: c_int) -> c_int;
    }

    pub(super) fn map(size: usize) -> Result<Memory<'static>, String> {
        // Safety: standard Linux syscalls; `MAP_FIXED_NOREPLACE` fails atomically with EEXIST if
        // anything overlaps `0x1_0000..0x1_0001_0000` and never clobbers an existing mapping.
        let fd = unsafe { memfd_create(c"theseus-guest".as_ptr(), MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!(
                "memfd_create failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        if unsafe { ftruncate(fd, TOTAL as i64) } != 0 {
            let err = std::io::Error::last_os_error();
            unsafe { close(fd) };
            return Err(format!("ftruncate(4 GiB) failed: {err}"));
        }
        let zb = unsafe {
            mmap(
                ZERO_BASE_MIN as *mut c_void,
                LOW_LEN,
                PROT_READ | PROT_WRITE,
                MAP_SHARED | MAP_FIXED_NOREPLACE,
                fd,
                (NATIVE_GUARD + ZERO_BASE_MIN) as i64,
            )
        };
        if zb == MAP_FAILED || zb as usize != ZERO_BASE_MIN {
            let err = std::io::Error::last_os_error();
            if zb != MAP_FAILED {
                unsafe { munmap(zb, LOW_LEN) };
            }
            unsafe { close(fd) };
            return Err(format!(
                "mmap(MAP_FIXED_NOREPLACE) at {ZERO_BASE_MIN:#x}..{:#x} failed: {err}",
                FOUR_GIB + NATIVE_GUARD
            ));
        }
        let raw = unsafe {
            mmap(
                std::ptr::null_mut(),
                TOTAL,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                fd,
                0,
            )
        };
        unsafe { close(fd) };
        if raw == MAP_FAILED {
            let err = std::io::Error::last_os_error();
            unsafe { munmap(zb, LOW_LEN) };
            return Err(format!("mmap(alias) failed: {err}"));
        }
        let alias = unsafe { (raw as *mut u8).add(NATIVE_GUARD) };
        let bytes = unsafe { std::slice::from_raw_parts_mut(alias, size) };
        Ok(Memory {
            bytes,
            null_page: true,
            base: std::ptr::null_mut(),
        })
    }

    /// Release a zero-base mapping created by `try_leak_new_zero_base` (tests only).
    ///
    /// # Safety
    /// No other reference or thread may access `mem` or its zero-base range after this call.
    #[cfg(test)]
    pub(super) unsafe fn unmap_for_test(mem: Memory<'static>) {
        assert!(mem.is_zero_base());
        let raw = unsafe { mem.as_ptr().sub(NATIVE_GUARD) } as *mut c_void;
        unsafe {
            munmap(ZERO_BASE_MIN as *mut c_void, LOW_LEN);
            munmap(raw, TOTAL);
        }
    }
}

impl<'a> std::ops::Index<u32> for Memory<'a> {
    type Output = u8;

    fn index(&self, addr: u32) -> &Self::Output {
        self.check_access(addr);
        &self.bytes[fold(addr) as usize]
    }
}

impl<'a> std::ops::IndexMut<u32> for Memory<'a> {
    fn index_mut(&mut self, addr: u32) -> &mut Self::Output {
        self.check_access(addr);
        &mut self.bytes[fold(addr) as usize]
    }
}

impl<'a> std::ops::Index<std::ops::RangeFrom<u32>> for Memory<'a> {
    type Output = [u8];

    fn index(&self, index: std::ops::RangeFrom<u32>) -> &Self::Output {
        self.check_access(index.start);
        &self.bytes[fold(index.start) as usize..]
    }
}

impl<'a> std::ops::IndexMut<std::ops::RangeFrom<u32>> for Memory<'a> {
    fn index_mut(&mut self, index: std::ops::RangeFrom<u32>) -> &mut Self::Output {
        self.check_access(index.start);
        &mut self.bytes[fold(index.start) as usize..]
    }
}

impl<'a> std::ops::Index<std::ops::Range<u32>> for Memory<'a> {
    type Output = [u8];

    fn index(&self, index: std::ops::Range<u32>) -> &Self::Output {
        self.check_access(index.start);
        let start = fold(index.start) as usize;
        &self.bytes[start..start + index.end.wrapping_sub(index.start) as usize]
    }
}

impl<'a> std::ops::IndexMut<std::ops::Range<u32>> for Memory<'a> {
    fn index_mut(&mut self, index: std::ops::Range<u32>) -> &mut Self::Output {
        self.check_access(index.start);
        let start = fold(index.start) as usize;
        &mut self.bytes[start..start + index.end.wrapping_sub(index.start) as usize]
    }
}

/// Guest words that lock-prefixed instructions (tc --atomics) and the Interlocked builtins
/// update atomically, so guest threads running in parallel (winapi gil.rs, THESEUS_THREADS=
/// parallel) don't lose each other's updates.
pub trait AtomicWord: Copy + Eq + MemRead + MemWrite {
    /// Safety: `p` is valid and aligned to the type's size.
    unsafe fn load(p: *mut u8) -> Self;
    unsafe fn load_relaxed(p: *mut u8) -> Self;
    unsafe fn store_relaxed(p: *mut u8, v: Self);
    unsafe fn cas(p: *mut u8, old: Self, new: Self) -> Result<Self, Self>;
    unsafe fn swap(p: *mut u8, v: Self) -> Self;
    unsafe fn fetch_add(p: *mut u8, v: Self) -> Self;
}

macro_rules! atomic_word {
    ($t:ty, $a:ty) => {
        impl AtomicWord for $t {
            #[inline(always)]
            unsafe fn load(p: *mut u8) -> Self {
                unsafe { (*(p as *const $a)).load(std::sync::atomic::Ordering::SeqCst) }
            }
            #[inline(always)]
            unsafe fn load_relaxed(p: *mut u8) -> Self {
                unsafe { (*(p as *const $a)).load(std::sync::atomic::Ordering::Relaxed) }
            }
            #[inline(always)]
            unsafe fn store_relaxed(p: *mut u8, v: Self) {
                unsafe { (*(p as *const $a)).store(v, std::sync::atomic::Ordering::Relaxed) }
            }
            #[inline(always)]
            unsafe fn cas(p: *mut u8, old: Self, new: Self) -> Result<Self, Self> {
                use std::sync::atomic::Ordering::SeqCst;
                unsafe { (*(p as *const $a)).compare_exchange(old, new, SeqCst, SeqCst) }
            }
            #[inline(always)]
            unsafe fn swap(p: *mut u8, v: Self) -> Self {
                unsafe { (*(p as *const $a)).swap(v, std::sync::atomic::Ordering::SeqCst) }
            }
            #[inline(always)]
            unsafe fn fetch_add(p: *mut u8, v: Self) -> Self {
                unsafe { (*(p as *const $a)).fetch_add(v, std::sync::atomic::Ordering::SeqCst) }
            }
        }
    };
}
atomic_word!(u8, std::sync::atomic::AtomicU8);
atomic_word!(u16, std::sync::atomic::AtomicU16);
atomic_word!(u32, std::sync::atomic::AtomicU32);
atomic_word!(u64, std::sync::atomic::AtomicU64);

/// A misaligned locked access (x86 allows it, a "split lock"; wasm and Rust atomics don't):
/// done under one process-wide lock. Atomic against other split locks, not against an aligned
/// atomic or a plain store to the same bytes: rare enough to accept (counted, logged once).
static SPLIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SPLIT_LOCKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Memory<'_> {
    /// The host pointer to an aligned guest word, or None for a misaligned one.
    #[inline(always)]
    fn atomic_ptr<T: AtomicWord>(&self, addr: u32) -> (u32, Option<*mut u8>) {
        // The null-page check, as Memory::read/write do (the VGA window is the caller's:
        // interp_isa locked_step leaves it to the ordinary path).
        self.check_access(addr);
        let addr = fold(addr);
        let p = self.guest_ptr(addr);
        // The host pointer's alignment: wasm's atomic instructions trap on a misaligned one.
        if p as usize % std::mem::size_of::<T>() == 0 {
            (addr, Some(p))
        } else {
            (addr, None)
        }
    }

    #[cold]
    fn split_lock<T: AtomicWord, R>(&self, addr: u32, f: impl FnOnce(*mut T) -> R) -> R {
        if SPLIT_LOCKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            log::warn!("misaligned locked access at {addr:#x} (a split lock): under a global lock");
        }
        let _g = SPLIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        f(self.guest_ptr(addr) as *mut T)
    }

    /// An atomic (seq_cst) read of a guest word.
    #[inline(always)]
    pub fn atomic_load<T: AtomicWord>(&self, addr: u32) -> T {
        match self.atomic_ptr::<T>(addr) {
            (_, Some(p)) => unsafe { T::load(p) },
            (a, None) => self.split_lock(a, |p: *mut T| unsafe { p.read_unaligned() }),
        }
    }

    /// An atomic (relaxed) read of a guest word: data-race-free against concurrent atomic stores
    /// (such as `TlsFree` zeroing another thread's `TEB.TlsSlots` while `TlsGetValue` reads it)
    /// without paying a full fence on aligned accesses.
    #[inline(always)]
    pub fn atomic_load_relaxed<T: AtomicWord>(&self, addr: u32) -> T {
        match self.atomic_ptr::<T>(addr) {
            (_, Some(p)) => unsafe { T::load_relaxed(p) },
            (a, None) => self.split_lock(a, |p: *mut T| unsafe { p.read_unaligned() }),
        }
    }

    /// An atomic (relaxed) store of a guest word (see `atomic_load_relaxed`).
    #[inline(always)]
    pub fn atomic_store_relaxed<T: AtomicWord>(&self, addr: u32, v: T) {
        match self.atomic_ptr::<T>(addr) {
            (_, Some(p)) => unsafe { T::store_relaxed(p, v) },
            (a, None) => self.split_lock(a, |p: *mut T| unsafe { p.write_unaligned(v) }),
        }
    }

    /// Compare-and-swap: Ok(old) if the word was `old` and is now `new`, else Err(current).
    #[inline(always)]
    pub fn atomic_cas<T: AtomicWord>(&self, addr: u32, old: T, new: T) -> Result<T, T> {
        match self.atomic_ptr::<T>(addr) {
            (_, Some(p)) => unsafe { T::cas(p, old, new) },
            (a, None) => self.split_lock(a, |p: *mut T| unsafe {
                let cur = p.read_unaligned();
                if cur == old {
                    p.write_unaligned(new);
                    Ok(cur)
                } else {
                    Err(cur)
                }
            }),
        }
    }

    /// cmpxchg: the word's old value; it's now `new` if that was `expected`.
    ///
    /// A failed compare still writes the value it read back, as x86's locked cmpxchg does (Intel
    /// SDM vol. 2A CMPXCHG: "the destination operand is written back if the comparison fails"),
    /// so it is a full barrier either way (issue 2460). A failed compare-exchange alone is only
    /// a load: on ARM a failed CASAL has no release, so a plain store before it can pass it,
    /// and Dekker with InterlockedCompareExchange(p, 0, 0) as the fenced read lets both sides
    /// read 0 (runtime/litmus SB+cas_lds-fail, a64-tc). The write-back is a CAS of the value
    /// seen; if the word changed in between, the compare runs again on the new value.
    #[inline(always)]
    pub fn atomic_cmpxchg<T: AtomicWord>(&self, addr: u32, expected: T, new: T) -> T {
        let (mut want, mut put) = (expected, new);
        loop {
            match self.atomic_cas(addr, want, put) {
                Ok(v) => {
                    // A success on a value other than `expected` is the write-back's.
                    #[cfg(test)]
                    if v != expected {
                        test_hooks::count(&test_hooks::WRITE_BACKS);
                    }
                    return v;
                }
                Err(cur) if cur == expected => (want, put) = (expected, new),
                Err(cur) => (want, put) = (cur, cur),
            }
        }
    }

    /// xchg: store `v`, return the old value.
    #[inline(always)]
    pub fn atomic_swap<T: AtomicWord>(&self, addr: u32, v: T) -> T {
        match self.atomic_ptr::<T>(addr) {
            (_, Some(p)) => unsafe { T::swap(p, v) },
            (a, None) => self.split_lock(a, |p: *mut T| unsafe {
                let cur = p.read_unaligned();
                p.write_unaligned(v);
                cur
            }),
        }
    }

    /// xadd: add `v` (wrapping), return the old value.
    #[inline(always)]
    pub fn atomic_fetch_add<T: AtomicWord + num_traits::WrappingAdd>(&self, addr: u32, v: T) -> T {
        match self.atomic_ptr::<T>(addr) {
            (_, Some(p)) => unsafe { T::fetch_add(p, v) },
            (a, None) => {
                let mut cur = self.atomic_load::<T>(a);
                loop {
                    match self.atomic_cas(a, cur, num_traits::WrappingAdd::wrapping_add(&cur, &v)) {
                        Ok(old) => return old,
                        Err(c) => cur = c,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod atomic_tests {
    use super::Memory;

    /// Four threads each add 1 to one word 100,000 times with fetch_add, and as many times with
    /// a compare-and-swap loop, both aligned and misaligned (the split-lock path): no update is
    /// lost. A plain read-modify-write loses most of them on a multi-core host.
    #[test]
    fn atomics_lose_no_updates() {
        let mut mem = Memory::leak_new(0x10000);
        mem.null_page = false;
        const N: u32 = 100_000;
        for addr in [0x1000u32, 0x2001] {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let m = mem.unsafe_clone();
                    std::thread::spawn(move || {
                        for _ in 0..N {
                            m.atomic_fetch_add::<u32>(addr, 1);
                            let mut cur = m.atomic_load::<u32>(addr + 0x100);
                            while let Err(c) = m.atomic_cas::<u32>(addr + 0x100, cur, cur + 1) {
                                cur = c;
                            }
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(mem.read::<u32>(addr), 4 * N, "fetch_add at {addr:#x}");
            assert_eq!(mem.read::<u32>(addr + 0x100), 4 * N, "cas at {addr:#x}");
        }
    }

    /// cmpxchg's failed compare writes back the value it read (issue 2460: a full barrier, as
    /// on x86): four threads increment one word through cmpxchg loops that fail often, aligned
    /// and misaligned. A write-back of a stale value would lose increments; a failure that
    /// returned anything but the word's value would spin forever or skip one.
    #[test]
    fn cmpxchg_write_back_loses_no_updates() {
        let mut mem = Memory::leak_new(0x10000);
        mem.null_page = false;
        const N: u32 = 50_000;
        for addr in [0x1000u32, 0x2001] {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let m = mem.unsafe_clone();
                    std::thread::spawn(move || {
                        let mut cur = m.atomic_load::<u32>(addr);
                        for _ in 0..N {
                            loop {
                                let seen = m.atomic_cmpxchg::<u32>(addr, cur, cur + 1);
                                if seen == cur {
                                    cur += 1;
                                    break;
                                }
                                cur = seen;
                            }
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(mem.read::<u32>(addr), 4 * N, "cmpxchg at {addr:#x}");
        }
    }

    /// cmpxchg's failed compare stores the value it read back, as x86's locked cmpxchg does
    /// (issue 2846). On an x86 host the stress test above passes without it (a failed lock
    /// cmpxchg is a full barrier there), so this counts the write-backs: one per failed compare,
    /// none for a match, aligned and misaligned (the split-lock path), each width.
    #[test]
    fn cmpxchg_failure_writes_back() {
        use super::test_hooks::{WRITE_BACKS, get};
        let mut mem = Memory::leak_new(0x10000);
        mem.null_page = false;
        fn check<T>(mem: &mut Memory, addr: u32, seen: T, other: T, new: T)
        where
            T: super::AtomicWord + std::fmt::Debug,
        {
            mem.write::<T>(addr, seen);
            let n = get(&WRITE_BACKS);
            assert_eq!(mem.atomic_cmpxchg::<T>(addr, other, new), seen);
            assert_eq!(
                mem.read::<T>(addr),
                seen,
                "failed cmpxchg at {addr:#x} changed the word"
            );
            assert_eq!(
                get(&WRITE_BACKS),
                n + 1,
                "failed cmpxchg at {addr:#x}: no write-back"
            );
            assert_eq!(mem.atomic_cmpxchg::<T>(addr, seen, new), seen);
            assert_eq!(
                mem.read::<T>(addr),
                new,
                "cmpxchg at {addr:#x} didn't store"
            );
            assert_eq!(
                get(&WRITE_BACKS),
                n + 1,
                "matching cmpxchg at {addr:#x} wrote back"
            );
        }
        for addr in [0x1000u32, 0x2001] {
            check::<u32>(&mut mem, addr, 9, 1, 5);
            check::<u16>(&mut mem, addr + 0x10, 0x1234, 0, 7);
            check::<u64>(&mut mem, addr + 0x20, 1 << 40, 3, 4);
        }
        check::<u8>(&mut mem, 0x3003, 0xaa, 0x55, 1);
    }

    /// tso-atomic: a guest access that isn't one aligned 1/2/4/8-byte atomic (misaligned, 3 or
    /// 16 bytes, a slice past SLACK) gets an acquire fence after a read and a release fence
    /// before a write; an aligned word gets none (its own acquire/release). Without the feature
    /// nothing is fenced. Through read/write and read_low/write_low; values round-trip.
    #[test]
    fn tso_fences_where_no_ordered_access() {
        use super::test_hooks::{ACQUIRE_FENCES, RELEASE_FENCES, get};
        let mut mem = Memory::leak_new(0x10000);
        mem.null_page = false;
        let on = cfg!(feature = "tso-atomic") as u32;
        fn check<T>(mem: &mut Memory, addr: u32, v: T, fenced: u32)
        where
            T: super::MemRead + super::MemWrite + Copy + PartialEq + std::fmt::Debug,
        {
            for low in [false, true] {
                let (a, r) = (get(&ACQUIRE_FENCES), get(&RELEASE_FENCES));
                if low {
                    mem.write_low::<T>(addr, v);
                } else {
                    mem.write::<T>(addr, v);
                }
                assert_eq!(
                    get(&RELEASE_FENCES),
                    r + fenced,
                    "write at {addr:#x} (low {low})"
                );
                assert_eq!(get(&ACQUIRE_FENCES), a, "write at {addr:#x} (low {low})");
                let got = if low {
                    mem.read_low::<T>(addr)
                } else {
                    mem.read::<T>(addr)
                };
                assert_eq!(got, v, "read at {addr:#x} (low {low})");
                assert_eq!(
                    get(&ACQUIRE_FENCES),
                    a + fenced,
                    "read at {addr:#x} (low {low})"
                );
                assert_eq!(
                    get(&RELEASE_FENCES),
                    r + fenced,
                    "read at {addr:#x} (low {low})"
                );
            }
        }
        // Aligned words: ordered_read/ordered_write, no fence.
        check::<u8>(&mut mem, 0x1001, 0x5a, 0);
        check::<u16>(&mut mem, 0x1002, 0x1234, 0);
        check::<u32>(&mut mem, 0x1004, 0x1234_5678, 0);
        check::<u64>(&mut mem, 0x1008, 0x0102_0304_0506_0708, 0);
        // Misaligned words, odd and wide sizes, a slice past SLACK: fenced.
        check::<u16>(&mut mem, 0x1101, 0x1234, on);
        check::<u32>(&mut mem, 0x1203, 0x1234_5678, on);
        check::<u64>(&mut mem, 0x1305, 0x0102_0304_0506_0708, on);
        check::<[u8; 3]>(&mut mem, 0x1400, [1, 2, 3], on);
        check::<u128>(
            &mut mem,
            0x1500,
            0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10,
            on,
        );
        check::<[u8; 80]>(&mut mem, 0x1600, [0xc3; 80], on);
    }

    /// Bulk guest-memory ops (`rep_movs32`, `rep_stos32`, `fnstenv`/`fldenv`) emit release
    /// fences before bulk writes and acquire fences after bulk reads when `bulk_tso_needed()`.
    /// Uses `FORCE_BULK_TSO` so a missing fence fails even on x86-64 without `tso-atomic` (H76).
    #[test]
    fn bulk_ops_fence_under_tso() {
        use super::test_hooks::{ACQUIRE_FENCES, RELEASE_FENCES, force_bulk_tso, get};
        let mut ctx = crate::test_context();

        for forced in [false, true] {
            let _guard = force_bulk_tso(forced);
            let need = super::bulk_tso_needed() as u32;
            if forced {
                assert_eq!(need, 1, "forced bulk TSO must enable fences even on x86-64");
            }

            // rep movsd (bulk copy_within)
            ctx.cpu.regs.esi = 0x2000;
            ctx.cpu.regs.edi = 0x3000;
            ctx.cpu.regs.ecx = 16;
            let (a, r) = (get(&ACQUIRE_FENCES), get(&RELEASE_FENCES));
            ctx.rep_movs32(4, 0);
            assert_eq!(
                get(&RELEASE_FENCES),
                r + need,
                "rep_movs32 release (forced={forced})"
            );
            assert_eq!(
                get(&ACQUIRE_FENCES),
                a + need,
                "rep_movs32 acquire (forced={forced})"
            );

            // rep stosd (bulk fill)
            ctx.cpu.regs.edi = 0x3000;
            ctx.cpu.regs.eax = 0x1122_3344;
            ctx.cpu.regs.ecx = 16;
            let (a, r) = (get(&ACQUIRE_FENCES), get(&RELEASE_FENCES));
            ctx.rep_stos32(4);
            assert_eq!(
                get(&RELEASE_FENCES),
                r + need,
                "rep_stos32 release (forced={forced})"
            );
            assert_eq!(
                get(&ACQUIRE_FENCES),
                a,
                "rep_stos32 acquire (forced={forced})"
            );

            // FPU bulk image write/read (`fnstenv` / `fldenv`, which use `write_bytes`/`read_bytes`
            // and fence via `tso_bulk_release`/`tso_bulk_acquire` when not `tso-atomic`).
            if !cfg!(feature = "tso-atomic") {
                let (a, r) = (get(&ACQUIRE_FENCES), get(&RELEASE_FENCES));
                ctx.fnstenv(0x3000, true);
                assert_eq!(
                    get(&RELEASE_FENCES),
                    r + need,
                    "fnstenv release (forced={forced})"
                );
                assert_eq!(get(&ACQUIRE_FENCES), a, "fnstenv acquire (forced={forced})");

                let (a, r) = (get(&ACQUIRE_FENCES), get(&RELEASE_FENCES));
                ctx.fldenv(0x3000, true);
                assert_eq!(get(&RELEASE_FENCES), r, "fldenv release (forced={forced})");
                assert_eq!(
                    get(&ACQUIRE_FENCES),
                    a + need,
                    "fldenv acquire (forced={forced})"
                );
            }
        }
    }

    /// swap and cmpxchg return the old value; cmpxchg stores only on a match; the narrow types
    /// touch only their own bytes.
    #[test]
    fn atomic_results() {
        let mut mem = Memory::leak_new(0x10000);
        mem.null_page = false;
        mem.write::<u32>(0x100, 7);
        assert_eq!(mem.atomic_swap::<u32>(0x100, 9), 7);
        assert_eq!(mem.atomic_cmpxchg::<u32>(0x100, 1, 5), 9);
        assert_eq!(mem.read::<u32>(0x100), 9);
        assert_eq!(mem.atomic_cmpxchg::<u32>(0x100, 9, 5), 9);
        assert_eq!(mem.read::<u32>(0x100), 5);
        mem.write::<u32>(0x200, 0x1122_3344);
        assert_eq!(mem.atomic_fetch_add::<u8>(0x201, 0xff), 0x33);
        assert_eq!(mem.read::<u32>(0x200), 0x1122_3244);
        assert_eq!(mem.atomic_swap::<u16>(0x203, 0xabcd), 0x0011); // misaligned
        assert_eq!(mem.read::<u8>(0x204), 0xab);
        mem.atomic_store_relaxed::<u32>(0x300, 0xdead_beef);
        assert_eq!(mem.atomic_load_relaxed::<u32>(0x300), 0xdead_beef);
        mem.atomic_store_relaxed::<u32>(0x301, 0x1234_5678); // misaligned
        assert_eq!(mem.atomic_load_relaxed::<u32>(0x301), 0x1234_5678);
    }
}

/// tso-atomic: the fence for a guest access ordered_read/ordered_write can't make one atomic
/// (misaligned, or not 1, 2, 4 or 8 bytes: SSE's 16, a fetch's 15, a slice past SLACK): an
/// acquire fence after such a read, a release fence before such a write, so it keeps x86's
/// order with the accesses around it (issue 2847). Ordering only, not single-copy atomicity,
/// which x86 doesn't give a split-line or wider-than-8-byte access either.
#[inline(always)]
fn tso_fence(order: std::sync::atomic::Ordering) {
    std::sync::atomic::fence(order);
    #[cfg(test)]
    test_hooks::count(match order {
        std::sync::atomic::Ordering::Acquire => &test_hooks::ACQUIRE_FENCES,
        _ => &test_hooks::RELEASE_FENCES,
    });
}

/// Whether a non-atomic bulk guest memory operation (`rep movs`/`stos`, `fsave`/`fxsave`,
/// WinAPI raw slice transfers) must emit explicit release/acquire fences to maintain x86-TSO
/// ordering. Always false on default x86/x86-64 builds (hardware TSO). Enabled whenever
/// `tso-atomic` is built or when parallel guest threads are active (`atomic_locked()`) on
/// non-TSO hosts (ARM64, Wasm32).
#[inline(always)]
pub fn bulk_tso_needed() -> bool {
    #[cfg(test)]
    if test_hooks::FORCE_BULK_TSO.with(std::cell::Cell::get) {
        return true;
    }
    cfg!(feature = "tso-atomic")
        || (!cfg!(any(target_arch = "x86", target_arch = "x86_64"))
            && crate::interrupt::atomic_locked())
}

/// Emit a `Release` fence before a bulk guest-memory write when `bulk_tso_needed()`.
#[inline(always)]
pub fn tso_bulk_release() {
    if bulk_tso_needed() {
        tso_fence(std::sync::atomic::Ordering::Release);
    }
}

/// Emit an `Acquire` fence after a bulk guest-memory read when `bulk_tso_needed()`.
#[inline(always)]
pub fn tso_bulk_acquire() {
    if bulk_tso_needed() {
        tso_fence(std::sync::atomic::Ordering::Acquire);
    }
}

/// Test-only counts of what an x86 host can't show (issue 2887): a failed cmpxchg's write-back
/// and tso-atomic's fences change no value there (a failed lock cmpxchg is a full barrier, x86
/// loads and stores are ordered anyway), so a test that deletes one still passes a stress run.
/// Per thread, so parallel tests don't see each other's.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::Cell;
    use std::thread::LocalKey;

    thread_local! {
        /// atomic_cmpxchg's write-backs that stored (the CAS of the value seen succeeded).
        pub static WRITE_BACKS: Cell<u32> = const { Cell::new(0) };
        /// tso_fence(Acquire) calls.
        pub static ACQUIRE_FENCES: Cell<u32> = const { Cell::new(0) };
        /// tso_fence(Release) calls.
        pub static RELEASE_FENCES: Cell<u32> = const { Cell::new(0) };
        /// Force `bulk_tso_needed()` on for the current test thread (H76).
        pub static FORCE_BULK_TSO: Cell<bool> = const { Cell::new(false) };
    }

    pub struct ForceBulkTsoGuard(bool);

    impl Drop for ForceBulkTsoGuard {
        fn drop(&mut self) {
            FORCE_BULK_TSO.with(|c| c.set(self.0));
        }
    }

    pub fn force_bulk_tso(on: bool) -> ForceBulkTsoGuard {
        let prev = FORCE_BULK_TSO.with(|c| c.replace(on));
        ForceBulkTsoGuard(prev)
    }

    pub fn count(c: &'static LocalKey<Cell<u32>>) {
        c.with(|c| c.set(c.get() + 1));
    }

    pub fn get(c: &'static LocalKey<Cell<u32>>) -> u32 {
        c.with(|c| c.get())
    }
}

#[cfg(test)]
mod tests {
    use super::Memory;

    #[test]
    fn read_wstr_out_of_bounds_returns_empty() {
        let mut mem = Memory::leak_new(0x10000);
        mem.null_page = false;
        assert!(mem.read_wstr(0xffff_fffe).is_empty());
        assert!(mem.read_wstr(0x10000).is_empty());
        mem.write::<u16>(0x100, b'A' as u16);
        mem.write::<u16>(0x102, 0);
        assert_eq!(mem.read_wstr(0x100).as_slice(), &[b'A' as u16]);
    }
}

#[cfg(all(
    test,
    not(feature = "null_page_check"),
    target_arch = "x86_64",
    target_os = "linux"
))]
mod zero_base_tests {
    use super::{Memory, NATIVE_GUARD, ZERO_BASE_MIN, linux_zero_base};

    const CHILD_VAR: &str = "THESEUS_ZERO_BASE_CHILD";

    fn run_in_child(test_fn: &str, extra_env: &[(&str, &str)]) -> std::process::Output {
        // `module_path!()` starts with the crate name (`runtime::`), which libtest strips.
        let filter = test_fn.split_once("::").map_or(test_fn, |(_, r)| r);
        let exe = std::env::current_exe().expect("current_exe");
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["--exact", filter, "--nocapture"])
            .env(CHILD_VAR, "1")
            .env_remove("THESEUS_ZERO_BASE");
        for &(k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.output().expect("spawn child test")
    }

    /// Zero-base cage maps 0x1_0000..0x1_0001_0000 at host VA 0x1_0000, shares exact physical
    /// pages with `bytes` (`alias_ptr`), handles unaligned cross-page accesses and wrap-tail
    /// zeros, and rejects a second `MAP_FIXED_NOREPLACE` cleanly with fallback.
    #[test]
    fn zero_base_cage_coherence_unaligned_and_collision_fallback() {
        let name = concat!(
            module_path!(),
            "::zero_base_cage_coherence_unaligned_and_collision_fallback"
        );
        if std::env::var_os(CHILD_VAR).is_none() {
            let out = run_in_child(name, &[]);
            assert!(
                out.status.success(),
                "child failed: {}\nstdout: {}\nstderr: {}",
                out.status,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("zero-base 4 GiB cage unavailable")
                    && err.contains("falling back to base-relative layout"),
                "expected clear fallback message on collision, got:\n{err}"
            );
            return;
        }
        let mut mem = Memory::try_leak_new_zero_base(16 << 20).expect("zero-base cage");
        assert!(mem.is_zero_base());
        assert!(mem.base_ptr().is_null());
        assert!(!mem.alias_ptr().is_null());

        // Write via Memory::write (VA 0x40_1000) -> visible via raw VA 0x40_1000 AND alias bytes.
        let addr = 0x40_1000u32;
        mem.write::<u32>(addr, 0xdead_beef);
        assert_eq!(mem.read::<u32>(addr), 0xdead_beef);
        assert_eq!(
            unsafe { (addr as usize as *const u32).read_unaligned() },
            0xdead_beef
        );
        assert_eq!(
            u32::from_le_bytes(
                mem.bytes[addr as usize..addr as usize + 4]
                    .try_into()
                    .unwrap()
            ),
            0xdead_beef
        );

        // Write via alias `bytes` -> immediately visible via Memory::read (VA 0x40_1004).
        mem.bytes[addr as usize + 4..addr as usize + 8]
            .copy_from_slice(&0xcafe_babeu32.to_le_bytes());
        assert_eq!(mem.read::<u32>(addr + 4), 0xcafe_babe);

        // Unaligned reads/writes across 4 KiB page boundaries (0x2_0fff, 0x2_0ffe, 0x2_0ffc, 0x2_0ff8).
        mem.write::<u16>(0x2_0fff, 0x1234);
        assert_eq!(mem.read::<u16>(0x2_0fff), 0x1234);
        assert_eq!(mem.bytes[0x2_0fff], 0x34);
        assert_eq!(mem.bytes[0x2_1000], 0x12);

        mem.write::<u32>(0x3_0ffe, 0x89ab_cdef);
        assert_eq!(mem.read::<u32>(0x3_0ffe), 0x89ab_cdef);

        mem.write::<u64>(0x4_0ffc, 0x0102_0304_0506_0708);
        assert_eq!(mem.read::<u64>(0x4_0ffc), 0x0102_0304_0506_0708);

        mem.write::<u128>(0x5_0ff8, 0x1122_3344_5566_7788_99aa_bbcc_ddee_ff00);
        assert_eq!(
            mem.read::<u128>(0x5_0ff8),
            0x1122_3344_5566_7788_99aa_bbcc_ddee_ff00
        );

        // Wrap-guard tail past 4 GiB is mapped readable zeros on both zero-base and alias views.
        let tail_va = (1usize << 32) + 8;
        assert!(tail_va + 4 <= (1usize << 32) + NATIVE_GUARD);
        assert_eq!(unsafe { (tail_va as *const u32).read_volatile() }, 0);
        assert_eq!(
            unsafe { (mem.alias_ptr().add(tail_va) as *const u32).read_volatile() },
            0
        );

        // Second mapping while first holds 0x1_0000..0x1_0001_0000 must fail MAP_FIXED_NOREPLACE
        // cleanly and `leak_new_zero_base` must fall back to base-relative layout.
        let err = Memory::try_leak_new_zero_base(1 << 20)
            .err()
            .expect("collision");
        assert!(err.contains("MAP_FIXED_NOREPLACE"), "{err}");
        let mut fallback = Memory::leak_new_zero_base(1 << 20);
        assert!(!fallback.is_zero_base());
        assert!(!fallback.base_ptr().is_null());
        fallback.write::<u32>(0x2_0000, 0x55aa_1234);
        assert_eq!(fallback.read::<u32>(0x2_0000), 0x55aa_1234);

        // `disable_zero_base` switches to alias base with zero copy.
        mem.disable_zero_base();
        assert!(!mem.is_zero_base());
        assert_eq!(mem.read::<u32>(addr), 0xdead_beef);
        assert_eq!(mem.read::<u32>(addr + 4), 0xcafe_babe);
    }

    /// `THESEUS_ZERO_BASE=0` forces graceful fallback to the base-relative layout with a clear
    /// diagnostic message.
    #[test]
    fn zero_base_env_disable_falls_back() {
        let name = concat!(module_path!(), "::zero_base_env_disable_falls_back");
        if std::env::var_os(CHILD_VAR).is_none() {
            let out = run_in_child(name, &[("THESEUS_ZERO_BASE", "0")]);
            assert!(
                out.status.success(),
                "child failed: {}\nstderr: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr),
            );
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("THESEUS_ZERO_BASE=0")
                    && err.contains("falling back to base-relative layout"),
                "expected clear fallback message, got:\n{err}"
            );
            return;
        }
        let mut mem = Memory::leak_new_zero_base(1 << 20);
        assert!(!mem.is_zero_base());
        mem.write::<u32>(0x1_0000, 0x1357_2468);
        assert_eq!(mem.read::<u32>(0x1_0000), 0x1357_2468);
    }

    /// Null-page guard: 0x0..ZERO_BASE_MIN stays unmapped, so dereferencing an address inside
    /// it faults with SIGSEGV instead of silently reading or writing zeros.
    #[test]
    fn zero_base_null_page_faults_with_sigsegv() {
        use std::os::unix::process::ExitStatusExt;
        let name = concat!(module_path!(), "::zero_base_null_page_faults_with_sigsegv");
        if std::env::var_os(CHILD_VAR).is_none() {
            let out = run_in_child(name, &[]);
            assert_eq!(
                out.status.signal(),
                Some(11), // SIGSEGV
                "expected SIGSEGV on null-page deref, got {:?}\nstderr: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr),
            );
            return;
        }
        let mem = Memory::try_leak_new_zero_base(1 << 20).expect("zero-base cage");
        assert!(mem.is_zero_base());
        // Read inside unmapped 0x0..0x1_0000 (non-null so Rust debug precondition doesn't panic
        // before the hardware load): must fault with SIGSEGV.
        let v = std::hint::black_box(mem.read::<u32>((ZERO_BASE_MIN - 16) as u32));
        eprintln!("unexpectedly read {v:#x}");
        unsafe { linux_zero_base::unmap_for_test(mem) };
    }
}

/// tso-atomic: an aligned 1/2/4/8-byte guest read as an acquire load (None: misaligned or
/// another size, read plainly).
#[inline(always)]
fn ordered_read<T: MemRead>(p: *mut u8) -> Option<T> {
    use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering::Acquire};
    let n = std::mem::size_of::<T>();
    if n > 8 || p as usize % n != 0 {
        return None;
    }
    // Safety: aligned, in guest memory; T is plain bytes (FromBytes) of the same size.
    unsafe {
        Some(match n {
            1 => std::mem::transmute_copy(&(*(p as *const AtomicU8)).load(Acquire)),
            2 => std::mem::transmute_copy(&(*(p as *const AtomicU16)).load(Acquire)),
            4 => std::mem::transmute_copy(&(*(p as *const AtomicU32)).load(Acquire)),
            8 => std::mem::transmute_copy(&(*(p as *const AtomicU64)).load(Acquire)),
            _ => return None,
        })
    }
}

/// tso-atomic: an aligned 1/2/4/8-byte guest write as a release store; false if not done.
#[inline(always)]
fn ordered_write<T: MemWrite>(p: *mut u8, val: &T) -> bool {
    use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering::Release};
    let n = std::mem::size_of::<T>();
    if n > 8 || p as usize % n != 0 {
        return false;
    }
    // Safety: as in ordered_read.
    unsafe {
        match n {
            1 => (*(p as *const AtomicU8)).store(std::mem::transmute_copy(val), Release),
            2 => (*(p as *const AtomicU16)).store(std::mem::transmute_copy(val), Release),
            4 => (*(p as *const AtomicU32)).store(std::mem::transmute_copy(val), Release),
            8 => (*(p as *const AtomicU64)).store(std::mem::transmute_copy(val), Release),
            _ => return false,
        }
    }
    true
}
