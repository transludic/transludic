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
