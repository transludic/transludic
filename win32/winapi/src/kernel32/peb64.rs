//! The PEB of a 64-bit program (gs:[0x60]), which programs read without calling anything:
//! Microsoft documents BeingDebugged, Ldr, ProcessParameters and SessionId (winternl.h, "PEB
//! structure"); the other offsets below are the public symbols' of ntdll.dll for x64.

use runtime::{Context, Memory};

/// sizeof(PEB) on 64-bit Windows 7 is 0x380; later ones are larger. A page is kept clear.
const PEB64_SIZE: u32 = 0x1000;
/// Where RTL_USER_PROCESS_PARAMETERS goes in that page (it is 0x400 or more there, too).
const PARAMETERS: u32 = 0x800;

/// PEB.Ldr: we keep no loader lists for 64-bit programs. NULL would look like a process that is
/// still starting, and empty lists like one without modules; an address nothing is at stops the
/// program that walks them.
const NO_LDR: u64 = 0x1ad8;

/// What the 32-bit PEB's owner knows.
pub struct Process {
    pub image_base: u32,
    pub heap: u32,
    /// The command line in UTF-16, its length in bytes without the NUL, and the exe's path.
    pub command_line: u32,
    pub command_line_len: u16,
    pub environment: u32,
    pub path: String,
}

/// Make the PEB; its address.
pub fn create(ctx: &mut Context, p: &Process) -> u32 {
    let peb = super::mappings().alloc("PEB64".into(), PEB64_SIZE);
    let _ = crate::guest::fill(&mut ctx.memory, peb, PEB64_SIZE as usize, 0);
    write(&mut ctx.memory, peb, p);
    peb
}

fn write(m: &mut Memory, peb: u32, p: &Process) {
    let version = super::osversion::rtl_version();
    let params = peb + PARAMETERS;
    m.write::<u64>(peb + 0x10, u64::from(p.image_base)); // ImageBaseAddress
    m.write::<u64>(peb + 0x18, NO_LDR); // Ldr
    m.write::<u64>(peb + 0x20, u64::from(params)); // ProcessParameters
    m.write::<u64>(peb + 0x30, u64::from(p.heap)); // ProcessHeap
    m.write::<u32>(peb + 0xb8, super::extra::NUMBER_OF_PROCESSORS); // NumberOfProcessors
    m.write::<u32>(peb + 0x118, version.major); // OSMajorVersion
    m.write::<u32>(peb + 0x11c, version.minor); // OSMinorVersion
    m.write::<u16>(peb + 0x120, version.build as u16); // OSBuildNumber
    m.write::<u32>(peb + 0x124, version.platform); // OSPlatformId

    // RTL_USER_PROCESS_PARAMETERS: ImagePathName and CommandLine are documented.
    m.write::<u32>(params, 0x400); // MaximumLength
    m.write::<u32>(params + 4, 0x400); // Length
    m.write::<u32>(params + 8, 1); // Flags: normalized (its strings are pointers)
    m.write::<u64>(params + 0x20, 0xf11e_0001); // StandardInput
    m.write::<u64>(params + 0x28, 0xf11e_0002); // StandardOutput
    m.write::<u64>(params + 0x30, 0xf11e_0003); // StandardError
    let string = |m: &mut Memory, at: u32, len: u16, buffer: u32| {
        m.write::<u16>(at, len);
        m.write::<u16>(at + 2, len.saturating_add(2));
        m.write::<u64>(at + 8, u64::from(buffer));
    };
    // The path in the rest of the page, cut to it.
    let text = params + 0x400;
    let room = (PEB64_SIZE - PARAMETERS - 0x400) as usize / 2 - 1;
    let path: Vec<u16> = p.path.encode_utf16().take(room).collect();
    for (i, &c) in path.iter().enumerate() {
        m.write::<u16>(text + 2 * i as u32, c);
    }
    string(m, params + 0x60, 2 * path.len() as u16, text); // ImagePathName
    string(m, params + 0x70, p.command_line_len, p.command_line); // CommandLine
    m.write::<u64>(params + 0x80, u64::from(p.environment)); // Environment
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_at_their_x64_offsets() {
        let mut ctx = crate::test_util::context();
        let peb = 0x4000;
        let p = Process {
            image_base: 0x40_0000,
            heap: 0x12_0000,
            command_line: 0x3000,
            command_line_len: 10,
            environment: 0x3100,
            path: "C:\\a.exe".into(),
        };
        write(&mut ctx.memory, peb, &p);
        let m = &ctx.memory;
        assert_eq!(m.read::<u8>(peb + 2), 0); // BeingDebugged
        assert_eq!(m.read::<u64>(peb + 0x10), 0x40_0000);
        assert_eq!(m.read::<u64>(peb + 0x30), 0x12_0000);
        let params = m.read::<u64>(peb + 0x20) as u32;
        assert_eq!(m.read::<u16>(params + 0x60), 16);
        let text = m.read::<u64>(params + 0x68) as u32;
        assert_eq!(m.read::<u16>(text + 14), u16::from(b'e'));
        assert_eq!(m.read::<u16>(params + 0x70), 10);
        assert_eq!(m.read::<u16>(params + 0x72), 12);
        assert_eq!(m.read::<u64>(params + 0x78), 0x3000);
    }
}
