//! CreateHardLinkA/W (issue 2539: missing, Wine's kernel32 tests file.c test_hard_link then
//! opened a file that wasn't there and read an unset FILE_NAME_INFORMATION). Wine's kernelbase
//! opens the existing file and gives it a second name with NtSetInformationFile
//! FileLinkInformation, ReplaceIfExists FALSE; the server refuses a directory, then any name
//! that is already there, then asks the host for the link. Here host::fs::hard_link makes it;
//! where the file store can't (the browser's, THESEUS_FS_OVERLAY's in-memory files) the call
//! fails, reported.
// provenance: wine-informed dlls/kernelbase/file.c CreateHardLinkW, dlls/ntdll/unix/file.c NtSetInformationFile, server/fd.c set_fd_name

use runtime::Context;

use crate::Ptr;

use super::set_last_error;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_NOT_SAME_DEVICE: u32 = 17;

/// CreateHardLinkW(new name, existing file, security attributes): see the module comment. The
/// security attributes are unused (Wine ignores them too: only traced).
// Wine: dlls/kernelbase/file.c CreateHardLinkW
#[win32_derive::dllexport]
pub fn CreateHardLinkW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    lpExistingFileName: Ptr<u16>,
    _lpSecurityAttributes: u32,
) -> bool {
    let name = |ctx: &Context, p: Ptr<u16>| {
        if p.addr == 0 {
            String::new()
        } else {
            super::wide::wstr(ctx, p)
        }
    };
    let (new, existing) = (name(ctx, lpFileName), name(ctx, lpExistingFileName));
    finish(ctx, "CreateHardLinkW", &new, &existing)
}

/// CreateHardLinkA: CreateHardLinkW of the names in the ANSI code page.
// Wine: dlls/kernelbase/file.c CreateHardLinkA (file_name_AtoW, then CreateHardLinkW)
#[win32_derive::dllexport]
pub fn CreateHardLinkA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    lpExistingFileName: Ptr<u8>,
    _lpSecurityAttributes: u32,
) -> bool {
    let name = |ctx: &Context, p: Ptr<u8>| {
        if p.addr == 0 {
            String::new()
        } else {
            ctx.memory.read_str(p.addr).to_string()
        }
    };
    let (new, existing) = (name(ctx, lpFileName), name(ctx, lpExistingFileName));
    finish(ctx, "CreateHardLinkA", &new, &existing)
}

/// The link's result as a BOOL, its error as the last error (left alone on success: Wine's
/// set_ntstatus of STATUS_SUCCESS); a new name is a change for directory watchers.
fn finish(ctx: &mut Context, what: &str, new: &str, existing: &str) -> bool {
    let ok = match link(new, existing) {
        Ok(()) => true,
        Err(error) => {
            log::debug!("{what}({new:?}, {existing:?}): error {error}");
            set_last_error(error);
            false
        }
    };
    super::dirchanges::deliver(ctx);
    ok
}

/// Give guest file `existing` the second name `new`, or the Win32 error, checked in the order
/// Wine's path takes: kernelbase's names, NtOpenFile(existing), NtSetInformationFile's
/// get_nt_and_unix_names of the new name, then the server's set_fd_name (each step's NTSTATUS
/// as RtlNtStatusToDosError maps it).
fn link(new: &str, existing: &str) -> Result<(), u32> {
    // RtlDosPathNameToNtPathName_U refuses an empty name (a NULL one is empty after
    // file_name_AtoW): kernelbase's ERROR_PATH_NOT_FOUND.
    if new.is_empty() || existing.is_empty() {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    // NtOpenFile(existing): STATUS_OBJECT_NAME_NOT_FOUND or _PATH_NOT_FOUND when it isn't there.
    let src = super::file::resolve_path(existing);
    let src_is_dir = super::file::overlay_only_dir(existing) || super::file::is_merged_dir(&src);
    if !src_is_dir && !host::fs::exists(&src) {
        return Err(super::wide::not_found_code(&src));
    }
    // NtSetInformationFile(FileLinkInformation) resolves the new name (get_nt_and_unix_names,
    // FILE_OPEN_IF) before the server's set_fd_name looks at the file: a directory for it that
    // neither layer has (or a file there) is STATUS_OBJECT_PATH_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    // for a directory being linked too. Checked without making anything (resolve_for_create
    // below makes the overlay's directories real).
    if super::file::resolve_real(new)
        .parent()
        .is_some_and(|p| !p.as_os_str().is_empty() && !super::file::is_merged_dir(p))
    {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    // set_fd_name: a directory gets no second name, STATUS_FILE_IS_A_DIRECTORY
    // (ERROR_ACCESS_DENIED), before the new name is looked at (kernel32 tests file.c 6473-6481;
    // ntdll tests file.c test_file_link_information: a directory onto an existing file or
    // directory is STATUS_FILE_IS_A_DIRECTORY past XP).
    if src_is_dir {
        return Err(ERROR_ACCESS_DENIED);
    }
    // A name that is there already, whatever its case, a directory or the file itself:
    // STATUS_OBJECT_NAME_COLLISION, ERROR_ALREADY_EXISTS (file.c 6463-6471, 6483-6486).
    if super::file::overlay_only_dir(new) || host::fs::exists(&super::file::resolve_path(new)) {
        return Err(ERROR_ALREADY_EXISTS);
    }
    // The new name's directory: made in the real tree if only the overlay has it; missing from
    // both, nt_to_unix_file_name's STATUS_OBJECT_PATH_NOT_FOUND.
    let dst = super::file::resolve_for_create(new)?;
    if dst
        .parent()
        .is_some_and(|p| !p.as_os_str().is_empty() && !host::fs::is_dir(p))
    {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    // A file the shared THESEUS_OVERLAY supplies is copied up first, as a write open does: a
    // link to the overlay's copy would let writes through the new name change it for every
    // user of the overlay.
    let src = if super::file::resolve_site(existing).overlay.is_some() {
        super::file::resolve_for_write(existing, true)?
    } else {
        src
    };
    if let Err(e) = host::fs::hard_link(&src, &dst) {
        if e.kind() == std::io::ErrorKind::Unsupported {
            // Wine on a host file system without links: link() fails EPERM, which
            // file_set_error makes STATUS_ACCESS_DENIED.
            crate::faked::faked!(
                "kernel32",
                "CreateHardLink: the file store has no hard links (web build, THESEUS_FS_OVERLAY): ERROR_ACCESS_DENIED"
            );
            return Err(ERROR_ACCESS_DENIED);
        }
        return Err(link_error(&e));
    }
    // One file, two names: on NTFS its attributes and times are the file's. winapi keeps the
    // read-only mark and the times per path, so the new name starts with the file's and they
    // part from then on; NumberOfLinks stays 1 and FileId differs per name (byhandle_info).
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "CreateHardLink: the read-only mark and times are kept per name (copied to the link, not shared); NumberOfLinks stays 1, FileId is per name"
    );
    super::wide::set_read_only(&dst, super::wide::read_only_attr(&src) != 0);
    super::ftime::set(&dst, super::ftime::get(&src).map(Some));
    super::change::notify(&dst, super::change::FILE_NOTIFY_CHANGE_FILE_NAME);
    Ok(())
}

/// The Win32 error of a failed host link: EXDEV (the two names on different file systems) is
/// Wine's STATUS_NOT_SAME_DEVICE, ERROR_NOT_SAME_DEVICE (server/file.c file_set_error,
/// dlls/ntdll/error.h); the others as any host error maps (io_error_code).
// Wine: server/file.c file_set_error
pub(super) fn link_error(e: &std::io::Error) -> u32 {
    if e.kind() == std::io::ErrorKind::CrossesDevices {
        ERROR_NOT_SAME_DEVICE
    } else {
        super::io_error_code(e)
    }
}
