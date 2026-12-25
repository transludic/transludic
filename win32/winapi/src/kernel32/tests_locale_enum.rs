//! Tests for SetThreadPreferredUILanguages, SetThreadUILanguage, GetThreadUILanguage,
//! EnumDateFormatsA, EnumTimeFormatsA, and EnumTimeFormatsW (kernel32:locale A1-01 + A1-31).

use super::*;
use crate::test_util::{CALLBACK_1, ON_CALLBACK, context};

const LCID_EN_US: u32 = 0x0409;
const DATE_SHORTDATE: u32 = 0x1;
const DATE_LONGDATE: u32 = 0x2;
const DATE_YEARMONTH: u32 = 0x8;
const TIME_NOSECONDS: u32 = 0x2;
const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;
const ERROR_INVALID_FLAGS: u32 = 1004;
const ERROR_INVALID_PARAMETER: u32 = 87;

#[test]
fn thread_preferred_ui_languages_and_langid() {
    let mut ctx = context();
    let buf = 0x2000;
    let count_ptr = 0x2200;
    // Double-NUL terminated "en-US\0\0"
    let units: Vec<u16> = "en-US\0\0".encode_utf16().collect();
    for (i, &u) in units.iter().enumerate() {
        ctx.memory.write::<u16>(buf + (i as u32) * 2, u);
    }
    assert!(SetThreadPreferredUILanguages(&mut ctx, 0x8, buf, count_ptr));
    assert_eq!(ctx.memory.read::<u32>(count_ptr), 1);
    // Conflicting flags MUI_LANGUAGE_ID | MUI_LANGUAGE_NAME fail.
    set_last_error(0);
    assert!(!SetThreadPreferredUILanguages(&mut ctx, 0x4 | 0x8, buf, 0));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    // Reset with NULL buffer succeeds and writes *pulNumLanguages = 0 when non-NULL.
    assert!(SetThreadPreferredUILanguages(&mut ctx, 0x8, 0, count_ptr));
    assert_eq!(ctx.memory.read::<u32>(count_ptr), 0);
    assert!(SetThreadPreferredUILanguages(&mut ctx, 0x8, 0, 0));

    // SetThreadUILanguage / GetThreadUILanguage
    let orig = GetThreadUILanguage(&mut ctx);
    assert_eq!(SetThreadUILanguage(&mut ctx, 0), orig);
    assert_eq!(SetThreadUILanguage(&mut ctx, 0x0813), 0x0813);
    assert_eq!(GetThreadUILanguage(&mut ctx), 0x0813);
    assert_eq!(SetThreadUILanguage(&mut ctx, 0), 0x0813);
}

#[test]
fn enum_date_and_time_formats_en_us() {
    let mut ctx = context();
    let seen_a = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let s = seen_a.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            s.borrow_mut().push(ctx.memory.read_str(args[0]));
            ctx.cpu.regs.eax = 1;
        }))
    });

    for (flags, expected) in [
        (0, "M/d/yyyy"),
        (LOCALE_USE_CP_ACP, "M/d/yyyy"),
        (DATE_SHORTDATE, "M/d/yyyy"),
        (DATE_LONGDATE, "dddd, MMMM d, yyyy"),
        (DATE_YEARMONTH, "MMMM yyyy"),
    ] {
        seen_a.borrow_mut().clear();
        assert!(EnumDateFormatsA(&mut ctx, CALLBACK_1, LCID_EN_US, flags));
        assert_eq!(seen_a.borrow().as_slice(), &[expected]);
    }

    seen_a.borrow_mut().clear();
    assert!(EnumTimeFormatsA(&mut ctx, CALLBACK_1, LCID_EN_US, 0));
    assert_eq!(seen_a.borrow().as_slice(), &["h:mm:ss tt"]);

    // EnumTimeFormatsA rejects TIME_NOSECONDS even with NULL proc.
    set_last_error(0);
    assert!(!EnumTimeFormatsA(&mut ctx, 0, LCID_EN_US, TIME_NOSECONDS));
    assert_eq!(last_error(), ERROR_INVALID_FLAGS);

    let seen_w = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sw = seen_w.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            sw.borrow_mut()
                .push(ctx.memory.read_wstr(args[0]).to_string_lossy());
            ctx.cpu.regs.eax = 1;
        }))
    });
    assert!(EnumTimeFormatsW(&mut ctx, CALLBACK_1, LCID_EN_US, 0));
    assert_eq!(seen_w.borrow().as_slice(), &["h:mm:ss tt"]);

    seen_w.borrow_mut().clear();
    assert!(EnumTimeFormatsW(
        &mut ctx,
        CALLBACK_1,
        LCID_EN_US,
        TIME_NOSECONDS
    ));
    assert_eq!(seen_w.borrow().as_slice(), &["h:mm tt"]);

    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
}
