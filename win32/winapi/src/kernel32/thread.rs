use runtime::Context;

use crate::{
    HANDLE, Ptr,
    kernel32::{self, Object},
    stub,
};

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct NT_TIB {
    ExceptionList: u32,
    StackBase: u32,
    StackLimit: u32,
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
        let handle = self.objects.add(Object::thread(thread_id, suspended));
        let mut new_ctx = Box::new(Context {
            cpu: runtime::CPU::default(),
            thread_handle: handle.to_raw(),
            thread_id,
            // See docstring on Memory about the unsafety of sharing memory in this way.
            memory: ctx.memory.unsafe_clone(),
            blocks: ctx.blocks,
            funcs: ctx.funcs,
            cache: Default::default(),
            func_cache: Context::new_func_cache(),
            recent: [Context::return_from_x86; 4],
            cont_pc: 0,
            redirect: 0,
            unwinding: false,
            depth: 0,
        });
        self.init_thread(&mut new_ctx, teb(ctx).Peb);
        crate::gil::thread_created();
        let body = Box::new(move || {
            crate::gil::thread_body(|| {
                let ctx = &mut *new_ctx;
                crate::crash::set_context(ctx);
                if suspended {
                    crate::gil::wait_until(
                        None,
                        || match kernel32::lock().objects.get(handle) {
                            Some(Object::Thread(t)) if t.suspend > 0 => None,
                            _ => Some(()),
                        },
                        || None,
                    );
                }
                proc(ctx);
                end_thread(ctx, ctx.cpu.regs.eax);
            })
        });
        if let Err(err) = host::spawn_thread(name.clone(), body) {
            log::warn!("{name} not started: {err}");
            crate::gil::thread_failed();
            UNSTARTED.lock().unwrap().push(thread_id);
        }
        (handle, thread_id)
    }

    // shared between the process initial thread and create_thread
    pub fn init_thread(&mut self, ctx: &mut Context, peb_addr: u32) {
        let teb_addr = self.mappings.alloc(
            format!("thread {} TEB", ctx.thread_id),
            std::mem::size_of::<TEB>() as u32,
        );
        let teb = Ptr::<TEB>::new(teb_addr).aligned_mut(&mut ctx.memory);
        // The mapping may be one an ended thread had.
        *teb = zerocopy::FromZeros::new_zeroed();
        teb.Peb = peb_addr;
        teb.Tib._Self = teb_addr;
        teb.ClientId_UniqueThread = ctx.thread_id;
        ctx.cpu.regs.fs_base = teb_addr;
        self.tebs.push(teb_addr);

        // MSVC's default reservation is 1 MB; UE1 recurses deeply and keeps large buffers on
        // the stack.
        let stack_size = 4 << 20;
        let stack_addr = self
            .mappings
            .alloc(format!("thread {} stack", ctx.thread_id), stack_size);
        let stack_pointer = stack_addr + stack_size;
        ctx.cpu.regs.esp = stack_pointer;
        ctx.cpu.regs.ebp = stack_pointer;
        teb.Tib.StackBase = stack_pointer;
        teb.Tib.StackLimit = stack_addr;
    }
}

/// The calling thread (not the first) ends with `code`: it is signalled, its TEB and stack go,
/// and it hands over its turn for good. Returns only to `create_thread`'s body, which then
/// returns through gil::thread_body.
fn end_thread(ctx: &mut Context, code: u32) {
    let teb_addr = ctx.cpu.regs.fs_base;
    {
        let mut k = kernel32::lock();
        k.tebs.retain(|&t| t != teb_addr);
        let id = ctx.thread_id;
        k.mappings.remove(teb_addr, &format!("thread {id} TEB"));
        let stack = teb(ctx).Tib.StackLimit;
        k.mappings.remove(stack, &format!("thread {id} stack"));
    }
    kernel32::thread_ended(HANDLE::from_raw(ctx.thread_handle), ctx.thread_id, code);
}

/// ExitThread: end the calling thread here, deep in its stack. The first thread's ends the
/// process.
pub fn exit_thread(ctx: &mut Context, code: u32) -> ! {
    if ctx.thread_id == 1 {
        log::warn!("ExitThread({code}) on the first thread: exiting the process");
        crate::crash::report_exit(code);
        std::process::exit(code as i32);
    }
    end_thread(ctx, code);
    crate::gil::thread_gone();
    host::exit_thread()
}

#[win32_derive::dllexport]
pub fn CreateThread(
    ctx: &mut Context,
    _lpThreadAttributes: Ptr<()>,
    _dwStackSize: u32,
    lpStartAddress: Ptr<()>,
    lpParameter: Ptr<()>,
    dwCreationFlags: u32, /* THREAD_CREATION_FLAGS */
    lpThreadId: Ptr<u32>,
) -> HANDLE {
    let mut lock = kernel32::lock();
    let name = format!("thread {}@{:x}", lock.next_thread_id, lpStartAddress.addr);
    let suspended = dwCreationFlags & CREATE_SUSPENDED != 0;
    let (handle, id) = lock.create_thread(ctx, name, suspended, move |ctx| {
        let f = ctx.indirect32(lpStartAddress.addr);
        ctx.call32_x86(f, vec![lpParameter.addr]);
    });
    drop(lock);
    if lpThreadId.addr != 0 {
        lpThreadId.write(&mut ctx.memory, id).unwrap();
    }
    handle
}

#[win32_derive::dllexport]
pub fn GetCurrentThread(ctx: &mut Context) -> HANDLE {
    HANDLE::from_raw(ctx.thread_handle)
}

#[win32_derive::dllexport]
pub fn GetCurrentThreadId(ctx: &mut Context) -> u32 {
    ctx.thread_id
}

#[win32_derive::dllexport]
pub fn GetExitCodeThread(ctx: &mut Context, hThread: HANDLE, lpExitCode: Ptr<u32>) -> bool {
    let code = match kernel32::lock().objects.get(hThread) {
        Some(Object::Thread(t)) => t.exit_code.unwrap_or(STILL_ACTIVE),
        _ => return false,
    };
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
        return TLS_OUT_OF_INDEXES;
    }
    state.tls_used |= 1 << index;
    index
}

/// Free a slot, clearing it in every thread (a later TlsAlloc of it reads 0 everywhere).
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
        Ptr::<TEB>::new(teb_addr)
            .aligned_mut(&mut ctx.memory)
            .TlsSlots[dwTlsIndex as usize] = 0;
    }
    true
}

#[win32_derive::dllexport]
pub fn TlsGetValue(ctx: &mut Context, dwTlsIndex: u32) -> u32 {
    if dwTlsIndex >= TLS_SLOTS {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    // Success clears the last error: 0 is a valid value, which callers tell apart this way.
    kernel32::set_last_error(0);
    teb(ctx).TlsSlots[dwTlsIndex as usize]
}

#[win32_derive::dllexport]
pub fn TlsSetValue(ctx: &mut Context, dwTlsIndex: u32, lpTlsValue: u32) -> bool {
    if dwTlsIndex >= TLS_SLOTS {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    teb_mut(ctx).TlsSlots[dwTlsIndex as usize] = lpTlsValue;
    true
}

#[win32_derive::dllexport]
pub fn SetThreadPriority(
    _ctx: &mut Context,
    _hThread: HANDLE,
    _nPriority: u32, /* THREAD_PRIORITY */
) -> bool {
    stub!(true)
}

#[win32_derive::dllexport]
pub fn GetThreadPriority(_ctx: &mut Context, _hThread: HANDLE) -> u32 {
    0 // THREAD_PRIORITY_NORMAL
}

/// A suspended thread (CREATE_SUSPENDED) starts when its count reaches 0. Returns the previous
/// count.
#[win32_derive::dllexport]
pub fn ResumeThread(_ctx: &mut Context, hThread: HANDLE) -> u32 {
    let prev = match kernel32::lock().objects.get_mut(hThread) {
        Some(Object::Thread(t)) => {
            let prev = t.suspend;
            t.suspend = prev.saturating_sub(1);
            prev
        }
        _ => return u32::MAX,
    };
    if prev == 1 {
        crate::gil::signal();
    }
    prev
}

/// Only a thread that hasn't started yet can be held back (its count goes up); one already
/// running isn't stopped (threads switch only where they block). Returns the previous count.
#[win32_derive::dllexport]
pub fn SuspendThread(ctx: &mut Context, hThread: HANDLE) -> u32 {
    match kernel32::lock().objects.get_mut(hThread) {
        Some(Object::Thread(t)) => {
            if t.id != ctx.thread_id && t.suspend == 0 {
                log::warn!("SuspendThread({hThread:?}): a running thread isn't stopped");
            }
            let prev = t.suspend;
            t.suspend += 1;
            prev
        }
        _ => u32::MAX,
    }
}
