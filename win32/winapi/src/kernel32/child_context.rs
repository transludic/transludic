// provenance-file: wine-informed dlls/ntdll/unix/signal_i386.c init_syscall_frame
//! GetThreadContext of a CREATE_SUSPENDED child's first thread before it runs: the registers
//! the kernel gives a new process's main thread, which a launcher reads to find the child's
//! entry point (Eax) and PEB (Ebx) before resuming it (kernel32 tests process.c
//! test_SuspendProcessState 4008-4099).

/// CONTEXT_i386 and the flag bits for each part of a 32-bit CONTEXT (winnt.h).
const CONTEXT_I386: u32 = 0x1_0000;
const CONTROL: u32 = 0x1;
const INTEGER: u32 = 0x2;
const SEGMENTS: u32 = 0x4;
const FLOATING_POINT: u32 = 0x8;
const DEBUG_REGISTERS: u32 = 0x10;
const EXTENDED_REGISTERS: u32 = 0x20;

/// 32-bit CONTEXT offsets (winnt.h): FloatSave (FLOATING_SAVE_AREA, ControlWord first), the
/// segment registers, the integer registers, the control registers, ExtendedRegisters (an
/// FXSAVE area: ControlWord at 0, MxCsr at 24).
const FLOAT_SAVE: u32 = 0x1c;
const FLOAT_SAVE_LEN: u32 = 0x70;
const SEG_GS: u32 = 0x8c;
const EDI: u32 = 0x9c;
const EBP: u32 = 0xb4;
const EXTENDED: u32 = 0xcc;
const EXTENDED_LEN: u32 = 512;

/// The user-mode selectors of 32-bit Windows (GDT entries 3, 4 and 7 at ring 3): code, data
/// and stack, and the TEB's (fs). gs is unused (0).
const CS: u32 = 0x1b;
const DS: u32 = 0x23;
const FS: u32 = 0x3b;

/// GetThreadContext of handle `h` when it is a CREATE_SUSPENDED child's first thread that hasn't
/// run (child.rs suspended_thread): the parts of the CONTEXT at `lp` its ContextFlags ask for,
/// and true. None for any other handle.
// Wine: dlls/ntdll/unix/signal_i386.c init_syscall_frame (EFlags 0x202, Eax the entry point,
// Ebx the PEB, the x87 and SSE control words 0x27f, MxCsr 0x1f80, the rest 0);
// dlls/ntdll/unix/server.c (the main thread's entry: the image's TransferAddress)
pub(super) fn suspended_get(mem: &mut runtime::Memory, h: u32, lp: u32) -> Option<bool> {
    let entry = super::child::suspended_thread(h, |image| {
        let info = image.image_information();
        info.first_chunk::<4>()
            .map_or(0, |b| u32::from_le_bytes(*b))
    })?;
    // A CONTEXT that isn't writable: Windows faults in the call; here ERROR_NOACCESS.
    let Some(head) = crate::guest::user_bytes(mem, lp, 4) else {
        super::set_last_error(998); // ERROR_NOACCESS
        return Some(false);
    };
    let flags = <[u8; 4]>::try_from(head).map_or(0, u32::from_le_bytes);
    // Wine: dlls/ntdll/unix/signal_i386.c NtGetContextThread (the parts asked for, with or
    // without CONTEXT_i386)
    let parts = flags & !CONTEXT_I386;
    let mut regs: Vec<(u32, u32)> = Vec::new();
    let mut areas: Vec<(u32, Vec<u8>)> = Vec::new();
    if parts & CONTROL != 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GetThreadContext of a CREATE_SUSPENDED child's thread before it runs: Eip and Esp are 0 (no ntdll RtlUserThreadStart nor thread stack is laid out in the child before it starts)"
        );
        // Ebp, Eip, SegCs, EFlags, Esp, SegSs.
        regs.extend([
            (EBP, 0),
            (0xb8, 0),
            (0xbc, CS),
            (0xc0, 0x202),
            (0xc4, 0),
            (0xc8, DS),
        ]);
    }
    if parts & INTEGER != 0 {
        // Edi, Esi, Ebx, Edx, Ecx, Eax.
        regs.extend([
            (EDI, 0),
            (0xa0, 0),
            (0xa4, super::child_image::PEB),
            (0xa8, 0),
            (0xac, 0),
            (0xb0, entry),
        ]);
    }
    if parts & SEGMENTS != 0 {
        // SegGs, SegFs, SegEs, SegDs.
        regs.extend([(SEG_GS, 0), (0x90, FS), (0x94, DS), (0x98, DS)]);
    }
    if parts & DEBUG_REGISTERS != 0 {
        // Dr0-Dr3, Dr6, Dr7: no breakpoints set.
        regs.extend([
            (0x4, 0),
            (0x8, 0),
            (0xc, 0),
            (0x10, 0),
            (0x14, 0),
            (0x18, 0),
        ]);
    }
    if parts & FLOATING_POINT != 0 {
        let mut f = vec![0u8; FLOAT_SAVE_LEN as usize];
        put(&mut f, 0, &0x27fu32.to_le_bytes());
        areas.push((FLOAT_SAVE, f));
    }
    if parts & EXTENDED_REGISTERS != 0 {
        let mut x = vec![0u8; EXTENDED_LEN as usize];
        put(&mut x, 0, &0x27fu16.to_le_bytes());
        put(&mut x, 24, &0x1f80u32.to_le_bytes());
        areas.push((EXTENDED, x));
    }
    for (o, v) in regs {
        areas.push((o, v.to_le_bytes().to_vec()));
    }
    let end = areas
        .iter()
        .map(|(o, b)| o.saturating_add(b.len() as u32))
        .max()
        .unwrap_or(4);
    let Some(out) = crate::guest::user_bytes_mut(mem, lp, end as usize) else {
        super::set_last_error(998); // ERROR_NOACCESS
        return Some(false);
    };
    for (o, b) in areas {
        put(out, o as usize, &b);
    }
    Some(true)
}

fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
    for (d, s) in buf.iter_mut().skip(at).zip(bytes) {
        *d = *s;
    }
}
