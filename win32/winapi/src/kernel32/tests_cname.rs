//! GetComputerNameA's too-small buffer (Wine kernel32 environ.c test_GetComputerName).
use super::*;
use crate::test_util::context;

// Wine: dlls/kernel32/tests/environ.c test_GetComputerName 674-687: a size of 0 fails with
// ERROR_BUFFER_OVERFLOW (the buffer isn't touched) and gives the size needed with the NUL
// (Microsoft's documented behaviour from Vista on, and Wine's dlls/kernel32/computername.c
// GetComputerNameA); that size then succeeds, giving the length without the NUL (line 697).
#[test]
fn get_computer_name_a_buffer_overflow() {
    let mut ctx = context();
    ctx.memory.write::<u32>(0x2000, 0);
    set_last_error(0xdeadbeef);
    assert!(!GetComputerNameA(
        &mut ctx,
        crate::Ptr::new(0xdeadbeef),
        crate::Ptr::new(0x2000)
    ));
    assert_eq!(last_error(), 111); // ERROR_BUFFER_OVERFLOW
    let needed = ctx.memory.read::<u32>(0x2000);
    assert_eq!(needed, b"THESEUS".len() as u32 + 1);

    assert!(GetComputerNameA(
        &mut ctx,
        crate::Ptr::new(0x3000),
        crate::Ptr::new(0x2000)
    ));
    assert_eq!(ctx.memory.read::<u32>(0x2000), needed - 1);
    assert_eq!(ctx.memory.read_cstr(0x3000), b"THESEUS");
}
