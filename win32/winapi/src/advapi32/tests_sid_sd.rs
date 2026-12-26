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
    // Blocker #9: NULL pSid with *cbSid >= len returns ERROR_INVALID_PARAMETER.
    ctx.memory.write::<u32>(cb, 64);
    assert!(!CreateWellKnownSid(&mut ctx, 26, 0, 0, cb));
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    ctx.memory.write::<u32>(cb, 16);
    assert!(CreateWellKnownSid(&mut ctx, 26, 0, buf, cb));
    assert!(ConvertSidToStringSidA(&mut ctx, buf, str_out));
    let s_ptr = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(s_ptr), "S-1-5-32-544");
    crate::kernel32::LocalFree(&mut ctx, s_ptr);

    // Blocker #9: domain-relative SIDs without DomainSid must fail with ERROR_INVALID_PARAMETER.
    for ty in [38u32, 39, 41, 42, 43] {
        ctx.memory.write::<u32>(cb, 64);
        assert!(!CreateWellKnownSid(&mut ctx, ty, 0, buf, cb));
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
    }
    // Blocker #9: domain-relative SID copies DomainSid's 6-byte identifier authority (e.g. 9).
    let dom = 0x2280;
    let dom_sid = encode_sid_with_authority([0, 0, 0, 0, 1, 9], &[21, 100, 200, 300]);
    crate::guest::write_bytes(&mut ctx.memory, dom, &dom_sid);
    ctx.memory.write::<u32>(cb, 64);
    assert!(CreateWellKnownSid(&mut ctx, 38, dom, buf, cb));
    assert!(ConvertSidToStringSidA(&mut ctx, buf, str_out));
    let s_ptr = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(s_ptr), "S-1-265-21-100-200-300-500");
    crate::kernel32::LocalFree(&mut ctx, s_ptr);

    // W14: bad DomainSid fails with ERROR_INVALID_PARAMETER (87, matching Wine kernelbase/security.c);
    // bad cbSid fails cleanly with ERROR_NOACCESS without panicking.
    ctx.memory.write::<u32>(cb, 64);
    assert!(!CreateWellKnownSid(&mut ctx, 38, 0xffff_fff0, buf, cb));
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
    assert!(!CreateWellKnownSid(&mut ctx, 26, 0, buf, 0xffff_fff0));
    assert_eq!(crate::kernel32::last_error(), crate::guest::ERROR_NOACCESS);

    // Wine security.c: SID with no sub-authorities fails ERROR_INVALID_SID; hex components parse.
    crate::guest::write_bytes(&mut ctx.memory, 0x2500, b"S-1-5\0");
    assert!(!ConvertStringSidToSidA(&mut ctx, 0x2500, sid_out));
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_SID);
    crate::guest::write_bytes(&mut ctx.memory, 0x2520, b"S-0x1-0XC-0x1a\0");
    assert!(ConvertStringSidToSidA(&mut ctx, 0x2520, sid_out));
    let hex_sid = ctx.memory.read::<u32>(sid_out);
    assert!(ConvertSidToStringSidA(&mut ctx, hex_sid, str_out));
    let hex_str = ctx.memory.read::<u32>(str_out);
    assert_eq!(ctx.memory.read_str(hex_str), "S-1-12-26");
    crate::kernel32::LocalFree(&mut ctx, hex_str);
    crate::kernel32::LocalFree(&mut ctx, hex_sid);

    // GetSecurityDescriptorDacl / Owner / Group on an SDDL self-relative SD.
    let sddl_in = 0x2300;
    let sd_out = 0x2400;
    crate::guest::write_bytes(&mut ctx.memory, sddl_in, b"O:BAG:SYD:(A;;GA;;;WD)\0");
    assert!(
        crate::advapi32::ConvertStringSecurityDescriptorToSecurityDescriptorA(
            &mut ctx, sddl_in, 1, sd_out, 0
        )
    );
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

    // L37: GetSecurityDescriptorDacl clears *pDacl = 0 and *lpbDaclDefaulted = 0 when no DACL is present.
    let no_dacl_sd = 0x2600;
    assert!(crate::advapi32::InitializeSecurityDescriptor(
        &mut ctx, no_dacl_sd, 1
    ));
    ctx.memory.write::<u32>(present, 0xdead_beef);
    ctx.memory.write::<u32>(ptr_out, 0xdead_beef);
    ctx.memory.write::<u32>(def_out, 0xdead_beef);
    assert!(GetSecurityDescriptorDacl(
        &mut ctx, no_dacl_sd, present, ptr_out, def_out
    ));
    assert_eq!(ctx.memory.read::<u32>(present), 0);
    assert_eq!(ctx.memory.read::<u32>(ptr_out), 0);
    assert_eq!(ctx.memory.read::<u32>(def_out), 0);

    // L36: remaining Wine WellKnownSids and WellKnownRids entries.
    for (ty, expected) in [
        (5u32, "S-1-3-2"),
        (6, "S-1-3-3"),
        (20, "S-1-5-14"),
        (21, "S-1-5-5-0-0"),
        (25, "S-1-5-32"),
        (35, "S-1-5-32-554"),
        (36, "S-1-5-32-555"),
        (37, "S-1-5-32-556"),
        (51, "S-1-5-64-10"),
        (52, "S-1-5-64-21"),
        (53, "S-1-5-64-14"),
        (54, "S-1-5-15"),
        (55, "S-1-5-1000"),
        (56, "S-1-5-32-557"),
        (61, "S-1-5-32-562"),
        (71, "S-1-3-4"),
        (84, "S-1-15-2-1"),
    ] {
        ctx.memory.write::<u32>(cb, 64);
        assert!(CreateWellKnownSid(&mut ctx, ty, 0, buf, cb), "type {ty}");
        assert!(ConvertSidToStringSidA(&mut ctx, buf, str_out));
        let sp = ctx.memory.read::<u32>(str_out);
        assert_eq!(ctx.memory.read_str(sp), expected, "type {ty}");
        crate::kernel32::LocalFree(&mut ctx, sp);
    }
    for (ty, rid) in [(40u32, 502), (44, 515), (45, 516), (48, 519), (50, 553)] {
        ctx.memory.write::<u32>(cb, 64);
        assert!(CreateWellKnownSid(&mut ctx, ty, dom, buf, cb), "type {ty}");
        assert!(ConvertSidToStringSidA(&mut ctx, buf, str_out));
        let sp = ctx.memory.read::<u32>(str_out);
        assert_eq!(
            ctx.memory.read_str(sp),
            format!("S-1-265-21-100-200-300-{rid}"),
            "type {ty}"
        );
        crate::kernel32::LocalFree(&mut ctx, sp);
    }
}
