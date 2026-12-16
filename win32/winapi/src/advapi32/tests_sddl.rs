//! sddl.rs (Wine's dlls/sechost/security.c SDDL parser, ported): checks ported from Wine's
//! dlls/advapi32/tests/security.c test_ConvertStringSecurityDescriptor, expected values Wine's
//! test's (Windows' where it marks todo_wine), plus the string of Wine's kernel32
//! tests/profile.c test_profile_directory_readonly (546) with the layout Microsoft documents
//! (SECURITY_DESCRIPTOR_RELATIVE, ACL, ACCESS_ALLOWED_ACE; "Security Descriptor String Format"
//! for the P/AR/AI control bits).

use super::*;
use crate::kernel32::{GetLastError, LocalFree, set_last_error};
use crate::test_util::{context_with, in_own_process};

const STR: u32 = 0xa000;
const PSD: u32 = 0xb000;
const SIZE: u32 = 0xb004;

const SDDL_REVISION_1: u32 = 1;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const READ_CONTROL: u32 = 0x2_0000;
const DELETE: u32 = 0x1_0000;
const WRITE_DAC: u32 = 0x4_0000;
const WRITE_OWNER: u32 = 0x8_0000;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x8_0000);
    ctx
}

fn put_a(ctx: &mut Context, s: &str) {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(STR + i as u32, b);
    }
}

fn put_w(ctx: &mut Context, s: &str) {
    for (i, u) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(STR + 2 * i as u32, u);
    }
}

/// ConvertStringSecurityDescriptorToSecurityDescriptorA(s, revision, &sd, &size): the result,
/// the last error (0xdeadbeef before) and the descriptor's address (0 on failure).
fn convert_a(ctx: &mut Context, s: &str, revision: u32) -> (bool, u32, u32) {
    put_a(ctx, s);
    ctx.memory.write::<u32>(PSD, 0);
    set_last_error(0xdead_beef);
    let ret = ConvertStringSecurityDescriptorToSecurityDescriptorA(ctx, STR, revision, PSD, SIZE);
    let gle = GetLastError(ctx);
    (ret, gle, if ret { ctx.memory.read::<u32>(PSD) } else { 0 })
}

fn faked_hit(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, w, _)| *area == "advapi32" && w.starts_with(what))
}

// Wine: dlls/advapi32/tests/security.c test_ConvertStringSecurityDescriptor, its cssd[] table:
// (string, revision, success, last error, alternative last error, first ACE's mask).
const CSSD: &[(&str, u32, bool, u32, u32, u32)] = &[
    ("D:(A;;GA;;;WD)", 0xdeadbeef, false, 1305, 0, 0),
    ("D:(A;;GA;;;WD)", 1, true, 0, 0, 0),
    ("D:(D;;GA;;;WD)", 1, true, 0, 0, 0),
    ("ERROR:(D;;GA;;;WD)", 1, false, 87, 0, 0),
    (" D:(D;;GA;;;WD)", 1, true, 0, 0, 0),
    ("D: (D;;GA;;;WD)", 1, true, 0, 0, 0),
    ("D:( D;;GA;;;WD)", 1, true, 0, 0, 0),
    ("D:(D ;;GA;;;WD)", 1, false, 1705, 1336, 0),
    ("D:(D; ;GA;;;WD)", 1, true, 0, 0, 0),
    ("D:(D;; GA;;;WD)", 1, true, 0, 0, 0),
    ("D:(D;;GA ;;;WD)", 1, false, 1336, 0, 0),
    ("D:(D;;GA; ;;WD)", 1, true, 0, 0, 0),
    ("D:(D;;GA;; ;WD)", 1, true, 0, 0, 0),
    ("D:(D;;GA;;; WD)", 1, true, 0, 0, 0),
    ("D:(D;;GA;;;WD )", 1, true, 0, 0, 0),
    ("D:(A;;GA;;;WD)", 1, true, 0, 0, GENERIC_ALL),
    ("D:(A;;1;;;WD)", 1, true, 0, 0, 1),
    ("D:(A;;020000000000;;;WD)", 1, true, 0, 0, GENERIC_READ),
    ("D:(A;;0X40000000;;;WD)", 1, true, 0, 0, GENERIC_WRITE),
    (
        "D:(A;;GRGWGX;;;WD)",
        1,
        true,
        0,
        0,
        GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE,
    ),
    (
        "D:(A;;RCSDWDWO;;;WD)",
        1,
        true,
        0,
        0,
        READ_CONTROL | DELETE | WRITE_DAC | WRITE_OWNER,
    ),
    ("D:(A;;RPWPCCDCLCSWLODTCR;;;WD)", 1, true, 0, 0, 0),
    ("D:(A;;FAFRFWFX;;;WD)", 1, true, 0, 0, 0),
    ("D:(A;;KAKRKWKX;;;WD)", 1, true, 0, 0, 0),
    ("D:(A;;0xFFFFFFFF;;;WD)", 1, true, 0, 0, 0),
    ("S:(AU;;0xFFFFFFFF;;;WD)", 1, true, 0, 0, 0),
    ("S:(AU;;0xDeAdBeEf;;;WD)", 1, true, 0, 0, 0),
    ("S:(AU;;GR0xFFFFFFFF;;;WD)", 1, true, 0, 0, 0),
    ("S:(AU;;0xFFFFFFFFGR;;;WD)", 1, true, 0, 0, 0),
    ("S:(AU;;0xFFFFFGR;;;WD)", 1, true, 0, 0, 0),
    ("D:(A;;ROB;;;WD)", 1, false, 1336, 0, 0),
    ("", 1, true, 0, 0, 0),
    ("D:(D;;GA;;;S-1-0-0)", 1, true, 0, 0, 0),
    ("D:(D;;GA;;;WDANDSUCH)", 1, false, 1336, 0, 0),
    ("D:(D;;GA;;;Nonexistent account)", 1, false, 1336, 1337, 0),
];

#[test]
fn wine_cssd_table() {
    in_own_process(concat!(module_path!(), "::wine_cssd_table"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        for (i, &(s, revision, ok, gle, alt, mask)) in CSSD.iter().enumerate() {
            let (ret, got, sd) = convert_a(ctx, s, revision);
            assert_eq!(ret, ok, "({i:02}) {s:?}: last error {got}");
            if !ok {
                assert!(
                    got == gle || (alt != 0 && got == alt),
                    "({i:02}) {s:?}: last error {got}"
                );
                continue;
            }
            if mask != 0 {
                // The DACL or SACL right after the 20-byte header; its first ACE after its 8.
                assert_eq!(ctx.memory.read::<u8>(sd + 20), 2, "({i:02}) AclRevision");
                assert_eq!(
                    ctx.memory.read::<u32>(sd + 20 + 8 + 4),
                    mask,
                    "({i:02}) Mask"
                );
            }
            assert_eq!(LocalFree(ctx, sd), 0);
        }
    });
}

#[test]
fn wine_null_blank_and_lists() {
    in_own_process(
        concat!(module_path!(), "::wine_null_blank_and_lists"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // NULL string, A: ERROR_INVALID_PARAMETER (todo_wine: Wine leaves the last error).
            set_last_error(0xdead_beef);
            assert!(!ConvertStringSecurityDescriptorToSecurityDescriptorA(
                ctx, 0, 0xdeadbeef, PSD, 0
            ));
            assert_eq!(GetLastError(ctx), 87);
            set_last_error(0xdead_beef);
            assert!(!ConvertStringSecurityDescriptorToSecurityDescriptorW(
                ctx, 0, 0xdeadbeef, PSD, 0
            ));
            assert_eq!(GetLastError(ctx), 87);
            // A NULL descriptor pointer, before the revision is looked at.
            put_a(ctx, "D:(A;;ROB;;;WD)");
            for revision in [0xdeadbeef, SDDL_REVISION_1] {
                set_last_error(0xdead_beef);
                assert!(!ConvertStringSecurityDescriptorToSecurityDescriptorA(
                    ctx, STR, revision, 0, 0
                ));
                assert_eq!(GetLastError(ctx), 87);
            }
            // An empty W string.
            put_w(ctx, "");
            assert!(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                ctx,
                STR,
                SDDL_REVISION_1,
                PSD,
                0
            ));
            assert_eq!(LocalFree(ctx, ctx.memory.read::<u32>(PSD)), 0);

            let (ret, _, sd) = convert_a(
                ctx,
                "D:P(A;;GRGW;;;BA)(A;;GRGW;;;S-1-5-21-0-0-0-1000)S:(ML;;NWNR;;;S-1-16-12288)",
                1,
            );
            assert!(ret);
            assert_eq!(LocalFree(ctx, sd), 0);

            let (ret, _, sd) = convert_a(
                ctx,
                "D: (D;OICI;GA;;;BG) (D;OICI;GA;;;AN) (A;OICI;GAGRGWGX;;;AU) (A;OICI;GA;;;BA)",
                1,
            );
            assert!(ret);
            assert_eq!(ctx.memory.read::<u16>(sd + 20 + 2), 96, "AclSize");
            assert_eq!(ctx.memory.read::<u16>(sd + 20 + 4), 4, "AceCount");
            assert_eq!(LocalFree(ctx, sd), 0);

            // Empty DACL and SACL: the header and an ACL of no ACEs.
            for s in ["D:", "S:"] {
                ctx.memory.write::<u32>(SIZE, 0);
                let (ret, gle, sd) = convert_a(ctx, s, 1);
                assert!(ret, "{s}: {gle}");
                assert_eq!(ctx.memory.read::<u32>(SIZE), 20 + 8, "{s}");
                if s == "D:" {
                    assert_eq!(ctx.memory.read::<u8>(sd + 20), 2, "AclRevision");
                }
                assert_eq!(ctx.memory.read::<u8>(sd + 21), 0, "Sbz1");
                assert_eq!(ctx.memory.read::<u16>(sd + 22), 8, "AclSize");
                assert_eq!(ctx.memory.read::<u16>(sd + 24), 0, "AceCount");
                assert_eq!(ctx.memory.read::<u16>(sd + 26), 0, "Sbz2");
                assert_eq!(LocalFree(ctx, sd), 0);
            }
        },
    );
}

/// profile.c 546's descriptor, byte for byte: the header (revision 1; SE_SELF_RELATIVE,
/// SE_DACL_PRESENT, SE_DACL_PROTECTED (P), SE_DACL_AUTO_INHERITED (AI); no owner, group or
/// SACL; the DACL at 20), the ACL (revision 2, 8 + 20 bytes, 1 ACE) and an ACCESS_ALLOWED_ACE of
/// mask 0x1200a9 for Everyone (S-1-1-0).
#[test]
fn profile_everyone_readonly() {
    in_own_process(
        concat!(module_path!(), "::profile_everyone_readonly"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (ret, gle, sd) = convert_a(ctx, "D:PAI(A;;0x1200a9;;;WD)", SDDL_REVISION_1);
            assert!(ret, "{gle}");
            assert_eq!(ctx.memory.read::<u32>(SIZE), 48);
            let bytes: Vec<u8> = (0..48).map(|k| ctx.memory.read::<u8>(sd + k)).collect();
            #[rustfmt::skip]
        let want: [u8; 48] = [
            1, 0, 0x04, 0x94, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 0, 0, 0,
            2, 0, 28, 0, 1, 0, 0, 0,
            0, 0, 20, 0, 0xa9, 0x00, 0x12, 0x00,
            1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0,
        ];
            assert_eq!(bytes, want);
            assert_eq!(LocalFree(ctx, sd), 0);
        },
    );
}

/// Owner and group SIDs, and a SACL's flags as its own control bits (Microsoft's "Security
/// Descriptor String Format": P, AR and AI set SE_SACL_PROTECTED, SE_SACL_AUTO_INHERIT_REQ
/// and SE_SACL_AUTO_INHERITED in a SACL).
#[test]
fn owner_group_and_sacl_flags() {
    in_own_process(
        concat!(module_path!(), "::owner_group_and_sacl_flags"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (ret, gle, sd) = convert_a(ctx, "O:BAG:SYS:PARAI", SDDL_REVISION_1);
            assert!(ret, "{gle}");
            // 20 + BA (16) + SY (12) + an empty ACL (8).
            assert_eq!(ctx.memory.read::<u32>(SIZE), 56);
            assert_eq!(
                ctx.memory.read::<u16>(sd + 2),
                0x8000 | 0x10 | 0x2000 | 0x200 | 0x800
            );
            assert_eq!(ctx.memory.read::<u32>(sd + 4), 20, "Owner");
            assert_eq!(ctx.memory.read::<u32>(sd + 8), 36, "Group");
            assert_eq!(ctx.memory.read::<u32>(sd + 12), 48, "Sacl");
            assert_eq!(ctx.memory.read::<u32>(sd + 16), 0, "Dacl");
            // S-1-5-32-544 and S-1-5-18.
            let sid = |at: u32, n: u32| {
                (0..n)
                    .map(|k| ctx.memory.read::<u8>(at + k))
                    .collect::<Vec<u8>>()
            };
            assert_eq!(
                sid(sd + 20, 16),
                [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 2, 0, 0]
            );
            assert_eq!(sid(sd + 36, 12), [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]);
            assert_eq!(LocalFree(ctx, sd), 0);
            // Owner strings are found case-insensitively; an S- string's numbers too.
            let (ret, gle, sd) = convert_a(ctx, "O:ba", 1);
            assert!(ret, "{gle}");
            assert_eq!(LocalFree(ctx, sd), 0);
            let (ret, gle, sd) = convert_a(ctx, "O:S-1-0x5-32-544", 1);
            assert!(ret, "{gle}");
            assert_eq!(ctx.memory.read::<u8>(sd + 20 + 7), 5);
            assert_eq!(LocalFree(ctx, sd), 0);
            // A bad owner SID is ERROR_INVALID_SID (not wrapped as an ACL's error).
            assert_eq!(convert_a(ctx, "O:S-2-5-18", 1).1, 1337);
            assert_eq!(convert_a(ctx, "O:S-1-5", 1).1, 1337);
            assert_eq!(convert_a(ctx, "O:B", 1).1, 1337);
        },
    );
}

/// What Wine doesn't parse is refused as Wine refuses it, and logged with faked!.
#[test]
fn unsupported_is_faked() {
    in_own_process(concat!(module_path!(), "::unsupported_is_faked"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let base = "ConvertStringSecurityDescriptorToSecurityDescriptor: ";
        // A domain-relative constant: S-1-5-21-0-0-0-500.
        let (ret, gle, sd) = convert_a(ctx, "O:LA", 1);
        assert!(ret, "{gle}");
        assert_eq!(ctx.memory.read::<u32>(SIZE), 20 + 28);
        assert_eq!(ctx.memory.read::<u8>(sd + 21), 5, "SubAuthorityCount");
        assert_eq!(ctx.memory.read::<u32>(sd + 20 + 8), 21);
        assert_eq!(ctx.memory.read::<u32>(sd + 20 + 24), 500);
        assert_eq!(LocalFree(ctx, sd), 0);
        assert!(faked_hit(&format!("{base}a domain-relative SID constant")));
        // A constant Wine's table lacks.
        assert_eq!(convert_a(ctx, "O:RA", 1), (false, 1337, 0));
        assert!(faked_hit(&format!(
            "{base}a SID string constant Wine's table lacks"
        )));
        // Object ACEs.
        assert_eq!(convert_a(ctx, "D:(OA;;GA;;;WD)", 1), (false, 1705, 0));
        assert!(faked_hit(&format!("{base}object, conditional")));
        assert_eq!(
            convert_a(ctx, "D:(A;;CR;ab14d069-44c9-11d1-9ec7-00c04fc2d4cf;;WD)", 1),
            (false, 1336, 0)
        );
        assert!(faked_hit(&format!("{base}an ACE's object GUID")));
    });
}
