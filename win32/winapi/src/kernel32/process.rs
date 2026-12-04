use runtime::Context;
use zerocopy::FromBytes;

use crate::{
    heap::Heap,
    kernel32::{self, HANDLE, lock, teb},
    stub,
};

#[win32_derive::dllexport]
pub fn ExitProcess(_ctx: &mut Context, uExitCode: u32) -> u32 {
    // Not a crash (the web build traps here): reported, so a run that ends is told apart.
    crate::crash::report_exit(uExitCode);
    std::process::exit(uExitCode as i32);
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
pub struct PEB {
    pub InheritedAddressSpace: u8,
    pub ReadImageFileExecOptions: u8,
    pub BeingDebugged: u8,
    pub SpareBool: u8,
    pub Mutant: u32,
    pub ImageBaseAddress: u32,
    pub LdrData: u32,
    /* 0x10 */
    pub ProcessParameters: u32,
    pub SubSystemData: u32,
    pub ProcessHeap: u32,
    // TODO: more fields
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
pub struct UNICODE_STRING {
    pub Length: u16,
    pub MaximumLength: u16,
    pub Buffer: u32,
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
struct CURDIR {
    DosPath: UNICODE_STRING,
    Handle: u32,
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
struct RTL_USER_PROCESS_PARAMETERS {
    AllocationSize: u32,
    Size: u32,
    Flags: u32,
    DebugFlags: u32,
    ConsoleHandle: u32,
    ConsoleFlags: u32,
    hStdInput: u32,
    hStdOutput: u32,
    hStdError: u32,
    CurrentDirectory: CURDIR,
    DllPath: UNICODE_STRING,
    ImagePathName: UNICODE_STRING,
    CommandLine: UNICODE_STRING,
}

#[derive(Default)]
pub struct CommandLine {
    pub command_line_8: u32,
    pub command_line_16: u32,
}

#[win32_derive::dllexport]
pub fn GetCommandLineA(_ctx: &mut Context) -> u32 {
    lock().command_line.command_line_8
}

fn align_to_4(x: usize) -> usize {
    (x + 4 - 1) & !(4 - 1)
}

impl kernel32::State {
    pub fn init_process(&mut self, ctx: &mut Context) {
        let process_data_addr = self.mappings.alloc("process data".into(), 0x1000);
        // Games of this era load whole asset archives into the process heap, so give it room:
        // half the guest memory, which is ours to spend, or the largest free range if that's
        // less (the modules may sit in the middle of a smaller guest memory), whose rest stays
        // for VirtualAlloc, stacks and other heaps.
        let largest_free = self.mappings.largest_free().map_or(0, |(_, size)| size);
        let heap_size = ((ctx.memory.bytes.len() / 2) as u32).min(largest_free & !0xfff);

        let origin = ctx.memory.as_ptr() as usize;
        let buf = &mut ctx.memory[process_data_addr..][..0x1000];

        // THESEUS_CMDLINE (see host::env_var), else the quoted exe path, as Windows starts it.
        let command_line = host::env_var("THESEUS_CMDLINE")
            .or_else(|| {
                crate::program::find_by_base(self.image_base).map(|m| format!("\"{}\"", m.path))
            })
            .unwrap_or_else(|| "TODO".into());
        let command_line = format!("{command_line}\0");
        let command_line = command_line.as_str();

        let len = align_to_4(command_line.len());
        let (command_line_16, buf) = buf.split_at_mut(len * 2);
        let (command_line_8, buf) = buf.split_at_mut(len);
        let command_line_16: &mut [u16] = <[u16]>::mut_from_bytes(command_line_16).unwrap();
        for (i, c) in command_line.bytes().enumerate() {
            command_line_8[i] = c;
            command_line_16[i] = c as u16;
        }
        self.command_line = CommandLine {
            command_line_8: (command_line_8.as_ptr() as usize - origin) as u32,
            command_line_16: (command_line_16.as_ptr() as usize - origin) as u32,
        };

        let env = "\0\0";
        let len = align_to_4(env.len() * 2);
        let (env, buf) = buf.split_at_mut(len);
        env.fill(0);
        self.environ.set((env.as_ptr() as usize - origin) as u32);

        let (params, buf) = RTL_USER_PROCESS_PARAMETERS::mut_from_prefix(buf).unwrap();
        params.hStdOutput = 0xF11E_0002;
        params.hStdError = 0xF11E_0003;

        let (peb, _buf) = PEB::mut_from_prefix(buf).unwrap();
        peb.ProcessParameters = (params as *const _ as usize - origin) as u32;

        let heap_addr = self.mappings.alloc_heap("process heap".into(), heap_size);
        let process_heap = Heap::new(heap_addr, heap_size);
        peb.ProcessHeap = process_heap.addr;
        self.process_heap = process_heap;

        let peb_addr = (peb as *const _ as usize - origin) as u32;
        self.init_thread(ctx, peb_addr);
    }
}

// MSDN: "A pseudo handle is a special constant, currently (HANDLE)-1, that is interpreted as the current process handle."
pub const CURRENT_PROCESS_HANDLE: HANDLE = -1i32 as u32;

#[win32_derive::dllexport]
pub fn GetCurrentProcess(_ctx: &mut Context) -> HANDLE {
    CURRENT_PROCESS_HANDLE
}

/// A duplicate is the same handle, counted once more: threads, events, mutexes and semaphores
/// live until it is closed as often as it was opened (other objects go at the first close).
/// Programs duplicate their thread handle to keep one past the call.
#[win32_derive::dllexport]
pub fn DuplicateHandle(
    ctx: &mut Context,
    _hSourceProcessHandle: u32,
    hSourceHandle: u32,
    _hTargetProcessHandle: u32,
    lpTargetHandle: u32,
    _dwDesiredAccess: u32,
    _bInheritHandle: bool,
    _dwOptions: u32,
) -> bool {
    if lpTargetHandle != 0 {
        ctx.memory.write::<u32>(lpTargetHandle, hSourceHandle);
    }
    // Both must be closed before the object goes.
    kernel32::add_ref(crate::HANDLE::from_raw(hSourceHandle));
    true
}

#[allow(unused)]
fn peb_mut<'a>(ctx: &'a mut Context) -> &'a mut PEB {
    let peb_addr = teb(ctx).Peb;
    let (peb, _) = PEB::mut_from_prefix(&mut ctx.memory[peb_addr..]).unwrap();
    peb
}

#[win32_derive::dllexport]
pub fn GetProcessHeap(_ctx: &mut Context) -> HANDLE {
    lock().process_heap.addr
}

#[win32_derive::dllexport]
pub fn TerminateProcess(_ctx: &mut Context, _hProcess: HANDLE, _uExitCode: u32) -> bool {
    todo!();
}

#[win32_derive::dllexport]
pub fn GetPriorityClass(_ctx: &mut Context, _hProcess: HANDLE) -> u32 {
    0x20 // NORMAL_PRIORITY_CLASS
}

#[win32_derive::dllexport]
pub fn SetPriorityClass(
    _ctx: &mut Context,
    _hProcess: HANDLE,
    _dwPriorityClass: u32, /* PROCESS_CREATION_FLAGS */
) -> bool {
    stub!(true)
}

/// Other programs (a web browser for a menu's link, a tool, a chat client): there are none, as
/// for ShellExecute. The program sees the file as missing.
#[win32_derive::dllexport]
pub fn CreateProcessA(
    ctx: &mut Context,
    lpApplicationName: u32,
    lpCommandLine: u32,
    _lpProcessAttributes: u32,
    _lpThreadAttributes: u32,
    _bInheritHandles: bool,
    _dwCreationFlags: u32,
    _lpEnvironment: u32,
    _lpCurrentDirectory: u32,
    _lpStartupInfo: u32,
    _lpProcessInformation: u32,
) -> bool {
    let s = |p: u32| {
        if p == 0 {
            String::new()
        } else {
            ctx.memory.read_str(p)
        }
    };
    log::warn!(
        "CreateProcess({:?}, {:?}): no other programs",
        s(lpApplicationName),
        s(lpCommandLine)
    );
    kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
    false
}

#[win32_derive::dllexport]
pub fn CreateProcessW(
    ctx: &mut Context,
    lpApplicationName: u32,
    lpCommandLine: u32,
    _lpProcessAttributes: u32,
    _lpThreadAttributes: u32,
    _bInheritHandles: bool,
    _dwCreationFlags: u32,
    _lpEnvironment: u32,
    _lpCurrentDirectory: u32,
    _lpStartupInfo: u32,
    _lpProcessInformation: u32,
) -> bool {
    let s = |p: u32| {
        if p == 0 {
            String::new()
        } else {
            ctx.memory.read_wstr(p).to_string_lossy()
        }
    };
    log::warn!(
        "CreateProcess({:?}, {:?}): no other programs",
        s(lpApplicationName),
        s(lpCommandLine)
    );
    kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
    false
}

/// No process was ever started (CreateProcess), so no handle is one.
#[win32_derive::dllexport]
pub fn GetExitCodeProcess(_ctx: &mut Context, _hProcess: u32, _lpExitCode: u32) -> bool {
    kernel32::set_last_error(ERROR_INVALID_HANDLE);
    false
}

/// Pipes connect to other programs' standard streams (CreateProcess): not supported.
#[win32_derive::dllexport]
pub fn CreatePipe(
    _ctx: &mut Context,
    _hReadPipe: u32,
    _hWritePipe: u32,
    _lpPipeAttributes: u32,
    _nSize: u32,
) -> bool {
    kernel32::set_last_error(ERROR_NOT_SUPPORTED);
    false
}

#[win32_derive::dllexport]
pub fn PeekNamedPipe(
    _ctx: &mut Context,
    _hNamedPipe: u32,
    _lpBuffer: u32,
    _nBufferSize: u32,
    _lpBytesRead: u32,
    _lpTotalBytesAvail: u32,
    _lpBytesLeftThisMessage: u32,
) -> bool {
    kernel32::set_last_error(ERROR_INVALID_HANDLE);
    false
}

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_SUPPORTED: u32 = 50;
