//! Batch 5: the C++ runtime's heap side (operator new/delete, the new handler and mode,
//! _callnewh). Expected values are the lines deusex-web's tools/wineprobe/msvcrt_batch5.c printed
//! under Wine 12 (probes/msvcrt_batch5.wine.txt).

use std::cell::RefCell;
use std::rc::Rc;

use super::tests::{ctx, wine_in};
use super::*;
use crate::test_util::{CALLBACK_C, ON_CALLBACK, in_own_process};

const BATCH5: &str = include_str!("probes/msvcrt_batch5.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH5, line)
}

/// tc's rust_name: each character that isn't alphanumeric, '_' or ':' as '_'.
fn rust_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == ':' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Each mangled export's builtin is the one tc's rust_name finds, and no two share it (a
/// lossy-name collision would bind the wrong function).
#[test]
fn mangled_names_match_tc_and_are_unique() {
    let mut seen = std::collections::HashSet::new();
    for (mangled, rust) in MANGLED_EXPORTS {
        assert_eq!(rust_name(mangled), *rust, "{mangled}");
        assert!(seen.insert(*rust), "two mangled names map to {rust}");
        assert!(
            crate::export_kind(&format!("msvcrt::{rust}")).is_some(),
            "no builtin msvcrt::{rust}"
        );
    }
}

#[test]
fn operator_new_and_new_handler() {
    in_own_process(
        concat!(module_path!(), "::operator_new_and_new_handler"),
        || {
            let mut ctx = ctx();
            let p = __2_YAPAXI_Z(&mut ctx, 16);
            let q = ___U_YAPAXI_Z(&mut ctx, 0);
            wine(&format!(
                "new(16)!=NULL {} aligned8 {} new[](0)!=NULL {}",
                (p != 0) as i32,
                (p & 7 == 0) as i32,
                (q != 0) as i32
            ));
            __3_YAXPAX_Z(&mut ctx, p);
            ___V_YAXPAX_Z(&mut ctx, q);
            __3_YAXPAX_Z(&mut ctx, 0);
            wine("delete ok");
            wine(&format!("_callnewh(no handler)={}", _callnewh(&mut ctx, 5)));

            // The probe's handler: counts calls, remembers the size, retries while calls <= retries.
            let calls = Rc::new(RefCell::new((0u32, 0u32, 0u32))); // (calls, retries, seen)
            let c = calls.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, args| {
                    let mut st = c.borrow_mut();
                    st.0 += 1;
                    st.2 = args[0];
                    ctx.cpu.regs.eax = (st.0 <= st.1) as u32;
                }))
            });
            let h = CALLBACK_C;
            let first = __set_new_handler__YAP6AHI_ZP6AHI_Z_Z(&mut ctx, h);
            wine(&format!("_set_new_handler first={first:08X}"));
            let again = __set_new_handler__YAP6AHI_ZP6AHI_Z_Z(&mut ctx, h);
            wine(&format!(
                "_set_new_handler again==handler {}",
                (again == h) as i32
            ));
            let q = __query_new_handler__YAP6AHI_ZXZ(&mut ctx);
            wine(&format!("_query_new_handler==handler {}", (q == h) as i32));
            *calls.borrow_mut() = (0, 1, 0);
            let r = _callnewh(&mut ctx, 77);
            let st = *calls.borrow();
            wine(&format!("_callnewh(77)={r} calls={} seen={}", st.0, st.2));
            *calls.borrow_mut() = (0, 2, 0);
            let p = __2_YAPAXI_Z(&mut ctx, 0x7fff_fff0);
            let st = *calls.borrow();
            wine(&format!(
                "new(huge)={p:08X} calls={} seen={:#x}",
                st.0, st.2
            ));
            let p = _set_new_handler__YAP6AXXZP6AXXZ_Z(&mut ctx, h);
            let after = __query_new_handler__YAP6AHI_ZXZ(&mut ctx);
            wine(&format!(
                "set_new_handler={p:08X} handler after={after:08X}"
            ));
            wine(&format!(
                "_query_new_mode={}",
                __query_new_mode__YAHXZ(&mut ctx)
            ));
            wine(&format!(
                "_set_new_mode(1)={}",
                __set_new_mode__YAHH_Z(&mut ctx, 1)
            ));
            wine(&format!(
                "_set_new_mode(0)={}",
                __set_new_mode__YAHH_Z(&mut ctx, 0)
            ));
            super::tests::set_errno0(&mut ctx);
            let r = __set_new_mode__YAHH_Z(&mut ctx, 2);
            let e = super::tests::errno(&mut ctx);
            let m = __query_new_mode__YAHXZ(&mut ctx);
            wine(&format!("_set_new_mode(2)={r} errno={e} mode={m}"));
        },
    );
}

#[test]
fn strtoui64_cases() {
    in_own_process(concat!(module_path!(), "::strtoui64_cases"), || {
        let mut ctx = ctx();
        let cases: [(&str, i32); 11] = [
            ("18446744073709551615", 10),
            ("18446744073709551616", 10),
            ("-1", 10),
            ("  0x1F", 0),
            ("077", 0),
            ("zz", 36),
            ("", 10),
            ("+12abc", 10),
            ("9", 8),
            ("12", 1),
            ("12", 37),
        ];
        let (s, end) = (super::tests::A, super::tests::B);
        for (text, base) in cases {
            super::tests::put(&mut ctx, s, text.as_bytes());
            ctx.memory.write::<u32>(end, 0);
            super::tests::set_errno0(&mut ctx);
            let v = _strtoui64(&mut ctx, s, end, base);
            let e = super::tests::errno(&mut ctx);
            let p = ctx.memory.read::<u32>(end);
            let used = if p == 0 { -1 } else { (p - s) as i32 };
            wine(&format!(
                "_strtoui64({text},{base})={v} errno={e} used={used}"
            ));
        }
    });
}

/// _CxxThrowException raises 0xE06D7363 through the SEH chain: the first frame's handler gets
/// the record (code, noncontinuable, { magic, object, type }).
#[test]
fn cxx_throw_exception_record() {
    in_own_process(
        concat!(module_path!(), "::cxx_throw_exception_record"),
        || {
            let mut ctx = ctx();
            // An SEH chain of one frame { next = end, handler = CALLBACK_C } at fs:[0].
            let (fs, frame) = (0x6000u32, 0x6100u32);
            ctx.cpu.regs.fs_base = fs;
            ctx.memory.write::<u32>(fs, frame);
            ctx.memory.write::<u32>(frame, 0xffff_ffff);
            ctx.memory
                .write::<u32>(frame + 4, crate::test_util::CALLBACK_C);
            let (object, ty) = (0x5000u32, 0x5100u32);
            let esp = 0x7000;
            ctx.cpu.regs.esp = esp;
            ctx.memory.write::<u32>(esp, crate::test_util::RET);
            ctx.memory.write::<u32>(esp + 4, object);
            ctx.memory.write::<u32>(esp + 8, ty);
            ctx.cpu.regs.eip_context = 0x40_1000;
            // pe-interp binds imports through winapi's builtin table (issue 0581): the raw
            // builtin must be listed there, as RaiseException is.
            assert!(crate::export_kind("msvcrt::_CxxThrowException").is_some());
            assert!(crate::export_kind("kernel32::RaiseException").is_some());
            let got = std::rc::Rc::new(std::cell::RefCell::new(None));
            let g = got.clone();
            crate::test_util::ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    assert_eq!(addr, crate::test_util::CALLBACK_C);
                    let rec = a[0];
                    let r = |o: u32| ctx.memory.read::<u32>(rec + o);
                    *g.borrow_mut() = Some(format!(
                        "_CxxThrowException code={:#x} flags={} nparams={} magic={:#x} object==&object {} type==&type {}",
                        r(0),
                        r(4),
                        r(16),
                        r(20),
                        (r(24) == object) as i32,
                        (r(28) == ty) as i32
                    ));
                    ctx.redirect = 0x1234;
                }))
            });
            _CxxThrowException_stdcall(&mut ctx);
            crate::test_util::ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            assert_eq!(ctx.redirect, 0x1234, "final handler transfer redirected");
            wine(got.borrow().as_deref().expect("handler ran"));
        },
    );
}
