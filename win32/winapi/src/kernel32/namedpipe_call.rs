// provenance-file: wine-informed dlls/kernelbase/sync.c CallNamedPipeW, WaitNamedPipeW; dlls/kernel32/sync.c CallNamedPipeA
//! CallNamedPipeA/W: open a message pipe by name, write a request, read the reply, close it.
//! No named pipe server exists here (CreateNamedPipe isn't implemented), so no pipe name is
//! ever there: the call fails as Wine's does for a pipe nobody created, after the
//! WaitNamedPipe it falls back to. (kernel32 tests process.c 3989 looks the export up.)

use runtime::Context;

use crate::Ptr;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;

/// The error CallNamedPipe of `name` ends with when no pipe of that name exists: a name under
/// \\.\pipe\ (any case) is a pipe nobody created, ERROR_FILE_NOT_FOUND (the pipe device's
/// STATUS_OBJECT_NAME_NOT_FOUND); anything else isn't a pipe name, ERROR_PATH_NOT_FOUND.
// Wine: dlls/kernelbase/sync.c CallNamedPipeW (CreateFileW, then WaitNamedPipeW, FALSE),
// WaitNamedPipeW (a name not under \??\PIPE\ is ERROR_PATH_NOT_FOUND); kernel32 tests
// pipe.c test_CreateNamedPipe (WaitNamedPipe of a missing pipe: ERROR_FILE_NOT_FOUND)
fn no_pipe_error(name: Option<&str>) -> u32 {
    let is_pipe = name.is_some_and(|n| {
        n.get(..9)
            .is_some_and(|p| p.replace('/', "\\").eq_ignore_ascii_case("\\\\.\\pipe\\"))
    });
    if is_pipe {
        ERROR_FILE_NOT_FOUND
    } else {
        ERROR_PATH_NOT_FOUND
    }
}

fn call(name: Option<&str>) -> bool {
    crate::faked::faked!(
        kind: "refused",
        "kernel32",
        "CallNamedPipe: named pipes aren't modelled (no CreateNamedPipe), so no pipe name exists: FALSE, ERROR_FILE_NOT_FOUND (ERROR_PATH_NOT_FOUND for a name outside \\\\.\\pipe\\)"
    );
    super::set_last_error(no_pipe_error(name));
    false
}

/// CallNamedPipeA: the name as ANSI, then as CallNamedPipeW.
// Wine: dlls/kernel32/sync.c CallNamedPipeA
#[win32_derive::dllexport]
pub fn CallNamedPipeA(
    ctx: &mut Context,
    lpNamedPipeName: Ptr<u8>,
    _lpInBuffer: u32,
    _nInBufferSize: u32,
    _lpOutBuffer: u32,
    _nOutBufferSize: u32,
    _lpBytesRead: u32,
    _nTimeOut: u32,
) -> bool {
    let name = (lpNamedPipeName.addr != 0)
        .then(|| crate::guest::cstr(&ctx.memory, lpNamedPipeName.addr))
        .flatten()
        .map(|b| String::from_utf8_lossy(b).into_owned());
    call(name.as_deref())
}

/// CallNamedPipeW: see the module comment.
// Wine: dlls/kernelbase/sync.c CallNamedPipeW
#[win32_derive::dllexport]
pub fn CallNamedPipeW(
    ctx: &mut Context,
    lpNamedPipeName: Ptr<u16>,
    _lpInBuffer: u32,
    _nInBufferSize: u32,
    _lpOutBuffer: u32,
    _nOutBufferSize: u32,
    _lpBytesRead: u32,
    _nTimeOut: u32,
) -> bool {
    let name = (lpNamedPipeName.addr != 0).then(|| super::wide::wstr(ctx, lpNamedPipeName));
    call(name.as_deref())
}
