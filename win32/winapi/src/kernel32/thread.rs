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

impl kernel32::State {
    pub fn create_thread(
        &mut self,
        ctx: &mut Context,
        name: String,
        proc: impl FnOnce(&mut Context) + Send + 'static,
    ) {
        let handle = self.objects.add(Object::Thread);
        let mut cpu = runtime::CPU::default();
        cpu.long_mode = ctx.cpu.long_mode;
        let mut new_ctx = Context {
            cpu,
            thread_handle: handle.to_raw(),
            thread_id: self.next_thread_id,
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
        };
        self.next_thread_id += 1;
        self.init_thread(&mut new_ctx, teb(ctx).Peb);
        // Hosts without threads (the web) leave the thread unstarted. That suits threads that
        // wait for work that never comes, like an audio library's helper waiting for
        // messages.
        if let Err(err) = std::thread::Builder::new()
            .name(name.clone())
            .spawn(move || proc(&mut new_ctx))
        {
            log::warn!("{name} not started: {err}");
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
        if ctx.cpu.long_mode {
            self.init_thread64(ctx, peb_addr, stack_addr, stack_pointer);
        }
    }

    /// 64-bit code: a TEB at the x64 offsets, addressed through gs (gs:[0x30] is its own
    /// address), and the stack in rsp.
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
        ctx.cpu.regs.gs_base = teb as u64;
        ctx.cpu.regs.rsp = stack_hi as u64;
        ctx.cpu.regs.rbp = 0;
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
        let f = ctx.indirect32(lpStartAddress.addr);
        if ctx.cpu.long_mode {
            ctx.call_x64(f, &[lpParameter.addr as u64]);
        } else {
            ctx.call32_x86(f, vec![lpParameter.addr]);
        }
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
