// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// GetThreadSelectorEntry follows Wine's dlls/ntdll/unix/signal_i386.c; the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/ntdll/unix/signal_i386.c:
//   Copyright 1999 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;
use zerocopy::FromBytes;

use crate::{
    heap::Heap,
    kernel32::{self, HANDLE, Object, lock, teb},
};

/// Shared process termination path: flushes deferred delete-on-close files, reports the exit,
/// dumps d3dim counters, and exits the host process.
pub(crate) fn exit_process(code: u32) -> ! {
    super::file::flush_delete_on_close();
    // Not a crash (the web build traps here): reported, so a run that ends is told apart.
    crate::crash::report_exit(code);
    // Direct3D 3/5's upload and read-back counts (d3dim bridge), when it ran.
    crate::d3dim::bridge::log_counters();
    std::process::exit(code as i32);
}

// provenance: wine-informed dlls/kernel32/process.c ExitProcess (LGPL-2.1-or-later)
/// Wine: dlls/kernel32/process.c ExitProcess (the process ends with `uExitCode`; the logging
/// before it is ours).
#[win32_derive::dllexport]
pub fn ExitProcess(_ctx: &mut Context, uExitCode: u32) -> u32 {
    exit_process(uExitCode)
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

/// sizeof(PEB), 32-bit: 0x210 on XP, 0x250 from Vista on (the larger is kept clear).
const PEB_SIZE: u32 = 0x250;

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
    Environment: u32,
    // The STARTUPINFO fields (startinfo.rs; GetStartupInfoW reads them).
    dwX: u32,
    dwY: u32,
    dwXSize: u32,
    dwYSize: u32,
    dwXCountChars: u32,
    dwYCountChars: u32,
    dwFillAttribute: u32,
    dwFlags: u32,
    wShowWindow: u32,
    WindowTitle: UNICODE_STRING,
    Desktop: UNICODE_STRING,
    ShellInfo: UNICODE_STRING,
    RuntimeInfo: UNICODE_STRING,
}

// startinfo.rs reaches these from ConsoleHandle at their Windows offsets (Wine:
// include/winternl.h RTL_USER_PROCESS_PARAMETERS, 32-bit).
const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, ConsoleHandle) == 16);
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, hStdInput) == 24);
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, dwX) == 76);
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, wShowWindow) == 108);
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, WindowTitle) == 112);
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, Desktop) == 120);
    assert!(offset_of!(RTL_USER_PROCESS_PARAMETERS, RuntimeInfo) == 136);
};

/// Synthetic handle placed in PEB->ProcessParameters->CurrentDirectory.Handle with
/// FILE_TRAVERSE | SYNCHRONIZE access (kernel32 tests directory.c 466, 515).
const CWD_HANDLE_VALUE: u32 = 0xF11E_0010;
static CWD_HANDLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(crate) fn cwd_handle() -> u32 {
    CWD_HANDLE.load(std::sync::atomic::Ordering::Relaxed)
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
        // A child started suspended: what its parent allocated in it meanwhile, before anything
        // else takes the addresses (child_vm.rs).
        super::child_vm::apply_handover(ctx);
        // THESEUS_CMDLINE (see host::env_var), else the quoted exe path, as Windows starts it.
        let mut command_line = host::env_var("THESEUS_CMDLINE")
            .or_else(|| {
                crate::program::find_by_base(self.image_base).map(|m| format!("\"{}\"", m.path))
            })
            .unwrap_or_else(|| "TODO".into());
        // Windows: a command line is at most 32767 characters with its NUL (CreateProcess's
        // lpCommandLine limit, Microsoft docs); a longer one is cut (one byte per character here:
        // the copies below widen bytes).
        const MAX_CHARS: usize = 32766;
        if command_line.len() > MAX_CHARS {
            // (0 is always a boundary.)
            let n = (0..=MAX_CHARS)
                .rev()
                .find(|&i| command_line.is_char_boundary(i))
                .unwrap_or(0);
            log::warn!("command line of {} bytes cut to {n}", command_line.len());
            command_line.truncate(n);
        }
        let command_line = format!("{command_line}\0");
        let command_line = command_line.as_str();
        let len = align_to_4(command_line.len());

        // The command line (UTF-16 and ANSI), the environment, the process parameters and the
        // PEB, sized to hold them.
        let data_size = runtime::round_to_page(
            len.saturating_mul(3)
                .saturating_add(8)
                .saturating_add(size_of::<RTL_USER_PROCESS_PARAMETERS>())
                .saturating_add(size_of::<PEB>())
                .saturating_add(PEB_SIZE.saturating_add(super::ldr::LDR_DATA_SIZE) as usize)
                as u32,
        );
        let process_data_addr = kernel32::mappings().alloc("process data".into(), data_size);

        let origin = ctx.memory.as_ptr() as usize;
        // (Just mapped: always guest memory.)
        let Some(buf) =
            crate::guest::bytes_mut(&mut ctx.memory, process_data_addr, data_size as usize)
        else {
            log::error!("init_process: process data {process_data_addr:#x} isn't guest memory");
            return;
        };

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
        CWD_HANDLE.store(CWD_HANDLE_VALUE, std::sync::atomic::Ordering::Relaxed);
        params.CurrentDirectory.Handle = CWD_HANDLE_VALUE;
        // GetCommandLineW is the PEB's command line (kernelbase caches the pointer at start:
        // dlls/kernel32/tests/process.c 1166-1175).
        let chars = command_line.len().saturating_sub(1); // without the NUL
        params.CommandLine = UNICODE_STRING {
            Length: chars.saturating_mul(2) as u16,
            MaximumLength: command_line.len().saturating_mul(2) as u16, // with the NUL
            Buffer: self.command_line.command_line_16,
        };

        let (peb, _buf) = PEB::mut_from_prefix(buf).unwrap();
        peb.ProcessParameters = (params as *const _ as usize - origin) as u32;
        // PEB->LdrData past the whole of a Windows PEB (sized in above; ldr.rs): the fields
        // after ours stay zero, as before.
        let peb_at = (peb as *const PEB as usize).wrapping_sub(origin) as u32;
        let ldr_data = peb_at.wrapping_add(PEB_SIZE);
        let room = (PEB_SIZE as usize)
            .saturating_sub(size_of::<PEB>())
            .saturating_add(super::ldr::LDR_DATA_SIZE as usize);
        if _buf.len() >= room {
            peb.LdrData = ldr_data;
        }
        let has_ldr = peb.LdrData != 0;

        // Games of this era load whole asset archives into the process heap. It grows as they
        // do (heap.rs), in large segments to keep it mostly contiguous.
        let process_heap = Heap::create("process heap", 32 << 20, 16 << 20);
        peb.ProcessHeap = process_heap.addr;
        self.process_heap = process_heap;

        let peb_addr = (peb as *const _ as usize - origin) as u32;
        // PEB.NumberOfProcessors at offset 0x64 (32-bit Windows PEB; Wine include/winternl.h).
        ctx.memory.write::<u32>(
            peb_addr.wrapping_add(0x64),
            super::extra::NUMBER_OF_PROCESSORS,
        );
        if has_ldr && super::ldr::init(&mut ctx.memory, ldr_data) {
            self.ldr_data = ldr_data;
            self.list_exe(ctx);
        }
        super::session::seed_peb(&mut ctx.memory, peb_addr);
        #[cfg(feature = "x64")]
        if ctx.cpu.long_mode() {
            self.peb64 = super::peb64::create(
                ctx,
                &super::peb64::Process {
                    image_base: self.image_base,
                    heap: self.process_heap.addr,
                    command_line: self.command_line.command_line_16,
                    command_line_len: chars.saturating_mul(2) as u16,
                    environment: self.environ.get(),
                    path: crate::program::find_by_base(self.image_base)
                        .map_or(String::new(), |m| m.path.to_string()),
                },
            );
        }
        self.init_thread(ctx, peb_addr);
        // A child process answers its parent's requests from here on (xproc.rs).
        super::xproc::serve_parent(ctx);
    }
}

impl kernel32::State {
    /// The exe, first on PEB->LdrData's lists (as Windows lists it).
    fn list_exe(&mut self, ctx: &mut Context) {
        let Some(m) = crate::program::find_by_base(self.image_base) else {
            return;
        };
        let module = super::ldr::Module {
            base: m.base,
            size: m.size,
            entry_point: m.entry,
            path: m.path,
            dll: false,
        };
        super::ldr::add(&mut ctx.memory, &self.process_heap, self.ldr_data, &module);
    }
}

// MSDN: "A pseudo handle is a special constant, currently (HANDLE)-1, that is interpreted as the current process handle."
pub const CURRENT_PROCESS_HANDLE: HANDLE = -1i32 as u32;

// Wine: dlls/kernel32/process.c KERNEL32_GetCurrentProcess ((HANDLE)~0).
// Lock-free in parallel mode (nolock, issue 2011): a constant.
#[win32_derive::dllexport(nolock)]
pub fn GetCurrentProcess(_ctx: &mut Context) -> HANDLE {
    CURRENT_PROCESS_HANDLE
}

/// OpenProcess: the only process is the program (GetCurrentProcessId), opened as a handle of
/// its own with the access asked for (selfproc.rs; other processes aren't run here).
/// Another id is ERROR_INVALID_PARAMETER, as Wine's NtOpenProcess of an unknown id
/// (STATUS_INVALID_CID; tools/wineprobe/kernel32_push_missing.c).
// provenance: wine-informed dlls/kernelbase/process.c OpenProcess
// Wine: dlls/kernelbase/process.c OpenProcess
#[win32_derive::dllexport]
pub fn OpenProcess(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    bInheritHandle: bool,
    dwProcessId: u32,
) -> u32 {
    let _ = bInheritHandle;
    if dwProcessId != kernel32::GetCurrentProcessId(ctx) {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    // Wine: server/process.c DECL_HANDLER(open_process) (a new handle, the access mapped)
    super::selfproc::open(super::selfproc::map_access(dwDesiredAccess))
}

/// GetThreadContext: a handle that isn't a thread is ERROR_INVALID_HANDLE (Wine); another
/// thread's registers aren't kept where this could read them.
// provenance: wine-informed dlls/kernelbase/thread.c GetThreadContext
// Wine: dlls/kernelbase/thread.c GetThreadContext
#[win32_derive::dllexport]
pub fn GetThreadContext(ctx: &mut Context, hThread: HANDLE, lpContext: u32) -> bool {
    // A suspended child's first thread, before it runs: the registers it will start with.
    if let Some(ok) = super::child_context::suspended_get(&mut ctx.memory, hThread, lpContext) {
        return ok;
    }
    // NULL, or anything but a thread, is ERROR_INVALID_HANDLE (thread_id_of).
    if super::thread::thread_id_of(ctx, crate::HANDLE::from_raw(hThread)).is_none() {
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    crate::unimplemented_call!("kernel32!GetThreadContext", 0u32, hThread, lpContext) != 0
}

/// Encode an x86 8-byte `LDT_ENTRY` segment descriptor.
fn encode_ldt_entry(base: u32, limit: u32, seg_type: u8, gran: u8) -> [u8; 8] {
    let limit_low = (limit & 0xffff) as u16;
    let base_low = (base & 0xffff) as u16;
    let base_mid = ((base >> 16) & 0xff) as u8;
    // Flags1: Type (bits 0..5), Dpl=3 (bits 5..7), Pres=1 (bit 7)
    let flags1 = (seg_type & 0x1f) | (3 << 5) | (1 << 7);
    // Flags2: LimitHi (bits 0..4), Sys=0 (bit 4), Reserved_0=0 (bit 5), Default_Big=1 (bit 6), Granularity (bit 7)
    let flags2 = (((limit >> 16) & 0x0f) as u8) | (1 << 6) | ((gran & 1) << 7);
    let base_hi = ((base >> 24) & 0xff) as u8;
    let [ll0, ll1] = limit_low.to_le_bytes();
    let [bl0, bl1] = base_low.to_le_bytes();
    [ll0, ll1, bl0, bl1, base_mid, flags1, flags2, base_hi]
}

/// GetThreadSelectorEntry: fills an 8-byte `LDT_ENTRY` for the standard 32-bit Windows GDT
/// selectors (null, CS=0x1b, DS/ES/SS=0x23, FS=0x3b -> thread TEB).
// provenance: wine-port dlls/ntdll/unix/signal_i386.c get_thread_ldt_entry (LGPL-2.1-or-later)
// Wine: dlls/kernel32/thread.c GetThreadSelectorEntry (dlls/ntdll/unix/signal_i386.c get_thread_ldt_entry)
#[win32_derive::dllexport]
pub fn GetThreadSelectorEntry(
    ctx: &mut Context,
    hThread: HANDLE,
    dwSelector: u32,
    lpSelectorEntry: u32,
) -> bool {
    const ERROR_INVALID_HANDLE: u32 = 6;
    const ERROR_GEN_FAILURE: u32 = 31;
    const ERROR_NOACCESS: u32 = 998;
    if dwSelector >> 16 != 0 {
        kernel32::set_last_error(ERROR_GEN_FAILURE);
        return false;
    }
    let Some((_, teb_addr, _, _, _)) =
        super::thread::thread_basic_info(ctx, crate::HANDLE::from_raw(hThread))
    else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    // Only GDT selectors exist (TI bit 2 == 0).
    let entry = if dwSelector & 4 != 0 {
        kernel32::set_last_error(ERROR_GEN_FAILURE);
        return false;
    } else if dwSelector & !3 == 0 {
        [0u8; 8]
    } else if (dwSelector | 3) == 0x1b {
        encode_ldt_entry(0, 0x000f_ffff, 0x1a, 1)
    } else if (dwSelector | 3) == 0x23 {
        encode_ldt_entry(0, 0x000f_ffff, 0x12, 1)
    } else if (dwSelector | 3) == 0x3b {
        encode_ldt_entry(teb_addr, 0x0fff, 0x12, 0)
    } else {
        kernel32::set_last_error(ERROR_GEN_FAILURE);
        return false;
    };
    if lpSelectorEntry == 0 {
        kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    let Some(dst) = crate::guest::user_bytes_mut(&mut ctx.memory, lpSelectorEntry, 8) else {
        kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    };
    for (d, s) in dst.iter_mut().zip(entry.iter()) {
        *d = *s;
    }
    true
}

/// UTRegister/UTUnRegister and ThunkConnect32: Win95's 32-to-16-bit thunks, through Wine's
/// krnl386.exe16. There's no 16-bit code here, so the 16-bit DLL never loads: UTRegister fails
/// with LoadLibrary16's ERROR_FILE_NOT_FOUND (Wine 12, a missing DLL), UTUnRegister has
/// nothing to undo, and ThunkConnect32 reports failure (0).
// provenance: wine-informed dlls/krnl386.exe16/utthunk.c UTRegister
// Wine: dlls/krnl386.exe16/utthunk.c UTRegister
#[win32_derive::dllexport]
pub fn UTRegister(
    ctx: &mut Context,
    hModule: u32,
    lpsz16BITDLL: u32,
    lpszInitName: u32,
    lpszProcName: u32,
    ppfn32Thunk: u32,
    pfnUT32CallBack: u32,
    lpBuff: u32,
) -> bool {
    let _ = (
        hModule,
        lpszInitName,
        lpszProcName,
        ppfn32Thunk,
        pfnUT32CallBack,
        lpBuff,
    );
    let dll = if lpsz16BITDLL != 0 {
        ctx.memory.read_str(lpsz16BITDLL).to_string()
    } else {
        String::new()
    };
    log::warn!("UTRegister({dll:?}): no 16-bit DLLs");
    kernel32::set_last_error(2); // ERROR_FILE_NOT_FOUND
    false
}

// provenance: wine-informed dlls/krnl386.exe16/utthunk.c UTUnRegister
// Wine: dlls/krnl386.exe16/utthunk.c UTUnRegister
#[win32_derive::dllexport]
pub fn UTUnRegister(_ctx: &mut Context, _hModule: u32) {}

/// ThunkConnect32: the 32-bit half of a Win95 flat thunk (a thunk-compiler DLL such as Red
/// Alert's THIPX32.DLL, whose DllMain calls it) connecting to its 16-bit DLL. There is no 16-bit
/// code here, so the 16-bit side never loads; Windows 9x and Wine then return 0 and the DLL's
/// DllMain fails, which takes the program down with it (issue 1902: RA95.EXE imports
/// THIPX32.DLL). Here the connection succeeds without a 16-bit side instead (faked!): for a
/// 32-to-16 thunk ("LS01") the QT_Thunk and FT_Prolog relay stubs in its thunk data, which
/// Win9x/Wine point at the 16-bit targets, are written as `xor eax, eax; ret`, so every call
/// through the thunk returns 0 (the 16-bit function's AX: Red Alert's _IPX_Initialise then
/// reports no IPX). A 16-to-32 thunk ("SL01") has nothing to write. Bad magic: 0, as Wine.
// provenance: wine-informed dlls/krnl386.exe16/thunk.c ThunkConnect32
// Wine: dlls/krnl386.exe16/thunk.c ThunkConnect32 (magic "SL01"/"LS01", ERR + 0 otherwise;
// struct ThunkDataLS32 offsetQTThunk at 0x1C, offsetFTProlog at 0x20; _write_qtthunk,
// _write_ftprolog)
#[win32_derive::dllexport]
pub fn ThunkConnect32(
    ctx: &mut Context,
    TD: u32,
    thunkfun16: u32,
    module16: u32,
    module32: u32,
    hmod32: u32,
    dwReason: u32,
) -> u32 {
    let _ = (thunkfun16, hmod32);
    let name = |ctx: &Context, p: u32| {
        if p == 0 {
            String::new()
        } else {
            ctx.memory.read_str(p).to_string()
        }
    };
    let (m16, m32) = (name(ctx, module16), name(ctx, module32));
    let Some(magic) = crate::guest::bytes(&ctx.memory, TD, 4).map(|b| b.to_vec()) else {
        crate::guest::bad_pointer("ThunkConnect32", TD);
        return 0;
    };
    let ls = match magic.as_slice() {
        b"LS01" => true,
        b"SL01" => false,
        _ => {
            log::error!("ThunkConnect32({m32:?} -> {m16:?}): invalid magic {magic:02x?}");
            return 0;
        }
    };
    const DLL_PROCESS_ATTACH: u32 = 1;
    if dwReason != DLL_PROCESS_ATTACH {
        return 1;
    }
    crate::faked::faked!(
        "kernel32",
        "ThunkConnect32: no 16-bit side (16-bit DLLs don't load): connects anyway, calls through a 32-to-16 thunk return 0 (Win9x/Wine fail the connection)"
    );
    log::warn!("ThunkConnect32: {m32:?} -> {m16:?} connected without its 16-bit side");
    if ls {
        // xor eax, eax; ret
        const RETURN_0: [u8; 3] = [0x31, 0xc0, 0xc3];
        for field in [0x1c_u32, 0x20] {
            let offset = crate::guest::bytes(&ctx.memory, TD.wrapping_add(field), 4)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_le_bytes);
            // (A relay inside the thunk data's page: the thunk compiler places it right after
            // the structure.)
            match offset {
                Some(o) if (0x24..0x1000).contains(&o) => {
                    if !crate::guest::write_bytes(&mut ctx.memory, TD.wrapping_add(o), &RETURN_0) {
                        crate::guest::bad_pointer("ThunkConnect32", TD.wrapping_add(o));
                        return 0;
                    }
                }
                _ => {
                    log::error!("ThunkConnect32({m32:?}): relay offset {offset:x?} at +{field:#x}");
                    return 0;
                }
            }
        }
    }
    1
}

/// GetHandleInformation: TRUE for an open handle, its HANDLE_FLAG_* in *lpdwFlags when that
/// isn't NULL; a handle that names nothing is ERROR_INVALID_HANDLE. Handle flags aren't kept
/// here (no handle is inheritable or protected from closing, as NtQueryObject reports), so the
/// flags are 0, logged.
// provenance: wine-informed dlls/kernelbase/process.c GetHandleInformation
// Wine: dlls/kernelbase/process.c GetHandleInformation (NtQueryObject ObjectHandleFlagInformation)
#[win32_derive::dllexport]
pub fn GetHandleInformation(ctx: &mut Context, hObject: HANDLE, lpdwFlags: u32) -> bool {
    if !crate::ntdll::handle_is_open(ctx, crate::HANDLE::from_raw(hObject)) {
        kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    let flags = super::handleinfo::get_flags(hObject);
    if lpdwFlags != 0
        && !crate::guest::write_bytes(&mut ctx.memory, lpdwFlags, &flags.to_le_bytes())
    {
        crate::guest::bad_pointer("GetHandleInformation", lpdwFlags);
        return false;
    }
    true
}

/// A duplicate is the same handle, counted once more: threads, events, mutexes and semaphores
/// live until it is closed as often as it was opened (other objects go at the first close).
/// Programs duplicate their thread handle to keep one past the call.
// Wine: dlls/kernelbase/process.c DuplicateHandle
#[win32_derive::dllexport]
pub fn DuplicateHandle(
    ctx: &mut Context,
    _hSourceProcessHandle: u32,
    hSourceHandle: u32,
    _hTargetProcessHandle: u32,
    lpTargetHandle: u32,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    dwOptions: u32,
) -> bool {
    // Wine: dlls/kernelbase/process.c DuplicateHandle -> NtDuplicateObject: a source that isn't
    // a handle is ERROR_INVALID_HANDLE; DUPLICATE_CLOSE_SOURCE closes the source (issue 1077).
    // Handles here name their objects directly, so a duplicate is the same handle with one
    // more reference: closing one leaves the other open, for the objects that count references
    // (events, mutexes, semaphores, timers, threads, mappings). Files have one handle, which
    // the duplicate aliases: reported below. Searches aren't kernel handles: refused.
    const DUPLICATE_CLOSE_SOURCE: u32 = 1;
    const DUPLICATE_SAME_ACCESS: u32 = 2;
    const CURRENT_THREAD: u32 = 0xffff_fffe;
    // With its tag bits set, a handle duplicates as the handle without them.
    let src = if hSourceHandle & 3 != 0 {
        let tagged = crate::HANDLE::from_raw(hSourceHandle);
        lock().objects.slot(tagged).to_raw()
    } else {
        hSourceHandle
    };
    let (target, counted, added_in_lock) = if src == CURRENT_PROCESS_HANDLE {
        // Wine: server/handle.c dup_handle turns GetCurrentProcess() into a real process handle.
        if lpTargetHandle == 0 {
            return true;
        }
        let access = if dwOptions & DUPLICATE_SAME_ACCESS != 0 {
            super::selfproc::PROCESS_ALL_ACCESS
        } else {
            super::selfproc::map_access(dwDesiredAccess)
        };
        let dup = super::selfproc::open(access);
        if !crate::guest::write_handle(ctx, lpTargetHandle, dup) {
            super::selfproc::close(dup);
            crate::guest::bad_pointer("DuplicateHandle", lpTargetHandle);
            return false;
        }
        super::handleinfo::set_flags(dup, u32::from(_bInheritHandle));
        return true;
    } else if src == CURRENT_THREAD {
        // The current thread's own handle (Windows and Wine give a real one).
        (ctx.thread_handle, true, false)
    } else if (0xF11E_0001..=0xF11E_0003).contains(&src) {
        (src, false, false) // the standard handles: no object, always open
    } else if let Some(access) = super::selfproc::granted(src) {
        // OpenProcess of this process: a new handle, with the same or the requested access.
        // Wine: server/handle.c DECL_HANDLER(dup_handle) (DUPLICATE_SAME_ACCESS keeps it)
        let access = if dwOptions & DUPLICATE_SAME_ACCESS != 0 {
            access
        } else {
            super::selfproc::map_access(dwDesiredAccess)
        };
        let dup = super::selfproc::open(access);
        if lpTargetHandle != 0 && !crate::guest::write_handle(ctx, lpTargetHandle, dup) {
            super::selfproc::close(dup);
            crate::guest::bad_pointer("DuplicateHandle", lpTargetHandle);
            return false;
        }
        if dwOptions & DUPLICATE_CLOSE_SOURCE != 0 && super::handleinfo::get_flags(src) & 2 == 0 {
            super::selfproc::close(src);
            super::handleinfo::forget_flags(src);
        }
        super::handleinfo::set_flags(dup, u32::from(_bInheritHandle));
        return true;
    } else if let Some(dup) = if dwOptions & DUPLICATE_SAME_ACCESS == 0 {
        // A mutex, semaphore or timer: a handle with the requested access (issue 1654), one
        // more reference to the object.
        super::event::duplicate_with_access(crate::HANDLE::from_raw(src), dwDesiredAccess)
    } else {
        // An alias (OpenMutex & co. with less than all access): a new alias with the same
        // access, one more reference to the object.
        let mut k = lock();
        let h = crate::HANDLE::from_raw(src);
        let dup = k
            .objects
            .alias_access(h)
            .and_then(|access| k.objects.alias(h, access));
        if let Some(d) = dup {
            let resolved = k.objects.resolve(d);
            if let Some(refs) = k.objects.get_mut(resolved).and_then(Object::refs) {
                *refs += 1;
            }
        }
        drop(k);
        dup
    } {
        // DUPLICATE_CLOSE_SOURCE closes the source.
        if lpTargetHandle != 0 && !crate::guest::write_handle(ctx, lpTargetHandle, dup.to_raw()) {
            kernel32::close(dup);
            crate::guest::bad_pointer("DuplicateHandle", lpTargetHandle);
            return false;
        }
        if dwOptions & DUPLICATE_CLOSE_SOURCE != 0 && super::handleinfo::get_flags(src) & 2 == 0 {
            kernel32::close(crate::HANDLE::from_raw(src));
            super::handleinfo::forget_flags(src);
        }
        super::handleinfo::set_flags(dup.to_raw(), u32::from(_bInheritHandle));
        return true;
    } else {
        let mut k = lock();
        match k.objects.get_mut(crate::HANDLE::from_raw(src)) {
            // A FindFirstFile handle isn't a kernel object on Windows or Wine (kernelbase's is a
            // heap pointer FindNextFile checks for FIND_FIRST_MAGIC): NtDuplicateObject refuses
            // it, ERROR_INVALID_HANDLE (review of 4a2e02bb).
            None | Some(Object::FindHandle(_)) => {
                drop(k);
                kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
                return false;
            }
            Some(o) => {
                if dwOptions & DUPLICATE_SAME_ACCESS == 0 {
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "DuplicateHandle without DUPLICATE_SAME_ACCESS: a duplicate of an object other than a mutex, semaphore or waitable timer keeps all access, not dwDesiredAccess"
                    );
                }
                let is_counted = if let Some(refs) = o.refs() {
                    // A counted object (event, semaphore, thread...): the duplicate is the same
                    // handle value with one more reference (Windows gives a new one).
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "DuplicateHandle of an event, semaphore or thread: the duplicate has the source's value (each still needs its own CloseHandle)"
                    );
                    // Increment under the same `kernel32::State` lock so a concurrent
                    // `CloseHandle` cannot destroy the object between lookup and add_ref (H29).
                    if dwOptions & DUPLICATE_CLOSE_SOURCE == 0 {
                        *refs += 1;
                    }
                    true
                } else {
                    if src != CURRENT_PROCESS_HANDLE && !(0xF11E_0001..=0xF11E_0003).contains(&src)
                    {
                        crate::faked::faked!(
                            kind: "differs",
                            "kernel32",
                            "DuplicateHandle of a file handle: the duplicate has the source's value (each still needs its own CloseHandle)"
                        );
                        // Record the duplicate under the same `kernel32::State` lock that
                        // `CloseHandle` holds across `take_duplicate` + `close_deferred_with` (H29).
                        if dwOptions & DUPLICATE_CLOSE_SOURCE == 0 {
                            super::file::note_duplicate(src);
                        }
                    }
                    false
                };
                (src, is_counted, true)
            }
        }
    };
    if lpTargetHandle != 0 && !crate::guest::write_handle(ctx, lpTargetHandle, target) {
        if added_in_lock && dwOptions & DUPLICATE_CLOSE_SOURCE == 0 {
            if counted {
                kernel32::close(crate::HANDLE::from_raw(target));
            } else if src != CURRENT_PROCESS_HANDLE && !(0xF11E_0001..=0xF11E_0003).contains(&src) {
                super::file::take_duplicate(src);
            }
        }
        crate::guest::bad_pointer("DuplicateHandle", lpTargetHandle);
        return false;
    }
    if !added_in_lock && (dwOptions & DUPLICATE_CLOSE_SOURCE == 0 || src == CURRENT_THREAD) {
        kernel32::add_ref(crate::HANDLE::from_raw(target));
    }
    let keep_protect = if target == src {
        super::handleinfo::get_flags(target) & 2
    } else {
        0
    };
    super::handleinfo::set_flags(target, u32::from(_bInheritHandle) | keep_protect);
    true
}

#[allow(unused)]
fn peb_mut<'a>(ctx: &'a mut Context) -> &'a mut PEB {
    let peb_addr = teb(ctx).Peb;
    let (peb, _) = PEB::mut_from_prefix(&mut ctx.memory[peb_addr..]).unwrap();
    peb
}

/// The address of the PEB's ProcessParameters->ConsoleFlags (bit 0: Ctrl+C ignored), if this
/// 32-bit thread has a TEB and its PEB has parameters.
pub(super) fn console_flags_addr(ctx: &Context) -> Option<u32> {
    let fs = ctx.cpu.regs.fs_base;
    if fs == 0 || ctx.cpu.long_mode() {
        return None;
    }
    let peb = teb_of(ctx, fs)?;
    let params = ctx
        .memory
        .read::<u32>(peb.wrapping_add(std::mem::offset_of!(PEB, ProcessParameters) as u32));
    (params != 0).then(|| {
        params.wrapping_add(std::mem::offset_of!(RTL_USER_PROCESS_PARAMETERS, ConsoleFlags) as u32)
    })
}

/// The address of the PEB's ProcessParameters->ConsoleHandle (the console the process is attached
/// to, NULL without one), as console_flags_addr finds the parameters.
pub(super) fn console_handle_addr(ctx: &Context) -> Option<u32> {
    let flags = std::mem::offset_of!(RTL_USER_PROCESS_PARAMETERS, ConsoleFlags) as u32;
    let handle = std::mem::offset_of!(RTL_USER_PROCESS_PARAMETERS, ConsoleHandle) as u32;
    console_flags_addr(ctx).map(|at| at.wrapping_sub(flags).wrapping_add(handle))
}

/// TEB->Peb of the TEB at `fs` (NULL: None).
fn teb_of(ctx: &Context, fs: u32) -> Option<u32> {
    let peb = ctx.memory.read::<u32>(fs.wrapping_add(0x30));
    (peb != 0).then_some(peb)
}

// Wine: include/winbase.h GetProcessHeap (the PEB's ProcessHeap)
#[win32_derive::dllexport(nolock)]
pub fn GetProcessHeap(_ctx: &mut Context) -> HANDLE {
    lock().process_heap.addr
}

// Wine: dlls/kernelbase/process.c TerminateProcess (NULL: ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn TerminateProcess(ctx: &mut Context, hProcess: HANDLE, uExitCode: u32) -> bool {
    // The program's own process (the CRT's abort path, or the end of a fatal error box) exits
    // as ExitProcess does; there are no other processes to end.
    if super::selfproc::is_current(hProcess) {
        // Wine: server/process.c DECL_HANDLER(terminate_process) (PROCESS_TERMINATE)
        if !super::selfproc::allows(hProcess, super::selfproc::PROCESS_TERMINATE) {
            kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
            return false;
        }
        ExitProcess(ctx, uExitCode);
    }
    // A child process (child.rs) ends with uExitCode.
    if let Some(state) = super::child::child_of(hProcess, false) {
        state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .terminate(uExitCode);
        return true;
    }
    log::warn!("TerminateProcess({hProcess:?}): not a process");
    kernel32::set_last_error(ERROR_INVALID_HANDLE);
    false
}

#[win32_derive::dllexport]
pub fn GetPriorityClass(_ctx: &mut Context, hProcess: HANDLE) -> u32 {
    // Wine: dlls/kernelbase/process.c GetPriorityClass (NtQueryInformationProcess): the
    // class SetPriorityClass set, NORMAL_PRIORITY_CLASS at first; a handle that isn't a
    // process is ERROR_INVALID_HANDLE (the only process here is the program itself).
    if !super::selfproc::is_current(hProcess) {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    PRIORITY_CLASS.load(std::sync::atomic::Ordering::Relaxed)
}

static PRIORITY_CLASS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x20);

pub(super) fn current_priority_class() -> u32 {
    PRIORITY_CLASS.load(std::sync::atomic::Ordering::Relaxed)
}

/// SetPriorityClass. Wine: dlls/kernelbase/process.c SetPriorityClass: one of the six classes
/// (IDLE 0x40, BELOW_NORMAL 0x4000, NORMAL 0x20, ABOVE_NORMAL 0x8000, HIGH 0x80, REALTIME
/// 0x100), else ERROR_INVALID_PARAMETER; then the process handle's check. The class is
/// reported back; it changes no scheduling here (counted as faked).
#[win32_derive::dllexport]
pub fn SetPriorityClass(
    _ctx: &mut Context,
    hProcess: HANDLE,
    dwPriorityClass: u32, /* PROCESS_CREATION_FLAGS */
) -> bool {
    if !matches!(
        dwPriorityClass,
        0x40 | 0x4000 | 0x20 | 0x8000 | 0x80 | 0x100
    ) {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    if !super::selfproc::is_current(hProcess) {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    PRIORITY_CLASS.store(dwPriorityClass, std::sync::atomic::Ordering::Relaxed);
    super::thread::on_priority_class_changed();
    crate::faked::faked!(
        "kernel32",
        "SetPriorityClass: the class is kept and reported, the scheduling doesn't change"
    );
    true
}

/// CreateProcess: another program runs as a child process (child.rs), when the host can start
/// one (pe-interp); otherwise ERROR_FILE_NOT_FOUND, as for a missing program.
// Wine: dlls/kernelbase/process.c CreateProcessA (the strings converted, then CreateProcessW)
#[win32_derive::dllexport]
pub fn CreateProcessA(
    ctx: &mut Context,
    lpApplicationName: u32,
    lpCommandLine: u32,
    _lpProcessAttributes: u32,
    _lpThreadAttributes: u32,
    bInheritHandles: bool,
    dwCreationFlags: u32,
    lpEnvironment: u32,
    lpCurrentDirectory: u32,
    lpStartupInfo: u32,
    lpProcessInformation: u32,
) -> bool {
    let extended = super::attrlist::check_extended(ctx, dwCreationFlags, lpStartupInfo).err();
    let startup_info =
        super::startinfo::encode(ctx, lpStartupInfo, false, dwCreationFlags, bInheritHandles);
    let s = |p: u32| (p != 0).then(|| ctx.memory.read_str(p).to_string());
    let req = super::child::Request {
        application: s(lpApplicationName),
        command_line: s(lpCommandLine),
        current_directory: s(lpCurrentDirectory),
        environment: read_environment(ctx, lpEnvironment, dwCreationFlags),
        flags: dwCreationFlags,
        startf_usestdhandles: uses_std_handles(ctx, lpStartupInfo),
        startup_info,
        extended,
    };
    create_process(ctx, &req, lpProcessInformation)
}

// Wine: dlls/kernelbase/process.c CreateProcessW (CreateProcessInternalW)
#[win32_derive::dllexport]
pub fn CreateProcessW(
    ctx: &mut Context,
    lpApplicationName: u32,
    lpCommandLine: u32,
    _lpProcessAttributes: u32,
    _lpThreadAttributes: u32,
    bInheritHandles: bool,
    dwCreationFlags: u32,
    lpEnvironment: u32,
    lpCurrentDirectory: u32,
    lpStartupInfo: u32,
    lpProcessInformation: u32,
) -> bool {
    let extended = super::attrlist::check_extended(ctx, dwCreationFlags, lpStartupInfo).err();
    let startup_info =
        super::startinfo::encode(ctx, lpStartupInfo, true, dwCreationFlags, bInheritHandles);
    let s = |p: u32| (p != 0).then(|| ctx.memory.read_wstr(p).to_string_lossy());
    let req = super::child::Request {
        application: s(lpApplicationName),
        command_line: s(lpCommandLine),
        current_directory: s(lpCurrentDirectory),
        environment: read_environment(ctx, lpEnvironment, dwCreationFlags),
        flags: dwCreationFlags,
        startf_usestdhandles: uses_std_handles(ctx, lpStartupInfo),
        startup_info,
        extended,
    };
    create_process(ctx, &req, lpProcessInformation)
}

const CREATE_UNICODE_ENVIRONMENT: u32 = 0x400;
const STARTF_USESTDHANDLES: u32 = 0x100;

/// STARTUPINFO.dwFlags (offset 44; 60 in a 64-bit program) has STARTF_USESTDHANDLES.
fn uses_std_handles(ctx: &Context, startup: u32) -> bool {
    let at = if ctx.cpu.long_mode() { 60 } else { 44 };
    startup != 0 && ctx.memory.read::<u32>(startup.wrapping_add(at)) & STARTF_USESTDHANDLES != 0
}

/// lpEnvironment's variables: ANSI, or UTF-16 with CREATE_UNICODE_ENVIRONMENT, up to the empty
/// entry (at most 64K units read).
fn read_environment(ctx: &Context, block: u32, flags: u32) -> Option<Vec<(String, String)>> {
    if block == 0 {
        return None;
    }
    let wide = flags & CREATE_UNICODE_ENVIRONMENT != 0;
    let mut units = Vec::new();
    let mut prev = 1u16;
    for i in 0..0x1_0000u32 {
        let u = if wide {
            ctx.memory
                .read::<u16>(block.wrapping_add(i.wrapping_mul(2)))
        } else {
            super::nls::cp1252_to_unicode(ctx.memory.read::<u8>(block.wrapping_add(i)))
        };
        if u == 0 && prev == 0 {
            break;
        }
        units.push(u);
        prev = u;
    }
    Some(super::child::parse_environment(&units))
}

fn create_process(ctx: &mut Context, req: &super::child::Request, info: u32) -> bool {
    // PROCESS_INFORMATION: hProcess, hThread (HANDLEs), dwProcessId, dwThreadId (DWORDs).
    let handle = crate::guest::ptr_size(ctx);
    let ids = handle.wrapping_mul(2);
    // Wine: dlls/kernelbase/process.c CreateProcessInternalW zeroes PROCESS_INFORMATION up front.
    if info != 0 {
        let _ = crate::guest::fill(&mut ctx.memory, info, ids.wrapping_add(8) as usize, 0);
    }
    match super::child::create_process(req) {
        Ok(started) => {
            if info != 0 {
                let stored = crate::guest::write_handle(ctx, info, started.process)
                    && crate::guest::write_handle(ctx, info.wrapping_add(handle), started.thread);
                if stored {
                    ctx.memory.write::<u32>(info.wrapping_add(ids), started.pid);
                    ctx.memory
                        .write::<u32>(info.wrapping_add(ids).wrapping_add(4), started.tid);
                } else {
                    crate::guest::bad_pointer("CreateProcess", info);
                }
            }
            true
        }
        Err(code) => {
            log::warn!(
                "CreateProcess({:?}, {:?}): error {code}",
                req.application,
                req.command_line
            );
            kernel32::set_last_error(code);
            false
        }
    }
}

/// IsWow64Process: FALSE. The program runs as on 32-bit Windows (GetSystemInfo reports an x86
/// machine), not under WOW64; a handle that isn't a process (only this one exists) is
/// ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/process.c IsWow64Process (NtQueryInformationProcess
// ProcessWow64Information: 0 in a 32-bit prefix)
#[win32_derive::dllexport]
pub fn IsWow64Process(ctx: &mut Context, hProcess: HANDLE, Wow64Process: u32) -> bool {
    if !super::selfproc::is_current(hProcess) {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    if Wow64Process != 0 {
        ctx.memory.write::<u32>(Wow64Process, 0);
    }
    true
}

/// A child's exit code, or STILL_ACTIVE (259) while it runs, as for this process itself.
// Wine: dlls/kernelbase/process.c GetExitCodeProcess (NtQueryInformationProcess
// ProcessBasicInformation's ExitStatus)
#[win32_derive::dllexport]
pub fn GetExitCodeProcess(ctx: &mut Context, hProcess: u32, lpExitCode: u32) -> bool {
    let code = if super::selfproc::is_current(hProcess) {
        259 // STILL_ACTIVE
    } else if let Some(state) = super::child::child_of(hProcess, false) {
        super::child::exit_code_or_active(&state)
    } else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    if lpExitCode != 0 {
        ctx.memory.write::<u32>(lpExitCode, code);
    }
    true
}

const ERROR_INVALID_HANDLE: u32 = 6;

#[cfg(test)]
mod wow64_tests {
    use super::*;

    /// Wine's dlls/kernel32/tests and dinput's hid.c ask IsWow64Process about the current
    /// process: TRUE with FALSE stored (a 32-bit system); another handle fails.
    #[test]
    fn is_wow64_process() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<u32>(0x2000, 7);
        assert!(IsWow64Process(&mut ctx, CURRENT_PROCESS_HANDLE, 0x2000));
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
        assert!(!IsWow64Process(&mut ctx, 0x1234, 0x2000));
    }
}

/// GetProcessVersion: the subsystem version the program's PE header asks for, minor in the low
/// word and major in the high (0 and the current process's id are this process; there is no
/// other: 0 with ERROR_INVALID_PARAMETER, as OpenProcess of an unknown id fails).
// Wine: dlls/kernelbase/process.c GetProcessVersion (ProcessImageInformation's
// Major/MinorSubsystemVersion)
#[win32_derive::dllexport]
pub fn GetProcessVersion(ctx: &mut Context, ProcessId: u32) -> u32 {
    if ProcessId != 0 && ProcessId != super::GetCurrentProcessId(ctx) {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let read16 = |ctx: &Context, addr: u32| crate::Ptr::<u16>::new(addr).read(&ctx.memory);
    let version = (|| {
        let base = kernel32::lock().image_base;
        let e_lfanew = crate::guest::bytes(&ctx.memory, base.wrapping_add(0x3c), 4)?;
        let nt = base.wrapping_add(u32::from_le_bytes(e_lfanew.try_into().ok()?));
        // The optional header (after the 4-byte signature and 20-byte file header):
        // MajorSubsystemVersion at 0x30, MinorSubsystemVersion at 0x32.
        let opt = nt.wrapping_add(0x18);
        let major = read16(ctx, opt.wrapping_add(0x30))?;
        let minor = read16(ctx, opt.wrapping_add(0x32))?;
        Some(u32::from(major) << 16 | u32::from(minor))
    })();
    version.unwrap_or_else(|| {
        kernel32::set_last_error(87);
        0
    })
}
