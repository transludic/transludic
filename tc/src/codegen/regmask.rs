//! Register clobber summaries for system calls (builtins).
//!
//! Register sets are bit masks in iced's order: eax ecx edx ebx esp ebp esi edi.

pub const ALL: u8 = 0xff;
/// What a system call may change: the return registers, ecx, and esp (stdcall pops).
const BUILTIN: u8 = 0b0001_0111;

/// Registers a system call may change.
pub fn builtin_writes(name: &str) -> u8 {
    // msvcrt's exception handling: _CxxThrowException and __RT* (which throw) raise and
    // redirect; the frame handlers jump to catch and __except blocks with esp and ebp set;
    // _EH_prolog sets ebp and esp; _local_unwind2/_global_unwind2 run handlers.
    const WHOLE_CONTEXT: [&str; 12] = [
        "RaiseException",
        "RtlUnwind",
        "Unwind",
        "longjmp",
        "Context",
        "seh_",
        "CxxThrowException",
        "CxxFrameHandler",
        "except_handler",
        "_EH_prolog",
        "_unwind",
        "__RT",
    ];
    if WHOLE_CONTEXT.iter().any(|w| name.contains(w)) {
        ALL
    } else {
        BUILTIN
    }
}
