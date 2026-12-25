use super::*;

#[test]
fn image_nt_header_valid_and_invalid_in_dbghelp_and_imagehlp() {
    let mut ctx = crate::test_util::context();
    let base: u32 = 0x2000;
    let lfanew: u32 = 0x80;

    // Valid DOS + PE header.
    crate::guest::write_bytes(&mut ctx.memory, base, b"MZ");
    crate::guest::write_bytes(&mut ctx.memory, base + 0x3c, &lfanew.to_le_bytes());
    crate::guest::write_bytes(&mut ctx.memory, base + lfanew, b"PE\0\0");

    crate::kernel32::set_last_error(0);
    assert_eq!(ImageNtHeader(&mut ctx, base), base + lfanew);
    assert_eq!(crate::kernel32::last_error(), 0);
    assert_eq!(
        crate::imagehlp::ImageNtHeader(&mut ctx, base),
        base + lfanew
    );
    assert_eq!(crate::kernel32::last_error(), 0);

    // Wrong NT signature -> NULL + ERROR_BAD_EXE_FORMAT.
    crate::guest::write_bytes(&mut ctx.memory, base + lfanew, b"NE\0\0");
    crate::kernel32::set_last_error(0);
    assert_eq!(ImageNtHeader(&mut ctx, base), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);
    crate::kernel32::set_last_error(0);
    assert_eq!(crate::imagehlp::ImageNtHeader(&mut ctx, base), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);

    // Wrapping e_lfanew -> NULL + ERROR_BAD_EXE_FORMAT.
    crate::guest::write_bytes(&mut ctx.memory, base + 0x3c, &0xffff_fff0u32.to_le_bytes());
    crate::kernel32::set_last_error(0);
    assert_eq!(ImageNtHeader(&mut ctx, base), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);

    // Out-of-bounds e_lfanew -> NULL + ERROR_BAD_EXE_FORMAT.
    crate::guest::write_bytes(&mut ctx.memory, base + 0x3c, &0x0010_0000u32.to_le_bytes());
    crate::kernel32::set_last_error(0);
    assert_eq!(ImageNtHeader(&mut ctx, base), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);

    // Wrong DOS signature -> NULL + ERROR_BAD_EXE_FORMAT.
    crate::guest::write_bytes(&mut ctx.memory, base, b"ZM");
    crate::kernel32::set_last_error(0);
    assert_eq!(ImageNtHeader(&mut ctx, base), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);

    // NULL / null-page / OOB base -> NULL + ERROR_BAD_EXE_FORMAT.
    for bad in [0u32, 0x100, 0x00ff_f000, 0xffff_ffe0] {
        crate::kernel32::set_last_error(0);
        assert_eq!(ImageNtHeader(&mut ctx, bad), 0, "bad={bad:#x}");
        assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);
        crate::kernel32::set_last_error(0);
        assert_eq!(
            crate::imagehlp::ImageNtHeader(&mut ctx, bad),
            0,
            "bad={bad:#x}"
        );
        assert_eq!(crate::kernel32::last_error(), ERROR_BAD_EXE_FORMAT);
    }
}
