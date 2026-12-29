//! Expected values: Microsoft's "x64 calling convention" (parameter passing, return values).
use super::*;
use runtime::{CPU, CodeMap, Memory};

pub const SP: u32 = 0x8000;
const RET: u32 = 0x4000;

fn back(_: &mut Context) -> Cont {
    unreachable!("the tests only look at where a function returns to")
}

/// A 64-bit program that has just called a function.
pub fn called() -> Context {
    static BLOCKS: [(u32, runtime::ContFn); 1] = [(RET, back)];
    called_in(&BLOCKS)
}

/// The same for a program of these functions.
pub fn called_in(blocks: &'static [(u32, runtime::ContFn)]) -> Context {
    let mut memory = Memory::leak_new(0x1_0000);
    memory.null_page = false;
    let blocks = CodeMap::made(blocks);
    let mut ctx = Context::new(CPU::default(), 0, 1, memory, blocks, CodeMap::EMPTY);
    ctx.cpu.long_mode = true;
    ctx.cpu64.regs.rsp = u64::from(SP);
    ctx.memory.write::<u64>(SP, u64::from(RET));
    ctx
}

fn context() -> Context {
    let mut ctx = called();
    ctx.cpu64.regs.rcx = 0xaaaa_bbbb_0000_0001;
    ctx.cpu64.regs.rdx = 0x2222_2222_2222_2222;
    ctx.cpu64.regs.r8 = 3;
    ctx.cpu64.regs.r9 = 0xffff_ffff_ffff_fffc;
    // The return address, 32 bytes for the register arguments, then the fifth and sixth.
    ctx.memory.write::<u64>(SP + 40, 0x5555_5555_5555_5555);
    ctx.memory
        .write::<u64>(SP + 48, 0xdead_beef_0000_0000 | u64::from(6.5f32.to_bits()));
    ctx
}

#[test]
fn integers_and_pointers_come_from_registers_then_the_stack() {
    let ctx = context();
    let mut a = Arguments::of(&ctx);
    // The upper half of a 32-bit argument isn't zero by the convention: it means nothing.
    assert_eq!(a.next::<u32>(), 1);
    assert_eq!(a.next::<*const u8>() as u64, 0x2222_2222_2222_2222);
    assert_eq!(a.next::<u64>(), 3);
    assert_eq!(a.next::<i32>(), -4);
    assert_eq!(a.next::<u64>(), 0x5555_5555_5555_5555);
    assert_eq!(a.next::<f32>(), 6.5);
}

/// vkCmdSetDepthBias(commandBuffer, float, float, float): "the position decides the register".
#[test]
fn floats_come_from_the_xmm_register_of_their_position() {
    let mut ctx = context();
    for (i, v) in [9.0f32, 0.25, -1.0, 1e10].into_iter().enumerate() {
        ctx.cpu64.xmm[i] = 0x7777 << 64 | u128::from(v.to_bits());
    }
    let mut a = Arguments::of(&ctx);
    assert_eq!(a.next::<u64>(), 0xaaaa_bbbb_0000_0001);
    assert_eq!(a.next::<f32>(), 0.25);
    assert_eq!(a.next::<f32>(), -1.0);
    assert_eq!(a.next::<f32>(), 1e10);
}

#[test]
fn results_go_to_rax_and_only_the_return_address_leaves_the_stack() {
    let mut ctx = context();
    ctx.cpu64.regs.rax = 77;
    ().put(&mut ctx);
    assert_eq!(ctx.cpu64.regs.rax, 77);
    VK_ERROR_INCOMPATIBLE_DRIVER.put(&mut ctx);
    assert_eq!(ctx.cpu64.regs.rax as u32 as i32, -9);
    0x1234_5678_9abc_def0u64.put(&mut ctx);
    assert_eq!(ctx.cpu64.regs.rax, 0x1234_5678_9abc_def0);
    PFN_vkVoidFunction::None.put(&mut ctx);
    assert_eq!(ctx.cpu64.regs.rax, 0);
    assert!(std::ptr::fn_addr_eq(
        leave(&mut ctx).0,
        back as runtime::ContFn
    ));
    assert_eq!(ctx.cpu64.regs.rsp, u64::from(SP) + 8);
}
