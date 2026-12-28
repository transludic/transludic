//! The program fills the core's hook slots (crate::hooks) with the DLLs' functions, so the core's
//! diagnostics and scheduling call up into them without naming them (crate-split-map step C2).
//! Each adapter only forwards, or copies what it reads into plain data.

use runtime::Memory;

use crate::hooks::{HeapStat, Hooks, ThreadObject};

/// The set: every slot, from the module that owns the function.
pub(crate) fn all() -> Hooks {
    Hooks {
        in_timer: crate::winmm::in_timer,
        next_timer_in: crate::winmm::next_timer_in,
        take_timer_counts: crate::winmm::take_timer_counts,
        run_timers: crate::winmm::run_timers,
        in_critical_section: crate::kernel32::in_critical_section,
        own_suspended: crate::kernel32::own_suspended,
        self_suspended: crate::kernel32::self_suspended,
        stop_if_terminated: crate::kernel32::stop_if_terminated,
        exit_process: crate::kernel32::ExitProcess,
        mappings: crate::kernel32::mappings,
        lookup_export: crate::kernel32::lookup_export,
        process_heap_alloc,
        thread_objects,
        heaps,
        heap_pool_stats: crate::heap::pool_stats,
        recent_messages_json: crate::user32::recent_messages_json,
        script_pixel_wanted: crate::user32::script::pixel_wanted,
        script_push: crate::user32::script::push,
        frames,
        queue_bits: crate::user32::queue_bits,
        dsound_bot_report: crate::dsound::bot_report,
        d3d9_memstat: crate::d3d9::memstat,
    }
}

// The core's copy of the mask is user32's.
const _: () = assert!(crate::hooks::QS_ALLINPUT == crate::user32::QS_ALLINPUT);

/// Fill the slots, before anything that uses them runs (program::run, load). Again: no change.
pub fn install_all() {
    crate::hooks::install(all());
    crate::dinput::register_hooks();
    crate::com_classes::register_create_instance(crate::dplayx::com_create_instance);
    crate::com_classes::register_create_instance(crate::shelllink::com_create_instance);
    crate::com_classes::register_create_instance(crate::dsdmo::com_create_instance);
    crate::com_classes::register_create_instance(crate::dsound::com_create_instance);
    crate::com_classes::register_class_object(crate::dsound::com_get_class_object);
}

fn process_heap_alloc(mem: &mut Memory<'_>, size: u32) -> u32 {
    crate::kernel32::lock().process_heap.alloc(mem, size)
}

fn thread_objects() -> Vec<ThreadObject> {
    let mut threads = Vec::new();
    for (_, o) in crate::kernel32::lock().objects.iter() {
        if let crate::kernel32::Object::Thread(t) = o {
            threads.push(ThreadObject {
                id: t.id,
                exit_code: t.exit_code,
                suspend: t.suspend.get(),
            });
        }
    }
    threads
}

fn heaps() -> Vec<HeapStat> {
    let k = crate::kernel32::lock();
    std::iter::once(&k.process_heap)
        .chain(k.heaps.values())
        .map(|h| HeapStat {
            addr: h.addr,
            desc: h.desc().to_string(),
            stats: h.stats(),
            segments: h.segments(),
            big_ranges: h.big_ranges(),
            big_blocks: h.big_blocks(),
        })
        .collect()
}

fn frames() -> u64 {
    crate::user32::script::FRAMES.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests_queue_bits {
    use crate::test_util::{context_of, in_own_process};

    /// The queue_bits slot is filled and forwards to user32: a worker thread's own
    /// PostQuitMessage sets its queue's posted bits.
    // Wine: server/queue.c post_quit_message: set_queue_bits(queue, QS_POSTMESSAGE|QS_ALLPOSTMESSAGE).
    #[test]
    fn slot_forwards_to_user32() {
        in_own_process(
            "program::hooks::tests_queue_bits::slot_forwards_to_user32",
            || {
                const QS_POSTMESSAGE: u32 = 0x0008;
                const QS_ALLPOSTMESSAGE: u32 = 0x0100;
                let mut ctx = context_of(0x2_0000);
                ctx.thread_id = 7; // a worker, not the main thread
                assert_eq!(
                    crate::hooks::queue_bits(&ctx).0 & crate::hooks::QS_ALLINPUT,
                    0
                );
                crate::user32::PostQuitMessage(&mut ctx, 0);
                let (wake, _) = crate::hooks::queue_bits(&ctx);
                assert_eq!(wake, QS_POSTMESSAGE | QS_ALLPOSTMESSAGE);
                assert_ne!(wake & crate::hooks::QS_ALLINPUT, 0);
            },
        );
    }
}
