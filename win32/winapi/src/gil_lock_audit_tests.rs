//! Debug/test lock-rank DAG and boundary assertion tests (`gil::lock_audit`).

use super::{
    blocking, check_held, enter, guest_enter, guest_leave, install, lock_audit, sleep, wait_until,
    yield_now,
};
use crate::test_util::{in_own_process, in_own_process_with_env};

fn panic_message(err: Box<dyn std::any::Any + Send>) -> String {
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_default()
}

#[test]
fn monotone_ranks_and_recursive_loader_gil_succeed() {
    let _l1 = lock_audit::push(lock_audit::LOADER, "loader_outer");
    let _l2 = lock_audit::push(lock_audit::LOADER, "loader_inner");
    let _g1 = lock_audit::push(lock_audit::WINAPI_GIL, "gil_outer");
    let _g2 = lock_audit::push(lock_audit::WINAPI_GIL, "gil_inner");
    lock_audit::assert_none_held("allowed_under_loader_and_gil");
    let _u = lock_audit::push(lock_audit::USER32_DDRAW, "user32");
    let _d = lock_audit::push(lock_audit::D3D_GDI_AUDIO, "d3d9");
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
    let _f = lock_audit::push(lock_audit::FILE, "file");
    let _h = lock_audit::push(lock_audit::HEAP_SHELL, "heap");
    let _m = lock_audit::push(lock_audit::MAPPINGS_POOL_VPROT, "mappings");
    let _leaf = lock_audit::push(lock_audit::LEAF, "leaf");
}

#[test]
fn cooperative_loader_under_gil_and_non_lifo_drop_succeed() {
    let g = enter("LoadLibraryA");
    let l = lock_audit::push_loader("program::LOADER");
    lock_audit::assert_none_held("DllMain_callback");
    {
        let _nested_g = enter("HeapAlloc");
        let _h = lock_audit::push(lock_audit::HEAP_SHELL, "heap");
    }
    drop(l);
    drop(g);
    // Stack is clean after non-LIFO drop: acquiring LOADER directly works.
    let _l = lock_audit::push(lock_audit::LOADER, "loader_after");
}

#[test]
#[should_panic(expected = "rank inversion")]
fn rank_inversion_mappings_then_kernel32_panics() {
    let _m = lock_audit::push(lock_audit::MAPPINGS_POOL_VPROT, "mappings");
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
}

#[test]
#[should_panic(expected = "rank inversion")]
fn rank_inversion_heap_then_kernel32_panics() {
    let _h = lock_audit::push(lock_audit::HEAP_SHELL, "heap");
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
}

#[test]
#[should_panic(expected = "rank inversion")]
fn rank_inversion_kernel32_then_gil_panics() {
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
    let _g = enter("escalate_while_holding_k32");
}

#[test]
#[should_panic(expected = "rank inversion")]
fn rank_inversion_same_rank_non_recursive_panics() {
    let _h1 = lock_audit::push(lock_audit::HEAP_SHELL, "heap_a");
    let _h2 = lock_audit::push(lock_audit::HEAP_SHELL, "heap_b");
}

#[test]
#[should_panic(expected = "rank inversion")]
fn rank_inversion_gil_then_loader_direct_push_panics() {
    let _g = lock_audit::push(lock_audit::WINAPI_GIL, "gil");
    let _l = lock_audit::push(lock_audit::LOADER, "loader");
}

#[test]
#[should_panic(expected = "rank inversion")]
fn rank_inversion_cooperative_loader_under_rank30_panics() {
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
    let _l = lock_audit::push_loader("program::LOADER");
}

#[test]
#[should_panic(expected = "held across")]
fn holding_rank30_across_assert_none_held_panics() {
    let _u = lock_audit::push(lock_audit::USER32_DDRAW, "user32");
    lock_audit::assert_none_held("test_boundary");
}

#[test]
#[should_panic(expected = "held across gil::blocking")]
fn holding_rank40_across_blocking_panics() {
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
    blocking(|| ());
}

#[test]
#[should_panic(expected = "held across gil::wait_until")]
fn holding_rank50_across_wait_until_panics() {
    let _h = lock_audit::push(lock_audit::HEAP_SHELL, "heap");
    wait_until(None, || Some(()), || None);
}

#[test]
#[should_panic(expected = "held across gil::yield_now")]
fn holding_rank60_across_yield_now_panics() {
    let _m = lock_audit::push(lock_audit::MAPPINGS_POOL_VPROT, "mappings");
    yield_now();
}

#[test]
#[should_panic(expected = "held across gil::sleep")]
fn holding_rank40_across_sleep_panics() {
    let _k = lock_audit::push(lock_audit::KERNEL32, "kernel32");
    sleep(0);
}

#[test]
#[should_panic(expected = "held across gil::guest_enter")]
fn holding_rank35_across_guest_enter_panics() {
    let _d = lock_audit::push(lock_audit::D3D_GDI_AUDIO, "d3d9");
    let _ = guest_enter();
}

#[test]
fn wired_mappings_then_heap_lock_panics() {
    in_own_process(
        concat!(module_path!(), "::wired_mappings_then_heap_lock_panics"),
        || {
            let err = std::panic::catch_unwind(|| {
                let _m = crate::kernel32::mappings();
                let h = crate::heap::Heap::new(0x1000, 0x1000);
                let _g = h.lock();
            })
            .expect_err("expected rank inversion panic");
            let msg = panic_message(err);
            assert!(msg.contains("rank inversion"), "unexpected panic: {msg}");
        },
    );
}

#[test]
fn wired_mappings_across_blocking_panics() {
    in_own_process(
        concat!(module_path!(), "::wired_mappings_across_blocking_panics"),
        || {
            let err = std::panic::catch_unwind(|| {
                let _m = crate::kernel32::mappings();
                blocking(|| ());
            })
            .expect_err("expected held across gil::blocking panic");
            let msg = panic_message(err);
            assert!(
                msg.contains("held across gil::blocking"),
                "unexpected panic: {msg}"
            );
        },
    );
}

#[test]
fn strict_locks_panics_when_parallel_guest_reaches_state_without_lock() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::strict_locks_panics_when_parallel_guest_reaches_state_without_lock"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            install();
            check_held("allowed while holding lock");
            let depth = guest_enter();
            let err = std::panic::catch_unwind(|| {
                check_held("user32 state");
            })
            .expect_err("expected THESEUS_STRICT_LOCKS panic");
            let msg = panic_message(err);
            assert!(
                msg.contains("THESEUS_STRICT_LOCKS") && msg.contains("user32 state"),
                "unexpected panic: {msg}"
            );
            guest_leave(depth);
            check_held("allowed after guest_leave");
        },
    );
}

#[test]
fn strict_locks_panics_inside_blocking_in_turn_mode() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::strict_locks_panics_inside_blocking_in_turn_mode"
        ),
        &[("THESEUS_THREADS", "turn"), ("THESEUS_STRICT_LOCKS", "1")],
        || {
            install();
            check_held("allowed in turn mode");
            let err = std::panic::catch_unwind(|| {
                blocking(|| {
                    check_held("ddraw state");
                });
            })
            .expect_err("expected THESEUS_STRICT_LOCKS panic inside blocking");
            let msg = panic_message(err);
            assert!(
                msg.contains("THESEUS_STRICT_LOCKS") && msg.contains("ddraw state"),
                "unexpected panic: {msg}"
            );
        },
    );
}
