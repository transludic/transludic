//! Self-modifying code under predecoded blocks (deusex-web issue 2134): a store into code the
//! interpreter has already decoded is seen at the next instruction fetched from there (Intel SDM
//! vol. 3A 8.1.3 "Handling Self- and Cross-Modifying Code"): in a block run before, in a block on
//! another page, in a block that straddles a page boundary, and in the block that is running.
//! The programs are hand-assembled at CODE (objdump -D -b binary -mi386 checked).

use super::tests::{context, run_code, serial};

const CODE: u32 = 0x10000;

fn le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// `mov eax, 1; ret` at `f`; the program calls it, patches its immediate to 2 with
/// `mov dword [f+1], 2`, and calls it again: ebx = the first result, ecx = the second.
fn patch_between_calls(f: u32) -> (u32, u32) {
    let mut code = Vec::new();
    code.push(0xba); // mov edx, f
    code.extend_from_slice(&le(f));
    code.extend_from_slice(&[0xff, 0xd2]); // call edx
    code.extend_from_slice(&[0x89, 0xc3]); // mov ebx, eax
    code.extend_from_slice(&[0xc7, 0x05]); // mov dword [f+1], 2
    code.extend_from_slice(&le(f + 1));
    code.extend_from_slice(&le(2));
    code.extend_from_slice(&[0xff, 0xd2]); // call edx
    code.extend_from_slice(&[0x89, 0xc1]); // mov ecx, eax
    code.push(0xc3); // ret
    let mut ctx = context(&code);
    let mut callee = vec![0xb8]; // mov eax, 1
    callee.extend_from_slice(&le(1));
    callee.push(0xc3); // ret
    ctx.memory[f..][..callee.len()].copy_from_slice(&callee);
    run_code(&mut ctx);
    (ctx.cpu.regs.ebx, ctx.cpu.regs.ecx)
}

#[test]
fn store_into_a_block_run_before_same_page() {
    let _serial = serial();
    assert_eq!(patch_between_calls(CODE + 0x100), (1, 2));
}

#[test]
fn store_into_a_block_run_before_other_page() {
    let _serial = serial();
    assert_eq!(patch_between_calls(CODE + 0x3000), (1, 2));
}

#[test]
fn store_into_a_block_straddling_pages() {
    let _serial = serial();
    // `mov eax, imm32` at 0x...fff: its opcode on one page, the patched immediate on the next.
    assert_eq!(patch_between_calls(CODE + 0x1fff), (1, 2));
}

/// A store into the next instruction of the running block: the new bytes run.
#[test]
fn store_into_the_running_block() {
    let _serial = serial();
    // mov byte [L+1], 7; L: mov eax, 1; ret
    let l = CODE + 7;
    let mut code = vec![0xc6, 0x05];
    code.extend_from_slice(&le(l + 1));
    code.push(0x07);
    code.push(0xb8);
    code.extend_from_slice(&le(1));
    code.push(0xc3);
    let mut ctx = context(&code);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 7);
}

/// rep stosb over the next instruction of the running block: it becomes nops.
#[test]
fn string_store_into_the_running_block() {
    let _serial = serial();
    // mov eax, 0x90; mov edi, L; mov ecx, 5; cld; rep stosb; L: mov eax, 1; ret
    let l = CODE + 5 + 5 + 5 + 1 + 2;
    let mut code = vec![0xb8];
    code.extend_from_slice(&le(0x90));
    code.push(0xbf);
    code.extend_from_slice(&le(l));
    code.push(0xb9);
    code.extend_from_slice(&le(5));
    code.extend_from_slice(&[0xfc, 0xf3, 0xaa]);
    code.push(0xb8);
    code.extend_from_slice(&le(1));
    code.push(0xc3);
    let mut ctx = context(&code);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 0x90);
}

/// A push over the next instruction of the running block (the stack pointed into code).
#[test]
fn push_into_the_running_block() {
    let _serial = serial();
    // mov ebp, esp; mov esp, L+5; push 0x02eb; L: mov eax, 1; mov esp, ebp; ret
    // push imm32 at L+5-4 = L+1 rewrites `mov eax, 1` to b8 eb 02 00 00: eax = 0x2eb.
    let l = CODE + 2 + 5 + 5;
    let mut code = vec![0x89, 0xe5, 0xbc];
    code.extend_from_slice(&le(l + 5));
    code.push(0x68);
    code.extend_from_slice(&le(0x02eb));
    code.push(0xb8);
    code.extend_from_slice(&le(1));
    code.extend_from_slice(&[0x89, 0xec, 0xc3]);
    let mut ctx = context(&code);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 0x02eb);
}

/// A loop whose body patches itself on every pass: each pass runs the bytes the one before left
/// (L's bytes differ on every pass, so its block is decoded again each time).
#[test]
fn loop_patching_its_own_body() {
    let _serial = serial();
    // xor ebx, ebx; mov ecx, 3
    // L: add ebx, 1          (83 c3 01)
    //    add byte [L+2], 1   (80 05 L+2 01)
    //    dec ecx; jnz L; ret
    let l = CODE + 2 + 5;
    let mut code = vec![0x31, 0xdb, 0xb9];
    code.extend_from_slice(&le(3));
    code.extend_from_slice(&[0x83, 0xc3, 0x01, 0x80, 0x05]);
    code.extend_from_slice(&le(l + 2));
    code.extend_from_slice(&[0x01, 0x49, 0x75, 0xf3, 0xc3]);
    let mut ctx = context(&code);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.ebx, 1 + 2 + 3);
}

/// A block patching another block that it is linked to (Block::succ): `jmp B` reaches B through
/// L's link, which must still see B's new bytes. B's immediate goes 2, 3, 4 over three passes.
#[test]
fn store_into_a_linked_successor() {
    let _serial = serial();
    // xor ebx, ebx; mov ecx, 3
    // L: add byte [B+2], 1   (80 05 B+2 01)
    //    jmp B               (eb 00)
    // B: add ebx, 1          (83 c3 01)
    //    dec ecx; jnz L; ret
    let b = CODE + 16;
    let mut code = vec![0x31, 0xdb, 0xb9];
    code.extend_from_slice(&le(3));
    code.extend_from_slice(&[0x80, 0x05]);
    code.extend_from_slice(&le(b + 2));
    code.extend_from_slice(&[0x01, 0xeb, 0x00, 0x83, 0xc3, 0x01, 0x49, 0x75, 0xf1, 0xc3]);
    assert_eq!(code.len(), 23);
    let mut ctx = context(&code);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.ebx, 2 + 3 + 4);
}
