//! NtQuerySystemInformation (basic and performance classes) and NtQueryInformationProcess
//! (ProcessVmCounters), and GlobalMemoryStatusEx's figures derived from them.
// Ported from Wine's dlls/kernel32/tests/heap.c test_GlobalMemoryStatus (3632-3670): the
// three queries succeed with nonzero page counts and addresses, and GlobalMemoryStatusEx is
// those figures in bytes (Wine: dlls/kernelbase/memory.c GlobalMemoryStatusEx). Sizes and
// the unknown-class status: Wine's dlls/ntdll/unix/system.c NtQuerySystemInformation and
// dlls/ntdll/unix/process.c NtQueryInformationProcess.
use super::*;
use crate::test_util::context;

const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;
const CURRENT_PROCESS: u32 = 0xffff_ffff;

#[test]
fn system_basic_and_performance_information() {
    let mut ctx = context();
    let (basic, perf, vmc, len) = (0x2000u32, 0x2100u32, 0x2300u32, 0x2400u32);
    let rd = |ctx: &Context, a: u32| ctx.memory.read::<u32>(a);

    // SystemBasicInformation (0): exactly sizeof(SYSTEM_BASIC_INFORMATION), 44 on 32-bit.
    assert_eq!(
        NtQuerySystemInformation(&mut ctx, 0, basic, 44, len),
        STATUS_SUCCESS
    );
    assert_eq!(rd(&ctx, len), 44);
    assert_eq!(
        NtQuerySystemInformation(&mut ctx, 0, basic, 48, len),
        STATUS_INFO_LENGTH_MISMATCH
    );
    assert_eq!(rd(&ctx, len), 44);
    let page_size = rd(&ctx, basic + 8);
    let phys_pages = rd(&ctx, basic + 12);
    let (lowest, highest) = (rd(&ctx, basic + 28), rd(&ctx, basic + 32));
    assert_ne!(page_size, 0); // heap.c:3643
    assert_ne!(phys_pages, 0); // 3644
    assert_ne!(highest, 0); // 3645
    assert_ne!(lowest, 0); // 3646

    // SystemPerformanceInformation (2): at least sizeof (312); the test passes 16 more.
    assert_eq!(
        NtQuerySystemInformation(&mut ctx, 2, perf, 312 + 16, len),
        STATUS_SUCCESS
    );
    assert_eq!(rd(&ctx, len), 312);
    assert_eq!(
        NtQuerySystemInformation(&mut ctx, 2, perf, 311, 0),
        STATUS_INFO_LENGTH_MISMATCH
    );
    let avail_pages = rd(&ctx, perf + 0x2c);
    let committed = rd(&ctx, perf + 0x30);
    let commit_limit = rd(&ctx, perf + 0x34);
    assert_ne!(committed, 0); // 3647
    assert_ne!(commit_limit, 0); // 3648
    assert_ne!(avail_pages, 0); // 3649

    // ProcessVmCounters (3) of the current process: VM_COUNTERS_EX (48 bytes).
    assert_eq!(
        NtQueryInformationProcess(&mut ctx, HANDLE::from_raw(CURRENT_PROCESS), 3, vmc, 48, len),
        STATUS_SUCCESS
    );
    assert_eq!(rd(&ctx, len), 48);
    let working_set = rd(&ctx, vmc + 16);

    // Unknown classes.
    assert_eq!(
        NtQuerySystemInformation(&mut ctx, 0x7fff, basic, 44, len),
        STATUS_INVALID_INFO_CLASS
    );
    assert_eq!(rd(&ctx, len), 0);
    assert_eq!(
        NtQueryInformationProcess(
            &mut ctx,
            HANDLE::from_raw(CURRENT_PROCESS),
            0x7fff,
            vmc,
            48,
            0
        ),
        STATUS_INVALID_INFO_CLASS
    );

    // GlobalMemoryStatusEx is those figures (heap.c:3663-3670).
    let ms = 0x2500;
    ctx.memory.write::<u32>(ms, 64);
    assert!(crate::kernel32::GlobalMemoryStatusEx(&mut ctx, ms));
    let rd64 = |ctx: &Context, a: u32| ctx.memory.read::<u64>(a);
    let page = page_size as u64;
    let (total_phys, avail_phys) = (rd64(&ctx, ms + 8), rd64(&ctx, ms + 16));
    assert_eq!(total_phys, phys_pages as u64 * page); // 3664
    assert_eq!(avail_phys, avail_pages as u64 * page); // 3665
    assert_eq!(rd64(&ctx, ms + 24), commit_limit as u64 * page); // 3666
    assert_eq!(
        rd64(&ctx, ms + 32),
        (commit_limit - committed) as u64 * page
    ); // 3667
    let total_virtual = (highest - lowest) as u64 + 1;
    assert_eq!(rd64(&ctx, ms + 40), total_virtual); // 3668
    assert!(rd64(&ctx, ms + 48) <= total_virtual - working_set as u64); // 3669
    assert_eq!(rd64(&ctx, ms + 56), 0); // 3670
    let load = (total_phys - avail_phys) / (total_phys / 100);
    assert_eq!(rd(&ctx, ms + 4) as u64, load); // 3663
}

/// ProcessVmCounters writes min(size, 48) bytes, never past the caller's buffer (Wine's
/// process.c:1220 memcpy(info, &pvmi, min(size, sizeof(pvmi)))); PrivateUsage is filled only
/// for size >= 48; ReturnLength is 44 for 44, else 48; sizes other than 44/48 are
/// STATUS_INFO_LENGTH_MISMATCH.
#[test]
fn process_vm_counters_copies_at_most_size() {
    let mut ctx = context();
    let (vmc, len) = (0x2300u32, 0x2400u32);
    for size in 44u32..=48 {
        for i in 0..64 {
            ctx.memory.write::<u8>(vmc + i, 0xcc);
        }
        let status = NtQueryInformationProcess(
            &mut ctx,
            HANDLE::from_raw(CURRENT_PROCESS),
            3,
            vmc,
            size,
            len,
        );
        let want = if size == 44 || size == 48 {
            STATUS_SUCCESS
        } else {
            STATUS_INFO_LENGTH_MISMATCH
        };
        assert_eq!(status, want, "size {size}");
        assert_eq!(
            ctx.memory.read::<u32>(len),
            if size == 44 { 44 } else { 48 }
        );
        for i in size..64 {
            assert_eq!(
                ctx.memory.read::<u8>(vmc + i),
                0xcc,
                "size {size}: byte {i} overwritten"
            );
        }
        if size < 48 {
            for i in 44..size {
                assert_eq!(
                    ctx.memory.read::<u8>(vmc + i),
                    0,
                    "size {size}: PrivateUsage byte {i}"
                );
            }
        }
    }
}
