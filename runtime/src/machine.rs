use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

#[cfg(feature = "x64")]
use crate::Regs64;
use crate::codemap::{CodeMap, EnterFn, FuncEntry};
use crate::{Cont, ContFn, Flags, FuncFn, Memory, Regs, SegOfs, fpu::FPU, mmx::MMX, segofs};

/// Read the current native host stack pointer without forcing a frame pointer (H387).
#[cfg(not(target_family = "wasm"))]
#[inline(always)]
pub fn host_sp() -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        let sp: usize;
        unsafe {
            core::arch::asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags));
        }
        sp
    }
    #[cfg(target_arch = "aarch64")]
    {
        let sp: usize;
        unsafe {
            core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags));
        }
        sp
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let local = 0usize;
        (&raw const local) as usize
    }
}

/// Lowest and highest usable addresses `[lo, hi)` of the current OS thread's stack, cached once
/// per thread (`(0, 0)` if unavailable on this platform).
#[cfg(not(target_family = "wasm"))]
fn host_stack_os_bounds() -> (usize, usize) {
    thread_local! {
        static OS_BOUNDS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }
    OS_BOUNDS.with(|cell| {
        let cached = cell.get();
        if cached.0 != 0 {
            return cached;
        }
        let b = query_host_stack_bounds();
        if b.0 != 0 && b.0 < b.1 {
            cell.set(b);
            return b;
        }
        (0, 0)
    })
}

#[cfg(not(target_family = "wasm"))]
thread_local! {
    /// Custom host stack `[lo, hi)` bounds registered while running on a switched stack (e.g.
    /// `host::stack::run_on_protected_stack` on Linux, H446).
    static REGISTERED_STACK_BOUNDS: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((0, 0)) };
}

/// RAII guard restoring the previous registered host stack bounds on drop or unwind (H446).
pub struct HostStackBoundsGuard {
    #[cfg(not(target_family = "wasm"))]
    prev: (usize, usize),
}

impl Drop for HostStackBoundsGuard {
    fn drop(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        REGISTERED_STACK_BOUNDS.with(|c| c.set(self.prev));
    }
}

/// Register a switched host stack's usable `[lo, hi)` bounds for `compute_host_stack_floor`
/// (H446). The returned guard restores the previous bounds on drop or unwind.
pub fn push_host_stack_bounds(lo: usize, hi: usize) -> HostStackBoundsGuard {
    #[cfg(not(target_family = "wasm"))]
    {
        let next = if lo != 0 && lo < hi { (lo, hi) } else { (0, 0) };
        let prev = REGISTERED_STACK_BOUNDS.with(|c| c.replace(next));
        HostStackBoundsGuard { prev }
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (lo, hi);
        HostStackBoundsGuard {}
    }
}

/// Usable `[lo, hi)` bounds of the host stack containing `sp`, or `None` if `sp` does not lie
/// within either the registered switched stack or the OS thread's own stack (H446: never span
/// foreign memory when running on an unregistered switched stack).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn host_stack_bounds_for(sp: usize) -> Option<(usize, usize)> {
    let reg = REGISTERED_STACK_BOUNDS.with(|c| c.get());
    if reg.0 != 0 && reg.0 <= sp && sp < reg.1 {
        return Some(reg);
    }
    let os = host_stack_os_bounds();
    if os.0 != 0 && os.0 <= sp && sp < os.1 {
        return Some(os);
    }
    None
}

#[cfg(target_os = "linux")]
fn query_host_stack_bounds() -> (usize, usize) {
    #[repr(C, align(8))]
    struct PthreadAttr([u8; 128]);
    unsafe extern "C" {
        fn pthread_self() -> usize;
        fn pthread_getattr_np(thread: usize, attr: *mut PthreadAttr) -> i32;
        fn pthread_attr_getstack(
            attr: *const PthreadAttr,
            stackaddr: *mut *mut core::ffi::c_void,
            stacksize: *mut usize,
        ) -> i32;
        fn pthread_attr_destroy(attr: *mut PthreadAttr) -> i32;
    }
    let mut attr = PthreadAttr([0u8; 128]);
    let mut addr: *mut core::ffi::c_void = core::ptr::null_mut();
    let mut size: usize = 0;
    unsafe {
        if pthread_getattr_np(pthread_self(), &mut attr) != 0 {
            return (0, 0);
        }
        let ok = pthread_attr_getstack(&attr, &mut addr, &mut size) == 0;
        let _ = pthread_attr_destroy(&mut attr);
        if ok && size != 0 {
            let lo = addr as usize;
            (lo, lo.saturating_add(size))
        } else {
            (0, 0)
        }
    }
}

#[cfg(target_os = "macos")]
fn query_host_stack_bounds() -> (usize, usize) {
    unsafe extern "C" {
        fn pthread_self() -> *mut core::ffi::c_void;
        fn pthread_get_stackaddr_np(thread: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        fn pthread_get_stacksize_np(thread: *mut core::ffi::c_void) -> usize;
    }
    unsafe {
        let t = pthread_self();
        let top = pthread_get_stackaddr_np(t) as usize;
        let size = pthread_get_stacksize_np(t);
        (top.saturating_sub(size), top)
    }
}

#[cfg(windows)]
fn query_host_stack_bounds() -> (usize, usize) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
    }
    let mut low = 0usize;
    let mut high = 0usize;
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    (low, high)
}

#[cfg(not(any(
    target_family = "wasm",
    target_os = "linux",
    target_os = "macos",
    windows
)))]
fn query_host_stack_bounds() -> (usize, usize) {
    (0, 0)
}

/// Compute the host stack floor for `sp` given optional `[lo, hi)` usable stack bounds (H447):
/// - On large stacks (`>= 64 MiB`, e.g. the 256 MiB protected stack), budget all but an 8 MiB
///   reserve (and at least half of remaining stack so nested trampolines near the reserve still
///   make progress).
/// - On smaller stacks, budget half of the remaining stack (`(sp - lo) / 2`).
/// - Without bounds containing `sp`, use a conservative 512 KiB fallback.
#[cfg(not(target_family = "wasm"))]
#[inline]
pub(crate) fn compute_floor_for(sp: usize, bounds: Option<(usize, usize)>) -> u64 {
    const LARGE_STACK_MIN: usize = 64 << 20;
    const LARGE_STACK_RESERVE: usize = 8 << 20;
    const FALLBACK_HOST_STACK_BUDGET: usize = 512 << 10;
    let budget = match bounds {
        Some((lo, hi)) if lo <= sp && sp < hi => {
            let total = hi - lo;
            let rem = sp - lo;
            if total >= LARGE_STACK_MIN {
                rem.saturating_sub(LARGE_STACK_RESERVE).max(rem / 2)
            } else {
                rem / 2
            }
        }
        _ => FALLBACK_HOST_STACK_BUDGET.min(sp / 2),
    };
    sp.saturating_sub(budget) as u64
}

/// Compute a safe native host stack floor below the current host stack pointer (H387, H446, H447).
#[cfg(not(target_family = "wasm"))]
#[inline]
pub(crate) fn compute_host_stack_floor() -> u64 {
    let sp = host_sp();
    compute_floor_for(sp, host_stack_bounds_for(sp))
}

/// Total number of times a native dispatch or interpreter step refused to nest because the host
/// stack pointer dropped below `Context::host_stack_floor` (H447).
static HOST_STACK_FLOOR_REFUSALS: AtomicU64 = AtomicU64::new(0);

pub fn host_stack_floor_refusals() -> u64 {
    HOST_STACK_FLOOR_REFUSALS.load(Ordering::Relaxed)
}

#[cfg(not(target_family = "wasm"))]
#[cold]
#[inline(never)]
fn note_host_stack_floor_refusal(sp: usize, floor: u64) {
    if HOST_STACK_FLOOR_REFUSALS.fetch_add(1, Ordering::Relaxed) == 0 {
        log::warn!(
            "host stack floor reached (sp={sp:#x} < floor={floor:#x}); unwinding to trampoline"
        );
    }
}

/// Arms `Context::host_stack_floor` for a trampoline invocation (`cpu_loop_inner`,
/// `call_seh_handler`, `call_x64`, `enter_func`) and restores the enclosing floor on exit or
/// unwind (H387).
pub(crate) struct HostStackFloorGuard {
    floor_ptr: *mut u64,
    saved_floor: u64,
}

impl HostStackFloorGuard {
    #[inline(always)]
    pub(crate) fn arm(ctx: &mut Context) -> Self {
        let saved_floor = ctx.host_stack_floor;
        #[cfg(not(target_family = "wasm"))]
        {
            ctx.host_stack_floor = compute_host_stack_floor();
        }
        Self {
            floor_ptr: &raw mut ctx.host_stack_floor,
            saved_floor,
        }
    }
}

impl Drop for HostStackFloorGuard {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe {
            *self.floor_ptr = self.saved_floor;
        }
    }
}

/// `repr(C)`: tc IR mode's compiled functions take it as their state struct (tcir.rs), the GPRs
/// first and the flags word at 52.
#[repr(C)]
#[derive(Clone)]
pub struct CPU {
    pub regs: Regs,
    pub flags: Flags,
    pub fpu: FPU,
    pub mmx: MMX,
    /// SSE control/status register (Intel SDM vol. 1 10.2.3), initialized to `0x1f80` (round to
    /// nearest-even, all exceptions masked, FTZ/DAZ clear). Kept after `fpu` and `mmx` so all
    /// `tcir.rs` struct offsets remain unchanged.
    pub mxcsr: u32,
    pub real_mode: bool,
    /// Running 64-bit (x86-64) code (its registers are in `Context::cpu64`): stack slots 8
    /// bytes, builtins take the Win64 convention.
    #[cfg(feature = "x64")]
    pub long_mode: bool,
}

impl Default for CPU {
    #[inline]
    fn default() -> Self {
        Self {
            regs: Regs::default(),
            flags: Flags::default(),
            fpu: FPU::default(),
            mmx: MMX::default(),
            mxcsr: Self::MXCSR_DEFAULT,
            real_mode: false,
            #[cfg(feature = "x64")]
            long_mode: false,
        }
    }
}

impl CPU {
    /// Reset/default MXCSR value: round to nearest-even (RC = 00), all exceptions masked.
    pub const MXCSR_DEFAULT: u32 = 0x1f80;

    /// Running 64-bit code: `long_mode`, or false in a build without the x64 feature, so that
    /// 32-bit-only builds compile the 64-bit paths out.
    #[inline(always)]
    pub fn long_mode(&self) -> bool {
        #[cfg(feature = "x64")]
        return self.long_mode;
        #[cfg(not(feature = "x64"))]
        false
    }
}

/// 64-bit (x86-64) code's own state: rax..r15 and gs_base, and xmm0-15 (see sse.rs). Kept out
/// of `CPU`, at the end of `Context`, so that 32-bit code's state keeps main's layout.
#[cfg(feature = "x64")]
#[derive(Clone)]
pub struct Cpu64 {
    pub regs: Regs64,
    pub xmm: [u128; 16],
}

#[cfg(feature = "x64")]
impl Default for Cpu64 {
    fn default() -> Self {
        Cpu64 {
            regs: Regs64::default(),
            xmm: [0; 16],
        }
    }
}

impl CPU {
    pub fn dump(&self) {
        self.regs.dump();
        if self.real_mode {
            self.regs.dump_segments();
        }
        // self.flags.dump();
        // self.fpu.dump();
        // self.mmx.dump();
    }
}

/// Cache of recently taken indirect jumps.
/// Often when these are hot it's because they're in some sort of loop, so
/// even a simple cache is effective.  One program I tested in retrowin32
/// had cache hits on 99.7% of lookups.
pub struct BlockCache {
    /// Simple hash table based on low bits of address.
    slots: [Option<(u32, Cont)>; BlockCache::SIZE],
}

impl BlockCache {
    const SIZE: usize = 64;

    fn slot(addr: u32) -> usize {
        addr as usize & (Self::SIZE - 1)
    }

    fn get(&self, addr: u32) -> Option<Cont> {
        match self.slots[Self::slot(addr)] {
            Some((cached, cont)) if cached == addr => Some(cont),
            _ => None,
        }
    }

    fn insert(&mut self, addr: u32, cont: Cont) {
        self.slots[Self::slot(addr)] = Some((addr, cont));
    }
}

impl Default for BlockCache {
    fn default() -> Self {
        BlockCache {
            slots: std::array::from_fn(|_| Default::default()),
        }
    }
}

#[test]
fn dispatch_cache_key_and_target() {
    const PC: u32 = 0x1110;
    let mut ctx = crate::test_context();
    ctx.funcs = CodeMap::made(&[(PC, |_, pc| pc + 1)]);
    let slot = func_slot(PC);
    // A matching key is insufficient when the slot has no entry yet.
    ctx.func_cache[slot] = FuncCacheSlot::from_pair(PC, None);
    assert_eq!(ctx.dispatch(PC), PC + 1);
    // A stale target in a colliding slot must miss before dispatch.
    ctx.func_cache[slot] = FuncCacheSlot::from_pair(PC + 1, Some(Target::Func(|_, _| 0, PC + 1)));
    assert_eq!(ctx.dispatch(PC), PC + 1);
    // A cached jump thunk enters the resolved PC.
    ctx.func_cache[slot] =
        FuncCacheSlot::from_pair(PC, Some(Target::Func(|_, entry| entry, PC + 0x20)));
    assert_eq!(ctx.dispatch(PC), PC + 0x20);
    fn builtin(ctx: &mut Context) -> Cont {
        ctx.pop32();
        ctx.cpu.regs.eax = 42;
        Cont(Context::return_from_x86, 0)
    }
    ctx.func_cache[slot] = FuncCacheSlot::from_pair(PC, Some(Target::Builtin(builtin)));
    ctx.cpu.regs.esp = 0x8000;
    ctx.push32(PC + 0x40);
    assert_eq!(ctx.dispatch(PC), PC + 0x40);
    assert_eq!(ctx.cpu.regs.eax, 42);
    assert_eq!(ctx.cpu.regs.esp, 0x8000);
}

#[test]
fn indirect_cache_keeps_block_and_function_continuations_distinct() {
    const FUNC: u32 = 0x1110;
    const BLOCK: u32 = 0x1210;
    assert_eq!(BlockCache::slot(FUNC), BlockCache::slot(BLOCK));
    let mut ctx = crate::test_context();
    ctx.funcs = CodeMap::made(&[(FUNC, |_, _| BLOCK)]);
    ctx.blocks = CodeMap::made(&[(BLOCK, Context::return_from_x86)]);
    for _ in 0..2 {
        let entry = ctx.indirect32(FUNC);
        assert!(std::ptr::fn_addr_eq(entry.0, Context::enter_func as ContFn));
        assert_eq!(entry.1, FUNC);
        assert!(ctx.cache.borrow_mut().get(FUNC).is_some());
        assert!(ctx.cache.borrow_mut().get(BLOCK).is_none());
        assert_eq!(ctx.try_indirect32(FUNC).unwrap().1, FUNC);

        // A segmented jump to the block evicts the function. A flat
        // jump to the same address must hit that block continuation.
        let segmented = ctx.indirect16(SegOfs::new(0x120, 0x10));
        assert!(ctx.cache.borrow_mut().get(BLOCK).is_some());
        assert!(ctx.cache.borrow_mut().get(FUNC).is_none());
        for block in [segmented, ctx.indirect32(BLOCK)] {
            assert!(std::ptr::fn_addr_eq(
                block.0,
                Context::return_from_x86 as ContFn
            ));
            assert_eq!(block.1, 0);
        }
        assert!(ctx.try_indirect32(0).is_none());
    }
}

/// `repr(C)`, in the order rustc chose for main's (32-bit only) Context in wasm, with the
/// 64-bit state last: what 32-bit code touches on every call (`cpu`, `depth`, the dispatch
/// cache) is at the same offsets with and without the x64 feature. Rustc's own order put
/// `cpu64` among the 16-byte-aligned fields and moved everything after it.
///
/// `host_stack_floor` is twenty-four bytes below `cpu` (`exit_kind::HOST_STACK_FLOOR_OFF`,
/// 8-byte aligned), `ret_flags_esp` is twelve bytes below `cpu` (`exit_kind::RET_FLAGS_ESP_OFF`),
/// `attention` is eight bytes below `cpu` (`exit_kind::ATTN_OFF`), and `depth` is the four bytes
/// just below `cpu` (`exit_kind::DEPTH_OFF`): tc IR mode's compiled code is given `cpu`'s address
/// and checks these words at constant negative offsets.
/// The two private fields before them put them there whatever `CPU`'s alignment is on the target.
#[repr(C)]
pub struct Context {
    /// Small direct-mapped cache for `dispatch` and x86-64 register-form `@tr_via`.
    pub func_cache: [FuncCacheSlot; FUNC_CACHE],
    // TODO: we currently use a single leaked static memory to allow it to be shared between threads.
    pub memory: Memory<'static>,
    /// Nothing: the fields after it start at `CPU`'s alignment.
    _cpu_align: [CPU; 0],
    /// Padding so `host_stack_floor`, `_floor_pad`, `ret_flags_esp`, `attention` and `depth` end
    /// right at `cpu` (with `host_stack_floor` 8-byte aligned at -24 from `cpu`).
    _attn_pad: [u8; ATTN_PAD],
    /// Native host stack pointer floor (`exit_kind::HOST_STACK_FLOOR_OFF` = -24 from `cpu`, H387).
    /// Armed at trampoline / callback entry; native compiled and runtime nesting checks compare
    /// the current host SP against this floor and unwind cleanly when below.
    pub host_stack_floor: u64,
    /// Padding between `host_stack_floor` (-24..-16) and `ret_flags_esp` (-12..-8).
    _floor_pad: u32,
    /// Post-`ret` ESP written by a callee marked to return flags through a pointer/table call
    /// (at `exit_kind::RET_FLAGS_ESP_OFF` = -12 from `cpu`). Zeroed by a flag-reading pointer
    /// caller before the call and verified equal to the caller's post-call ESP on return.
    pub ret_flags_esp: u32,
    /// Per-thread pending attention bitmask (`interrupt::ATTN_*`): TIMER, PREEMPT, SUSPEND,
    /// TERMINATE, APC. Polled at native compiled loop headers and call-graph cycle cuts at
    /// `exit_kind::ATTN_OFF` (-8) from `cpu`.
    pub attention: AtomicU32,
    /// Translated calls currently nested as host calls. A translated function (or a builtin
    /// reached by dispatch) entered at `interrupt::max_depth()` returns its own address to the
    /// trampoline instead (see tc's gen_wrapper), unwinding the host stack: every frame's state
    /// is in ctx and guest memory, and the trampoline resumes callers at their return
    /// addresses. This bounds host stack use in deep guest recursion (a browser worker has
    /// about half a megabyte of stack), and serves interrupts (see interrupt.rs).
    pub depth: u32,
    pub cpu: CPU,
    pub recent: [ContFn; 4],
    pub blocks: CodeMap<ContFn>,
    /// Function mode: block address -> containing translated function (see EXEData::funcs).
    pub funcs: CodeMap<FuncFn>,
    pub thread_handle: u32,
    pub thread_id: u32,
    pub cache: RefCell<BlockCache>,
    /// The pc of the Cont the trampoline is about to run (see `Cont`).
    pub cont_pc: u32,
    /// Set by a builtin that transfers control somewhere other than its return address
    /// (exception dispatch, longjmp); translated code checks it after every builtin call.
    pub redirect: u32,
    /// Set while a non-local transfer (a return to an unexpected address, or a builtin
    /// redirect) propagates up through translated frames, so that only the innermost frame
    /// writes its registers back (see tc --abi-trust). Cleared by the trampoline.
    pub unwinding: bool,
    /// Shared LLVM entry adapter for `Target::Ir` cache hits (`IrBodies::enter`).
    pub ir_enter: Option<EnterFn>,
    /// Set while a thread termination (`EXIT_TERMINATE`) unwinds all compiled frames to the
    /// trampoline.
    pub terminating: bool,
    /// True while `interrupt::serve_attention` is running an interrupt handler or timer callback
    /// in place, so `cpu_loop` propagates a `longjmp` out of the callback back to the caller.
    pub in_attention: bool,
    /// Nesting count of compiled-code -> Rust calls (`tcir_call`, `tcir_builtin`, `tcir_jump`,
    /// `tcir_leave`, `tcir_divide_error`, `tcir_attention`) that catch `CallbackJump` unwinds.
    pub callback_unwind_depth: u32,
    /// Outermost guest stack pointer (`esp`) of the current guest execution, used to distinguish
    /// a `longjmp`/exception targeting a live outer frame (`target_esp <= esp <= stack_top`) from
    /// a coroutine/fiber stack switch to another stack area.
    pub stack_top: u32,
    /// Set alongside `unwinding` when a non-local transfer came from a redirect (`longjmp`, SEH,
    /// C++ EH) rather than a depth-bound call refusal.
    pub jumped: bool,
    /// Target stack frame (`ebp` for `__except`, `save_esp` for C++ catch) of an in-flight
    /// exception transfer whose temporary `esp` is still on the handler stack below `target_esp`.
    pub jump_frame: u32,
    /// `(target_esp, stack_hi)` of the active attention callback's trampoline (`cpu_loop`),
    /// where `stack_hi` is the upper bound (`StackBase` / `stack_top`) of the stack the callback
    /// started on. Used to detect non-local jumps (`longjmp`) out of compiled code inside the
    /// callback back to a frame at or above the interrupted code without misclassifying switches
    /// to another stack or missing jumps across stacks larger than 4 MB.
    pub attention_esp: Option<(u32, u32)>,
    /// Outermost guest stack pointer (`rsp`) of the current 64-bit guest execution.
    #[cfg(feature = "x64")]
    pub stack_top64: u64,
    /// `(target_rsp, stack_hi)` of the innermost 64-bit callback (`call_x64`): where its `ret`
    /// leaves rsp, and the upper end of the stack it was called on.
    #[cfg(feature = "x64")]
    pub callback_rsp: Option<(u64, u64)>,
    /// `(target_rsp, stack_hi)` of the active 64-bit attention callback's trampoline (`call_x64`).
    #[cfg(feature = "x64")]
    pub attention_rsp: Option<(u64, u64)>,
    /// 64-bit code's registers (unused by 32-bit code).
    #[cfg(feature = "x64")]
    pub cpu64: Cpu64,
}

const HEADER_BYTES: usize = std::mem::size_of::<u64>() + 4 * std::mem::size_of::<u32>();
const ATTN_PAD: usize = HEADER_BYTES.next_multiple_of(std::mem::align_of::<CPU>()) - HEADER_BYTES;

const _: () = {
    assert!(
        std::mem::offset_of!(Context, host_stack_floor) as i64
            - std::mem::offset_of!(Context, cpu) as i64
            == crate::exit_kind::HOST_STACK_FLOOR_OFF
    );
    assert!(std::mem::offset_of!(Context, host_stack_floor) % std::mem::align_of::<u64>() == 0);
    assert!(
        std::mem::offset_of!(Context, ret_flags_esp) as i64
            - std::mem::offset_of!(Context, cpu) as i64
            == crate::exit_kind::RET_FLAGS_ESP_OFF
    );
    assert!(
        std::mem::offset_of!(Context, attention) as i64 - std::mem::offset_of!(Context, cpu) as i64
            == crate::exit_kind::ATTN_OFF
    );
    assert!(
        std::mem::offset_of!(Context, depth) as i64 - std::mem::offset_of!(Context, cpu) as i64
            == crate::exit_kind::DEPTH_OFF
    );
    assert!(std::mem::offset_of!(Context, attention) % std::mem::align_of::<AtomicU32>() == 0);
};

/// Entries in the direct-mapped cache of function entry points (Context::dispatch). A miss
/// looks the address up in the program's code index (codemap.rs).
pub const FUNC_CACHE: usize = 4096;

/// One direct-mapped slot of `Context::func_cache`: `#[repr(C)]` so compiled x86-64
/// register-form indirect dispatch (`@tr_via`) can probe primary IR entries directly in
/// register ABI without spilling guest registers or crossing into Rust.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FuncCacheSlot {
    /// Cached guest PC key.
    pub pc: u32,
    /// `1` iff `ptr` is a direct-callable non-split primary `tr_X` IR body (`IR_FLAGS_CLEAR`,
    /// returning word 0 on normal return); `2` iff `ptr` is a `ContFn` builtin callable via
    /// `@tcir_builtin`; `0` otherwise. Combined with `pc` in one 64-bit load.
    pub fast_ir: u32,
    /// Raw target pointer (`*const u8` body / `FuncFn` / `ContFn` / null).
    pub ptr: *const u8,
    /// Resolved entry PC (for `Func` / `Ir`).
    pub entry: u32,
    /// 0 = Empty, 1 = Func, 2 = Ir, 3 = Builtin.
    pub kind: u8,
    /// `IR_FLAGS_*` when `kind == 2`.
    pub flags: u8,
    pub _pad: [u8; 2],
}

// SAFETY: `ptr` refers only to immutable static compiled functions or IR bodies (or null).
unsafe impl Send for FuncCacheSlot {}
unsafe impl Sync for FuncCacheSlot {}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<FuncCacheSlot>() == 24);
    assert!(std::mem::offset_of!(FuncCacheSlot, pc) == 0);
    assert!(std::mem::offset_of!(FuncCacheSlot, fast_ir) == 4);
    assert!(std::mem::offset_of!(FuncCacheSlot, ptr) == 8);
};

impl FuncCacheSlot {
    pub const EMPTY: Self = Self {
        pc: 0,
        fast_ir: 0,
        ptr: std::ptr::null(),
        entry: 0,
        kind: 0,
        flags: 0,
        _pad: [0; 2],
    };

    #[inline(always)]
    pub fn ir(pc: u32, body: *const u8, entry: u32, flags: u8) -> Self {
        Self::from_pair(pc, Some(Target::Ir(body, entry, flags)))
    }

    #[inline(always)]
    pub fn builtin(pc: u32, func: ContFn) -> Self {
        Self::from_pair(pc, Some(Target::Builtin(func)))
    }

    #[inline(always)]
    pub fn from_pair(pc: u32, target: Option<Target>) -> Self {
        match target {
            None => Self { pc, ..Self::EMPTY },
            Some(Target::Func(f, entry)) => Self {
                pc,
                fast_ir: 0,
                ptr: f as *const u8,
                entry,
                kind: 1,
                flags: 0,
                _pad: [0; 2],
            },
            Some(Target::Ir(body, entry, flags)) => Self {
                pc,
                // Non-split primary bodies (`tr_X`) with `IR_FLAGS_CLEAR` ignore `%pc_in`, read no
                // caller flags, and return word 0 on normal return.
                fast_ir: u32::from(!body.is_null() && flags == crate::codemap::IR_FLAGS_CLEAR),
                ptr: body,
                entry,
                kind: 2,
                flags,
                _pad: [0; 2],
            },
            Some(Target::Builtin(b)) => Self {
                pc,
                fast_ir: 2,
                ptr: b as *const u8,
                entry: 0,
                kind: 3,
                flags: 0,
                _pad: [0; 2],
            },
        }
    }

    #[inline(always)]
    pub fn target(&self) -> Option<Target> {
        match self.kind {
            1 => Some(Target::Func(
                // SAFETY: only `FuncCacheSlot::from_pair(Target::Func)` writes `kind == 1`.
                unsafe { std::mem::transmute::<*const u8, FuncFn>(self.ptr) },
                self.entry,
            )),
            2 => Some(Target::Ir(self.ptr, self.entry, self.flags)),
            3 => Some(Target::Builtin(
                // SAFETY: only `FuncCacheSlot::from_pair(Target::Builtin)` writes `kind == 3`.
                unsafe { std::mem::transmute::<*const u8, ContFn>(self.ptr) },
            )),
            _ => None,
        }
    }
}

/// A cached dispatch target: a translated function and the address to enter it at (see
/// `follow_thunks`), or a builtin reached through a pointer (e.g. GL entry points a driver got
/// from GetProcAddress, called for every vertex).
#[derive(Clone, Copy)]
pub enum Target {
    Func(FuncFn, u32),
    Ir(*const u8, u32, u8),
    Builtin(ContFn),
}

// SAFETY: `Target::Ir`'s pointer refers to immutable static compiled code.
unsafe impl Send for Target {}
unsafe impl Sync for Target {}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Target>() == 16);

/// Whether dispatch enters code past `jmp rel32` thunks (`follow_thunks`); THESEUS_THUNKS=0
/// turns it off (winapi), to compare with one binary.
static FOLLOW_THUNKS: AtomicBool = AtomicBool::new(true);

pub fn set_follow_thunks(on: bool) {
    FOLLOW_THUNKS.store(on, Ordering::Relaxed);
}

/// Translated code a thread must get ready before it first enters it: `hook(addr)` runs before
/// a thread's first call into [lo, hi) through each of its function-cache slots (set_code_hook).
static CODE_HOOK: OnceLock<(u32, u32, fn(u32))> = OnceLock::new();

/// Code in [lo, hi) may not be callable yet in a thread (on the web, a DLL's translated code
/// in a wasm module of its own, which each worker instantiates: winapi program.rs): `hook(addr)`
/// makes it so before a thread enters code there. Set once, before the program runs; on a
/// function-cache miss, so it costs a range check there and nothing on the cached path.
pub fn set_code_hook(lo: u32, hi: u32, hook: fn(u32)) {
    let _ = CODE_HOOK.set((lo, hi, hook));
}

/// Cache slot of an address. Function entries are mostly 16-byte aligned, but builtins are
/// numbered consecutively and return addresses fall anywhere: mix all the bits (Fibonacci
/// hashing), or neighbours share a slot and evict each other on every call.
#[inline(always)]
pub(crate) fn func_slot(addr: u32) -> usize {
    (addr.wrapping_mul(0x9E37_79B1) >> (32 - FUNC_CACHE.trailing_zeros())) as usize
}

impl Context {
    /// Given an address (jump target), look up the Cont registered for it.
    pub fn indirect16(&self, addr: SegOfs) -> Cont {
        self.indirect(addr.abs(), move || format!("{addr}"))
    }

    /// Given an address (jump target), look up the Cont registered for it.
    pub fn indirect32(&self, addr: u32) -> Cont {
        self.indirect(addr, move || format!("{addr:x}"))
    }

    /// `indirect32` for an address that may not be code: None instead of the panic (a callback
    /// address the program passed as data, which Windows would call inside an exception
    /// handler).
    pub fn try_indirect32(&self, addr: u32) -> Option<Cont> {
        if addr == 0 {
            return None;
        }
        if let Some(cont) = self.cache.borrow_mut().get(addr) {
            return Some(cont);
        }
        let known = self.find_block(addr).is_some()
            || self.find_func(addr).is_some()
            || self.copied_code(addr).is_some()
            || crate::interp::accepts(self, addr);
        if !known {
            // (Still recorded for tc's --entry-points-file: it may be code tc didn't find.)
            crate::log_missing_addr(addr);
        }
        known.then(|| self.indirect32(addr))
    }

    /// Given an address (jump target), look up the Cont registered for it.
    fn indirect(&self, addr: u32, addr_str: impl FnOnce() -> String) -> Cont {
        if addr != 0
            && let Some(cont) = self.cache.borrow_mut().get(addr)
        {
            return cont;
        }
        self.indirect_miss(addr, addr_str)
    }

    /// Keep lookup, code validation and diagnostics off cached jumps.
    #[cold]
    #[inline(never)]
    fn indirect_miss(&self, addr: u32, addr_str: impl FnOnce() -> String) -> Cont {
        if addr == 0 {
            self.dump();
            crate::note_failure("unknown-addr", 0);
            panic!("jmp to null ptr");
        }
        let mut cache = self.cache.borrow_mut();
        let cont = if let Some(b) = self.find_block(addr) {
            Cont(b, 0)
        } else if self.cpu.real_mode && self.find_func(addr).is_some() {
            Cont(Context::enter_real, addr)
        } else if self.find_func(addr).is_some() || self.copied_code(addr).is_some() {
            Cont(Context::enter_func, addr)
        } else if crate::interp::accepts(self, addr)
            || crate::interp::try_accept_unregistered(self, addr).is_some()
        {
            // Not translated: enter_func dispatches it, and dispatch interprets it. Callbacks
            // into untranslated code, and returns into interpreted code resumed by the
            // trampoline (after a call refused at the depth bound, an unwind), come this way.
            Cont(Context::enter_func, addr)
        } else {
            self.dump();
            crate::log_missing_addr(addr);
            crate::note_failure("unknown-addr", addr);
            panic!(
                "jmp to unknown addr {}; \
                re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)",
                addr_str()
            );
        };
        cache.insert(addr, cont);
        cont
    }

    /// The block-mode block or builtin at `addr` (codemap.rs).
    pub fn find_block(&self, addr: u32) -> Option<ContFn> {
        self.blocks.find(addr)
    }

    /// Function mode: the translated function containing block `addr` (codemap.rs), unless it
    /// is dropped from the code map for the interpreter (THESEUS_INTERP_FORCE) or is cold code
    /// not callable in this thread yet (cold.rs).
    pub fn find_func(&self, addr: u32) -> Option<FuncEntry> {
        let f = self.find_func_raw(addr)?;
        if crate::interp::force_active() && crate::interp::forced(self.funcs, addr, f) {
            return None;
        }
        // A cold function not callable in this thread yet (cold.rs): the interpreter runs it.
        if crate::cold::active() && crate::cold::unready(self.funcs, f) {
            return None;
        }
        Some(f)
    }

    /// `find_func`, dropped functions included.
    pub fn find_func_raw(&self, addr: u32) -> Option<FuncEntry> {
        self.funcs.find_entry(addr)
    }

    /// Where control really goes from `pc`, function `f`: past `jmp rel32` instructions into
    /// other translated code. MSVC's incremental linking routes calls, vtable entries and
    /// exports through such thunks, so nearly every indirect call in Deus Ex lands on one;
    /// entering the code it leads to directly saves a translated function call per call. The
    /// jump changes nothing else (registers, flags, stack), so this is exact.
    fn follow_thunks(&self, mut pc: u32, mut f: FuncEntry) -> (FuncEntry, u32) {
        if !FOLLOW_THUNKS.load(Ordering::Relaxed) {
            return (f, pc);
        }
        for _ in 0..4 {
            if self.memory.read::<u8>(pc) != 0xe9 {
                break;
            }
            let to = pc
                .wrapping_add(5)
                .wrapping_add(self.memory.read::<u32>(pc.wrapping_add(1)));
            match self.find_func(to) {
                // A jump to a block without an entry stays in its function's translation.
                Some(g) if !crate::interp::is_dropped_row(g) => (f, pc) = (g, to),
                _ => break,
            }
        }
        (f, pc)
    }

    /// Function mode: the translated function to run for block `addr`, and the block to enter
    /// it at (see `follow_thunks`).
    #[inline]
    pub fn lookup_func(&mut self, addr: u32) -> Option<(FuncEntry, u32)> {
        let slot = func_slot(addr);
        let s = self.func_cache[slot];
        if s.pc == addr {
            match s.target() {
                Some(Target::Func(f, entry)) => {
                    return Some((FuncEntry::Rust(f), entry));
                }
                Some(Target::Ir(body, entry, flags)) => {
                    let enter = self.ir_enter?;
                    return Some((FuncEntry::Ir { enter, body, flags }, entry));
                }
                _ => {}
            }
        }
        let (f, entry) = self.follow_thunks(addr, self.find_func(addr)?);
        if let Some(&(lo, hi, hook)) = CODE_HOOK.get() {
            if (lo..hi).contains(&entry) {
                hook(entry);
            }
        }
        let target = match f {
            FuncEntry::Rust(g) => Target::Func(g, entry),
            FuncEntry::Ir { enter, body, flags } => {
                self.ir_enter = Some(enter);
                Target::Ir(body, entry, flags)
            }
        };
        self.func_cache[slot] = FuncCacheSlot::from_pair(addr, Some(target));
        Some((f, entry))
    }

    #[inline(never)]
    fn call_ir(&mut self, body: *const u8, entry: u32, flags: u8) -> u32 {
        #[cfg(not(feature = "null_page_check"))]
        {
            let enter = self.ir_enter.expect("Target::Ir without ir_enter");
            // SAFETY: every `tc`-emitted `CodeMap` names the single `tcir_enter`
            // (`tc/src/tables.rs`), so `self.ir_enter` always matches any cached `Target::Ir` body.
            unsafe { crate::tcir::enter_body(self, entry, body, flags, enter) }
        }
        #[cfg(feature = "null_page_check")]
        {
            let _ = (body, entry, flags);
            unreachable!("tcir disabled with null_page_check")
        }
    }

    #[inline(always)]
    fn call_entry(&mut self, f: FuncEntry, entry: u32) -> u32 {
        match f {
            FuncEntry::Rust(g) => g(self, entry),
            FuncEntry::Ir { enter, body, flags } => {
                self.ir_enter = Some(enter);
                self.call_ir(body, entry, flags)
            }
        }
    }

    /// Function mode: transfer control to `pc` as `jmp` would, with the return address the
    /// guest expects already on the stack. Returns where execution continues once that code
    /// returns. Also used for indirect calls, after pushing the return address.
    #[inline(always)]
    pub fn dispatch(&mut self, pc: u32) -> u32 {
        // Fast path, inlined at every call site: a hit in the direct-mapped cache.
        let slot = self.func_cache[func_slot(pc)];
        if slot.pc != pc {
            return self.dispatch_slow(pc);
        }
        match slot.target() {
            Some(Target::Func(f, entry)) => f(self, entry),
            Some(Target::Ir(body, entry, flags)) => self.call_ir(body, entry, flags),
            Some(Target::Builtin(b)) => self.run_builtin(b, pc),
            None => self.dispatch_slow(pc),
        }
    }

    /// Real-mode IR dispatch: enter the translated real-mode function containing `pc`, without
    /// 32-bit thunk following or stdcall builtin calling. If `pc` is not a compiled head (e.g.
    /// jumped into dynamically written/modified 16-bit code), step in the real-mode interpreter
    /// until a compiled head or BIOS block is reached.
    #[inline(always)]
    pub fn dispatch_real(&mut self, pc: u32) -> u32 {
        let slot = self.func_cache[func_slot(pc)];
        if slot.pc == pc
            && let Some(Target::Func(f, entry)) = slot.target()
        {
            return f(self, entry);
        }
        self.dispatch_real_slow(pc)
    }

    #[cold]
    #[inline(never)]
    fn dispatch_real_slow(&mut self, pc: u32) -> u32 {
        if let Some(FuncEntry::Rust(f)) = self.find_func(pc) {
            self.func_cache[func_slot(pc)] =
                FuncCacheSlot::from_pair(pc, Some(Target::Func(f, pc)));
            return f(self, pc);
        }
        if self.find_block(pc).is_some() {
            return pc;
        }
        if pc != 0 {
            return crate::tcir_real::miss_linear(self, pc);
        }
        self.dump();
        crate::log_missing_addr(pc);
        crate::note_failure("unknown-addr", pc);
        panic!(
            "real-mode jmp to unknown addr {pc:#x}; \
            re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)"
        );
    }

    /// Resolve a linear real-mode target address to its next continuation (BIOS/return block,
    /// real-mode IR function, or SMC/interpreter miss handback).
    #[inline(always)]
    pub fn indirect_real(&mut self, mut addr: u32) -> Cont {
        if addr != 0
            && let Some(cont) = self.cache.borrow_mut().get(addr)
        {
            return cont;
        }
        if addr != 0 && self.find_block(addr).is_none() && self.find_func(addr).is_none() {
            addr = crate::tcir_real::miss_linear(self, addr);
        }
        self.indirect_miss(addr, move || format!("{addr:#x}"))
    }

    /// `dispatch` for exits translated code rarely takes (an entry point or jump target it
    /// doesn't know): out of line, so the 26k such sites in Deus Ex don't each carry the
    /// inlined fast path.
    #[cold]
    #[inline(never)]
    pub fn dispatch_cold(&mut self, pc: u32) -> u32 {
        self.dispatch(pc)
    }

    /// Whether `pc` is the host-callback stop marker (`RETURN_FROM_X86_ADDR32` or a block slot
    /// bound to `Context::return_from_x86`). Dispatching into it would hit `return_from_x86`'s
    /// bare `panic!()` instead of returning cleanly to the host callback caller (H269, H294).
    /// Answers directly from `func_cache` on any hit to avoid `find_block` on hot indirect jumps
    /// (H302).
    pub(crate) fn is_return_from_x86(&self, pc: u32) -> bool {
        if pc == crate::RETURN_FROM_X86_ADDR32 {
            return true;
        }
        let slot = func_slot(pc);
        let s = self.func_cache[slot];
        if s.pc == pc
            && let Some(t) = s.target()
        {
            return matches!(
                t,
                Target::Builtin(b) if std::ptr::fn_addr_eq(b, Context::return_from_x86 as ContFn)
            );
        }
        self.find_block(pc)
            .is_some_and(|b| std::ptr::fn_addr_eq(b, Context::return_from_x86 as ContFn))
    }

    /// Look up `pc` as a stdcall builtin (`blocks` / `Target::Builtin`) without dispatching a
    /// translated function or interpreter entry. Used when a nested indirect jump or intra-frame
    /// `ret` hits the nesting cap so builtins still run in place via `run_builtin` instead of
    /// being handed to the trampoline (H297, H300, `machine.rs:795`).
    pub(crate) fn lookup_builtin(&mut self, pc: u32) -> Option<ContFn> {
        let slot = func_slot(pc);
        let s = self.func_cache[slot];
        if s.pc == pc
            && let Some(t) = s.target()
        {
            return match t {
                Target::Builtin(b) => Some(b),
                _ => None,
            };
        }
        if self.find_func(pc).is_some() {
            return None;
        }
        let b = self.find_block(pc)?;
        self.func_cache[slot] = FuncCacheSlot::from_pair(pc, Some(Target::Builtin(b)));
        Some(b)
    }

    /// Whether `dispatch(pc)` can handle `pc` (a translated entry, builtin, copied code, or an
    /// executable interpreter address) without panicking on an unknown address or entering the
    /// host-callback stop marker (`RETURN_FROM_X86_ADDR32` / `Context::return_from_x86`).
    pub(crate) fn can_dispatch(&self, pc: u32) -> bool {
        if self.is_return_from_x86(pc) {
            return false;
        }
        let slot = func_slot(pc);
        let s = self.func_cache[slot];
        if s.pc == pc && s.target().is_some() {
            return true;
        }
        if self.find_func(pc).is_some() || self.find_block(pc).is_some() {
            return true;
        }
        if let Some(src) = self.copied_code(pc)
            && self.find_func(src).is_some()
        {
            return true;
        }
        crate::interp::entry(self, pc).is_some()
    }

    #[cold]
    #[inline(never)]
    fn dispatch_slow(&mut self, pc: u32) -> u32 {
        if let Some((f, entry)) = self.lookup_func(pc) {
            return self.call_entry(f, entry);
        }
        if let Some(b) = self.find_block(pc) {
            self.func_cache[func_slot(pc)] = FuncCacheSlot::from_pair(pc, Some(Target::Builtin(b)));
            return self.run_builtin(b, pc);
        }
        // Code the program copied from a translated function (code_copy.rs). Not cached under
        // the copy's address: the copy is compared with the original at every dispatch.
        if let Some(src) = self.copied_code(pc) {
            if let Some((f, entry)) = self.lookup_func(src) {
                return self.call_entry(f, entry);
            }
        }
        // Code the translation doesn't have: the interpreter, cached like a translated
        // function (it revalidates the guest bytes it decoded as it goes).
        if let Some(f) = crate::interp::entry(self, pc)
            .or_else(|| crate::interp::try_accept_unregistered(self, pc))
        {
            self.func_cache[func_slot(pc)] =
                FuncCacheSlot::from_pair(pc, Some(Target::Func(f, pc)));
            return f(self, pc);
        }
        self.dump();
        crate::log_missing_addr(pc);
        crate::note_failure("unknown-addr", pc);
        panic!(
            "jmp to unknown addr {pc:x}; \
            re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)"
        );
    }

    /// Whether the current native host stack pointer has dropped below `host_stack_floor` (H387).
    /// On `wasm32` (which cannot read its host stack), checks `depth >= interrupt::max_depth()`.
    /// When called standalone outside a trampoline (`host_stack_floor == 0`), arms the floor once
    /// so nested calls share the same budget.
    #[inline(always)]
    pub fn host_stack_low(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let floor = self.host_stack_floor;
            if floor == 0 {
                self.host_stack_floor = compute_host_stack_floor();
                return false;
            }
            let sp = host_sp();
            if (sp as u64) < floor {
                note_host_stack_floor_refusal(sp, floor);
                true
            } else {
                false
            }
        }
        #[cfg(target_family = "wasm")]
        {
            self.depth >= crate::interrupt::max_depth()
        }
    }

    /// A builtin (stdcall ContFn) reached by dispatch. It pops a return address and its
    /// arguments; run it against a marker return address and hand back the real one.
    /// At the depth bound it runs, unlike a translated function: it is a leaf of the guest's
    /// calls (a callback inside it has a trampoline of its own, below the bound), and going
    /// back to the trampoline would unwind the caller's compiled frames for it. A pending
    /// interrupt is served right here, so a program polling through a function pointer, e.g. a
    /// COM method, is still interrupted: this is a guest call, its state is in the Context.
    /// So the trampoline never gets a builtin's address to call, only continuation builtins
    /// that guest code returns to (which pop nothing): `indirect32` (tests_refused.rs).
    #[inline(never)]
    pub(crate) fn run_builtin(&mut self, b: ContFn, pc: u32) -> u32 {
        if self.depth >= crate::interrupt::max_depth()
            || self.attention.load(Ordering::Relaxed) != 0
        {
            return self.run_builtin_at_bound(b, pc);
        }
        self.run_builtin_now(b)
    }

    /// `run_builtin` where a translated function would go back to the trampoline, or when
    /// thread attention bits are pending.
    #[cold]
    #[inline(never)]
    fn run_builtin_at_bound(&mut self, b: ContFn, pc: u32) -> u32 {
        if self.attention.load(Ordering::Relaxed) != 0 {
            let target_pc = if pc != 0 {
                pc
            } else {
                self.try_proc_addr(b).unwrap_or(self.cont_pc)
            };
            let w = crate::interrupt::serve_attention(self, target_pc);
            if w != 0 {
                let (kind, target) = crate::exit_kind::unpack(w);
                self.unwinding = true;
                if kind == crate::exit_kind::EXIT_JUMP {
                    self.jumped = true;
                }
                if kind == crate::exit_kind::EXIT_TERMINATE {
                    self.terminating = true;
                }
                return target;
            }
        }
        crate::interrupt::serve(self);
        let ret = self.run_builtin_now(b);
        // The handler may want the next one when the call it came before is over
        // (interrupt::request_after_return), as Context::enter_func does it.
        if crate::interrupt::take_after_return() {
            crate::interrupt::request();
        }
        ret
    }

    #[inline(always)]
    fn run_builtin_now(&mut self, b: ContFn) -> u32 {
        #[cfg(feature = "x64")]
        if self.cpu.long_mode {
            let ret = self.pop64() as u32;
            self.call_builtin64(ret, b);
            if self.redirect != 0 {
                self.unwinding = true;
                self.jumped = true;
                return std::mem::take(&mut self.redirect);
            }
            return ret;
        }
        let ret = self.pop32();
        self.call_builtin(ret, b);
        if self.redirect != 0 {
            self.unwinding = true;
            self.jumped = true;
            return std::mem::take(&mut self.redirect);
        }
        ret
    }

    /// Fresh per-thread state for the function-mode fields.
    pub fn new_func_cache() -> [FuncCacheSlot; FUNC_CACHE] {
        [FuncCacheSlot::EMPTY; FUNC_CACHE]
    }

    /// Invalidate all direct-mapped function/IR dispatch cache slots for this thread.
    pub fn clear_func_cache(&mut self) {
        self.func_cache.fill(FuncCacheSlot::EMPTY);
    }

    /// A thread's context: its CPU state and the program's code tables, the rest as at the
    /// thread's start.
    pub fn new(
        cpu: CPU,
        thread_handle: u32,
        thread_id: u32,
        memory: Memory<'static>,
        blocks: CodeMap<ContFn>,
        funcs: CodeMap<FuncFn>,
    ) -> Context {
        Context {
            cpu,
            thread_handle,
            thread_id,
            memory,
            blocks,
            funcs,
            cache: Default::default(),
            func_cache: Context::new_func_cache(),
            recent: [Context::return_from_x86; 4],
            cont_pc: 0,
            redirect: 0,
            unwinding: false,
            ir_enter: funcs.ir_enter(),
            terminating: false,
            in_attention: false,
            callback_unwind_depth: 0,
            stack_top: 0,
            jumped: false,
            jump_frame: 0,
            attention_esp: None,
            #[cfg(feature = "x64")]
            stack_top64: 0,
            #[cfg(feature = "x64")]
            callback_rsp: None,
            #[cfg(feature = "x64")]
            attention_rsp: None,
            _cpu_align: [],
            _attn_pad: [0; ATTN_PAD],
            host_stack_floor: 0,
            _floor_pad: 0,
            ret_flags_esp: 0,
            attention: AtomicU32::new(0),
            depth: 0,
            #[cfg(feature = "x64")]
            cpu64: Default::default(),
        }
    }

    pub fn proc_addr(&mut self, func: ContFn) -> u32 {
        self.try_proc_addr(func).unwrap()
    }

    /// The guest address of a builtin, if the program has it (imports it, or it's dynamic).
    pub fn try_proc_addr(&self, func: ContFn) -> Option<u32> {
        self.blocks
            .iter()
            .find(|&(_, f)| std::ptr::fn_addr_eq(f, func))
            .map(|e| e.0)
    }
}

impl Context {
    pub fn dump_stack32(&self) {
        let esp = self.cpu.regs.esp;
        println!("stack:");
        for i in 0..8 {
            let addr = esp + i * 4;
            if addr + 4 > self.memory.bytes.len() as u32 {
                break;
            }
            println!("{addr:08x} {:08x}", self.memory.read::<u32>(addr));
        }
    }

    pub fn dump_memory16(&self, seg: u16, ofs: u16, count: u16) {
        for i in 0..count {
            let Some(ofs) = ofs.checked_add(i * 2) else {
                break;
            };
            let addr = segofs(seg, ofs);
            if addr + 2 > self.memory.bytes.len() as u32 {
                break;
            }
            println!("{seg:04x}:{ofs:04x} {:04x}", self.memory.read::<u16>(addr));
        }
    }

    pub fn dump_stack16(&self) {
        let seg = self.cpu.regs.get_ss();
        let sp = self.cpu.regs.get_sp();
        println!("stack:");
        self.dump_memory16(seg, sp, 8);
    }

    pub fn dump(&self) {
        #[cfg(feature = "x64")]
        if self.cpu.long_mode {
            self.cpu64.regs.dump64();
        } else {
            self.cpu.dump();
        }
        #[cfg(not(feature = "x64"))]
        self.cpu.dump();
        if self.cpu.real_mode {
            self.dump_stack16();
        } else {
            self.dump_stack32();
        }
    }

    pub fn dump_dosbox(&self, ip: u16) {
        // 0813:0000FF30  xchg si,ax
        // EAX:0000000C EBX:00000001 ECX:00000005 EDX:00000D0B
        // ESI:0000F060 EDI:0000011F EBP:00000100 ESP:0000FFF4
        // DS:0813 ES:0813 FS:0000 GS:0000 SS:0813 CF:1 ZF:0 SF:0 OF:0 IF:1
        println!("{cs:04X}:{ip:08X}", cs = self.cpu.regs.cs);
        println!(
            "EAX:{:08X} EBX:{:08X} ECX:{:08X} EDX:{:08X}",
            self.cpu.regs.eax, self.cpu.regs.ebx, self.cpu.regs.ecx, self.cpu.regs.edx
        );
        println!(
            "ESI:{:08X} EDI:{:08X} EBP:{:08X} ESP:{:08X}",
            self.cpu.regs.esi, self.cpu.regs.edi, self.cpu.regs.ebp, self.cpu.regs.esp
        );
        println!(
            "DS:{:04X} ES:{:04X} FS:{:04X} GS:{:04X} SS:{:04X}",
            self.cpu.regs.ds,
            self.cpu.regs.es,
            self.cpu.regs.fs,
            self.cpu.regs.gs,
            self.cpu.regs.ss
        );
    }

    pub fn dump_memory(&self, addr: u32) {
        let len = 256;
        let stride = 16u32;
        let mut addr = addr;
        for _ in 0..(len / stride) {
            let mem = &self.memory[addr..];
            let mem = &mem[..(stride as usize).min(mem.len())];
            print!("{addr:x}");
            for (i, b) in mem.iter().enumerate() {
                print!(" {b:02x}");
                if i == 8 {
                    print!(" ");
                }
            }
            println!();
            addr += stride;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_ctx(ctx: &Context) {
    ctx.dump();
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_mem32(ctx: &Context, ofs: u32) {
    ctx.dump_memory(ofs);
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_mem16(ctx: &Context, seg: u16, ofs: u16) {
    ctx.dump_memory(SegOfs::new(seg, ofs).abs());
}
