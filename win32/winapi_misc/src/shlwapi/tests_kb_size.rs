// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
use runtime::Context;

use super::*;
use crate::recorded3625::{DOOM, row};

const BUF: u32 = 0x1_0000;

fn context() -> Context {
    crate::test_util::context_of(0x2_0000)
}

/// The buffer as the probe prints it: up to the first nul, of at most 10 characters.
fn shown(ctx: &Context) -> String {
    let bytes = ctx.memory.read::<[u8; 10]>(BUF);
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| char::from(b))
        .collect()
}

#[test]
fn str_format_kb_size_values_as_recorded() {
    let mut ctx = context();
    let values: [i64; 12] = [
        0,
        1,
        1023,
        1024,
        1025,
        10239,
        10240,
        1_048_575,
        1_048_576,
        123_456_789,
        1 << 40,
        -1,
    ];
    for (i, v) in values.into_iter().enumerate() {
        ctx.memory.write::<[u8; 64]>(BUF, [0x7e; 64]);
        let found = StrFormatKBSizeA(&mut ctx, v as u64, BUF, 40);
        let bytes = ctx.memory.read::<[u8; 40]>(BUF);
        let text: String = bytes
            .iter()
            .take_while(|&&b| b != 0)
            .map(|&b| char::from(b))
            .collect();
        let got = format!("\"{text}\" same pointer {}", u32::from(found == BUF));
        assert_eq!(got, row(DOOM, &format!("StrFormatKBSizeA row {i}")));
    }
}

#[test]
fn str_format_kb_size_short_buffers_as_recorded() {
    let mut ctx = context();
    for size in 0..6u32 {
        ctx.memory.write::<[u8; 64]>(BUF, [0x7e; 64]);
        ctx.memory.write::<u8>(BUF + 63, 0);
        let found = StrFormatKBSizeA(&mut ctx, 123_456_789, BUF, size);
        let kind = if found != 0 { "buffer" } else { "NULL" };
        let text = if size != 0 { shown(&ctx) } else { "-".into() };
        let got = format!("{kind} \"{text}\"");
        assert_eq!(got, row(DOOM, &format!("StrFormatKBSizeA size {size}")));
    }
}
