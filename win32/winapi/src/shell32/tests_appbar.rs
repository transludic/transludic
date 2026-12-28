// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
use runtime::Context;

use super::*;
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{DOOM, row};
use crate::test_util::in_own_process;

const DATA: u32 = 0x1_0000;

/// An APPBARDATA of `size` bytes as the probe fills it: edge ABE_TOP, rc 0,0,200,30.
fn fill(ctx: &mut Context, size: u32, edge_at: u32) {
    ctx.memory.write::<[u8; 64]>(DATA, [0; 64]);
    ctx.memory.write::<u32>(DATA, size);
    ctx.memory.write::<u32>(DATA + edge_at, 1);
    ctx.memory.write::<u32>(DATA + edge_at + 4 + 8, 200);
    ctx.memory.write::<u32>(DATA + edge_at + 4 + 12, 30);
}

/// The row the probe prints for one call; the screen's size stands for Wine's 1024 x 768.
fn check(ctx: &Context, message: u32, result: u64, error: u32, edge_at: u32) {
    let read = |at: u32| ctx.memory.read::<u32>(DATA + at);
    let rc: Vec<String> = (0..4)
        .map(|i| read(edge_at + 4 + 4 * i).to_string())
        .collect();
    let got = format!(
        "{result}, error {error:x}, edge {} rc {} lParam 0",
        read(edge_at),
        rc.join(",")
    );
    let width = crate::user32::system_metric(0);
    let height = crate::user32::system_metric(1);
    let want = row(DOOM, &format!("SHAppBarMessage {message}")).replace(
        "0,767,1024,768",
        &format!("0,{},{width},{height}", height - 1),
    );
    assert_eq!(got, want, "message {message}");
}

#[test]
fn app_bar_messages_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::app_bar_messages_as_recorded"),
        || {
            let mut ctx = crate::test_util::context_of(0x2_0000);
            for message in 0..=12 {
                fill(&mut ctx, 36, 12);
                SetLastError(&mut ctx, 0xdead_beef);
                let result = SHAppBarMessage(&mut ctx, message, DATA);
                let error = GetLastError(&mut ctx);
                check(&ctx, message, result.into(), error, 12);
            }
            fill(&mut ctx, 4, 12);
            SetLastError(&mut ctx, 0xdead_beef);
            assert_eq!(SHAppBarMessage(&mut ctx, 4, DATA), 0);
            assert_eq!(GetLastError(&mut ctx), 0xdead_beef);
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn app_bar_data_of_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::app_bar_data_of_a_64_bit_caller"),
        || {
            let mut ctx = crate::test_util::context_of(0x2_0000);
            for message in [4, 5, 7] {
                fill(&mut ctx, 48, 20);
                let result = crate::test_util::call_win64(
                    &mut ctx,
                    SHAppBarMessage_win64,
                    &[message.into(), DATA.into()],
                );
                let error = GetLastError(&mut ctx);
                assert_eq!(error, 0);
                check(&ctx, message, result, error, 20);
            }
            // A 32-bit program's size.
            fill(&mut ctx, 36, 20);
            let args = [4, DATA.into()];
            let result = crate::test_util::call_win64(&mut ctx, SHAppBarMessage_win64, &args);
            assert_eq!(result, 0);
        },
    );
}
