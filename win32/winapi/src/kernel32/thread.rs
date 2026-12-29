// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{
    HANDLE, Ptr, Uptr,
    kernel32::{self, Object, SuspendCount},
};

/// Call the program's `f` with pointer-sized arguments: 64-bit code gets all 8 bytes of each,
/// 32-bit code the low 4. The result is eax (rax's low half).
pub fn call_with_values(ctx: &mut Context, f: runtime::Cont, args: &[u64]) -> u32 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        ctx.call_x64(f, args);
        return ctx.cpu64.regs.rax as u32;
    }
    // The calls the program makes often have few arguments: no allocation for them.
    let mut few = [0u32; 8];
    if let Some(low) = few.get_mut(..args.len()) {
        low.iter_mut().zip(args).for_each(|(d, &a)| *d = a as u32);
        return ctx.call_guest(f, low);
    }
    let all: Vec<u32> = args.iter().map(|&a| a as u32).collect();
    ctx.call_guest(f, &all)
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct NT_TIB {
    ExceptionList: u32,
    pub StackBase: u32,
    pub StackLimit: u32,
    SubSystemTib: u32,
    FiberData: u32,
    ArbitraryUserPointer: u32,
    _Self: u32,
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::Immutable, zerocopy::IntoBytes, zerocopy::KnownLayout)]
pub struct TEB {
    pub Tib: NT_TIB,
    pub EnvironmentPointer: u32,
    pub ClientId_UniqueProcess: u32,
    pub ClientId_UniqueThread: u32,
    pub ActiveRpcHandle: u32,
    pub ThreadLocalStoragePointer: u32,
    pub Peb: u32,
    pub LastErrorValue: u32,
    pub CountOfOwnedCriticalSections: u32,
    pub CsrClientThread: u32,
    pub Win32ThreadInfo: u32,
    pub User32Reserved: [u32; 26],
    pub UserReserved: [u32; 5],
    pub WOW32Reserved: u32,
    pub CurrentLocale: u32,
    // TODO: ... there are many more fields here
    pub padding: [u32; 20],

    // This is at the wrong offset, but it shouldn't matter.
    pub TlsSlots: [u32; 64],
}

thread_local! {
    /// The thread locale of a context without a TEB (unit tests; 0 = not set yet).
    static NO_TEB_LOCALE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The address of the running thread's TEB CurrentLocale (Windows: TEB 0xc4, TEB64 0x108), None
/// without a TEB.
fn current_locale_at(ctx: &Context) -> Option<u32> {
    // 64-bit code's TEB64 is gs's (init_thread64), not fs's.
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let gs = ctx.cpu64.regs.gs_base as u32;
        return (gs != 0).then(|| gs.wrapping_add(0x108));
    }
    let fs = ctx.cpu.regs.fs_base;
    if fs == 0 {
        return None;
    }
    Some(fs.wrapping_add(0xc4))
}

/// The running thread's locale (GetThreadLocale). Wine: dlls/kernelbase/thread.c
/// GetThreadLocale: the TEB's CurrentLocale, set to the user default the first time it is 0.
pub fn thread_locale(ctx: &mut Context) -> u32 {
    let lcid = match current_locale_at(ctx) {
        Some(at) => ctx.memory.read::<u32>(at),
        None => NO_TEB_LOCALE.with(|l| l.get()),
    };
    if lcid != 0 {
        return lcid;
    }
    let lcid = super::locale::LCID_DEFAULT;
    set_thread_locale(ctx, lcid);
    lcid
}

/// Set the running thread's locale (the TEB's CurrentLocale).
pub fn set_thread_locale(ctx: &mut Context, lcid: u32) {
    match current_locale_at(ctx) {
        Some(at) => ctx.memory.write::<u32>(at, lcid),
        None => NO_TEB_LOCALE.with(|l| l.set(lcid)),
    }
}

#[allow(unused)]
pub fn teb<'a>(ctx: &'a mut Context) -> &'a TEB {
    let teb_ptr = Ptr::<TEB>::new(ctx.cpu.regs.fs_base);
    teb_ptr.aligned_ref(&ctx.memory)
}

#[allow(unused)]
pub fn teb_mut<'a>(ctx: &'a mut Context) -> &'a mut TEB {
    let teb_ptr = Ptr::<TEB>::new(ctx.cpu.regs.fs_base);
    teb_ptr.aligned_mut(&mut ctx.memory)
}

/// Threads the host couldn't start: their ids, so what is sent to them (PostThreadMessage)
/// isn't kept for a reader that never comes.
static UNSTARTED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Whether thread `id` was created but never started.
pub fn unstarted(id: u32) -> bool {
    UNSTARTED.lock().unwrap().contains(&id)
}

/// The threads that have ended (their ids aren't reused: next_thread_id only grows).
static ENDED: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Whether thread `id` has ended (without kernel32's lock: callers may hold it).
pub(crate) fn has_ended(id: u32) -> bool {
    ENDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&id)
}

/// Whether `id` names a thread of the process that hasn't ended: the first thread, or one
/// create_thread made (an unstarted one included) that hasn't exited. (user32's
/// PostThreadMessage: issue 1028.)
pub fn thread_alive(id: u32) -> bool {
    if id == 1 {
        return true;
    }
    id >= 2
        && id < kernel32::lock().next_thread_id
        && !ENDED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&id)
}

/// Threads that TerminateThread ended from another thread and that haven't stopped yet (their
/// ids). When threads take turns (gil.rs, the default), the target isn't running when it's
/// terminated: the caller does what others can see at once (`terminate_other`), and the target
/// stops for good at its next resume point (`stop_if_terminated`), running no more of its code.
/// In parallel mode the target may be running its own code: it stops only at its next winapi
/// call (faked!, `terminate_other`).
static TERMINATED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
/// TERMINATED's length: none, the common case, costs one load per resume point.
static TERMINATIONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// TerminateThread of another thread `handle` (id `tid`), not the first one: it ends now as far
/// as the other threads can see. Its handle is signalled with `code` (GetExitCodeThread), the
/// mutexes it owned are abandoned, its messages and APCs go, and a suspended one is let go so
/// that it reaches `stop_if_terminated`. No code of its own runs: no DLL/TLS detach, no
/// fiber-local callbacks, no COM teardown, and its stack and TEB stay mapped (MS docs:
/// TerminateThread doesn't notify DLLs or free the initial stack).
// provenance: wine-informed server/thread.c DECL_HANDLER(terminate_thread), kill_thread
pub(super) fn terminate_other(handle: HANDLE, tid: u32, code: u32) {
    if crate::gil::parallel() {
        crate::faked::faked!(
            "kernel32",
            "TerminateThread (THESEUS_THREADS=parallel): the target's handle is signalled while it may still run its own code; it stops at its next winapi call, so a call-free loop never stops (the interpreter has no safepoint)"
        );
    }
    // ResumeThread of it gives 0 from here on (Wine's kill_thread leaves the count as it was):
    // the target has to get past its suspension to reach `stop_if_terminated`.
    if let Some(Object::Thread(t)) = kernel32::lock().objects.object_mut(handle) {
        t.unsuspend();
    }
    // Before thread_ended signals: a waiting target wakes and finds itself here.
    TERMINATED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(tid);
    TERMINATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    runtime::interrupt::signal_thread(tid, runtime::interrupt::ATTN_TERMINATE);
    ENDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(tid);
    crate::user32::thread_exited(tid);
    crate::opengl32::contexts::release_owner(tid);
    crate::gl::thread_exited(tid);
    super::apc::drop_thread_apcs(tid);
    super::event::thread_terminated(tid);
    crate::ws2_32::thread_ended(tid);
    kernel32::thread_ended(handle, tid, code);
}

#[cfg(test)]
pub(super) fn mark_terminated_without_wake(tid: u32) {
    let mut set = TERMINATED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !set.contains(&tid) {
        set.push(tid);
        TERMINATIONS.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
}

/// Fast check for `runtime::interrupt::set_terminate_hook`: whether thread `tid` was terminated
/// by another thread and must unwind out of compiled frames.
pub fn is_terminated(tid: u32) -> bool {
    if TERMINATIONS.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        return false;
    }
    TERMINATED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&tid)
}

/// Tests: whether thread `tid` was terminated and hasn't stopped yet.
#[cfg(test)]
pub(super) fn terminated_pending(tid: u32) -> bool {
    TERMINATED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&tid)
}

/// The calling thread was terminated by another (`terminate_other`): stop it for good, here.
/// Called, with the turn held and no lock, where a thread resumes: at the top of each pass of
/// a wait (gil::wait_until), at a builtin's return (crate::ucsnap), before a new thread's
/// entry point, and before a thread's own end (which mustn't signal it twice). A thread
/// preempted inside its own code (a spin hand-over) stops at its next builtin's return.
/// One load, in line, while no thread has been terminated: every builtin's wrapper ends with it.
#[inline(always)]
pub fn stop_if_terminated() {
    if TERMINATIONS.load(std::sync::atomic::Ordering::Relaxed) != 0 {
        stop_terminated();
    }
}

#[cold]
#[inline(never)]
fn stop_terminated() {
    let Some(tid) = crate::crash::thread_id() else {
        return;
    };
    {
        let mut t = TERMINATED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = t.len();
        t.retain(|&x| x != tid);
        if t.len() == before {
            return;
        }
    }
    TERMINATIONS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    log::info!("thread {tid}: stopped (TerminateThread from another thread)");
    crate::hooks::winmm_thread_exiting(tid);
    crate::opengl32::contexts::thread_exiting(tid);
    crate::gl::thread_exited(tid);
    crate::gil::thread_gone();
    runtime::interp_api::thread_exiting();
    host::exit_thread()
}

/// Tests: the host fails to start the next threads (as the web does with its worker pool used
/// up).
#[cfg(any(test, feature = "test-util"))]
pub(super) static FAIL_SPAWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Tests (including split-out leaf crates): force thread spawning to fail.
#[cfg(any(test, feature = "test-util"))]
pub fn set_fail_spawn(fail: bool) {
    FAIL_SPAWN.store(fail, std::sync::atomic::Ordering::Relaxed);
}

const CREATE_SUSPENDED: u32 = 4;
const STILL_ACTIVE: u32 = 259;

impl kernel32::State {
    /// Start a thread running `proc` on a Context of its own; its exit code is eax when `proc`
    /// returns (or ExitThread's). Natively a host thread, on the web a worker (host::spawn_thread).
    /// It takes turns with the others (crate::gil), and with `suspended` waits for ResumeThread.
    /// Returns its handle and id.
    pub fn create_thread(
        &mut self,
        ctx: &mut Context,
        name: String,
        suspended: bool,
        proc: impl FnOnce(&mut Context) + Send + 'static,
    ) -> (HANDLE, u32) {
        let thread_id = self.next_thread_id;
        self.next_thread_id += 1;
        let count = SuspendCount::new(u32::from(suspended));
        let handle = self
            .objects
            .add(Object::thread_counted(thread_id, count.clone()));
        #[allow(unused_mut)]
        let mut cpu = runtime::CPU::default();
        #[cfg(feature = "x64")]
        {
            cpu.long_mode = ctx.cpu.long_mode();
        }
        let mut new_ctx = Box::new(Context::new(
            cpu,
            handle.to_raw(),
            thread_id,
            // See docstring on Memory about the unsafety of sharing memory in this way.
            ctx.memory.unsafe_clone(),
            ctx.blocks,
            ctx.funcs,
        ));
        self.init_thread(&mut new_ctx, teb(ctx).Peb);
        // What init_thread mapped, for a spawn that fails (the body owns new_ctx by then).
        let teb_addr = new_ctx.cpu.regs.fs_base;
        let stack = teb(&mut new_ctx).Tib.StackLimit;
        // In long mode the TLS array is ThreadLocalStoragePointer of the TEB64 (gs:[0x58]), of
        // 8-byte pointers; otherwise the TEB's (fs:[0x2c]), of 4-byte ones.
        #[cfg(feature = "x64")]
        let teb64 = new_ctx
            .cpu
            .long_mode()
            .then(|| new_ctx.cpu64.regs.gs_base as u32);
        #[cfg(not(feature = "x64"))]
        let teb64: Option<u32> = None;
        let tls_array = (!self.static_tls.is_empty())
            .then(|| match teb64 {
                Some(t) => new_ctx.memory.read::<u64>(t.wrapping_add(0x58)) as u32,
                None => new_ctx.memory.read::<u32>(teb_addr.wrapping_add(0x2c)),
            })
            .filter(|&a| a != 0);
        let ticket = crate::gil::thread_created();
        let body = Box::new(move || {
            crate::gil::thread_body(ticket, || {
                let ctx = &mut *new_ctx;
                crate::crash::set_context(ctx);
                // SAFETY: `new_ctx` is heap-pinned in this thread body until `_attn` drops.
                let _attn =
                    unsafe { runtime::interrupt::register_attention(thread_id, &ctx.attention) };
                bind_own_suspend(thread_id, count);
                // Created suspended, or suspended by another thread since: it runs none of its
                // code before its count is 0.
                crate::gil::wait_until(
                    None,
                    || match kernel32::lock().objects.object(handle) {
                        Some(Object::Thread(t)) if t.suspend.get() > 0 => None,
                        _ => Some(()),
                    },
                    || None,
                );
                // Terminated before it ever ran (TerminateThread of a new or suspended thread).
                stop_if_terminated();
                proc(ctx);
                // Terminated while running proc: stop without running COM teardown (Release).
                stop_if_terminated();
                let code = return_value(ctx);
                crate::ole32::thread_exiting(ctx);
                end_thread(ctx, code);
            })
        });
        #[cfg(any(test, feature = "test-util"))]
        let spawned = if FAIL_SPAWN.load(std::sync::atomic::Ordering::Relaxed) {
            Err("FAIL_SPAWN (test)".to_string())
        } else {
            host::spawn_thread(name.clone(), body)
        };
        #[cfg(not(any(test, feature = "test-util")))]
        let spawned = host::spawn_thread(name.clone(), body);
        if let Err(err) = spawned {
            // No thread: no handle (a waiter on it would wait forever) and no suspend count;
            // NULL with ERROR_NOT_ENOUGH_MEMORY, as Windows and Wine fail CreateThread when the
            // thread can't be made (issue 1078; Wine: NtCreateThreadEx's status, e.g.
            // STATUS_NO_MEMORY).
            log::warn!("{name} not started: {err}");
            crate::gil::thread_failed(ticket);
            UNSTARTED.lock().unwrap().push(thread_id);
            self.objects.remove(handle);
            // Its TEB, stack and static TLS copies go too (as end_thread's).
            self.tebs.retain(|&t| t != teb_addr);
            {
                let mut m = kernel32::mappings();
                m.remove(teb_addr, &format!("thread {thread_id} TEB"));
                m.remove(stack, &format!("thread {thread_id} stack"));
                if let Some(t) = teb64 {
                    m.remove(t, &format!("thread {thread_id} TEB64"));
                }
            }
            if let Some(t) = teb64 {
                self.tebs64.retain(|&a| a != t);
            }
            if let Some(array) = tls_array {
                let wide = teb64.is_some();
                for i in 0..self.static_tls.len() as u32 {
                    let at = array.wrapping_add(if wide { 8u32 } else { 4u32 }.wrapping_mul(i));
                    let block = if wide {
                        ctx.memory.read::<u64>(at) as u32
                    } else {
                        ctx.memory.read::<u32>(at)
                    };
                    if block != 0 {
                        self.process_heap.free(&mut ctx.memory, block);
                    }
                }
                self.process_heap.free(&mut ctx.memory, array);
            }
            kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
            return (HANDLE::null(), 0);
        }
        (handle, thread_id)
    }

    // shared between the process initial thread and create_thread
    pub fn init_thread(&mut self, ctx: &mut Context, peb_addr: u32) {
        const TEB_PAGE_SIZE: u32 = 0x1000;
        let teb_addr =
            kernel32::mappings().alloc(format!("thread {} TEB", ctx.thread_id), TEB_PAGE_SIZE);
        // Zero the full 4 KiB TEB page (including GuaranteedStackBytes at 0xf78 and
        // ReservedForOle at 0xf80) so a reused page never leaks an ended thread's state.
        let _ = crate::guest::fill(&mut ctx.memory, teb_addr, TEB_PAGE_SIZE as usize, 0);
        let teb = Ptr::<TEB>::new(teb_addr).aligned_mut(&mut ctx.memory);
        *teb = zerocopy::FromZeros::new_zeroed();
        teb.Peb = peb_addr;
        teb.Tib._Self = teb_addr;
        // Wine's tests inline GetCurrentProcessId() as this field's read (fs:[0x20]), as do
        // some CRTs (Wine: include/processthreadsapi.h under __WINESRC__; process.c:451).
        teb.ClientId_UniqueProcess = super::extra::current_process_id();
        teb.ClientId_UniqueThread = ctx.thread_id;
        // Windows' kernel fills a new TEB's CurrentLocale with the default thread locale when it
        // creates the thread (k32cp review: nonzero before any call), so CP_THREAD_ACP is right
        // before any GetThreadLocale. Wine sets it lazily instead (dlls/kernelbase/thread.c
        // GetThreadLocale: 0 becomes GetUserDefaultLCID()); Microsoft's behaviour wins.
        teb.CurrentLocale = super::locale::LCID_DEFAULT;
        ctx.cpu.regs.fs_base = teb_addr;
        self.tebs.push(teb_addr);

        // MSVC's default reservation is 1 MB; UE1 recurses deeply and keeps large buffers on
        // the stack.
        let stack_size = 4 << 20;
        let stack_addr =
            kernel32::mappings().alloc(format!("thread {} stack", ctx.thread_id), stack_size);
        let stack_pointer = stack_addr + stack_size;
        ctx.cpu.regs.esp = stack_pointer;
        ctx.cpu.regs.ebp = stack_pointer;
        teb.Tib.StackBase = stack_pointer;
        teb.Tib.StackLimit = stack_addr;
        #[cfg(feature = "x64")]
        if ctx.cpu.long_mode() {
            self.init_thread64(ctx, peb_addr, stack_addr, stack_pointer);
            return;
        }
        self.alloc_static_tls(ctx);
    }
    /// 64-bit code: a TEB at the x64 offsets, addressed through gs (gs:[0x30] is its own
    /// address), and the stack in rsp.
    #[cfg(feature = "x64")]
    fn init_thread64(&mut self, ctx: &mut Context, peb_addr: u32, stack_lo: u32, stack_hi: u32) {
        const TEB64_SIZE: u32 = 0x2000;
        let teb = kernel32::mappings().alloc(format!("thread {} TEB64", ctx.thread_id), TEB64_SIZE);
        // A page an ended thread's TEB was in keeps its TLS slots and last error.
        let _ = crate::guest::fill(&mut ctx.memory, teb, TEB64_SIZE as usize, 0);
        self.tebs64.push(teb);
        let peb = if self.peb64 != 0 {
            self.peb64
        } else {
            peb_addr
        };
        let m = &mut ctx.memory;
        m.write::<u64>(teb + 0x08, stack_hi as u64); // StackBase
        m.write::<u64>(teb + 0x10, stack_lo as u64); // StackLimit
        m.write::<u64>(teb + 0x30, teb as u64); // Self
        m.write::<u64>(teb + 0x40, super::extra::current_process_id() as u64); // ClientId.UniqueProcess
        m.write::<u64>(teb + 0x48, ctx.thread_id as u64); // ClientId.UniqueThread
        m.write::<u64>(teb + 0x60, peb as u64); // ProcessEnvironmentBlock
        m.write::<u32>(teb + 0x108, super::locale::LCID_DEFAULT); // CurrentLocale
        ctx.cpu64.regs.gs_base = teb as u64;
        ctx.cpu64.regs.rsp = stack_hi as u64;
        ctx.cpu64.regs.rbp = 0;
        // Microsoft's x64 calling convention, "FPCSR": double precision at the program's start.
        ctx.cpu.fpu.control = 0x027f;
        self.alloc_static_tls(ctx);
    }

    /// The current thread's copies of the modules' static TLS, in the array that compiled
    /// `__declspec(thread)` accesses index: ThreadLocalStoragePointer, gs:[0x58] in 64-bit code
    /// and fs:[0x2c] in 32-bit code (MSVC's thread-safe statics read it too).
    pub(super) fn alloc_static_tls(&mut self, ctx: &mut Context) {
        if self.static_tls.is_empty() {
            return;
        }
        let wide = ctx.cpu.long_mode();
        let ptr: u32 = if wide { 8 } else { 4 };
        let n = self.static_tls.len() as u32;
        // A full heap or a malformed TLS directory is logged and the thread goes on without
        // that block (issue 1082: Heap::alloc panicked, end < start underflowed).
        let Some(array) = self
            .process_heap
            .try_alloc(&mut ctx.memory, ptr.saturating_mul(n))
        else {
            log::error!("static TLS: no room in the process heap for the {n}-entry array");
            return;
        };
        // A slot whose block is skipped below reads as NULL, never as the heap's old bytes
        // (Wine: dlls/ntdll/loader.c alloc_thread_tls allocates the array HEAP_ZERO_MEMORY).
        if !crate::guest::fill(&mut ctx.memory, array, ptr.saturating_mul(n) as usize, 0) {
            log::error!("static TLS: array {array:#x} isn't guest memory");
        }
        for (i, t) in self.static_tls.iter().enumerate() {
            let Some(len) = t.end.checked_sub(t.start) else {
                log::error!(
                    "static TLS {i}: the template ends ({:#x}) before it starts ({:#x})",
                    t.end,
                    t.start
                );
                continue;
            };
            // No data: no block (a slot an unloaded DLL freed reads NULL).
            // Wine: dlls/ntdll/loader.c alloc_thread_tls ("if (!size && !dir->SizeOfZeroFill) continue")
            if len == 0 && t.zero_fill == 0 {
                continue;
            }
            let Some(block) = len
                .checked_add(t.zero_fill)
                .and_then(|size| self.process_heap.try_alloc(&mut ctx.memory, size))
            else {
                log::error!(
                    "static TLS {i}: no room in the process heap for {len:#x}+{:#x} bytes",
                    t.zero_fill
                );
                continue;
            };
            // The template is in a loaded image and the block is the heap's: a range outside
            // the guest memory is a loader or heap bug, logged (the copy left undone).
            if !crate::guest::copy(&mut ctx.memory, block, t.start, len as usize)
                || !crate::guest::fill(
                    &mut ctx.memory,
                    block.wrapping_add(len),
                    t.zero_fill as usize,
                    0,
                )
            {
                log::error!(
                    "static TLS {i}: template {:#x}+{len:#x} or block {block:#x} isn't guest memory",
                    t.start
                );
            }
            let slot = array.wrapping_add(ptr.wrapping_mul(i as u32));
            if wide {
                ctx.memory.write::<u64>(slot, block as u64);
            } else {
                ctx.memory.write::<u32>(slot, block);
            }
        }
        #[cfg(feature = "x64")]
        if wide {
            let teb = ctx.cpu64.regs.gs_base as u32;
            ctx.memory.write::<u64>(teb + 0x58, array as u64);
            return;
        }
        teb_mut(ctx).ThreadLocalStoragePointer = array;
    }
}

impl kernel32::State {
    /// A TLS slot for a DLL loaded at run time (image_file.rs): the first free slot (one an
    /// unloaded DLL left) or a new one, and in every running thread's ThreadLocalStoragePointer
    /// array a copy of the template there (the array grown when the slot is new; a thread
    /// without an array, as when no module had TLS, gets one). Threads made later get theirs
    /// from alloc_static_tls. None when the process heap is full. 32-bit threads only.
    // Wine: dlls/ntdll/loader.c alloc_tls_slot (the old array isn't freed: another thread may
    // still be reading it)
    // provenance: wine-informed dlls/ntdll/loader.c alloc_tls_slot (slot reuse, per-thread copy)
    pub(super) fn alloc_tls_slot(&mut self, ctx: &mut Context, t: TlsTemplate) -> Option<u32> {
        let len = t.end.checked_sub(t.start)?;
        let size = len.checked_add(t.zero_fill)?;
        // (A slot is free only when free_tls_slot listed it: an all-zero template is in use.)
        let old_n = self.static_tls.len() as u32;
        let free = self.free_tls_slots.iter().copied().find(|&i| i < old_n);
        let (slot, n) = match free {
            Some(i) => (i, old_n),
            None => (old_n, old_n.checked_add(1)?),
        };
        for teb in self.tebs.clone() {
            let at = teb.wrapping_add(0x2c);
            let old = ctx.memory.read::<u32>(at);
            let array = if old == 0 || n > old_n {
                let new = self
                    .process_heap
                    .try_alloc(&mut ctx.memory, n.checked_mul(4)?)?;
                if !crate::guest::fill(&mut ctx.memory, new, n.saturating_mul(4) as usize, 0)
                    || (old != 0
                        && !crate::guest::copy(
                            &mut ctx.memory,
                            new,
                            old,
                            old_n.saturating_mul(4) as usize,
                        ))
                {
                    log::error!("TLS slot {slot}: array {new:#x} or {old:#x} isn't guest memory");
                }
                ctx.memory.write::<u32>(at, new);
                new
            } else {
                old
            };
            let block = self.process_heap.try_alloc(&mut ctx.memory, size.max(1))?;
            if !crate::guest::copy(&mut ctx.memory, block, t.start, len as usize)
                || !crate::guest::fill(
                    &mut ctx.memory,
                    block.wrapping_add(len),
                    t.zero_fill as usize,
                    0,
                )
            {
                log::error!(
                    "TLS slot {slot}: template {:#x}+{len:#x} isn't guest memory",
                    t.start
                );
            }
            let entry = array.wrapping_add(slot.wrapping_mul(4));
            let prev = ctx.memory.read::<u32>(entry);
            ctx.memory.write::<u32>(entry, block);
            if prev != 0 {
                self.process_heap.free(&mut ctx.memory, prev);
            }
        }
        match self.static_tls.get_mut(slot as usize) {
            Some(s) => *s = t,
            None => self.static_tls.push(t),
        }
        self.free_tls_slots.retain(|&i| i != slot);
        Some(slot)
    }

    /// FreeLibrary of a DLL that had a TLS slot: the slot is free for the next one (threads
    /// keep their blocks, as Wine's do).
    // Wine: dlls/ntdll/loader.c free_tls_slot
    pub(super) fn free_tls_slot(&mut self, slot: u32) {
        if let Some(s) = self.static_tls.get_mut(slot as usize) {
            *s = TlsTemplate {
                start: 0,
                end: 0,
                zero_fill: 0,
                callbacks: 0,
                base: 0,
                wide: false,
            };
            if !self.free_tls_slots.contains(&slot) {
                self.free_tls_slots.push(slot);
            }
        }
    }
}

/// A module's static TLS: its .tls directory (IMAGE_TLS_DIRECTORY32/64), absolute addresses.
#[derive(Clone, Copy, Debug)]
pub struct TlsTemplate {
    pub start: u32,
    pub end: u32,
    pub zero_fill: u32,
    /// The null-terminated array of TLS callbacks, or 0.
    pub callbacks: u32,
    pub base: u32,
    /// PE32+ (8-byte callback pointers).
    pub wide: bool,
}

/// Set up the static TLS of the program's modules (mapped at `bases`, headers included): give
/// each a TLS index (written to its _tls_index), and the current thread its copies. Call once
/// the first thread exists, before any module code runs.
pub fn init_static_tls(ctx: &mut Context, bases: &[u32]) {
    let mut templates = vec![];
    for &base in bases {
        let m = &ctx.memory;
        let pe = base + m.read::<u32>(base + 0x3c);
        if m.read::<u32>(pe) != 0x4550 {
            continue;
        }
        let wide = match m.read::<u16>(pe + 24) {
            0x20b => true,
            0x10b => false,
            _ => continue,
        };
        // DataDirectory[IMAGE_DIRECTORY_ENTRY_TLS]
        let dir = pe + 24 + if wide { 112 } else { 96 } + 9 * 8;
        let rva = m.read::<u32>(dir);
        if rva == 0 {
            continue;
        }
        let d = base + rva;
        let (t, index_addr) = if wide {
            let t = TlsTemplate {
                start: m.read::<u64>(d) as u32,
                end: m.read::<u64>(d + 8) as u32,
                zero_fill: m.read::<u32>(d + 32),
                callbacks: m.read::<u64>(d + 24) as u32,
                base,
                wide,
            };
            (t, m.read::<u64>(d + 16) as u32)
        } else {
            let t = TlsTemplate {
                start: m.read::<u32>(d),
                end: m.read::<u32>(d + 4),
                zero_fill: m.read::<u32>(d + 16),
                callbacks: m.read::<u32>(d + 12),
                base,
                wide,
            };
            (t, m.read::<u32>(d + 8))
        };
        if index_addr != 0 {
            ctx.memory.write::<u32>(index_addr, templates.len() as u32);
        }
        log::info!("static TLS of module {base:#x}: {t:x?}");
        templates.push(t);
    }
    let mut lock = kernel32::lock();
    lock.static_tls = templates;
    lock.free_tls_slots.clear();
    lock.alloc_static_tls(ctx);
}

/// Run the modules' TLS callbacks (reason: DLL_PROCESS_ATTACH 1, DLL_THREAD_ATTACH 2).
pub fn run_tls_callbacks(ctx: &mut Context, reason: u32) {
    let templates = kernel32::lock().static_tls.clone();
    for t in templates {
        let mut p = t.callbacks;
        while p != 0 {
            let f = if t.wide {
                ctx.memory.read::<u64>(p) as u32
            } else {
                ctx.memory.read::<u32>(p)
            };
            if f == 0 {
                break;
            }
            let cont = ctx.indirect32(f);
            ctx.call_guest(cont, &[t.base, reason, 0]);
            p += if t.wide { 8 } else { 4 };
        }
    }
}

/// The thread procedure's return value: eax (rax in 64-bit code).
fn return_value(ctx: &Context) -> u32 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        return ctx.cpu64.regs.rax as u32;
    }
    ctx.cpu.regs.eax
}

/// The calling thread (not the first) ends with `code`: it is signalled, its TEB and stack go,
/// and it hands over its turn for good. Returns only to `create_thread`'s body, which then
/// returns through gil::thread_body.
fn end_thread(ctx: &mut Context, code: u32) {
    // Terminated by another thread already (it was signalled then): just stop.
    stop_if_terminated();
    // Its fiber-local values' callbacks (Wine: LdrShutdownThread's RtlProcessFlsData).
    super::fls::fls_thread_ended(ctx);
    // Gone: messages posted to it are refused, and those it never read dropped (Wine: the
    // server frees a thread's queue with it; issue 1028).
    ENDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(ctx.thread_id);
    super::apc::drop_thread_apcs(ctx.thread_id);
    crate::ws2_32::thread_ended(ctx.thread_id);
    // Its windows and hooks (Wine: user32's thread detach, win32u destroy_thread_windows),
    // then its queue: nothing run on the way can make the queue again.
    let tid = ctx.thread_id;
    crate::user32::thread_ended(ctx, tid);
    crate::user32::thread_exited(tid);
    crate::opengl32::contexts::thread_exiting(tid);
    crate::gl::thread_exited(tid);
    let teb_addr = ctx.cpu.regs.fs_base;
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let teb64 = ctx.cpu64.regs.gs_base as u32;
        kernel32::lock().tebs64.retain(|&t| t != teb64);
    }
    {
        kernel32::lock().tebs.retain(|&t| t != teb_addr);
        let id = ctx.thread_id;
        let mut m = kernel32::mappings();
        m.remove(teb_addr, &format!("thread {id} TEB"));
        let stack = teb(ctx).Tib.StackLimit;
        m.remove(stack, &format!("thread {id} stack"));
        #[cfg(feature = "x64")]
        if ctx.cpu.long_mode() {
            let teb64 = ctx.cpu64.regs.gs_base as u32;
            m.remove(teb64, &format!("thread {id} TEB64"));
        }
    }
    kernel32::thread_ended(HANDLE::from_raw(ctx.thread_handle), ctx.thread_id, code);
}

/// ExitThread: end the calling thread here, deep in its stack. The first thread's ends the
/// process.
pub fn exit_thread(ctx: &mut Context, code: u32) -> ! {
    // Terminated by another thread already: its teardown isn't run again.
    stop_if_terminated();
    if ctx.thread_id == 1 {
        log::warn!("ExitThread({code}) on the first thread: exiting the process");
        super::process::exit_process(code);
    }
    crate::ole32::thread_exiting(ctx);
    end_thread(ctx, code);
    crate::hooks::winmm_thread_exiting(ctx.thread_id);
    crate::gil::thread_gone();
    runtime::interp_api::thread_exiting();
    host::exit_thread()
}

/// CreateRemoteThread: a thread in the program's own process is CreateThread's; there are no
/// other processes here (ERROR_INVALID_HANDLE).
// provenance: wine-informed dlls/kernelbase/thread.c CreateRemoteThreadEx
// Wine: dlls/kernelbase/thread.c CreateRemoteThread
#[win32_derive::dllexport]
pub fn CreateRemoteThread(
    ctx: &mut Context,
    hProcess: u32,
    lpThreadAttributes: Ptr<()>,
    #[size_t] dwStackSize: u32,
    lpStartAddress: Ptr<()>,
    lpParameter: Uptr,
    dwCreationFlags: u32,
    lpThreadId: Ptr<u32>,
) -> HANDLE {
    if !kernel32::selfproc::is_current(hProcess) {
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return HANDLE::null();
    }
    CreateThread(
        ctx,
        lpThreadAttributes,
        dwStackSize,
        lpStartAddress,
        lpParameter,
        dwCreationFlags,
        lpThreadId,
    )
}

// Wine: its recorded behaviour for a stack no memory holds (NULL, error 8).
#[win32_derive::dllexport]
pub fn CreateThread(
    ctx: &mut Context,
    _lpThreadAttributes: Ptr<()>,
    #[size_t] dwStackSize: u32,
    lpStartAddress: Ptr<()>,
    lpParameter: Uptr,
    dwCreationFlags: u32, /* THREAD_CREATION_FLAGS */
    lpThreadId: Ptr<u32>,
) -> HANDLE {
    // A 64-bit program's stack of 4 GB or more can't be had, and a refused thread's id is left
    // as it was (testdata/sizes_order.w64.wine.txt "CreateThread, a stack of
    // 0x7fff000000000010: 0, last error 8", "id 0x1234").
    if ctx.cpu.long_mode() && dwStackSize == u32::MAX {
        kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return HANDLE::null();
    }
    // Wine: dlls/kernelbase/thread.c CreateRemoteThreadEx stores *id when id isn't NULL (a bad
    // pointer faults): checked before the thread exists, so a failed call starts none
    // (guest::bad_pointer).
    if lpThreadId.addr != 0 && lpThreadId.write(&mut ctx.memory, 0).is_none() {
        crate::guest::bad_pointer("CreateThread", lpThreadId.addr);
        return HANDLE::null();
    }
    let mut lock = kernel32::lock();
    let name = format!("thread {}@{:x}", lock.next_thread_id, lpStartAddress.addr);
    let suspended = dwCreationFlags & CREATE_SUSPENDED != 0;
    let (handle, id) = lock.create_thread(ctx, name, suspended, move |ctx| {
        run_tls_callbacks(ctx, 2); // DLL_THREAD_ATTACH
        let f = ctx.indirect32(lpStartAddress.addr);
        call_with_values(ctx, f, &[lpParameter.0]);
    });
    drop(lock);
    if lpThreadId.addr != 0 {
        // (Writable: checked above.)
        let _ = lpThreadId.write(&mut ctx.memory, id);
    }
    handle
}

/// GetCurrentThread()'s pseudo-handle, NtCurrentThread() (HANDLE)~1.
pub(crate) const CURRENT_THREAD: u32 = 0xffff_fffe;

/// The handle-table handle `h` names: the calling thread's own handle for the pseudo-handle
/// (Wine: server/thread.c get_thread_from_handle takes ~1 as the current thread), `h` otherwise.
pub(crate) fn real_thread_handle(ctx: &Context, h: HANDLE) -> HANDLE {
    if h.to_raw() == CURRENT_THREAD && ctx.thread_handle != 0 {
        HANDLE::from_raw(ctx.thread_handle)
    } else {
        h
    }
}

/// The key of the object `h` names, under `k`: for GetCurrentThread()'s pseudo-handle the
/// calling thread's, whether or not its creator has closed its handle.
pub(super) fn thread_key(k: &super::State, ctx: &Context, h: HANDLE) -> HANDLE {
    if h.to_raw() == CURRENT_THREAD && ctx.thread_handle != 0 {
        HANDLE::from_raw(ctx.thread_handle)
    } else {
        k.objects.resolve(h)
    }
}

/// The pseudo-handle (HANDLE)~1, as Windows and Wine give it (dlls/kernelbase/thread.c
/// kernelbase_GetCurrentThread): CloseHandle of it is a no-op, and every thread call resolves it
/// to the caller (real_thread_handle, thread_id_of); DuplicateHandle turns it into a real one.
// Wine: dlls/kernelbase/thread.c GetCurrentThread
// provenance: wine-informed dlls/kernelbase/thread.c GetCurrentThread
// Lock-free in parallel mode (nolock, issue 2011): a constant.
#[win32_derive::dllexport(nolock)]
pub fn GetCurrentThread(_ctx: &mut Context) -> HANDLE {
    HANDLE::from_raw(CURRENT_THREAD)
}

// Wine: dlls/kernel32/thread.c KERNEL32_GetCurrentThreadId (the TEB's ClientId.UniqueThread).
// Lock-free in parallel mode (nolock, issue 2011): this thread's own id.
#[win32_derive::dllexport(nolock)]
pub fn GetCurrentThreadId(ctx: &mut Context) -> u32 {
    ctx.thread_id
}

#[win32_derive::dllexport]
pub fn GetExitCodeThread(ctx: &mut Context, hThread: HANDLE, lpExitCode: Ptr<u32>) -> bool {
    let k = kernel32::lock();
    let code = match k.objects.object(thread_key(&k, ctx, hThread)) {
        Some(Object::Thread(t)) => t.exit_code.unwrap_or(STILL_ACTIVE),
        // A child process's thread: it ends with the process (child.rs).
        Some(Object::Process(p)) if p.thread => p.exit_code().unwrap_or(STILL_ACTIVE),
        _ => {
            kernel32::set_last_error(6); // ERROR_INVALID_HANDLE (Wine: set_ntstatus, 1081)
            return false;
        }
    };
    drop(k);
    if lpExitCode.addr != 0 {
        ctx.memory.write::<u32>(lpExitCode.addr, code);
    }
    true
}

const TLS_SLOTS: u32 = 64;
const TLS_OUT_OF_INDEXES: u32 = 0xffff_ffff;
const ERROR_INVALID_PARAMETER: u32 = 87;

#[win32_derive::dllexport]
pub fn TlsAlloc(_ctx: &mut Context) -> u32 {
    let mut state = kernel32::lock();
    let index = state.tls_used.trailing_ones();
    if index >= TLS_SLOTS {
        drop(state);
        // Wine has 1024 expansion slots past the 64 (TlsExpansionSlots); there are none here.
        crate::faked::faked!(
            "kernel32",
            "TlsAlloc: 64 slots only, no expansion slots (Wine: 1024 more)"
        );
        kernel32::set_last_error(259); // ERROR_NO_MORE_ITEMS (Wine: TlsAlloc, 1081)
        return TLS_OUT_OF_INDEXES;
    }
    state.tls_used |= 1 << index;
    index
}

/// Guest address of `TEB::TlsSlots[index]` for the TEB at `teb_addr`.
///
/// Accessed via relaxed guest atomics rather than `&TEB` / `&mut TEB` so a concurrent `TlsFree`
/// zeroing another thread's slot never creates aliasing Rust references against lock-free
/// `TlsGetValue` / `TlsSetValue`.
#[inline(always)]
fn tls_slot_addr(teb_addr: u32, index: u32) -> u32 {
    teb_addr
        .wrapping_add(std::mem::offset_of!(TEB, TlsSlots) as u32)
        .wrapping_add(index.wrapping_mul(4))
}

/// A 64-bit program's TEB::TlsSlots[index] for the TEB64 at `teb_addr`: 8 bytes each from
/// 0x1480 (Wine's public include/winternl.h:566, "e10/1480"); code may read them through gs
/// without calling here.
#[cfg(feature = "x64")]
#[inline(always)]
fn tls_slot64_addr(teb_addr: u32, index: u32) -> u32 {
    teb_addr
        .wrapping_add(0x1480)
        .wrapping_add(index.wrapping_mul(8))
}

/// Free a slot, clearing it in every thread (a later TlsAlloc of it reads 0 everywhere).
// Wine: dlls/kernelbase/thread.c TlsFree
#[win32_derive::dllexport]
pub fn TlsFree(ctx: &mut Context, dwTlsIndex: u32) -> bool {
    let mut state = kernel32::lock();
    if dwTlsIndex >= TLS_SLOTS || state.tls_used & (1 << dwTlsIndex) == 0 {
        drop(state);
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    state.tls_used &= !(1 << dwTlsIndex);
    for &teb_addr in &state.tebs {
        ctx.memory
            .atomic_store_relaxed::<u32>(tls_slot_addr(teb_addr, dwTlsIndex), 0);
    }
    #[cfg(feature = "x64")]
    for &teb_addr in &state.tebs64 {
        ctx.memory
            .atomic_store_relaxed::<u64>(tls_slot64_addr(teb_addr, dwTlsIndex), 0);
    }
    true
}

// Wine: dlls/kernelbase/thread.c TlsGetValue (SetLastError(ERROR_SUCCESS), then the TEB's
// TlsSlots[index]; no lock).
// Lock-free in parallel mode (nolock, issue 2011): atomic load of this thread's TEB slot.
#[win32_derive::dllexport(nolock)]
pub fn TlsGetValue(ctx: &mut Context, dwTlsIndex: u32) -> Uptr {
    if dwTlsIndex >= TLS_SLOTS {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return Uptr(0);
    }
    // Success clears the last error: 0 is a valid value, which callers tell apart this way.
    kernel32::set_last_error(0);
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let at = tls_slot64_addr(ctx.cpu64.regs.gs_base as u32, dwTlsIndex);
        return Uptr(ctx.memory.atomic_load_relaxed::<u64>(at));
    }
    ctx.memory
        .atomic_load_relaxed::<u32>(tls_slot_addr(ctx.cpu.regs.fs_base, dwTlsIndex))
        .into()
}

// Wine: dlls/kernelbase/thread.c TlsSetValue (the TEB's TlsSlots[index]; no lock).
// Lock-free in parallel mode (nolock, issue 2011): atomic store to this thread's TEB slot.
#[win32_derive::dllexport(nolock)]
pub fn TlsSetValue(ctx: &mut Context, dwTlsIndex: u32, lpTlsValue: Uptr) -> bool {
    if dwTlsIndex >= TLS_SLOTS {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let at = tls_slot64_addr(ctx.cpu64.regs.gs_base as u32, dwTlsIndex);
        ctx.memory.atomic_store_relaxed::<u64>(at, lpTlsValue.0);
        return true;
    }
    ctx.memory.atomic_store_relaxed::<u32>(
        tls_slot_addr(ctx.cpu.regs.fs_base, dwTlsIndex),
        lpTlsValue.low(),
    );
    true
}

// Wine: dlls/kernelbase/thread.c OpenThread -> NtOpenThread
#[win32_derive::dllexport]
pub fn OpenThread(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    dwThreadId: u32,
) -> HANDLE {
    if dwThreadId == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    }
    if dwDesiredAccess == 0 {
        kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
        return HANDLE::null();
    }
    let mut k = kernel32::lock();
    let found = if dwThreadId == ctx.thread_id && ctx.thread_handle != 0 {
        Some(HANDLE::from_raw(ctx.thread_handle))
    } else {
        k.objects.iter().find_map(|(h, o)| match o {
            Object::Thread(t) if t.id == dwThreadId => Some(h),
            Object::Process(p)
                if p.thread
                    && p.state.lock().unwrap_or_else(|e| e.into_inner()).tid == dwThreadId =>
            {
                Some(h)
            }
            _ => None,
        })
    };
    let Some(h) = found else {
        drop(k);
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    };
    if let Some(refs) = k.objects.object_mut(h).and_then(Object::refs) {
        *refs = refs.saturating_add(1);
    }
    k.objects.open(h, crate::handle::FULL_ACCESS).unwrap_or(h)
}

// Wine: dlls/kernelbase/thread.c SetThreadPriority
#[win32_derive::dllexport]
pub fn SetThreadPriority(
    ctx: &mut Context,
    hThread: HANDLE,
    nPriority: u32, /* THREAD_PRIORITY */
) -> bool {
    // provenance: wine-informed server/thread.c set_thread_base_priority
    // Wine: THREAD_PRIORITY_IDLE (-15), THREAD_PRIORITY_TIME_CRITICAL (15), or LOWEST (-2) to
    // HIGHEST (2) outside the realtime class (which a program here doesn't get); else
    // ERROR_INVALID_PARAMETER; a handle that isn't a thread is ERROR_INVALID_HANDLE. Kept and
    // reported back by GetThreadPriority; the host thread's scheduling isn't changed.
    let Some(id) = thread_id_of(ctx, hThread) else {
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    let priority = nPriority as i32;
    if !(priority == -15 || priority == 15 || (-2..=2).contains(&priority)) {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    THREAD_PRIORITIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, priority);
    THREAD_NT_PRIORITIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "SetThreadPriority: the priority is kept for GetThreadPriority; the host thread's scheduling isn't changed"
    );
    true
}

/// Relative base priorities set by SetThreadPriority, by thread id (THREAD_PRIORITY_NORMAL = 0).
static THREAD_PRIORITIES: std::sync::Mutex<std::collections::BTreeMap<u32, i32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Explicit absolute NT priorities (1..=31) set by NtSetInformationThread(ThreadPriority),
/// cleared whenever SetThreadPriority or SetPriorityClass recalculates from relative priority.
// Wine: server/thread.c set_thread_priority / set_thread_base_priority, server/process.c:1627
static THREAD_NT_PRIORITIES: std::sync::Mutex<std::collections::BTreeMap<u32, i32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Called when SetPriorityClass changes the process priority class (Wine: server/process.c
/// set_process_base_priority recalculates every thread's priority from its base_priority).
pub(super) fn on_priority_class_changed() {
    THREAD_NT_PRIORITIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Compute a thread's absolute NT priority from process priority class and relative base priority.
fn compute_abs_priority(class: u32, rel: i32) -> i32 {
    let is_realtime = class == 0x100;
    match rel {
        -15 => {
            if is_realtime {
                16
            } else {
                1
            }
        }
        15 => {
            if is_realtime {
                31
            } else {
                15
            }
        }
        p => process_base_priority(class).saturating_add(p).clamp(1, 31),
    }
}

/// Base scheduling priority for a Win32 priority class (Wine: server/process.c).
fn process_base_priority(class: u32) -> i32 {
    match class {
        0x40 => 4,    // IDLE_PRIORITY_CLASS
        0x4000 => 6,  // BELOW_NORMAL_PRIORITY_CLASS
        0x20 => 8,    // NORMAL_PRIORITY_CLASS
        0x8000 => 10, // ABOVE_NORMAL_PRIORITY_CLASS
        0x80 => 13,   // HIGH_PRIORITY_CLASS
        0x100 => 24,  // REALTIME_PRIORITY_CLASS
        _ => 8,
    }
}

/// Persists an absolute thread priority (1..=31) set via `ntdll!NtSetInformationThread(ThreadPriority)`.
/// Returns an NTSTATUS (`STATUS_SUCCESS`, `STATUS_INVALID_HANDLE`, `STATUS_INVALID_PARAMETER`, or
/// `STATUS_PRIVILEGE_NOT_HELD`).
// Wine: server/thread.c set_thread_priority
pub(crate) fn set_thread_priority_nt(ctx: &Context, h: HANDLE, priority: i32) -> u32 {
    const STATUS_SUCCESS: u32 = 0;
    const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
    const STATUS_PRIVILEGE_NOT_HELD: u32 = 0xc000_0061;
    let Some(id) = thread_id_of(ctx, h) else {
        return STATUS_INVALID_HANDLE;
    };
    if !(1..=31).contains(&priority) {
        return STATUS_INVALID_PARAMETER;
    }
    if super::process::current_priority_class() != 0x100 && priority >= 16 {
        return STATUS_PRIVILEGE_NOT_HELD;
    }
    THREAD_NT_PRIORITIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, priority);
    STATUS_SUCCESS
}

/// Basic thread info for ntdll!NtQueryInformationThread(ThreadBasicInformation):
/// `(exit_status, teb_addr, tid, priority, base_priority)`.
pub(crate) fn thread_basic_info(ctx: &Context, h: HANDLE) -> Option<(u32, u32, u32, i32, i32)> {
    let tid = thread_id_of(ctx, h)?;
    let k = kernel32::lock();
    let exit_status = match k.objects.object(thread_key(&k, ctx, h)) {
        Some(Object::Thread(t)) => t.exit_code.unwrap_or(STILL_ACTIVE),
        _ => STILL_ACTIVE,
    };
    let teb_addr = if tid == ctx.thread_id && ctx.cpu.regs.fs_base != 0 {
        ctx.cpu.regs.fs_base
    } else {
        k.tebs
            .iter()
            .copied()
            .find(|&addr| {
                crate::guest::bytes(&ctx.memory, addr.wrapping_add(0x24), 4)
                    .and_then(|b| b.try_into().ok())
                    .map(u32::from_le_bytes)
                    == Some(tid)
            })
            .unwrap_or(0)
    };
    drop(k);
    let base_priority = THREAD_PRIORITIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&tid)
        .copied()
        .unwrap_or(0);
    let priority = THREAD_NT_PRIORITIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&tid)
        .copied()
        .unwrap_or_else(|| {
            compute_abs_priority(super::process::current_priority_class(), base_priority)
        });
    Some((exit_status, teb_addr, tid, priority, base_priority))
}

/// The id of the thread a handle names: the calling thread's own handle (GetCurrentThread)
/// or a thread object.
pub(super) fn thread_id_of(ctx: &Context, h: HANDLE) -> Option<u32> {
    // NULL is never a thread (Wine: ERROR_INVALID_HANDLE), even where the current thread's own
    // handle is 0 (a context without a thread object).
    if h.to_raw() == 0 {
        return None;
    }
    if h.to_raw() == ctx.thread_handle || h.to_raw() == 0xffff_fffe {
        return Some(ctx.thread_id);
    }
    match kernel32::lock().objects.get(h) {
        Some(Object::Thread(t)) => Some(t.id),
        _ => None,
    }
}

// provenance: wine-informed dlls/kernelbase/thread.c GetThreadPriority
// Wine: dlls/kernelbase/thread.c GetThreadPriority
#[win32_derive::dllexport]
pub fn GetThreadPriority(ctx: &mut Context, hThread: HANDLE) -> u32 {
    let Some(id) = thread_id_of(ctx, hThread) else {
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0x7fff_ffff; // THREAD_PRIORITY_ERROR_RETURN
    };
    let p = THREAD_PRIORITIES.lock().unwrap_or_else(|e| e.into_inner());
    p.get(&id).copied().unwrap_or(0) as u32
}

/// A suspended thread (CREATE_SUSPENDED) starts when its count reaches 0. Returns the previous
/// count. A child process's thread handle keeps its own count (child.rs).
// Wine: dlls/kernelbase/thread.c ResumeThread (server/thread.c resume_thread)
#[win32_derive::dllexport]
pub fn ResumeThread(ctx: &mut Context, hThread: HANDLE) -> u32 {
    let mut k = kernel32::lock();
    let key = thread_key(&k, ctx, hThread);
    let (prev, wakes) = match k.objects.object_mut(key) {
        Some(Object::Process(p)) if p.thread => {
            let state = p.state.clone();
            drop(k);
            return state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .resume_thread();
        }
        Some(Object::Thread(t)) => {
            let tid = t.id;
            let prev = t.resume();
            let wakes = if prev == 1 {
                super::event::wake_thread_locked(&mut k, tid)
            } else {
                Vec::new()
            };
            (prev, wakes)
        }
        _ => {
            drop(k);
            kernel32::set_last_error(6); // ERROR_INVALID_HANDLE (Wine: set_ntstatus, 1081)
            return u32::MAX;
        }
    };
    drop(k);
    for n in wakes {
        n.wake_all_raw();
    }
    if prev == 1 {
        // Wakes it wherever it waits for its count to be 0 (gil::acquire, park_if_suspended,
        // create_thread's body).
        crate::gil::signal();
    }
    prev
}

thread_local! {
    /// This host thread's guest thread id and that thread's own suspend count (a clone of its
    /// Thread object's), bound when it starts: `self_suspended` reads it without the kernel32
    /// lock (issue 2199).
    static OWN_SUSPEND: std::cell::RefCell<Option<(u32, SuspendCount)>> =
        const { std::cell::RefCell::new(None) };
}

/// The calling host thread runs guest thread `id`, whose Thread object has `count`: from here
/// on it checks that count alone. (create_thread's threads at their start, the first thread
/// with its object: `first_thread_object`.)
pub fn bind_own_suspend(id: u32, count: SuspendCount) {
    OWN_SUSPEND.with_borrow_mut(|o| *o = Some((id, count)));
}

/// The program's first thread's object (id `id`), made on the host thread that runs it, which
/// binds its suspend count as its own (create_thread binds the others').
pub fn first_thread_object(id: u32) -> Object {
    let count = SuspendCount::default();
    bind_own_suspend(id, count.clone());
    Object::thread_counted(id, count)
}

/// Guest thread `id`'s suspend count, if it is this host thread's own (bound).
fn own_count(id: u32) -> Option<u32> {
    OWN_SUSPEND.with_borrow(|o| {
        o.as_ref()
            .filter(|(own, _)| *own == id)
            .map(|(_, c)| c.get())
    })
}

/// Whether the calling thread is suspended (gil.rs holds it when it takes the turn back).
/// While no thread is, that takes one load, of SUSPENDED_THREADS: it counts every suspended
/// thread, where SAFEPOINT_REQUESTS leaves out those that suspended themselves. Otherwise the
/// thread reads its own count, with no lock: a SuspendThread sets its target's count under the
/// kernel32 lock, which the target took and let go of (the GIL) before it gets here, so it stops
/// at its next check. (Crysis: CRI's ADX thread in CryRenderD3D9 suspends itself after every
/// round of work and another thread resumes it, so some thread is suspended nearly all the time;
/// issue 2199.) A context whose count isn't bound (tests that run a thread id by hand) looks for
/// its object under the lock.
pub fn self_suspended() -> bool {
    if kernel32::SUSPENDED_THREADS.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        return false;
    }
    let Some(id) = crate::crash::thread_id() else {
        return false;
    };
    if let Some(n) = own_count(id) {
        return n > 0;
    }
    kernel32::lock()
        .objects
        .iter()
        .any(|(_, o)| matches!(o, Object::Thread(t) if t.id == id && t.suspend.get() > 0))
}

/// A translated loop head's check (gil::safepoint), with no lock: whether the calling thread is
/// suspended, or None when its count isn't bound (the safepoint then takes the GIL, where
/// `self_suspended` looks).
pub fn own_suspended() -> Option<bool> {
    let id = crate::crash::thread_id()?;
    own_count(id).map(|n| n > 0)
}

/// The count goes up. When threads take turns (gil.rs, the default), another thread isn't
/// running now: it stays where it is (in a wait, or waiting for its turn) until ResumeThread
/// brings the count back to 0. In parallel mode it may be running: it stops at its next winapi
/// call or translated loop head (gil::safepoint), not at once (faked!). A thread suspending
/// itself hands the turn over now and waits here, so no loop head has to look for it
/// (Thread::suspend_more). Returns the previous count; at MAXIMUM_SUSPEND_COUNT it fails
/// (ERROR_SIGNAL_REFUSED).
/// (The Dark Engine's worker threads suspend themselves when told to stop.) A child process's
/// thread handle keeps its own count (child.rs).
// Wine: dlls/kernelbase/thread.c SuspendThread (server/thread.c suspend_thread)
#[win32_derive::dllexport]
pub fn SuspendThread(ctx: &mut Context, hThread: HANDLE) -> u32 {
    let mut k = kernel32::lock();
    let key = thread_key(&k, ctx, hThread);
    let (prev, own, target_tid) = match k.objects.object_mut(key) {
        Some(Object::Process(p)) if p.thread => {
            let r = p
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .suspend_thread();
            return r.unwrap_or_else(|err| {
                kernel32::set_last_error(err);
                u32::MAX
            });
        }
        // An ended thread can't be suspended (Wine: server/thread.c suspend_thread handler,
        // STATUS_ACCESS_DENIED; Wine's thread.c:609-610).
        Some(Object::Thread(t)) if t.exit_code.is_some() => {
            kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
            return u32::MAX;
        }
        Some(Object::Thread(t)) => {
            let own = t.id == ctx.thread_id;
            let tid = t.id;
            let Some(prev) = t.suspend_more(own) else {
                kernel32::set_last_error(156); // ERROR_SIGNAL_REFUSED
                return u32::MAX;
            };
            (prev, own, tid)
        }
        _ => {
            kernel32::set_last_error(6); // ERROR_INVALID_HANDLE (Wine: set_ntstatus, 1081)
            return u32::MAX;
        }
    };
    drop(k);
    if !own {
        runtime::interrupt::signal_thread(target_tid, runtime::interrupt::ATTN_SUSPEND);
    }
    if !own && crate::gil::parallel() {
        crate::faked::faked!(
            "kernel32",
            "SuspendThread of another thread (THESEUS_THREADS=parallel): it returns while the target still runs; the target stops at its next winapi call or translated loop head, never inside the interpreter (no safepoint there)"
        );
    }
    if own {
        crate::gil::hold_suspended();
        // Not held (the program has no other thread): it runs on although suspended, and stops
        // at its next loop head or winapi call.
        if let Some(Object::Thread(t)) = kernel32::lock().objects.object_mut(key)
            && t.id == ctx.thread_id
            && t.suspend.get() > 0
        {
            t.raise();
        }
    }
    prev
}
