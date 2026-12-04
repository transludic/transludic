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

/// Threads the host couldn't start (the web has no threads): their ids, so what is sent to them
/// (PostThreadMessage) isn't kept for a reader that never comes.
static UNSTARTED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Whether thread `id` was created but never started.
pub fn unstarted(id: u32) -> bool {
    UNSTARTED.lock().unwrap().contains(&id)
}

impl kernel32::State {
    pub fn create_thread(
        &mut self,
        ctx: &mut Context,
        name: String,
        proc: impl FnOnce(&mut Context) + Send + 'static,
    ) {
        let handle = self.objects.add(Object::Thread);
        #[allow(unused_mut)]
        let mut cpu = runtime::CPU::default();
        #[cfg(feature = "x64")]
        {
            cpu.long_mode = ctx.cpu.long_mode();
        }
        let mut new_ctx = Context::new(
            cpu,
            handle.to_raw(),
            self.next_thread_id,
            // See docstring on Memory about the unsafety of sharing memory in this way.
            ctx.memory.unsafe_clone(),
            ctx.blocks,
            ctx.funcs,
        );
        self.next_thread_id += 1;
        self.init_thread(&mut new_ctx, teb(ctx).Peb);
        // Hosts without threads (the web) leave the thread unstarted. That suits threads that
        // wait for work that never comes, like an audio library's helper waiting for
        // messages.
        // Threads take turns (crate::gil): the new one runs when the others block.
        crate::gil::thread_created();
        let thread_id = new_ctx.thread_id;
        if let Err(err) = std::thread::Builder::new()
            .name(name.clone())
            .spawn(move || {
                crate::gil::thread_body(|| {
                    crate::crash::set_context(&new_ctx);
                    proc(&mut new_ctx)
                })
            })
        {
            log::warn!("{name} not started: {err}");
            crate::gil::thread_failed();
            UNSTARTED.lock().unwrap().push(thread_id);
        }
    }

    // shared between the process initial thread and create_thread
    pub fn init_thread(&mut self, ctx: &mut Context, peb_addr: u32) {
        let teb_addr = self.mappings.alloc(
            format!("thread {} TEB", ctx.thread_id),
            std::mem::size_of::<TEB>() as u32,
        );
        let teb = Ptr::<TEB>::new(teb_addr).aligned_mut(&mut ctx.memory);
        teb.Peb = peb_addr;
        teb.Tib._Self = teb_addr;
        ctx.cpu.regs.fs_base = teb_addr;

        // MSVC's default reservation is 1 MB; UE1 recurses deeply and keeps large buffers on
        // the stack.
        let stack_size = 4 << 20;
        let stack_addr = self
            .mappings
            .alloc(format!("thread {} stack", ctx.thread_id), stack_size);
        let stack_pointer = stack_addr + stack_size;
        ctx.cpu.regs.esp = stack_pointer;
        ctx.cpu.regs.ebp = stack_pointer;
        #[cfg(feature = "x64")]
        if ctx.cpu.long_mode() {
            self.init_thread64(ctx, peb_addr, stack_addr, stack_pointer);
        }
    }

    /// 64-bit code: a TEB at the x64 offsets, addressed through gs (gs:[0x30] is its own
    /// address), and the stack in rsp.
    #[cfg(feature = "x64")]
    fn init_thread64(&mut self, ctx: &mut Context, peb_addr: u32, stack_lo: u32, stack_hi: u32) {
        const TEB64_SIZE: u32 = 0x2000;
        let teb = self
            .mappings
            .alloc(format!("thread {} TEB64", ctx.thread_id), TEB64_SIZE);
        let m = &mut ctx.memory;
        m.write::<u64>(teb + 0x08, stack_hi as u64); // StackBase
        m.write::<u64>(teb + 0x10, stack_lo as u64); // StackLimit
        m.write::<u64>(teb + 0x30, teb as u64); // Self
        m.write::<u64>(teb + 0x40, 1); // ClientId.UniqueProcess
        m.write::<u64>(teb + 0x48, ctx.thread_id as u64); // ClientId.UniqueThread
        // TODO: a PEB64 (this is the 32-bit layout's address).
        m.write::<u64>(teb + 0x60, peb_addr as u64); // ProcessEnvironmentBlock
        ctx.cpu64.regs.gs_base = teb as u64;
        ctx.cpu64.regs.rsp = stack_hi as u64;
        ctx.cpu64.regs.rbp = 0;
        self.alloc_static_tls(ctx);
    }

    /// The current thread's copies of the modules' static TLS, in the array at
    /// gs:[0x58] (ThreadLocalStoragePointer) that compiled `__thread` accesses index.
    #[cfg(feature = "x64")]
    fn alloc_static_tls(&mut self, ctx: &mut Context) {
        if self.static_tls.is_empty() {
            return;
        }
        let n = self.static_tls.len() as u32;
        let array = self.process_heap.alloc(&mut ctx.memory, 8 * n);
        for (i, t) in self.static_tls.iter().enumerate() {
            let len = t.end - t.start;
            let block = self.process_heap.alloc(&mut ctx.memory, len + t.zero_fill);
            let data = ctx.memory[t.start..][..len as usize].to_vec();
            ctx.memory[block..][..len as usize].copy_from_slice(&data);
            ctx.memory[block + len..][..t.zero_fill as usize].fill(0);
            ctx.memory.write::<u64>(array + 8 * i as u32, block as u64);
        }
        let teb = ctx.cpu64.regs.gs_base as u32;
        ctx.memory.write::<u64>(teb + 0x58, array as u64);
    }
}

/// A module's static TLS: its .tls directory (IMAGE_TLS_DIRECTORY64), absolute addresses.
#[cfg(feature = "x64")]
#[derive(Clone, Copy, Debug)]
pub struct TlsTemplate {
    pub start: u32,
    pub end: u32,
    pub zero_fill: u32,
    /// The null-terminated array of TLS callbacks, or 0.
    pub callbacks: u32,
    pub base: u32,
}

/// Set up the static TLS of the program's 64-bit modules (mapped at `bases`, headers
/// included): give each a TLS index (written to its _tls_index), and the current thread its
/// copies. Call once the first thread exists, before any module code runs.
#[cfg(feature = "x64")]
pub fn init_static_tls(ctx: &mut Context, bases: &[u32]) {
    let mut templates = vec![];
    for &base in bases {
        let m = &ctx.memory;
        let pe = base + m.read::<u32>(base + 0x3c);
        if m.read::<u32>(pe) != 0x4550 || m.read::<u16>(pe + 24) != 0x20b {
            continue; // not PE32+
        }
        let dir = pe + 24 + 112 + 9 * 8; // DataDirectory[IMAGE_DIRECTORY_ENTRY_TLS]
        let rva = m.read::<u32>(dir);
        if rva == 0 {
            continue;
        }
        let d = base + rva;
        let t = TlsTemplate {
            start: m.read::<u64>(d) as u32,
            end: m.read::<u64>(d + 8) as u32,
            zero_fill: m.read::<u32>(d + 32),
            callbacks: m.read::<u64>(d + 24) as u32,
            base,
        };
        let index_addr = m.read::<u64>(d + 16) as u32;
        if index_addr != 0 {
            ctx.memory.write::<u32>(index_addr, templates.len() as u32);
        }
        log::info!("static TLS of module {base:#x}: {t:x?}");
        templates.push(t);
    }
    let mut lock = kernel32::lock();
    lock.static_tls = templates;
    lock.alloc_static_tls(ctx);
}

/// Run the modules' TLS callbacks (reason: DLL_PROCESS_ATTACH 1, DLL_THREAD_ATTACH 2).
#[cfg(feature = "x64")]
pub fn run_tls_callbacks(ctx: &mut Context, reason: u32) {
    let templates = kernel32::lock().static_tls.clone();
    for t in templates {
        let mut p = t.callbacks;
        while p != 0 {
            let f = ctx.memory.read::<u64>(p) as u32;
            if f == 0 {
                break;
            }
            let cont = ctx.indirect32(f);
            ctx.call_guest(cont, &[t.base, reason, 0]);
            p += 8;
        }
    }
}

#[win32_derive::dllexport]
pub fn CreateThread(
    ctx: &mut Context,
    _lpThreadAttributes: Ptr<()>,
    _dwStackSize: u32,
    lpStartAddress: Ptr<()>,
    lpParameter: Ptr<()>,
    _dwCreationFlags: u32, /* THREAD_CREATION_FLAGS */
    lpThreadId: Ptr<u32>,
) -> HANDLE {
    let mut lock = kernel32::lock();
    let id = lock.next_thread_id;
    if lpThreadId.addr != 0 {
        lpThreadId.write(&mut ctx.memory, id).unwrap();
    }
    let name = format!("thread {}@{:x}", id, lpStartAddress.addr);
    lock.create_thread(ctx, name, move |ctx| {
        #[cfg(feature = "x64")]
        run_tls_callbacks(ctx, 2); // DLL_THREAD_ATTACH
        let f = ctx.indirect32(lpStartAddress.addr);
        ctx.call_guest(f, &[lpParameter.addr]);
    });
    HANDLE::from_raw(id)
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
pub fn TlsAlloc(_ctx: &mut Context) -> u32 {
    let mut state = kernel32::lock();
    let index = state.next_tls_index;
    state.next_tls_index += 1;
    index
}

#[win32_derive::dllexport]
pub fn TlsGetValue(ctx: &mut Context, dwTlsIndex: u32) -> u32 {
    teb(ctx).TlsSlots[dwTlsIndex as usize]
}

#[win32_derive::dllexport]
pub fn TlsSetValue(ctx: &mut Context, dwTlsIndex: u32, lpTlsValue: u32) -> bool {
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

/// Threads start as they're created (CreateThread doesn't keep CREATE_SUSPENDED), so none is
/// suspended: the previous suspend count is 0.
#[win32_derive::dllexport]
pub fn ResumeThread(_ctx: &mut Context, _hThread: u32) -> u32 {
    0
}
