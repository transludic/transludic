//! Review of ab492846c (deusex-web issue 3490).
use crate::abi::tests::called;
use crate::win64;

/// `possible` in lib.rs: a program whose addresses aren't the host's is refused, and "without them
/// a program gets to no other" command. vulkan-1.dll exports vkGetDeviceProcAddr too, and a program
/// that didn't look at vkCreateInstance's result calls it: what it passes is no address here.
/// (In a process of its own: a pointer that is read ends it.)
#[test]
fn a_refused_program_reads_nothing_through_its_own_addresses() {
    const CHILD: &str = "VK1_REVIEW_REFUSED";
    winapi::trace::init("");
    if std::env::var_os(CHILD).is_some() {
        let mut ctx = called();
        for (i, b) in b"vkQueueSubmit\0".iter().enumerate() {
            ctx.memory.write::<u8>(0x9000 + i as u32, *b);
        }
        ctx.cpu64.regs.rcx = 0;
        ctx.cpu64.regs.rdx = 0x9000;
        win64::vkGetDeviceProcAddr(&mut ctx);
        assert_eq!(ctx.cpu64.regs.rax, 0);
        return;
    }
    let me = std::env::current_exe().expect("the test's own program");
    let name = "tests_review::a_refused_program_reads_nothing_through_its_own_addresses";
    let out = std::process::Command::new(me)
        .args([name, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("runs");
    assert!(
        out.status.success(),
        "{:?}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}
