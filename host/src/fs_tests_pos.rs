//! In-memory files at positions the guest chose (issue 958): SetFilePointerEx can put a file's
//! position anywhere, and a write there must fail as a full disk does, not wrap, truncate the
//! position to 32 bits, or abort on the allocation.
use super::{MEM_FILE_MAX, mem_read_at, mem_set_len, mem_write_at};

#[test]
fn write_past_the_end_grows_with_zeros() {
    let mut data = vec![1u8; 4];
    assert_eq!(mem_write_at(&mut data, 6, &[7, 8]).unwrap(), 2);
    assert_eq!(data, [1, 1, 1, 1, 0, 0, 7, 8]);
    assert_eq!(mem_write_at(&mut data, 1, &[9]).unwrap(), 1);
    assert_eq!(data, [1, 9, 1, 1, 0, 0, 7, 8]);
}

#[test]
fn write_where_pos_plus_len_wraps_fails() {
    let mut data = vec![0u8; 16];
    // On wasm32 0xFFFF_FF00 + 0x200 wrapped to 0x100 and sliced [0xFFFF_FF00..0x100]: a panic.
    assert!(mem_write_at(&mut data, u64::MAX - 0x10, &[0; 0x200]).is_err());
    assert!(mem_write_at(&mut data, u64::MAX, &[1]).is_err());
    assert_eq!(data, [0; 16], "unchanged");
}

#[test]
fn write_past_the_largest_file_fails_without_allocating() {
    let mut data = vec![0u8; 16];
    // A position of 4 GiB and more: cut to 32 bits on wasm32 it wrote at the low offset.
    let err = mem_write_at(&mut data, MEM_FILE_MAX, &[1]).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::StorageFull);
    assert!(mem_write_at(&mut data, (1 << 32) + 4, &[1, 2]).is_err());
    assert!(mem_write_at(&mut data, 1 << 62, &[1]).is_err());
    assert_eq!(
        data, [0; 16],
        "unchanged: nothing written at a wrapped offset"
    );
}

#[test]
fn read_at_or_past_the_end_reads_nothing() {
    let data = [1u8, 2, 3, 4];
    let mut buf = [0u8; 8];
    assert_eq!(mem_read_at(&data, 2, &mut buf), 2);
    assert_eq!(buf[..2], [3, 4]);
    assert_eq!(mem_read_at(&data, 4, &mut buf), 0);
    // A position of 4 GiB + 1 read at offset 1 once cut to 32 bits.
    assert_eq!(mem_read_at(&data, (1 << 32) + 1, &mut buf), 0);
    assert_eq!(mem_read_at(&data, u64::MAX, &mut buf), 0);
}

#[test]
fn set_len_past_the_largest_file_fails() {
    let mut data = vec![1u8; 4];
    mem_set_len(&mut data, 8).unwrap();
    assert_eq!(data, [1, 1, 1, 1, 0, 0, 0, 0]);
    mem_set_len(&mut data, 2).unwrap();
    assert_eq!(data, [1, 1]);
    // SetEndOfFile at 4 GiB and more: cut to 32 bits on wasm32 it truncated the file.
    assert!(mem_set_len(&mut data, (1 << 32) + 1).is_err());
    assert!(mem_set_len(&mut data, u64::MAX).is_err());
    assert_eq!(data, [1, 1], "unchanged");
}
