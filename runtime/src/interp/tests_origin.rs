//! Where untranslated code comes from (origin.rs, deusex-web issue 2852): the program's own code
//! as loaded, which tc missed, against code the program wrote or made; and the counts of what
//! the interpreter ran from such an entry (smc_miss.rs).

use super::origin::{Origin, keep_image, of};
use super::tests::{context, serial};
use crate::{Context, Mapping, Mappings, ircount};

/// Two routines: xor eax, ecx; mov edx, 7; ret and inc eax; ret.
const CODE: &[u8] = &[0x31, 0xc8, 0xba, 7, 0, 0, 0, 0xc3, 0x40, 0xc3];
const AT: u32 = 0x1_0000;
/// The object's end: its bytes past CODE are zero (as a program's uninitialized data).
const END: u32 = 0x1_2000;
/// A mapping that isn't a section of the image.
const OTHER: u32 = 0x1_3000;

fn mapping(addr: u32, size: u32, section: bool) -> Mapping {
    Mapping {
        desc: "test".into(),
        addr,
        size,
        section,
    }
}

/// CODE loaded and kept as the program's image. `forget` ends it: the image is the process's.
fn loaded() -> Context {
    let ctx = context(CODE);
    keep_image(
        &ctx.memory,
        &Mappings::from(vec![
            mapping(AT, END - AT, true),
            mapping(OTHER, 0x1000, false),
        ]),
    );
    ctx
}

fn forget(ctx: &Context) {
    keep_image(&ctx.memory, &Mappings::new());
}

#[test]
fn unchanged_code_is_a_gap() {
    let _serial = serial();
    let mut ctx = loaded();
    let as_loaded = Some(Origin::Image { changed: None });
    assert_eq!(of(&ctx, AT), as_loaded);
    assert_eq!(of(&ctx, AT + 8), as_loaded);
    // The second routine rewritten (dec eax): the first ends before it and is still a gap.
    ctx.memory.write::<u8>(AT + 8, 0x48);
    assert_eq!(of(&ctx, AT + 8), Some(Origin::Written));
    assert_eq!(of(&ctx, AT), as_loaded);
    // An operand further on in the first: the entry is the program's own, so tc missed it.
    ctx.memory.write::<u8>(AT + 3, 9);
    let changed = Some(AT + 3);
    assert_eq!(of(&ctx, AT), Some(Origin::Image { changed }));
    // Its first instruction rewritten, in its second byte (xor eax, edx).
    ctx.memory.write::<u8>(AT + 1, 0xd0);
    assert_eq!(of(&ctx, AT), Some(Origin::Written));
    // The bytes put back: as loaded again.
    ctx.memory.write::<u8>(AT + 1, 0xc8);
    ctx.memory.write::<u8>(AT + 3, 7);
    assert_eq!(of(&ctx, AT), as_loaded);
    forget(&ctx);
    assert_eq!(of(&ctx, AT), None, "no image kept");
}

#[test]
fn code_made_at_run_time_is_not_a_gap() {
    let _serial = serial();
    let mut ctx = loaded();
    // inc eax; ret, in the object's zero-filled end, across its last byte, and outside it.
    for at in [AT + 0x800, END, OTHER] {
        ctx.memory.write::<u16>(at, 0xc340);
    }
    assert_eq!(of(&ctx, AT + 0x800), Some(Origin::Written));
    assert_eq!(of(&ctx, END), Some(Origin::Outside));
    assert_eq!(of(&ctx, OTHER), Some(Origin::Outside), "not a section");
    // An instruction that starts with loaded bytes (add [eax], al) and ends past the object.
    ctx.memory.write::<u8>(END, 0);
    assert_eq!(of(&ctx, END - 1), Some(Origin::Written));
    forget(&ctx);
}

/// The report's `entry` line for `pc`: (entries, instructions).
fn entries(pc: u32) -> Option<(u64, u64)> {
    let r = ircount::report();
    let line = r
        .lines()
        .find_map(|l| l.strip_prefix(&format!("entry {pc:#x} ")))?;
    let (n, steps) = line.split_once(' ')?;
    Some((n.parse().ok()?, steps.parse().ok()?))
}

/// Calls to code the translation doesn't have are counted by address, from dispatch's lookup
/// and from its cache, while counting is on; one refused at the depth bound is not.
#[test]
fn untranslated_entries_counted() {
    const FROM: u32 = AT + 0x5000;
    let _serial = serial();
    let call = |ctx: &mut Context| {
        ctx.cpu.regs.eax = 5;
        ctx.push32(0x1234);
        ctx.dispatch(FROM)
    };
    let mut off = context(&[]);
    off.memory.write::<u16>(FROM, 0xc340);
    assert_eq!((call(&mut off), off.cpu.regs.eax), (0x1234, 6));
    assert_eq!(entries(FROM), None, "counting off");

    let mut ctx = context(&[]);
    ctx.memory.write::<u16>(FROM, 0xc340);
    ircount::set_on(true);
    let got = [call(&mut ctx), call(&mut ctx), call(&mut ctx)];
    let depth = std::mem::replace(&mut ctx.depth, u32::MAX);
    let refused = call(&mut ctx);
    ctx.depth = depth;
    ircount::set_on(false);
    assert_eq!((got, refused), ([0x1234; 3], FROM));
    assert_eq!(entries(FROM), Some((3, 6)));
}
