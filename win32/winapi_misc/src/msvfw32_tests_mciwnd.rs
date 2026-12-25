// provenance: clean
//! Unit tests for msvfw32!MCIWndCreate{,A,W} cdecl calling convention (A5-01).

use super::*;

fn call_abi(
    ctx: &mut Context,
    wrapper: fn(&mut Context) -> runtime::Cont,
    args: [u32; 4],
) -> (u32, u32) {
    let sp0 = 0x4000u32;
    let ret_addr = runtime::RETURN_FROM_X86_ADDR32;
    ctx.memory.write::<u32>(sp0, ret_addr);
    for (i, a) in args.iter().enumerate() {
        ctx.memory
            .write::<u32>(sp0.wrapping_add(((i + 1) * 4) as u32), *a);
    }
    ctx.cpu.regs.esp = sp0;
    let _ = wrapper(ctx);
    (ctx.cpu.regs.esp, ctx.cpu.regs.eax)
}

#[test]
fn mciwnd_create_is_cdecl_and_exports_a_w_plain() {
    let mut ctx = crate::test_util::context();
    crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"intro.avi\0");
    let wide: Vec<u16> = "intro.avi\0".encode_utf16().collect();
    for (i, &c) in wide.iter().enumerate() {
        ctx.memory
            .write::<u16>(0x2100u32.wrapping_add((i * 2) as u32), c);
    }

    // cdecl pops only the 4-byte return address, leaving caller's 16 bytes of args on stack.
    let (esp_a, eax_a) = call_abi(&mut ctx, MCIWndCreateA_stdcall, [0, 0, 4, 0x2000]);
    assert_eq!(esp_a, 0x4004);
    assert_eq!(eax_a, 0);

    let (esp_plain, eax_plain) = call_abi(&mut ctx, MCIWndCreate_stdcall, [0, 0, 4, 0x2000]);
    assert_eq!(esp_plain, 0x4004);
    assert_eq!(eax_plain, 0);

    let (esp_w, eax_w) = call_abi(&mut ctx, MCIWndCreateW_stdcall, [0, 0, 4, 0x2100]);
    assert_eq!(esp_w, 0x4004);
    assert_eq!(eax_w, 0);

    // Null filename and out-of-bounds filename do not panic.
    assert_eq!(MCIWndCreate(&mut ctx, 0, 0, 0, 0), 0);
    assert_eq!(MCIWndCreateW(&mut ctx, 0, 0, 0, 0), 0);
    assert_eq!(MCIWndCreateW(&mut ctx, 0, 0, 0, 0xffff_f000), 0);
}
