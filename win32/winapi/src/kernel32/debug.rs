//! The debugger side of CreateProcess(DEBUG_PROCESS / DEBUG_ONLY_THIS_PROCESS): WaitForDebugEvent
//! and ContinueDebugEvent. A debugged child (another host process) reports no events of its own,
//! so each one gets the two events a debugger loop needs to start and to end:
//! CREATE_PROCESS_DEBUG_EVENT first, EXIT_PROCESS_DEBUG_EVENT once it has exited. Threads, DLL
//! loads, exceptions and OutputDebugString aren't reported, and the events go to any thread of
//! this process (on Windows, to the thread that started the child): reported through faked!.
// provenance-default: wine-informed (dlls/kernelbase/sync.c WaitForDebugEvent, dlls/kernelbase/debug.c ContinueDebugEvent, dlls/ntdll/process.c DbgUiConvertStateChangeStructure, server/debugger.c; DEBUG_EVENT is winbase.h ABI)

use runtime::Context;

use crate::kernel32::{self, Object, child, lock};

const CREATE_PROCESS_DEBUG_EVENT: u32 = 3;
const EXIT_PROCESS_DEBUG_EVENT: u32 = 5;
/// sizeof(DEBUG_EVENT), 32-bit: code, process and thread ids, then the union, whose largest
/// member is EXCEPTION_DEBUG_INFO (EXCEPTION_RECORD 80 bytes + dwFirstChance).
const DEBUG_EVENT_SIZE: usize = 12 + 84;
const DBG_CONTINUE: u32 = 0x0001_0002;
const DBG_REPLY_LATER: u32 = 0x4001_0001;
const DBG_EXCEPTION_HANDLED: u32 = 0x0001_0001;
const DBG_EXCEPTION_NOT_HANDLED: u32 = 0x8001_0001;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_SEM_TIMEOUT: u32 = 121;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    /// Started: CREATE_PROCESS_DEBUG_EVENT is next.
    Started,
    /// CREATE_PROCESS_DEBUG_EVENT reported: EXIT_PROCESS_DEBUG_EVENT once it exits.
    Running,
    /// EXIT_PROCESS_DEBUG_EVENT reported: ContinueDebugEvent ends the debugging.
    Exited,
}

struct Debuggee {
    state: std::sync::Arc<std::sync::Mutex<child::ChildState>>,
    pid: u32,
    tid: u32,
    image_base: u32,
    stage: Stage,
    /// The hProcess / hThread CREATE_PROCESS_DEBUG_INFO gave the debugger: the system's, closed
    /// when the debugger continues EXIT_PROCESS_DEBUG_EVENT (as on Windows).
    handles: Option<(u32, u32)>,
    /// A process handle of this module's own, which WaitForDebugEvent waits on: the guest
    /// never sees it, so its CloseHandle of hProcess (or a reuse of that handle value) doesn't
    /// touch the wait. Closed with the debuggee.
    wait: u32,
}

static DEBUGGEES: std::sync::Mutex<Vec<Debuggee>> = std::sync::Mutex::new(Vec::new());
/// Whether this process has a debug object (it started a debugged child): it outlives the
/// debuggees, so a wait with none left times out instead of failing.
static HAS_DEBUG_OBJECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn has_debug_object() -> bool {
    HAS_DEBUG_OBJECT.load(std::sync::atomic::Ordering::Relaxed)
}

fn debuggees() -> std::sync::MutexGuard<'static, Vec<Debuggee>> {
    DEBUGGEES.lock().unwrap_or_else(|e| e.into_inner())
}

/// CreateProcess with DEBUG_PROCESS / DEBUG_ONLY_THIS_PROCESS started child `pid` (first thread
/// `tid`, its exe's preferred base `image_base`): this process debugs it.
pub(crate) fn attach(
    state: std::sync::Arc<std::sync::Mutex<child::ChildState>>,
    pid: u32,
    tid: u32,
    image_base: u32,
) {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "debugging a child (DEBUG_PROCESS): only CREATE_PROCESS and EXIT_PROCESS debug events (no thread, DLL, exception or OutputDebugString events; hFile NULL), to any thread"
    );
    HAS_DEBUG_OBJECT.store(true, std::sync::atomic::Ordering::Relaxed);
    let wait = new_handle(&state, false);
    debuggees().push(Debuggee {
        wait,
        state,
        pid,
        tid,
        image_base,
        stage: Stage::Started,
        handles: None,
    });
}

/// A new handle of the debuggee's process (`thread` false) or first thread.
fn new_handle(state: &std::sync::Arc<std::sync::Mutex<child::ChildState>>, thread: bool) -> u32 {
    lock()
        .objects
        .add(Object::Process(child::Process {
            state: state.clone(),
            thread,
            refs: 1,
        }))
        .to_raw()
}

fn has_exited(state: &std::sync::Mutex<child::ChildState>) -> Option<u32> {
    state.lock().unwrap_or_else(|e| e.into_inner()).exit_code()
}

/// The next event, if one is ready: (code, pid, tid, the union's leading DWORDs).
fn next_event() -> Option<(u32, u32, u32, Vec<u32>)> {
    let mut list = debuggees();
    for d in list.iter_mut() {
        match d.stage {
            Stage::Started => {
                let hp = new_handle(&d.state, false);
                let ht = new_handle(&d.state, true);
                d.handles = Some((hp, ht));
                d.stage = Stage::Running;
                // hFile, hProcess, hThread, lpBaseOfImage, dwDebugInfoFileOffset,
                // nDebugInfoSize, lpThreadLocalBase, lpStartAddress, lpImageName, fUnicode
                let info = vec![0, hp, ht, d.image_base, 0, 0, 0, 0, 0, 0];
                return Some((CREATE_PROCESS_DEBUG_EVENT, d.pid, d.tid, info));
            }
            Stage::Running => {
                if let Some(code) = has_exited(&d.state) {
                    d.stage = Stage::Exited;
                    return Some((EXIT_PROCESS_DEBUG_EVENT, d.pid, d.tid, vec![code]));
                }
            }
            Stage::Exited => {}
        }
    }
    None
}

/// The internal process handles of the debuggees still running (for the wait): all of them,
/// so any one's exit ends it.
fn running_handles() -> Vec<crate::HANDLE> {
    debuggees()
        .iter()
        .filter(|d| d.stage == Stage::Running)
        .map(|d| crate::HANDLE::from_raw(d.wait))
        .collect()
}

/// WaitForDebugEvent: the next debug event of a child this process debugs, waiting up to
/// `dwMilliseconds`; FALSE with ERROR_SEM_TIMEOUT when none came, or ERROR_INVALID_HANDLE when
/// this process debugs nothing (no debug object: NtWaitForDebugEvent(NULL)).
// Wine: dlls/kernelbase/sync.c WaitForDebugEvent (STATUS_TIMEOUT -> ERROR_SEM_TIMEOUT),
// dlls/ntdll/process.c DbgUiWaitStateChange / DbgUiConvertStateChangeStructure
#[win32_derive::dllexport]
pub fn WaitForDebugEvent(ctx: &mut Context, lpDebugEvent: u32, dwMilliseconds: u32) -> bool {
    let start = host::host().time();
    loop {
        if let Some((code, pid, tid, info)) = next_event() {
            let mut out = Vec::with_capacity(DEBUG_EVENT_SIZE);
            for v in [code, pid, tid].into_iter().chain(info) {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.resize(DEBUG_EVENT_SIZE, 0);
            if !crate::guest::write_bytes(&mut ctx.memory, lpDebugEvent, &out) {
                crate::guest::bad_pointer("WaitForDebugEvent", lpDebugEvent);
                return false;
            }
            return true;
        }
        let left = if dwMilliseconds == u32::MAX {
            u32::MAX
        } else {
            let spent = host::host().time().wrapping_sub(start);
            dwMilliseconds.saturating_sub(spent)
        };
        let running = running_handles();
        if running.is_empty() {
            if !has_debug_object() {
                kernel32::set_last_error(ERROR_INVALID_HANDLE);
                return false;
            }
            // Nothing will come: the wait runs out (an INFINITE one would never return).
            if left == u32::MAX {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "WaitForDebugEvent(INFINITE) with no debuggee left: FALSE, ERROR_SEM_TIMEOUT at once instead of waiting forever"
                );
            } else {
                kernel32::wait_handles(ctx, &[], false, left);
            }
            kernel32::set_last_error(ERROR_SEM_TIMEOUT);
            return false;
        }
        // (MAXIMUM_WAIT_OBJECTS is 64: more debuggees than that wait on the first 64.)
        if running.len() > 64 {
            crate::faked::faked!(
                "kernel32",
                "WaitForDebugEvent: more than 64 debuggees running: the wait covers the first 64 (an INFINITE wait misses the others' exits)"
            );
        }
        let running = running.get(..running.len().min(64)).unwrap_or_default();
        match kernel32::wait_handles(ctx, running, false, left) {
            n if n.wrapping_sub(WAIT_OBJECT_0) < 64 => {}
            WAIT_TIMEOUT => {
                kernel32::set_last_error(ERROR_SEM_TIMEOUT);
                return false;
            }
            _ => return false,
        }
    }
}

/// ContinueDebugEvent: TRUE for a debuggee's (`dwProcessId`, `dwThreadId`); continuing
/// EXIT_PROCESS_DEBUG_EVENT ends its debugging and closes the handles the debugger was given.
// Wine: dlls/kernelbase/debug.c ContinueDebugEvent, server/debugger.c continue_debug_event
// (a status other than the four DBG_ ones: STATUS_INVALID_PARAMETER; no debug object:
// STATUS_INVALID_HANDLE; an unknown process or thread id: STATUS_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn ContinueDebugEvent(
    _ctx: &mut Context,
    dwProcessId: u32,
    dwThreadId: u32,
    dwContinueStatus: u32,
) -> bool {
    if ![
        DBG_CONTINUE,
        DBG_REPLY_LATER,
        DBG_EXCEPTION_HANDLED,
        DBG_EXCEPTION_NOT_HANDLED,
    ]
    .contains(&dwContinueStatus)
    {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !has_debug_object() {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let mut list = debuggees();
    let Some(i) = list
        .iter()
        .position(|d| d.pid == dwProcessId && d.tid == dwThreadId)
    else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if list.get(i).is_some_and(|d| d.stage == Stage::Exited) {
        let d = list.remove(i);
        drop(list);
        if let Some((hp, ht)) = d.handles {
            kernel32::close(crate::HANDLE::from_raw(hp));
            kernel32::close(crate::HANDLE::from_raw(ht));
        }
        kernel32::close(crate::HANDLE::from_raw(d.wait));
    }
    true
}

/// DebugActiveProcess: FALSE. This process itself is ERROR_ACCESS_DENIED, as Windows (Wine's
/// loader.c 3490-3492). Attaching a debugger to another running process isn't supported (its
/// debug events can't be seen from here): ERROR_NOT_SUPPORTED, logged (Windows attaches to a
/// process it can open; ERROR_NOT_SUPPORTED is its answer for a 64-bit debugger and a 32-bit
/// target, loader.c 4384).
// Wine: dlls/kernelbase/debug.c DebugActiveProcess (DbgUiConnectToDbg, OpenProcess,
// DbgUiDebugActiveProcess)
#[win32_derive::dllexport]
pub fn DebugActiveProcess(_ctx: &mut Context, dwProcessId: u32) -> bool {
    if dwProcessId == super::extra::current_process_id() {
        kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "DebugActiveProcess: attaching a debugger to a running process isn't supported (FALSE, ERROR_NOT_SUPPORTED)"
    );
    kernel32::set_last_error(50); // ERROR_NOT_SUPPORTED
    false
}
