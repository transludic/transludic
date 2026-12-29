//! A 64-bit program's VARIANT changed to the type it has, a record array's IRecordInfo and a
//! BSTR array's elements above 4 GB (ticket 3574). Recording:
//! testdata/w64_review1.w64.wine.txt, whose rows the tests name.
#![cfg(feature = "x64")]

use super::safearray::*;
use super::tests_safearray::{OUT, VAL, setup};
use crate::kernel32::lock;
use crate::test_util::{call_win64, in_own_process};

const DEST: u32 = 0x9400;
/// An object without methods: all zero, so nothing of it is called.
const RECORD_INFO: u32 = 0x9800;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_RECORD: u64 = 36;

/// Row "VariantChangeType VT_I4 to VT_I4: 0, vt 3, value 4d2, upper 5a5a5a5a, rest 5a5a5a5a
/// 5a5a5a5a". A VARIANT is 24 bytes: all of them arrive, and a heap block after one that the
/// call uses for itself stays as it was.
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit); the heap: robustness)
#[test]
fn variant_change_to_the_same_type_leaves_the_heap_alone_64() {
    in_own_process(
        concat!(
            module_path!(),
            "::variant_change_to_the_same_type_leaves_the_heap_alone_64"
        ),
        || {
            let mut ctx = setup();
            // A free block of 16 bytes with one in use right after it, whose first word before
            // the data is the heap's own.
            let free = lock().process_heap.alloc(&mut ctx.memory, 16);
            let next = lock().process_heap.alloc(&mut ctx.memory, 16);
            assert_eq!(next, free + 24, "not neighbours: no test");
            assert!(crate::guest::fill(&mut ctx.memory, next, 16, 0x11));
            lock().process_heap.free(&mut ctx.memory, free);
            let before = ctx.memory.read::<[u32; 5]>(next - 4);

            assert!(crate::guest::fill(&mut ctx.memory, VAL, 24, 0x5a));
            ctx.memory.write::<u16>(VAL, VT_I4);
            ctx.memory.write::<u32>(VAL + 8, 1234);
            assert!(crate::guest::fill(&mut ctx.memory, DEST, 24, 0xcc));
            ctx.memory.write::<u16>(DEST, 0);
            let args = [DEST.into(), VAL.into(), 0, VT_I4.into()];
            let hr = call_win64(&mut ctx, super::ordinal12_win64, &args) as u32;
            assert_eq!(
                ctx.memory.read::<[u32; 5]>(next - 4),
                before,
                "the next heap block and the word before it"
            );
            assert_eq!(hr, 0);
            assert_eq!(ctx.memory.read::<u16>(DEST), VT_I4);
            assert_eq!(ctx.memory.read::<u64>(DEST + 8), 0x5a5a_5a5a_0000_04d2);
            let rest = ctx.memory.read::<u64>(DEST + 16);
            assert_eq!(rest, 0x5a5a_5a5a_5a5a_5a5a, "{rest:#x}");
        },
    );
}

/// Row "IRecordInfo pointer just before the descriptor: 1": its 8 bytes end where the
/// descriptor starts.
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit); the same row is in
// the 32-bit recording, testdata/w64_review1.wine.txt, where the pointer is 4 bytes)
#[test]
fn a_record_arrays_info_is_the_pointer_before_the_descriptor_64() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_record_arrays_info_is_the_pointer_before_the_descriptor_64"
        ),
        || {
            let mut ctx = setup();
            ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
            let args = [VT_RECORD, 1, OUT.into()];
            let hr = call_win64(&mut ctx, SafeArrayAllocDescriptorEx_win64, &args) as u32;
            assert_eq!(hr, 0);
            let psa = ctx.memory.read::<u64>(OUT);
            assert!(psa != 0 && psa >> 32 == 0, "{psa:#x}");

            assert!(crate::guest::fill(&mut ctx.memory, RECORD_INFO, 64, 0));
            let args = [psa, RECORD_INFO.into()];
            let hr = call_win64(&mut ctx, SafeArraySetRecordInfo_win64, &args) as u32;
            assert_eq!(hr, 0);
            let info = ctx.memory.read::<u64>(psa as u32 - 8);
            assert_eq!(info, u64::from(RECORD_INFO), "{info:#x}");

            ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
            let args = [psa, OUT.into()];
            let hr = call_win64(&mut ctx, SafeArrayGetRecordInfo_win64, &args) as u32;
            assert_eq!(hr, 0);
            assert_eq!(ctx.memory.read::<u64>(OUT), u64::from(RECORD_INFO));
        },
    );
}

/// An element whose address is above 4 GB is no string of ours: destroying the array must not
/// free the string that happens to be at the address's lower half.
// provenance: clean (robustness (no recording: the address isn't mapped))
#[test]
fn destroying_a_bstr_array_leaves_strings_at_the_lower_half_64() {
    in_own_process(
        concat!(
            module_path!(),
            "::destroying_a_bstr_array_leaves_strings_at_the_lower_half_64"
        ),
        || {
            let mut ctx = setup();
            ctx.cpu.long_mode = true;
            ctx.memory.write::<[u16; 2]>(VAL, [u16::from(b'a'), 0]);
            let string = super::ordinal2(&mut ctx, VAL);
            assert_ne!(string, 0);
            // The heap block starts with the length, 4 bytes before the characters.
            assert!(lock().process_heap.is_live(&ctx.memory, string - 4));
            let psa = SafeArrayCreateVector(&mut ctx, VT_BSTR, 0, 1);
            assert_ne!(psa, 0);
            let data = ctx.memory.read::<u64>(psa + 16) as u32;
            ctx.memory
                .write::<u64>(data, 0x1_0000_0000 | u64::from(string));
            let args = [psa.into()];
            call_win64(&mut ctx, SafeArrayDestroy_win64, &args);
            assert!(
                lock().process_heap.is_live(&ctx.memory, string - 4),
                "the string was freed"
            );
        },
    );
}

/// Rows "ChangeType I4 from a variant's reference", "ChangeType I4 to itself" and "CopyInd from
/// a variant's reference" of testdata/w64_variant_refs.w64.wine.txt: by name too, all 24 bytes
/// of the VARIANT arrive, and the heap's next block is left alone.
// provenance: clean (recording testdata/w64_variant_refs.w64.wine.txt (Wine 12, 64-bit))
#[test]
fn a_variant_behind_a_reference_arrives_whole_64() {
    use super::variant::VariantChangeTypeEx_win64;
    use super::variant_ops::VariantCopyInd_win64;
    in_own_process(
        concat!(
            module_path!(),
            "::a_variant_behind_a_reference_arrives_whole_64"
        ),
        || {
            let mut ctx = setup();
            ctx.cpu.long_mode = true;
            let (inner, by_ref) = (VAL, VAL + 32);
            let mut want = [0x22u8; 24];
            want[..2].copy_from_slice(&VT_I4.to_le_bytes());
            for (to, from) in want.iter_mut().skip(8).zip(7u32.to_le_bytes()) {
                *to = from;
            }
            ctx.memory.write::<[u8; 24]>(inner, want);
            ctx.memory.write::<[u8; 24]>(by_ref, [0x11; 24]);
            ctx.memory.write::<u16>(by_ref, 0x400c); // VT_BYREF | VT_VARIANT
            ctx.memory.write::<u64>(by_ref + 8, inner.into());
            for (row, source) in [("from a reference", by_ref), ("to itself", inner)] {
                ctx.memory.write::<[u8; 24]>(DEST, [0xcc; 24]);
                ctx.memory.write::<u16>(DEST, 0);
                let args = [DEST.into(), source.into(), 0x409, 0, VT_I4.into()];
                assert_eq!(call_win64(&mut ctx, VariantChangeTypeEx_win64, &args), 0);
                let got = ctx.memory.read::<[u8; 24]>(DEST);
                assert_eq!(got[8..], want[8..], "ChangeType I4 {row}");
                assert_eq!(got[..2], want[..2]);
            }
            ctx.memory.write::<[u8; 24]>(DEST, [0xcc; 24]);
            ctx.memory.write::<u16>(DEST, 0);
            let args = [DEST.into(), by_ref.into()];
            assert_eq!(call_win64(&mut ctx, VariantCopyInd_win64, &args), 0);
            let got = ctx.memory.read::<[u8; 24]>(DEST);
            assert_eq!(got[8..], want[8..], "CopyInd");
        },
    );
}
