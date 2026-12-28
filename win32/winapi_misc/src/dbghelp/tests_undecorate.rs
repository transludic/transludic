// provenance: clean (the recorded rows of ticket 3625, probe undec.c)
use runtime::Context;

use super::*;
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{UNDEC, row};

const NAME: u32 = 0x1_0000;
const OUT: u32 = 0x1_1000;

fn context() -> Context {
    crate::test_util::context_of(0x2_0000)
}

fn put(ctx: &mut Context, name: &str) {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    crate::guest::write_bytes(&mut ctx.memory, NAME, &bytes);
}

/// The buffer filled as the probe fills it, then one call; its result and the last error.
fn call(ctx: &mut Context, size: u32, flags: u32) -> (u32, u32) {
    crate::guest::write_bytes(&mut ctx.memory, OUT, &[0x7e; 300]);
    ctx.memory.write::<u8>(OUT + 299, 0);
    SetLastError(ctx, 0xdead_beef);
    let result = UnDecorateSymbolName(ctx, NAME, OUT, size, flags);
    (result, GetLastError(ctx))
}

fn text(ctx: &Context) -> String {
    let bytes = crate::guest::cstr(&ctx.memory, OUT).unwrap_or_default();
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn undecorated_names_as_recorded() {
    let mut ctx = context();
    let mut rows = 0;
    // Every `"name" flags x: result, error e, "text"` row.
    for line in UNDEC.lines() {
        let Some((name, rest)) = line
            .strip_prefix('"')
            .and_then(|l| l.split_once("\" flags "))
        else {
            continue;
        };
        let (flags, want) = rest.split_once(": ").expect("a row");
        let flags = u32::from_str_radix(flags, 16).expect("flags");
        put(&mut ctx, name);
        let (result, error) = call(&mut ctx, 299, flags);
        let got = format!("{result}, error {error:x}, \"{}\"", text(&ctx));
        assert_eq!(got, want, "{name} flags {flags:x}");
        rows += 1;
    }
    assert!(rows > 150, "{rows} rows");
}

#[test]
fn undecorate_buffer_sizes_as_recorded() {
    let mut ctx = context();
    for size in 0..14 {
        put(&mut ctx, "?f@@YAHH@Z");
        let (result, error) = call(&mut ctx, size, 0x1000);
        let b = ctx.memory.read::<[u8; 4]>(OUT);
        let got = format!(
            "{result}, error {error:x}, bytes {:02x} {:02x} {:02x} {:02x}",
            b[0], b[1], b[2], b[3]
        );
        assert_eq!(got, row(UNDEC, &format!("name only, size {size}")));
        put(&mut ctx, "main");
        let (result, error) = call(&mut ctx, size, 0);
        // (The probe ends its buffer after 20 bytes.)
        ctx.memory.write::<u8>(OUT + 20, 0);
        let got = format!("{result}, error {error:x}, \"{}\"", text(&ctx));
        assert_eq!(got, row(UNDEC, &format!("main, size {size}")));
    }
    put(&mut ctx, "?f@@YAHH@Z");
    let (result, _) = call(&mut ctx, 10, 0);
    let got = format!("{result} \"{}\"", text(&ctx));
    assert_eq!(got, row(UNDEC, "complete, size 10"));
}

#[cfg(feature = "x64")]
#[test]
fn undecorate_for_a_64_bit_caller() {
    let mut ctx = context();
    put(&mut ctx, "?f@@YAHH@Z");
    let args = [NAME.into(), OUT.into(), 299, 0x1000];
    let result = crate::test_util::call_win64(&mut ctx, UnDecorateSymbolName_win64, &args);
    assert_eq!(result, 1);
    assert_eq!(text(&ctx), "f");
}
