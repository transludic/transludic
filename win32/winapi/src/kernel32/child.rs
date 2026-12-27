//! Child processes (issue 1459): CreateProcess runs another program as a second host process,
//! started by the spawner the host registers (pe-interp: itself, on the program's file). Its
//! process and thread handles are waitable (signalled when it exits), with its exit code.
//!
//! What a child shares with its parent here: the C: drive (the same host directory), the
//! guest environment, the console (the host's stdout and stderr; an in-memory console is copied
//! to the child, console_inherit.rs). Not shared: named objects
//! (events, mutexes, file mappings), windows and handles, which live in each process's own
//! kernel32 state (counted as faked when a child starts). With no spawner registered (the web
//! build, translated games), CreateProcess fails with ERROR_FILE_NOT_FOUND as before.
//!
//! CREATE_SUSPENDED: the host process isn't started until the first thread's suspend count
//! reaches 0 (ResumeThread); until then nothing of the program has run, as on Windows, and
//! TerminateProcess ends it without it ever running.

use crate::kernel32::{self, Object, lock};

/// How the host starts a program: a command that runs the PE file at `exe` (a host path), or
/// with None, the program this process runs (a test program re-running itself). None: it can't.
pub type Spawner = fn(exe: Option<&std::path::Path>) -> Option<std::process::Command>;

static SPAWNER: std::sync::OnceLock<Spawner> = std::sync::OnceLock::new();

/// Register the host's spawner (once; pe-interp before the program starts).
pub fn set_spawner(spawner: Spawner) {
    let _ = SPAWNER.set(spawner);
}

/// The host process id of this process's parent, when it is a child (THESEUS_PARENT_PID): a
/// child whose parent is gone exits (pe-interp's watchdog), so a harness that stops a test
/// program never leaves its children running.
pub const PARENT_PID_VAR: &str = "THESEUS_PARENT_PID";
/// This process's id as its parent reported it (PROCESS_INFORMATION.dwProcessId).
pub const PROCESS_ID_VAR: &str = "THESEUS_PROCESS_ID";
/// The parent's own process id (its GetCurrentProcessId), for the child's toolhelp
/// th32ParentProcessID (Wine: kernel32 tests process.c:1258).
pub const PARENT_PROCESS_ID_VAR: &str = "THESEUS_PARENT_PROCESS_ID";

/// The id of the process that started this one (PARENT_PROCESS_ID_VAR), 0 for the first.
pub(crate) fn parent_process_id() -> u32 {
    host::env_var(PARENT_PROCESS_ID_VAR)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// A child's state, shared by its process and thread handles.
pub struct ChildState {
    child: Option<std::process::Child>,
    /// A CREATE_SUSPENDED child not yet resumed: the command that starts it.
    pending: Option<std::process::Command>,
    /// Its exe's image and PEB until it starts (child_image.rs), built from `exe` at the first
    /// query (None before, or for a file that isn't a PE image, or a child re-running this
    /// program); `image_built` once that was tried.
    image: Option<super::child_image::ChildImage>,
    exe: Option<std::path::PathBuf>,
    image_built: bool,
    /// Its private allocations until it starts (child_vm.rs): handed to it then.
    vm: super::child_vm::Ledger,
    /// The id CreateProcess reported (dwProcessId).
    pub pid: u32,
    pub tid: u32,
    exit: Option<u32>,
    /// Its first thread's suspend count (SuspendThread/ResumeThread on the thread handle).
    suspend: u32,
}

/// MAXIMUM_SUSPEND_COUNT (winnt.h).
pub(super) const MAXIMUM_SUSPEND_COUNT: u32 = 127;

impl ChildState {
    /// SuspendThread on the child's thread handle: the previous count, or the Win32 error. The
    /// count is kept and reported; the child (another host process) keeps running.
    // Wine: server/thread.c suspend_thread (STATUS_SUSPEND_COUNT_EXCEEDED at MAXIMUM_SUSPEND_COUNT,
    // ERROR_SIGNAL_REFUSED; an ended thread STATUS_ACCESS_DENIED)
    pub(crate) fn suspend_thread(&mut self) -> Result<u32, u32> {
        if self.exit_code().is_some() {
            return Err(5); // ERROR_ACCESS_DENIED
        }
        let prev = self.suspend;
        if prev >= MAXIMUM_SUSPEND_COUNT {
            return Err(156); // ERROR_SIGNAL_REFUSED
        }
        self.suspend = prev.saturating_add(1);
        if self.pending.is_none() {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "SuspendThread on a child process's thread: the count is kept, the child keeps running"
            );
        }
        Ok(prev)
    }

    /// ResumeThread on the child's thread handle: the previous count (0 stays 0).
    // Wine: server/thread.c resume_thread
    pub(crate) fn resume_thread(&mut self) -> u32 {
        let prev = self.suspend;
        self.suspend = prev.saturating_sub(1);
        if prev == 1 {
            self.start();
        }
        prev
    }

    /// A suspended child's image, built from its exe at the first query, not at every
    /// CreateProcess (the whole exe is read).
    fn ensure_image(&mut self) {
        if self.image_built {
            return;
        }
        self.image_built = true;
        self.image = self
            .exe
            .as_deref()
            .and_then(|p| host::fs::read(p).ok())
            .and_then(|d| super::child_image::ChildImage::new(&d));
        if self.image.is_none() {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "A CREATE_SUSPENDED child of this program itself, or of a file that isn't a 32-bit PE image (or whose SizeOfImage passes the user address space): VirtualQueryEx/ReadProcessMemory see no image of it"
            );
        }
    }

    /// What a suspended child's address space holds besides its allocations: its image (unless
    /// unmapped) and its PEB.
    fn busy(&mut self) -> super::child_vm::Busy {
        self.ensure_image();
        super::child_vm::Busy {
            peb: Some((
                super::child_image::PEB,
                super::child_image::PEB.saturating_add(0x1000),
            )),
            image: self.image.as_ref().and_then(|i| i.range()),
        }
    }

    /// NtAllocateVirtualMemory in this child while it is suspended and not yet started (in
    /// the parent's model of it, child_vm.rs); STATUS_PROCESS_IS_TERMINATING once it has
    /// ended; None once it has started.
    pub(crate) fn suspended_alloc(
        &mut self,
        base: u32,
        size: u32,
        ty: u32,
        prot: u32,
        zero_bits: u32,
    ) -> Option<[u32; 3]> {
        if self.pending.is_none() {
            return self.ended(base, size);
        }
        let busy = self.busy();
        Some(self.vm.alloc(&busy, base, size, ty, prot, zero_bits))
    }

    /// NtFreeVirtualMemory in this child while it is suspended and not yet started;
    /// STATUS_PROCESS_IS_TERMINATING once it has ended; None once it has started.
    pub(crate) fn suspended_free(&mut self, addr: u32, size: u32, ty: u32) -> Option<[u32; 3]> {
        if self.pending.is_none() {
            return self.ended(addr, size);
        }
        let at = u64::from(addr & !0xfff);
        let in_busy = self.busy().holds(at, at.saturating_add(1));
        Some(self.vm.free(in_busy, addr, size, ty))
    }

    /// For a request into a child that isn't suspended: STATUS_PROCESS_IS_TERMINATING if it
    /// has ended (a TerminateProcess since the handle was checked, Wine server queue_apc), None
    /// if it runs (asked over its channel).
    fn ended(&mut self, a: u32, b: u32) -> Option<[u32; 3]> {
        const STATUS_PROCESS_IS_TERMINATING: u32 = 0xc000_010a;
        self.exit_code()
            .map(|_| [STATUS_PROCESS_IS_TERMINATING, a, b])
    }

    /// Start a CREATE_SUSPENDED child (its count reached 0). A host that can't start it ends it
    /// with exit code 1 (on Windows CreateProcess would have failed instead).
    fn start(&mut self) {
        let Some(mut cmd) = self.pending.take() else {
            return;
        };
        if self.image.as_ref().is_some_and(|i| i.is_unmapped()) {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "ResumeThread of a child whose image NtUnmapViewOfSection unmapped: it runs its exe as mapped from the file (Windows: the thread faults at its entry point)"
            );
        }
        self.image = None;
        let handover = std::mem::take(&mut self.vm).handover();
        match spawn_linked(&mut cmd, self.pid, handover) {
            Ok(child) => {
                log::info!(
                    "ResumeThread: child process {:#x} started, host pid {}",
                    self.pid,
                    child.id()
                );
                self.child = Some(child);
            }
            Err(e) => {
                // ResumeThread itself succeeds (the previous count); the child has ended.
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "ResumeThread of a CREATE_SUSPENDED child the host can't start: ResumeThread succeeds and the child ends at once with exit code 1 (Windows: CreateProcess would have failed)"
                );
                log::error!(
                    "ResumeThread: child process {:#x} can't start: {e}",
                    self.pid
                );
                self.exit = Some(1);
            }
        }
    }

    /// Its exit code once it has exited, else None (STILL_ACTIVE).
    pub fn exit_code(&mut self) -> Option<u32> {
        if self.exit.is_none()
            && let Some(child) = self.child.as_mut()
        {
            match child.try_wait() {
                Ok(Some(status)) => {
                    // A host signal (no exit code): as a process TerminateProcess ended with 1.
                    self.exit = Some(status.code().map_or(1, |c| c as u32));
                    self.child = None;
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("child process {}: {e}", self.pid);
                    self.exit = Some(1);
                    self.child = None;
                }
            }
        }
        self.exit
    }

    /// TerminateProcess: it ends with `code` (one that has already exited keeps its own).
    pub fn terminate(&mut self, code: u32) {
        if self.exit_code().is_some() {
            return;
        }
        // Never started (CREATE_SUSPENDED): it ends without running.
        self.pending = None;
        self.image = None;
        self.vm = Default::default();
        if let Some(mut child) = self.child.take() {
            // Our own child, through its handle.
            if let Err(e) = child.kill() {
                log::warn!("TerminateProcess({}): {e}", self.pid);
            }
            let _ = child.wait();
        }
        self.exit = Some(code);
    }
}

/// A process or its first thread's handle.
pub struct Process {
    pub state: std::sync::Arc<std::sync::Mutex<ChildState>>,
    pub thread: bool,
    pub(super) refs: u32,
}

impl Process {
    pub fn exit_code(&self) -> Option<u32> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .exit_code()
    }
}

/// The child state behind process handle `h` (a thread handle of a child isn't one).
pub(crate) fn child_of(
    h: u32,
    thread: bool,
) -> Option<std::sync::Arc<std::sync::Mutex<ChildState>>> {
    match lock().objects.get(crate::HANDLE::from_raw(h)) {
        Some(Object::Process(p)) if p.thread == thread => Some(p.state.clone()),
        _ => None,
    }
}

/// The program `cmdline` (lpApplicationName NULL) names: its first word, or the quoted text;
/// unquoted, a longer run of words that names an existing file wins, as on Windows ("C:\Program
/// Files\x.exe" without quotes).
// Wine: dlls/kernelbase/process.c get_file_name (the search for the module name)
pub(crate) fn app_name(cmdline: &str, exists: &dyn Fn(&str) -> bool) -> String {
    let s = cmdline.trim_start_matches([' ', '\t']);
    if let Some(rest) = s.strip_prefix('"') {
        return rest.split('"').next().unwrap_or_default().to_string();
    }
    let mut ends: Vec<usize> = s.match_indices([' ', '\t']).map(|(i, _)| i).collect();
    ends.push(s.len());
    for &end in &ends {
        let name = s.get(..end).unwrap_or(s);
        if exists(name) {
            return name.to_string();
        }
    }
    let first = ends.first().copied().unwrap_or(s.len());
    s.get(..first).unwrap_or(s).to_string()
}

/// `name` with ".exe" when its file part has no extension (Windows' rule for programs).
fn with_exe(name: &str) -> String {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    if file.contains('.') {
        name.to_string()
    } else {
        format!("{name}.exe")
    }
}

/// Where program `name` is, as a guest path: a name with a directory is that path; a bare
/// name is looked for in the application's directory, the current directory, the system and
/// Windows directories, as on Windows (PATH isn't searched).
// Wine: dlls/kernelbase/process.c get_file_name, SearchPathW's order for executables
pub(crate) fn find_program(name: &str, exists: &dyn Fn(&str) -> bool) -> Option<String> {
    let name = with_exe(name);
    if name.contains(['\\', '/', ':']) {
        let full = super::extra::full_path(&name);
        return exists(&full).then_some(full);
    }
    let app_dir = super::dll::module_path(0)
        .and_then(|p| p.rfind('\\').and_then(|i| p.get(..i).map(str::to_string)));
    let dirs = [
        app_dir,
        Some(super::cwd::current_dir_win()),
        Some(super::wide::SYSTEM_DIR.to_string()),
        Some(super::wide::WINDOWS_DIR.to_string()),
    ];
    dirs.into_iter().flatten().find_map(|d| {
        let p = format!("{}\\{name}", d.trim_end_matches('\\'));
        exists(&p).then_some(p)
    })
}

fn guest_file_exists(guest: &str) -> bool {
    let p = super::file::resolve_path(guest);
    host::fs::exists(&p) && !host::fs::is_dir(&p)
}

/// Whether guest program path or name `name` is this process's own program (the exe's module
/// path, or just its file name: the exe needn't be on the C: drive, e.g. a test program run
/// from the build cache).
fn is_own_program(name: &str) -> bool {
    let Some(own) = super::dll::module_path(0) else {
        return false;
    };
    let file = |p: &str| {
        p.rsplit(['\\', '/'])
            .next()
            .unwrap_or(p)
            .to_ascii_lowercase()
    };
    let full = super::extra::full_path(&with_exe(name));
    full.eq_ignore_ascii_case(&own) || file(&with_exe(name)) == file(&own)
}

/// What a CreateProcess call asks for (the strings already read from guest memory).
pub(crate) struct Request {
    pub application: Option<String>,
    pub command_line: Option<String>,
    pub current_directory: Option<String>,
    /// lpEnvironment's variables, when given.
    pub environment: Option<Vec<(String, String)>>,
    pub flags: u32,
    pub startf_usestdhandles: bool,
    /// The child's startup information (startinfo.rs VAR).
    pub startup_info: String,
    /// The error STARTUPINFOEX's attribute list fails the call with (attrlist::check_extended),
    /// reported once the image is found.
    pub extended: Option<u32>,
}

pub(crate) struct Started {
    pub process: u32,
    pub thread: u32,
    pub pid: u32,
    pub tid: u32,
}

const DEBUG_PROCESS: u32 = 0x1;
const DEBUG_ONLY_THIS_PROCESS: u32 = 0x2;
const CREATE_SUSPENDED: u32 = 0x4;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_DIRECTORY: u32 = 267;

/// CreateProcess: start the child, or the Windows error it fails with.
// Wine: dlls/kernelbase/process.c CreateProcessInternalW
pub(crate) fn create_process(req: &Request) -> Result<Started, u32> {
    // Wine: kernel32 tests process.c 1067-1120: NULL/empty/leading-whitespace/blank-quoted
    // command line without lpApplicationName is ERROR_INVALID_PARAMETER; empty lpApplicationName
    // is ERROR_PATH_NOT_FOUND. Checked before spawner lookup so callers always see the right error.
    match (&req.application, &req.command_line) {
        (None, None) => return Err(ERROR_INVALID_PARAMETER),
        (None, Some(cmd)) => {
            if cmd.is_empty() || cmd.starts_with([' ', '\t']) {
                return Err(ERROR_INVALID_PARAMETER);
            }
            if let Some(rest) = cmd.strip_prefix('"')
                && rest
                    .split('"')
                    .next()
                    .unwrap_or("")
                    .trim_matches(' ')
                    .is_empty()
            {
                return Err(ERROR_INVALID_PARAMETER);
            }
        }
        (Some(app), _) if app.is_empty() => return Err(ERROR_PATH_NOT_FOUND),
        _ => {}
    }
    // (Child ids count from this process's own.)
    let _ = super::extra::current_process_id();
    let Some(spawner) = SPAWNER.get() else {
        crate::faked::faked!(
            "kernel32",
            "CreateProcess: this host runs no other programs; ERROR_FILE_NOT_FOUND"
        );
        return Err(ERROR_FILE_NOT_FOUND);
    };
    let command_line = req
        .command_line
        .clone()
        .or_else(|| req.application.clone())
        .unwrap_or_default();
    let name = match &req.application {
        Some(a) => a.clone(),
        None => app_name(&command_line, &|n| {
            find_program(n, &guest_file_exists).is_some() || is_own_program(n)
        }),
    };
    if name.is_empty() {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    // A file found is run (pe-interp loads any exe); else the program's own name re-runs it.
    let host_exe = match find_program(&name, &guest_file_exists) {
        Some(p) => Some(super::file::resolve_path(&p)),
        None if is_own_program(&name) => None,
        None => return Err(ERROR_FILE_NOT_FOUND),
    };
    let cwd = match &req.current_directory {
        Some(d) => {
            let full = super::extra::full_path(d);
            if !host::fs::is_dir(&super::file::resolve_real(&full)) {
                return Err(ERROR_DIRECTORY);
            }
            full
        }
        None => super::cwd::current_dir_win(),
    };
    // Wine: dlls/kernelbase/process.c CreateProcessInternalW looks the image up and checks
    // the current directory before create_nt_process opens the parent attribute's process.
    if let Some(code) = req.extended {
        return Err(code);
    }
    let Some(mut cmd) = spawner(host_exe.as_deref()) else {
        return Err(ERROR_FILE_NOT_FOUND);
    };
    cmd.current_dir(super::file::initial_cwd())
        .env("THESEUS_CMDLINE", &command_line)
        .env("THESEUS_CWD", &cwd)
        .env(PARENT_PID_VAR, std::process::id().to_string())
        .env(
            PARENT_PROCESS_ID_VAR,
            super::extra::current_process_id().to_string(),
        )
        .stdin(std::process::Stdio::null());
    pass_environment(&mut cmd, req.environment.as_deref());
    // The console it attaches to: a copy of this one (console_inherit.rs), never this process's
    // own from its parent.
    for name in envvar::names(super::console_inherit::VAR)
        .into_iter()
        .flatten()
    {
        cmd.env_remove(name);
    }
    if let Some(v) = super::console_inherit::for_child(req.flags) {
        cmd.env(super::console_inherit::VAR, v);
    }
    cmd.env(super::startinfo::VAR, &req.startup_info);
    if req.flags & (DEBUG_PROCESS | DEBUG_ONLY_THIS_PROCESS) != 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess DEBUG_PROCESS / DEBUG_ONLY_THIS_PROCESS: the child doesn't know it is debugged (IsDebuggerPresent FALSE, no breakpoint); WaitForDebugEvent reports its start and exit only"
        );
    }
    if req.startf_usestdhandles {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess STARTF_USESTDHANDLES: the child's standard handles are the host's stdin (none), stdout and stderr, not the parent's handles"
        );
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "CreateProcess: a child shares no named objects, windows or handles with its parent (only the C: drive, environment and console)"
    );
    let pid = NEXT_ID.fetch_add(8, std::sync::atomic::Ordering::Relaxed);
    cmd.env(PROCESS_ID_VAR, pid.to_string());
    // CREATE_SUSPENDED: started by the ResumeThread that brings its count to 0.
    // Wine: dlls/kernelbase/process.c CreateProcessInternalW (NtResumeThread only without
    // CREATE_SUSPENDED)
    let (child, pending) = if req.flags & CREATE_SUSPENDED != 0 {
        log::info!("CreateProcess({command_line:?}): process id {pid:#x}, suspended");
        (None, Some(cmd))
    } else {
        let child = spawn_linked(&mut cmd, pid, None).map_err(|e| {
            log::warn!("CreateProcess({command_line:?}): {e}");
            ERROR_FILE_NOT_FOUND
        })?;
        log::info!(
            "CreateProcess({command_line:?}): host pid {}, process id {pid:#x}",
            child.id()
        );
        (Some(child), None)
    };
    // A suspended child's image is built from this file at its first query (child_image.rs).
    let exe = if pending.is_some() {
        host_exe.clone()
    } else {
        None
    };
    let state = std::sync::Arc::new(std::sync::Mutex::new(ChildState {
        child,
        pending,
        image: None,
        exe,
        image_built: false,
        vm: Default::default(),
        pid,
        tid: pid.wrapping_add(4),
        exit: None,
        // CREATE_SUSPENDED: the first thread starts at count 1 (the first ResumeThread gives 1).
        // Wine: dlls/kernelbase/process.c CreateProcessInternalW (the first thread is made suspended
        // and resumed only without CREATE_SUSPENDED)
        suspend: u32::from(req.flags & CREATE_SUSPENDED != 0),
    }));
    if req.flags & (DEBUG_PROCESS | DEBUG_ONLY_THIS_PROCESS) != 0 {
        // Its exe's preferred base (lpBaseOfImage); a re-run of this program: this one's.
        let base = match &host_exe {
            Some(p) => host::fs::read(p)
                .ok()
                .and_then(|d| super::image_file::image_base_of(&d)),
            None => Some(lock().image_base),
        };
        super::debug::attach(state.clone(), pid, pid.wrapping_add(4), base.unwrap_or(0));
    }
    let mut k = lock();
    let process = k.objects.add(Object::Process(Process {
        state: state.clone(),
        thread: false,
        refs: 1,
    }));
    let thread = k.objects.add(Object::Process(Process {
        state,
        thread: true,
        refs: 1,
    }));
    Ok(Started {
        process: process.to_raw(),
        thread: thread.to_raw(),
        pid,
        tid: pid.wrapping_add(4),
    })
}

/// Child process ids (this process is 0x100, GetCurrentProcessId): distinct per child, as
/// multiples of 4 like Windows' ids. A child's own children count from its own base.
static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The first id for this process's children: above its own.
pub(crate) fn init_ids(own: u32) {
    let _ = NEXT_ID.compare_exchange(
        0,
        own.wrapping_add(0x100),
        std::sync::atomic::Ordering::Relaxed,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Whether `pid` is an id this process's CreateProcess handed a child (init_ids' base, then
/// steps of 8), running or gone.
pub(crate) fn is_child_process_id(pid: u32) -> bool {
    let next = NEXT_ID.load(std::sync::atomic::Ordering::Relaxed);
    let base = super::extra::current_process_id().wrapping_add(0x100);
    next != 0 && pid >= base && pid < next && pid.wrapping_sub(base) & 7 == 0
}

/// The child's guest environment: the parent's (its THESEUS_ENV_ variables and what the program
/// set or deleted), or exactly `block`'s variables (lpEnvironment).
fn pass_environment(cmd: &mut std::process::Command, block: Option<&[(String, String)]>) {
    const PREFIX: &str = "THESEUS_ENV_";
    match block {
        Some(vars) => {
            for (k, _) in std::env::vars_os() {
                if k.to_string_lossy().starts_with(PREFIX) {
                    cmd.env_remove(k);
                }
            }
            for (name, value) in vars {
                cmd.env(format!("{PREFIX}{name}"), value);
            }
        }
        None => {
            for (name, value) in super::env::set_vars() {
                match value {
                    Some(v) => cmd.env(format!("{PREFIX}{name}"), v),
                    None => cmd.env_remove(format!("{PREFIX}{name}")),
                };
            }
        }
    }
}

/// An environment block's variables ("name=value\0...\0\0"; `units` its code units up to the
/// double terminator). Entries starting with '=' (the per-drive directories) are kept.
pub(crate) fn parse_environment(units: &[u16]) -> Vec<(String, String)> {
    String::from_utf16_lossy(units)
        .split('\0')
        .filter(|e| !e.is_empty())
        .filter_map(|e| {
            // "=C:=C:\dir": the name may start with '='.
            let at = e.get(1..)?.find('=')?.checked_add(1)?;
            Some((
                e.get(..at)?.to_string(),
                e.get(at.checked_add(1)?..)?.to_string(),
            ))
        })
        .collect()
}

/// What a process handle names, for the calls that read another process's memory.
pub(crate) enum Target {
    /// This process (GetCurrentProcess, or a handle that isn't a child's).
    Own,
    /// A child process that is running or has ended: its memory is another host process's.
    Started,
}

/// Run `f` on the image of the suspended child behind process handle `h` (child_image.rs),
/// with its process id; Err(Target::Own or Target::Started) when it isn't one.
pub(crate) fn suspended_child<R>(
    h: u32,
    f: impl FnOnce(&mut super::child_image::ChildImage, u32) -> R,
) -> Result<R, Target> {
    let Some(state) = child_of(h, false) else {
        return Err(Target::Own);
    };
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    let pid = s.pid;
    if s.pending.is_none() {
        return Err(Target::Started);
    }
    s.ensure_image();
    match s.image.as_mut() {
        Some(image) => Ok(f(image, pid)),
        None => Err(Target::Started),
    }
}

/// Run `f` on the image of the CREATE_SUSPENDED child whose first thread is handle `h`, before
/// that thread has run; None for any other handle, a started child, or one with no image.
pub(crate) fn suspended_thread<R>(
    h: u32,
    f: impl FnOnce(&super::child_image::ChildImage) -> R,
) -> Option<R> {
    let state = child_of(h, true)?;
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.pending.is_none() {
        return None;
    }
    s.ensure_image();
    s.image.as_ref().map(f)
}

/// Start `cmd` as child process `pid`, with the channel for requests into it (xproc.rs:
/// NtAllocateVirtualMemory of its handle) made just before and served once it is spawned. A
/// CREATE_SUSPENDED child gets it at its first ResumeThread (ChildState::start), so one that
/// is ended without running never holds a socket pair. `handover`: the allocations made in it
/// while it was suspended (child_vm.rs), made there before it runs.
fn spawn_linked(
    cmd: &mut std::process::Command,
    pid: u32,
    handover: Option<String>,
) -> std::io::Result<std::process::Child> {
    // (Never this process's own, from its parent.)
    cmd.env_remove(super::child_vm::VAR);
    if let Some(v) = handover {
        cmd.env(super::child_vm::VAR, v);
    }
    let channel = super::xproc::prepare(cmd);
    let child = cmd.spawn()?;
    if let Some(c) = channel {
        c.spawned(pid);
    }
    Ok(child)
}

/// VirtualQueryEx of the suspended child behind process handle `h` at `addr`: its allocations
/// (child_vm.rs), else its image, PEB and free memory (child_image.rs), the free memory ending
/// at the next allocation; Ok(None) past the user address space. Err as `suspended_child`.
pub(crate) fn suspended_query(
    h: u32,
    addr: u32,
) -> Result<Option<super::child_image::Mbi>, Target> {
    const USER_END: u32 = 0x7fff_0000;
    const MEM_FREE: u32 = 0x1_0000;
    let Some(state) = child_of(h, false) else {
        return Err(Target::Own);
    };
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.pending.is_none() {
        return Err(Target::Started);
    }
    s.ensure_image();
    if addr >= USER_END {
        return Ok(None);
    }
    if let Some(mbi) = s.vm.query(addr) {
        return Ok(Some(mbi));
    }
    let page = addr & !0xfff;
    let mbi = match s.image.as_ref() {
        Some(image) => image.query(addr),
        // No image (not a PE file, or this program itself: logged at ensure_image) and no
        // allocations: answered as a running child's, as before. With allocations, only they
        // are known and the rest reads as free.
        None if s.vm.is_empty() => return Err(Target::Started),
        // Its PEB page is there (an allocation can't take it either).
        None if page == super::child_image::PEB => Some(super::child_image::Mbi {
            base: page,
            alloc_base: page,
            alloc_prot: 0x04, // PAGE_READWRITE
            size: 0x1000,
            state: 0x1000, // MEM_COMMIT
            protect: 0x04,
            kind: 0x2_0000, // MEM_PRIVATE
        }),
        None => Some(super::child_image::Mbi {
            base: page,
            alloc_base: 0,
            alloc_prot: 0,
            size: if page < super::child_image::PEB {
                super::child_image::PEB
            } else {
                USER_END
            }
            .saturating_sub(page),
            state: MEM_FREE,
            protect: 0x01, // PAGE_NOACCESS
            kind: 0,
        }),
    };
    Ok(mbi.map(|mut m| {
        if m.state == MEM_FREE
            && let Some(next) = s.vm.next_above(page)
        {
            m.size = m.size.min(next.saturating_sub(page));
        }
        m
    }))
}

/// ReadProcessMemory of the suspended child behind process handle `h`: `len` bytes from
/// `addr`, or None (ERROR_PARTIAL_COPY) unless all of them are readable. Its allocations'
/// committed pages read as zeros (child_vm.rs), its image and PEB as laid out
/// (child_image.rs); anything else is free memory. Err as `suspended_query` (an image-less
/// child with no allocations is answered as a running one).
pub(crate) fn suspended_read(h: u32, addr: u32, len: u32) -> Result<Option<Vec<u8>>, Target> {
    let Some(state) = child_of(h, false) else {
        return Err(Target::Own);
    };
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.pending.is_none() {
        return Err(Target::Started);
    }
    s.ensure_image();
    if s.image.is_none() && s.vm.is_empty() {
        return Err(Target::Started);
    }
    let end = u64::from(addr).saturating_add(u64::from(len));
    let mut out = Vec::new();
    let mut at = u64::from(addr);
    while at < end {
        let stop = match s.vm.readable(at) {
            Some(Ok(stop)) => {
                let stop = stop.min(end);
                out.resize(
                    out.len().saturating_add(stop.saturating_sub(at) as usize),
                    0,
                );
                stop
            }
            Some(Err(())) => return Ok(None),
            None => {
                // Up to the next allocation: the image, the PEB or free memory.
                let next = u32::try_from(at)
                    .ok()
                    .and_then(|a| s.vm.next_above(a))
                    .map_or(end, |b| end.min(u64::from(b)));
                let (Ok(from), Ok(n)) = (u32::try_from(at), u32::try_from(next.saturating_sub(at)))
                else {
                    return Ok(None);
                };
                let Some(bytes) = s.image.as_ref().and_then(|i| i.read(from, n)) else {
                    if s.image.is_none() && from & !0xfff == super::child_image::PEB {
                        crate::faked::faked!(
                            kind: "differs",
                            "kernel32",
                            "ReadProcessMemory of the PEB of a CREATE_SUSPENDED child with no image (this program itself, or not a PE file) before it runs: ERROR_PARTIAL_COPY"
                        );
                    }
                    return Ok(None);
                };
                out.extend_from_slice(&bytes);
                next
            }
        };
        at = stop;
    }
    Ok(Some(out))
}

/// GetExitCodeProcess / GetExitCodeThread of a child's handle: its code, or STILL_ACTIVE.
pub(crate) fn exit_code_or_active(state: &std::sync::Mutex<ChildState>) -> u32 {
    const STILL_ACTIVE: u32 = 259;
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .exit_code()
        .unwrap_or(STILL_ACTIVE)
}

/// Whether any of `handles` is a child process or thread (a wait on one polls it).
pub(crate) fn any_child(k: &kernel32::State, handles: &[crate::HANDLE]) -> bool {
    handles
        .iter()
        .any(|&h| matches!(k.objects.object(h), Some(Object::Process(_))))
}
