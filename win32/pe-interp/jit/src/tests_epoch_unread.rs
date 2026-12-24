//! A Jit that skips no code check by the code epoch (THESEUS_JIT_CODE_EPOCH=0, translated
//! functions beside it, the difftest) never reads the epoch: so the runtime's bumps stay off
//! (runtime code_epoch.rs: nothing moves until something has read it), and a builtin's return
//! pays no locked add for a count nobody compares. Only `entry_code_ok` (with `elide`) and a
//! store with chain helpers (`Jit::links`: `exec_chain`, `stop_chain`, `prepare`) read it.
//!
//! In a child process: whether the epoch has been read is process-wide and never cleared.

use std::sync::atomic::Ordering::Relaxed;

use runtime::code_epoch::{Site, bump, count, counts, get};

use crate::tests_exec::{CODE, DONE, STACK, serial, test_ctx};
use crate::{EPOCH_MODE, Ent, Jit};

#[test]
fn a_jit_without_elision_leaves_the_epoch_unread() {
    const CHILD: &str = "JIT_EPOCH_UNREAD_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "tests_epoch_unread::a_jit_without_elision_leaves_the_epoch_unread",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .expect("child test");
        let so = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && so.contains("1 passed"),
            "child: {so} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let _serial = serial();
    EPOCH_MODE.store(0, Relaxed);
    let mut ctx = test_ctx(1);
    // xor eax, eax; cpuid (a fallback: the host steps it, then `stop_chain`); mov eax, 7; ret
    let code = [0x31, 0xc0, 0x0f, 0xa2, 0xb8, 7, 0, 0, 0, 0xc3];
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
    let mut j = Jit::new(&ctx).expect("a state slot");
    assert!(!j.elide && j.links.is_none());
    j.sync = true;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not compiled")
    };
    for _ in 0..2 {
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        assert!(j.entry_code_ok(&ctx, i));
        let _ = j.exec(&mut ctx, i);
        assert_eq!(ctx.cpu.regs.eax, 7);
    }
    // Unread: a bump moves nothing, and only moves are counted.
    count(true);
    bump(Site::Builtin);
    assert_eq!(
        counts()[Site::Builtin as usize],
        0,
        "the Jit read the code epoch"
    );
    // The same bump once something has read it.
    let _ = get();
    bump(Site::Builtin);
    assert_eq!(counts()[Site::Builtin as usize], 1);
}
