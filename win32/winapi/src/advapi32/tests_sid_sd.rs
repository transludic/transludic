// SPDX-License-Identifier: Apache-2.0
//! Unit tests for ConvertStringSidToSidA/W, ConvertSidToStringSidA/W,
//! GetSecurityDescriptorDacl/Owner/Group, and CreateWellKnownSid.

use super::*;

#[test]
fn sid_string_roundtrip_well_known_and_sd_getters() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::sid_string_roundtrip_well_known_and_sd_getters"
        ),
        run_sid_sd_tests,
    );
}

fn run_sid_sd_tests() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);

    // ConvertStringSidToSidA -> ConvertSidToStringSidA roundtrip.
    let s_in = 0x2000;
    let sid_out = 0x2100;
    let str_out = 0x2110;
    crate::guest::write_bytes(&mut ctx.memory, s_in, b"S-1-5-32-544\0");
    assert!(ConvertStringSidToSidA(&mut ctx, s_in, sid_out));
    let sid = ctx.memory.read::<u32>(sid_out);
    assert_ne!(sid, 0);
    assert!(ConvertSidToStringSidA(&mut ctx, sid, str_out));
    let s_ptr = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(s_ptr), "S-1-5-32-544");
    crate::kernel32::LocalFree(&mut ctx, s_ptr);

    // ConvertSidToStringSidW roundtrip.
    assert!(ConvertSidToStringSidW(&mut ctx, sid, str_out));
    let w_ptr = ctx.memory.read::<u32>(str_out);
    assert_eq!(
        ctx.memory.read_wstr(w_ptr).to_string_lossy(),
        "S-1-5-32-544"
    );
    assert!(ConvertStringSidToSidW(&mut ctx, w_ptr, sid_out));
    let sid2 = ctx.memory.read::<u32>(sid_out);
    assert_eq!(
        ctx.memory.read::<[u8; 16]>(sid),
        ctx.memory.read::<[u8; 16]>(sid2)
    );
    crate::kernel32::LocalFree(&mut ctx, w_ptr);
    crate::kernel32::LocalFree(&mut ctx, sid);
    crate::kernel32::LocalFree(&mut ctx, sid2);

    // CreateWellKnownSid(WinBuiltinAdministratorsSid = 26).
    let cb = 0x2200;
    let buf = 0x2220;
    ctx.memory.write::<u32>(cb, 0);
    assert!(!CreateWellKnownSid(&mut ctx, 26, 0, 0, cb));
    assert_eq!(crate::kernel32::last_error(), ERROR_INSUFFICIENT_BUFFER);
    assert_eq!(ctx.memory.read::<u32>(cb), 16);
    assert!(CreateWellKnownSid(&mut ctx, 26, 0, buf, cb));
    assert!(ConvertSidToStringSidA(&mut ctx, buf, str_out));
    let s_ptr = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(s_ptr), "S-1-5-32-544");
    crate::kernel32::LocalFree(&mut ctx, s_ptr);

    // GetSecurityDescriptorDacl / Owner / Group on an SDDL self-relative SD.
    let sddl_in = 0x2300;
    let sd_out = 0x2400;
    crate::guest::write_bytes(&mut ctx.memory, sddl_in, b"O:BAG:SYD:(A;;GA;;;WD)\0");
    assert!(ConvertStringSecurityDescriptorToSecurityDescriptorA(
        &mut ctx, sddl_in, 1, sd_out, 0
    ));
    let sd = ctx.memory.read::<u32>(sd_out);

    let (present, ptr_out, def_out) = (0x2410, 0x2414, 0x2418);
    assert!(GetSecurityDescriptorDacl(
        &mut ctx, sd, present, ptr_out, def_out
    ));
    assert_eq!(ctx.memory.read::<u32>(present), 1);
    assert_ne!(ctx.memory.read::<u32>(ptr_out), 0);
    assert_eq!(ctx.memory.read::<u32>(def_out), 0);

    assert!(GetSecurityDescriptorOwner(&mut ctx, sd, ptr_out, def_out));
    let owner = ctx.memory.read::<u32>(ptr_out);
    assert!(ConvertSidToStringSidA(&mut ctx, owner, str_out));
    let os = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(os), "S-1-5-32-544");
    crate::kernel32::LocalFree(&mut ctx, os);

    assert!(GetSecurityDescriptorGroup(&mut ctx, sd, ptr_out, def_out));
    let group = ctx.memory.read::<u32>(ptr_out);
    assert!(ConvertSidToStringSidA(&mut ctx, group, str_out));
    let gs = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(gs), "S-1-5-18");
    crate::kernel32::LocalFree(&mut ctx, gs);
    crate::kernel32::LocalFree(&mut ctx, sd);
}
