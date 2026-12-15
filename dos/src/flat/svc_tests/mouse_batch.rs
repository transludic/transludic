//! A batch of the host's mouse motion is one report to the driver (issue 1868): the double-speed
//! check (RBIL INT 33/AX=0013h: motion faster than the threshold, in mickeys a second, moves
//! the pointer twice as far) sees the batch's motion over the time since the last one. Before,
//! each event of a batch was checked on its own, all at the same host time: every one after
//! the first looked instantaneous and was doubled, so a slow, steady motion moved the pointer
//! by 1x or 2x depending on how its events happened to batch.

use std::time::Duration;

use super::*;
use crate::flat::bios::int33;
use crate::flat::hw::take_input;

fn pos(c: &mut Context) -> (u16, u16) {
    c.cpu.regs.set_ax(0x0003);
    int33(c);
    (c.cpu.regs.get_cx(), c.cpu.regs.get_dx())
}

#[test]
fn a_batch_is_one_report() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        // Threshold 500 mickeys a second.
        c.cpu.regs.set_ax(0x0013);
        c.cpu.regs.set_dx(500);
        int33(&mut c);
        let start = pos(&mut c);
        // The first motion (no time before it): its own report.
        take_input(
            &mut state(),
            &mut c.memory,
            vec![host::Message::MouseMotion(1, 0)],
        );
        std::thread::sleep(Duration::from_millis(20));
        // Three events in one batch, 20 ms later: 3 mickeys in 20 ms, 150 a second, under
        // the threshold: 3 pixels at the default ratio, not 1 + 2 + 2.
        let batch = (0..3).map(|_| host::Message::MouseMotion(1, 0)).collect();
        take_input(&mut state(), &mut c.memory, batch);
        let (x, y) = pos(&mut c);
        assert_eq!((x, y), (start.0 + 4, start.1));
        // A button in the batch lands where the pointer was then: the motion before it first.
        std::thread::sleep(Duration::from_millis(20));
        take_input(
            &mut state(),
            &mut c.memory,
            vec![
                host::Message::MouseMotion(2, 0),
                host::Message::MouseDown(host::MouseMessage {
                    x: host::AT_CURSOR,
                    y: host::AT_CURSOR,
                    button: host::MouseButton::Left,
                    buttons: host::MouseButton::Left,
                    time: None,
                }),
                host::Message::MouseMotion(5, 0),
            ],
        );
        c.cpu.regs.set_ax(0x0005);
        c.cpu.regs.set_bx(0);
        int33(&mut c);
        assert_eq!((c.cpu.regs.get_bx(), c.cpu.regs.get_cx()), (1, x + 2));
    });
}
