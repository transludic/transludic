//! THESEUS_STUCK=<secs> (native debugging): every `secs` seconds, interrupt the program
//! (runtime::interrupt) and log, from the interrupted thread, the code addresses on its guest
//! stack: the return addresses of the calls it is inside, innermost first. For finding where a
//! thread spins without calling any API (which no API trace shows). Only code that makes calls
//! is interrupted. It takes the interrupt handler, so winmm's timer interrupts are off in such a
//! run.

use runtime::Context;

pub fn start() {
    let Some(secs) = envvar::var("THESEUS_STUCK")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return;
    };
    runtime::interrupt::set_handler(report);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            runtime::interrupt::request();
        }
    });
}

fn report(ctx: &mut Context) {
    let _lock = crate::gil::parallel().then(|| crate::gil::enter("THESEUS_STUCK report"));
    let esp = ctx.cpu.regs.esp;
    let mut chain = Vec::new();
    // Words on the stack that point into a module's image (a crude call chain: return
    // addresses, also stray code pointers).
    for i in 0..256u32 {
        let v = ctx.memory.read::<u32>(esp.wrapping_add(4 * i));
        if crate::modules::module_of(v).is_some() {
            chain.push(format!("{v:#x}"));
            if chain.len() == 24 {
                break;
            }
        }
    }
    log::warn!(
        "stuck? thread {} esp {esp:#x} eax {:#x} ecx {:#x} stack code addresses: {}",
        ctx.thread_id,
        ctx.cpu.regs.eax,
        ctx.cpu.regs.ecx,
        chain.join(" ")
    );
}
